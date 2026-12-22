//! Shared scaffolding for the server tests: temporary databases, a router with
//! a valid session, and JSON request helpers.
//!
//! These tests move the process-global database password around, so the suite
//! runs under `--test-threads=1` (see `db.rs`); every constructor here clears
//! the global first so a test never inherits the previous one's key.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use rusqlite::Connection;
use tower::ServiceExt;

use super::auth;
use super::config::{PublicUrl, ServerConfig};
use super::mode::Mode;
use super::state::AppState;
use crate::identity::sessions::{self, SessionGrant, SessionKind};
use crate::identity::users::{self, NewUser, User};
use crate::identity::Role;

pub const HOST: &str = "127.0.0.1:5731";
pub const PASSWORD: &str = "correct horse battery staple";

/// A router with no database behind it, for tests that never reach one.
pub fn test_app() -> (Router, String) {
    let token = auth::generate_token();
    let state = AppState::new(PathBuf::from("/nonexistent/nigel.db"), token.clone());
    (super::build_router(state), token)
}

pub fn get_request(uri: &str) -> axum::http::request::Builder {
    Request::builder().uri(uri).header(header::HOST, HOST)
}

pub async fn body_bytes(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .expect("body")
        .to_vec()
}

pub async fn body_string(response: Response) -> String {
    String::from_utf8(body_bytes(response).await).expect("utf-8 body")
}

