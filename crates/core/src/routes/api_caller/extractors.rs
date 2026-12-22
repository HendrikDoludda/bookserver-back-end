//! The request extractors. The session ones make Axum check the request's
//! `Authorization: Bearer` token before the handler body runs: every failure — no header,
//! another scheme, an unknown or expired token — gets the same 401; a non-admin gets 403. Taken as
//! `Option<AuthSession>`, by a route that answers everyone, such a failure is no session instead.
//! `JsonBody`, `PathParams` and `QueryParams` read the body, the path and the query string,
//! and answer 400 `invalid_request` for what they can't read. `ClientAddress` is the address the
//! request came from; `AuthPace` counts the request against its client's limit.

use std::{
    convert::Infallible,
    fmt::{self, Display, Formatter},
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Instant, SystemTime},
};

use axum::{
    extract::{ConnectInfo, FromRef, FromRequest, FromRequestParts, Path, Query, Request},
    http::{header::AUTHORIZATION, request::Parts, HeaderMap},
    Json,
};
use rusqlite::Connection;
use serde::{de::DeserializeOwned, Deserialize};

use crate::{
    database_related_scripts::{db_library_access, db_login_challenges},
    db::Database,
    error_types::{
        AppErrors,
        AuthenticationError::{ExpiredSession, Forbidden, UnauthorizedSession},
        DatabaseError,
    },
    models::{
        LoginChallenge, QuerySeparator, Role, Sessions, SessionsDatabaseColumns, UserMetadata,
    },
    routes::{auth::hash_token, rate_limit::AuthLimits},
};

/// A JSON request body: axum's `Json`, but malformed JSON, a missing or mistyped field and a
/// missing `Content-Type` all answer 400 `invalid_request` as JSON.
pub struct JsonBody<T>(pub T);

impl<T, S> FromRequest<S> for JsonBody<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppErrors;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        // Not logged: the rejection's text can quote the sent value, such as a code.
        let Json(body) = Json::<T>::from_request(request, state)
            .await
            .map_err(|_| AppErrors::InvalidRequest)?;
        Ok(JsonBody(body))
    }
}

/// The address of the client a request came from, IPv4 written as IPv4 even from an IPv6
/// listener; `None` when the server wasn't told one, as in the router tests. Never refuses.
pub struct ClientAddress(pub Option<IpAddr>);

impl<S> FromRequestParts<S> for ClientAddress
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(client_of(parts))
    }
}

fn client_of(parts: &Parts) -> ClientAddress {
    let client = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip().to_canonical());
    ClientAddress(client)
}

/// One request counted against its client's pace on the auth routes (`AuthLimits`): 429
/// `too_many_attempts` with `Retry-After` once the client is over it. The first argument of
/// its handlers, so a refused request costs no database lookup.
pub struct AuthPace;

impl<S> FromRequestParts<S> for AuthPace
where
    AuthLimits: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let ClientAddress(client) = client_of(parts);
        AuthLimits::from_ref(state).take(client, Instant::now())?;
        Ok(AuthPace)
    }
}

impl Display for ClientAddress {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(address) => address.fmt(formatter),
            None => formatter.write_str("unknown"),
        }
    }
}

/// The path parameters: axum's `Path`, but a value that doesn't parse (`/books/abc`) answers
/// 400 `invalid_request` as JSON.
pub struct PathParams<T>(pub T);

impl<T, S> FromRequestParts<S> for PathParams<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Path(params) = Path::<T>::from_request_parts(parts, state)
            .await
            .map_err(|_| AppErrors::InvalidRequest)?;
        Ok(PathParams(params))
    }
}

/// The query string: axum's `Query`, but one it can't read — such as a field sent twice —
/// answers 400 `invalid_request` as JSON.
pub struct QueryParams<T>(pub T);

impl<T, S> FromRequestParts<S> for QueryParams<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(params) = Query::<T>::from_request_parts(parts, state)
            .await
            .map_err(|_| AppErrors::InvalidRequest)?;
        Ok(QueryParams(params))
    }
}

/// The token of an `Authorization: Bearer <token>` header; the scheme is case-insensitive.
pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

#[derive(Clone, Copy)]
enum TokenKind {
    Session,
    Refresh,
}

