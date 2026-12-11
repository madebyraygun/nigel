//! Settings: the letterhead, the auto-update toggle, the active data
//! directory, and the database password.
//!
//! Parity target is `cli/settings_manager.rs` plus `nigel load`. The four
//! password and data-directory operations rewrite the database *file* rather
//! than rows in it, so they take the `db_gate` write guard: `encrypt_database`
//! and `decrypt_database` finish with a rename and drop the `-wal`/`-shm`
//! sidecars, which a live connection elsewhere would not survive.
//!
//! Every route here sits behind the locked guard. `settings/company` plainly
//! needs the key; `settings/app` does not, but nothing on the unlock screen reads it,
//! and exempting a route to serve a screen that does not exist is how a guard
//! rots. `password/change` and `password/remove` carry the current password in
//! the body and would technically work while locked — exempting them would hand
//! over a password oracle that bypasses the unlock screen's throttle entirely.

use std::path::PathBuf;

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedRwLockWriteGuard;
use zeroize::Zeroizing;

use crate::db;
use crate::invoicing::greeting::{refusal_in_context, resolve_greeting, GreetingKind};
use crate::password;
use crate::settings::{self, Settings};

use super::super::error::{ApiError, ApiResult};
use super::super::extract::ApiJson;
use super::super::mode::Mode;
use super::super::secret::Secret;
use super::super::state::AppState;
use super::status::{current_status, StatusResponse};
use super::with_conn;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings/app", get(get_app).put(put_app))
        .route("/settings/company", get(get_company).put(put_company))
        .route("/settings/data-dir", post(post_data_dir))
        .route("/settings/password/set", post(post_password_set))
        .route("/settings/password/change", post(post_password_change))
        .route("/settings/password/remove", post(post_password_remove))
}

// ---------------------------------------------------------------------------
// application settings (settings.json)
// ---------------------------------------------------------------------------

/// The settings.json fields the web UI shows.
///
/// Hand-written rather than serializing [`Settings`], which has no
/// `rename_all` and would put snake_case on the wire — the one casing rule this
/// API documents. There is deliberately no `dataDir` here: `/api/status`
/// already reports the directory the server actually opened, and two sources
/// for one value is how they drift.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    user_name: String,
    update_check: bool,
    last_update_check: Option<String>,
}

impl From<Settings> for AppSettings {
    fn from(settings: Settings) -> Self {
        Self {
            user_name: settings.user_name,
            update_check: settings.update_check,
            last_update_check: settings.last_update_check,
        }
    }
}

async fn get_app() -> ApiResult<Json<AppSettings>> {
    Ok(Json(settings::try_load_settings()?.into()))
}

/// `updateCheck` is the only field the web UI may write. The user name is set
/// during onboarding and the last-check timestamp is the updater's bookkeeping;
/// neither is the settings screen's to change.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsPatch {
    update_check: bool,
}

async fn put_app(ApiJson(patch): ApiJson<AppSettingsPatch>) -> ApiResult<Json<AppSettings>> {
    let mut settings = settings::try_load_settings()?;
    settings.update_check = patch.update_check;
    settings::save_settings(&settings)?;
    Ok(Json(settings.into()))
}

// ---------------------------------------------------------------------------
// the letterhead (database metadata)
// ---------------------------------------------------------------------------

/// The five `metadata` keys both client-facing documents draw their sender
/// block from, the three default email greetings and the email sign-off. One
/// route rather than nine: they are only ever correct together, and two writers for one
/// letterhead is how a name and an address end up disagreeing about whether
/// they were saved.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Company {
    name: String,
    address: String,
    phone: String,
    /// A `data:` URI. Validated by `document::parse_logo` before anything is
    /// written, so a logo that cannot be embedded is refused at this screen
    /// rather than in a client's inbox.
    logo: String,
    payment_instructions: String,
    /// The opening paragraph of an invoice email, when a send names none.
    #[serde(default, skip_deserializing)]
    invoice_email_greeting: String,
    /// The same for a document email.
    #[serde(default, skip_deserializing)]
    document_email_greeting: String,
    /// The opening paragraph of every payment reminder.
    #[serde(default, skip_deserializing)]
    reminder_email_greeting: String,
    /// The closing lines of every email a client receives.
    #[serde(default, skip_deserializing)]
    email_sign_off: String,
}

/// A `PUT` body: the letterhead, every field required, and the greetings and
/// sign-off, each left alone when absent.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanyUpdate {
    #[serde(flatten)]
    company: Company,
    /// Absent from a `PUT`, the stored value is left alone.
    invoice_email_greeting: Option<String>,
    /// Absent from a `PUT`, the stored value is left alone.
    document_email_greeting: Option<String>,
    /// Absent from a `PUT`, the stored value is left alone.
    reminder_email_greeting: Option<String>,
    /// Absent from a `PUT`, the stored value is left alone.
    email_sign_off: Option<String>,
}

