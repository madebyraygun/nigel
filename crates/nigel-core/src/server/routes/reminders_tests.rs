use axum::body::Body;
use axum::http::{header, StatusCode};
use serde_json::json;

use crate::identity::sessions::SessionKind;
use crate::identity::Role;
use crate::server::testutil::*;

#[tokio::test]
async fn with_nothing_saved_the_books_run_on_the_default_and_reminders_are_off() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);

    let body = ok_json(&app, "/api/settings/reminders?due=2027-01-15", &token).await;

    assert_eq!(body["enabled"], false, "{body}");
    assert_eq!(body["source"], "default");
    assert_eq!(
        body["cadence"],
        json!({"before": [3], "after": [7], "every": 7, "stopAfterDays": null})
    );
    assert_eq!(body["defaultCadence"], body["cadence"]);
    assert_eq!(
        body["summary"],
        "3 days before, 7 days after, then every week until paid"
    );
    assert_eq!(body["sample"]["due"], "2027-01-15");
    assert_eq!(
        body["sample"]["dates"],
        json!([
            {"offsetDays": -3, "date": "2027-01-12"},
            {"offsetDays": 7, "date": "2027-01-22"},
            {"offsetDays": 14, "date": "2027-01-29"},
            {"offsetDays": 21, "date": "2027-02-05"},
            {"offsetDays": 28, "date": "2027-02-12"},
        ])
    );
    assert_eq!(body["sample"]["then"], "every week until paid");
    assert!(body.get("warning").is_none(), "{body}");
}

#[tokio::test]
async fn a_bad_sample_date_is_a_bad_request() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);
    let (status, body) = get_json(&app, "/api/settings/reminders?due=15/01/2027", &token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn a_saved_cadence_round_trips_and_is_read_back_from_the_books() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);

    let (status, saved) = put_json(
        &app,
        "/api/settings/reminders/cadence",
        &token,
        &json!({"before": [7, 3], "after": [10], "every": 14, "stopAfterDays": 60}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["source"], "books");
    assert_eq!(
        saved["cadence"],
        json!({"before": [3, 7], "after": [10], "every": 14, "stopAfterDays": 60})
    );
    assert_eq!(
        saved["summary"],
        "7 and 3 days before, 10 days after, then every 2 weeks until 60 days overdue"
    );
    let read = ok_json(&app, "/api/settings/reminders", &token).await;
    assert_eq!(read["cadence"], saved["cadence"]);
    let conn = crate::db::open_connection(&db_path, None).unwrap();
    assert_eq!(
        crate::db::read_metadata(&conn, "reminder_cadence_since").unwrap(),
        None,
        "books that never sent a reminder pass nothing over"
    );
    assert!(crate::db::read_metadata(&conn, "reminder_cadence_adopted")
        .unwrap()
        .is_some());
    assert_eq!(
        crate::db::read_metadata(&conn, "reminder_cadence_applied").unwrap(),
        None,
        "a save is not a run: the next run records what it runs under"
    );
}