/// The one lookup behind `AuthSession` and `AuthRefreshSession`.
async fn find_session(
    parts: &Parts,
    db: Arc<Database>,
    kind: TokenKind,
) -> Result<Sessions, AppErrors> {
    let token = bearer_token(&parts.headers).ok_or(UnauthorizedSession)?;
    let hash = hash_token(token);
    let column = match kind {
        TokenKind::Session => SessionsDatabaseColumns::SessionToken,
        TokenKind::Refresh => SessionsDatabaseColumns::RefreshToken,
    };
    let session = db
        .read(move |conn| {
            Ok(Database::search_for_single_row_with_connection::<Sessions>(
                conn,
                &[column],
                &[&hash],
                QuerySeparator::And,
            )?)
        })
        .await?
        .ok_or(UnauthorizedSession)?;
    let expires_at = match kind {
        TokenKind::Session => session.session_token_expiration_date,
        TokenKind::Refresh => session.refresh_token_expiration_date,
    };
    if expires_at <= SystemTime::now() {
        return Err(ExpiredSession.into());
    }
    Ok(session)
}

/// A valid session, found by its session token.
pub struct AuthSession(pub Sessions);

impl<S> FromRequestParts<S> for AuthSession
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let db = Arc::<Database>::from_ref(state);
        Ok(AuthSession(
            find_session(parts, db, TokenKind::Session).await?,
        ))
    }
}

// Named in full: imported, its `from_request_parts` would make every other call to one ambiguous.
impl<S> axum::extract::OptionalFromRequestParts<S> for AuthSession
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        let db = Arc::<Database>::from_ref(state);
        match find_session(parts, db, TokenKind::Session).await {
            Ok(session) => Ok(Some(AuthSession(session))),
            Err(AppErrors::Authentication(UnauthorizedSession | ExpiredSession)) => Ok(None),
            Err(other) => Err(other),
        }
    }
}

/// The caller's user id and what the request's path names, once `sees` says they may see it: 404
/// `not_found` otherwise, as for what doesn't exist. What the extractors of what a member may
/// read — a library, a book, an album — are made of.
pub async fn caller_seeing<S, T>(
    parts: &mut Parts,
    state: &S,
    sees: fn(&Connection, i64, &T) -> Result<bool, DatabaseError>,
) -> Result<(i64, T), AppErrors>
where
    S: Send + Sync,
    T: DeserializeOwned + Send + 'static,
    Arc<Database>: FromRef<S>,
{
    let AuthSession(session) = AuthSession::from_request_parts(parts, state).await?;
    let PathParams(named) = PathParams::<T>::from_request_parts(parts, state).await?;
    let user_id = session.user_id;
    let (seen, named) = Arc::<Database>::from_ref(state)
        .read(move |conn| Ok((sees(conn, user_id, &named)?, named)))
        .await?;
    if !seen {
        return Err(DatabaseError::EntryNotFound.into());
    }
    Ok((user_id, named))
}

/// The `{id}` of a path, whatever else it names.
#[derive(Deserialize)]
pub struct PathId {
    pub id: i64,
}

/// A valid session of a user who sees the library `{id}` of the path.
pub struct LibraryReader {
    pub user_id: i64,
    pub id: i64,
}

impl<S> FromRequestParts<S> for LibraryReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (user_id, PathId { id }) =
            caller_seeing(parts, state, |conn, user_id, path: &PathId| {
                db_library_access::sees_library(conn, user_id, path.id)
            })
            .await?;
        Ok(LibraryReader { user_id, id })
    }
}

/// A valid session whose user is an admin.
pub struct AdminSession(pub Sessions);

impl<S> FromRequestParts<S> for AdminSession
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let AuthSession(session) = AuthSession::from_request_parts(parts, state).await?;
        let user_id = session.user_id;
        let user = Arc::<Database>::from_ref(state)
            .read(move |conn| {
                Ok(Database::get_entry_with_connection::<UserMetadata>(
                    conn, user_id,
                )?)
            })
            .await?;
        if user.role != Role::Admin {
            return Err(Forbidden.into());
        }
        Ok(AdminSession(session))
    }
}

/// A session found by its refresh token, for rotating the token pair.
pub struct AuthRefreshSession(pub Sessions);

