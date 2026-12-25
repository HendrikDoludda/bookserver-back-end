use serde::Serialize;

/// The API versions a server serves: an app built for one from `oldest` to `current` works with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ApiVersions {
    pub current: u32,
    pub oldest: u32,
}

impl ApiVersions {
    /// What this server serves; ARCHITECTURE.md says when each number rises.
    pub const SERVED: ApiVersions = ApiVersions {
        current: 22,
        oldest: 1,
    };
}

// Checked as the server builds: an `oldest` of 0 or above `current` would turn every app away.
const _: () = assert!(
    ApiVersions::SERVED.oldest >= 1 && ApiVersions::SERVED.oldest <= ApiVersions::SERVED.current
);

/// `GET /api/v1/server`: what answers at this address.
#[derive(Debug, Serialize)]
pub struct ServerInfo {
    /// Always `bookserver`: an app reads it as having found one.
    pub name: &'static str,
    pub api: ApiVersions,
    /// The release version, for a signed-in caller only: to anyone else it would name the known
    /// flaws to try.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<&'static str>,
}
