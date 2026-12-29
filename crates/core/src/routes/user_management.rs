//! Account management by an admin: listing the users, changing a user's role, marking an email
//! verified, disabling and deleting an account, handing over a password reset code, and turning
//! two-factor authentication off — the last four never on the admin's own account.

use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
    time::SystemTime,
};

use rusqlite::Connection;

use crate::{
    data_models::users_model::{HandedResetCode, LibraryAccess, UserChanges, UserSummary},
    database_related_scripts::db_library_access,
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, AuthenticationError, DatabaseError},
    models::{
        CodePurpose, LibraryMetadata, QuerySeparator, Role, TOTPDatabaseColumns,
        UserDatabaseColumns, UserMetadata, WithId, TOTP,
    },
    routes::{
        auth::{end_all_sessions, hash_secret},
        email_codes::{generate_code, save_handed_code},
        login::has_totp,
        totp_management::delete_recovery_codes,
    },
};

/// Every account, in id order.
pub async fn all_users(db: Arc<Database>) -> Result<Vec<WithId<UserSummary>>, AppErrors> {
    db.read(|conn| {
        let users = Database::get_all_entries_with_connection::<UserMetadata>(conn)?;
        let two_factor = with_two_factor(conn)?;
        Ok(users
            .into_iter()
            .map(|row| {
                let on = two_factor.contains(&row.data.user_id);
                summary(row.data, on)
            })
            .collect())
    })
    .await
}

/// Applies an admin's changes to one account and answers it as it is now. Only marking an email
/// verified is allowed, not the reverse, and the last enabled admin can't be made a member.
pub async fn change_user(
    db: Arc<Database>,
    user_id: i64,
    changes: UserChanges,
) -> Result<WithId<UserSummary>, AppErrors> {
    let UserChanges {
        role,
        email_verified,
    } = changes;
    let nothing_to_change = role.is_none() && email_verified.is_none();
    if nothing_to_change || email_verified == Some(false) {
        return Err(AppErrors::InvalidRequest);
    }

    db.transact(move |conn| {
        let user = Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
        if let Some(role) = role {
            // Counted inside the write lock: of two demotions at once, the second sees the first.
            if is_enabled_admin(&user) && role != Role::Admin && enabled_admin_count(conn)? == 1 {
                return Err(AuthenticationError::LastAdmin.into());
            }
            Database::update_value_with_connection::<UserMetadata>(
                conn,
                UserDatabaseColumns::Role,
                &role,
                user_id,
            )?;
        }
        if email_verified == Some(true) {
            Database::update_value_with_connection::<UserMetadata>(
                conn,
                UserDatabaseColumns::EmailVerified,
                &true,
                user_id,
            )?;
        }
        Ok(summary_of(conn, user_id)?)
    })
    .await
}

/// Disables the account `user_id` for the admin `admin_id`, or enables it again, and answers it
/// as it is now. Disabling ends its sessions and its logins waiting for a code at once; an account
/// disabled already keeps its first time. 409 `own_account` for the admin's own.
pub async fn set_disabled(
    db: Arc<Database>,
    admin_id: i64,
    user_id: i64,
    disabled: bool,
    now: SystemTime,
) -> Result<WithId<UserSummary>, AppErrors> {
    not_own(admin_id, user_id)?;
    db.transact(move |conn| {
        let user = Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
        if disabled {
            if user.disabled_at.is_none() {
                Database::update_value_with_connection::<UserMetadata>(
                    conn,
                    UserDatabaseColumns::DisabledAt,
                    &convert_system_time_to_unix_time(now),
                    user_id,
                )?;
            }
            end_all_sessions(conn, user_id)?;
        } else {
            Database::update_value_with_connection::<UserMetadata>(
                conn,
                UserDatabaseColumns::DisabledAt,
                &None::<i64>,
                user_id,
            )?;
        }
        Ok(summary_of(conn, user_id)?)
    })
    .await
}