/// The `metadata` key a letterhead field lives under, and how to reach that
/// field, so reading and writing cannot drift.
type CompanyKey = (&'static str, CompanyField);

/// How to reach one letterhead field.
type CompanyField = fn(&mut Company) -> &mut String;

const COMPANY_KEYS: &[CompanyKey] = &[
    ("company_name", |c| &mut c.name),
    ("company_address", |c| &mut c.address),
    ("company_phone", |c| &mut c.phone),
    ("company_logo", |c| &mut c.logo),
    ("payment_instructions", |c| &mut c.payment_instructions),
];

/// Each greeting's kind beside the field it is read into; the kind owns the
/// key, the settings field name and the noun a refusal uses.
const GREETINGS: &[(GreetingKind, CompanyField)] = &[
    (GreetingKind::Invoice, |c| &mut c.invoice_email_greeting),
    (GreetingKind::Document, |c| &mut c.document_email_greeting),
    (GreetingKind::Reminder, |c| &mut c.reminder_email_greeting),
    (GreetingKind::SignOff, |c| &mut c.email_sign_off),
];

fn read_company(conn: &rusqlite::Connection) -> crate::error::Result<Company> {
    let mut company = Company::default();
    for (key, field) in COMPANY_KEYS {
        *field(&mut company) = db::read_metadata(conn, key)?.unwrap_or_default();
    }
    for (kind, field) in GREETINGS {
        *field(&mut company) = kind.saved_default(conn)?;
    }
    Ok(company)
}

async fn get_company(State(state): State<AppState>) -> ApiResult<Json<Company>> {
    let company = with_conn(&state, read_company).await?;
    Ok(Json(company))
}

/// Every field is trimmed, and an empty one clears its key: clearing a value is
/// what the TUI's settings screen does with an empty field, and refusing it
/// here would make the web UI the only place you cannot undo a typo.
///
/// A greeting or the sign-off is trimmed too, and one over the length limit or
/// naming a placeholder its kind does not offer is a `422` that writes
/// nothing, its `details.field` naming which field it was.
async fn put_company(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<CompanyUpdate>,
) -> ApiResult<Json<Company>> {
    let mut company = request.company;
    for (_, field) in COMPANY_KEYS {
        let value = field(&mut company);
        *value = value.trim().to_string();
    }
    // Checked before any write, so a bad logo leaves the other four alone. The
    // refusal is `parse_logo`'s own sentence, which is what the TUI shows too.
    crate::invoicing::document::parse_logo(&company.logo)?;
    let requested = [
        (GreetingKind::Invoice, request.invoice_email_greeting),
        (GreetingKind::Document, request.document_email_greeting),
        (GreetingKind::Reminder, request.reminder_email_greeting),
        (GreetingKind::SignOff, request.email_sign_off),
    ];
    let greetings: Vec<(&'static str, String)> = requested
        .into_iter()
        .filter_map(|(kind, value)| value.map(|v| (kind, v)))
        .map(|(kind, value)| {
            let cleaned = resolve_greeting(Some(&value), "", kind).map_err(|e| {
                refusal_in_context(
                    e,
                    &format!("The {}: ", kind.label()),
                    Some(kind.settings_field()),
                )
            })?;
            Ok((kind.key(), cleaned.unwrap_or_default()))
        })
        .collect::<crate::error::Result<_>>()?;

    let stored = with_conn(&state, move |conn| {
        // One transaction: a rejected value must not leave a half-written
        // letterhead behind.
        let tx = conn.unchecked_transaction()?;
        for (key, field) in COMPANY_KEYS {
            // The logo goes through its own writer, which forgets what was
            // published when the value is cleared — the same rule the TUI's
            // settings screen writes through.
            if *key == crate::invoicing::logo::COMPANY_LOGO_KEY {
                crate::invoicing::logo::set_company_logo(&tx, field(&mut company))?;
            } else {
                db::set_metadata(&tx, key, field(&mut company))?;
            }
        }
        for (key, value) in &greetings {
            db::set_metadata(&tx, key, value)?;
        }
        tx.commit()?;
        read_company(conn)
    })
    .await?;
    Ok(Json(stored))
}

// ---------------------------------------------------------------------------
// data directory
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDirRequest {
    path: String,
}

/// Switch the database this server serves, mirroring `nigel load` and then
/// doing the three things a *running* server additionally has to.
///
/// Rewriting settings.json alone would leave every later request reading the
/// old database under the new directory's name. So the path this process holds
/// is rebound too, the password global is cleared (an encrypted target must
/// come up locked rather than inherit the previous database's key), and the
/// failed-attempt budget is reset, because that budget belongs to a database
/// rather than to a process.
async fn post_data_dir(
    State(state): State<AppState>,
    request: Result<ApiJson<DataDirRequest>, ApiError>,
) -> ApiResult<Json<StatusResponse>> {
    if state.mode() == Mode::Shared {
        return Err(ApiError::shared_mode(
            "A shared server keeps its books where they are. Change the folder on the server \
             with `nigel load`, then restart `nigel serve`.",
        ));
    }
    let ApiJson(request) = request?;
    if request.path.trim().is_empty() {
        return Err(ApiError::bad_request("A data directory path is required."));
    }

    let resolved = PathBuf::from(settings::shellexpand_path(request.path.trim()));
    let db_path = resolved.join("nigel.db");
    if !db_path.exists() {
        return Err(ApiError::bad_request(format!(
            "No database found at {}. Run `nigel init --data-dir {}` to create one.",
            db_path.display(),
            resolved.display()
        )));
    }

    {
        let gate = state.db_gate.clone().write_owned().await;
        let mut stored = settings::try_load_settings()?;

        // The migration and the rebind run in one task that owns the guard, so
        // a request cancelled partway cannot release the gate while the target
        // is open, nor leave the switch half made.
        let switch = state.clone();
        let (_gate, switched) = super::spawn_blocking_holding(gate, move || -> ApiResult<()> {
            // Everything that can fail happens before anything is committed. A
            // target this build cannot open must leave the switch un-made:
            // rebinding first and discovering the problem afterwards would
            // strand the server on a database it cannot serve, and settings.json
            // would send it back there on the next start.
            if !db::is_encrypted(&db_path)? {
                // Opened with no password explicitly rather than through
                // `get_connection`: the process global still holds the
                // *current* database's key at this point, and applying it to a
                // plaintext file would fail. The same pre-flight `nigel serve`
                // runs at startup, so a target written by an older version is
                // migrated before the first read. An encrypted one is skipped;
                // unlocking migrates it.
                let conn = db::open_connection(&db_path, None)?;
                db::init_db(&conn).map_err(ApiError::internal)?;
            }

            stored.data_dir = resolved.to_string_lossy().to_string();
            settings::save_settings(&stored)?;

            db::set_db_password(None);
            switch.set_db_path(db_path);
            switch.unlock.reset();
            Ok(())
        })
        .await?;
        switched?;
    }

    state.refresh_mode().await;
    Ok(Json(current_status(&state).await?))
}

// ---------------------------------------------------------------------------
// database password
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPasswordRequest {
    new_password: Secret,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordRequest {
    current_password: Secret,
    new_password: Secret,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovePasswordRequest {
    current_password: Secret,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasswordStateResponse {
    encrypted: bool,
    locked: bool,
}

/// Decode a password body without letting the rejection quote it.
///
/// The same reasoning `POST /api/unlock` documents: serde's type-mismatch
/// messages include the offending value, and `ApiJson`'s rejection path passes
/// that text straight through. These three routes carry passwords, so they get
/// a fixed message instead of whatever the deserializer wanted to say.
fn password_body<T>(body: Result<Json<T>, JsonRejection>, shape: &str) -> ApiResult<T> {
    body.map(|Json(value)| value)
        .map_err(|_| ApiError::bad_request(format!("Expected a JSON body of the form {shape}.")))
}

/// A shared server's books password is the credential `nigel serve` unlocks
/// with, so it changes only on the server.
fn refuse_shared(state: &AppState) -> ApiResult<()> {
    if state.mode() == Mode::Shared {
        return Err(ApiError::shared_mode(
            "A shared server's books password is changed on the server. Use `nigel password` \
             there, then update the credential `nigel serve` unlocks with.",
        ));
    }
    Ok(())
}

/// Encrypt a plaintext database.
async fn post_password_set(
    State(state): State<AppState>,
    body: Result<Json<SetPasswordRequest>, JsonRejection>,
) -> ApiResult<Json<PasswordStateResponse>> {
    refuse_shared(&state)?;
    let request = password_body(body, "{\"newPassword\": \"...\"}")?;
    let new_password = trimmed_new_password(&request.new_password)?;

    // Taken before the path is read, so a data-directory switch that lands
    // between the two cannot leave this encrypting the database it replaced.
    let gate = state.db_gate.clone().write_owned().await;
    let db_path = state.db_path();
    if db::is_encrypted(&db_path)? {
        return Err(already_encrypted());
    }
    let (_gate, encrypted) = super::spawn_blocking_holding(gate, move || -> ApiResult<()> {
        password::encrypt_database(&db_path, &new_password)?;
        // Only after the file is genuinely encrypted: the reverse order leaves
        // this process holding a key for a database that is still plaintext.
        db::set_db_password(Some(new_password));
        Ok(())
    })
    .await?;
    encrypted?;

    Ok(Json(PasswordStateResponse {
        encrypted: true,
        locked: false,
    }))
}

/// Change the password on an encrypted database.
async fn post_password_change(
    State(state): State<AppState>,
    body: Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> ApiResult<Json<PasswordStateResponse>> {
    refuse_shared(&state)?;
    let request = password_body(
        body,
        "{\"currentPassword\": \"...\", \"newPassword\": \"...\"}",
    )?;
    let new_password = trimmed_new_password(&request.new_password)?;
    let current = Zeroizing::new(request.current_password.expose().trim().to_string());

    let gate = state.db_gate.clone().write_owned().await;
    let db_path = state.db_path();
    if !db::is_encrypted(&db_path)? {
        return Err(not_encrypted());
    }
    let gate = verify_current_password(&state, gate, &db_path, &current).await?;

    let (_gate, rekeyed) = super::spawn_blocking_holding(gate, move || -> ApiResult<()> {
        password::rekey_database(&db_path, &current, &new_password)?;
        db::set_db_password(Some(new_password));
        Ok(())
    })
    .await?;
    rekeyed?;

    Ok(Json(PasswordStateResponse {
        encrypted: true,
        locked: false,
    }))
}

/// Decrypt a database, removing its password.
async fn post_password_remove(
    State(state): State<AppState>,
    body: Result<Json<RemovePasswordRequest>, JsonRejection>,
) -> ApiResult<Json<PasswordStateResponse>> {
    refuse_shared(&state)?;
    let request = password_body(body, "{\"currentPassword\": \"...\"}")?;
    let current = Zeroizing::new(request.current_password.expose().trim().to_string());

    let gate = state.db_gate.clone().write_owned().await;
    let db_path = state.db_path();
    if !db::is_encrypted(&db_path)? {
        return Err(not_encrypted());
    }
    let gate = verify_current_password(&state, gate, &db_path, &current).await?;

    let (_gate, decrypted) = super::spawn_blocking_holding(gate, move || -> ApiResult<()> {
        password::decrypt_database(&db_path, &current)?;
        db::set_db_password(None);
        Ok(())
    })
    .await?;
    decrypted?;

    Ok(Json(PasswordStateResponse {
        encrypted: false,
        locked: false,
    }))
}

/// Check the supplied current password, throttled by the same gate the unlock
/// endpoint uses.
///
/// Sharing that counter is the point: guessing a password through the change
/// endpoint has to cost exactly what guessing it through unlock costs, or the
/// throttle is decoration. Validating up front also keeps a wrong password a
/// clean `401` instead of the `NotADatabase` failure `rekey_database` would
/// raise a moment later.
///
/// **The caller hands over its `db_gate` write guard and gets it back.** Both
/// callers go on to rewrite the database file, so they hold the write side
/// across the check and the rewrite together — taking a read guard here would
/// deadlock against it, and releasing between the two would let a
/// data-directory switch land in the middle. The check's own task holds the
/// guard while its connection is open.
async fn verify_current_password(
    state: &AppState,
    gate: OwnedRwLockWriteGuard<()>,
    db_path: &std::path::Path,
    current: &str,
) -> ApiResult<OwnedRwLockWriteGuard<()>> {
    let path = db_path.to_path_buf();
    let candidate = Zeroizing::new(current.to_string());
    let (gate, valid) =
        super::spawn_blocking_holding(gate, move || db::validate_password(&path, &candidate))
            .await?;
    // The error text is dropped: the key is applied as literal SQL in a
    // `PRAGMA key` statement, which rusqlite prints back in its message.
    let valid = valid
        .map_err(|_| ApiError::internal("Couldn't open the database to check the password."))?;
    if valid {
        state.unlock.reset();
        return Ok(gate);
    }

    // The gate is released before the backoff: a wrong password rewrites
    // nothing, and holding the write side through a delay of up to the cap
    // would stall every other request to the database for the same time.
    drop(gate);
    let (attempts_remaining, delay) = state.unlock.record_failure();
    tokio::time::sleep(delay).await;
    Err(ApiError::invalid_password(
        attempts_remaining,
        delay.as_millis(),
    ))
}

/// Trim as `prompt_and_confirm` and the TUI's password screen both do, so a
/// password set from the web can always be typed back in from the terminal.
///
/// Control characters are refused for the same reason. `encrypt_database` binds
/// the key as a parameter and so accepts anything, but every later open applies
/// it through `PRAGMA key = '…'` as literal SQL, which cannot tokenize an
/// embedded NUL. A password containing one encrypts the database and then locks
/// its owner out permanently: it cannot be typed at a terminal prompt, and it
/// cannot survive `NIGEL_DB_PASSWORD` either, since a NUL terminates the value.
fn trimmed_new_password(secret: &Secret) -> ApiResult<Zeroizing<String>> {
    let trimmed = secret.expose().trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request(
            "The password cannot be empty. Use `password/remove` to decrypt the database.",
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "The password cannot contain control characters.",
        ));
    }
    Ok(Zeroizing::new(trimmed.to_string()))
}

fn already_encrypted() -> ApiError {
    ApiError::conflict(
        "This database is already encrypted. Change the password instead.",
        serde_json::json!({ "reason": "already_encrypted" }),
    )
}

fn not_encrypted() -> ApiError {
    ApiError::conflict(
        "This database is not encrypted. Set a password first.",
        serde_json::json!({ "reason": "not_encrypted" }),
    )
}

#[cfg(test)]
mod tests {
    use crate::server::testutil::*;
    use axum::http::StatusCode;
    use serde_json::json;

    /// Every test here writes settings.json, so every one needs the redirect.
    fn fixture() -> (TempConfig, tempfile::TempDir, std::path::PathBuf) {
        let config = TempConfig::new();
        let (dir, db_path) = seeded_db();
        (config, dir, db_path)
    }

    // -- the letterhead -----------------------------------------------------

    /// A 2x1 PNG as the SPA's `FileReader` would hand it over.
    fn png_data_uri() -> String {
        use base64::Engine as _;
        let png: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae,
            0x42, 0x60, 0x82,
        ];
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        )
    }

    #[tokio::test]
    async fn get_company_answers_all_five_fields() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/settings/company", &token).await;
        for field in ["name", "address", "phone", "logo", "paymentInstructions"] {
            assert_eq!(body[field], "", "{field} missing or set: {body}");
        }
    }

    #[tokio::test]
    async fn put_company_writes_all_five_and_trims_them() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);
        let logo = png_data_uri();

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &json!({
                "name": "  Bluepeak LLC  ",
                "address": "  P.O. Box 1234\nSpringfield, CA 90001  ",
                "phone": "  619.555.0123  ",
                "logo": logo,
                "paymentInstructions": "  Wells Fargo\nRouting 121000248  ",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "Bluepeak LLC", "not trimmed");
        assert_eq!(body["address"], "P.O. Box 1234\nSpringfield, CA 90001");
        assert_eq!(body["phone"], "619.555.0123");
        assert_eq!(
            body["paymentInstructions"],
            "Wells Fargo\nRouting 121000248"
        );

        let after = ok_json(&app, "/api/settings/company", &token).await;
        assert_eq!(after, body);
        // The sidebar and the document title still read the name from status.
        assert_eq!(
            status_json(&app, &token).await["companyName"],
            "Bluepeak LLC"
        );
    }

    #[tokio::test]
    async fn put_company_with_an_empty_field_clears_that_key() {
        // Parity with the TUI settings screen, where blanking a field clears
        // the value rather than being refused.
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let filled = json!({
            "name": "Bluepeak LLC",
            "address": "P.O. Box 1234",
            "phone": "619.555.0123",
            "logo": png_data_uri(),
            "paymentInstructions": "Wells Fargo",
        });
        put_json(&app, "/api/settings/company", &token, &filled).await;

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &json!({
                "name": "",
                "address": "",
                "phone": "",
                "logo": "",
                "paymentInstructions": "",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        for field in ["name", "address", "phone", "logo", "paymentInstructions"] {
            assert_eq!(body[field], "", "{field} survived: {body}");
        }
        assert_eq!(status_json(&app, &token).await["companyName"], "");
    }

    #[tokio::test]
    async fn put_company_with_a_bad_logo_is_a_400_and_writes_nothing() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        put_json(
            &app,
            "/api/settings/company",
            &token,
            &json!({
                "name": "Bluepeak LLC",
                "address": "P.O. Box 1234",
                "phone": "619.555.0123",
                "logo": "",
                "paymentInstructions": "Wells Fargo",
            }),
        )
        .await;

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &json!({
                "name": "Someone Else",
                "address": "",
                "phone": "",
                "logo": "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
                "paymentInstructions": "",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("image/svg+xml"),
            "the refusal names the type: {body}"
        );

        let after = ok_json(&app, "/api/settings/company", &token).await;
        assert_eq!(after["name"], "Bluepeak LLC", "nothing was written");
        assert_eq!(after["address"], "P.O. Box 1234");
        assert_eq!(after["paymentInstructions"], "Wells Fargo");
    }

    #[tokio::test]
    async fn the_email_greetings_default_empty_round_trip_and_survive_an_omitting_put() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/settings/company", &token).await;
        assert_eq!(body["invoiceEmailGreeting"], "", "{body}");
        assert_eq!(body["documentEmailGreeting"], "", "{body}");

        let letterhead = json!({
            "name": "Initech",
            "address": "",
            "phone": "",
            "logo": "",
            "paymentInstructions": "",
        });
        let mut with_greetings = letterhead.clone();
        with_greetings["invoiceEmailGreeting"] = json!("  Thanks, Acme.\nInvoice below.  ");
        with_greetings["documentEmailGreeting"] = json!("  Here is the SOW, Globex.  ");
        let (status, body) = put_json(&app, "/api/settings/company", &token, &with_greetings).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["invoiceEmailGreeting"],
            "Thanks, Acme.\nInvoice below."
        );
        assert_eq!(body["documentEmailGreeting"], "Here is the SOW, Globex.");
        assert_eq!(ok_json(&app, "/api/settings/company", &token).await, body);

        // A body without the two fields leaves them as they were.
        let (status, body) = put_json(&app, "/api/settings/company", &token, &letterhead).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["invoiceEmailGreeting"],
            "Thanks, Acme.\nInvoice below."
        );
        assert_eq!(body["documentEmailGreeting"], "Here is the SOW, Globex.");

        let mut cleared = letterhead.clone();
        cleared["invoiceEmailGreeting"] = json!("");
        cleared["documentEmailGreeting"] = json!("   ");
        let (_, body) = put_json(&app, "/api/settings/company", &token, &cleared).await;
        assert_eq!(body["invoiceEmailGreeting"], "");
        assert_eq!(body["documentEmailGreeting"], "");
    }

    #[tokio::test]
    async fn the_reminder_greeting_and_sign_off_round_trip_and_are_checked() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let body = ok_json(&app, "/api/settings/company", &token).await;
        assert_eq!(body["reminderEmailGreeting"], "", "{body}");
        assert_eq!(body["emailSignOff"], "", "{body}");

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({
                "reminderEmailGreeting": "  Hi ${firstName}, ${daysOverdue} days.  ",
                "emailSignOff": "  Thanks,\n${companyName}  ",
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["reminderEmailGreeting"],
            "Hi ${firstName}, ${daysOverdue} days."
        );
        assert_eq!(body["emailSignOff"], "Thanks,\n${companyName}");
        assert_eq!(ok_json(&app, "/api/settings/company", &token).await, body);

        // Absent leaves them alone.
        let (_, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({})),
        )
        .await;
        assert_eq!(body["emailSignOff"], "Thanks,\n${companyName}");

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({ "emailSignOff": "Thanks, ${firstName}" })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["details"]["field"], "emailSignOff");
        assert_eq!(body["error"]["details"]["placeholder"], "firstName");
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("The email sign-off: "));

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({ "reminderEmailGreeting": "Hi ${firstName," })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["details"]["field"], "reminderEmailGreeting");
        assert_eq!(body["error"]["details"]["unclosed"], true, "{body}");

        let long = "a".repeat(crate::invoicing::greeting::EMAIL_GREETING_MAX_CHARS + 1);
        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({ "reminderEmailGreeting": "Hi", "emailSignOff": long })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["details"]["field"], "emailSignOff");
        let after = ok_json(&app, "/api/settings/company", &token).await;
        assert_eq!(
            after["reminderEmailGreeting"], "Hi ${firstName}, ${daysOverdue} days.",
            "nothing was written: {after}"
        );

        let (_, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({ "reminderEmailGreeting": "", "emailSignOff": " " })),
        )
        .await;
        assert_eq!(body["reminderEmailGreeting"], "");
        assert_eq!(body["emailSignOff"], "");
    }

    #[tokio::test]
    async fn a_greeting_over_the_limit_is_a_422_and_writes_nothing() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let long = "a".repeat(crate::invoicing::greeting::EMAIL_GREETING_MAX_CHARS + 1);
        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &json!({
                "name": "Initech",
                "address": "",
                "phone": "",
                "logo": "",
                "paymentInstructions": "",
                "invoiceEmailGreeting": "Thanks, Acme.",
                "documentEmailGreeting": long,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "greeting_invalid");
        assert_eq!(
            body["error"]["details"]["maxChars"],
            crate::invoicing::greeting::EMAIL_GREETING_MAX_CHARS
        );

        assert_eq!(body["error"]["details"]["field"], "documentEmailGreeting");
        assert!(
            body["error"]["details"].get("placeholder").is_none(),
            "{body}"
        );

        let after = ok_json(&app, "/api/settings/company", &token).await;
        assert_eq!(after["name"], "", "nothing was written: {after}");
        assert_eq!(after["invoiceEmailGreeting"], "");
    }

    fn letterhead_with(greetings: serde_json::Value) -> serde_json::Value {
        let mut body = json!({
            "name": "Initech",
            "address": "",
            "phone": "",
            "logo": "",
            "paymentInstructions": "",
        });
        for (key, value) in greetings.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    }

    #[tokio::test]
    async fn a_placeholder_the_kind_does_not_offer_is_a_422_naming_the_field_and_writes_nothing() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({
                "invoiceEmailGreeting": "Thanks, Acme.",
                "documentEmailGreeting": "${invoiceNumber}",
            })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "greeting_invalid");
        let details = &body["error"]["details"];
        assert_eq!(details["field"], "documentEmailGreeting", "{body}");
        assert_eq!(details["placeholder"], "invoiceNumber", "{body}");
        assert!(details.get("maxChars").is_none(), "{body}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(
            message.starts_with("The document email greeting: "),
            "{message}"
        );
        let after = ok_json(&app, "/api/settings/company", &token).await;
        assert_eq!(after["name"], "", "nothing was written: {after}");
        assert_eq!(after["invoiceEmailGreeting"], "", "{after}");

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({ "invoiceEmailGreeting": "${documentTitle}" })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["details"]["field"], "invoiceEmailGreeting");
        assert_eq!(body["error"]["details"]["placeholder"], "documentTitle");
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("The invoice email greeting: "));

        let (status, body) = put_json(
            &app,
            "/api/settings/company",
            &token,
            &letterhead_with(json!({ "invoiceEmailGreeting": "${invoiceNumber}" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["invoiceEmailGreeting"], "${invoiceNumber}");
    }

    #[test]
    fn a_failed_read_is_an_error_rather_than_a_blank_letterhead() {
        let (_config, _dir, db_path) = fixture();
        let conn = crate::db::get_connection(&db_path).unwrap();
        conn.execute_batch("DROP TABLE metadata").unwrap();
        assert!(super::read_company(&conn).is_err());
    }

    #[tokio::test]
    async fn the_old_company_name_route_is_gone() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (status, _) = put_json(
            &app,
            "/api/settings/company-name",
            &token,
            &json!({ "name": "Bluepeak LLC" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    // -- application settings ----------------------------------------------

    #[tokio::test]
    async fn app_settings_report_the_defaults_then_the_edit() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let before = ok_json(&app, "/api/settings/app", &token).await;
        assert_eq!(before["updateCheck"], true, "default");

        let (status, body) = put_json(
            &app,
            "/api/settings/app",
            &token,
            &json!({ "updateCheck": false }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["updateCheck"], false);

        let after = ok_json(&app, "/api/settings/app", &token).await;
        assert_eq!(after["updateCheck"], false, "did not survive a reread");
    }

    #[tokio::test]
    async fn app_settings_ignore_fields_the_web_may_not_write() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (status, body) = put_json(
            &app,
            "/api/settings/app",
            &token,
            &json!({ "updateCheck": true, "userName": "someone else" }),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["userName"], "", "userName is not web-editable");
    }

    /// A settings.json that does not parse is an error on every surface the
    /// SPA reads it through, and every route that writes it refuses.
    #[tokio::test]
    async fn a_malformed_settings_file_is_an_error_and_is_never_written() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);
        let bytes = crate::settings::write_malformed_settings();

        for uri in ["/api/status", "/api/settings/app"] {
            let (status, body) = get_json(&app, uri, &token).await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{uri}: {body}");
            assert_eq!(
                body["error"]["details"]["reason"], "settings_unreadable",
                "{uri}: {body}"
            );
            assert!(
                body["error"]["message"]
                    .as_str()
                    .expect("message")
                    .contains("settings.json"),
                "{uri}: {body}"
            );
        }

        let (status, body) = put_json(
            &app,
            "/api/settings/app",
            &token,
            &json!({ "updateCheck": false }),
        )
        .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");

        let (_other_dir, other_db) = temp_db();
        let (status, body) = post_json(
            &app,
            "/api/settings/data-dir",
            &token,
            &json!({ "path": other_db.parent().unwrap().to_string_lossy() }),
        )
        .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert_eq!(
            body["error"]["details"]["reason"], "settings_unreadable",
            "{body}"
        );

        crate::settings::assert_settings_untouched(&bytes);
    }

    // -- data directory -----------------------------------------------------

    #[tokio::test]
    async fn switching_data_dir_rebinds_the_running_server() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        // A second database with an account the first one does not have: the
        // whole point is proving later reads land on the new file, not just
        // that settings.json was rewritten.
        let (_other_dir, other_db) = temp_db();
        let conn = crate::db::open_connection(&other_db, None).expect("open db");
        conn.execute(
            "INSERT INTO accounts (name, account_type) VALUES ('Second Books', 'checking')",
            [],
        )
        .expect("account");
        drop(conn);
        let other_root = other_db.parent().unwrap().to_path_buf();
        // The route resolves the path it is handed, so what comes back is the
        // resolved one — on macOS the tempdir's `/var` is a symlink into
        // `/private/var`, and the two spellings are not equal as strings.
        let resolved = std::fs::canonicalize(&other_root)
            .expect("canonicalize")
            .to_string_lossy()
            .to_string();

        let (status, body) = post_json(
            &app,
            "/api/settings/data-dir",
            &token,
            &json!({ "path": other_root.to_string_lossy() }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["dataDir"], resolved);

        let accounts = ok_json(&app, "/api/accounts", &token).await;
        let names: Vec<&str> = accounts
            .as_array()
            .expect("array")
            .iter()
            .map(|a| a["name"].as_str().expect("name"))
            .collect();
        assert_eq!(names, ["Second Books"], "still reading the old database");

        assert_eq!(
            crate::settings::load_settings().data_dir,
            resolved,
            "settings.json was not rewritten"
        );
    }

    #[tokio::test]
    async fn switching_to_an_encrypted_database_relocks_the_server() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (_other_dir, other_db) = temp_db();
        encrypt(&other_db);
        let other_root = other_db.parent().unwrap().to_path_buf();

        let (status, body) = post_json(
            &app,
            "/api/settings/data-dir",
            &token,
            &json!({ "path": other_root.to_string_lossy() }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["encrypted"], true);
        assert_eq!(body["locked"], true, "inherited the old database's key");

        let (status, _) = get_json(&app, "/api/accounts", &token).await;
        assert_eq!(status, StatusCode::LOCKED);

        // ...and the target's own password opens it.
        let (status, _) = post_json(
            &app,
            "/api/unlock",
            &token,
            &json!({ "password": PASSWORD }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn switching_to_a_directory_with_no_database_changes_nothing() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);
        let empty = tempfile::tempdir().expect("tempdir");

        let (status, body) = post_json(
            &app,
            "/api/settings/data-dir",
            &token,
            &json!({ "path": empty.path().to_string_lossy() }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], "bad_request");

        // The original database is still the one being served.
        assert_eq!(
            status_json(&app, &token).await["dataDir"],
            db_path.parent().unwrap().to_string_lossy().to_string()
        );
    }

    #[tokio::test]
    async fn a_target_that_cannot_be_opened_leaves_the_switch_un_made() {
        // The failure has to happen after the exists() pre-check and inside the
        // part that used to commit first: a rebind that fails halfway would
        // strand the server on a database it cannot serve, and settings.json
        // would send it back there on the next start.
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);
        let before = crate::settings::load_settings().data_dir;

        let broken = tempfile::tempdir().expect("tempdir");
        // A directory where the database file should be: it exists, so the
        // pre-check passes, and every attempt to read it fails.
        std::fs::create_dir(broken.path().join("nigel.db")).expect("mkdir");

        let (status, body) = post_json(
            &app,
            "/api/settings/data-dir",
            &token,
            &json!({ "path": broken.path().to_string_lossy() }),
        )
        .await;
        assert!(!status.is_success(), "switch reported success: {body}");

        assert_eq!(
            status_json(&app, &token).await["dataDir"],
            db_path.parent().unwrap().to_string_lossy().to_string(),
            "the server was rebound by a switch that failed"
        );
        assert_eq!(
            crate::settings::load_settings().data_dir,
            before,
            "settings.json was rewritten by a switch that failed"
        );
        // ...and the original database is still readable.
        let (status, _) = get_json(&app, "/api/accounts", &token).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn an_empty_data_dir_path_is_refused() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/settings/data-dir",
            &token,
            &json!({ "path": "  " }),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    // -- password -----------------------------------------------------------

    #[tokio::test]
    async fn setting_a_password_encrypts_and_stays_unlocked() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/settings/password/set",
            &token,
            &json!({ "newPassword": "hunter2" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["encrypted"], true);
        assert_eq!(body["locked"], false);

        let status_body = status_json(&app, &token).await;
        assert_eq!(status_body["encrypted"], true);
        assert_eq!(status_body["locked"], false);

        // The process kept the key, so reads keep working without an unlock.
        let (status, _) = get_json(&app, "/api/accounts", &token).await;
        assert_eq!(status, StatusCode::OK);

        assert!(crate::db::validate_password(&db_path, "hunter2").expect("validate"));
        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn setting_a_password_on_an_encrypted_database_is_a_conflict() {
        let (_config, _dir, db_path) = fixture();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);
        crate::db::set_db_password_for_tests(Some(zeroize::Zeroizing::new(PASSWORD.to_string())));

        let (status, body) = post_json(
            &app,
            "/api/settings/password/set",
            &token,
            &json!({ "newPassword": "hunter2" }),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["details"]["reason"], "already_encrypted");
        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn an_empty_new_password_is_refused() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (status, body) = post_json(
            &app,
            "/api/settings/password/set",
            &token,
            &json!({ "newPassword": "   " }),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(!crate::db::is_encrypted(&db_path).expect("probe"));
    }

    /// A password SQLCipher accepts but `PRAGMA key = '…'` cannot tokenize
    /// encrypts the database and then locks its owner out of it for good.
    #[tokio::test]
    async fn a_new_password_holding_a_control_character_is_refused() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        for password in ["ab\u{0}cd", "line\nbreak", "tab\there"] {
            let (status, body) = post_json(
                &app,
                "/api/settings/password/set",
                &token,
                &json!({ "newPassword": password }),
            )
            .await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{password:?}: {body}");
            assert!(
                !crate::db::is_encrypted(&db_path).expect("probe"),
                "{password:?} encrypted the database"
            );
        }
    }

    #[tokio::test]
    async fn changing_the_password_swaps_which_one_opens_the_database() {
        let (_config, _dir, db_path) = fixture();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);
        crate::db::set_db_password_for_tests(Some(zeroize::Zeroizing::new(PASSWORD.to_string())));

        let (status, body) = post_json(
            &app,
            "/api/settings/password/change",
            &token,
            &json!({ "currentPassword": PASSWORD, "newPassword": "a new one" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");

        assert!(crate::db::validate_password(&db_path, "a new one").expect("validate"));
        assert!(!crate::db::validate_password(&db_path, PASSWORD).expect("validate"));
        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn a_wrong_current_password_is_refused_and_costs_an_attempt() {
        let (_config, _dir, db_path) = fixture();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);
        crate::db::set_db_password_for_tests(Some(zeroize::Zeroizing::new(PASSWORD.to_string())));

        let (status, body) = post_json(
            &app,
            "/api/settings/password/change",
            &token,
            &json!({ "currentPassword": "not it", "newPassword": "a new one" }),
        )
        .await;

        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["error"]["code"], "invalid_password");
        assert_eq!(
            body["error"]["details"]["attemptsRemaining"], 2,
            "shares the unlock budget"
        );
        // The old password still opens the database: nothing was rekeyed.
        assert!(crate::db::validate_password(&db_path, PASSWORD).expect("validate"));
        crate::db::set_db_password_for_tests(None);
    }

    /// A wrong current password is held back by the unlock backoff, and the
    /// rest of the server goes on answering meanwhile: the database gate is
    /// released before the delay, not held through it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_backoff_for_a_wrong_password_does_not_hold_the_database_gate() {
        let (_config, _dir, db_path) = fixture();
        encrypt(&db_path);
        crate::db::set_db_password_for_tests(Some(zeroize::Zeroizing::new(PASSWORD.to_string())));
        let token = crate::server::auth::generate_token();
        let state = crate::server::state::AppState::new(db_path.clone(), token.clone());
        let app = crate::server::build_router(state.clone());
        // Past the free attempts, so the next failure waits four seconds.
        for _ in 0..4 {
            state.unlock.record_failure();
        }

        let change = {
            let (app, token) = (app.clone(), token.clone());
            tokio::spawn(async move {
                post_json(
                    &app,
                    "/api/settings/password/change",
                    &token,
                    &json!({ "currentPassword": "not it", "newPassword": "a new one" }),
                )
                .await
            })
        };
        // The fifth failure is recorded just before the delay starts.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while state.unlock.failures() < 5 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the wrong password was never checked");

        let (status, body) = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            get_json(&app, "/api/accounts", &token),
        )
        .await
        .expect("a read waited on the backoff");
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!change.is_finished(), "the backoff was skipped");

        let (status, _) = change.await.expect("change task");
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn removing_the_password_decrypts_the_database() {
        let (_config, _dir, db_path) = fixture();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);
        crate::db::set_db_password_for_tests(Some(zeroize::Zeroizing::new(PASSWORD.to_string())));

        let (status, body) = post_json(
            &app,
            "/api/settings/password/remove",
            &token,
            &json!({ "currentPassword": PASSWORD }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["encrypted"], false);

        assert!(!crate::db::is_encrypted(&db_path).expect("probe"));
        assert!(crate::db::get_db_password().is_none(), "key still held");

        let status_body = status_json(&app, &token).await;
        assert_eq!(status_body["encrypted"], false);
        assert_eq!(status_body["locked"], false);

        let (status, _) = get_json(&app, "/api/accounts", &token).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn changing_or_removing_on_a_plaintext_database_is_a_conflict() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        for (uri, body) in [
            (
                "/api/settings/password/change",
                json!({ "currentPassword": "x", "newPassword": "y" }),
            ),
            (
                "/api/settings/password/remove",
                json!({ "currentPassword": "x" }),
            ),
        ] {
            let (status, response) = post_json(&app, uri, &token, &body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{uri}: {response}");
            assert_eq!(
                response["error"]["details"]["reason"], "not_encrypted",
                "for {uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_malformed_password_body_is_refused_without_quoting_it() {
        // ApiJson's rejection echoes the deserializer's message, which quotes
        // the offending value. These routes carry passwords, so they decode by
        // hand — the same reasoning /api/unlock documents.
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        for uri in [
            "/api/settings/password/set",
            "/api/settings/password/change",
            "/api/settings/password/remove",
        ] {
            let (status, body) = post_json(&app, uri, &token, &json!({ "oops": "s3cret" })).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert!(
                !body.to_string().contains("s3cret"),
                "{uri} echoed the body: {body}"
            );
        }
    }

    #[tokio::test]
    async fn a_password_never_appears_in_a_response() {
        let (_config, _dir, db_path) = fixture();
        let (app, token) = app_for(&db_path);

        let (_, body) = post_json(
            &app,
            "/api/settings/password/set",
            &token,
            &json!({ "newPassword": "swordfish" }),
        )
        .await;
        assert!(!body.to_string().contains("swordfish"), "leaked in {body}");

        crate::db::set_db_password_for_tests(None);
    }

    /// The trimmed copy of a new password is what crosses await points, moves
    /// into the blocking task and lands in the process global, so it carries
    /// `Secret`'s zeroize-on-drop all the way there. The annotations are the
    /// assertion: a plain `String` anywhere on that path does not compile.
    #[test]
    fn a_password_derived_from_a_secret_is_zeroized_on_drop() {
        let secret = crate::server::secret::Secret::from("  swordfish  ".to_string());
        let password: zeroize::Zeroizing<String> =
            super::trimmed_new_password(&secret).expect("valid");
        assert_eq!(password.as_str(), "swordfish");

        crate::db::set_db_password_for_tests(Some(password));
        let held: Option<zeroize::Zeroizing<String>> = crate::db::get_db_password();
        assert_eq!(held.as_deref().map(String::as_str), Some("swordfish"));
        crate::db::set_db_password_for_tests(None);
    }
}
