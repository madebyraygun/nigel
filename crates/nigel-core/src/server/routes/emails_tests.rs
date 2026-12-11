use super::*;
use crate::server::testutil::*;
use axum::http::StatusCode;
use serde_json::json;

fn fixture() -> (TempConfig, tempfile::TempDir, std::path::PathBuf) {
    let config = TempConfig::new();
    let (dir, db_path) = seeded_db();
    (config, dir, db_path)
}

#[tokio::test]
async fn the_list_starts_at_the_defaults_and_a_save_round_trips_then_resets() {
    let (_config, _dir, db_path) = fixture();
    let (app, token) = app_for(&db_path);

    let body = ok_json(&app, "/api/settings/emails", &token).await;
    let emails = body["emails"].as_array().unwrap();
    assert_eq!(emails.len(), EmailKind::ALL.len());
    for email in emails {
        assert_eq!(email["edited"], false, "{email}");
        assert_eq!(email["subject"], email["defaultSubject"]);
        assert_eq!(email["body"], email["defaultBody"]);
    }
    let reminder = emails.iter().find(|e| e["key"] == "reminder").unwrap();
    let pay = reminder["placeholders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "payLink")
        .unwrap();
    assert_eq!(pay["required"], true);

    let draft = json!({
        "subject": "  Invoice ${invoiceNumber} is ${dueStatus}  ",
        "body": "Hi ${firstName},\n\nPay: ${payLink}\n\n${signOff}",
    });
    let (status, saved) = put_json(&app, "/api/settings/emails/reminder", &token, &draft).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["edited"], true);
    assert_eq!(saved["subject"], "Invoice ${invoiceNumber} is ${dueStatus}");

    let body = ok_json(&app, "/api/settings/emails", &token).await;
    let reminder = body["emails"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == "reminder")
        .unwrap()
        .clone();
    assert_eq!(reminder["edited"], true);
    assert_eq!(
        reminder["body"],
        "Hi ${firstName},\n\nPay: ${payLink}\n\n${signOff}"
    );

    let (status, reset) = delete_json(&app, "/api/settings/emails/reminder", &token).await;
    assert_eq!(status, StatusCode::OK, "{reset}");
    assert_eq!(reset["edited"], false);
    assert_eq!(reset["body"], EmailKind::Reminder.default_body());
}