/// Deletes the account `user_id` for the admin `admin_id`, and with it everything that hangs on
/// it: every table that references `users` cascades. 409 `own_account` for the admin's own.
pub async fn delete_user(db: Arc<Database>, admin_id: i64, user_id: i64) -> Result<(), AppErrors> {
    not_own(admin_id, user_id)?;
    db.transact(move |conn| {
        Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
        Database::remove_entry_with_connection::<UserMetadata>(conn, user_id)?;
        Ok(())
    })
    .await
}

/// A fresh password reset code for the account `user_id`, for the admin `admin_id` to hand over:
/// it replaces the account's earlier one, lasts 24 hours and is redeemed as a mailed one is, but
/// is never mailed, and the account's mail counters stay as they are. 409 `own_account` for the
/// admin's own.
pub async fn hand_out_reset_code(
    db: Arc<Database>,
    admin_id: i64,
    user_id: i64,
    now: SystemTime,
) -> Result<HandedResetCode, AppErrors> {
    not_own(admin_id, user_id)?;
    let code = generate_code();
    let code_hash = hash_secret(code.clone()).await?;
    let stored = db
        .transact(move |conn| {
            Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
            Ok(save_handed_code(
                conn,
                user_id,
                CodePurpose::ResetPassword,
                code_hash,
                now,
            )?)
        })
        .await?;
    Ok(HandedResetCode {
        code,
        expires_at: convert_system_time_to_unix_time(stored.expires_at),
    })
}

/// Turns two-factor authentication off for the account `user_id`, for the admin `admin_id`: its
/// TOTP setup, its recovery codes, its sessions and its logins waiting for a code go, as when its
/// owner turns it off. Answers the account as it is now, and whether two-factor was on, which its
/// owner is told of. 409 `own_account` for the admin's own.
pub async fn remove_two_factor(
    db: Arc<Database>,
    admin_id: i64,
    user_id: i64,
) -> Result<(WithId<UserSummary>, bool), AppErrors> {
    not_own(admin_id, user_id)?;
    db.transact(move |conn| {
        Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
        let was_on = has_totp(conn, user_id)?;
        Database::remove_entry_with_connection::<TOTP>(conn, user_id)?;
        delete_recovery_codes(conn, user_id)?;
        end_all_sessions(conn, user_id)?;
        Ok((summary_of(conn, user_id)?, was_on))
    })
    .await
}

/// Which libraries the account `user_id` sees, as an admin set it; 404 for an unknown account.
pub async fn library_access(db: Arc<Database>, user_id: i64) -> Result<LibraryAccess, AppErrors> {
    db.read(move |conn| Ok(db_library_access::find(conn, user_id)?))
        .await
}

/// Replaces which libraries the account `user_id` sees and answers it as stored: the ones named are
/// kept while `all` is on, for when it goes off again. 400 `invalid_request` for an unknown
/// library, 404 for an unknown account.
pub async fn replace_library_access(
    db: Arc<Database>,
    user_id: i64,
    access: LibraryAccess,
) -> Result<LibraryAccess, AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
        let named: BTreeSet<i64> = access.library_ids.into_iter().collect();
        let known: HashSet<i64> =
            Database::get_all_entries_with_connection::<LibraryMetadata>(conn)?
                .into_iter()
                .map(|library| library.id)
                .collect();
        if !named.iter().all(|id| known.contains(id)) {
            return Err(AppErrors::InvalidRequest);
        }
        db_library_access::replace(conn, user_id, access.all, &named)?;
        Ok(db_library_access::find(conn, user_id)?)
    })
    .await
}

/// 409 `own_account` when the admin's change names their own account.
fn not_own(admin_id: i64, user_id: i64) -> Result<(), AuthenticationError> {
    if admin_id == user_id {
        return Err(AuthenticationError::OwnAccount);
    }
    Ok(())
}

fn is_enabled_admin(user: &UserMetadata) -> bool {
    user.role == Role::Admin && user.disabled_at.is_none()
}

