//! The `nigel serve` HTTP server: an axum app on 127.0.0.1 serving the JSON
//! API and the embedded SPA from the same binary.
//!
//! This is the only async entry point in the crate; `main` stays synchronous
//! and [`run`] owns the tokio runtime.

pub mod auth;
pub mod authz;
pub mod boot;
pub mod config;
pub mod error;
pub mod events;
pub mod extract;
pub mod mode;
pub mod pending_totp;
pub mod principal;
pub mod ratelimit;
pub mod routes;
pub mod scheme;
pub mod secret;
#[cfg(test)]
mod shared_tests;
pub mod state;
mod static_files;
#[cfg(any(test, feature = "testutil"))]
pub mod testutil;
pub mod uploads;

use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::get;
use axum::{middleware, Router};
use tokio::net::TcpListener;

use crate::error::{NigelError, Result};
use state::AppState;

/// Start the server and block until shutdown.
pub fn run(port: u16, no_open: bool) -> Result<()> {
    disable_ansi_output();

    let settings = crate::settings::try_load_settings()?;
    let config = config::ServerConfig::from_settings(&settings)?;
    let db_path = PathBuf::from(settings.data_dir).join("nigel.db");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| NigelError::Other(format!("Couldn't start the async runtime: {e}")))?;

    runtime.block_on(serve(db_path, port, no_open, config))
}

/// Turn off `colored`'s escape sequences for the whole process.
///
/// The text report formatters are shared with the terminal, where colour is the
/// point; served over HTTP the same bytes would reach a text export as
/// gibberish. `colored` decides globally, so this is a process-wide switch —
/// which is fine, because a process that is serving is not also drawing a TUI.
pub(crate) fn disable_ansi_output() {
    colored::control::set_override(false);
}

async fn serve(
    db_path: PathBuf,
    port: u16,
    no_open: bool,
    config: config::ServerConfig,
) -> Result<()> {
    let mode = mode::derive_or_local(&db_path, |notice| eprintln!("{notice}"));
    crate::identity::passwords::warm_dummy_hash();
    let facts = boot::read_facts_or_report(&db_path, mode, crate::clock::now_utc(), |notice| {
        eprintln!("{notice}")
    });
    let key_warning = crate::identity::seal::permission_warning(&crate::identity::seal::key_path());
    for notice in boot::startup_notices(mode, &facts, &config, key_warning) {
        eprintln!("{notice}");
    }

    let state = AppState::for_serve(db_path, mode, config.clone());

    // A previous run may have been killed between an upload and its import.
    uploads::purge_stale(&uploads::uploads_dir(&state.db_path()), uploads::MAX_AGE);

    spawn_update_check(state.clone());

    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await?;
    let port = listener.local_addr()?.port();
    let token = state.local_token();
    println!(
        "{}",
        boot::serving_banner(
            mode,
            facts.company.as_deref(),
            &config,
            port,
            token.as_ref().map(|t| t.expose()),
        )
    );

    if !no_open {
        let url = match &token {
            Some(token) => format!("http://127.0.0.1:{port}/auth?token={}", token.expose()),
            None => format!("http://127.0.0.1:{port}/"),
        };
        if let Err(e) = open::that_detached(&url) {
            eprintln!("notice: couldn't open a browser ({e}) — open the URL above yourself.");
        }
    }

    serve_with_shutdown(listener, state, shutdown_signal()).await?;
    println!("Server stopped.");
    Ok(())
}

/// Ask GitHub whether there is a newer release, off the request path.
///
/// One shot rather than a ticker: `check_with_cooldown` will not ask again for
/// 24 hours, so a repeating task in a foreground server would only ever find
/// its own cooldown. It is started from `serve` alone — `serve_with_shutdown`
/// and `build_router` stay free of it, which is what keeps the test suite off
/// the network.
fn spawn_update_check(state: AppState) {
    tokio::spawn(async move {
        // The check is blocking (`reqwest::blocking`) and reads settings.json.
        if let Ok(found) = tokio::task::spawn_blocking(crate::updater::check_with_cooldown).await {
            state.set_update_available(found.map(|info| info.version));
        }
    });
}

