//! User management for admins: `/api/users`.
//!
//! Every route is admin-only in the role table and works only on books that
//! already have users; on books with none each answers `409 local_mode`,
//! because the first user is added on the server with `nigel user add`.
//!
//! An admin cannot change their own role, disable themselves, reset their own
//! password or remove their own two-step here: the last two would let a
//! session alone replace a password or second factor without the current one
//! that `/api/account/*` asks for. Ending their own sessions is allowed.

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::identity::sessions::{self, SessionKind};
use crate::identity::users::{self, NewUser, User, UserListing};
use crate::identity::Role;

use super::super::auth::{expired_cookie, request_is_public};
use super::super::error::{ApiError, ApiResult};
use super::super::events::{emit, Actor, AuthEvent, EventKind};
use super::super::extract::{ApiJson, ApiPath, PeerAddr};
use super::super::principal::Principal;
use super::super::ratelimit::client_ip;
use super::super::state::AppState;
use super::account::ACCOUNT_BODY_LIMIT;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/users", get(list).post(add))
        .route("/users/{id}", patch(update))
        .route("/users/{id}/disable", post(disable))
        .route("/users/{id}/enable", post(enable))
        .route("/users/{id}/reset-password", post(reset_password))
        .route("/users/{id}/sessions", delete(end_sessions))
        .route("/users/{id}/totp", delete(remove_totp))
        .layer(DefaultBodyLimit::max(ACCOUNT_BODY_LIMIT))
}

/// A user as an admin sees one: no hash, no secret.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UserRow {
    id: i64,
    email: String,
    display_name: String,
    role: Role,
    totp_enabled: bool,
    must_change_password: bool,
    disabled: bool,
    created_at: String,
    last_seen_at: Option<String>,
    active_sessions: i64,
}

impl From<UserListing> for UserRow {
    fn from(listing: UserListing) -> Self {
        let user = listing.user;
        Self {
            id: user.id,
            disabled: !user.is_enabled(),
            email: user.email,
            display_name: user.display_name,
            role: user.role,
            totp_enabled: user.totp_enabled,
            must_change_password: user.must_change_password,
            created_at: user.created_at,
            last_seen_at: listing.last_seen_at,
            active_sessions: listing.active_sessions,
        }
    }
}

