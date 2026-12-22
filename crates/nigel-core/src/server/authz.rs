//! Who may call what: the role table and the guard that enforces it.
//!
//! [`ROUTE_ROLES`] names every `/api` route by method and axum's matched
//! route template, with the least a caller must be to reach it. It is the
//! route inventory: a route missing from it is refused for everyone, the local
//! owner included, so a route that someone forgets to list fails closed and
//! fails the first test that calls it.
//!
//! [`role_guard`] is a `route_layer` applied by `routes::api_router`, so every
//! router built from those routes carries it and the 404 fallback (which never
//! matches a route) still needs only a session.

use axum::extract::{MatchedPath, Request};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::error::ApiError;
use super::principal::Principal;
use crate::identity::Role;

/// What a route asks of its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// No session needed: signing in.
    PreAuth,
    /// A principal whose role is at least this.
    Min(Role),
}

impl Access {
    /// The word `docs/api.md` and the SPA's role table use.
    pub fn as_str(self) -> &'static str {
        match self {
            Access::PreAuth => "pre_auth",
            Access::Min(role) => role.as_str(),
        }
    }
}

const R: Access = Access::Min(Role::ReadOnly);
const B: Access = Access::Min(Role::Bookkeeper);
const A: Access = Access::Min(Role::Admin);

const GET: Method = Method::GET;
const POST: Method = Method::POST;
const PUT: Method = Method::PUT;
const PATCH: Method = Method::PATCH;
const DELETE: Method = Method::DELETE;

