//! API route modules — one file per domain as endpoints land.
//!
//! Routes fall into two groups. `/ping`, `/status`, `/unlock` and the three
//! `/auth` routes answer while the database is still encrypted and locked;
//! everything else needs the key.
//! The locked guard is layered over the whole `/api` router and exempts that
//! short list by path, so a new endpoint is guarded by default — forgetting to
//! mount it in the right place cannot expose a locked database.
//!
//! The role guard is a `route_layer` over every route here, so each is
//! admitted by its entry in `authz::ROUTE_ROLES` on every router built from
//! this one, and the 404 fallback needs only a session.

pub mod account;
pub mod accounts;
pub mod categories;
pub mod clients;
pub mod documents;
pub mod emails;
pub mod exports;
pub mod imports;
pub mod invoices;
pub mod reconcile;
pub mod reminders;
pub mod reports;
pub mod review;
pub mod rules;
pub mod sessions;
pub mod settings;
pub mod setup;
pub mod status;
pub mod sync;
pub mod transactions;
pub mod users;

use axum::http::Uri;
use axum::routing::get;
use axum::{middleware, Json, Router};
use rusqlite::Connection;
use serde::{Deserialize, Deserializer, Serialize};

use super::error::{ApiError, ApiResult};
use super::state::AppState;

pub fn api_router(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/ping", get(ping))
        .merge(status::routes())
        .merge(sessions::routes())
        .merge(account::routes())
        .merge(data_router())
        .route_layer(middleware::from_fn(super::authz::role_guard))
        .fallback(api_not_found)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            status::locked_guard,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            hide_paths_in_errors,
        ))
}

/// The most of an error body [`hide_paths_in_errors`] reads; a larger one is
/// answered as a generic error with the same status, since it cannot be
/// checked for paths.
const ERROR_BODY_LIMIT: usize = 64 * 1024;

/// On a shared server, an error answered to anyone below admin names no
/// absolute path: a path under the data folder is given relative to it, as
/// [`shown_path`] does, and one under the configuration folder relative to
/// that, so a template or settings.json error still says which file.
pub(in crate::server) async fn hide_paths_in_errors(
    axum::extract::State(state): axum::extract::State<AppState>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    let admin = request
        .extensions()
        .get::<super::principal::Principal>()
        .is_some_and(|p| p.satisfies(crate::identity::Role::Admin));
    let response = next.run(request).await;
    if admin
        || state.mode() == super::mode::Mode::Local
        || !(response.status().is_client_error() || response.status().is_server_error())
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, ERROR_BODY_LIMIT).await else {
        return generic_error(parts.status);
    };
    let Ok(mut json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return axum::response::Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    let mut dirs = [
        (state.data_dir(), "the data folder"),
        (crate::settings::config_dir(), "the configuration folder"),
    ];
    dirs.sort_by_key(|(dir, _)| std::cmp::Reverse(dir.as_os_str().len()));
    relative_paths_in(&mut json, &dirs);
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    axum::response::Response::from_parts(parts, axum::body::Body::from(json.to_string()))
}

/// An error envelope with `status` and the code that goes with it, saying
/// nothing more.
fn generic_error(status: axum::http::StatusCode) -> axum::response::Response {
    use super::error::ApiErrorCode as Code;
    use axum::http::StatusCode as S;
    let code = match status {
        S::BAD_REQUEST => Code::BadRequest,
        S::UNAUTHORIZED => Code::Unauthorized,
        S::FORBIDDEN => Code::Forbidden,
        S::NOT_FOUND => Code::NotFound,
        S::CONFLICT => Code::Conflict,
        S::PAYLOAD_TOO_LARGE => Code::PayloadTooLarge,
        S::LOCKED => Code::Locked,
        S::NOT_IMPLEMENTED => Code::FeatureDisabled,
        S::BAD_GATEWAY => Code::UpstreamFailed,
        s if s.is_client_error() => Code::BadRequest,
        _ => Code::Internal,
    };
    let mut response = axum::response::IntoResponse::into_response(ApiError::new(
        code,
        "The request could not be completed.",
    ));
    *response.status_mut() = status;
    response
}

/// Every string in `value` with each of `dirs` dropped from the front of the
/// paths under it, and named by its label where it stands alone.
fn relative_paths_in(value: &mut serde_json::Value, dirs: &[(std::path::PathBuf, &str)]) {
    match value {
        serde_json::Value::String(text) => {
            for (dir, label) in dirs {
                let dir = dir.display().to_string();
                if dir.len() < 2 {
                    continue;
                }
                let under = format!("{dir}{}", std::path::MAIN_SEPARATOR);
                *text = text.replace(&under, "").replace(&dir, label);
            }
        }
        serde_json::Value::Array(items) => {
            items.iter_mut().for_each(|v| relative_paths_in(v, dirs));
        }
        serde_json::Value::Object(map) => {
            map.values_mut().for_each(|v| relative_paths_in(v, dirs));
        }
        _ => {}
    }
}

