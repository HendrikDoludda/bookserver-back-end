//! Who may sign up once the first account exists: someone with an admin's invite — one sign-up
//! within its seven days — or anyone, while an admin has opened sign-up.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use rusqlite::Connection;

use crate::{
    data_models::users_model::{NewInvite, OpenInvite, SignUpSettings},
    database_related_scripts::{
        db::convert_system_time_to_unix_time, db_invites, db_sign_up_settings, db_users,
    },
    db::Database,
    error_types::{AppErrors, AuthenticationError},
    models::Invite,
    routes::{
        auth::hash_token,
        email_codes::{code_of_length, normalize_code},
    },
};

// Pasted rather than typed, so it can be long: 16 characters of the code alphabet are 79 bits,
// enough that a fast hash keeps the stored code safe and can be looked up directly.
const INVITE_CODE_LENGTH: usize = 16;
pub const INVITE_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What lets a sign-up in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// The server's first account, which needs the setup code instead.
    First,
    /// Sign-up is open to everyone.
    Open,
    /// The open invite with this id.
    Invited(i64),
}

/// The hash an invite code is kept and looked up by, typed any way `normalize_code` accepts;
/// `None` for a code left empty.
pub fn invite_hash(code: Option<&str>) -> Option<String> {
    let code = normalize_code(code?);
    (!code.is_empty()).then(|| hash_token(&code))
}

/// Whether a sign-up with the invite `invite_hash` gets in at `now`: checked before the name and
/// the address are looked at, so a stranger without an invite learns nothing about either. A
/// given invite must be open even while sign-up is.
pub fn admission(
    conn: &Connection,
    invite_hash: Option<&str>,
    now: i64,
) -> Result<Admission, AppErrors> {
    if !db_users::any_exists(conn)? {
        return Ok(Admission::First);
    }
    if let Some(hash) = invite_hash {
        return db_invites::open_with_code(conn, hash, now)?
            .map(Admission::Invited)
            .ok_or_else(|| AuthenticationError::InvalidInvite.into());
    }
    if db_sign_up_settings::is_open(conn)? {
        return Ok(Admission::Open);
    }
    Err(AuthenticationError::InviteRequired.into())
}

/// A new invite from `admin_id`, open for `INVITE_LIFETIME` from `now`; its code is in this
/// answer only. The invites that ran out unused go first.
pub async fn create_invite(
    db: Arc<Database>,
    admin_id: i64,
    now: SystemTime,
) -> Result<NewInvite, AppErrors> {
    let code = code_of_length(INVITE_CODE_LENGTH);
    let invite = Invite {
        code_hash: hash_token(&code),
        created_by: admin_id,
        created_at: now,
        expires_at: now + INVITE_LIFETIME,
        used_by: None,
    };
    let expires_at = convert_system_time_to_unix_time(invite.expires_at);
    let id = db
        .transact(move |conn| {
            db_invites::drop_expired(conn, convert_system_time_to_unix_time(now))?;
            Ok(Database::insert_with_connection(conn, &invite)?)
        })
        .await?;
    Ok(NewInvite {
        id,
        code,
        expires_at,
    })
}

/// The invites still open at `now`, newest first.
pub async fn open_invites(
    db: Arc<Database>,
    now: SystemTime,
) -> Result<Vec<OpenInvite>, AppErrors> {
    let now = convert_system_time_to_unix_time(now);
    db.read(move |conn| Ok(db_invites::open(conn, now)?)).await
}

/// Withdraws an invite nobody signed up with yet; 404 `invite_not_found` for any other id.
pub async fn withdraw_invite(db: Arc<Database>, invite_id: i64) -> Result<(), AppErrors> {
    let withdrawn = db
        .transact(move |conn| Ok(db_invites::withdraw(conn, invite_id)?))
        .await?;
    if !withdrawn {
        return Err(AuthenticationError::InviteNotFound.into());
    }
    Ok(())
}

pub async fn sign_up_settings(db: Arc<Database>) -> Result<SignUpSettings, AppErrors> {
    let open = db
        .read(|conn| Ok(db_sign_up_settings::is_open(conn)?))
        .await?;
    Ok(SignUpSettings { open })
}