/// Every `/api` route and the least role that may call it.
///
/// Read-only is `GET` only. A bookkeeper keeps the books: imports, bank sync,
/// review, rules, accounts, clients, invoices and documents short of
/// countersigning. An admin also manages users, settings, the letterhead, the
/// data folder, the books password, the bank-sync credential and countersigns.
pub const ROUTE_ROLES: &[(Method, &str, Access)] = &[
    (POST, "/api/auth/login", Access::PreAuth),
    (POST, "/api/auth/logout", R),
    (GET, "/api/auth/me", R),
    (POST, "/api/account/password", R),
    (POST, "/api/account/totp/setup", R),
    (POST, "/api/account/totp/confirm", R),
    (POST, "/api/account/totp/remove", R),
    (GET, "/api/ping", R),
    (GET, "/api/status", R),
    (POST, "/api/unlock", A),
    (POST, "/api/setup", A),
    // users
    (GET, "/api/users", A),
    (POST, "/api/users", A),
    (PATCH, "/api/users/{id}", A),
    (POST, "/api/users/{id}/disable", A),
    (POST, "/api/users/{id}/enable", A),
    (POST, "/api/users/{id}/reset-password", A),
    (DELETE, "/api/users/{id}/sessions", A),
    (DELETE, "/api/users/{id}/totp", A),
    // settings
    (GET, "/api/settings/app", R),
    (PUT, "/api/settings/app", A),
    (GET, "/api/settings/company", R),
    (PUT, "/api/settings/company", A),
    (GET, "/api/settings/reminders", R),
    (PUT, "/api/settings/reminders/cadence", A),
    (POST, "/api/settings/reminders/preview", A),
    (GET, "/api/settings/reminders/first-run", R),
    (PUT, "/api/settings/reminders/enabled", A),
    (POST, "/api/settings/data-dir", A),
    (POST, "/api/settings/password/set", A),
    (POST, "/api/settings/password/change", A),
    (POST, "/api/settings/password/remove", A),
    (GET, "/api/settings/emails", R),
    (PUT, "/api/settings/emails/{key}", A),
    (DELETE, "/api/settings/emails/{key}", A),
    (POST, "/api/settings/emails/{key}/preview", A),
    (POST, "/api/settings/emails/{key}/test", A),
    // reports and exports
    (GET, "/api/reports/pnl", R),
    (GET, "/api/reports/expenses", R),
    (GET, "/api/reports/tax", R),
    (GET, "/api/reports/cashflow", R),
    (GET, "/api/reports/balance", R),
    (GET, "/api/reports/flagged", R),
    (GET, "/api/reports/register", R),
    (GET, "/api/reports/k1", R),
    (GET, "/api/exports/pnl", R),
    (GET, "/api/exports/expenses", R),
    (GET, "/api/exports/tax", R),
    (GET, "/api/exports/cashflow", R),
    (GET, "/api/exports/balance", R),
    (GET, "/api/exports/flagged", R),
    (GET, "/api/exports/register", R),
    (GET, "/api/exports/k1", R),
    // accounts, categories, rules
    (GET, "/api/accounts", R),
    (POST, "/api/accounts", B),
    (PATCH, "/api/accounts/{id}", B),
    (DELETE, "/api/accounts/{id}", B),
    (GET, "/api/categories", R),
    (POST, "/api/categories", B),
    (PATCH, "/api/categories/{id}", B),
    (DELETE, "/api/categories/{id}", B),
    (GET, "/api/rules", R),
    (POST, "/api/rules", B),
    (POST, "/api/rules/test", B),
    (PATCH, "/api/rules/{id}", B),
    (DELETE, "/api/rules/{id}", B),
    // imports
    (GET, "/api/imports", R),
    (GET, "/api/imports/formats", R),
    (GET, "/api/imports/{id}/rejects", R),
    (GET, "/api/csv-profiles", R),
    (POST, "/api/imports/upload", B),
    (POST, "/api/imports/preview", B),
    (POST, "/api/imports/confirm", B),
    (DELETE, "/api/imports/{id}", B),
    // bank sync
    (GET, "/api/sync", R),
    (POST, "/api/sync/setup", A),
    (POST, "/api/sync/accounts/refresh", B),
    (PUT, "/api/sync/accounts/map", B),
    (POST, "/api/sync/run", B),
    // transactions, review, reconcile
    (PATCH, "/api/transactions/{id}", B),
    (POST, "/api/categorize", B),
    (GET, "/api/review/queue", R),
    (GET, "/api/review/{id}", R),
    (POST, "/api/review/{id}/apply", B),
    (POST, "/api/review/{id}/undo", B),
    (POST, "/api/reconcile", B),
    (GET, "/api/reconciliations", R),
    // clients
    (GET, "/api/clients", R),
    (GET, "/api/clients/{id}", R),
    (POST, "/api/clients", B),
    (PATCH, "/api/clients/{id}", B),
    (DELETE, "/api/clients/{id}", B),
    (POST, "/api/clients/{id}/archive", B),
    (POST, "/api/clients/{id}/unarchive", B),
    // invoices
    (GET, "/api/invoices", R),
    (GET, "/api/invoices/aging", R),
    (GET, "/api/invoices/next-number", R),
    (GET, "/api/invoices/{number}", R),
    (GET, "/api/invoices/{number}/preview", R),
    (GET, "/api/invoices/{number}/preview.pdf", R),
    (POST, "/api/invoices", B),
    (PATCH, "/api/invoices/{number}", B),
    (DELETE, "/api/invoices/{number}", B),
    (POST, "/api/invoices/{number}/send", B),
    (POST, "/api/invoices/{number}/email-preview", B),
    (POST, "/api/invoices/{number}/duplicate", B),
    (POST, "/api/invoices/{number}/void", B),
    (GET, "/api/invoices/{number}/void-recipients", R),
    (POST, "/api/invoices/{number}/pay", B),
    (PUT, "/api/invoices/{number}/reminders", B),
    (POST, "/api/invoices/sync", B),
    // documents
    (GET, "/api/documents", R),
    (GET, "/api/documents/{id}", R),
    (GET, "/api/documents/{id}/preview", R),
    (GET, "/api/documents/{id}/preview.pdf", R),
    (GET, "/api/documents/{id}/signing-record.pdf", R),
    (GET, "/api/documents/{id}/executed.pdf", R),
    (GET, "/api/document-kinds", R),
    (POST, "/api/documents", B),
    (PATCH, "/api/documents/{id}", B),
    (POST, "/api/documents/sync", B),
    (POST, "/api/documents/{id}/send", B),
    (POST, "/api/documents/{id}/email-preview", B),
    (POST, "/api/documents/{id}/accept", B),
    (POST, "/api/documents/{id}/request-changes", B),
    (POST, "/api/documents/{id}/decline", B),
    (POST, "/api/documents/{id}/countersign", A),
    (POST, "/api/documents/{id}/withdraw", B),
    (GET, "/api/documents/{id}/withdraw-recipients", R),
    (POST, "/api/documents/{id}/revise", B),
    (POST, "/api/documents/{id}/replace", B),
    (POST, "/api/documents/{id}/signing-record", B),
    (POST, "/api/document-kinds/{id}/reactivate", B),
];