/// Every route that touches the database — one merge per domain as they land.
fn data_router() -> Router<AppState> {
    let router = Router::new()
        .merge(reports::routes())
        .merge(exports::routes())
        .merge(accounts::routes())
        .merge(categories::routes())
        .merge(rules::routes())
        .merge(imports::routes())
        .merge(transactions::routes())
        .merge(review::routes())
        .merge(reconcile::routes())
        .merge(settings::routes())
        .merge(emails::routes())
        .merge(reminders::routes())
        .merge(setup::routes())
        .merge(clients::routes())
        .merge(invoices::routes())
        .merge(documents::routes())
        .merge(sync::routes())
        .merge(users::routes());

    // A route that exists only to prove `api_router` — the assembly every
    // endpoint is mounted into — actually applies the guard, without pinning
    // that proof to whichever real endpoint happens to exist.
    #[cfg(test)]
    let router = router
        .route(
            "/_guarded_probe",
            get(|| async { Json(GuardProbe { ok: true }) }),
        )
        .route(
            "/_unlisted_probe",
            get(|| async { Json(GuardProbe { ok: true }) }),
        );

    router
}

#[cfg(test)]
#[derive(Serialize)]
struct GuardProbe {
    ok: bool,
}

/// Run a database read on the blocking pool. rusqlite is synchronous and a
/// `Connection` is not `Send`-shared, so each request opens its own — WAL and
/// `busy_timeout` handle the concurrency, and there is no pool to size.
///
/// `db::get_connection` reads the process-global password itself, so an
/// unlocked database needs no plumbing through here.
///
/// The `db_gate` read guard is held for the life of the connection. Encrypting,
/// decrypting and switching data directories take the write side, so none of
/// them can rewrite the file underneath a live connection. **A handler that
/// opens a connection without coming through here must take an owned guard
/// (`state.db_gate.clone().read_owned().await`), read `state.db_path()` after
/// it rather than before, and run its blocking work through
/// [`spawn_blocking_holding`]** — `routes::imports`, `routes::status`,
/// `routes::settings` and `routes::setup` all do.
pub(super) async fn with_conn<T, F>(state: &AppState, work: F) -> ApiResult<T>
where
    F: FnOnce(&Connection) -> crate::error::Result<T> + Send + 'static,
    T: Send + 'static,
{
    with_conn_api(state, move |conn| work(conn).map_err(ApiError::from)).await
}

/// [`with_conn`] for work that already speaks in API errors — an export asked
/// for a format this build cannot render owes the caller a `501`, which is a
/// distinction `NigelError` has no way to carry.
pub(super) async fn with_conn_api<T, F>(state: &AppState, work: F) -> ApiResult<T>
where
    F: FnOnce(&Connection) -> ApiResult<T> + Send + 'static,
    T: Send + 'static,
{
    // The guard comes first: the path is read under it, because a data-directory
    // switch holds the write side and a path captured before the wait belongs to
    // the database this request is no longer serving.
    let gate = state.db_gate.clone().read_owned().await;
    let db_path = state.db_path();
    let (_gate, result) = spawn_blocking_holding(gate, move || -> ApiResult<T> {
        let conn = crate::db::get_connection(&db_path)?;
        work(&conn)
    })
    .await?;
    result
}

/// Run `work` on the blocking pool with a `db_gate` guard moved into the task,
/// and hand the guard back when it is done.
///
/// axum drops the handler future of a request whose client disconnected, but a
/// `spawn_blocking` task cannot be cancelled and runs to completion. A guard
/// held by the future would be released at the disconnect while the task still
/// had the database open, letting an encrypt or a data-directory switch rewrite
/// the file underneath it. Owned by the task, the guard is released only after
/// `work` has returned and dropped its connection. A caller with more to do
/// under the guard keeps the one handed back.
pub(super) async fn spawn_blocking_holding<G, T, F>(guard: G, work: F) -> ApiResult<(G, T)>
where
    G: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let result = work();
        (guard, result)
    })
    .await
    .map_err(ApiError::internal)
}

/// Filtering by an account name that does not exist is a wrong question, not an
/// empty answer: `get_register` and `list_reconciliations` would both report a
/// typo as "nothing here".
pub(super) fn ensure_account_exists(conn: &Connection, name: &str) -> crate::error::Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE name = ?1)",
        [name],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(crate::error::NigelError::UnknownAccount(name.to_string()))
    }
}