#[tokio::test]
async fn a_refused_cadence_says_why_and_stores_nothing() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);

    for (body, says) in [
        (json!({"before": [0]}), "from 1 to 365"),
        (json!({"after": [-1]}), "from 0 to 365"),
        (
            json!({"after": [7], "every": 30, "stopAfterDays": 10}),
            "allows none",
        ),
        (json!({"after": [7, 7]}), "listed twice"),
        (json!({"after": [7], "every": 0}), "repeat every"),
        (
            json!({"after": [7], "stopAfterDays": 30}),
            "applies to repeating",
        ),
        (json!({}), "at least one"),
    ] {
        let (status, json) = put_json(&app, "/api/settings/reminders/cadence", &token, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {json}");
        let message = json["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{body}: {message}");
    }
    let (status, _) = put_json(
        &app,
        "/api/settings/reminders/cadence",
        &token,
        &json!({"after": [7], "often": 3}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an unknown field is refused"
    );
    let read = ok_json(&app, "/api/settings/reminders", &token).await;
    assert_eq!(read["source"], "default", "{read}");
}

#[tokio::test]
async fn a_preview_reads_a_draft_without_saving_it() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);

    let (status, body) = post_json(
        &app,
        "/api/settings/reminders/preview",
        &token,
        &json!({"cadence": {"after": [1, 7], "every": 7, "stopAfterDays": 21}, "due": "2027-03-01"}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["summary"],
        "1 and 7 days after, then every week until 21 days overdue"
    );
    assert_eq!(
        body["sample"]["dates"],
        json!([
            {"offsetDays": 1, "date": "2027-03-02"},
            {"offsetDays": 7, "date": "2027-03-08"},
            {"offsetDays": 14, "date": "2027-03-15"},
            {"offsetDays": 21, "date": "2027-03-22"},
        ])
    );
    assert!(body["sample"]["then"].is_null(), "the stop ends it: {body}");

    let (status, _) = post_json(
        &app,
        "/api/settings/reminders/preview",
        &token,
        &json!({"cadence": {"before": [400]}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let read = ok_json(&app, "/api/settings/reminders", &token).await;
    assert_eq!(read["source"], "default");
}

#[tokio::test]
async fn the_first_run_preview_lists_what_would_go_and_records_nothing() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);

    let body = ok_json(&app, "/api/settings/reminders/first-run", &token).await;

    assert_eq!(body["enabled"], false, "{body}");
    assert_eq!(
        body["summary"],
        "3 days before, 7 days after, then every week until paid"
    );
    let numbers: Vec<i64> = body["reminders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["number"].as_i64().unwrap())
        .collect();
    assert!(numbers.contains(&1251), "{body}");
    let conn = crate::db::open_connection(&db_path, None).unwrap();
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM invoice_reminders", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    assert!(!crate::invoicing::reminders::reminders_switched_on(&conn).unwrap());
}

#[tokio::test]
async fn the_switch_settles_on_the_state_asked_for() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);
    let uri = "/api/settings/reminders/enabled";

    for enabled in [true, true, false, false, true] {
        let (status, body) = put_json(&app, uri, &token, &json!({ "enabled": enabled })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["enabled"], enabled);
    }
    let detail = ok_json(&app, "/api/invoices/1251", &token).await;
    assert_eq!(detail["reminders"]["globalEnabled"], true, "{detail}");
    let (status, _) = put_json(&app, uri, &token, &json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_empty_cadence_from_settings_cannot_be_turned_on() {
    let _config = TempConfig::new();
    crate::settings::save_settings(&crate::settings::Settings {
        reminder_offsets: Some(Vec::new()),
        ..crate::settings::Settings::default()
    })
    .unwrap();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);

    let read = ok_json(&app, "/api/settings/reminders", &token).await;
    assert_eq!(read["source"], "settings", "{read}");
    assert_eq!(read["summary"], "no reminders");
    let (status, body) = put_json(
        &app,
        "/api/settings/reminders/enabled",
        &token,
        &json!({ "enabled": true }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("nothing to send"));
}

#[tokio::test]
async fn offsets_someone_set_in_settings_are_the_cadence_until_one_is_saved() {
    let _config = TempConfig::new();
    crate::settings::save_settings(&crate::settings::Settings {
        reminder_offsets: Some(vec![-5, 10]),
        ..crate::settings::Settings::default()
    })
    .unwrap();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);

    let read = ok_json(&app, "/api/settings/reminders", &token).await;
    assert_eq!(read["source"], "settings", "{read}");
    assert_eq!(
        read["cadence"],
        json!({"before": [5], "after": [10], "every": null, "stopAfterDays": null})
    );
    let (status, _) = put_json(
        &app,
        "/api/settings/reminders/cadence",
        &token,
        &json!({"before": [3], "after": [7], "every": 7}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let read = ok_json(&app, "/api/settings/reminders", &token).await;
    assert_eq!(read["source"], "books", "{read}");
}

/// Anyone may read the cadence and the first-run preview; only an admin may
/// change the cadence, preview a draft or flip the switch.
#[tokio::test]
async fn only_an_admin_changes_reminders() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    add_ready_user(&db_path, "pat@example.com", Role::Admin);
    let viewer = add_ready_user(&db_path, "sam@example.com", Role::ReadOnly);
    let keeper = add_ready_user(&db_path, "rae@example.com", Role::Bookkeeper);
    let token_for = |id| session_for(&db_path, id, SessionKind::Bearer, crate::clock::now_utc());
    let (viewer, keeper) = (token_for(viewer.id), token_for(keeper.id));
    let (app, _state) = served_app(&db_path, public_config());
    let call = |method: &str, uri: &str, body: &str, token: &str| {
        public_request(method, uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };

    for token in [&viewer, &keeper] {
        for uri in [
            "/api/settings/reminders",
            "/api/settings/reminders/first-run",
        ] {
            let (status, json) = send(&app, call("GET", uri, "", token)).await;
            assert_eq!(status, StatusCode::OK, "GET {uri}: {json}");
        }
        for (method, uri, body) in [
            ("PUT", "/api/settings/reminders/cadence", r#"{"after":[7]}"#),
            (
                "POST",
                "/api/settings/reminders/preview",
                r#"{"cadence":{"after":[7]}}"#,
            ),
            (
                "PUT",
                "/api/settings/reminders/enabled",
                r#"{"enabled":true}"#,
            ),
        ] {
            let (status, json) = send(&app, call(method, uri, body, token)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {json}");
            assert_eq!(json["error"]["details"]["reason"], "role", "{uri}");
            assert_eq!(json["error"]["details"]["required"], "admin", "{uri}");
        }
    }
    let conn = crate::db::open_connection(&db_path, None).unwrap();
    assert_eq!(
        crate::invoicing::cadence::saved_cadence(&conn).unwrap(),
        None
    );
    assert!(!crate::invoicing::reminders::reminders_switched_on(&conn).unwrap());
}

#[tokio::test]
async fn an_unreadable_saved_cadence_is_shown_with_a_warning_and_a_save_replaces_it() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    let (app, token) = app_for(&db_path);
    {
        let conn = crate::db::open_connection(&db_path, None).unwrap();
        crate::db::set_metadata(&conn, "reminder_cadence", "{not json").unwrap();
    }

    let read = ok_json(&app, "/api/settings/reminders", &token).await;
    assert_eq!(read["source"], "default", "{read}");
    assert!(
        read["warning"]
            .as_str()
            .unwrap()
            .contains("save one to replace it"),
        "{read}"
    );

    let (status, saved) = put_json(
        &app,
        "/api/settings/reminders/cadence",
        &token,
        &json!({"before": [3], "after": [7], "every": 7}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["source"], "books");
    assert!(saved.get("warning").is_none(), "{saved}");
}

/// Invoice 1251, sent from Nigel, given reminder history and a due date long
/// past its former +30, so adoption marks it.
fn long_past_its_cadence(db_path: &std::path::Path) {
    let conn = crate::db::open_connection(db_path, None).unwrap();
    conn.execute(
        "UPDATE invoices SET due_date = '2025-01-01' WHERE number = 1251",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
         SELECT id, 30, '2025-01-31', 'sent' FROM invoices WHERE number = 1251",
        [],
    )
    .unwrap();
}

#[tokio::test]
async fn the_save_that_adopts_lists_what_it_marked_finished() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    long_past_its_cadence(&db_path);
    let (app, token) = app_for(&db_path);
    let uri = "/api/settings/reminders/cadence";
    let cadence = json!({"before": [3], "after": [7], "every": 7});

    let (status, saved) = put_json(&app, uri, &token, &cadence).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["finished"][0]["number"], 1251, "{saved}");
    assert!(saved["finished"][0]["clientName"].is_string());

    let (_, again) = put_json(&app, uri, &token, &cadence).await;
    assert!(again.get("finished").is_none(), "{again}");
}

#[tokio::test]
async fn adoption_is_refused_while_settings_json_cannot_be_read() {
    let _config = TempConfig::new();
    let (_dir, db_path) = seeded_db();
    long_past_its_cadence(&db_path);
    let (app, token) = app_for(&db_path);
    std::fs::create_dir_all(crate::settings::config_dir()).unwrap();
    std::fs::write(
        crate::settings::config_dir().join("settings.json"),
        "{ not json",
    )
    .unwrap();

    for (uri, body) in [
        (
            "/api/settings/reminders/cadence",
            json!({"before": [3], "after": [7], "every": 7}),
        ),
        ("/api/settings/reminders/enabled", json!({"enabled": true})),
    ] {
        let (status, refused) = put_json(&app, uri, &token, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {refused}");
        assert!(
            refused.to_string().contains("fix settings.json first"),
            "{refused}"
        );
    }
    let conn = crate::db::open_connection(&db_path, None).unwrap();
    assert!(!crate::invoicing::cadence::adopted(&conn).unwrap());
    assert!(crate::invoicing::cadence::finished_marks(&conn)
        .unwrap()
        .is_empty());
}
