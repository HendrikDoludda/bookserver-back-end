//! How often requests may come: `Pace`, the formula the admin's test mail and the auth routes
//! share, and `AuthLimits`, which keeps the auth routes' pace per client.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use crate::error_types::AuthenticationError;

/// `burst` at once, then one every `every`. Each one taken moves the pace's "back at" time
/// `every` on; one is refused while that time lies more than `burst - 1` steps ahead.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    pub every: Duration,
    pub burst: u32,
}

impl Pace {
    /// Takes one at `now` from a pace that is back at `back_at` (`None`: never used): the new
    /// back-at time, or how long until one can be taken.
    pub fn take(self, back_at: Option<Instant>, now: Instant) -> Result<Instant, Duration> {
        let busy_until = back_at.map_or(now, |at| at.max(now));
        let allowed_until = now + self.every * self.burst.saturating_sub(1);
        if busy_until > allowed_until {
            return Err(busy_until.saturating_duration_since(allowed_until));
        }
        Ok(busy_until + self.every)
    }
}

/// Ten a minute, all ten at once if need be: enough for a person mistyping a password, too few
/// to guess one.
pub const AUTH_PACE: Pace = Pace {
    every: Duration::from_secs(6),
    burst: 10,
};

/// How often the clients whose pace is back to new are forgotten.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// The auth routes' pace, kept per client; clones share the counts. A client is an IPv4
/// address, or an IPv6 address's /64: one home gets a whole /64, so a client could otherwise
/// dodge its count by changing address.
#[derive(Clone)]
pub struct AuthLimits(Option<Limits>);

#[derive(Clone)]
struct Limits {
    pace: Pace,
    back_at: Arc<Mutex<HashMap<IpAddr, Instant>>>,
}

impl AuthLimits {
    pub fn new(pace: Pace) -> Self {
        AuthLimits(Some(Limits {
            pace,
            back_at: Arc::new(Mutex::new(HashMap::new())),
        }))
    }

    /// Limits nothing: for the router tests, whose requests come from no client address.
    pub fn off() -> Self {
        AuthLimits(None)
    }

    /// Counts a request from `client` at `now`, refused once the client is over its pace. While
    /// limits are on, a request without an address is refused as the server's fault: counted
    /// under one shared key, it would let one client lock everyone out.
    pub fn take(&self, client: Option<IpAddr>, now: Instant) -> Result<(), AuthenticationError> {
        let Some(limits) = &self.0 else {
            return Ok(());
        };
        let key = client_key(client.ok_or(AuthenticationError::NoClientAddress)?);
        let mut back_at = limits.lock();
        let next = limits
            .pace
            .take(back_at.get(&key).copied(), now)
            .map_err(|retry_after| AuthenticationError::TooManyAttempts { retry_after })?;
        back_at.insert(key, next);
        Ok(())
    }

    /// Forgets the clients whose pace is back to new at `now`: they would be counted as new.
    pub fn sweep(&self, now: Instant) {
        if let Some(limits) = &self.0 {
            limits.lock().retain(|_, back_at| *back_at > now);
        }
    }

    /// Sweeps every `every`, for as long as the server runs.
    pub async fn sweep_every(self, every: Duration) {
        let mut ticks = tokio::time::interval(every);
        loop {
            ticks.tick().await;
            // Tokio's clock is the system's, except in a test that pauses it.
            self.sweep(tokio::time::Instant::now().into_std());
        }
    }

    #[cfg(test)]
    fn clients(&self) -> usize {
        self.0.as_ref().map_or(0, |limits| limits.lock().len())
    }
}