/// Re-answer a data-layer `NotFound` with the name of the thing this route was
/// looking up.
///
/// The data layer says only that something was not found, which is right for a
/// terminal and not enough for a handler that resolves both an invoice and its
/// client: a client branching on the status alone has to guess which one is
/// missing. Everything else passes through untouched.
/// Send the queued operator notices after a route recorded an acceptance or a
/// payment. Best-effort: the event is committed, so what could not be emailed
/// comes back as warnings and stays queued for the next run, and beyond
/// [`crate::notices::SENDS_PER_REQUEST`] the rest wait for the timer.
pub(super) fn deliver_notices(conn: &Connection) -> Vec<String> {
    let result = crate::notices::deliver_configured(conn, Some(crate::notices::SENDS_PER_REQUEST));
    match result {
        Ok(report) => report.failure_lines(),
        Err(e) => vec![format!("operator notices skipped: {e}")],
    }
}

/// Whether an answer to `principal` may name a full path: yes for an admin or
/// a local server, no for anyone else on a shared server, who is not told
/// where the books live. Decided before the database gate is taken, so the
/// path itself can be joined under the gate with [`shown_path`].
pub(super) fn shows_full_paths(state: &AppState, principal: &super::principal::Principal) -> bool {
    state.mode() == super::mode::Mode::Local || principal.satisfies(crate::identity::Role::Admin)
}

/// A file under `data_dir` as an answer names it: the full path when `full`,
/// else relative to the data folder.
pub(super) fn shown_path(full: bool, data_dir: &std::path::Path, relative: &str) -> String {
    if full {
        data_dir.join(relative).display().to_string()
    } else {
        relative.to_string()
    }
}

/// What a void or a withdrawal is asked to email.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CancelRequest {
    /// `false` emails nobody. `true` emails the people it reaches, even a
    /// void's guessed list. Absent emails them too, but refuses a guessed list
    /// nobody has been shown.
    pub email: Option<bool>,
    /// Replaces the plain greeting; an empty string sends none.
    pub message: Option<String>,
    /// A line of the operator's own, such as "A corrected version will follow."
    pub note: Option<String>,
    /// The addresses the confirmation listed. When given, a different list
    /// refuses before anything is cancelled.
    pub expected: Option<Vec<String>>,
    /// Withdraw only: go ahead when the online responses could not be checked.
    #[serde(default)]
    pub skip_response_check: bool,
}

impl CancelRequest {
    /// Whether to email anyone at all.
    pub(crate) fn emails(&self) -> bool {
        self.email != Some(false)
    }
}

impl CancelRequest {
    /// A body that may be empty, which reads as every default.
    pub(super) fn from_body(body: &[u8]) -> crate::server::error::ApiResult<Self> {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self::default());
        }
        serde_json::from_slice(body)
            .map_err(|e| crate::server::error::ApiError::bad_request(format!("Invalid body: {e}")))
    }
}

pub(super) fn not_found_because(err: crate::error::NigelError, reason: &str) -> ApiError {
    match err {
        crate::error::NigelError::NotFound(message) => ApiError::not_found_because(message, reason),
        other => ApiError::from(other),
    }
}

/// What a delete answers with. A body rather than a bare `204` so a client can
/// decode every response the same way.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Deleted {
    id: i64,
    deleted: bool,
}

impl Deleted {
    pub(crate) fn new(id: i64) -> Json<Self> {
        Json(Self { id, deleted: true })
    }
}

/// Tell "field absent" from "field explicitly null" in a PATCH body.
///
/// A plain `Option<T>` collapses the two, which is exactly the distinction a
/// partial update needs: absent means leave it alone, `null` means clear it.
/// Used with `#[serde(default, deserialize_with = "double_option")]`.
pub(crate) fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PingResponse {
    ok: bool,
    version: &'static str,
}

async fn ping() -> Json<PingResponse> {
    Json(PingResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn api_not_found(uri: Uri) -> ApiError {
    // Nesting strips the mount point, so put it back for a message that matches
    // what the caller actually requested.
    ApiError::not_found(format!("No API endpoint at /api{}", uri.path()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::state::AppState;
    use crate::server::testutil::temp_db;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A client that disconnects drops the handler future while its blocking
    /// work is still running. The gate stays shut until that work has finished
    /// and dropped its connection, so an encrypt or a data-directory switch
    /// waiting on the write side cannot rewrite the file underneath it.
    #[tokio::test]
    async fn a_dropped_request_keeps_the_gate_until_its_blocking_work_ends() {
        let (_dir, db_path) = temp_db();
        let state = AppState::new(db_path, "token".into());
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();

        let mut request = Box::pin(with_conn_api(&state, move |conn| {
            conn.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                .map_err(ApiError::internal)?;
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok(())
        }));
        let started = tokio::task::spawn_blocking(move || started_rx.recv());
        tokio::select! {
            _ = &mut request => panic!("the work finished before it was released"),
            started = started => started.unwrap().unwrap(),
        }

        drop(request);
        assert!(
            state.db_gate.try_write().is_err(),
            "the gate opened while the connection was still in use"
        );

        release_tx.send(()).unwrap();
        let _write = tokio::time::timeout(Duration::from_secs(10), state.db_gate.write())
            .await
            .expect("the gate opens once the blocking work has ended");
    }
}