async fn serve_with_shutdown(
    listener: TcpListener,
    state: AppState,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    axum::serve(
        listener,
        build_router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

/// Headers on everything this server answers, refusals included, each a
/// **default** a handler may override (the invoice preview answers
/// `SAMEORIGIN` for its own `<iframe>`).
///
/// `nosniff` holds the browser to each response's stated type; `DENY` stops
/// framing; `Referrer-Policy: same-origin` keeps paths out of other sites'
/// logs. Every `/api` answer is `no-store`, so books data never sits in a
/// shared or disk cache. HSTS goes only on answers to the `server_public_url`
/// host, which a proxy serves over https; on loopback it would pin
/// `localhost` to https.
async fn security_headers(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let is_api = path == "/api" || path.starts_with("/api/");
    let public = auth::request_is_public(&state, req.headers());
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    headers
        .entry(header::X_FRAME_OPTIONS)
        .or_insert(HeaderValue::from_static("DENY"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("same-origin"));
    if is_api {
        headers
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
    }
    if public {
        headers
            .entry(header::STRICT_TRANSPORT_SECURITY)
            .or_insert(HeaderValue::from_static("max-age=31536000"));
    }
    response
}

/// The `/api` nest, `/auth` and the static assets: what both routers serve.
/// `/auth` and the static assets carry no data and need no session.
fn base_router(api: Router<AppState>) -> Router<AppState> {
    Router::new()
        .nest("/api", api)
        .route("/auth", get(auth::auth_redirect))
        .fallback(static_files::static_handler)
}

/// The router `nigel serve` runs. Layers run outermost first: the blanket
/// headers, the mode-aware host guard, then — on `/api` only — the session
/// layer, the locked guard and, per matched route, the role guard.
///
/// The session layer wraps the `/api` router itself rather than using
/// `route_layer`, so it also covers that router's 404 fallback.
pub fn build_router(state: AppState) -> Router {
    let api = routes::api_router(&state).layer(middleware::from_fn_with_state(
        state.clone(),
        auth::session_guard,
    ));
    base_router(api)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::served_host_guard,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_headers,
        ))
        .with_state(state)
}

/// The router a desktop shell serves over its custom URI scheme.
///
/// No session guard, because the scheme is registered inside this process and
/// nothing else on the machine can address it — a cookie here would be a token
/// the app issues to itself. The absence is structural: this router is never
/// built with the layer, rather than built with one that is asked to stand
/// down. Every request runs as the local owner, even over books that have
/// users, and passes the role guard on that authority; a route with no
/// role-table entry is refused here too.
///
/// Behind the `desktop` feature, which is not in `default`: bound to a TCP
/// port instead of a desktop shell's custom scheme, `host_guard` alone does
/// not stop another host on the same LAN from reaching the whole API with no
/// session — Host and Origin are request headers a curl invocation sets
/// freely.
#[cfg(feature = "desktop")]
pub fn build_desktop_router(state: AppState, trusted: auth::TrustedOrigins) -> Router {
    // A process that builds this router serves text exports over the scheme
    // rather than drawing a TUI, and the report formatters are shared with the
    // terminal. Doing it here rather than leaving it to the caller keeps the
    // escape sequences out of a downloaded file whoever builds the router.
    disable_ansi_output();

    let api = routes::api_router(&state).layer(middleware::from_fn(authz::as_local_owner));
    base_router(api)
        .layer(middleware::from_fn_with_state(trusted, auth::host_guard))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_headers,
        ))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn the_token_link_is_refused_once_the_server_is_shared() {
        let state = AppState::for_serve(
            PathBuf::from("/nonexistent/nigel.db"),
            mode::Mode::Shared,
            Default::default(),
        );
        let response = build_router(state)
            .oneshot(
                get_request("/auth?token=deadbeef")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        assert_eq!(
            json_body(response).await["error"]["details"]["mode"],
            "shared"
        );
    }

    #[tokio::test]
    async fn in_local_mode_me_is_the_admin_owner_and_login_is_a_conflict() {
        let (_dir, db_path) = temp_db();
        let (app, token) = app_for(&db_path);
        let me = app
            .clone()
            .oneshot(session_get("/api/auth/me", &token))
            .await
            .unwrap();
        let me = json_body(me).await;
        assert_eq!(
            me,
            serde_json::json!({ "mode": "local", "user": null, "role": "admin" })
        );

        let login = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header(header::HOST, HOST)
                    .header(header::ORIGIN, "http://127.0.0.1:5731")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"email":"pat@example.com","password":"x"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(login).await["error"]["details"]["reason"],
            "local_mode"
        );
    }

    #[tokio::test]
    async fn api_without_session_is_unauthorized() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(get_request("/api/ping").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(content_type(&response).starts_with("application/json"));
        let json = json_body(response).await;
        assert_eq!(json["error"]["code"], "unauthorized");
    }

    #[tokio::test]
    async fn non_local_host_is_forbidden_before_the_session_check() {
        let (app, token) = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .header(header::HOST, "evil.com")
                    .header(header::COOKIE, format!("nigel_session={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let json = json_body(response).await;
        assert_eq!(json["error"]["code"], "forbidden");
    }

    #[tokio::test]
    async fn missing_host_header_is_forbidden() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn cross_origin_request_is_forbidden() {
        let (app, token) = test_app();
        let response = app
            .oneshot(
                get_request("/api/ping")
                    .header(header::ORIGIN, "http://evil.com")
                    .header(header::COOKIE, format!("nigel_session={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn auth_sets_cookie_and_redirects() {
        let (app, token) = test_app();
        let response = app
            .oneshot(
                get_request(&format!("/auth?token={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(response.headers()[header::LOCATION], "/");

        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains(&format!("nigel_session={token}")));
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Strict"));
        assert!(cookie.contains("Path=/"));
    }

    #[tokio::test]
    async fn auth_with_wrong_token_is_unauthorized_and_sets_no_cookie() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(
                get_request("/auth?token=deadbeef")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }

    #[tokio::test]
    async fn auth_without_token_is_unauthorized() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(get_request("/auth").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn session_cookie_from_auth_unlocks_ping() {
        let (app, token) = test_app();
        let auth = app
            .oneshot(
                get_request(&format!("/auth?token={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = auth.headers()[header::SET_COOKIE].to_str().unwrap();
        let pair = cookie.split(';').next().unwrap().to_string();

        let (app, _) = {
            let state = AppState::new(PathBuf::from("/nonexistent/nigel.db"), token.clone());
            (build_router(state), ())
        };
        let response = app
            .oneshot(
                get_request("/api/ping")
                    .header(header::COOKIE, pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = json_body(response).await;
        assert_eq!(json["ok"], true);
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    }

    #[tokio::test]
    async fn index_is_served_at_root_without_a_session() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(get_request("/").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert!(content_type(&response).starts_with("text/html"));
        // The one string both the built SPA and the placeholder carry, so the
        // suite does not depend on whether `web/` has been built here.
        assert!(body_string(response).await.contains("<title>Nigel</title>"));
    }

    #[tokio::test]
    async fn unknown_spa_path_falls_back_to_index() {
        let (app, _token) = test_app();
        let index = app
            .oneshot(get_request("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let index_body = body_string(index).await;

        let (app, _token) = test_app();
        let response = app
            .oneshot(
                get_request("/some/deep/spa/route")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert!(content_type(&response).starts_with("text/html"));
        assert_eq!(body_string(response).await, index_body);
    }

    #[tokio::test]
    async fn unknown_api_path_is_a_json_404() {
        let (app, token) = test_app();
        let response = app
            .oneshot(
                get_request("/api/does-not-exist")
                    .header(header::COOKIE, format!("nigel_session={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(content_type(&response).starts_with("application/json"));
        let json = json_body(response).await;
        assert_eq!(json["error"]["code"], "not_found");
        assert!(json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("/api/does-not-exist"));
    }

    #[tokio::test]
    async fn status_describes_an_unencrypted_database() {
        let (dir, db_path) = temp_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        crate::db::set_metadata(&conn, "company_name", "Bluepeak LLC").unwrap();
        drop(conn);

        let (app, token) = app_for(&db_path);
        let json = status_json(&app, &token).await;

        assert_eq!(json["initialized"], true);
        assert_eq!(json["encrypted"], false);
        assert_eq!(json["locked"], false);
        assert_eq!(json["companyName"], "Bluepeak LLC");
        assert_eq!(json["profile"], "business");
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(json["dataDir"], dir.path().display().to_string());
    }

    #[tokio::test]
    async fn status_reports_a_personal_database_profile() {
        crate::db::set_db_password_for_tests(None);
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nigel.db");
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        crate::db::init_db_with_profile(&conn, crate::db::Profile::Personal).unwrap();
        drop(conn);

        let (app, token) = app_for(&db_path);
        let json = status_json(&app, &token).await;

        // The SPA hides the K-1 worksheet and relabels the name field on this.
        assert_eq!(json["profile"], "personal");
    }

    #[tokio::test]
    async fn status_reports_whether_this_build_can_export_pdfs() {
        let (_dir, db_path) = temp_db();
        let (app, token) = app_for(&db_path);
        let json = status_json(&app, &token).await;

        // The SPA's export links are anchors: they cannot read a response
        // before saving it, so the capability has to be advertised up front.
        assert_eq!(json["pdfExport"], cfg!(feature = "pdf"));
    }

    #[tokio::test]
    async fn status_reports_no_update_until_the_background_check_finds_one() {
        let (_dir, db_path) = temp_db();
        let (app, token) = app_for(&db_path);
        let json = status_json(&app, &token).await;

        // The check runs off the request path, so a status served before it
        // answers says nothing rather than blocking on the network.
        assert_eq!(json["updateAvailable"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn status_reports_the_version_the_update_check_found() {
        let (_dir, db_path) = temp_db();
        let token = auth::generate_token();
        let state = AppState::new(db_path, token.clone());
        // Seeded directly: the real check talks to GitHub, which a test must not.
        state.set_update_available(Some("9.9.9".into()));

        let json = status_json(&build_router(state), &token).await;

        assert_eq!(json["updateAvailable"], "9.9.9");
    }

    #[tokio::test]
    async fn status_reports_a_missing_database_as_uninitialized() {
        crate::db::set_db_password_for_tests(None);
        let dir = tempfile::tempdir().unwrap();
        let (app, token) = app_for(&dir.path().join("nigel.db"));
        let json = status_json(&app, &token).await;

        assert_eq!(json["initialized"], false);
        assert_eq!(json["encrypted"], false);
        assert_eq!(json["locked"], false);
        assert_eq!(json["companyName"], serde_json::Value::Null);
        // No database to read a profile from — business is the documented default.
        assert_eq!(json["profile"], "business");
    }

    #[tokio::test]
    async fn status_reports_an_encrypted_database_as_locked() {
        let (_dir, db_path) = temp_db();
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        crate::db::set_metadata(&conn, "company_name", "Bluepeak LLC").unwrap();
        drop(conn);
        encrypt(&db_path);

        let (app, token) = app_for(&db_path);
        let json = status_json(&app, &token).await;

        assert_eq!(json["initialized"], true);
        assert_eq!(json["encrypted"], true);
        assert_eq!(json["locked"], true);
        // Reading it would need the key we do not have yet.
        assert_eq!(json["companyName"], serde_json::Value::Null);
        // Unknown until unlocked; business is the superset the SPA can show.
        assert_eq!(json["profile"], "business");
    }

    #[tokio::test]
    async fn locked_database_refuses_data_routes_but_answers_the_gate() {
        let (_dir, db_path) = temp_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        let guarded = app
            .clone()
            .oneshot(session_get("/api/_guarded_probe", &token))
            .await
            .unwrap();
        assert_eq!(guarded.status(), StatusCode::LOCKED);
        let json = json_body(guarded).await;
        assert_eq!(json["error"]["code"], "locked");

        for uri in ["/api/ping", "/api/status"] {
            let response = app.clone().oneshot(session_get(uri, &token)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri} while locked");
        }
    }

    #[tokio::test]
    async fn a_locked_database_gates_unknown_api_paths_too() {
        let (_dir, db_path) = temp_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        // The guard wraps the whole /api router, fallback included, so a locked
        // database answers 423 before it answers 404. Nothing is leaked either
        // way, and the SPA gets the routing signal it needs.
        let response = app
            .oneshot(session_get("/api/does-not-exist", &token))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::LOCKED);
        assert_eq!(json_body(response).await["error"]["code"], "locked");
    }

    #[tokio::test]
    async fn a_locked_database_refuses_every_data_route() {
        let (_dir, db_path) = seeded_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        // Table-driven over the whole read surface: a route mounted outside the
        // guarded router would answer here instead of refusing.
        for uri in DATA_ROUTES {
            let (status, body) = get_json(&app, uri, &token).await;
            assert_eq!(status, StatusCode::LOCKED, "{uri} while locked: {body}");
            assert_eq!(body["error"]["code"], "locked", "for {uri}");
        }
    }

    #[tokio::test]
    async fn a_locked_database_refuses_every_mutation() {
        let (_dir, db_path) = seeded_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        for route in WRITE_ROUTES {
            let (status, body) = send_write(&app, route, &token).await;
            let (method, uri, _) = route;
            assert_eq!(
                status,
                StatusCode::LOCKED,
                "{method} {uri} while locked: {body}"
            );
            assert_eq!(body["error"]["code"], "locked", "for {method} {uri}");
        }
    }

    /// The session layer wraps the whole `/api` router, so this holds by
    /// construction — and it is enumerated anyway, because "by construction" is
    /// a claim about the assembly, and the assembly is what a future refactor
    /// changes.
    #[tokio::test]
    async fn every_route_without_a_session_is_unauthorized() {
        let (_dir, db_path) = seeded_db();
        let (app, _token) = app_for(&db_path);
        let wrong = "0".repeat(64);

        for uri in DATA_ROUTES.iter().chain(PREVIEW_ROUTES.iter()) {
            let (status, body) = send(&app, session_request("GET", uri, &wrong, None)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "GET {uri}: {body}");
            assert_eq!(body["error"]["code"], "unauthorized", "for {uri}");
        }

        for route in WRITE_ROUTES {
            let (status, body) = send_write(&app, route, &wrong).await;
            let (method, uri, _) = route;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{method} {uri} with no session: {body}"
            );
            assert_eq!(body["error"]["code"], "unauthorized", "for {method} {uri}");
        }
    }

    /// Every route in the inventory, in both modes, refuses a request that
    /// carries no session — login alone excepted.
    #[tokio::test]
    async fn no_route_on_the_served_router_skips_the_session_layer() {
        let (_dir, db_path, _ids) = matrix_books();
        let (shared, _state) = served_app(&db_path, Default::default());
        let (_local_dir, local_db) = seeded_db();
        let (local, _token) = app_for(&local_db);
        for app in [shared, local] {
            for case in inventory() {
                if case.access == authz::Access::PreAuth {
                    continue;
                }
                let response = app
                    .clone()
                    .oneshot(case_request(&case, Credential::None))
                    .await
                    .unwrap();
                assert_eq!(
                    guard_refusal(response).await,
                    Some("unauthorized"),
                    "{} {}",
                    case.method,
                    case.template
                );
            }
        }
    }

    #[tokio::test]
    async fn a_locked_database_refuses_every_gated_route() {
        let (_dir, db_path) = seeded_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);
        for case in inventory() {
            let nested = case.uri.strip_prefix("/api").unwrap();
            if routes::status::UNGATED_PATHS.contains(&nested) {
                continue;
            }
            let response = app
                .clone()
                .oneshot(case_request(&case, Credential::LocalCookie(&token)))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::LOCKED,
                "{} {}",
                case.method,
                case.template
            );
        }
    }

    #[tokio::test]
    async fn an_unlisted_route_is_refused_even_for_the_local_owner() {
        let (_dir, db_path) = temp_db();
        let (app, token) = app_for(&db_path);
        let response = app
            .clone()
            .oneshot(session_get("/api/_unlisted_probe", &token))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            json_body(response).await["error"]["details"]["reason"],
            "no_role_entry"
        );
        let listed = app
            .oneshot(session_get("/api/_guarded_probe", &token))
            .await
            .unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
    }

    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn the_desktop_router_has_the_role_guard_and_passes_the_local_owner_everywhere() {
        let _config = TempConfig::new();
        let (_dir, db_path, _ids) = matrix_books();
        let state = AppState::new(db_path.clone(), auth::generate_token());
        let router = build_desktop_router(
            state,
            auth::TrustedOrigins::exactly(vec!["127.0.0.1".to_string()]),
        );
        let unlisted = router
            .clone()
            .oneshot(
                get_request("/api/_unlisted_probe")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unlisted.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            json_body(unlisted).await["error"]["details"]["reason"],
            "no_role_entry"
        );
        for case in inventory() {
            let response = router
                .clone()
                .oneshot(case_request(&case, Credential::None))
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
    }

    #[tokio::test]
    async fn unlocking_opens_every_data_route() {
        // /api/settings/app reads settings.json; keep the suite off the real one.
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        let unlocked = app
            .clone()
            .oneshot(session_post("/api/unlock", &token, &unlock_body(PASSWORD)))
            .await
            .unwrap();
        assert_eq!(unlocked.status(), StatusCode::OK);

        for uri in DATA_ROUTES {
            let (status, body) = get_json(&app, uri, &token).await;
            assert_eq!(status, StatusCode::OK, "{uri} after unlock: {body}");
        }

        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn unencrypted_database_has_no_gate() {
        let (_dir, db_path) = temp_db();
        let (app, token) = app_for(&db_path);

        let response = app
            .oneshot(session_get("/api/_guarded_probe", &token))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn unlock_rejects_wrong_passwords_with_a_shrinking_budget() {
        let (_dir, db_path) = temp_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        for (attempt, remaining) in [(1, 2), (2, 1)] {
            let response = app
                .clone()
                .oneshot(session_post("/api/unlock", &token, &unlock_body("nope")))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "attempt {attempt}"
            );
            let json = json_body(response).await;
            assert_eq!(json["error"]["code"], "invalid_password");
            assert_eq!(json["error"]["details"]["attemptsRemaining"], remaining);
            assert_eq!(json["error"]["details"]["retryAfterMs"], 0);
        }

        // The third failure is the first the server holds back.
        let started = std::time::Instant::now();
        let response = app
            .clone()
            .oneshot(session_post("/api/unlock", &token, &unlock_body("nope")))
            .await
            .unwrap();
        let elapsed = started.elapsed();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let json = json_body(response).await;
        assert_eq!(json["error"]["details"]["attemptsRemaining"], 0);
        assert_eq!(json["error"]["details"]["retryAfterMs"], 1000);
        assert!(
            elapsed >= std::time::Duration::from_millis(900),
            "expected a backoff delay, took {elapsed:?}"
        );

        assert_eq!(status_json(&app, &token).await["locked"], true);
        assert!(crate::db::get_db_password().is_none());
    }

    #[tokio::test]
    async fn unlock_with_the_right_password_opens_the_data_routes() {
        let (_dir, db_path) = temp_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        let response = app
            .clone()
            .oneshot(session_post("/api/unlock", &token, &unlock_body(PASSWORD)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["locked"], false);

        let json = status_json(&app, &token).await;
        assert_eq!(json["encrypted"], true);
        assert_eq!(json["locked"], false);

        let guarded = app
            .clone()
            .oneshot(session_get("/api/_guarded_probe", &token))
            .await
            .unwrap();
        assert_eq!(guarded.status(), StatusCode::OK);

        // Unlocking twice is not an error.
        let again = app
            .oneshot(session_post("/api/unlock", &token, &unlock_body(PASSWORD)))
            .await
            .unwrap();
        assert_eq!(again.status(), StatusCode::OK);

        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn a_successful_unlock_restores_the_attempt_budget() {
        let (_dir, db_path) = temp_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        for _ in 0..2 {
            let response = app
                .clone()
                .oneshot(session_post("/api/unlock", &token, &unlock_body("nope")))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }

        let ok = app
            .clone()
            .oneshot(session_post("/api/unlock", &token, &unlock_body(PASSWORD)))
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);

        // Simulate a fresh lock so the counter is observable again.
        crate::db::set_db_password_for_tests(None);
        let response = app
            .oneshot(session_post("/api/unlock", &token, &unlock_body("nope")))
            .await
            .unwrap();
        let json = json_body(response).await;
        assert_eq!(json["error"]["details"]["attemptsRemaining"], 2);
    }

    #[tokio::test]
    async fn unlock_on_an_unencrypted_database_is_a_bad_request() {
        let (_dir, db_path) = temp_db();
        let (app, token) = app_for(&db_path);

        let response = app
            .oneshot(session_post("/api/unlock", &token, &unlock_body(PASSWORD)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let json = json_body(response).await;
        assert_eq!(json["error"]["code"], "bad_request");
        assert!(crate::db::get_db_password().is_none());
    }

    #[tokio::test]
    async fn unlock_with_a_malformed_body_is_a_bad_request_that_echoes_nothing() {
        let (_dir, db_path) = temp_db();
        encrypt(&db_path);
        let (app, token) = app_for(&db_path);

        let response = app
            .oneshot(session_post(
                "/api/unlock",
                &token,
                r#"{"passphrase": "hunter2"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let json = json_body(response).await;
        assert_eq!(json["error"]["code"], "bad_request");
        assert!(
            !json["error"]["message"]
                .as_str()
                .unwrap()
                .contains("hunter2"),
            "body echoed back: {json}"
        );
    }

    #[tokio::test]
    async fn unlock_runs_the_migrations_serve_had_to_defer() {
        // A 0.1.x-era database: the base schema, no csv_profiles table, and a
        // version stamp from before the migrations that add one.
        crate::db::set_db_password_for_tests(None);
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("nigel.db");
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        conn.execute_batch(crate::db::SCHEMA).unwrap();
        crate::db::set_metadata(&conn, "schema_version", "1").unwrap();
        drop(conn);
        encrypt(&db_path);

        let conn = crate::db::open_connection(&db_path, Some(PASSWORD)).unwrap();
        assert_eq!(crate::migrations::get_schema_version(&conn).unwrap(), 1);
        drop(conn);

        let (app, token) = app_for(&db_path);
        let response = app
            .oneshot(session_post("/api/unlock", &token, &unlock_body(PASSWORD)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let conn = crate::db::open_connection(&db_path, Some(PASSWORD)).unwrap();
        assert_eq!(
            crate::migrations::get_schema_version(&conn).unwrap(),
            crate::migrations::LATEST_VERSION
        );

        crate::db::set_db_password_for_tests(None);
    }

    #[tokio::test]
    async fn graceful_shutdown_ends_the_server() {
        let state = AppState::new(
            PathBuf::from("/nonexistent/nigel.db"),
            auth::generate_token(),
        );
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .expect("bind ephemeral port");
        assert_ne!(listener.local_addr().unwrap().port(), 0);

        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_with_shutdown(listener, state, async move {
            let _ = rx.await;
        }));

        tx.send(()).expect("signal shutdown");
        let joined = tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .expect("server did not shut down within 5s")
            .expect("server task panicked");
        assert!(joined.is_ok());
    }

    // -- static assets ------------------------------------------------------

    #[tokio::test]
    async fn the_shell_is_never_stored() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(get_request("/").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    /// A client-side route is the shell, and the shell is not cacheable —
    /// otherwise a browser holding it across an upgrade asks for bundles this
    /// build does not have.
    #[tokio::test]
    async fn an_unknown_path_falls_back_to_the_uncached_shell() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(get_request("/reports").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert!(content_type(&response).starts_with("text/html"));
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn a_missing_bundle_is_a_404_rather_than_the_shell() {
        let (app, _token) = test_app();
        let response = app
            .oneshot(
                get_request("/assets/index-fromanoldbuild.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(!content_type(&response).starts_with("text/html"));
    }

    #[tokio::test]
    async fn status_reports_local_mode() {
        let (_dir, db_path) = temp_db();
        let (app, token) = app_for(&db_path);
        let response = app
            .oneshot(session_get("/api/status", &token))
            .await
            .unwrap();
        assert_eq!(json_body(response).await["mode"], "local");
    }

    // -- desktop router ------------------------------------------------------

    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn the_desktop_router_runs_as_the_local_owner_even_over_books_with_users() {
        let (_dir, db_path) = temp_db();
        add_ready_user(&db_path, "pat@example.com", crate::identity::Role::Admin);
        let state = AppState::new(db_path.clone(), auth::generate_token());
        let router = build_desktop_router(
            state,
            auth::TrustedOrigins::exactly(vec!["localhost".to_string()]),
        );
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/status")
                    .header(header::HOST, "localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["mode"], "local");
    }

    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn the_desktop_router_answers_an_api_route_without_a_session() {
        let (_dir, db_path) = temp_db();
        let state = AppState::new(db_path, auth::generate_token());
        let router = build_desktop_router(
            state,
            auth::TrustedOrigins::exactly(vec!["nigel.localhost".to_string()]),
        );

        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/accounts")
                    .header("host", "nigel.localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    /// The desktop router trusts exactly the hosts it was constructed with —
    /// it is not loopback's trust plus whatever it was given. A request
    /// addressed to the interface `build_router` answers must still be
    /// refused here.
    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn the_desktop_router_refuses_a_host_it_was_not_given() {
        let (_dir, db_path) = temp_db();
        let state = AppState::new(db_path, auth::generate_token());
        let router = build_desktop_router(
            state,
            auth::TrustedOrigins::exactly(vec!["nigel.localhost".to_string()]),
        );

        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/accounts")
                    .header("host", "127.0.0.1:5731")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn the_desktop_host_guard_refuses_two_origin_headers() {
        let (_dir, db_path) = temp_db();
        let state = AppState::new(db_path, auth::generate_token());
        let router = build_desktop_router(
            state,
            auth::TrustedOrigins::exactly(vec![])
                .and_origins(vec!["nigel://localhost".to_string()]),
        );
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .header("host", "localhost")
                    .header("origin", "nigel://localhost")
                    .header("origin", "nigel://localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[cfg(feature = "desktop")]
    #[tokio::test]
    async fn the_desktop_router_refuses_two_host_headers() {
        let (_dir, db_path) = temp_db();
        let state = AppState::new(db_path, auth::generate_token());
        let router = build_desktop_router(
            state,
            auth::TrustedOrigins::exactly(vec!["nigel.localhost".to_string()]),
        );

        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/accounts")
                    .header("host", "nigel.localhost")
                    .header("host", "books.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn the_served_router_still_refuses_the_same_request() {
        let (_dir, db_path) = temp_db();
        let state = AppState::new(db_path, auth::generate_token());
        let router = build_router(state);

        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/accounts")
                    .header("host", "127.0.0.1:5731")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn every_response_carries_the_blanket_headers() {
        let (app, token) = test_app();

        // One of each: the shell, an authorized API answer, and a refusal.
        for request in [
            get_request("/").body(Body::empty()).unwrap(),
            session_get("/api/ping", &token),
            get_request("/api/ping").body(Body::empty()).unwrap(),
        ] {
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(
                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                "nosniff"
            );
            assert_eq!(response.headers()[header::X_FRAME_OPTIONS], "DENY");
        }
    }

    /// The blanket headers are defaults a handler may override, and the invoice
    /// preview is the one route that does: `DENY` would blank the `<iframe>` the
    /// SPA renders it in, same-origin or not.
    #[tokio::test]
    async fn the_preview_route_frames_same_origin_and_keeps_nosniff() {
        let _config = TempConfig::new();
        let (_dir, db_path) = seeded_db();
        let (app, token) = app_for(&db_path);

        let response = get_response(&app, "/api/invoices/1248/preview", &token).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::X_FRAME_OPTIONS], "SAMEORIGIN");
        // The middleware's other default still applies — it was never overridden.
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );

        // Its sibling and its own error responses keep the blanket default.
        let pdf = get_response(&app, "/api/invoices/1248/preview.pdf", &token).await;
        assert_eq!(pdf.headers()[header::X_FRAME_OPTIONS], "DENY");

        let missing = get_response(&app, "/api/invoices/9999/preview", &token).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert_eq!(missing.headers()[header::X_FRAME_OPTIONS], "DENY");
    }
}