#[tokio::test]
async fn a_template_without_its_link_or_with_a_typo_is_a_422_that_saves_nothing() {
    let (_config, _dir, db_path) = fixture();
    let (app, token) = app_for(&db_path);

    let (status, body) = put_json(
        &app,
        "/api/settings/emails/document-signer",
        &token,
        &json!({ "subject": "Sign ${documentTitle}", "body": "Please sign." }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["details"]["field"], "body");
    assert_eq!(body["error"]["details"]["required"], "signingLink");

    let (status, body) = put_json(
        &app,
        "/api/settings/emails/invoice",
        &token,
        &json!({ "subject": "Invoice\n${invoiceNumber}", "body": "${payLink}" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["details"]["field"], "subject");
    assert_eq!(body["error"]["details"]["lineBreak"], true);

    let (status, body) = post_json(
        &app,
        "/api/settings/emails/invoice/preview",
        &token,
        &json!({ "subject": "Hi ${frstName}", "body": "${payLink}" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["details"]["placeholder"], "frstName");

    let body = ok_json(&app, "/api/settings/emails", &token).await;
    assert!(body["emails"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["edited"] == false));

    let (status, _) = put_json(
        &app,
        "/api/settings/emails/nope",
        &token,
        &json!({ "subject": "x", "body": "y" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_preview_fills_the_draft_from_a_sample_and_writes_nothing() {
    let (_config, _dir, db_path) = fixture();
    let (app, token) = app_for(&db_path);

    let (status, body) = post_json(
        &app,
        "/api/settings/emails/invoice/preview",
        &token,
        &json!({
            "subject": "Bill ${invoiceNumber} for ${clientName}",
            "body": "Hi ${firstName}, ${amountDue} is due ${dueDate}.\n\nPay: ${payLink}",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let email = &body["emails"][0];
    assert_eq!(email["subject"], "Bill 1001 for Cedar Systems");
    assert_eq!(
        email["body"],
        "Hi Pat, $1,350.00 is due 2026-12-02.\n\nPay: [link created when sent]"
    );
    assert_eq!(email["to"], "Pat Example <pat@cedar.example>");
    assert_eq!(body["linkPlaceholders"][0], "[link created when sent]");

    // The default draft previews the built-in email.
    let kind = EmailKind::Signed;
    let (status, body) = post_json(
        &app,
        "/api/settings/emails/signed/preview",
        &token,
        &json!({ "subject": kind.default_subject(), "body": kind.default_body() }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["emails"][0]["body"]
        .as_str()
        .unwrap()
        .starts_with("Hello Pat Example,\n\nThis document is now fully signed;"));

    let body = ok_json(&app, "/api/settings/emails", &token).await;
    assert!(body["emails"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["edited"] == false));
}

#[tokio::test]
async fn a_test_takes_no_recipient_and_without_mail_set_up_is_refused_as_such() {
    let (_config, _dir, db_path) = fixture();
    crate::settings::save_settings(&crate::settings::Settings {
        notify_email: Some("owner@initech.example".into()),
        ..crate::settings::load_settings()
    })
    .unwrap();
    let (app, token) = app_for(&db_path);
    let kind = EmailKind::Invoice;

    let (status, body) = post_json(
        &app,
        "/api/settings/emails/invoice/test",
        &token,
        &json!({
            "subject": kind.default_subject(),
            "body": kind.default_body(),
            "to": "client@cedar.example",
        }),
    )
    .await;
    assert!(status.is_client_error(), "{status} {body}");
    assert_ne!(status, StatusCode::OK);

    let (status, body) = post_json(
        &app,
        "/api/settings/emails/invoice/test",
        &token,
        &json!({ "subject": kind.default_subject(), "body": kind.default_body() }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["error"]["details"]["reason"], "mail_not_configured",
        "{body}"
    );
}

#[tokio::test]
async fn a_test_with_no_address_of_yours_is_refused_as_such() {
    let (_config, _dir, db_path) = fixture();
    let (app, token) = app_for(&db_path);
    let kind = EmailKind::Invoice;
    let (status, body) = post_json(
        &app,
        "/api/settings/emails/invoice/test",
        &token,
        &json!({ "subject": kind.default_subject(), "body": kind.default_body() }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["details"]["reason"], "no_operator_address");
}

#[tokio::test]
async fn one_broken_saved_template_is_listed_with_its_problem_and_the_rest_load() {
    let (_config, _dir, db_path) = fixture();
    {
        let conn = crate::db::get_connection(&db_path).unwrap();
        crate::db::set_metadata(
            &conn,
            &EmailKind::Reminder.metadata_key(Part::Body),
            "Please pay.",
        )
        .unwrap();
    }
    let (app, token) = app_for(&db_path);
    let body = ok_json(&app, "/api/settings/emails", &token).await;
    let emails = body["emails"].as_array().unwrap();
    assert_eq!(emails.len(), EmailKind::ALL.len());
    let reminder = emails.iter().find(|e| e["key"] == "reminder").unwrap();
    assert_eq!(reminder["body"], "Please pay.");
    assert!(
        reminder["problem"].as_str().unwrap().contains("${payLink}"),
        "{reminder}"
    );
    assert!(emails
        .iter()
        .filter(|e| e["key"] != "reminder")
        .all(|e| e.get("problem").is_none()));

    let (status, reset) = delete_json(&app, "/api/settings/emails/reminder", &token).await;
    assert_eq!(status, StatusCode::OK, "{reset}");
    assert!(reset.get("problem").is_none());
    let (status, saved) = put_json(
        &app,
        "/api/settings/emails/reminder",
        &token,
        &json!({ "subject": "Reminder", "body": "Please pay: ${payLink}" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
}

#[tokio::test]
async fn a_subject_with_a_control_character_is_refused_on_its_field() {
    let (_config, _dir, db_path) = fixture();
    let (app, token) = app_for(&db_path);
    let (status, body) = put_json(
        &app,
        "/api/settings/emails/invoice",
        &token,
        &json!({ "subject": "Invoice\t${invoiceNumber}", "body": EmailKind::Invoice.default_body() }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["details"]["field"], "subject");
    assert_eq!(body["error"]["details"]["controlCharacter"], true);
}

fn user(email: &str) -> Principal {
    Principal::User(crate::server::principal::SessionUser {
        id: 1,
        uid: "0".repeat(32),
        email: email.into(),
        role: crate::identity::Role::Admin,
        session_id: 1,
        kind: crate::identity::sessions::SessionKind::Cookie,
        must_change_password: false,
    })
}

#[test]
fn a_test_goes_to_the_signed_in_user_or_the_owner_notice_address_only() {
    assert_eq!(
        operator_address(
            &user("owner@initech.example"),
            Some("other@initech.example")
        )
        .unwrap(),
        "owner@initech.example",
        "a user's own address, never the notice address"
    );
    assert_eq!(
        operator_address(&Principal::LocalOwner, Some(" ops@initech.example ")).unwrap(),
        "ops@initech.example"
    );
    assert!(operator_address(&Principal::LocalOwner, None).is_err());
    assert!(operator_address(&Principal::LocalOwner, Some("  ")).is_err());
}
