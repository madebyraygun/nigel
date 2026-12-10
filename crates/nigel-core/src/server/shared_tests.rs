//! Shared-mode behaviour of the served router, end to end through tower.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use chrono::{DateTime, Duration, Utc};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

use super::state::AppState;
use super::testutil::*;
use crate::identity::sessions::SessionKind;
use crate::identity::Role;

fn status_of(response: &axum::response::Response) -> StatusCode {
    response.status()
}

#[tokio::test]
async fn in_local_mode_the_public_host_is_refused_and_loopback_is_not() {
    let (_dir, db_path) = temp_db();
    let (app, state) = served_app(&db_path, public_config());
    let token = state.local_token().unwrap().expose().to_string();

    let public = app
        .clone()
        .oneshot(
            public_request("GET", "/api/ping")
                .header(header::COOKIE, format!("nigel_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status_of(&public), StatusCode::FORBIDDEN);

    let loopback = app.oneshot(session_get("/api/ping", &token)).await.unwrap();
    assert_eq!(status_of(&loopback), StatusCode::OK);
}

#[tokio::test]
async fn in_shared_mode_the_public_host_passes_and_no_other_name_does() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());

    let public = app
        .clone()
        .oneshot(
            public_request("GET", "/api/ping")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        public.status(),
        StatusCode::UNAUTHORIZED,
        "past the host guard"
    );

    for host in [
        "other.example.com",
        "books.example.com.evil.com",
        "books.example.com:8443",
    ] {
        let refused = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .header(header::HOST, host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{host}");
    }
}

#[tokio::test]
async fn the_public_origin_is_trusted_whole_and_only_in_shared_mode() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    for (origin, expected) in [
        ("https://books.example.com", StatusCode::UNAUTHORIZED),
        ("http://localhost:5173", StatusCode::FORBIDDEN),
        ("http://127.0.0.1:5731", StatusCode::FORBIDDEN),
        ("http://books.example.com", StatusCode::FORBIDDEN),
        ("https://books.example.com:8443", StatusCode::FORBIDDEN),
        ("https://evil.example.com", StatusCode::FORBIDDEN),
    ] {
        let response = app
            .clone()
            .oneshot(
                public_request("GET", "/api/ping")
                    .header(header::ORIGIN, origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{origin}");
    }

    for origin in ["https://books.example.com", "http://localhost:5173"] {
        let response = app
            .clone()
            .oneshot(
                get_request("/api/ping")
                    .header(header::ORIGIN, origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "a loopback host accepts {origin}"
        );
    }

    let (_dir2, local_db) = temp_db();
    let (local_app, state) = served_app(&local_db, public_config());
    let token = state.local_token().unwrap().expose().to_string();
    let response = local_app
        .oneshot(
            get_request("/api/ping")
                .header(header::COOKIE, format!("nigel_session={token}"))
                .header(header::ORIGIN, PUBLIC_URL)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "local mode ignores the public origin"
    );
}

#[tokio::test]
async fn a_first_user_added_to_a_running_local_server_takes_effect_on_the_next_public_request() {
    let (_dir, db_path) = temp_db();
    let (app, state) = served_app(&db_path, public_config());
    assert_eq!(state.mode(), super::mode::Mode::Local);

    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let response = app
        .oneshot(
            public_request("GET", "/api/ping")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(state.mode(), super::mode::Mode::Shared);
    assert!(state.local_token().is_none(), "the token is dropped");
}

#[tokio::test]
async fn hsts_and_no_store_go_where_they_belong() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());

    let public_api = app
        .clone()
        .oneshot(
            public_request("GET", "/api/ping")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        header_str(&public_api, header::STRICT_TRANSPORT_SECURITY),
        "max-age=31536000"
    );
    assert_eq!(header_str(&public_api, header::CACHE_CONTROL), "no-store");
    assert_eq!(
        header_str(&public_api, header::REFERRER_POLICY),
        "same-origin"
    );

    let loopback_shell = app
        .clone()
        .oneshot(get_request("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        header_str(&loopback_shell, header::STRICT_TRANSPORT_SECURITY),
        ""
    );
    assert_eq!(
        header_str(&loopback_shell, header::REFERRER_POLICY),
        "same-origin"
    );
    assert_ne!(
        header_str(&loopback_shell, header::CACHE_CONTROL),
        "",
        "the shell keeps its own caching header"
    );

    let loopback_api = app
        .oneshot(get_request("/api/ping").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        header_str(&loopback_api, header::STRICT_TRANSPORT_SECURITY),
        ""
    );
    assert_eq!(header_str(&loopback_api, header::CACHE_CONTROL), "no-store");
}

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

/// A served router over `db_path` whose clock reads whatever `clock` holds.
fn served_at(
    db_path: &std::path::Path,
    clock: Arc<Mutex<DateTime<Utc>>>,
) -> (axum::Router, AppState) {
    let mode = super::mode::derive(db_path).unwrap();
    let state = AppState::for_serve(db_path.to_path_buf(), mode, public_config())
        .with_clock(move || *clock.lock().unwrap());
    (super::build_router(state.clone()), state)
}

fn cookie_get(uri: &str, token: &str) -> Request<Body> {
    public_request("GET", uri)
        .header(header::COOKIE, format!("nigel_session={token}"))
        .body(Body::empty())
        .unwrap()
}

fn bearer_get(uri: &str, token: &str) -> Request<Body> {
    public_request("GET", uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn a_cookie_or_bearer_session_signs_a_request_in() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let cookie = session_for(
        &db_path,
        pat.id,
        SessionKind::Cookie,
        crate::clock::now_utc(),
    );
    let bearer = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());

    for request in [
        cookie_get("/api/ping", &cookie),
        bearer_get("/api/ping", &bearer),
    ] {
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    let none = app
        .clone()
        .oneshot(
            public_request("GET", "/api/ping")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(none.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(none).await["error"]["details"]["mode"], "shared");

    let unknown = app
        .oneshot(cookie_get("/api/ping", &"0".repeat(64)))
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_session_answers_only_on_its_own_transport() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let cookie = session_for(
        &db_path,
        pat.id,
        SessionKind::Cookie,
        crate::clock::now_utc(),
    );
    let bearer = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());

    for request in [
        bearer_get("/api/ping", &cookie),
        cookie_get("/api/ping", &bearer),
    ] {
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    let malformed = app
        .oneshot(
            public_request("GET", "/api/ping")
                .header(header::AUTHORIZATION, "Basic cGF0OnBhc3M=")
                .header(header::COOKIE, format!("nigel_session={cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        malformed.status(),
        StatusCode::UNAUTHORIZED,
        "no fallback to the cookie"
    );
}

#[tokio::test]
async fn the_old_token_cookie_is_refused_once_shared() {
    let (_dir, db_path) = temp_db();
    let (app, state) = served_app(&db_path, public_config());
    let token = state.local_token().unwrap().expose().to_string();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    assert_eq!(state.refresh_mode().await, super::mode::Mode::Shared);

    let response = app.oneshot(session_get("/api/ping", &token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(response).await["error"]["details"]["mode"],
        "shared"
    );
}

#[tokio::test]
async fn a_loopback_token_request_rederives_the_mode_once_the_throttle_allows() {
    let (_dir, db_path) = temp_db();
    let clock = Arc::new(Mutex::new(t0()));
    let (app, state) = served_at(&db_path, clock.clone());
    let token = state.local_token().unwrap().expose().to_string();

    let first = app
        .clone()
        .oneshot(session_get("/api/ping", &token))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);

    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    *clock.lock().unwrap() = t0() + Duration::seconds(1);
    let throttled = app
        .clone()
        .oneshot(session_get("/api/ping", &token))
        .await
        .unwrap();
    assert_eq!(throttled.status(), StatusCode::OK, "within the throttle");

    *clock.lock().unwrap() = t0() + Duration::seconds(3);
    let refused = app.oneshot(session_get("/api/ping", &token)).await.unwrap();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(refused).await["error"]["details"]["mode"],
        "shared"
    );
    assert_eq!(state.mode(), super::mode::Mode::Shared);
}

#[tokio::test]
async fn a_cookie_write_needs_an_origin_and_a_bearer_write_does_not() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let cookie = session_for(
        &db_path,
        pat.id,
        SessionKind::Cookie,
        crate::clock::now_utc(),
    );
    let bearer = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    let body = r#"{"name":"Acme Checking","accountType":"checking"}"#;

    let no_origin = app
        .clone()
        .oneshot(
            public_request("POST", "/api/accounts")
                .header(header::COOKIE, format!("nigel_session={cookie}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_origin.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(no_origin).await["error"]["details"]["reason"],
        "origin_required"
    );

    let with_origin = app
        .clone()
        .oneshot(
            public_request("POST", "/api/accounts")
                .header(header::COOKIE, format!("nigel_session={cookie}"))
                .header(header::ORIGIN, PUBLIC_URL)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(with_origin.status(), StatusCode::FORBIDDEN);
    assert_ne!(with_origin.status(), StatusCode::UNAUTHORIZED);

    let via_bearer = app
        .oneshot(
            public_request("POST", "/api/accounts")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Acme Card","accountType":"checking"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(via_bearer.status(), StatusCode::FORBIDDEN);
    assert_ne!(via_bearer.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_user_who_must_change_their_password_reaches_only_the_allowlist() {
    let (_dir, db_path) = temp_db();
    let conn = crate::db::get_connection(&db_path).unwrap();
    let created = crate::identity::users::create_user(
        &conn,
        &crate::identity::users::NewUser {
            email: "pat@example.com",
            display_name: "Pat Example",
            role: Role::Admin,
        },
        crate::clock::now_utc(),
    )
    .unwrap();
    let token = session_for(
        &db_path,
        created.user.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());

    for uri in ["/api/ping", "/api/status"] {
        let response = app.clone().oneshot(bearer_get(uri, &token)).await.unwrap();
        assert_ne!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
    let refused = app
        .oneshot(bearer_get("/api/accounts", &token))
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(refused).await["error"]["code"],
        "password_change_required"
    );
}

#[tokio::test]
async fn renewal_slides_thirty_days_hourly_and_stops_at_ninety() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(&db_path, pat.id, SessionKind::Cookie, t0());
    let clock = Arc::new(Mutex::new(t0()));
    let (app, _state) = served_at(&db_path, clock.clone());
    let set_cookie_at = |days: i64| {
        *clock.lock().unwrap() = t0() + Duration::days(days);
        let app = app.clone();
        let token = token.clone();
        async move {
            let response = app.oneshot(cookie_get("/api/ping", &token)).await.unwrap();
            (response.status(), header_str(&response, header::SET_COOKIE))
        }
    };

    let (status, cookie) = set_cookie_at(0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cookie, "", "used within the hour: no renewal");

    let (_, cookie) = set_cookie_at(20).await;
    assert!(cookie.contains("Max-Age=2592000"), "{cookie}");
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    assert!(cookie.contains("Secure"), "public host: {cookie}");

    set_cookie_at(45).await;
    let (_, cookie) = set_cookie_at(70).await;
    assert!(
        cookie.contains(&format!("Max-Age={}", 20 * 86_400)),
        "capped at 90 days: {cookie}"
    );

    let (status, _) = set_cookie_at(90).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_renewed_cookie_on_loopback_is_not_secure() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(&db_path, pat.id, SessionKind::Cookie, t0());
    let clock = Arc::new(Mutex::new(t0() + Duration::days(2)));
    let (app, _state) = served_at(&db_path, clock);
    let response = app.oneshot(session_get("/api/ping", &token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = header_str(&response, header::SET_COOKIE);
    assert!(cookie.contains("Max-Age=2592000"), "{cookie}");
    assert!(!cookie.contains("Secure"), "loopback: {cookie}");
}

#[tokio::test]
async fn an_idle_session_expires_after_thirty_days() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(&db_path, pat.id, SessionKind::Bearer, t0());
    let clock = Arc::new(Mutex::new(t0() + Duration::days(30)));
    let (app, _state) = served_at(&db_path, clock);
    let response = app.oneshot(bearer_get("/api/ping", &token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn disabling_a_user_ends_their_next_request() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let sam = add_ready_user(&db_path, "sam@example.com", Role::Admin);
    let token = session_for(
        &db_path,
        sam.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    assert_eq!(
        app.clone()
            .oneshot(bearer_get("/api/ping", &token))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let conn = crate::db::get_connection(&db_path).unwrap();
    crate::identity::users::disable_user(&conn, sam.id, crate::clock::now_utc()).unwrap();
    assert_eq!(
        app.oneshot(bearer_get("/api/ping", &token))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

/// A bearer session for `id` and a request to `uri` carrying it, with a JSON
/// body when one is given.
fn bearer(method: &str, uri: &str, token: &str, body: Option<&str>) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    match body {
        Some(json) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json.to_owned()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

fn bearer_for(db_path: &std::path::Path, id: i64) -> String {
    session_for(db_path, id, SessionKind::Bearer, crate::clock::now_utc())
}

/// What the guards should answer `access` for `caller`, or `None` to admit.
fn expected(access: super::authz::Access, caller: Option<Role>) -> Option<&'static str> {
    use super::authz::Access;
    match (access, caller) {
        (Access::PreAuth, _) => None,
        (Access::Min(_), None) => Some("unauthorized"),
        (Access::Min(min), Some(role)) if role >= min => None,
        (Access::Min(_), Some(_)) => Some("role"),
    }
}

#[tokio::test]
async fn the_role_matrix_holds_for_every_route_in_shared_mode() {
    let _config = TempConfig::new();
    let (_dir, db_path, ids) = matrix_books();
    let (app, state) = served_app(&db_path, public_config());
    assert_eq!(state.mode(), super::mode::Mode::Shared);
    let callers = [
        (None, None),
        (Some(Role::ReadOnly), Some(ids[2])),
        (Some(Role::Bookkeeper), Some(ids[1])),
        (Some(Role::Admin), Some(ids[0])),
    ];
    for case in inventory() {
        for (role, id) in callers {
            let token = id.map(|id| bearer_for(&db_path, id));
            let credential = token
                .as_deref()
                .map_or(Credential::None, Credential::Bearer);
            let response = app
                .clone()
                .oneshot(case_request(&case, credential))
                .await
                .unwrap();
            assert_eq!(
                guard_refusal(response).await,
                expected(case.access, role),
                "{} {} as {role:?}",
                case.method,
                case.template
            );
        }
    }
    assert!(!crate::db::is_encrypted(&db_path).unwrap());
    assert_eq!(state.db_path(), db_path);
}

/// Judged by the router, not the table: every method on every sampled path,
/// as a read-only user. Whatever a guard does not refuse must be a route the
/// table opens to read-only, so a route that escaped the guard — merged after
/// it, say — fails here whatever the table says.
#[tokio::test]
async fn every_method_on_every_sampled_path_is_guarded_for_read_only() {
    use super::authz::Access;
    let _config = TempConfig::new();
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let reader = bearer_for(&db_path, ids[2]);
    let mut paths: Vec<(&str, &str)> = inventory()
        .iter()
        .map(|case| (case.template, case.uri))
        .collect();
    paths.sort();
    paths.dedup();
    for (template, uri) in paths {
        for method in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"] {
            let body = if matches!(method, "GET" | "HEAD") {
                None
            } else {
                Some("{}")
            };
            let response = app
                .clone()
                .oneshot(bearer(method, uri, &reader, body))
                .await
                .unwrap();
            let status = response.status();
            let refused = if method == "HEAD" {
                // A HEAD answer has no body to name its guard.
                matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN).then_some("role")
            } else {
                guard_refusal(response).await
            };
            let looked_up = if method == "HEAD" { "GET" } else { method };
            let entry = super::authz::ROUTE_ROLES
                .iter()
                .find(|(m, p, _)| m.as_str() == looked_up && *p == template)
                .map(|(_, _, access)| *access);
            match refused {
                Some("role") | Some("no_role_entry") | Some("unauthorized") => {}
                _ => assert!(
                    matches!(
                        entry,
                        Some(Access::Min(Role::ReadOnly)) | Some(Access::PreAuth)
                    ),
                    "{method} {uri} reached its handler as read-only with entry {entry:?}"
                ),
            }
        }
    }
}

#[tokio::test]
async fn the_local_owner_passes_every_listed_route_and_nothing_leaves_the_temp_dir() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);
    for case in inventory() {
        let response = app
            .clone()
            .oneshot(case_request(&case, Credential::LocalCookie(&token)))
            .await
            .unwrap();
        assert_eq!(
            guard_refusal(response).await,
            None,
            "{} {}",
            case.method,
            case.template
        );
    }
    assert!(!crate::db::is_encrypted(&db_path).unwrap());
    assert!(crate::db::get_db_password().is_none());
    assert!(crate::settings::try_load_settings()
        .unwrap()
        .simplefin_access_url
        .is_none());
}

#[tokio::test]
async fn a_non_admin_is_judged_by_the_route_not_refused_wholesale() {
    let _config = TempConfig::new();
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let (sam, rae) = (bearer_for(&db_path, ids[1]), bearer_for(&db_path, ids[2]));
    let account = r#"{"name":"Acme Checking","accountType":"checking"}"#;

    let (status, json) = send(&app, bearer("POST", "/api/accounts", &rae, Some(account))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "role");
    assert_eq!(json["error"]["details"]["required"], "bookkeeper");

    let (status, json) = send(&app, bearer("POST", "/api/accounts", &sam, Some(account))).await;
    assert_eq!(status, StatusCode::CREATED, "{json}");

    let (status, json) = send(
        &app,
        bearer("PUT", "/api/settings/company", &sam, Some("{}")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    assert_eq!(json["error"]["details"]["required"], "admin");

    for uri in ["/api/accounts", "/api/status", "/api/reports/pnl"] {
        let (status, json) = send(&app, bearer("GET", uri, &rae, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {json}");
    }
}

#[tokio::test]
async fn head_is_judged_as_get_and_an_unlisted_route_is_refused_for_everyone() {
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let (pat, rae) = (bearer_for(&db_path, ids[0]), bearer_for(&db_path, ids[2]));

    let head = app
        .clone()
        .oneshot(bearer("HEAD", "/api/accounts", &rae, None))
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::OK);

    let (status, json) = send(&app, bearer("GET", "/api/_unlisted_probe", &pat, None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "no_role_entry");

    let (status, json) = send(&app, bearer("PUT", "/api/accounts", &pat, Some("{}"))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "no_role_entry");
}

#[tokio::test]
async fn near_miss_paths_reach_the_fallback() {
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let rae = bearer_for(&db_path, ids[2]);
    for uri in ["/api/accounts/", "/api/%61ccounts", "/api/no-such-route"] {
        let (status, json) = send(&app, bearer("GET", uri, &rae, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {json}");
        assert_eq!(json["error"]["code"], "not_found", "{uri}");
    }
}

// -- the users API -----------------------------------------------------------

#[tokio::test]
async fn an_admin_adds_lists_changes_and_resets_users() {
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let pat = bearer_for(&db_path, ids[0]);
    let sam_session = bearer_for(&db_path, ids[1]);

    let add = r#"{"email":"kim@example.com","displayName":"Kim Example","role":"read_only"}"#;
    let (status, json) = send(&app, bearer("POST", "/api/users", &pat, Some(add))).await;
    assert_eq!(status, StatusCode::CREATED, "{json}");
    assert_eq!(json["user"]["role"], "read_only");
    assert_eq!(json["user"]["mustChangePassword"], true);
    let temporary = json["temporaryPassword"].as_str().unwrap();
    assert!(temporary.len() >= 20, "{temporary}");
    let kim = json["user"]["id"].as_i64().unwrap();

    let (status, json) = send(&app, bearer("POST", "/api/users", &pat, Some(add))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "duplicate_email");

    let (status, json) = send(&app, bearer("GET", "/api/users", &pat, None)).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let rows = json.as_array().unwrap();
    assert_eq!(rows.len(), 5);
    let keys: std::collections::BTreeSet<&str> = rows[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "activeSessions",
            "createdAt",
            "disabled",
            "displayName",
            "email",
            "id",
            "lastSeenAt",
            "mustChangePassword",
            "role",
            "totpEnabled"
        ]
        .into_iter()
        .collect()
    );

    let uri = format!("/api/users/{kim}");
    let (status, json) = send(
        &app,
        bearer("PATCH", &uri, &pat, Some(r#"{"role":"bookkeeper"}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["user"]["role"], "bookkeeper");
    let (status, json) = send(&app, bearer("PATCH", &uri, &pat, Some("{}"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "empty_patch");
    let (status, _) = send(
        &app,
        bearer("PATCH", &uri, &pat, Some(r#"{"role":"owner"}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let reset = format!("/api/users/{}/reset-password", ids[1]);
    let (status, json) = send(&app, bearer("POST", &reset, &pat, None)).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(json["temporaryPassword"].is_string());
    let (status, _) = send(&app, bearer("GET", "/api/ping", &sam_session, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, json) = send(
        &app,
        bearer("DELETE", &format!("/api/users/{kim}/totp"), &pat, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let (status, json) = send(
        &app,
        bearer("POST", &format!("/api/users/{kim}/disable"), &pat, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["user"]["disabled"], true);
    let (status, json) = send(
        &app,
        bearer("POST", &format!("/api/users/{kim}/enable"), &pat, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["user"]["disabled"], false);

    let (status, json) = send(
        &app,
        bearer("POST", "/api/users/999999/disable", &pat, None),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "user");
}

#[tokio::test]
async fn an_admin_cannot_act_on_themselves_except_to_sign_out() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let token = bearer_for(&db_path, pat.id);
    let me = format!("/api/users/{}", pat.id);

    for (method, uri, body) in [
        ("PATCH", me.clone(), Some(r#"{"role":"bookkeeper"}"#)),
        ("POST", format!("{me}/disable"), None),
        ("POST", format!("{me}/reset-password"), None),
        ("DELETE", format!("{me}/totp"), None),
    ] {
        let (status, json) = send(&app, bearer(method, &uri, &token, body)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method} {uri}: {json}");
        assert_eq!(json["error"]["details"]["reason"], "self", "{method} {uri}");
    }
    let (status, json) = send(
        &app,
        bearer("PATCH", &me, &token, Some(r#"{"role":"admin"}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the same role is a no-op: {json}");
    let (status, json) = send(
        &app,
        bearer(
            "PATCH",
            &me,
            &token,
            Some(r#"{"role":"admin","displayName":"Pat E."}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["user"]["displayName"], "Pat E.");

    let cookie = session_for(
        &db_path,
        pat.id,
        SessionKind::Cookie,
        crate::clock::now_utc(),
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("{me}/sessions"))
                .header(header::HOST, HOST)
                .header(header::ORIGIN, format!("http://{HOST}"))
                .header(header::COOKIE, format!("nigel_session={cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(header_str(&response, header::SET_COOKIE).contains("Max-Age=0"));
    assert!(json_body(response).await["ended"].as_u64().unwrap() >= 2);
    let (status, _) = send(&app, bearer("GET", "/api/ping", &token, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn another_admin_may_demote_and_the_last_admin_is_kept() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let sam = add_ready_user(&db_path, "sam@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let sam_token = bearer_for(&db_path, sam.id);

    let (status, json) = send(
        &app,
        bearer(
            "PATCH",
            &format!("/api/users/{}", pat.id),
            &sam_token,
            Some(r#"{"role":"bookkeeper"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let (status, json) = send(
        &app,
        bearer(
            "PATCH",
            &format!("/api/users/{}", sam.id),
            &sam_token,
            Some(r#"{"role":"read_only"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "self");
}

#[cfg(feature = "desktop")]
#[tokio::test]
async fn the_local_owner_cannot_demote_or_disable_the_last_admin() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let state = AppState::new(db_path.clone(), super::auth::generate_token());
    let app = super::build_desktop_router(
        state,
        super::auth::TrustedOrigins::exactly(vec!["localhost".to_string()]),
    );
    let call = |method: &str, uri: String, body: Option<&'static str>| {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "localhost");
        match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        }
    };
    let (status, json) = send(
        &app,
        call(
            "PATCH",
            format!("/api/users/{}", pat.id),
            Some(r#"{"role":"read_only"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "last_admin");
    let (status, json) = send(
        &app,
        call("POST", format!("/api/users/{}/disable", pat.id), None),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "last_admin");
}

#[tokio::test]
async fn a_demotion_takes_effect_on_the_next_request() {
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let (pat, sam) = (bearer_for(&db_path, ids[0]), bearer_for(&db_path, ids[1]));
    let account = r#"{"name":"Acme Checking","accountType":"checking"}"#;
    let (status, _) = send(&app, bearer("POST", "/api/accounts", &sam, Some(account))).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = send(
        &app,
        bearer(
            "PATCH",
            &format!("/api/users/{}", ids[1]),
            &pat,
            Some(r#"{"role":"read_only"}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let other = r#"{"name":"Acme Savings","accountType":"savings"}"#;
    let (status, json) = send(&app, bearer("POST", "/api/accounts", &sam, Some(other))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "role");
}

#[tokio::test]
async fn a_non_admin_learns_nothing_about_user_ids() {
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let sam = bearer_for(&db_path, ids[1]);
    for (method, uri) in [
        ("GET", "/api/users"),
        ("POST", "/api/users/999999/disable"),
        ("POST", "/api/users/abc/disable"),
        ("POST", "/api/users/1/disable"),
    ] {
        let (status, json) = send(&app, bearer(method, uri, &sam, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {json}");
        assert_eq!(json["error"]["details"]["reason"], "role", "{uri}");
    }
}

#[tokio::test]
async fn users_routes_on_books_without_users_are_local_mode() {
    let (_dir, db_path) = temp_db();
    let (app, token) = app_for(&db_path);
    let (status, json) = get_json(&app, "/api/users", &token).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "local_mode");
    let add = serde_json::json!({ "email": "pat@example.com", "displayName": "Pat Example", "role": "admin" });
    let (status, json) = post_json(&app, "/api/users", &token, &add).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "local_mode");
    let (status, json) =
        post_json(&app, "/api/users/1/disable", &token, &serde_json::json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{json}");
    assert_eq!(json["error"]["details"]["reason"], "local_mode");
    let conn = crate::db::get_connection(&db_path).unwrap();
    assert!(!crate::identity::users::has_users(&conn).unwrap());
}

#[tokio::test]
async fn adding_a_user_through_the_api_rederives_the_mode() {
    let (_dir, db_path) = temp_db();
    let state = AppState::for_serve(db_path.clone(), super::mode::Mode::Local, public_config());
    let app = super::build_router(state.clone());
    let token = state.local_token().unwrap().expose().to_string();
    state.refresh_mode_throttled().await;
    add_ready_user(&db_path, "pat@example.com", Role::Admin);

    let add = serde_json::json!({ "email": "sam@example.com", "displayName": "Sam Example", "role": "read_only" });
    let (status, json) = post_json(&app, "/api/users", &token, &add).await;
    assert_eq!(status, StatusCode::CREATED, "{json}");
    assert_eq!(state.mode(), super::mode::Mode::Shared);
    let response = app.oneshot(session_get("/api/ping", &token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

// -- shared-mode refusals ----------------------------------------------------

#[tokio::test]
async fn a_shared_server_refuses_to_move_or_rekey_its_books() {
    let _config = TempConfig::new();
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, state) = served_app(&db_path, public_config());
    let token = bearer_for(&db_path, pat.id);

    let (other_dir, other_db) = temp_db();
    let (locked_dir, locked_db) = temp_db();
    encrypt(&locked_db);
    crate::db::set_db_password_for_tests(None);
    let _ = other_db;

    for path in [other_dir.path(), locked_dir.path()] {
        let body = serde_json::json!({ "path": path }).to_string();
        let (status, json) = send(
            &app,
            bearer("POST", "/api/settings/data-dir", &token, Some(&body)),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{json}");
        assert_eq!(json["error"]["details"]["reason"], "shared_mode");
    }
    for (uri, body) in [
        (
            "/api/settings/password/set",
            r#"{"newPassword":"a long passphrase for tests"}"#,
        ),
        (
            "/api/settings/password/change",
            r#"{"currentPassword":"x","newPassword":"a long passphrase for tests"}"#,
        ),
        (
            "/api/settings/password/remove",
            r#"{"currentPassword":"x"}"#,
        ),
    ] {
        let (status, json) = send(&app, bearer("POST", uri, &token, Some(body))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}: {json}");
        assert_eq!(json["error"]["details"]["reason"], "shared_mode", "{uri}");
    }
    assert_eq!(state.db_path(), db_path);
    assert!(!crate::db::is_encrypted(&db_path).unwrap());
    assert_eq!(state.mode(), super::mode::Mode::Shared);
}

#[tokio::test]
async fn a_local_server_keeps_the_folder_and_password_operations() {
    let _config = TempConfig::new();
    let (_dir, db_path) = temp_db();
    let (app, token) = app_for(&db_path);
    let (status, json) = post_json(
        &app,
        "/api/settings/data-dir",
        &token,
        &serde_json::json!({ "path": "/nonexistent/nigel-x" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    assert_ne!(json["error"]["details"]["reason"], "shared_mode");
}

#[tokio::test]
async fn status_hides_the_data_folder_from_non_admins_in_shared_mode() {
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    for (id, hidden) in [(ids[1], true), (ids[2], true), (ids[0], false)] {
        let token = bearer_for(&db_path, id);
        let (status, json) = send(&app, bearer("GET", "/api/status", &token, None)).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["mode"], "shared");
        assert_eq!(json["dataDir"].is_null(), hidden, "{json}");
        assert_eq!(json["dataDirDisplay"].is_null(), hidden, "{json}");
    }
    let (_dir, db_path) = temp_db();
    let (app, token) = app_for(&db_path);
    let json = status_json(&app, &token).await;
    assert!(json["dataDir"].is_string());
}

#[tokio::test]
async fn an_admin_reaches_the_data_routes_and_status_reports_shared() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());

    let accounts = app
        .clone()
        .oneshot(bearer_get("/api/accounts", &token))
        .await
        .unwrap();
    assert_eq!(accounts.status(), StatusCode::OK);
    let status = app
        .oneshot(bearer_get("/api/status", &token))
        .await
        .unwrap();
    assert_eq!(json_body(status).await["mode"], "shared");
}

#[tokio::test]
async fn unlocking_books_that_have_users_ends_the_token_session() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    encrypt(&db_path);
    crate::db::set_db_password_for_tests(None);
    let (app, state) = served_app(&db_path, public_config());
    assert_eq!(state.mode(), super::mode::Mode::Local);
    let token = state.local_token().unwrap().expose().to_string();

    let unlocked = app
        .clone()
        .oneshot(session_post("/api/unlock", &token, &unlock_body(PASSWORD)))
        .await
        .unwrap();
    assert_eq!(unlocked.status(), StatusCode::OK);
    assert_eq!(state.mode(), super::mode::Mode::Shared);

    let next = app.oneshot(session_get("/api/ping", &token)).await.unwrap();
    assert_eq!(next.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(next).await["error"]["details"]["mode"], "shared");
    crate::db::set_db_password_for_tests(None);
}

#[tokio::test]
async fn switching_to_a_folder_whose_books_have_users_ends_the_token_session() {
    let _config = TempConfig::new();
    let (_dir, db_path) = temp_db();
    let (app, state) = served_app(&db_path, public_config());
    assert_eq!(state.mode(), super::mode::Mode::Local);
    let token = state.local_token().unwrap().expose().to_string();

    let (_other_dir, other_db) = temp_db();
    add_ready_user(&other_db, "pat@example.com", Role::Admin);
    let body = serde_json::json!({ "path": other_db.parent().unwrap().to_string_lossy() });
    let switched = app
        .clone()
        .oneshot(session_post(
            "/api/settings/data-dir",
            &token,
            &body.to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(switched.status(), StatusCode::OK);
    assert_eq!(json_body(switched).await["mode"], "shared");
    assert_eq!(state.mode(), super::mode::Mode::Shared);

    let next = app.oneshot(session_get("/api/ping", &token)).await.unwrap();
    assert_eq!(next.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(next).await["error"]["details"]["mode"], "shared");
}

use axum::extract::ConnectInfo;
use std::net::SocketAddr;

fn login_request(body: &str, origin: Option<&str>, peer: &str) -> Request<Body> {
    let mut builder =
        public_request("POST", "/api/auth/login").header(header::CONTENT_TYPE, "application/json");
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    let mut request = builder.body(Body::from(body.to_owned())).unwrap();
    let peer: SocketAddr = peer.parse().unwrap();
    request.extensions_mut().insert(ConnectInfo(peer));
    request
}

fn login_body(email: &str, password: &str) -> String {
    serde_json::json!({ "email": email, "password": password }).to_string()
}

const PEER: &str = "198.51.100.7:50000";

#[tokio::test]
async fn a_browser_login_sets_a_secure_cookie_on_the_public_host() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());

    let response = app
        .clone()
        .oneshot(login_request(
            &login_body("Pat@Example.com", READY_PASSWORD),
            Some(PUBLIC_URL),
            PEER,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = header_str(&response, header::SET_COOKIE);
    for part in [
        "nigel_session=",
        "HttpOnly",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=2592000",
        "Secure",
    ] {
        assert!(cookie.contains(part), "{part}: {cookie}");
    }
    let json = json_body(response).await;
    assert_eq!(json["user"]["email"], "pat@example.com");
    assert_eq!(json["user"]["role"], "admin");
    assert!(json.get("token").is_none());

    let token = cookie
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("nigel_session=")
        .to_string();
    let me = app
        .oneshot(cookie_get("/api/auth/me", &token))
        .await
        .unwrap();
    let me = json_body(me).await;
    assert_eq!(me["mode"], "shared");
    assert_eq!(me["role"], "admin");
    assert_eq!(me["user"]["displayName"], "Pat Example");
    assert_eq!(me["user"]["mustChangePassword"], false);
}

#[tokio::test]
async fn a_loopback_login_cookie_is_not_secure() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, "http://127.0.0.1:5731")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(login_body("pat@example.com", READY_PASSWORD)))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = header_str(&response, header::SET_COOKIE);
    assert!(cookie.contains("nigel_session="), "{cookie}");
    assert!(!cookie.contains("Secure"), "{cookie}");
}

#[tokio::test]
async fn a_native_login_answers_a_bearer_token_and_sets_no_cookie() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let body = serde_json::json!({
        "email": "pat@example.com", "password": READY_PASSWORD, "client": "native"
    })
    .to_string();
    let response = app
        .clone()
        .oneshot(login_request(&body, None, PEER))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_str(&response, header::SET_COOKIE), "");
    let json = json_body(response).await;
    let token = json["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);
    assert!(json["expiresAt"].as_str().unwrap().ends_with('Z'));
    let ping = app.oneshot(bearer_get("/api/ping", &token)).await.unwrap();
    assert_eq!(ping.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_browser_login_without_an_origin_is_refused() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let response = app
        .oneshot(login_request(
            &login_body("pat@example.com", READY_PASSWORD),
            None,
            PEER,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(header_str(&response, header::SET_COOKIE), "");
}

#[tokio::test]
async fn wrong_unknown_and_disabled_credentials_all_answer_alike() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let sam = add_ready_user(&db_path, "sam@example.com", Role::Admin);
    let conn = crate::db::get_connection(&db_path).unwrap();
    crate::identity::users::disable_user(&conn, sam.id, crate::clock::now_utc()).unwrap();
    let (app, _state) = served_app(&db_path, public_config());

    let mut answers = Vec::new();
    for (email, password, peer) in [
        (
            "pat@example.com",
            "not the password at all",
            "198.51.100.1:1",
        ),
        ("nobody@example.com", READY_PASSWORD, "198.51.100.2:1"),
        ("sam@example.com", READY_PASSWORD, "198.51.100.3:1"),
        ("not an email", READY_PASSWORD, "198.51.100.4:1"),
    ] {
        let response = app
            .clone()
            .oneshot(login_request(
                &login_body(email, password),
                Some(PUBLIC_URL),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{email}");
        answers.push(body_string(response).await);
    }
    assert!(answers.windows(2).all(|w| w[0] == w[1]), "{answers:?}");
    let json: serde_json::Value = serde_json::from_str(&answers[0]).unwrap();
    assert_eq!(json["error"]["code"], "invalid_credentials");
    assert_eq!(
        json["error"]["message"],
        "That email and password don't match."
    );
}

#[tokio::test]
async fn five_wrong_passwords_lock_the_account_before_the_password_is_checked() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    for _ in 0..5 {
        let wrong = app
            .clone()
            .oneshot(login_request(
                &login_body("pat@example.com", "wrong password here"),
                Some(PUBLIC_URL),
                PEER,
            ))
            .await
            .unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    }
    let locked = app
        .oneshot(login_request(
            &login_body("pat@example.com", READY_PASSWORD),
            Some(PUBLIC_URL),
            "198.51.100.99:1",
        ))
        .await
        .unwrap();
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    let json = json_body(locked).await;
    assert_eq!(json["error"]["code"], "too_many_attempts");
    assert_eq!(
        json["error"]["message"],
        "Sign-in is temporarily unavailable. Try again later."
    );
    let wait = json["error"]["details"]["retryAfterMs"].as_u64().unwrap();
    assert!(wait > 0 && wait <= 15 * 60 * 1000, "{wait}");
}

/// Two-step for pat, sealed under a server key in a temporary config dir
/// that the caller keeps alive.
fn enrol_totp(db_path: &std::path::Path, user_id: i64) -> [u8; 20] {
    use crate::identity::{seal, totp, users};
    let key = seal::ServerKey::load_or_create(&seal::key_path()).unwrap();
    let secret = [7u8; 20];
    let now = crate::clock::now_utc();
    let conn = crate::db::get_connection(db_path).unwrap();
    users::set_totp_secret(&conn, user_id, &key, &secret, totp::step_at(now) - 5, now).unwrap();
    secret
}

#[tokio::test]
async fn a_second_factor_is_asked_for_then_checked() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let _config = crate::settings::TempConfigDir::new();
    let secret = enrol_totp(&db_path, pat.id);
    let (app, _state) = served_app(&db_path, public_config());

    let needs_code = app
        .clone()
        .oneshot(login_request(
            &login_body("pat@example.com", READY_PASSWORD),
            Some(PUBLIC_URL),
            PEER,
        ))
        .await
        .unwrap();
    assert_eq!(needs_code.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(needs_code).await["error"]["code"],
        "totp_required"
    );

    let outside_the_window = crate::identity::totp::code_for_step(
        &secret,
        crate::identity::totp::step_at(crate::clock::now_utc()) + 5,
    );
    let wrong = serde_json::json!({
        "email": "pat@example.com", "password": READY_PASSWORD, "code": outside_the_window
    })
    .to_string();
    let wrong = app
        .clone()
        .oneshot(login_request(&wrong, Some(PUBLIC_URL), PEER))
        .await
        .unwrap();
    let wrong = json_body(wrong).await;
    assert_eq!(wrong["error"]["code"], "invalid_credentials");
    assert_eq!(
        wrong["error"]["message"],
        "That code didn't match. Check the time on your device."
    );

    let code = crate::identity::totp::code_for_step(
        &secret,
        crate::identity::totp::step_at(crate::clock::now_utc()),
    );
    let right = serde_json::json!({
        "email": "pat@example.com", "password": READY_PASSWORD, "code": code
    })
    .to_string();
    let right = app
        .oneshot(login_request(&right, Some(PUBLIC_URL), PEER))
        .await
        .unwrap();
    assert_eq!(right.status(), StatusCode::OK);
}

#[tokio::test]
async fn being_asked_for_a_code_is_not_a_failed_attempt() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let _config = crate::settings::TempConfigDir::new();
    let secret = enrol_totp(&db_path, pat.id);
    let (app, _state) = served_app(&db_path, public_config());

    for _ in 0..6 {
        let needs_code = app
            .clone()
            .oneshot(login_request(
                &login_body("pat@example.com", READY_PASSWORD),
                Some(PUBLIC_URL),
                PEER,
            ))
            .await
            .unwrap();
        assert_eq!(
            json_body(needs_code).await["error"]["code"],
            "totp_required"
        );
    }
    let code = crate::identity::totp::code_for_step(
        &secret,
        crate::identity::totp::step_at(crate::clock::now_utc()),
    );
    let right = serde_json::json!({
        "email": "pat@example.com", "password": READY_PASSWORD, "code": code
    })
    .to_string();
    let right = app
        .oneshot(login_request(&right, Some(PUBLIC_URL), PEER))
        .await
        .unwrap();
    assert_eq!(right.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_second_factor_this_server_cannot_check_is_not_a_failed_attempt() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let config = crate::settings::TempConfigDir::new();
    enrol_totp(&db_path, pat.id);
    drop(config);
    let _other_config = crate::settings::TempConfigDir::new();
    let (app, _state) = served_app(&db_path, public_config());

    let with_code = serde_json::json!({
        "email": "pat@example.com", "password": READY_PASSWORD, "code": "123456"
    })
    .to_string();
    for _ in 0..6 {
        let unavailable = app
            .clone()
            .oneshot(login_request(&with_code, Some(PUBLIC_URL), PEER))
            .await
            .unwrap();
        assert_eq!(unavailable.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let json = json_body(unavailable).await;
        assert_eq!(json["error"]["details"]["reason"], "totp_unavailable");
    }
}

#[tokio::test]
async fn an_oversized_login_body_is_refused_before_any_check() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let body = login_body("pat@example.com", &"x".repeat(9 * 1024));
    let response = app
        .oneshot(login_request(&body, Some(PUBLIC_URL), PEER))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(!body_string(response).await.contains("xxxx"));
}

#[tokio::test]
async fn a_malformed_login_body_quotes_nothing_back() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let body = r#"{"email":"pat@example.com","password":12345678901}"#;
    let response = app
        .oneshot(login_request(body, Some(PUBLIC_URL), PEER))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(!body_string(response).await.contains("12345678901"));
}

#[tokio::test]
async fn logout_ends_the_session_and_expires_the_cookie() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Cookie,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    let response = app
        .clone()
        .oneshot(
            public_request("POST", "/api/auth/logout")
                .header(header::COOKIE, format!("nigel_session={token}"))
                .header(header::ORIGIN, PUBLIC_URL)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(header_str(&response, header::SET_COOKIE).contains("Max-Age=0"));
    assert_eq!(json_body(response).await["loggedOut"], true);
    let after = app.oneshot(cookie_get("/api/ping", &token)).await.unwrap();
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sign_in_routes_answer_while_the_books_are_locked() {
    let (_dir, db_path) = temp_db();
    encrypt(&db_path);
    crate::db::set_db_password_for_tests(None);
    let (app, state) = served_app(&db_path, public_config());
    let token = state.local_token().unwrap().expose().to_string();
    let me = app
        .clone()
        .oneshot(session_get("/api/auth/me", &token))
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);
    let logout = app
        .oneshot(session_post("/api/auth/logout", &token, ""))
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::OK);
}

fn bearer_post(uri: &str, token: &str, body: serde_json::Value) -> Request<Body> {
    public_request("POST", uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn a_temporary_password_is_changed_and_other_sessions_end() {
    let (_dir, db_path) = temp_db();
    let conn = crate::db::get_connection(&db_path).unwrap();
    let created = crate::identity::users::create_user(
        &conn,
        &crate::identity::users::NewUser {
            email: "pat@example.com",
            display_name: "Pat Example",
            role: Role::Admin,
        },
        crate::clock::now_utc(),
    )
    .unwrap();
    let this = session_for(
        &db_path,
        created.user.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let other = session_for(
        &db_path,
        created.user.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());

    for (new, reason) in [
        ("short", "too_short"),
        ("pat@example.com", "matches_identity"),
    ] {
        let response = app
            .clone()
            .oneshot(bearer_post(
                "/api/account/password",
                &this,
                serde_json::json!({
                    "currentPassword": created.temporary_password.as_str(), "newPassword": new
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{new}");
        assert_eq!(
            json_body(response).await["error"]["details"]["reason"],
            reason
        );
    }
    let wrong = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/password",
            &this,
            serde_json::json!({
                "currentPassword": "not it at all", "newPassword": "a brand new passphrase"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(
        json_body(wrong).await["error"]["details"]["reason"],
        "wrong_password"
    );

    let changed = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/password",
            &this,
            serde_json::json!({
                "currentPassword": created.temporary_password.as_str(),
                "newPassword": "a brand new passphrase"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(changed.status(), StatusCode::OK);

    let accounts = app
        .clone()
        .oneshot(bearer_get("/api/accounts", &this))
        .await
        .unwrap();
    assert_eq!(
        accounts.status(),
        StatusCode::OK,
        "must-change cleared, this session kept"
    );
    let ended = app.oneshot(bearer_get("/api/ping", &other)).await.unwrap();
    assert_eq!(ended.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn two_step_is_set_up_confirmed_and_removed() {
    let (_dir, db_path) = temp_db();
    let _config = TempConfig::new();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());

    let wrong_password = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/setup",
            &token,
            serde_json::json!({ "currentPassword": "nope nope nope" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        json_body(wrong_password).await["error"]["details"]["reason"],
        "wrong_password"
    );

    let setup = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/setup",
            &token,
            serde_json::json!({ "currentPassword": READY_PASSWORD }),
        ))
        .await
        .unwrap();
    assert_eq!(setup.status(), StatusCode::OK);
    assert_eq!(
        header_str(&setup, header::CACHE_CONTROL),
        "no-store",
        "the secret is never cached"
    );
    let setup = json_body(setup).await;
    let setup_id = setup["setupId"].as_str().unwrap().to_string();
    let secret_b32 = setup["secret"].as_str().unwrap();
    assert!(setup["otpauthUri"]
        .as_str()
        .unwrap()
        .starts_with("otpauth://totp/Nigel:pat@example.com?secret="));
    assert!(setup["qrSvg"].as_str().unwrap().contains("<svg"));
    let secret = data_encoding::BASE32_NOPAD
        .decode(secret_b32.as_bytes())
        .unwrap();
    assert!(
        !crate::identity::users::get_user(&crate::db::get_connection(&db_path).unwrap(), pat.id)
            .unwrap()
            .unwrap()
            .totp_enabled,
        "nothing stored yet"
    );

    let bad = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/confirm",
            &token,
            serde_json::json!({ "setupId": setup_id, "code": "000000" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        json_body(bad).await["error"]["details"]["reason"],
        "wrong_code"
    );

    let stale = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/confirm",
            &token,
            serde_json::json!({ "setupId": "ff".repeat(16), "code": "000000" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        json_body(stale).await["error"]["details"]["reason"],
        "setup_expired"
    );

    let now = crate::clock::now_utc();
    let step = crate::identity::totp::step_at(now);
    let code = crate::identity::totp::code_for_step(&secret, step);
    let confirmed = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/confirm",
            &token,
            serde_json::json!({ "setupId": setup_id, "code": code }),
        ))
        .await
        .unwrap();
    assert_eq!(confirmed.status(), StatusCode::OK);
    assert!(
        crate::identity::seal::key_path().exists(),
        "server.key created on first enrollment"
    );

    let again = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/setup",
            &token,
            serde_json::json!({ "currentPassword": READY_PASSWORD }),
        ))
        .await
        .unwrap();
    assert_eq!(
        json_body(again).await["error"]["details"]["reason"],
        "totp_enabled"
    );

    let next = crate::identity::totp::code_for_step(&secret, step + 1);
    let removed = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/remove",
            &token,
            serde_json::json!({ "currentPassword": READY_PASSWORD, "code": next }),
        ))
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::OK);
    let conn = crate::db::get_connection(&db_path).unwrap();
    assert!(
        !crate::identity::users::get_user(&conn, pat.id)
            .unwrap()
            .unwrap()
            .totp_enabled
    );
}

#[tokio::test]
async fn account_routes_are_a_conflict_for_the_local_owner() {
    let (_dir, db_path) = temp_db();
    let (app, token) = app_for(&db_path);
    let response = app
        .oneshot(session_post(
            "/api/account/password",
            &token,
            r#"{"currentPassword":"x","newPassword":"y"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(response).await["error"]["details"]["reason"],
        "local_mode"
    );
}

#[tokio::test]
async fn wrong_current_passwords_on_an_account_route_lock_like_logins() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    for _ in 0..5 {
        app.clone()
            .oneshot(bearer_post(
                "/api/account/totp/setup",
                &token,
                serde_json::json!({ "currentPassword": "wrong password here" }),
            ))
            .await
            .unwrap();
    }
    let locked = app
        .oneshot(bearer_post(
            "/api/account/totp/setup",
            &token,
            serde_json::json!({ "currentPassword": READY_PASSWORD }),
        ))
        .await
        .unwrap();
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    let locked = json_body(locked).await;
    assert_eq!(
        locked["error"]["message"],
        "Too many wrong passwords. Try again later."
    );
    let wait = locked["error"]["details"]["retryAfterMs"].as_u64().unwrap();
    assert!(wait > 0 && wait <= 15 * 60 * 1000, "{wait}");
}

#[tokio::test]
async fn wrong_codes_when_removing_two_step_lock_like_logins() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let _config = TempConfig::new();
    let secret = enrol_totp(&db_path, pat.id);
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    let right = crate::identity::totp::code_for_step(
        &secret,
        crate::identity::totp::step_at(crate::clock::now_utc()),
    );
    let wrong = if right == "000000" {
        "111111"
    } else {
        "000000"
    };
    for _ in 0..5 {
        let response = app
            .clone()
            .oneshot(bearer_post(
                "/api/account/totp/remove",
                &token,
                serde_json::json!({ "currentPassword": READY_PASSWORD, "code": wrong }),
            ))
            .await
            .unwrap();
        assert_eq!(
            json_body(response).await["error"]["details"]["reason"],
            "wrong_code"
        );
    }
    let locked = app
        .oneshot(bearer_post(
            "/api/account/totp/remove",
            &token,
            serde_json::json!({ "currentPassword": READY_PASSWORD, "code": right }),
        ))
        .await
        .unwrap();
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_server_key_that_cannot_be_read_is_a_clean_totp_unavailable() {
    let (_dir, db_path) = temp_db();
    let _config = TempConfig::new();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    let key_path = crate::identity::seal::key_path();
    std::fs::create_dir_all(key_path.parent().unwrap()).unwrap();
    std::fs::write(&key_path, b"not a key").unwrap();

    let setup = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/setup",
            &token,
            serde_json::json!({ "currentPassword": READY_PASSWORD }),
        ))
        .await
        .unwrap();
    let setup = json_body(setup).await;
    let secret = data_encoding::BASE32_NOPAD
        .decode(setup["secret"].as_str().unwrap().as_bytes())
        .unwrap();
    let code = crate::identity::totp::code_for_step(
        &secret,
        crate::identity::totp::step_at(crate::clock::now_utc()),
    );
    let confirmed = app
        .oneshot(bearer_post(
            "/api/account/totp/confirm",
            &token,
            serde_json::json!({ "setupId": setup["setupId"], "code": code }),
        ))
        .await
        .unwrap();
    assert_eq!(confirmed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = json_body(confirmed).await;
    assert_eq!(body["error"]["details"]["reason"], "totp_unavailable");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(!message.contains("server.key"), "{message}");
    assert!(!message.contains(&code), "{message}");
    assert_eq!(
        std::fs::read(&key_path).unwrap(),
        b"not a key",
        "left as it is"
    );
}

/// Four wrong codes on remove, then `between` proving the password on
/// another account route, then a fifth wrong code: the account must lock.
async fn proving_the_password_elsewhere_keeps_the_code_count(
    between: serde_json::Value,
    uri: &str,
) {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let _config = TempConfig::new();
    let secret = enrol_totp(&db_path, pat.id);
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    let right = crate::identity::totp::code_for_step(
        &secret,
        crate::identity::totp::step_at(crate::clock::now_utc()),
    );
    let wrong = if right == "000000" {
        "111111"
    } else {
        "000000"
    };
    let remove = |code: &str| {
        bearer_post(
            "/api/account/totp/remove",
            &token,
            serde_json::json!({ "currentPassword": READY_PASSWORD, "code": code }),
        )
    };
    for _ in 0..4 {
        let response = app.clone().oneshot(remove(wrong)).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let middle = app
        .clone()
        .oneshot(bearer_post(uri, &token, between))
        .await
        .unwrap();
    assert!(middle.status().is_client_error(), "{}", middle.status());
    let fifth = app.clone().oneshot(remove(wrong)).await.unwrap();
    assert_eq!(fifth.status(), StatusCode::BAD_REQUEST);
    let locked = app.oneshot(remove(&right)).await.unwrap();
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_two_step_setup_does_not_reset_the_code_count() {
    proving_the_password_elsewhere_keeps_the_code_count(
        serde_json::json!({ "currentPassword": READY_PASSWORD }),
        "/api/account/totp/setup",
    )
    .await;
}

#[tokio::test]
async fn a_refused_new_password_does_not_reset_the_code_count() {
    proving_the_password_elsewhere_keeps_the_code_count(
        serde_json::json!({ "currentPassword": READY_PASSWORD, "newPassword": "short" }),
        "/api/account/password",
    )
    .await;
}

#[tokio::test]
async fn a_setup_answers_only_the_session_that_started_it() {
    let (_dir, db_path) = temp_db();
    let _config = TempConfig::new();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let first = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let second = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());

    let setup = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/setup",
            &first,
            serde_json::json!({ "currentPassword": READY_PASSWORD }),
        ))
        .await
        .unwrap();
    let setup = json_body(setup).await;
    let secret = data_encoding::BASE32_NOPAD
        .decode(setup["secret"].as_str().unwrap().as_bytes())
        .unwrap();
    let code = crate::identity::totp::code_for_step(
        &secret,
        crate::identity::totp::step_at(crate::clock::now_utc()),
    );
    let body = serde_json::json!({ "setupId": setup["setupId"], "code": code });

    let other = app
        .clone()
        .oneshot(bearer_post(
            "/api/account/totp/confirm",
            &second,
            body.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(
        json_body(other).await["error"]["details"]["reason"],
        "setup_expired"
    );
    let own = app
        .oneshot(bearer_post("/api/account/totp/confirm", &first, body))
        .await
        .unwrap();
    assert_eq!(own.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_user_who_must_change_their_password_cannot_start_two_step() {
    let (_dir, db_path) = temp_db();
    let conn = crate::db::get_connection(&db_path).unwrap();
    let created = crate::identity::users::create_user(
        &conn,
        &crate::identity::users::NewUser {
            email: "pat@example.com",
            display_name: "Pat Example",
            role: Role::Admin,
        },
        crate::clock::now_utc(),
    )
    .unwrap();
    let token = session_for(
        &db_path,
        created.user.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    let refused = app
        .oneshot(bearer_post(
            "/api/account/totp/setup",
            &token,
            serde_json::json!({ "currentPassword": created.temporary_password.as_str() }),
        ))
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(refused).await["error"]["code"],
        "password_change_required"
    );
}

/// Every password-verification permit, held until the guard drops.
fn hold_every_password_check(state: &AppState) -> tokio::sync::OwnedSemaphorePermit {
    let all = state.password_checks.available_permits() as u32;
    assert!(all >= 1);
    state
        .password_checks
        .clone()
        .try_acquire_many_owned(all)
        .unwrap()
}

async fn assert_busy(response: axum::response::Response) {
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let json = json_body(response).await;
    assert_eq!(json["error"]["code"], "busy");
    assert!(json["error"]["details"]["retryAfterMs"].as_u64().unwrap() > 0);
}

/// [`served_app`] with a password-verification wait of `wait`.
fn served_app_waiting(
    db_path: &std::path::Path,
    wait: std::time::Duration,
) -> (axum::Router, AppState) {
    let (_, state) = served_app(db_path, public_config());
    let state = state.with_password_check_wait(wait);
    (super::build_router(state.clone()), state)
}

const SHORT_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

#[tokio::test]
async fn a_sign_in_with_no_verification_free_is_refused_busy_and_not_charged() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, state) = served_app_waiting(&db_path, SHORT_WAIT);

    let held = hold_every_password_check(&state);
    for _ in 0..8 {
        let busy = app
            .clone()
            .oneshot(login_request(
                &login_body("pat@example.com", "wrong password here"),
                Some(PUBLIC_URL),
                PEER,
            ))
            .await
            .unwrap();
        assert_busy(busy).await;
    }
    drop(held);

    let right = app
        .oneshot(login_request(
            &login_body("pat@example.com", READY_PASSWORD),
            Some(PUBLIC_URL),
            PEER,
        ))
        .await
        .unwrap();
    assert_eq!(
        right.status(),
        StatusCode::OK,
        "the busy refusals were charged"
    );
}

/// A login dropped while it waits for a verification slot (the client went
/// away) was charged when it was admitted, and the charge stands: five
/// dropped logins lock the account like five wrong passwords.
#[tokio::test]
async fn a_login_dropped_while_waiting_keeps_its_charge() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, state) = served_app_waiting(&db_path, std::time::Duration::from_secs(30));

    let held = hold_every_password_check(&state);
    for _ in 0..super::ratelimit::ACCOUNT_FAILURES {
        let login = app.clone().oneshot(login_request(
            &login_body("pat@example.com", READY_PASSWORD),
            Some(PUBLIC_URL),
            PEER,
        ));
        let waited = tokio::time::timeout(std::time::Duration::from_millis(300), login).await;
        assert!(
            waited.is_err(),
            "the login answered while every slot was held"
        );
    }
    drop(held);

    let right = app
        .oneshot(login_request(
            &login_body("pat@example.com", READY_PASSWORD),
            Some(PUBLIC_URL),
            PEER,
        ))
        .await
        .unwrap();
    assert_eq!(right.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn account_routes_with_no_verification_free_are_refused_busy_and_not_charged() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let _config = crate::settings::TempConfigDir::new();
    let token = session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc(),
    );
    let (app, state) = served_app_waiting(&db_path, SHORT_WAIT);

    let held = hold_every_password_check(&state);
    for _ in 0..4 {
        let busy = app
            .clone()
            .oneshot(bearer_post(
                "/api/account/password",
                &token,
                serde_json::json!({
                    "currentPassword": "not it at all", "newPassword": "a brand new passphrase"
                }),
            ))
            .await
            .unwrap();
        assert_busy(busy).await;
        let busy = app
            .clone()
            .oneshot(bearer_post(
                "/api/account/totp/setup",
                &token,
                serde_json::json!({ "currentPassword": "not it at all" }),
            ))
            .await
            .unwrap();
        assert_busy(busy).await;
    }
    drop(held);

    let changed = app
        .oneshot(bearer_post(
            "/api/account/password",
            &token,
            serde_json::json!({
                "currentPassword": READY_PASSWORD, "newPassword": "a brand new passphrase"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(
        changed.status(),
        StatusCode::OK,
        "the busy refusals were charged"
    );
}

#[tokio::test]
async fn a_sign_in_waits_for_a_verification_freed_within_the_bound() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, state) = served_app_waiting(&db_path, std::time::Duration::from_secs(30));

    let held = hold_every_password_check(&state);
    let waiting = tokio::spawn(app.oneshot(login_request(
        &login_body("pat@example.com", READY_PASSWORD),
        Some(PUBLIC_URL),
        PEER,
    )));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(
        !waiting.is_finished(),
        "the sign-in did not wait for a slot"
    );
    drop(held);

    let response = waiting.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

// -- session-layer carry-overs ----------------------------------------------

fn last_seen(db_path: &std::path::Path, token: &str) -> String {
    let conn = crate::db::get_connection(db_path).unwrap();
    let hash = crate::identity::sessions::token_hash(token).unwrap();
    conn.query_row(
        "SELECT last_seen_at FROM sessions WHERE token_hash = ?1",
        [hash.to_vec()],
        |r| r.get(0),
    )
    .unwrap()
}

#[tokio::test]
async fn a_refused_request_does_not_renew_its_session() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let cookie = session_for(&db_path, pat.id, SessionKind::Cookie, t0());
    let conn = crate::db::get_connection(&db_path).unwrap();
    let created = crate::identity::users::create_user(
        &conn,
        &crate::identity::users::NewUser {
            email: "sam@example.com",
            display_name: "Sam Example",
            role: Role::Admin,
        },
        t0(),
    )
    .unwrap();
    let must_change = session_for(&db_path, created.user.id, SessionKind::Bearer, t0());
    let clock = Arc::new(Mutex::new(t0() + Duration::hours(2)));
    let (app, _state) = served_at(&db_path, clock);
    let before = (
        last_seen(&db_path, &cookie),
        last_seen(&db_path, &must_change),
    );

    let no_origin = public_request("POST", "/api/status")
        .header(header::COOKIE, format!("nigel_session={cookie}"))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(no_origin).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(bearer_get("/api/accounts", &must_change))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app.oneshot(bearer_get("/api/ping", &cookie)).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    assert_eq!(
        (
            last_seen(&db_path, &cookie),
            last_seen(&db_path, &must_change)
        ),
        before
    );
}

#[tokio::test]
async fn an_accepted_request_renews_and_the_cookie_keeps_path_root() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let cookie = session_for(&db_path, pat.id, SessionKind::Cookie, t0());
    let clock = Arc::new(Mutex::new(t0() + Duration::hours(2)));
    let (app, _state) = served_at(&db_path, clock);
    let response = app.oneshot(cookie_get("/api/ping", &cookie)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let set = header_str(&response, header::SET_COOKIE);
    assert!(
        set.contains("; Path=/;") && set.contains("Max-Age="),
        "{set}"
    );
    assert_eq!(last_seen(&db_path, &cookie), "2026-01-01T02:00:00Z");
}

#[tokio::test]
async fn must_change_allows_its_own_password_post_and_refuses_a_post_to_status() {
    let (_dir, db_path) = temp_db();
    let conn = crate::db::get_connection(&db_path).unwrap();
    let created = crate::identity::users::create_user(
        &conn,
        &crate::identity::users::NewUser {
            email: "pat@example.com",
            display_name: "Pat Example",
            role: Role::Admin,
        },
        crate::clock::now_utc(),
    )
    .unwrap();
    let token = bearer_for(&db_path, created.user.id);
    let (app, _state) = served_app(&db_path, public_config());
    let (status, json) = send(
        &app,
        bearer(
            "POST",
            "/api/account/password",
            &token,
            Some(r#"{"currentPassword":"wrong","newPassword":"a long passphrase for tests"}"#),
        ),
    )
    .await;
    assert_ne!(
        json["error"]["code"], "password_change_required",
        "{status} {json}"
    );
    let (status, json) = send(&app, bearer("POST", "/api/status", &token, None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{json}");
    assert_eq!(json["error"]["code"], "password_change_required");
}

#[tokio::test]
async fn an_empty_bearer_is_unauthorized_and_never_falls_back_to_the_cookie() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let cookie = session_for(
        &db_path,
        pat.id,
        SessionKind::Cookie,
        crate::clock::now_utc(),
    );
    let (app, _state) = served_app(&db_path, public_config());
    for value in ["Bearer", "Bearer ", "Bearer    "] {
        let request = public_request("GET", "/api/ping")
            .header(header::AUTHORIZATION, value)
            .header(header::COOKIE, format!("nigel_session={cookie}"))
            .body(Body::empty())
            .unwrap();
        let (status, json) = send(&app, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{value:?}");
        assert_eq!(json["error"]["details"]["mode"], "shared", "{value:?}");
    }
}

#[tokio::test]
async fn logout_ends_this_session_and_keeps_the_others() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (a, b) = (bearer_for(&db_path, pat.id), bearer_for(&db_path, pat.id));
    let (app, _state) = served_app(&db_path, public_config());
    let response = app
        .clone()
        .oneshot(bearer("POST", "/api/auth/logout", &a, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_str(&response, header::SET_COOKIE),
        "",
        "a bearer logout sets no cookie"
    );
    assert_eq!(
        json_body(response).await,
        serde_json::json!({ "loggedOut": true })
    );
    let (status, _) = send(&app, bearer("GET", "/api/ping", &a, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(&app, bearer("GET", "/api/ping", &b, None)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn two_origin_headers_are_refused() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let public = public_request("GET", "/api/ping")
        .header(header::ORIGIN, PUBLIC_URL)
        .header(header::ORIGIN, PUBLIC_URL)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(public).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let loopback = get_request("/api/ping")
        .header(header::ORIGIN, "http://127.0.0.1:5731")
        .header(header::ORIGIN, "http://127.0.0.1:5731")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(loopback).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_request_with_two_hosts_is_never_public() {
    let (_dir, db_path) = temp_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let (app, _state) = served_app(&db_path, public_config());
    let request = Request::builder()
        .uri("/api/ping")
        .header(header::HOST, PUBLIC_HOST)
        .header(header::HOST, PUBLIC_HOST)
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(header_str(&response, header::STRICT_TRANSPORT_SECURITY), "");
}

#[tokio::test]
async fn a_login_sweeps_expired_sessions_before_it_issues_one() {
    let (_dir, db_path) = temp_db();
    let pat = add_ready_user(&db_path, "pat@example.com", Role::Admin);
    session_for(
        &db_path,
        pat.id,
        SessionKind::Bearer,
        crate::clock::now_utc() - Duration::days(100),
    );
    let (app, _state) = served_app(&db_path, public_config());
    let login = public_request("POST", "/api/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({
                "email": "pat@example.com",
                "password": READY_PASSWORD,
                "client": "native"
            })
            .to_string(),
        ))
        .unwrap();
    let (status, json) = send(&app, login).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let conn = crate::db::get_connection(&db_path).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_template_error_names_the_file_relative_to_the_data_folder_below_admin() {
    let _config = TempConfig::new();
    let (_dir, db_path, ids) = matrix_books();
    let data_dir = db_path.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(data_dir.join("templates")).unwrap();
    std::fs::write(data_dir.join("templates/invoice.html"), "<p>{{NOPE}}</p>").unwrap();
    let (app, _state) = served_app(&db_path, public_config());
    let (pat, rae) = (bearer_for(&db_path, ids[0]), bearer_for(&db_path, ids[2]));
    let full = data_dir.display().to_string();

    let mut uris = vec!["/api/invoices/1248/preview"];
    if cfg!(feature = "pdf") {
        uris.push("/api/invoices/1248/preview.pdf");
    }
    for uri in uris {
        let (status, json) = send(&app, bearer("GET", uri, &rae, None)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {json}");
        let message = json["error"]["message"].as_str().unwrap();
        assert!(message.contains("templates/invoice.html"), "{message}");
        assert!(!json.to_string().contains(&full), "{uri}: {json}");

        let (status, json) = send(&app, bearer("GET", uri, &pat, None)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {json}");
        assert!(
            json.to_string().contains(&full),
            "an admin sees the path: {json}"
        );
    }
}

#[tokio::test]
async fn an_unreadable_settings_file_is_named_without_its_folder_below_admin() {
    let _config = TempConfig::new();
    let (_dir, db_path, ids) = matrix_books();
    let (app, _state) = served_app(&db_path, public_config());
    let (pat, rae) = (bearer_for(&db_path, ids[0]), bearer_for(&db_path, ids[2]));
    let bytes = crate::settings::write_malformed_settings();
    let config = crate::settings::config_dir().display().to_string();

    for uri in ["/api/settings/app", "/api/sync"] {
        let (status, json) = send(&app, bearer("GET", uri, &rae, None)).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{uri}: {json}");
        assert_eq!(json["error"]["details"]["reason"], "settings_unreadable");
        let message = json["error"]["message"].as_str().unwrap();
        assert!(
            message.starts_with("settings.json could not be read"),
            "{message}"
        );
        assert!(!json.to_string().contains(&config), "{uri}: {json}");

        let (_, json) = send(&app, bearer("GET", uri, &pat, None)).await;
        assert!(
            json.to_string().contains(&config),
            "an admin sees the path: {json}"
        );
    }
    crate::settings::assert_settings_untouched(&bytes);
}

/// An error body too large to check for paths is not passed on: below admin
/// it becomes a generic error with the same status.
#[tokio::test]
async fn an_error_too_large_to_check_is_answered_generically_with_its_status() {
    let (_dir, db_path, _ids) = matrix_books();
    let (_app, state) = served_app(&db_path, public_config());
    let leaked = db_path.parent().unwrap().display().to_string();
    let big = format!("{leaked} {}", "x".repeat(100 * 1024));
    let app = axum::Router::new()
        .route(
            "/big",
            axum::routing::get(move || {
                let big = big.clone();
                async move { (StatusCode::CONFLICT, big) }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            super::routes::hide_paths_in_errors,
        ))
        .with_state(state);
    let response = app
        .oneshot(Request::builder().uri("/big").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let json = json_body(response).await;
    assert_eq!(json["error"]["code"], "conflict", "{json}");
    assert!(!json.to_string().contains(&leaked), "{json}");
}