impl<S> FromRequestParts<S> for AuthRefreshSession
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let db = Arc::<Database>::from_ref(state);
        Ok(AuthRefreshSession(
            find_session(parts, db, TokenKind::Refresh).await?,
        ))
    }
}

/// A login waiting for its TOTP code, found by its challenge token.
pub struct AuthTOTPLoginSession(pub LoginChallenge);

impl<S> FromRequestParts<S> for AuthTOTPLoginSession
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let token = bearer_token(&parts.headers).ok_or(UnauthorizedSession)?;
        let hash = hash_token(token);
        let now = SystemTime::now();
        let challenge = Arc::<Database>::from_ref(state)
            .read(move |conn| Ok(db_login_challenges::find_live(conn, &hash, now)?))
            .await?
            .ok_or(UnauthorizedSession)?;
        Ok(AuthTOTPLoginSession(challenge))
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };

    use crate::{
        routes::email_helper::Mailer,
        test_support::{add_session, call, insert_user, json, unix_now, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{core_answer, guarded};

    #[tokio::test]
    async fn a_guarded_route_without_a_session_answers_401_json() {
        let (status, body) = core_answer(guarded(None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, serde_json::json!({ "error": "unauthorized" }));
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_read_answers_400_json() {
        let temp = TempDatabase::open();
        let app = core_app(temp.core_state(Mailer::Disabled));
        let login = |content_type: Option<&str>, body: &str| {
            let mut request = Request::post("/api/v1/auth/login");
            if let Some(content_type) = content_type {
                request = request.header("content-type", content_type);
            }
            request.body(Body::from(body.to_string())).unwrap()
        };
        let json_type = Some("application/json");

        for (label, request) in [
            (
                "malformed JSON",
                login(json_type, r#"{"username_or_email":"#),
            ),
            ("an empty body", login(json_type, "")),
            (
                "a missing field",
                login(json_type, r#"{"username_or_email":"alice"}"#),
            ),
            (
                "a wrong field type",
                login(
                    json_type,
                    r#"{"username_or_email":"alice","password":123456,"device_name":"phone","platform":"ios"}"#,
                ),
            ),
            (
                "no content type",
                login(
                    None,
                    r#"{"username_or_email":"alice","password":"correct horse battery","device_name":"phone","platform":"ios"}"#,
                ),
            ),
        ] {
            let (status, _, body) = call(&app, request).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{label}");
            // Exactly the key: the parse error, which can quote the sent value, stays out.
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{label}"
            );
        }
    }

    #[tokio::test]
    async fn a_guarded_route_reads_its_body_only_after_the_session() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "session-1",
            "refresh-1",
            unix_now() + 600,
        );
        let app = core_app(temp.core_state(Mailer::Disabled));
        let broken_body = |token: Option<&str>| {
            let mut request = Request::post("/api/v1/account/totp/confirm")
                .header("content-type", "application/json");
            if let Some(token) = token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            request.body(Body::from(r#"{"code":"#)).unwrap()
        };

        let (status, _, _) = call(&app, broken_body(None)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "no session, no body reading"
        );

        let (status, _, body) = call(&app, broken_body(Some("session-1"))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_request" })
        );
    }

    #[tokio::test]
    async fn a_guarded_route_accepts_only_a_live_bearer_session_token() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "live-token",
            "live-refresh",
            unix_now() + 600,
        );
        add_session(
            &temp,
            user,
            "d2",
            "old-token",
            "old-refresh",
            unix_now() - 1,
        );
        let app = core_app(temp.core_state(Mailer::Disabled));

        for accepted in ["Bearer live-token", "bearer live-token"] {
            let (status, _, _) = call(&app, guarded(Some(accepted))).await;
            assert_eq!(status, StatusCode::OK, "{accepted}");
        }

        let mut refusals = Vec::new();
        for refused in [
            None,
            Some("Basic live-token"),
            Some("Bearer "),
            Some("Bearer unknown"),
            Some("Bearer old-token"),
            Some("Bearer live-refresh"),
        ] {
            let (status, _, body) = call(&app, guarded(refused)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused:?}");
            refusals.push(body);
        }
        assert!(
            refusals.windows(2).all(|pair| pair[0] == pair[1]),
            "every refusal must look the same"
        );
    }
}
