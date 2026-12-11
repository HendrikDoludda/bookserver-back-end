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
use serde::de::DeserializeOwned;

use crate::{
    database_related_scripts::db_login_challenges,
    db::Database,
    error_types::{
        AppErrors,
        AuthenticationError::{ExpiredSession, Forbidden, UnauthorizedSession},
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