#[derive(Serialize)]
struct UserAnswer {
    user: UserRow,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddedAnswer {
    user: UserRow,
    temporary_password: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResetAnswer {
    temporary_password: String,
}

#[derive(Serialize)]
struct EndedAnswer {
    ended: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddBody {
    email: String,
    display_name: String,
    role: Role,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateBody {
    role: Option<Role>,
    display_name: Option<String>,
}

/// The caller's own user id; the local owner has none.
fn own_id(principal: &Principal) -> Option<i64> {
    match principal {
        Principal::User(user) => Some(user.id),
        Principal::LocalOwner => None,
    }
}

fn actor(principal: &Principal) -> Actor {
    own_id(principal).map_or(Actor::LocalOwner, Actor::User)
}

fn refuse_self(principal: &Principal, id: i64, message: &str) -> ApiResult<()> {
    if own_id(principal) == Some(id) {
        return Err(ApiError::self_action(message));
    }
    Ok(())
}

/// One user's row with their last-seen time and live session count.
fn row(conn: &rusqlite::Connection, id: i64) -> crate::error::Result<UserRow> {
    users::list_users(conn, crate::clock::now_utc())?
        .into_iter()
        .find(|listing| listing.user.id == id)
        .map(UserRow::from)
        .ok_or_else(|| crate::error::NigelError::NotFound(format!("User not found: id {id}")))
}

/// The id named in the path, resolved inside the users check so books with no
/// users answer `local_mode` before an unknown id answers `404`.
fn existing(conn: &rusqlite::Connection, id: i64) -> crate::error::Result<User> {
    users::require_users(conn)?;
    users::get_user(conn, id)?
        .ok_or_else(|| crate::error::NigelError::NotFound(format!("User not found: id {id}")))
}

struct Request {
    principal: Principal,
    session_id: Option<i64>,
    ip: String,
}

impl Request {
    fn new(
        state: &AppState,
        principal: Principal,
        peer: Option<std::net::SocketAddr>,
        headers: &HeaderMap,
    ) -> Self {
        let session_id = match &principal {
            Principal::User(user) => Some(user.session_id),
            Principal::LocalOwner => None,
        };
        let ip = client_ip(peer, headers, state.config.client_ip_header).log;
        Self {
            principal,
            session_id,
            ip,
        }
    }

    fn log(&self, kind: EventKind, target: &UserRow) {
        let mut event = AuthEvent::new(kind)
            .email(&target.email)
            .user(target.id)
            .ip(&self.ip)
            .by(actor(&self.principal));
        if let Some(session) = self.session_id {
            event = event.session(session);
        }
        emit(&event);
    }
}

async fn list(State(state): State<AppState>) -> ApiResult<Json<Vec<UserRow>>> {
    let rows = super::with_conn(&state, |conn| {
        users::require_users(conn)?;
        users::list_users(conn, crate::clock::now_utc())
    })
    .await?;
    Ok(Json(rows.into_iter().map(UserRow::from).collect()))
}

async fn add(
    State(state): State<AppState>,
    principal: Principal,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    ApiJson(body): ApiJson<AddBody>,
) -> ApiResult<Response> {
    let request = Request::new(&state, principal, peer, &headers);
    let (row, temporary) = super::with_conn(&state, move |conn| {
        users::require_users(conn)?;
        let created = users::create_user(
            conn,
            &NewUser {
                email: &body.email,
                display_name: &body.display_name,
                role: body.role,
            },
            crate::clock::now_utc(),
        )?;
        Ok((row(conn, created.user.id)?, created.temporary_password))
    })
    .await?;
    state.refresh_mode().await;
    request.log(EventKind::UserAdded, &row);
    let answer = AddedAnswer {
        user: row,
        temporary_password: temporary.to_string(),
    };
    Ok((StatusCode::CREATED, Json(answer)).into_response())
}

async fn update(
    State(state): State<AppState>,
    principal: Principal,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
    ApiJson(body): ApiJson<UpdateBody>,
) -> ApiResult<Json<UserAnswer>> {
    if body.role.is_none() && body.display_name.is_none() {
        return Err(
            ApiError::bad_request("Give a role, a name or both to change.")
                .with_details(serde_json::json!({ "reason": "empty_patch" })),
        );
    }
    let request = Request::new(&state, principal, peer, &headers);
    let own = own_id(&request.principal);
    let (before, row) = super::with_conn_api(&state, move |conn| {
        let before = existing(conn, id).map_err(|e| super::not_found_because(e, "user"))?;
        let role = body.role.filter(|role| *role != before.role);
        if role.is_some() && own == Some(id) {
            return Err(ApiError::self_action(
                "You can't change your own role. Ask another admin.",
            ));
        }
        if role.is_some() || body.display_name.is_some() {
            users::update_user(
                conn,
                id,
                role,
                body.display_name.as_deref(),
                crate::clock::now_utc(),
            )?;
        }
        Ok((before, row(conn, id)?))
    })
    .await?;
    if before.role != row.role {
        request.log(EventKind::UserRoleChanged, &row);
    }
    if before.display_name != row.display_name {
        request.log(EventKind::UserRenamed, &row);
    }
    Ok(Json(UserAnswer { user: row }))
}

async fn disable(
    State(state): State<AppState>,
    principal: Principal,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Json<UserAnswer>> {
    let request = Request::new(&state, principal, peer, &headers);
    refuse_self(
        &request.principal,
        id,
        "You can't disable yourself. Ask another admin.",
    )?;
    let row = super::with_conn_api(&state, move |conn| {
        existing(conn, id).map_err(|e| super::not_found_because(e, "user"))?;
        users::disable_user(conn, id, crate::clock::now_utc())?;
        Ok(row(conn, id)?)
    })
    .await?;
    request.log(EventKind::UserDisabled, &row);
    Ok(Json(UserAnswer { user: row }))
}

async fn enable(
    State(state): State<AppState>,
    principal: Principal,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Json<UserAnswer>> {
    let request = Request::new(&state, principal, peer, &headers);
    let row = super::with_conn_api(&state, move |conn| {
        existing(conn, id).map_err(|e| super::not_found_because(e, "user"))?;
        users::enable_user(conn, id, crate::clock::now_utc())?;
        Ok(row(conn, id)?)
    })
    .await?;
    request.log(EventKind::UserEnabled, &row);
    Ok(Json(UserAnswer { user: row }))
}

async fn reset_password(
    State(state): State<AppState>,
    principal: Principal,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Json<ResetAnswer>> {
    let request = Request::new(&state, principal, peer, &headers);
    refuse_self(
        &request.principal,
        id,
        "Change your own password under your account instead.",
    )?;
    let (row, temporary) = super::with_conn_api(&state, move |conn| {
        existing(conn, id).map_err(|e| super::not_found_because(e, "user"))?;
        let temporary = users::reset_password(conn, id, false, crate::clock::now_utc())?;
        Ok((row(conn, id)?, temporary))
    })
    .await?;
    request.log(EventKind::UserPasswordReset, &row);
    Ok(Json(ResetAnswer {
        temporary_password: temporary.to_string(),
    }))
}

async fn end_sessions(
    State(state): State<AppState>,
    principal: Principal,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Response> {
    let request = Request::new(&state, principal, peer, &headers);
    let (row, ended) = super::with_conn_api(&state, move |conn| {
        existing(conn, id).map_err(|e| super::not_found_because(e, "user"))?;
        let ended = sessions::end_user_sessions(conn, id, None)?;
        Ok((row(conn, id)?, ended))
    })
    .await?;
    request.log(EventKind::UserSessionsEnded, &row);
    let mut response = Json(EndedAnswer { ended }).into_response();
    if let Principal::User(user) = &request.principal {
        if user.id == id && user.kind == SessionKind::Cookie {
            let cookie = expired_cookie(request_is_public(&state, &headers));
            response.headers_mut().append(
                header::SET_COOKIE,
                HeaderValue::from_str(&cookie).map_err(ApiError::internal)?,
            );
        }
    }
    Ok(response)
}

async fn remove_totp(
    State(state): State<AppState>,
    principal: Principal,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    ApiPath(id): ApiPath<i64>,
) -> ApiResult<Json<UserAnswer>> {
    let request = Request::new(&state, principal, peer, &headers);
    refuse_self(
        &request.principal,
        id,
        "Remove your own two-step under your account instead.",
    )?;
    let row = super::with_conn_api(&state, move |conn| {
        existing(conn, id).map_err(|e| super::not_found_because(e, "user"))?;
        users::clear_totp(conn, id, crate::clock::now_utc())?;
        Ok(row(conn, id)?)
    })
    .await?;
    request.log(EventKind::UserTotpRemoved, &row);
    Ok(Json(UserAnswer { user: row }))
}