/// One response header as a string, empty when it is absent.
pub fn header_str(response: &Response, name: header::HeaderName) -> String {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

/// Fetch a route with a valid session and keep the whole response: an export
/// answers with bytes and headers, which `get_json` would throw away.
pub async fn get_response(app: &Router, uri: &str, token: &str) -> Response {
    app.clone()
        .oneshot(session_get(uri, token))
        .await
        .expect("response")
}

pub fn content_type(response: &Response) -> String {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

pub async fn json_body(response: Response) -> serde_json::Value {
    serde_json::from_str(&body_string(response).await).expect("json body")
}

/// A data directory holding an initialized, unencrypted database.
pub fn temp_db() -> (tempfile::TempDir, PathBuf) {
    crate::db::set_db_password_for_tests(None);
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nigel.db");
    let conn = crate::db::open_connection(&db_path, None).expect("open db");
    crate::db::init_db(&conn).expect("init db");
    (dir, db_path)
}

pub fn encrypt(db_path: &Path) {
    crate::password::encrypt_database(db_path, PASSWORD).expect("encrypt db");
}

/// Resolve settings from a temporary directory alone for the life of the guard
/// — `~/.config/nigel` redirected, and the `NIGEL_*` environment layer off.
///
/// Any test that reaches `settings::save_settings` — the whole settings-screen
/// surface — would otherwise rewrite the developer's real settings.json and
/// repoint their data directory at a tempdir that is about to be deleted. And
/// any test of the send or sync routes would otherwise resolve whatever
/// invoicing credentials the developer has exported, which on a configured
/// machine means a real invoice to a real client.
pub type TempConfig = crate::settings::TempConfigDir;

pub fn app_for(db_path: &Path) -> (Router, String) {
    let token = auth::generate_token();
    let state = AppState::new(db_path.to_path_buf(), token.clone());
    (super::build_router(state), token)
}

pub fn session_get(uri: &str, token: &str) -> Request<Body> {
    get_request(uri)
        .header(header::COOKIE, format!("nigel_session={token}"))
        .body(Body::empty())
        .expect("request")
}

pub fn session_post(uri: &str, token: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::HOST, HOST)
        .header(header::COOKIE, format!("nigel_session={token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .expect("request")
}

/// A request with a session cookie, a method, and an optional JSON body.
pub fn session_request(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, HOST)
        .header(header::COOKIE, format!("nigel_session={token}"));
    match body {
        Some(json) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json.to_owned()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

pub async fn send(app: &Router, request: Request<Body>) -> (StatusCode, serde_json::Value) {
    let uri = request.uri().to_string();
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    assert!(
        content_type(&response).starts_with("application/json"),
        "{uri} did not answer with JSON"
    );
    (status, json_body(response).await)
}

/// POST a JSON body with a valid session.
pub async fn post_json(
    app: &Router,
    uri: &str,
    token: &str,
    body: &serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    send(
        app,
        session_request("POST", uri, token, Some(&body.to_string())),
    )
    .await
}

/// PUT a JSON body with a valid session.
pub async fn put_json(
    app: &Router,
    uri: &str,
    token: &str,
    body: &serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    send(
        app,
        session_request("PUT", uri, token, Some(&body.to_string())),
    )
    .await
}

/// PATCH a JSON body with a valid session.
pub async fn patch_json(
    app: &Router,
    uri: &str,
    token: &str,
    body: &serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    send(
        app,
        session_request("PATCH", uri, token, Some(&body.to_string())),
    )
    .await
}

/// DELETE with a valid session.
pub async fn delete_json(app: &Router, uri: &str, token: &str) -> (StatusCode, serde_json::Value) {
    send(app, session_request("DELETE", uri, token, None)).await
}

/// A `multipart/form-data` body with one file field, built by hand — the
/// alternative is a client crate the production build has no use for.
pub fn multipart_body(field: &str, filename: &str, content: &[u8]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----nigeltestboundary";
    let mut body = format!(
        "--{BOUNDARY}\r\n\
         Content-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());

    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

/// A `multipart/form-data` body with text fields and, optionally, a file
/// field named `file`.
pub fn multipart_form(fields: &[(&str, &str)], file: Option<(&str, &[u8])>) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----nigeltestboundary";
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\n\
                 Content-Disposition: form-data; name=\"{name}\"\r\n\r\n\
                 {value}\r\n"
            )
            .as_bytes(),
        );
    }
    if let Some((filename, content)) = file {
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\n\
                 Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());

    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

/// POST a [`multipart_form`] with a valid session.
pub async fn post_multipart(
    app: &Router,
    uri: &str,
    token: &str,
    fields: &[(&str, &str)],
    file: Option<(&str, &[u8])>,
) -> (StatusCode, serde_json::Value) {
    let (content_type, body) = multipart_form(fields, file);
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::HOST, HOST)
        .header(header::COOKIE, format!("nigel_session={token}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .expect("request");
    send(app, request).await
}

/// POST a file to an upload route with a valid session.
pub async fn upload_file(
    app: &Router,
    uri: &str,
    token: &str,
    filename: &str,
    content: &[u8],
) -> (StatusCode, serde_json::Value) {
    let (content_type, body) = multipart_body("file", filename, content);
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::HOST, HOST)
        .header(header::COOKIE, format!("nigel_session={token}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .expect("request");
    send(app, request).await
}

pub fn unlock_body(password: &str) -> String {
    serde_json::json!({ "password": password }).to_string()
}

pub async fn status_json(app: &Router, token: &str) -> serde_json::Value {
    let response = app
        .clone()
        .oneshot(session_get("/api/status", token))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await
}

/// Fetch a route with a valid session and decode the JSON body.
pub async fn get_json(app: &Router, uri: &str, token: &str) -> (StatusCode, serde_json::Value) {
    let response = app
        .clone()
        .oneshot(session_get(uri, token))
        .await
        .expect("response");
    let status = response.status();
    assert!(
        content_type(&response).starts_with("application/json"),
        "{uri} did not answer with JSON"
    );
    (status, json_body(response).await)
}

/// Assert a route answers 200 and hand back the body.
pub async fn ok_json(app: &Router, uri: &str, token: &str) -> serde_json::Value {
    let (status, json) = get_json(app, uri, token).await;
    assert_eq!(status, StatusCode::OK, "GET {uri} returned {json}");
    json
}

/// Every route that reads the database, for tests that must hold across all of
/// them — the locked guard especially, where a route mounted in the wrong place
/// would silently answer while the database is still encrypted.
pub const DATA_ROUTES: [&str; 28] = [
    "/api/settings/app",
    "/api/reports/pnl",
    "/api/reports/expenses",
    "/api/reports/tax",
    "/api/reports/cashflow",
    "/api/reports/balance",
    "/api/reports/flagged",
    "/api/reports/register",
    "/api/reports/k1",
    "/api/accounts",
    "/api/categories",
    "/api/rules",
    "/api/imports",
    "/api/imports/formats",
    "/api/csv-profiles",
    "/api/review/queue",
    "/api/review/1",
    "/api/reconciliations",
    "/api/clients",
    "/api/clients/1",
    "/api/invoices",
    "/api/invoices/1248",
    "/api/invoices/aging",
    "/api/invoices/next-number",
    "/api/documents",
    "/api/documents/1",
    "/api/document-kinds",
    "/api/sync",
];

/// The invoice and document preview routes. Kept out of [`DATA_ROUTES`] for
/// the reason [`EXPORT_ROUTES`] is: a successful preview is a page or a PDF,
/// not JSON — only the failures share a shape with the rest of the API.
pub const PREVIEW_ROUTES: [&str; 4] = [
    "/api/invoices/1248/preview",
    "/api/invoices/1248/preview.pdf",
    "/api/documents/1/preview",
    "/api/documents/1/preview.pdf",
];

/// Every export route, named without the `format` each of them requires. They
/// are kept out of [`DATA_ROUTES`] because a successful export is bytes, not
/// JSON — only the failure cases share a shape with the rest of the API.
pub const EXPORT_ROUTES: [&str; 8] = [
    "/api/exports/pnl",
    "/api/exports/expenses",
    "/api/exports/tax",
    "/api/exports/cashflow",
    "/api/exports/balance",
    "/api/exports/flagged",
    "/api/exports/register",
    "/api/exports/k1",
];

/// Every non-`GET` route, as method, path, and a body good enough to reach the
/// handler. The locked guard has to refuse all of them: a mutation that slipped
/// past it would be changing a database nobody has unlocked.
///
/// Described by method rather than by effect because two of them write nothing
/// — `rules/test` and `imports/preview` are dry runs — and a rule stated as
/// "the ones that write" invites the next dry run to be left out of a list the
/// guard still has to cover.
pub const WRITE_ROUTES: [(&str, &str, &str); 51] = [
    ("POST", "/api/clients", r#"{"name":"X"}"#),
    ("PATCH", "/api/clients/1", r#"{"name":"X"}"#),
    ("DELETE", "/api/clients/1", ""),
    (
        "POST",
        "/api/invoices",
        r#"{"clientId":1,"issueDate":"2026-04-01","items":[{"description":"X","quantity":1,"unitAmount":1}]}"#,
    ),
    ("PATCH", "/api/invoices/1252", r#"{"notes":"X"}"#),
    ("POST", "/api/invoices/1252/duplicate", "{}"),
    ("POST", "/api/invoices/1252/void", "{}"),
    (
        "POST",
        "/api/invoices/1252/pay",
        r#"{"amount":1,"date":"2026-04-01"}"#,
    ),
    // Confirmed, so the locked and session guards are what refuse it rather
    // than the missing flag. Neither reaches a gateway here: both guards run as
    // middleware, before the handler that would resolve the invoicing settings
    // exists — which is the only reason a `confirm: true` body is safe to send
    // from a table.
    ("POST", "/api/invoices/1252/send", r#"{"confirm":true}"#),
    ("POST", "/api/invoices/1252/email-preview", "{}"),
    (
        "PUT",
        "/api/invoices/1252/reminders",
        r#"{"enabled":false}"#,
    ),
    ("POST", "/api/invoices/sync", "{}"),
    ("PATCH", "/api/rules/1", r#"{"priority":5}"#),
    ("DELETE", "/api/rules/1", ""),
    (
        "POST",
        "/api/reconcile",
        r#"{"account":"X","month":"2025-01","statementBalance":0}"#,
    ),
    ("PATCH", "/api/transactions/1", r#"{"flag":true}"#),
    ("PUT", "/api/settings/app", r#"{"updateCheck":true}"#),
    (
        "PUT",
        "/api/settings/company",
        r#"{"name":"X","address":"","phone":"","logo":"","paymentInstructions":""}"#,
    ),
    ("POST", "/api/settings/data-dir", r#"{"path":"/tmp"}"#),
    (
        "POST",
        "/api/settings/password/set",
        r#"{"newPassword":"x"}"#,
    ),
    (
        "POST",
        "/api/settings/password/change",
        r#"{"currentPassword":"x","newPassword":"y"}"#,
    ),
    (
        "POST",
        "/api/settings/password/remove",
        r#"{"currentPassword":"x"}"#,
    ),
    ("POST", "/api/categorize", "{}"),
    ("POST", "/api/review/1/apply", r#"{"categoryId":1}"#),
    ("POST", "/api/review/1/undo", "{}"),
    (
        "POST",
        "/api/accounts",
        r#"{"name":"X","accountType":"checking"}"#,
    ),
    ("PATCH", "/api/accounts/1", r#"{"name":"X"}"#),
    ("DELETE", "/api/accounts/1", ""),
    (
        "POST",
        "/api/categories",
        r#"{"name":"X","categoryType":"expense"}"#,
    ),
    ("PATCH", "/api/categories/1", r#"{"name":"X"}"#),
    ("DELETE", "/api/categories/1", ""),
    ("POST", "/api/rules", r#"{"pattern":"X","categoryId":1}"#),
    ("POST", "/api/rules/test", r#"{"pattern":"X"}"#),
    ("PATCH", "/api/documents/1", r#"{"title":"X"}"#),
    ("POST", "/api/documents/1/send", r#"{"confirm":true}"#),
    ("POST", "/api/documents/1/email-preview", "{}"),
    ("POST", "/api/documents/1/accept", r#"{"name":"X"}"#),
    (
        "POST",
        "/api/documents/1/request-changes",
        r#"{"name":"X","note":"X"}"#,
    ),
    ("POST", "/api/documents/1/decline", "{}"),
    ("POST", "/api/documents/1/countersign", r#"{"name":"X"}"#),
    ("POST", "/api/documents/1/withdraw", "{}"),
    ("POST", "/api/documents/sync", "{}"),
    ("POST", "/api/document-kinds/1/reactivate", "{}"),
    ("DELETE", "/api/imports/1", ""),
    // Bridge calls happen in the handler, after both guards; a refused
    // request never reaches the network.
    ("POST", "/api/sync/setup", r#"{"token":"x"}"#),
    ("POST", "/api/sync/accounts/refresh", "{}"),
    (
        "PUT",
        "/api/sync/accounts/map",
        r#"{"key":"x","account":null}"#,
    ),
    ("POST", "/api/sync/run", "{}"),
    // The guard runs before the extractors, so these bodies only have to reach
    // the router — the upload route never gets as far as wanting multipart.
    ("POST", "/api/imports/upload", "{}"),
    (
        "POST",
        "/api/imports/preview",
        r#"{"uploadId":"x","account":"X"}"#,
    ),
    (
        "POST",
        "/api/imports/confirm",
        r#"{"uploadId":"x","account":"X"}"#,
    ),
];

/// Send one entry of [`WRITE_ROUTES`].
pub async fn send_write(
    app: &Router,
    (method, uri, body): (&str, &str, &str),
    token: &str,
) -> (StatusCode, serde_json::Value) {
    let body = (!body.is_empty()).then_some(body);
    send(app, session_request(method, uri, token, body)).await
}

/// An initialized database with a fixed, hand-built data set.
///
/// The dates are literals rather than offsets from today so that a test pinning
/// a year or a month keeps meaning the same thing next January. Demo generation
/// would have been less typing and less stable.
pub fn seeded_db() -> (tempfile::TempDir, PathBuf) {
    let (dir, db_path) = temp_db();
    let conn = crate::db::open_connection(&db_path, None).expect("open db");
    seed(&conn);
    crate::documents::store::file_document(
        &conn,
        db_path.parent().unwrap(),
        &crate::documents::store::NewDocument {
            client_id: 1,
            kind: "Proposal",
            title: "Website rebuild",
        },
        &crate::documents::testing::fixture_pdf("seed"),
        "2026-10-05",
    )
    .expect("document");
    drop(conn);
    (dir, db_path)
}

fn category_id(conn: &Connection, name: &str) -> i64 {
    conn.query_row("SELECT id FROM categories WHERE name = ?1", [name], |row| {
        row.get(0)
    })
    .unwrap_or_else(|e| panic!("category {name}: {e}"))
}

/// One seeded transaction. A struct rather than a tuple so the fixture table
/// below reads as data instead of a row of unlabelled positions.
struct Fixture {
    account: i64,
    date: &'static str,
    description: &'static str,
    amount: f64,
    category: Option<i64>,
    vendor: Option<&'static str>,
    flagged: bool,
}

impl Fixture {
    fn new(account: i64, date: &'static str, description: &'static str, amount: f64) -> Self {
        Self {
            account,
            date,
            description,
            amount,
            category: None,
            vendor: None,
            flagged: false,
        }
    }

    fn categorized(mut self, category: i64, vendor: &'static str) -> Self {
        self.category = Some(category);
        self.vendor = Some(vendor);
        self
    }

    fn flagged(mut self) -> Self {
        self.flagged = true;
        self
    }
}

fn seed(conn: &Connection) {
    conn.execute(
        "INSERT INTO accounts (name, account_type, institution, last_four) \
         VALUES ('BofA Checking', 'checking', 'Bank of America', '1234')",
        [],
    )
    .expect("checking account");
    let checking = conn.last_insert_rowid();

    conn.execute(
        "INSERT INTO accounts (name, account_type, class) \
         VALUES ('BofA Credit Card', 'credit_card', 'liability')",
        [],
    )
    .expect("card account");
    let card = conn.last_insert_rowid();

    let services = category_id(conn, "Client Services");
    let software = category_id(conn, "Software & Subscriptions");
    let fees = category_id(conn, "Bank & Merchant Fees");

    conn.execute(
        "INSERT INTO imports (filename, account_id, record_count, checksum) \
         VALUES ('jan-2025.csv', ?1, 4, 'sum-jan')",
        [checking],
    )
    .expect("import");
    let import = conn.last_insert_rowid();

    // A second import with nothing attached: import history must still list it.
    conn.execute(
        "INSERT INTO imports (filename, account_id, record_count, checksum) \
         VALUES ('empty.csv', ?1, 0, 'sum-empty')",
        [card],
    )
    .expect("empty import");

    let rows = [
        Fixture::new(checking, "2025-01-15", "ACME CORP INVOICE 001", 5_000.00)
            .categorized(services, "Acme Corp"),
        Fixture::new(checking, "2025-02-10", "ADOBE CREATIVE CLOUD", -59.99)
            .categorized(software, "Adobe"),
        Fixture::new(checking, "2025-02-28", "MONTHLY SERVICE FEE", -12.00)
            .categorized(fees, "Bank of America"),
        Fixture::new(checking, "2025-03-05", "GLOBEX RETAINER", 2_500.00)
            .categorized(services, "Globex"),
        Fixture::new(checking, "2025-03-19", "ADOBE CREATIVE CLOUD", -59.99)
            .categorized(software, "Adobe"),
        // Uncategorized and flagged: the review queue and the flagged report
        // both need something to find.
        Fixture::new(card, "2025-03-22", "UNKNOWN VENDOR 8812", -240.50).flagged(),
        Fixture::new(card, "2024-11-04", "ACME CORP INVOICE 000", 1_200.00)
            .categorized(services, "Acme Corp"),
        Fixture::new(card, "2024-12-30", "ADOBE CREATIVE CLOUD", -49.99)
            .categorized(software, "Adobe"),
    ];

    for row in rows {
        conn.execute(
            "INSERT INTO transactions \
             (account_id, date, description, amount, category_id, vendor, is_flagged, import_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                row.account,
                row.date,
                row.description,
                row.amount,
                row.category,
                row.vendor,
                row.flagged,
                import
            ],
        )
        .expect("transaction");
    }

    conn.execute(
        "INSERT INTO rules (pattern, match_type, vendor, category_id, priority, hit_count) \
         VALUES ('ADOBE', 'contains', 'Adobe', ?1, 10, 3)",
        [software],
    )
    .expect("rule");
    conn.execute(
        "INSERT INTO rules (pattern, match_type, vendor, category_id, priority, hit_count) \
         VALUES ('SERVICE FEE', 'contains', NULL, ?1, 0, 1)",
        [fees],
    )
    .expect("rule");

    let profile = crate::importer::GenericCsvConfig {
        date_col: 0,
        desc_col: 1,
        amount_col: 3,
        date_format: "%m/%d/%Y".to_string(),
    };
    crate::importer::save_csv_profile(conn, "chase", &profile).expect("profile");

    seed_invoicing(conn);
}

/// The day the invoicing fixtures are read as of.
///
/// Every derived status and every aging bucket below is settled against this
/// date rather than the wall clock, for the same reason the transaction dates
/// are literals: a bucket boundary crossed overnight would otherwise change what
/// a committed fixture means.
pub const AS_OF: &str = "2026-03-15";

fn item(
    description: &str,
    quantity: f64,
    unit_amount: f64,
) -> crate::invoicing::invoices::NewLineItem {
    crate::invoicing::invoices::NewLineItem {
        description: description.to_string(),
        quantity,
        unit_amount,
    }
}

/// Three clients and one invoice per status, with literal dates.
///
/// It lives in the shared seed rather than beside the invoicing tests because
/// [`DATA_ROUTES`] names `/api/clients/1` and `/api/invoices/1248` by hand: a
/// detail route with nothing behind it would answer 404 in the very test that
/// proves the locked guard lets it through.
fn seed_invoicing(conn: &Connection) {
    use crate::invoicing::clients::add_client;
    use crate::invoicing::invoices as inv;

    // Numbering starts at 1248, and the void invoice is the oldest of the six.
    crate::db::set_metadata(conn, "next_invoice_number", "1247").expect("next invoice number");

    let acme = add_client(
        conn,
        "Acme Co",
        Some("ap@acme.test"),
        Some("1 Main St, Portland OR"),
        None,
    )
    .expect("acme");
    // No email: the client a send refuses, and the em dash every list prints.
    let globex = add_client(conn, "Globex", None, None, None).expect("globex");
    let northwind = add_client(
        conn,
        "Northwind Traders",
        Some("billing@nw.test"),
        None,
        None,
    )
    .expect("northwind");
    // A finished client, so the archived state is in the fixtures. Named last
    // alphabetically and given no invoices, so the default-scope list — and the
    // committed `clients.txt` — is exactly the three above.
    let umbrella =
        add_client(conn, "Umbrella Corp", Some("ap@umbrella.test"), None, None).expect("umbrella");
    crate::invoicing::clients::archive_client(conn, umbrella, "2026-03-01").expect("archive");

    // 1247 — void.
    let id = inv::create_invoice(
        conn,
        globex,
        "2026-01-05",
        Some("2026-02-04"),
        "USD",
        &[item("Discovery workshop", 1.0, 500.00)],
        None,
        None,
    )
    .expect("1247");
    inv::void_invoice(conn, id, "2026-01-10").expect("void 1247");

    // 1248 — paid in full.
    let id = inv::create_invoice(
        conn,
        northwind,
        "2026-01-15",
        Some("2026-02-14"),
        "USD",
        &[item("Retainer - January", 1.0, 4_000.00)],
        Some("Thanks for your business."),
        Some("Net 30"),
    )
    .expect("1248");
    inv::mark_published(conn, id, "2026-01-15").expect("publish 1248");
    inv::record_payment(
        conn,
        id,
        4_000.00,
        "2026-02-10",
        "direct_deposit",
        None,
        AS_OF,
    )
    .expect("pay 1248");

    // 1249 — overdue.
    let id = inv::create_invoice(
        conn,
        globex,
        "2025-12-31",
        Some("2026-01-30"),
        "USD",
        &[item("Site build - phase 2", 8.0, 120.00)],
        None,
        None,
    )
    .expect("1249");
    inv::mark_published(conn, id, "2025-12-31").expect("publish 1249");

    // 1250 — partly paid, through Stripe.
    let id = inv::create_invoice(
        conn,
        acme,
        "2026-02-20",
        Some("2026-03-20"),
        "USD",
        &[
            item("Consulting - February", 16.0, 175.00),
            item("Hosting", 1.0, 400.00),
        ],
        None,
        Some("Net 30"),
    )
    .expect("1250");
    inv::mark_published(conn, id, "2026-02-20").expect("publish 1250");
    inv::record_payment(
        conn,
        id,
        2_000.00,
        "2026-03-01",
        "stripe",
        Some("cs_test_seed_1250"),
        AS_OF,
    )
    .expect("pay 1250");

    // 1251 — sent, carrying a live payment link.
    let id = inv::create_invoice(
        conn,
        acme,
        "2026-03-06",
        Some("2026-04-06"),
        "USD",
        &[
            item("Consulting - March", 10.0, 150.00),
            item("Hosting", 1.0, 350.00),
        ],
        None,
        None,
    )
    .expect("1251");
    inv::set_payment_link(
        conn,
        id,
        "plink_seed_1251",
        "https://buy.stripe.com/test_seed_1251",
    )
    .expect("link 1251");
    inv::mark_published(conn, id, "2026-03-06").expect("publish 1251");

    // 1252 — draft, with no due date, so it can never go overdue.
    inv::create_invoice(
        conn,
        northwind,
        "2026-03-12",
        None,
        "USD",
        &[item("Brand refresh - deposit", 1.0, 2_400.00)],
        None,
        None,
    )
    .expect("1252");

    // Each write above derived a status from its own date. Re-derive them all as
    // of one day, so `overdue` and `partial` mean what the fixtures claim.
    let mut stmt = conn
        .prepare("SELECT id FROM invoices ORDER BY number")
        .expect("invoice ids");
    let ids: Vec<i64> = stmt
        .query_map([], |row| row.get(0))
        .expect("invoice ids")
        .collect::<std::result::Result<Vec<i64>, _>>()
        .expect("invoice ids");
    drop(stmt);
    for id in ids {
        inv::refresh_status(conn, id, AS_OF).expect("refresh status");
    }
}

pub const PUBLIC_URL: &str = "https://books.example.com";
pub const PUBLIC_HOST: &str = "books.example.com";
/// The password `add_ready_user` gives every user it creates.
pub const READY_PASSWORD: &str = "a long passphrase for tests";

/// A config with `server_public_url` set to [`PUBLIC_URL`].
pub fn public_config() -> ServerConfig {
    ServerConfig {
        public_url: Some(PublicUrl::parse(PUBLIC_URL).expect("public url")),
        client_ip_header: None,
    }
}

/// The router `nigel serve` would build over `db_path`, its mode derived the
/// way `serve` derives it, and the state behind it.
pub fn served_app(db_path: &Path, config: ServerConfig) -> (Router, AppState) {
    let mode = super::mode::derive(db_path).unwrap_or(Mode::Local);
    let state = AppState::for_serve(db_path.to_path_buf(), mode, config);
    (super::build_router(state.clone()), state)
}

/// A user who has already chosen [`READY_PASSWORD`], so `must_change_password`
/// is clear.
pub fn add_ready_user(db_path: &Path, email: &str, role: Role) -> User {
    let conn = crate::db::get_connection(db_path).expect("connection");
    let now = crate::clock::now_utc();
    let created = users::create_user(
        &conn,
        &NewUser {
            email,
            display_name: "Pat Example",
            role,
        },
        now,
    )
    .expect("create user");
    users::change_password(
        &conn,
        created.user.id,
        &created.temporary_password,
        READY_PASSWORD,
        None,
        now,
    )
    .expect("choose a password");
    users::get_user(&conn, created.user.id)
        .expect("read user")
        .expect("user exists")
}

/// A session for `user_id` issued at `now`, as a sign-in would issue it.
pub fn session_for(
    db_path: &Path,
    user_id: i64,
    kind: SessionKind,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    let conn = crate::db::get_connection(db_path).expect("connection");
    let issued = sessions::create_session(
        &conn,
        SessionGrant::assume_verified(user_id),
        kind,
        None,
        None,
        now,
    )
    .expect("create session");
    issued.token.to_string()
}

/// A request addressed to [`PUBLIC_HOST`].
pub fn public_request(method: &str, uri: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, PUBLIC_HOST)
}

/// One sample request for every entry in [`super::authz::ROUTE_ROLES`], as
/// `(method, template, uri, body)`, with `""` for no body.
///
/// The role matrix sends each of these as every role, so an admitted request
/// runs its handler. The bodies keep that inside the test's temp directory:
/// under [`TempConfig`] there are no service keys, so the sends and syncs
/// refuse at configuration; most writes carry `{}` and stop at parsing; the
/// user routes act on a dedicated user (id 4), never the caller.
pub const ROUTE_SAMPLES: &[(&str, &str, &str, &str)] = &[
    ("POST", "/api/auth/login", "/api/auth/login", "{}"),
    ("POST", "/api/auth/logout", "/api/auth/logout", ""),
    ("GET", "/api/auth/me", "/api/auth/me", ""),
    (
        "POST",
        "/api/account/password",
        "/api/account/password",
        "{}",
    ),
    (
        "POST",
        "/api/account/totp/setup",
        "/api/account/totp/setup",
        "{}",
    ),
    (
        "POST",
        "/api/account/totp/confirm",
        "/api/account/totp/confirm",
        "{}",
    ),
    (
        "POST",
        "/api/account/totp/remove",
        "/api/account/totp/remove",
        "{}",
    ),
    ("GET", "/api/ping", "/api/ping", ""),
    ("GET", "/api/status", "/api/status", ""),
    ("POST", "/api/unlock", "/api/unlock", "{}"),
    ("POST", "/api/setup", "/api/setup", "{}"),
    ("GET", "/api/users", "/api/users", ""),
    ("POST", "/api/users", "/api/users", "{}"),
    (
        "PATCH",
        "/api/users/{id}",
        "/api/users/4",
        r#"{"displayName":"Sam Example"}"#,
    ),
    (
        "POST",
        "/api/users/{id}/disable",
        "/api/users/4/disable",
        "",
    ),
    ("POST", "/api/users/{id}/enable", "/api/users/4/enable", ""),
    (
        "POST",
        "/api/users/{id}/reset-password",
        "/api/users/4/reset-password",
        "",
    ),
    (
        "DELETE",
        "/api/users/{id}/sessions",
        "/api/users/4/sessions",
        "",
    ),
    ("DELETE", "/api/users/{id}/totp", "/api/users/4/totp", ""),
    ("GET", "/api/settings/app", "/api/settings/app", ""),
    ("PUT", "/api/settings/app", "/api/settings/app", "{}"),
    ("GET", "/api/settings/company", "/api/settings/company", ""),
    ("GET", "/api/settings/emails", "/api/settings/emails", ""),
    (
        "PUT",
        "/api/settings/emails/{key}",
        "/api/settings/emails/nope",
        "{}",
    ),
    (
        "DELETE",
        "/api/settings/emails/{key}",
        "/api/settings/emails/nope",
        "",
    ),
    (
        "POST",
        "/api/settings/emails/{key}/preview",
        "/api/settings/emails/nope/preview",
        "{}",
    ),
    (
        "POST",
        "/api/settings/emails/{key}/test",
        "/api/settings/emails/nope/test",
        "{}",
    ),
    (
        "PUT",
        "/api/settings/company",
        "/api/settings/company",
        "{}",
    ),
    (
        "GET",
        "/api/settings/reminders",
        "/api/settings/reminders",
        "",
    ),
    (
        "PUT",
        "/api/settings/reminders/cadence",
        "/api/settings/reminders/cadence",
        "{}",
    ),
    (
        "POST",
        "/api/settings/reminders/preview",
        "/api/settings/reminders/preview",
        "{}",
    ),
    (
        "GET",
        "/api/settings/reminders/first-run",
        "/api/settings/reminders/first-run",
        "",
    ),
    (
        "PUT",
        "/api/settings/reminders/enabled",
        "/api/settings/reminders/enabled",
        "{}",
    ),
    (
        "POST",
        "/api/settings/data-dir",
        "/api/settings/data-dir",
        r#"{"path":"/nonexistent/nigel-matrix"}"#,
    ),
    (
        "POST",
        "/api/settings/password/set",
        "/api/settings/password/set",
        r#"{"newPassword":""}"#,
    ),
    (
        "POST",
        "/api/settings/password/change",
        "/api/settings/password/change",
        "{}",
    ),
    (
        "POST",
        "/api/settings/password/remove",
        "/api/settings/password/remove",
        "{}",
    ),
    ("GET", "/api/reports/pnl", "/api/reports/pnl", ""),
    ("GET", "/api/reports/expenses", "/api/reports/expenses", ""),
    ("GET", "/api/reports/tax", "/api/reports/tax", ""),
    ("GET", "/api/reports/cashflow", "/api/reports/cashflow", ""),
    ("GET", "/api/reports/balance", "/api/reports/balance", ""),
    ("GET", "/api/reports/flagged", "/api/reports/flagged", ""),
    ("GET", "/api/reports/register", "/api/reports/register", ""),
    ("GET", "/api/reports/k1", "/api/reports/k1", ""),
    ("GET", "/api/exports/pnl", "/api/exports/pnl", ""),
    ("GET", "/api/exports/expenses", "/api/exports/expenses", ""),
    ("GET", "/api/exports/tax", "/api/exports/tax", ""),
    ("GET", "/api/exports/cashflow", "/api/exports/cashflow", ""),
    ("GET", "/api/exports/balance", "/api/exports/balance", ""),
    ("GET", "/api/exports/flagged", "/api/exports/flagged", ""),
    ("GET", "/api/exports/register", "/api/exports/register", ""),
    ("GET", "/api/exports/k1", "/api/exports/k1", ""),
    ("GET", "/api/accounts", "/api/accounts", ""),
    ("POST", "/api/accounts", "/api/accounts", "{}"),
    ("PATCH", "/api/accounts/{id}", "/api/accounts/1", "{}"),
    ("DELETE", "/api/accounts/{id}", "/api/accounts/999", ""),
    ("GET", "/api/categories", "/api/categories", ""),
    ("POST", "/api/categories", "/api/categories", "{}"),
    ("PATCH", "/api/categories/{id}", "/api/categories/1", "{}"),
    ("DELETE", "/api/categories/{id}", "/api/categories/999", ""),
    ("GET", "/api/rules", "/api/rules", ""),
    ("POST", "/api/rules", "/api/rules", "{}"),
    ("POST", "/api/rules/test", "/api/rules/test", "{}"),
    ("PATCH", "/api/rules/{id}", "/api/rules/1", "{}"),
    ("DELETE", "/api/rules/{id}", "/api/rules/999", ""),
    ("GET", "/api/imports", "/api/imports", ""),
    ("GET", "/api/imports/formats", "/api/imports/formats", ""),
    (
        "GET",
        "/api/imports/{id}/rejects",
        "/api/imports/1/rejects",
        "",
    ),
    ("GET", "/api/csv-profiles", "/api/csv-profiles", ""),
    ("POST", "/api/imports/upload", "/api/imports/upload", "{}"),
    ("POST", "/api/imports/preview", "/api/imports/preview", "{}"),
    ("POST", "/api/imports/confirm", "/api/imports/confirm", "{}"),
    ("DELETE", "/api/imports/{id}", "/api/imports/999", ""),
    ("GET", "/api/sync", "/api/sync", ""),
    ("POST", "/api/sync/setup", "/api/sync/setup", "{}"),
    (
        "POST",
        "/api/sync/accounts/refresh",
        "/api/sync/accounts/refresh",
        "",
    ),
    (
        "PUT",
        "/api/sync/accounts/map",
        "/api/sync/accounts/map",
        "{}",
    ),
    ("POST", "/api/sync/run", "/api/sync/run", "{}"),
    (
        "PATCH",
        "/api/transactions/{id}",
        "/api/transactions/1",
        "{}",
    ),
    ("POST", "/api/categorize", "/api/categorize", "{}"),
    ("GET", "/api/review/queue", "/api/review/queue", ""),
    ("GET", "/api/review/{id}", "/api/review/1", ""),
    (
        "POST",
        "/api/review/{id}/apply",
        "/api/review/1/apply",
        "{}",
    ),
    ("POST", "/api/review/{id}/undo", "/api/review/1/undo", "{}"),
    ("POST", "/api/reconcile", "/api/reconcile", "{}"),
    ("GET", "/api/reconciliations", "/api/reconciliations", ""),
    ("GET", "/api/clients", "/api/clients", ""),
    ("GET", "/api/clients/{id}", "/api/clients/1", ""),
    ("POST", "/api/clients", "/api/clients", "{}"),
    ("PATCH", "/api/clients/{id}", "/api/clients/1", "{}"),
    ("DELETE", "/api/clients/{id}", "/api/clients/999", ""),
    (
        "POST",
        "/api/clients/{id}/archive",
        "/api/clients/999/archive",
        "{}",
    ),
    (
        "POST",
        "/api/clients/{id}/unarchive",
        "/api/clients/999/unarchive",
        "{}",
    ),
    ("GET", "/api/invoices", "/api/invoices", ""),
    ("GET", "/api/invoices/aging", "/api/invoices/aging", ""),
    (
        "GET",
        "/api/invoices/next-number",
        "/api/invoices/next-number",
        "",
    ),
    ("GET", "/api/invoices/{number}", "/api/invoices/1248", ""),
    (
        "GET",
        "/api/invoices/{number}/preview",
        "/api/invoices/1248/preview",
        "",
    ),
    (
        "GET",
        "/api/invoices/{number}/preview.pdf",
        "/api/invoices/1248/preview.pdf",
        "",
    ),
    ("POST", "/api/invoices", "/api/invoices", "{}"),
    (
        "PATCH",
        "/api/invoices/{number}",
        "/api/invoices/1252",
        "{}",
    ),
    ("DELETE", "/api/invoices/{number}", "/api/invoices/9999", ""),
    (
        "POST",
        "/api/invoices/{number}/send",
        "/api/invoices/1252/send",
        "{}",
    ),
    (
        "POST",
        "/api/invoices/{number}/email-preview",
        "/api/invoices/1252/email-preview",
        "{}",
    ),
    (
        "POST",
        "/api/invoices/{number}/duplicate",
        "/api/invoices/9999/duplicate",
        "{}",
    ),
    (
        "POST",
        "/api/invoices/{number}/void",
        "/api/invoices/9999/void",
        "{}",
    ),
    (
        "GET",
        "/api/invoices/{number}/void-recipients",
        "/api/invoices/9999/void-recipients",
        "",
    ),
    (
        "POST",
        "/api/invoices/{number}/pay",
        "/api/invoices/1252/pay",
        "{}",
    ),
    (
        "PUT",
        "/api/invoices/{number}/reminders",
        "/api/invoices/1252/reminders",
        "{}",
    ),
    ("POST", "/api/invoices/sync", "/api/invoices/sync", "{}"),
    ("GET", "/api/documents", "/api/documents", ""),
    ("GET", "/api/documents/{id}", "/api/documents/1", ""),
    (
        "GET",
        "/api/documents/{id}/preview",
        "/api/documents/1/preview",
        "",
    ),
    (
        "GET",
        "/api/documents/{id}/preview.pdf",
        "/api/documents/1/preview.pdf",
        "",
    ),
    (
        "GET",
        "/api/documents/{id}/signing-record.pdf",
        "/api/documents/1/signing-record.pdf",
        "",
    ),
    (
        "GET",
        "/api/documents/{id}/executed.pdf",
        "/api/documents/1/executed.pdf",
        "",
    ),
    ("GET", "/api/document-kinds", "/api/document-kinds", ""),
    ("POST", "/api/documents", "/api/documents", "{}"),
    ("PATCH", "/api/documents/{id}", "/api/documents/1", "{}"),
    ("POST", "/api/documents/sync", "/api/documents/sync", "{}"),
    (
        "POST",
        "/api/documents/{id}/send",
        "/api/documents/1/send",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/email-preview",
        "/api/documents/1/email-preview",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/accept",
        "/api/documents/1/accept",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/request-changes",
        "/api/documents/1/request-changes",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/decline",
        "/api/documents/999/decline",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/countersign",
        "/api/documents/1/countersign",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/withdraw",
        "/api/documents/999/withdraw",
        "{}",
    ),
    (
        "GET",
        "/api/documents/{id}/withdraw-recipients",
        "/api/documents/999/withdraw-recipients",
        "",
    ),
    (
        "POST",
        "/api/documents/{id}/revise",
        "/api/documents/1/revise",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/replace",
        "/api/documents/1/replace",
        "{}",
    ),
    (
        "POST",
        "/api/documents/{id}/signing-record",
        "/api/documents/999/signing-record",
        "{}",
    ),
    (
        "POST",
        "/api/document-kinds/{id}/reactivate",
        "/api/document-kinds/999/reactivate",
        "{}",
    ),
];

/// One entry of the route inventory: a sample request and the role it needs.
#[derive(Debug, Clone)]
pub struct RouteCase {
    pub method: &'static str,
    pub template: &'static str,
    pub uri: &'static str,
    pub body: &'static str,
    pub access: super::authz::Access,
}

/// [`ROUTE_SAMPLES`] joined to the role table.
pub fn inventory() -> Vec<RouteCase> {
    ROUTE_SAMPLES
        .iter()
        .map(|&(method, template, uri, body)| {
            let access = super::authz::ROUTE_ROLES
                .iter()
                .find(|(m, p, _)| m.as_str() == method && *p == template)
                .map(|(_, _, access)| *access)
                .unwrap_or_else(|| panic!("{method} {template} is not in ROUTE_ROLES"));
            RouteCase {
                method,
                template,
                uri,
                body,
                access,
            }
        })
        .collect()
}

/// How a request in the inventory authenticates.
#[derive(Debug, Clone, Copy)]
pub enum Credential<'a> {
    None,
    Bearer(&'a str),
    LocalCookie(&'a str),
}

/// The case as a request to [`HOST`]. A body goes as JSON with a loopback
/// `Origin`, so a cookie session passes the CSRF check.
pub fn case_request(case: &RouteCase, credential: Credential<'_>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(case.method)
        .uri(case.uri)
        .header(header::HOST, HOST);
    builder = match credential {
        Credential::None => builder,
        Credential::Bearer(token) => {
            builder.header(header::AUTHORIZATION, format!("Bearer {token}"))
        }
        Credential::LocalCookie(token) => {
            builder.header(header::COOKIE, format!("nigel_session={token}"))
        }
    };
    if case.body.is_empty() {
        builder
            .header(header::ORIGIN, format!("http://{HOST}"))
            .body(Body::empty())
            .expect("request")
    } else {
        builder
            .header(header::ORIGIN, format!("http://{HOST}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(case.body))
            .expect("request")
    }
}

/// Which guard refused a response, if any: `unauthorized` from the session
/// layer, or the role guard's `role` or `no_role_entry`. Anything else — a
/// success, a handler's own refusal, a body that is not JSON — is `None`.
pub async fn guard_refusal(response: Response) -> Option<&'static str> {
    let bytes = body_bytes(response).await;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    match (
        json["error"]["code"].as_str(),
        json["error"]["details"]["reason"].as_str(),
    ) {
        (Some("unauthorized"), _) => Some("unauthorized"),
        (Some("forbidden"), Some("role")) => Some("role"),
        (Some("forbidden"), Some("no_role_entry")) => Some("no_role_entry"),
        _ => None,
    }
}

/// Seeded books with an admin, a bookkeeper, a read-only user and a fourth
/// user the inventory's user routes act on, in that order of ids.
pub fn matrix_books() -> (tempfile::TempDir, PathBuf, [i64; 4]) {
    let (dir, db_path) = seeded_db();
    let ids = [
        add_ready_user(&db_path, "pat@example.com", Role::Admin).id,
        add_ready_user(&db_path, "sam@example.com", Role::Bookkeeper).id,
        add_ready_user(&db_path, "rae@example.com", Role::ReadOnly).id,
        add_ready_user(&db_path, "lee@example.com", Role::ReadOnly).id,
    ];
    assert_eq!(ids[3], 4, "the inventory's user routes name id 4");
    (dir, db_path, ids)
}

#[cfg(test)]
mod inventory_tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_table_entry_has_exactly_one_sample() {
        let samples: Vec<(String, String)> = ROUTE_SAMPLES
            .iter()
            .map(|(m, t, _, _)| (m.to_string(), t.to_string()))
            .collect();
        let unique: BTreeSet<_> = samples.iter().cloned().collect();
        assert_eq!(unique.len(), samples.len(), "a route has two samples");
        let table: BTreeSet<(String, String)> = super::super::authz::ROUTE_ROLES
            .iter()
            .map(|(m, p, _)| (m.to_string(), p.to_string()))
            .collect();
        assert_eq!(unique, table);

        for (_, template, uri, _) in ROUTE_SAMPLES {
            let t: Vec<&str> = template.split('/').collect();
            let u: Vec<&str> = uri.split('/').collect();
            assert_eq!(t.len(), u.len(), "{uri} for {template}");
            for (t, u) in t.iter().zip(&u) {
                if t.starts_with('{') {
                    assert!(!u.is_empty(), "{uri} for {template}");
                } else {
                    assert_eq!(t, u, "{uri} for {template}");
                }
            }
        }
    }
}