/// Opens sign-up to everyone, or closes it to all but invites; answers the settings now.
pub async fn set_sign_up_settings(
    db: Arc<Database>,
    settings: SignUpSettings,
) -> Result<SignUpSettings, AppErrors> {
    let open = settings.open;
    db.transact(move |conn| Ok(db_sign_up_settings::set_open(conn, open)?))
        .await?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{insert_user, TempDatabase};

    const NOW: i64 = 1_800_000_000;

    fn at(secs: i64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs as u64)
    }

    fn admit(temp: &TempDatabase, code: Option<&str>, now: i64) -> Result<Admission, AppErrors> {
        let hash = invite_hash(code);
        temp.db
            .read_now(|conn| admission(conn, hash.as_deref(), now))
    }

    fn key_of(result: Result<Admission, AppErrors>) -> &'static str {
        match result {
            Err(AppErrors::Authentication(AuthenticationError::InviteRequired)) => {
                "invite_required"
            }
            Err(AppErrors::Authentication(AuthenticationError::InvalidInvite)) => "invalid_invite",
            other => panic!("refusal expected: {other:?}"),
        }
    }

    fn set_open(temp: &TempDatabase, open: bool) {
        temp.db
            .setup_new_transaction(|conn| Ok(db_sign_up_settings::set_open(conn, open)?))
            .unwrap();
    }

    fn admin(temp: &TempDatabase) -> i64 {
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "carol")))
            .unwrap()
    }

    #[tokio::test]
    async fn an_invite_code_is_16_characters_kept_only_as_its_hash_for_7_days() {
        let temp = TempDatabase::open();
        let carol = admin(&temp);

        let invite = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();

        assert_eq!(invite.code.len(), 16);
        assert_eq!(invite.code, normalize_code(&invite.code));
        assert_eq!(invite.expires_at, NOW + 7 * 24 * 60 * 60);
        let stored: (String, i64, i64, Option<i64>) = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT code_hash, created_by, created_at, used_by FROM invites",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, (hash_token(&invite.code), carol, NOW, None));
        let other = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        assert_ne!(other.code, invite.code);
    }

    #[tokio::test]
    async fn the_first_account_needs_no_invite_and_later_ones_need_one_while_sign_up_is_closed() {
        let temp = TempDatabase::open();
        assert_eq!(admit(&temp, None, NOW).unwrap(), Admission::First);
        assert_eq!(
            admit(&temp, Some("NOPE"), NOW).unwrap(),
            Admission::First,
            "no account, so no invite can exist"
        );

        let carol = admin(&temp);
        assert_eq!(key_of(admit(&temp, None, NOW)), "invite_required");
        assert_eq!(
            key_of(admit(&temp, Some(" - "), NOW)),
            "invite_required",
            "an empty code is none"
        );

        let invite = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        let typed = invite.code.to_lowercase();
        let typed = format!("{}-{} ", &typed[..8], &typed[8..]);
        assert_eq!(
            admit(&temp, Some(&typed), NOW).unwrap(),
            Admission::Invited(invite.id),
            "typed in any case, with a dash and a space"
        );
        assert_eq!(
            key_of(admit(&temp, Some("WRONGCODE"), NOW)),
            "invalid_invite"
        );
    }

    #[tokio::test]
    async fn an_open_sign_up_lets_anyone_in_but_still_checks_a_given_invite() {
        let temp = TempDatabase::open();
        admin(&temp);
        set_open(&temp, true);

        assert_eq!(admit(&temp, None, NOW).unwrap(), Admission::Open);
        assert_eq!(
            key_of(admit(&temp, Some("WRONGCODE"), NOW)),
            "invalid_invite"
        );

        set_open(&temp, false);
        assert_eq!(key_of(admit(&temp, None, NOW)), "invite_required");
    }

    #[tokio::test]
    async fn an_invite_works_until_it_expires_is_used_or_withdrawn() {
        let temp = TempDatabase::open();
        let carol = admin(&temp);
        let expiring = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        let end = expiring.expires_at;
        assert!(admit(&temp, Some(&expiring.code), end - 1).is_ok());
        assert_eq!(
            key_of(admit(&temp, Some(&expiring.code), end)),
            "invalid_invite"
        );

        let used = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        let dave = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "dave")))
            .unwrap();
        let first_use = temp
            .db
            .setup_new_transaction(|conn| Ok(db_invites::use_up(conn, used.id, dave, NOW)?))
            .unwrap();
        assert!(first_use);
        let second_use = temp
            .db
            .setup_new_transaction(|conn| Ok(db_invites::use_up(conn, used.id, carol, NOW)?))
            .unwrap();
        assert!(!second_use, "one sign-up per invite");
        assert_eq!(
            key_of(admit(&temp, Some(&used.code), NOW)),
            "invalid_invite"
        );

        let withdrawn = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        withdraw_invite(Arc::clone(&temp.db), withdrawn.id)
            .await
            .unwrap();
        assert_eq!(
            key_of(admit(&temp, Some(&withdrawn.code), NOW)),
            "invalid_invite"
        );
    }

    #[tokio::test]
    async fn the_list_shows_open_invites_newest_first_and_only_those_can_be_withdrawn() {
        let temp = TempDatabase::open();
        let carol = admin(&temp);
        let old = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        let new = create_invite(Arc::clone(&temp.db), carol, at(NOW + 60))
            .await
            .unwrap();
        let used = create_invite(Arc::clone(&temp.db), carol, at(NOW + 120))
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(move |conn| {
                let dave = insert_user(conn, "dave");
                Ok(db_invites::use_up(conn, used.id, dave, NOW + 120)?)
            })
            .unwrap();

        let listed = open_invites(Arc::clone(&temp.db), at(NOW + 120))
            .await
            .unwrap();
        let summary: Vec<(i64, &str, i64, i64)> = listed
            .iter()
            .map(|invite| {
                (
                    invite.id,
                    invite.created_by.as_str(),
                    invite.created_at,
                    invite.expires_at,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (new.id, "carol", NOW + 60, new.expires_at),
                (old.id, "carol", NOW, old.expires_at)
            ]
        );
        let later = at(old.expires_at);
        assert_eq!(
            open_invites(Arc::clone(&temp.db), later)
                .await
                .unwrap()
                .len(),
            1,
            "the expired one is left out"
        );

        for id in [used.id, 999] {
            assert!(matches!(
                withdraw_invite(Arc::clone(&temp.db), id).await,
                Err(AppErrors::Authentication(
                    AuthenticationError::InviteNotFound
                ))
            ));
        }
        withdraw_invite(Arc::clone(&temp.db), old.id).await.unwrap();
        assert!(matches!(
            withdraw_invite(Arc::clone(&temp.db), old.id).await,
            Err(AppErrors::Authentication(
                AuthenticationError::InviteNotFound
            ))
        ));
    }

    #[tokio::test]
    async fn making_an_invite_drops_the_ones_that_ran_out_unused() {
        let temp = TempDatabase::open();
        let carol = admin(&temp);
        let old = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        let used = create_invite(Arc::clone(&temp.db), carol, at(NOW))
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(move |conn| {
                let dave = insert_user(conn, "dave");
                Ok(db_invites::use_up(conn, used.id, dave, NOW)?)
            })
            .unwrap();

        create_invite(Arc::clone(&temp.db), carol, at(old.expires_at))
            .await
            .unwrap();

        let ids: Vec<i64> = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .prepare("SELECT id FROM invites ORDER BY id")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            ids.len(),
            2,
            "the used one stays, as the record of who signed up with it"
        );
        assert!(!ids.contains(&old.id));
        assert!(ids.contains(&used.id));
    }

    #[tokio::test]
    async fn sign_up_is_closed_until_an_admin_opens_it() {
        let temp = TempDatabase::open();
        assert!(!sign_up_settings(Arc::clone(&temp.db)).await.unwrap().open);

        let answer = set_sign_up_settings(Arc::clone(&temp.db), SignUpSettings { open: true })
            .await
            .unwrap();
        assert!(answer.open);
        assert!(sign_up_settings(Arc::clone(&temp.db)).await.unwrap().open);

        set_sign_up_settings(Arc::clone(&temp.db), SignUpSettings { open: false })
            .await
            .unwrap();
        assert!(!sign_up_settings(Arc::clone(&temp.db)).await.unwrap().open);
    }
}