/// Routes mounted only in tests: one listed, one deliberately not.
#[cfg(test)]
pub(crate) const TEST_ROUTE_ROLES: &[(Method, &str, Access)] =
    &[(Method::GET, "/api/_guarded_probe", R)];

/// The entry for a request. `HEAD` is judged as the `GET` axum answers it
/// with; no other method is inferred.
pub fn lookup(method: &Method, template: &str) -> Option<Access> {
    let method = if method == Method::HEAD {
        &Method::GET
    } else {
        method
    };
    let found = |table: &[(Method, &str, Access)]| {
        table
            .iter()
            .find(|(m, p, _)| m == method && *p == template)
            .map(|(_, _, access)| *access)
    };
    #[cfg(test)]
    if let Some(access) = found(TEST_ROUTE_ROLES) {
        return Some(access);
    }
    found(ROUTE_ROLES)
}

/// Admit a matched `/api` route by its entry in [`ROUTE_ROLES`]. A request
/// with no matched path or no entry is `403 no_role_entry`; one with no
/// principal on a route that needs a session is `401`.
pub async fn role_guard(req: Request, next: Next) -> Response {
    let Some(template) = req.extensions().get::<MatchedPath>() else {
        return ApiError::no_role_entry().into_response();
    };
    let Some(access) = lookup(req.method(), template.as_str()) else {
        return ApiError::no_role_entry().into_response();
    };
    let Access::Min(role) = access else {
        return next.run(req).await;
    };
    match req.extensions().get::<Principal>() {
        None => ApiError::unauthorized().into_response(),
        Some(principal) if principal.satisfies(role) => next.run(req).await,
        Some(_) => ApiError::forbidden_role(role).into_response(),
    }
}

/// The desktop router's principal: it has no session layer, and its
/// requests run as the local owner whatever the books hold.
pub async fn as_local_owner(mut req: Request, next: Next) -> Response {
    req.extensions_mut().insert(Principal::LocalOwner);
    next.run(req).await
}

/// [`ROUTE_ROLES`] as JSON, sorted by path then method, for the SPA's
/// parity fixture.
pub fn role_table_json() -> String {
    let mut rows: Vec<_> = ROUTE_ROLES.iter().collect();
    rows.sort_by(|a, b| (a.1, a.0.as_str()).cmp(&(b.1, b.0.as_str())));
    let rows: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(method, path, access)| {
            serde_json::json!({ "method": method.as_str(), "path": path, "min": access.as_str() })
        })
        .collect();
    let mut out = serde_json::to_string_pretty(&rows).expect("the role table serializes");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::principal::SessionUser;
    use axum::body::Body;
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    use axum::{middleware, Router};
    use std::collections::BTreeSet;
    use tower::ServiceExt;

    #[test]
    fn the_table_has_no_duplicates_and_every_path_is_under_api() {
        let mut seen = BTreeSet::new();
        for (method, path, _) in ROUTE_ROLES {
            assert!(path.starts_with("/api/"), "{path}");
            assert!(seen.insert((method.as_str(), *path)), "{method} {path}");
        }
    }

    #[test]
    fn read_only_is_get_only_and_writes_need_a_bookkeeper() {
        const ANY_ROLE_POSTS: [&str; 5] = [
            "/api/auth/logout",
            "/api/account/password",
            "/api/account/totp/setup",
            "/api/account/totp/confirm",
            "/api/account/totp/remove",
        ];
        const GETS_ABOVE_READ_ONLY: [&str; 1] = ["/api/users"];
        for (method, path, access) in ROUTE_ROLES {
            match (method, access) {
                (&Method::GET, Access::Min(Role::ReadOnly)) => {}
                (&Method::GET, _) => {
                    assert!(GETS_ABOVE_READ_ONLY.contains(path), "GET {path}")
                }
                (_, Access::PreAuth) => assert_eq!(*path, "/api/auth/login"),
                (_, Access::Min(Role::ReadOnly)) => {
                    assert!(ANY_ROLE_POSTS.contains(path), "{method} {path}")
                }
                (_, Access::Min(_)) => {}
            }
        }
    }

    /// The matrix as decided, written out by hand rather than derived from
    /// `ROUTE_ROLES`. The role matrix test, `docs/api.md` and
    /// `role-table.json` all follow the table, so a wrong entry would pass
    /// them; this fails instead. Change both together, deliberately.
    const DECIDED: &str = "
