//! Server state and the encrypted-database gate: `GET /api/status`,
//! `POST /api/unlock`, and the middleware that keeps every data route shut
//! until the key arrives. `/api/ping` and the sign-in routes
//! (`/api/auth/login`, `/api/auth/logout`, `/api/auth/me`) pass it too.
//!
//! This is the web equivalent of the splash screen's password prompt. Unlock is
//! process-wide because the password lives in the process-global
//! `db::set_db_password` mutex, so a server run serves exactly one database —
//! the same assumption every CLI subcommand makes.

use std::path::Path;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::db;

use super::super::error::{ApiError, ApiResult};
use super::super::mode::Mode;
use super::super::principal::Principal;
use super::super::secret::Secret;
use super::super::state::AppState;
use crate::identity::Role;

/// Routes that work while the database is still locked.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/status", get(status))
        .route("/unlock", post(unlock))
}

/// The only `/api` paths that answer while the database is still locked. Paths
/// are as seen inside the `/api` nest, which strips the mount point.
pub(crate) const UNGATED_PATHS: [&str; 6] = [
    "/ping",
    "/status",
    "/unlock",
    "/auth/login",
    "/auth/logout",
    "/auth/me",
];

/// Refuse anything that needs the database key until the database is unlocked.
///
/// Layered over the whole `/api` router rather than a hand-picked subtree: a
/// route added anywhere is guarded unless it is named above, so the failure
/// mode of forgetting is a locked-out endpoint, not a leaked database.
pub async fn locked_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if UNGATED_PATHS.contains(&req.uri().path()) {
        return next.run(req).await;
    }

    match state.is_locked() {
        Ok(true) => ApiError::locked().into_response(),
        Ok(false) => next.run(req).await,
        Err(err) => err.into_response(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusResponse {
    initialized: bool,
    encrypted: bool,
    locked: bool,
    /// `local` or `shared`; a desktop shell is always `local`.
    mode: &'static str,
    company_name: Option<String>,
    /// `business` or `personal` — which chart of accounts the database keeps.
    /// The SPA hides the K-1 worksheet and relabels the name field from this.
    /// Locked databases report `business` until unlocked, the safe superset.
    profile: &'static str,
    version: &'static str,
    data_dir: Option<String>,
    /// `data_dir` with the home directory written as `~`, for display. The full
    /// path stays in `data_dir` for anything that has to use it.
    data_dir_display: Option<String>,
    pdf_export: bool,
    update_available: Option<String>,
    /// Absent while the database is locked. `/api/status` is ungated by design,
    /// and which integrations an installation has configured is not something
    /// to advertise to a caller who has not passed the gate.
    #[serde(skip_serializing_if = "Option::is_none")]
    invoicing: Option<crate::settings::InvoicingStatus>,
    /// Absent while locked, for the reason `invoicing` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    documents: Option<crate::settings::DocumentsStatus>,
}

/// `path` with a leading `home` written as `~`; any other path is unchanged.
fn abbreviate_home(path: &Path, home: Option<&Path>) -> String {
    let Some(rest) = home.and_then(|home| path.strip_prefix(home).ok()) else {
        return path.display().to_string();
    };
    if rest.as_os_str().is_empty() {
        "~".to_string()
    } else {
        format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
    }
}

/// Whether there are books here: the file exists **and** has been written to.
///
/// A zero-byte file is what a stray connection leaves behind. Reading it as
/// initialized is what puts a first run in front of a dashboard over nothing.
pub(crate) fn initialized(db_path: &Path) -> bool {
    std::fs::metadata(db_path).is_ok_and(|meta| meta.len() > 0)
}

/// Everything `GET /api/status` reports, computed fresh.
///
/// Shared with the data-directory switch, which answers with the status of the
/// database it just moved to rather than with a second shape that says the same
/// thing.
pub(crate) async fn current_status(state: &AppState) -> ApiResult<StatusResponse> {
    // Everything below describes one database, so the guard is taken before the
    // path is read: a data-directory switch landing partway through would
    // otherwise report one database's name under another's path.
    let gate = state.db_gate.clone().read_owned().await;
    // A settings.json that cannot be parsed is an error rather than an
    // unconfigured install: answering with the defaults would put the setup
    // screen in front of somebody whose configuration is one typo away.
    crate::settings::try_load_settings()?;
    let db_path = state.db_path();
    let initialized = initialized(&db_path);
    let encrypted = db::is_encrypted(&db_path)?;
    let locked = encrypted && db::get_db_password().is_none();

    // Reading the company name (and profile) means reading the database,
    // which needs the key.
    let (_gate, (company_name, profile)) = if initialized && !locked {
        let path = db_path.clone();
        let (gate, read) = super::spawn_blocking_holding(
            gate,
            move || -> ApiResult<(Option<String>, db::Profile)> {
                let conn = db::get_connection(&path)?;
                Ok((
                    db::get_metadata(&conn, "company_name"),
                    db::get_profile(&conn),
                ))
            },
        )
        .await?;
        (gate, read?)
    } else {
        (gate, (None, db::Profile::default()))
    };

    Ok(StatusResponse {
        initialized,
        encrypted,
        locked,
        mode: state.mode().as_str(),
        company_name,
        profile: profile.as_str(),
        version: env!("CARGO_PKG_VERSION"),
        // Named from the database the server actually opened rather than from
        // settings.json, which another process is free to repoint mid-run.
        data_dir: Some(
            db_path
                .parent()
                .map(|dir| dir.display().to_string())
                .unwrap_or_default(),
        ),
        data_dir_display: Some(
            db_path
                .parent()
                .map(|dir| abbreviate_home(dir, dirs::home_dir().as_deref()))
                .unwrap_or_default(),
        ),
        // The export links are plain anchors, so the SPA has to know before it
        // clicks: a build without the feature would otherwise save the `501`
        // envelope to a file called something.pdf.
        pdf_export: state.features.pdf,
        // Filled in by the background check `serve` starts, so this is `None`
        // until GitHub answers — and stays `None` when the user has opted out
        // or the 24-hour cooldown has not elapsed.
        update_available: state.update_available(),
        invoicing: (!locked)
            .then(|| crate::settings::invoicing_status(&crate::settings::invoicing_config())),
        documents: (!locked)
            .then(|| crate::settings::documents_status(&crate::settings::documents_config())),
    })
}

/// On a shared server only an admin is told where the books live.
async fn status(
    State(state): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<StatusResponse>> {
    let mut status = current_status(&state).await?;
    if state.mode() == Mode::Shared && !principal.satisfies(Role::Admin) {
        status.data_dir = None;
        status.data_dir_display = None;
    }
    Ok(Json(status))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnlockRequest {
    password: Secret,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnlockResponse {
    locked: bool,
}

async fn unlock(
    State(state): State<AppState>,
    body: Result<Json<UnlockRequest>, JsonRejection>,
) -> ApiResult<Json<UnlockResponse>> {
    // The rejection's own text is discarded: serde's type-mismatch messages
    // quote the offending value, which here would be the password.
    let Json(request) = body.map_err(|_| {
        ApiError::bad_request("Expected a JSON body of the form {\"password\": \"...\"}.")
    })?;

    if !db::is_encrypted(&state.db_path())? {
        return Err(ApiError::bad_request(
            "This database is not encrypted — no password is needed.",
        ));
    }

    // Already unlocked: answer the question that was asked ("is it locked?")
    // rather than re-validating. This endpoint is not a password checker.
    if db::get_db_password().is_some() {
        return Ok(Json(UnlockResponse { locked: false }));
    }

    // try_unlock opens a connection and migrates: the file must not be swapped
    // out from under it, and the path is read under the guard so the key is
    // never applied to a database the switch has already moved on from.
    let unlocked = {
        let gate = state.db_gate.clone().read_owned().await;
        let db_path = state.db_path();
        let (_gate, unlocked) = super::spawn_blocking_holding(gate, move || {
            try_unlock(&db_path, request.password.expose())
        })
        .await?;
        unlocked?
    };

    if unlocked {
        state.unlock.reset();
        state.refresh_mode().await;
        return Ok(Json(UnlockResponse { locked: false }));
    }

    let (attempts_remaining, delay) = state.unlock.record_failure();
    // Slow repeated guessing down in the server, not the client. `tokio::time`
    // yields the worker; a thread sleep would stall the whole runtime.
    tokio::time::sleep(delay).await;
    Err(ApiError::invalid_password(
        attempts_remaining,
        delay.as_millis(),
    ))
}

/// Validate the password and, on success, adopt it for this process and run the
/// migrations that `nigel serve` had to defer while the database was locked.
///
/// Returns `Ok(false)` for a wrong password; every other failure is an error.
fn try_unlock(db_path: &Path, password: &str) -> ApiResult<bool> {
    if !db::validate_password(db_path, password).map_err(|_| open_failed())? {
        return Ok(false);
    }

    db::set_db_password(Some(zeroize::Zeroizing::new(password.to_string())));
    let conn = match db::get_connection(db_path) {
        Ok(conn) => conn,
        Err(_) => {
            db::set_db_password(None);
            return Err(open_failed());
        }
    };
    if let Err(err) = db::init_db(&conn) {
        // A half-unlocked process — key accepted, schema not migrated — would
        // let every later request run against a database this build cannot
        // read correctly.
        db::set_db_password(None);
        return Err(ApiError::internal(err));
    }

    Ok(true)
}

/// The error text from opening the database is deliberately dropped: the key is
/// applied with `PRAGMA key = '<password>'`, and rusqlite renders that pragma
/// as literal SQL which `Error::SqlInputError` prints back in its message.
fn open_failed() -> ApiError {
    ApiError::internal("Couldn't open the database to check the password.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::testutil::*;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn status_reports_which_invoicing_config_is_missing_by_name() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let status = status_json(&app, &token).await;
        let invoicing = &status["invoicing"];
        assert_eq!(invoicing["sendConfigured"], false, "{status}");
        assert_eq!(invoicing["syncConfigured"], false, "{status}");

        let missing = invoicing["missing"].as_array().expect("missing keys");
        // Nothing is configured under a temporary config directory, so all nine
        // are named, in `docs/invoicing.md`'s order.
        assert_eq!(missing.len(), 9, "{status}");
        assert_eq!(missing[0], "stripe_secret_key");
        assert_eq!(missing[8], "public_base_url");
        assert!(
            missing.contains(&serde_json::json!("r2_bucket")),
            "{status}"
        );
    }

    #[tokio::test]
    async fn a_configured_stripe_key_makes_sync_available_on_its_own() {
        let _config = TempConfig::new();
        let mut settings = crate::settings::load_settings();
        settings.stripe_secret_key = Some("sk_test_not_a_real_key".to_string());
        crate::settings::save_settings(&settings).expect("settings");

        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let status = status_json(&app, &token).await;
        assert_eq!(status["invoicing"]["syncConfigured"], true, "{status}");
        assert_eq!(status["invoicing"]["sendConfigured"], false, "{status}");
        // The key that is set is simply absent from `missing` — never echoed.
        let rendered = status.to_string();
        assert!(!rendered.contains("sk_test_not_a_real_key"), "{rendered}");
    }

    #[tokio::test]
    async fn status_reports_the_documents_configuration_by_name() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let status = status_json(&app, &token).await;
        let documents = &status["documents"];
        assert_eq!(documents["sendConfigured"], false, "{status}");
        assert_eq!(documents["syncConfigured"], false, "{status}");
        assert_eq!(documents["responseForm"], false, "{status}");
        let missing = documents["missing"].as_array().expect("missing keys");
        assert!(
            missing.contains(&serde_json::json!("r2_private_bucket")),
            "{status}"
        );
    }

    #[tokio::test]
    async fn a_response_url_turns_the_documents_response_form_on() {
        let _config = TempConfig::new();
        let mut settings = crate::settings::load_settings();
        settings.document_response_url = Some("https://docs.example.test/d/respond".to_string());
        crate::settings::save_settings(&settings).expect("settings");

        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let status = status_json(&app, &token).await;
        assert_eq!(status["documents"]["responseForm"], true, "{status}");
        assert_eq!(status["documents"]["sendConfigured"], false, "{status}");
    }

    /// `/api/status` answers while the database is still encrypted, so it must
    /// not use that answer to say which integrations this installation has.
    #[tokio::test]
    async fn a_locked_database_reports_no_invoicing_block_at_all() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        let status = status_json(&app, &token).await;
        assert_eq!(status["locked"], true, "{status}");
        assert!(status.get("invoicing").is_none(), "{status}");
        assert!(status.get("documents").is_none(), "{status}");

        let (code, _) = get_json(&app, "/api/clients", &token).await;
        assert_eq!(code, StatusCode::LOCKED);
    }

    #[test]
    fn unlock_request_debug_redacts_the_password() {
        let request: UnlockRequest =
            serde_json::from_str(r#"{"password": "hunter2"}"#).expect("json");
        let rendered = format!("{request:?}");
        assert!(!rendered.contains("hunter2"), "leaked in {rendered}");
        assert!(rendered.contains("<redacted>"), "got {rendered}");
    }

    #[tokio::test]
    async fn a_zero_byte_file_is_not_initialized() {
        // A stray connection leaves a zero-byte file behind. It is not books,
        // and calling it initialized is what strands a first run on a broken
        // dashboard instead of sending it to setup.
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("nigel.db");
        std::fs::write(&db_path, b"").expect("touch");
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/status", &token).await;

        assert_eq!(body["initialized"], false);
    }

    #[tokio::test]
    async fn an_absent_file_is_not_initialized() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (app, token) = app_for(&dir.path().join("nigel.db"));

        let body = ok_json(&app, "/api/status", &token).await;

        assert_eq!(body["initialized"], false);
        assert_eq!(body["locked"], false, "an absent database cannot be locked");
    }

    #[tokio::test]
    async fn a_seeded_database_is_initialized() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/status", &token).await;

        assert_eq!(body["initialized"], true);
    }

    #[test]
    fn the_home_directory_is_written_as_a_tilde() {
        let home = Path::new("/home/someone");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            abbreviate_home(&home.join("Documents").join("nigel"), Some(home)),
            format!("~{sep}Documents{sep}nigel")
        );
        assert_eq!(abbreviate_home(home, Some(home)), "~");
    }

    #[test]
    fn a_path_outside_home_is_left_whole() {
        let home = Path::new("/home/someone");
        assert_eq!(
            abbreviate_home(Path::new("/srv/books"), Some(home)),
            "/srv/books"
        );
        // A sibling that merely shares the prefix is not inside home.
        assert_eq!(
            abbreviate_home(Path::new("/home/someone-else/books"), Some(home)),
            "/home/someone-else/books"
        );
        assert_eq!(abbreviate_home(Path::new("/srv/books"), None), "/srv/books");
    }

    #[tokio::test]
    async fn status_reports_a_display_form_beside_the_full_data_dir() {
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/status", &token).await;

        let full = body["dataDir"].as_str().expect("dataDir");
        let display = body["dataDirDisplay"].as_str().expect("dataDirDisplay");
        assert!(!full.is_empty());
        assert_eq!(
            display,
            abbreviate_home(Path::new(full), dirs::home_dir().as_deref())
        );
    }
}