impl Limits {
    // A panic can't leave the map half-changed: every change is one insert or one retain.
    fn lock(&self) -> MutexGuard<'_, HashMap<IpAddr, Instant>> {
        self.back_at.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The key `address` is counted under: an IPv4 address as itself, also when it arrives
/// IPv4-mapped (`::ffff:a.b.c.d`), and an IPv6 address as its /64.
fn client_key(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => {
            IpAddr::V6(Ipv6Addr::from(u128::from(address) & !u128::from(u64::MAX)))
        }
        ipv4 => ipv4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> Option<IpAddr> {
        Some(text.parse().unwrap())
    }

    fn wait(limits: &AuthLimits, client: &str, now: Instant) -> Duration {
        match limits.take(ip(client), now) {
            Err(AuthenticationError::TooManyAttempts { retry_after }) => retry_after,
            other => panic!("refused expected: {other:?}"),
        }
    }

    #[test]
    fn ten_requests_at_once_then_one_every_six_seconds() {
        let limits = AuthLimits::new(AUTH_PACE);
        let first = Instant::now();
        let at = |secs: u64| first + Duration::from_secs(secs);

        for _ in 0..10 {
            limits.take(ip("203.0.113.7"), first).unwrap();
        }
        assert_eq!(wait(&limits, "203.0.113.7", first), Duration::from_secs(6));
        assert_eq!(wait(&limits, "203.0.113.7", at(5)), Duration::from_secs(1));
        limits.take(ip("203.0.113.7"), at(6)).unwrap();
        assert_eq!(
            wait(&limits, "203.0.113.7", at(6)),
            Duration::from_secs(6),
            "a refused request doesn't count"
        );
        limits.take(ip("203.0.113.7"), at(12)).unwrap();

        for _ in 0..10 {
            limits.take(ip("203.0.113.7"), at(72)).unwrap();
        }
        assert_eq!(
            wait(&limits, "203.0.113.7", at(72)),
            Duration::from_secs(6),
            "a minute of quiet gives the whole ten back"
        );
    }

    #[test]
    fn each_ipv4_address_is_a_client_of_its_own() {
        let limits = AuthLimits::new(AUTH_PACE);
        let now = Instant::now();
        for _ in 0..10 {
            limits.take(ip("203.0.113.7"), now).unwrap();
        }
        wait(&limits, "203.0.113.7", now);

        limits.take(ip("203.0.113.8"), now).unwrap();
        assert_eq!(
            wait(&limits, "::ffff:203.0.113.7", now),
            Duration::from_secs(6),
            "an IPv4 address arriving IPv4-mapped is the same client"
        );
    }

    #[test]
    fn an_ipv6_client_is_its_64_so_changing_address_inside_it_doesnt_help() {
        let limits = AuthLimits::new(AUTH_PACE);
        let now = Instant::now();
        for host in 0..10 {
            limits
                .take(ip(&format!("2001:db8:0:1::{host:x}")), now)
                .unwrap();
        }
        wait(&limits, "2001:db8:0:1:ffff:ffff:ffff:ffff", now);

        limits.take(ip("2001:db8:0:2::1"), now).unwrap();
        limits.take(ip("2001:db8:1:1::1"), now).unwrap();
        assert_eq!(limits.clients(), 3);
    }

    #[test]
    fn clones_count_together() {
        let limits = AuthLimits::new(AUTH_PACE);
        let shared = limits.clone();
        let now = Instant::now();
        for _ in 0..5 {
            limits.take(ip("203.0.113.7"), now).unwrap();
            shared.take(ip("203.0.113.7"), now).unwrap();
        }
        wait(&shared, "203.0.113.7", now);
    }

    #[test]
    fn without_an_address_the_request_is_refused_while_limits_are_on() {
        let now = Instant::now();
        assert!(matches!(
            AuthLimits::new(AUTH_PACE).take(None, now),
            Err(AuthenticationError::NoClientAddress)
        ));

        let off = AuthLimits::off();
        for _ in 0..100 {
            off.take(None, now).unwrap();
            off.take(ip("203.0.113.7"), now).unwrap();
        }
    }

    #[test]
    fn a_sweep_forgets_only_the_clients_back_to_new() {
        let limits = AuthLimits::new(AUTH_PACE);
        let first = Instant::now();
        let at = |secs: u64| first + Duration::from_secs(secs);
        limits.take(ip("203.0.113.7"), first).unwrap();
        for _ in 0..10 {
            limits.take(ip("203.0.113.8"), first).unwrap();
        }

        limits.sweep(at(6));
        assert_eq!(limits.clients(), 1, "one request is paid off after 6 s");
        limits.sweep(at(59));
        assert_eq!(limits.clients(), 1, "ten take a minute");
        limits.sweep(at(60));
        assert_eq!(limits.clients(), 0);
        for _ in 0..10 {
            limits.take(ip("203.0.113.8"), at(60)).unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_server_sweeps_every_minute() {
        let limits = AuthLimits::new(AUTH_PACE);
        let start = tokio::time::Instant::now().into_std();
        limits.take(ip("203.0.113.7"), start).unwrap();
        let sweeping = tokio::spawn(limits.clone().sweep_every(SWEEP_INTERVAL));

        tokio::time::sleep(Duration::from_secs(59)).await;
        assert_eq!(
            limits.clients(),
            1,
            "paid off at 6 s, but no sweep since the first"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(limits.clients(), 0);
        sweeping.abort();
    }
}