POST   /api/auth/login                                 pre-auth
POST   /api/auth/logout                                read-only
GET    /api/auth/me                                    read-only
POST   /api/account/password                           read-only
POST   /api/account/totp/setup                         read-only
POST   /api/account/totp/confirm                       read-only
POST   /api/account/totp/remove                        read-only
GET    /api/ping                                       read-only
GET    /api/status                                     read-only
POST   /api/unlock                                     admin
POST   /api/setup                                      admin
GET    /api/users                                      admin
POST   /api/users                                      admin
PATCH  /api/users/{id}                                 admin
POST   /api/users/{id}/disable                         admin
POST   /api/users/{id}/enable                          admin
POST   /api/users/{id}/reset-password                  admin
DELETE /api/users/{id}/sessions                        admin
DELETE /api/users/{id}/totp                            admin
GET    /api/settings/app                               read-only
PUT    /api/settings/app                               admin
GET    /api/settings/company                           read-only
PUT    /api/settings/company                           admin
GET    /api/settings/emails                            read-only
PUT    /api/settings/emails/{key}                      admin
DELETE /api/settings/emails/{key}                      admin
POST   /api/settings/emails/{key}/preview              admin
POST   /api/settings/emails/{key}/test                 admin
GET    /api/settings/reminders                         read-only
PUT    /api/settings/reminders/cadence                 admin
POST   /api/settings/reminders/preview                 admin
GET    /api/settings/reminders/first-run               read-only
PUT    /api/settings/reminders/enabled                 admin
POST   /api/settings/data-dir                          admin
POST   /api/settings/password/set                      admin
POST   /api/settings/password/change                   admin
POST   /api/settings/password/remove                   admin
GET    /api/reports/pnl                                read-only
GET    /api/reports/expenses                           read-only
GET    /api/reports/tax                                read-only
GET    /api/reports/cashflow                           read-only
GET    /api/reports/balance                            read-only
GET    /api/reports/flagged                            read-only
GET    /api/reports/register                           read-only
GET    /api/reports/k1                                 read-only
GET    /api/exports/pnl                                read-only
GET    /api/exports/expenses                           read-only
GET    /api/exports/tax                                read-only
GET    /api/exports/cashflow                           read-only
GET    /api/exports/balance                            read-only
GET    /api/exports/flagged                            read-only
GET    /api/exports/register                           read-only
GET    /api/exports/k1                                 read-only
GET    /api/accounts                                   read-only
POST   /api/accounts                                   bookkeeper
PATCH  /api/accounts/{id}                              bookkeeper
DELETE /api/accounts/{id}                              bookkeeper
GET    /api/categories                                 read-only
POST   /api/categories                                 bookkeeper
PATCH  /api/categories/{id}                            bookkeeper
DELETE /api/categories/{id}                            bookkeeper
GET    /api/rules                                      read-only
POST   /api/rules                                      bookkeeper
POST   /api/rules/test                                 bookkeeper
PATCH  /api/rules/{id}                                 bookkeeper
DELETE /api/rules/{id}                                 bookkeeper
GET    /api/imports                                    read-only
GET    /api/imports/formats                            read-only
GET    /api/imports/{id}/rejects                       read-only
GET    /api/csv-profiles                               read-only
POST   /api/imports/upload                             bookkeeper
POST   /api/imports/preview                            bookkeeper
POST   /api/imports/confirm                            bookkeeper
DELETE /api/imports/{id}                               bookkeeper
GET    /api/sync                                       read-only
POST   /api/sync/setup                                 admin
POST   /api/sync/accounts/refresh                      bookkeeper
PUT    /api/sync/accounts/map                          bookkeeper
POST   /api/sync/run                                   bookkeeper
PATCH  /api/transactions/{id}                          bookkeeper
POST   /api/categorize                                 bookkeeper
GET    /api/review/queue                               read-only
GET    /api/review/{id}                                read-only
POST   /api/review/{id}/apply                          bookkeeper
POST   /api/review/{id}/undo                           bookkeeper
POST   /api/reconcile                                  bookkeeper
GET    /api/reconciliations                            read-only
GET    /api/clients                                    read-only
GET    /api/clients/{id}                               read-only
POST   /api/clients                                    bookkeeper
PATCH  /api/clients/{id}                               bookkeeper
DELETE /api/clients/{id}                               bookkeeper
POST   /api/clients/{id}/archive                       bookkeeper
POST   /api/clients/{id}/unarchive                     bookkeeper
GET    /api/invoices                                   read-only
GET    /api/invoices/aging                             read-only
GET    /api/invoices/next-number                       read-only
GET    /api/invoices/{number}                          read-only
GET    /api/invoices/{number}/preview                  read-only
GET    /api/invoices/{number}/preview.pdf              read-only
POST   /api/invoices                                   bookkeeper
PATCH  /api/invoices/{number}                          bookkeeper
DELETE /api/invoices/{number}                          bookkeeper
POST   /api/invoices/{number}/send                     bookkeeper
POST   /api/invoices/{number}/email-preview            bookkeeper
POST   /api/invoices/{number}/duplicate                bookkeeper
POST   /api/invoices/{number}/void                     bookkeeper
GET    /api/invoices/{number}/void-recipients          read-only
POST   /api/invoices/{number}/pay                      bookkeeper
PUT    /api/invoices/{number}/reminders                bookkeeper
POST   /api/invoices/sync                              bookkeeper
GET    /api/documents                                  read-only
GET    /api/documents/{id}                             read-only
GET    /api/documents/{id}/preview                     read-only
GET    /api/documents/{id}/preview.pdf                 read-only
GET    /api/documents/{id}/signing-record.pdf          read-only
GET    /api/documents/{id}/executed.pdf                read-only
GET    /api/document-kinds                             read-only
POST   /api/documents                                  bookkeeper
PATCH  /api/documents/{id}                             bookkeeper
POST   /api/documents/sync                             bookkeeper
POST   /api/documents/{id}/send                        bookkeeper
POST   /api/documents/{id}/email-preview               bookkeeper
POST   /api/documents/{id}/accept                      bookkeeper
POST   /api/documents/{id}/request-changes             bookkeeper
POST   /api/documents/{id}/decline                     bookkeeper
POST   /api/documents/{id}/countersign                 admin
POST   /api/documents/{id}/withdraw                    bookkeeper
GET    /api/documents/{id}/withdraw-recipients         read-only
POST   /api/documents/{id}/revise                      bookkeeper
POST   /api/documents/{id}/replace                     bookkeeper
POST   /api/documents/{id}/signing-record              bookkeeper
POST   /api/document-kinds/{id}/reactivate             bookkeeper
";

    #[test]
    fn the_table_is_the_decided_matrix() {
        let word = |access: &Access| match access {
            Access::PreAuth => "pre-auth",
            Access::Min(Role::ReadOnly) => "read-only",
            Access::Min(Role::Bookkeeper) => "bookkeeper",
            Access::Min(Role::Admin) => "admin",
        };
        let decided: BTreeSet<(String, String, String)> = DECIDED
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let cells: Vec<&str> = line.split_whitespace().collect();
                assert_eq!(cells.len(), 3, "{line}");
                (cells[0].into(), cells[1].into(), cells[2].into())
            })
            .collect();
        let table: BTreeSet<(String, String, String)> = ROUTE_ROLES
            .iter()
            .map(|(m, p, a)| (m.to_string(), p.to_string(), word(a).to_string()))
            .collect();
        let missing: Vec<_> = decided.difference(&table).collect();
        let extra: Vec<_> = table.difference(&decided).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "decided but not in the table: {missing:?}\nin the table but not decided: {extra:?}"
        );
    }

    #[test]
    fn every_user_route_is_admin_only() {
        let users: Vec<_> = ROUTE_ROLES
            .iter()
            .filter(|(_, path, _)| path.starts_with("/api/users"))
            .collect();
        assert_eq!(users.len(), 8);
        for (method, path, access) in users {
            assert_eq!(*access, A, "{method} {path}");
        }
    }

    #[test]
    fn the_letterhead_countersigning_users_and_settings_writes_are_admin_only() {
        for (method, path) in [
            (Method::PUT, "/api/settings/company"),
            (Method::PUT, "/api/settings/emails/{key}"),
            (Method::DELETE, "/api/settings/emails/{key}"),
            (Method::POST, "/api/settings/emails/{key}/test"),
            (Method::PUT, "/api/settings/app"),
            (Method::POST, "/api/documents/{id}/countersign"),
            (Method::POST, "/api/settings/data-dir"),
            (Method::POST, "/api/settings/password/set"),
            (Method::POST, "/api/settings/password/change"),
            (Method::POST, "/api/settings/password/remove"),
            (Method::POST, "/api/unlock"),
            (Method::POST, "/api/setup"),
            (Method::POST, "/api/sync/setup"),
            (Method::GET, "/api/users"),
            (Method::POST, "/api/users"),
        ] {
            assert_eq!(lookup(&method, path), Some(A), "{method} {path}");
        }
    }

    #[test]
    fn head_is_looked_up_as_get_and_nothing_else_is_inferred() {
        assert_eq!(lookup(&Method::HEAD, "/api/accounts"), Some(R));
        assert_eq!(lookup(&Method::PUT, "/api/accounts"), None);
        assert_eq!(lookup(&Method::OPTIONS, "/api/accounts"), None);
    }

    /// Every `.rs` file under `server/routes`, read at test time so a new
    /// file is scanned without being listed anywhere.
    fn route_sources() -> Vec<(std::path::PathBuf, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, String)>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir)
                .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
                .map(|entry| entry.expect("a directory entry").path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let text = std::fs::read_to_string(&path).expect("read a route file");
                    out.push((path, text));
                }
            }
        }
        let mut out = Vec::new();
        walk(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/server/routes")),
            &mut out,
        );
        assert!(out.len() > 1, "no route files found");
        out
    }

    /// The `(METHOD, /api…)` pairs of every `.route("…", …)` in `source`. The
    /// methods are the `get(`/`post(`/… calls inside the call's parentheses.
    fn routes_in(source: &str, file: &std::path::Path) -> Vec<(String, String)> {
        let mut found = Vec::new();
        let mut rest = source;
        while let Some(at) = rest.find(".route(") {
            rest = &rest[at + ".route(".len()..];
            let literal = rest.trim_start().strip_prefix('"').unwrap_or_else(|| {
                panic!(
                    "{}: a .route( whose path is not a string literal cannot be checked",
                    file.display()
                )
            });
            let path = &literal[..literal.find('"').expect("a closed route literal")];
            let mut depth = 1usize;
            let mut end = 0;
            for (i, c) in rest.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = i;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let call = &rest[..end];
            let mut methods = 0;
            for method in ["get", "post", "put", "patch", "delete"] {
                let needle = format!("{method}(");
                let mut from = 0;
                while let Some(at) = call[from..].find(&needle) {
                    let start = from + at;
                    let before = call[..start].chars().next_back();
                    if !before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        found.push((method.to_uppercase(), format!("/api{path}")));
                        methods += 1;
                    }
                    from = start + needle.len();
                }
            }
            assert!(
                methods > 0,
                "{}: .route(\"{path}\") names no method",
                file.display()
            );
        }
        found
    }

    #[test]
    fn every_route_in_the_source_is_in_the_table() {
        let mut in_source = BTreeSet::new();
        for (file, source) in route_sources() {
            for route in routes_in(&source, &file) {
                assert!(in_source.insert(route.clone()), "{route:?} twice");
            }
        }
        for probe in ["/api/_guarded_probe", "/api/_unlisted_probe"] {
            assert!(in_source.remove(&("GET".to_string(), probe.to_string())));
        }
        let in_table: BTreeSet<(String, String)> = ROUTE_ROLES
            .iter()
            .map(|(m, p, _)| (m.to_string(), p.to_string()))
            .collect();
        let unlisted: Vec<_> = in_source.difference(&in_table).collect();
        let unrouted: Vec<_> = in_table.difference(&in_source).collect();
        assert!(
            unlisted.is_empty() && unrouted.is_empty(),
            "routed but not in ROUTE_ROLES: {unlisted:?}\nin ROUTE_ROLES but not routed: {unrouted:?}"
        );
    }

    /// `role_guard` is a `route_layer`, which reaches only the routes added
    /// before it: nothing may be routed, merged or nested onto `api_router`
    /// after it, nor onto `/api` from outside it: `server/mod.rs` merges no
    /// router at all, since a merged router's `/api` routes would skip it.
    #[test]
    fn nothing_is_routed_after_the_role_guard() {
        let (_, mod_rs) = route_sources()
            .into_iter()
            .find(|(path, _)| path.ends_with("routes/mod.rs"))
            .expect("routes/mod.rs");
        let start = mod_rs.find("pub fn api_router").expect("api_router");
        let body = &mod_rs[start..start + mod_rs[start..].find("\n}\n").expect("its end")];
        let guard = body
            .find(".route_layer(middleware::from_fn(super::authz::role_guard))")
            .expect("api_router applies role_guard as a route_layer");
        let after = &body[guard..];
        for call in [
            ".route(",
            ".merge(",
            ".nest(",
            ".route_service(",
            ".nest_service(",
        ] {
            assert!(
                !after.contains(call),
                "{call} after the role guard in api_router"
            );
        }
        let server = include_str!("mod.rs");
        for call in [
            ".route(\"/api",
            ".merge(",
            ".nest_service(\"/api",
            ".route_service(\"/api",
        ] {
            assert!(
                !server.contains(call),
                "server/mod.rs adds {call} outside api_router"
            );
        }
        assert_eq!(server.matches(".nest(\"/api\"").count(), 1);
    }

    #[test]
    fn the_role_table_renders_sorted_with_pre_auth_named() {
        let json: serde_json::Value = serde_json::from_str(&role_table_json()).unwrap();
        let rows = json.as_array().unwrap();
        assert_eq!(rows.len(), ROUTE_ROLES.len());
        assert!(rows.contains(
            &serde_json::json!({"method":"POST","path":"/api/auth/login","min":"pre_auth"})
        ));
        assert!(rows.contains(&serde_json::json!({
            "method":"POST","path":"/api/documents/{id}/countersign","min":"admin"
        })));
        let keys: Vec<(String, String)> = rows
            .iter()
            .map(|r| {
                (
                    r["path"].as_str().unwrap().to_string(),
                    r["method"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }

    #[test]
    fn api_md_documents_every_route_with_its_role() {
        let doc = include_str!("../../../../docs/api.md");
        let start = doc
            .find("### Roles\n")
            .expect("docs/api.md has a Roles section");
        let section = &doc[start + 1..];
        let section = &section[..section.find("\n### ").unwrap_or(section.len())];
        let documented: BTreeSet<(String, String, String)> = section
            .lines()
            .filter_map(|line| {
                let cells: Vec<&str> = line.split('|').map(str::trim).collect();
                if cells.len() < 5 || !cells[2].starts_with("`/api/") {
                    return None;
                }
                Some((
                    cells[1].to_string(),
                    cells[2].trim_matches('`').to_string(),
                    cells[3].to_string(),
                ))
            })
            .collect();
        let word = |access: &Access| match access {
            Access::PreAuth => "pre-auth",
            Access::Min(Role::ReadOnly) => "read-only",
            Access::Min(Role::Bookkeeper) => "bookkeeper",
            Access::Min(Role::Admin) => "admin",
        };
        let table: BTreeSet<(String, String, String)> = ROUTE_ROLES
            .iter()
            .map(|(m, p, a)| (m.to_string(), p.to_string(), word(a).to_string()))
            .collect();
        assert_eq!(documented, table);
    }

    fn principal(role: Option<Role>) -> Option<Principal> {
        role.map(|role| {
            Principal::User(SessionUser {
                id: 1,
                uid: "0".repeat(32),
                email: "pat@example.com".into(),
                role,
                session_id: 1,
                kind: crate::identity::sessions::SessionKind::Bearer,
                must_change_password: false,
            })
        })
    }

    async fn call(
        method: Method,
        uri: &str,
        who: Option<Principal>,
    ) -> (StatusCode, serde_json::Value) {
        let app = Router::new()
            .nest(
                "/api",
                Router::new()
                    .route("/accounts", post(|| async { "ok" }))
                    .route("/auth/login", post(|| async { "ok" }))
                    .route("/_never_listed", get(|| async { "ok" }))
                    .route_layer(middleware::from_fn(role_guard)),
            )
            .layer(middleware::from_fn(move |mut req: Request, next: Next| {
                let who = who.clone();
                async move {
                    if let Some(who) = who {
                        req.extensions_mut().insert(who);
                    }
                    next.run(req).await
                }
            }));
        let response = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    #[tokio::test]
    async fn the_guard_admits_refuses_and_denies_by_default() {
        let (status, body) = call(
            Method::POST,
            "/api/accounts",
            principal(Some(Role::ReadOnly)),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"]["details"]["reason"], "role");
        assert_eq!(body["error"]["details"]["required"], "bookkeeper");

        let (status, _) = call(
            Method::POST,
            "/api/accounts",
            principal(Some(Role::Bookkeeper)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, body) = call(
            Method::GET,
            "/api/_never_listed",
            Some(Principal::LocalOwner),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"]["details"]["reason"], "no_role_entry");

        let (status, _) = call(Method::POST, "/api/auth/login", None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(Method::POST, "/api/accounts", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