fn enabled_admin_count(conn: &Connection) -> Result<usize, DatabaseError> {
    let admins = Database::search_for_multiple_rows_with_connection::<UserMetadata>(
        conn,
        &[UserDatabaseColumns::Role],
        &[&Role::Admin],
        QuerySeparator::And,
    )?;
    Ok(admins
        .iter()
        .filter(|admin| is_enabled_admin(admin))
        .count())
}

/// The ids of the accounts with two-factor authentication on.
fn with_two_factor(conn: &Connection) -> Result<HashSet<i64>, DatabaseError> {
    let setups = Database::search_for_multiple_rows_with_connection::<TOTP>(
        conn,
        &[TOTPDatabaseColumns::Confirmed],
        &[&true],
        QuerySeparator::And,
    )?;
    Ok(setups.into_iter().map(|setup| setup.user_id).collect())
}

/// The account `user_id` as an admin sees it.
pub(crate) fn summary_of(
    conn: &Connection,
    user_id: i64,
) -> Result<WithId<UserSummary>, DatabaseError> {
    let user = Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
    Ok(summary(user, has_totp(conn, user_id)?))
}

/// The account without its password hash; `two_factor` says whether two-factor is on.
fn summary(user: UserMetadata, two_factor: bool) -> WithId<UserSummary> {
    WithId {
        id: user.user_id,
        data: UserSummary {
            username: user.username,
            email: user.email,
            email_verified: user.email_verified,
            role: user.role,
            created_at: convert_system_time_to_unix_time(user.created_at),
            last_login: user.last_login.map(convert_system_time_to_unix_time),
            disabled: user.disabled_at.is_some(),
            two_factor,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    use rusqlite::params;

    use super::*;
    use crate::{
        data_models::authentication_model::{LoginRequest, LoginResponse},
        routes::{auth::hash_secret, login::log_in},
        test_support::{insert_user, TempDatabase},
    };

    fn add_user(temp: &TempDatabase, username: &str, role: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                let user = insert_user(conn, username);
                conn.execute(
                    "UPDATE users SET role = ?1 WHERE id = ?2",
                    params![role, user],
                )
                .unwrap();
                Ok(user)
            })
            .unwrap()
    }

    fn role_of(temp: &TempDatabase, user_id: i64) -> String {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT role FROM users WHERE id = ?1", [user_id], |row| {
                        row.get(0)
                    })
                    .unwrap())
            })
            .unwrap()
    }

    fn changes(role: Option<Role>, email_verified: Option<bool>) -> UserChanges {
        UserChanges {
            role,
            email_verified,
        }
    }

    async fn change(
        temp: &TempDatabase,
        user_id: i64,
        role: Option<Role>,
        email_verified: Option<bool>,
    ) -> Result<WithId<UserSummary>, AppErrors> {
        change_user(Arc::clone(&temp.db), user_id, changes(role, email_verified)).await
    }

    fn is_last_admin<T>(result: &Result<T, AppErrors>) -> bool {
        matches!(
            result,
            Err(AppErrors::Authentication(AuthenticationError::LastAdmin))
        )
    }

    #[tokio::test]
    async fn the_list_has_every_user_in_id_order() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");

        let users = all_users(Arc::clone(&temp.db)).await.unwrap();

        let listed: Vec<(i64, &str, &str, Role, bool)> = users
            .iter()
            .map(|user| {
                (
                    user.id,
                    user.data.username.as_str(),
                    user.data.email.as_str(),
                    user.data.role,
                    user.data.email_verified,
                )
            })
            .collect();
        assert_eq!(
            listed,
            vec![
                (alice, "alice", "alice@example.com", Role::Admin, false),
                (bob, "bob", "bob@example.com", Role::Member, false),
            ]
        );
        assert!(users.iter().all(|user| user.data.last_login.is_none()));
    }

    #[tokio::test]
    async fn a_member_is_made_admin_and_member_again() {
        let temp = TempDatabase::open();
        add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");

        let promoted = change(&temp, bob, Some(Role::Admin), None).await.unwrap();
        assert_eq!(promoted.id, bob);
        assert_eq!(promoted.data.role, Role::Admin);
        assert_eq!(role_of(&temp, bob), "admin");

        let demoted = change(&temp, bob, Some(Role::Member), None).await.unwrap();
        assert_eq!(demoted.data.role, Role::Member);
        assert_eq!(role_of(&temp, bob), "member");
    }

    #[tokio::test]
    async fn the_last_admin_stays_an_admin() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "admin");

        change(&temp, bob, Some(Role::Member), None).await.unwrap();

        let refused = change(&temp, alice, Some(Role::Member), None).await;
        assert!(is_last_admin(&refused));
        assert_eq!(role_of(&temp, alice), "admin");
        // Admin again is no demotion, so the last admin may be "changed" to admin.
        change(&temp, alice, Some(Role::Admin), None).await.unwrap();
    }

    #[tokio::test]
    async fn of_two_parallel_demotions_of_the_only_two_admins_exactly_one_wins() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "admin");

        let (a, b) = tokio::join!(
            change(&temp, alice, Some(Role::Member), None),
            change(&temp, bob, Some(Role::Member), None),
        );

        assert_eq!([a.is_ok(), b.is_ok()].iter().filter(|ok| **ok).count(), 1);
        assert!(is_last_admin(&a) || is_last_admin(&b));
        let admins = [role_of(&temp, alice), role_of(&temp, bob)]
            .iter()
            .filter(|role| *role == "admin")
            .count();
        assert_eq!(admins, 1);
    }

    #[tokio::test]
    async fn an_email_marked_verified_lets_the_user_log_in() {
        let temp = TempDatabase::open();
        add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");
        let hash = hash_secret("correct horse battery".to_string())
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                    params![hash, bob],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let login = || {
            let request = LoginRequest {
                username_or_email: "bob".to_string(),
                password: "correct horse battery".to_string(),
                device_name: "phone".to_string(),
                device_id: None,
                platform: "ios".to_string(),
            };
            log_in(Arc::clone(&temp.db), request, SystemTime::now())
        };
        assert!(matches!(
            login().await,
            Err(AppErrors::Authentication(
                AuthenticationError::EmailNotVerified
            ))
        ));

        let verified = change(&temp, bob, None, Some(true)).await.unwrap();

        assert!(verified.data.email_verified);
        assert!(matches!(login().await, Ok(LoginResponse::Ok(_))));
    }

    #[tokio::test]
    async fn no_change_or_an_unverified_flag_is_refused_before_anything_is_written() {
        let temp = TempDatabase::open();
        add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");

        for (role, email_verified) in [
            (None, None),
            (None, Some(false)),
            (Some(Role::Admin), Some(false)),
        ] {
            let result = change(&temp, bob, role, email_verified).await;
            assert!(
                matches!(result, Err(AppErrors::InvalidRequest)),
                "{role:?} {email_verified:?}"
            );
        }
        assert_eq!(role_of(&temp, bob), "member", "the role stays as it was");
    }

    #[tokio::test]
    async fn an_unknown_user_is_not_found() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");

        let result = change(&temp, alice + 1, Some(Role::Admin), None).await;

        assert!(matches!(
            result,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
    }

    const PASSWORD: &str = "correct horse battery";

    /// Gives `user_id` the password [`PASSWORD`] and a verified email, so they can log in.
    async fn can_log_in(temp: &TempDatabase, user_id: i64) {
        let hash = hash_secret(PASSWORD.to_string()).await.unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE users SET password_hash = ?1, email_verified = 1 WHERE id = ?2",
                    params![hash, user_id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    async fn login(
        temp: &TempDatabase,
        username: &str,
        password: &str,
    ) -> Result<LoginResponse, AppErrors> {
        let request = LoginRequest {
            username_or_email: username.to_string(),
            password: password.to_string(),
            device_name: "phone".to_string(),
            device_id: None,
            platform: "ios".to_string(),
        };
        log_in(Arc::clone(&temp.db), request, SystemTime::now()).await
    }

    fn rows_of(temp: &TempDatabase, table: &str, user_id: i64) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table} WHERE user_id = ?1");
        temp.db
            .read_now(move |conn| Ok(conn.query_row(&sql, [user_id], |row| row.get(0)).unwrap()))
            .unwrap()
    }

    /// A login of `user_id` waiting for its TOTP code.
    fn add_challenge(temp: &TempDatabase, user_id: i64) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO login_challenges (user_id, token_hashed, expires_at, device_id, \
                     device_name, platform) VALUES (?1, ?2, 4000000000, 'tablet', 'tablet', 'ios')",
                    params![user_id, format!("challenge {user_id}")],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    /// A confirmed TOTP setup for `user_id`, with two recovery codes.
    fn add_two_factor(temp: &TempDatabase, user_id: i64) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO totp (user_id, authentication_secret, confirmed) \
                     VALUES (?1, 'sealed', 1)",
                    [user_id],
                )
                .unwrap();
                for code in ["one", "two"] {
                    conn.execute(
                        "INSERT INTO recovery_codes (user_id, code_hash) VALUES (?1, ?2)",
                        params![user_id, format!("{code} {user_id}")],
                    )
                    .unwrap();
                }
                Ok(())
            })
            .unwrap();
    }

    fn disabled_at(temp: &TempDatabase, user_id: i64) -> Option<i64> {
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT disabled_at FROM users WHERE id = ?1",
                        [user_id],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    fn is_disabled<T>(result: &Result<T, AppErrors>) -> bool {
        matches!(
            result,
            Err(AppErrors::Authentication(
                AuthenticationError::AccountDisabled
            ))
        )
    }

    fn is_own<T>(result: &Result<T, AppErrors>) -> bool {
        matches!(
            result,
            Err(AppErrors::Authentication(AuthenticationError::OwnAccount))
        )
    }

    #[tokio::test]
    async fn a_disabled_account_is_signed_out_at_once_and_refused_after_its_password_until_enabled()
    {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");
        let carol = add_user(&temp, "carol", "member");
        for user in [bob, carol] {
            can_log_in(&temp, user).await;
            login(&temp, if user == bob { "bob" } else { "carol" }, PASSWORD)
                .await
                .unwrap();
            add_challenge(&temp, user);
        }
        let first = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let disabled = set_disabled(Arc::clone(&temp.db), alice, bob, true, first)
            .await
            .unwrap();

        assert_eq!(disabled.id, bob);
        assert!(disabled.data.disabled);
        assert_eq!(
            (
                rows_of(&temp, "sessions", bob),
                rows_of(&temp, "login_challenges", bob)
            ),
            (0, 0),
            "signed out, and no login waits for a code"
        );
        assert_eq!(
            (
                rows_of(&temp, "sessions", carol),
                rows_of(&temp, "login_challenges", carol)
            ),
            (1, 1),
            "carol stays signed in"
        );
        assert!(is_disabled(&login(&temp, "bob", PASSWORD).await));
        assert!(
            matches!(
                login(&temp, "bob", "wrong password").await,
                Err(AppErrors::Authentication(
                    AuthenticationError::IncorrectCredentials(_)
                ))
            ),
            "only the right password learns the account is disabled"
        );
        assert_eq!(rows_of(&temp, "sessions", bob), 0);

        set_disabled(
            Arc::clone(&temp.db),
            alice,
            bob,
            true,
            first + Duration::from_secs(60),
        )
        .await
        .unwrap();
        assert_eq!(
            disabled_at(&temp, bob),
            Some(1_700_000_000),
            "keeps its first time"
        );

        let enabled = set_disabled(Arc::clone(&temp.db), alice, bob, false, SystemTime::now())
            .await
            .unwrap();
        assert!(!enabled.data.disabled);
        assert_eq!(disabled_at(&temp, bob), None);
        assert!(matches!(
            login(&temp, "bob", PASSWORD).await,
            Ok(LoginResponse::Ok(_))
        ));
    }

    #[tokio::test]
    async fn a_disabled_account_with_two_factor_is_refused_before_any_code_is_asked() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");
        can_log_in(&temp, bob).await;
        add_two_factor(&temp, bob);
        assert!(matches!(
            login(&temp, "bob", PASSWORD).await,
            Ok(LoginResponse::TotpRequired { .. })
        ));

        set_disabled(Arc::clone(&temp.db), alice, bob, true, SystemTime::now())
            .await
            .unwrap();

        assert!(is_disabled(&login(&temp, "bob", PASSWORD).await));
        assert_eq!(rows_of(&temp, "login_challenges", bob), 0);
    }

    #[tokio::test]
    async fn an_admin_changes_none_of_this_on_their_own_account() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        add_user(&temp, "bob", "admin");
        can_log_in(&temp, alice).await;
        login(&temp, "alice", PASSWORD).await.unwrap();
        add_two_factor(&temp, alice);
        let db = || Arc::clone(&temp.db);
        let now = SystemTime::now();

        assert!(is_own(&set_disabled(db(), alice, alice, true, now).await));
        assert!(is_own(&set_disabled(db(), alice, alice, false, now).await));
        assert!(is_own(&delete_user(db(), alice, alice).await));
        assert!(is_own(&hand_out_reset_code(db(), alice, alice, now).await));
        assert!(is_own(&remove_two_factor(db(), alice, alice).await));

        assert_eq!(disabled_at(&temp, alice), None);
        assert_eq!(
            (
                rows_of(&temp, "sessions", alice),
                rows_of(&temp, "totp", alice),
                rows_of(&temp, "recovery_codes", alice),
                rows_of(&temp, "email_codes", alice),
            ),
            (1, 1, 2, 0)
        );
    }

    #[tokio::test]
    async fn an_account_that_does_not_exist_is_not_found() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let unknown = alice + 100;
        let db = || Arc::clone(&temp.db);
        let now = SystemTime::now();
        let not_found = |result: Result<(), AppErrors>| {
            matches!(
                result,
                Err(AppErrors::Database(DatabaseError::EntryNotFound))
            )
        };

        assert!(not_found(
            set_disabled(db(), alice, unknown, true, now)
                .await
                .map(|_| ())
        ));
        assert!(not_found(
            set_disabled(db(), alice, unknown, false, now)
                .await
                .map(|_| ())
        ));
        assert!(not_found(delete_user(db(), alice, unknown).await));
        assert!(not_found(
            hand_out_reset_code(db(), alice, unknown, now)
                .await
                .map(|_| ())
        ));
        assert!(not_found(
            remove_two_factor(db(), alice, unknown).await.map(|_| ())
        ));
    }

    #[tokio::test]
    async fn only_enabled_admins_count_as_the_last_admin() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let carol = add_user(&temp, "carol", "admin");

        set_disabled(Arc::clone(&temp.db), alice, carol, true, SystemTime::now())
            .await
            .unwrap();

        let refused = change(&temp, alice, Some(Role::Member), None).await;
        assert!(
            is_last_admin(&refused),
            "carol is disabled: alice is the last"
        );
        assert_eq!(role_of(&temp, alice), "admin");
        let demoted = change(&temp, carol, Some(Role::Member), None)
            .await
            .unwrap();
        assert_eq!(
            demoted.data.role,
            Role::Member,
            "a disabled admin's demotion leaves the enabled ones as they were"
        );
    }

    #[tokio::test]
    async fn deleting_an_account_deletes_everything_that_hangs_on_it_and_nothing_of_others() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', '/b.cbz', ?1)",
                    [series],
                )
                .unwrap();
                let book = conn.last_insert_rowid();
                for user in [alice, bob] {
                    for sql in [
                        "INSERT INTO sessions (user_id, device_id, device_name, platform, \
                         refresh_token_hashed, refresh_token_valid_until, session_token_hashed, \
                         session_token_valid_until, last_used_at) \
                         VALUES (?1, 'd', 'phone', 'ios', 'r' || ?1, 0, 's' || ?1, 0, 0)",
                        "INSERT INTO login_challenges (user_id, token_hashed, expires_at, \
                         device_id, device_name, platform) VALUES (?1, 'c' || ?1, 0, 'd', 'p', 'ios')",
                        "INSERT INTO totp (user_id, authentication_secret) VALUES (?1, 'sealed')",
                        "INSERT INTO recovery_codes (user_id, code_hash) VALUES (?1, 'h' || ?1)",
                        "INSERT INTO email_codes (user_id, purpose, code_hash, expires_at, \
                         last_sent_at, sent_in_window, window_started_at) \
                         VALUES (?1, 'reset_password', 'x', 0, 0, 1, 0)",
                        "INSERT INTO user_settings (user_id, locale) VALUES (?1, NULL)",
                        "INSERT INTO reading_goals (user_id, period, kind, target) \
                         VALUES (?1, 'day', 'books', 1)",
                    ] {
                        conn.execute(sql, [user]).unwrap();
                    }
                    for sql in [
                        "INSERT INTO reading_progress (user_id, book_id) VALUES (?1, ?2)",
                        "INSERT INTO pdf_annotations (user_id, book_id, page, rects, created_at, \
                         updated_at) VALUES (?1, ?2, 0, '[]', 0, 0)",
                        "INSERT INTO finished_books (user_id, book_id, finished_at, utc_offset) \
                         VALUES (?1, ?2, 1, 0)",
                        "INSERT INTO reading_sessions (user_id, app_id, book_id, kind, started_at, \
                         seconds, utc_offset) VALUES (?1, 'a', ?2, 'reading', 1, 1, 0)",
                        "INSERT INTO reading_modes (user_id, series_id, mode) VALUES (?1, ?2, 'rtl')",
                        "INSERT INTO library_reading_modes (user_id, library_id, mode) \
                         VALUES (?1, ?2, 'rtl')",
                        "INSERT INTO library_access (user_id, library_id) VALUES (?1, ?2)",
                        "INSERT INTO plan_to_read (user_id, series_id, added_at) VALUES (?1, ?2, 0)",
                        "INSERT INTO series_scores (user_id, series_id, score) VALUES (?1, ?2, 7)",
                    ] {
                        let other = if sql.contains("book_id") {
                            book
                        } else if sql.contains("library_id") {
                            library
                        } else {
                            series
                        };
                        conn.execute(sql, [user, other]).unwrap();
                    }
                }
                for (code_hash, made_by, used_by) in
                    [("a", alice, None), ("b", bob, None), ("c", alice, Some(bob))]
                {
                    conn.execute(
                        "INSERT INTO invites (code_hash, created_by, created_at, expires_at, \
                         used_by) VALUES (?1, ?2, 0, 1, ?3)",
                        params![code_hash, made_by, used_by],
                    )
                    .unwrap();
                }
                Ok(())
            })
            .unwrap();
        let tables = [
            "sessions",
            "login_challenges",
            "totp",
            "recovery_codes",
            "email_codes",
            "user_settings",
            "reading_progress",
            "finished_books",
            "pdf_annotations",
            "reading_sessions",
            "reading_goals",
            "reading_modes",
            "library_reading_modes",
            "library_access",
            "plan_to_read",
            "series_scores",
        ];
        let referencing: BTreeSet<(String, String)> = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT m.name, f.on_delete FROM sqlite_master m \
                         JOIN pragma_foreign_key_list(m.name) f \
                         WHERE m.type = 'table' AND f.\"table\" = 'users'",
                    )
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        let mut listed: BTreeSet<(String, String)> = tables
            .iter()
            .map(|table| (table.to_string(), "CASCADE".to_string()))
            .collect();
        listed.insert(("invites".to_string(), "CASCADE".to_string()));
        assert_eq!(
            referencing, listed,
            "every table that references users is listed here, and cascades"
        );

        delete_user(Arc::clone(&temp.db), alice, bob).await.unwrap();

        for table in tables {
            assert_eq!(rows_of(&temp, table, bob), 0, "{table}");
            assert_eq!(rows_of(&temp, table, alice), 1, "{table}");
        }
        let invites: Vec<String> = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .prepare("SELECT code_hash FROM invites ORDER BY code_hash")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            invites,
            ["a"],
            "bob's invites go, and so does the one he signed up with: it frees no sign-up"
        );
        let left: Vec<i64> = all_users(Arc::clone(&temp.db))
            .await
            .unwrap()
            .iter()
            .map(|user| user.id)
            .collect();
        assert_eq!(left, [alice]);
    }

    #[tokio::test]
    async fn turning_two_factor_off_removes_its_setup_codes_sessions_and_waiting_logins_and_says_if_it_was_on(
    ) {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");
        can_log_in(&temp, alice).await;
        can_log_in(&temp, bob).await;
        login(&temp, "alice", PASSWORD).await.unwrap();
        login(&temp, "bob", PASSWORD).await.unwrap();
        add_two_factor(&temp, bob);
        login(&temp, "bob", PASSWORD).await.unwrap();
        assert_eq!(rows_of(&temp, "login_challenges", bob), 1);
        assert_eq!(rows_of(&temp, "sessions", bob), 1);
        let listed = |users: Vec<WithId<UserSummary>>| -> Vec<(i64, bool)> {
            users
                .iter()
                .map(|user| (user.id, user.data.two_factor))
                .collect()
        };
        assert_eq!(
            listed(all_users(Arc::clone(&temp.db)).await.unwrap()),
            [(alice, false), (bob, true)]
        );

        let (user, was_on) = remove_two_factor(Arc::clone(&temp.db), alice, bob)
            .await
            .unwrap();

        assert!(was_on);
        assert!(!user.data.two_factor);
        for table in ["totp", "recovery_codes", "login_challenges", "sessions"] {
            assert_eq!(rows_of(&temp, table, bob), 0, "{table}");
        }
        assert_eq!(
            rows_of(&temp, "sessions", alice),
            1,
            "the admin's own stays"
        );
        assert!(matches!(
            login(&temp, "bob", PASSWORD).await,
            Ok(LoginResponse::Ok(_))
        ));
        let (_, was_on) = remove_two_factor(Arc::clone(&temp.db), alice, bob)
            .await
            .unwrap();
        assert!(!was_on, "nothing to tell its owner the second time");
    }

    #[tokio::test]
    async fn a_setup_still_waiting_for_its_first_code_goes_without_counting_as_on() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO totp (user_id, authentication_secret) VALUES (?1, 'sealed')",
                    [bob],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        let (user, was_on) = remove_two_factor(Arc::clone(&temp.db), alice, bob)
            .await
            .unwrap();

        assert!(!was_on);
        assert!(!user.data.two_factor);
        assert_eq!(rows_of(&temp, "totp", bob), 0);
    }

    #[tokio::test]
    async fn a_handed_reset_code_lasts_a_day_and_says_when_it_ends() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice", "admin");
        let bob = add_user(&temp, "bob", "member");
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let handed = hand_out_reset_code(Arc::clone(&temp.db), alice, bob, now)
            .await
            .unwrap();

        assert_eq!(handed.expires_at, 1_700_000_000 + 24 * 60 * 60);
        assert_eq!(handed.code.len(), 8);
        let (expires_at, mailed, stored_hash): (i64, bool, String) = temp
            .db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT expires_at, mailed, code_hash FROM email_codes \
                         WHERE user_id = ?1 AND purpose = 'reset_password'",
                        [bob],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!((expires_at, mailed), (handed.expires_at, false));
        assert_ne!(stored_hash, handed.code, "only its hash is stored");
        assert!(
            crate::routes::auth::secret_matches(handed.code.clone(), Some(stored_hash))
                .await
                .unwrap()
        );
    }
}
