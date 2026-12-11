//! CCs on a signing: who is emailed what and when, the read-only page, and
//! the token that page carries never acting as a respondent's.
use std::path::Path;

use rusqlite::Connection;

use super::execute::complete_execution;
use super::lifecycle::{
    notify_ccs_of_closing, republish_after_change, revise_with_republish, withdraw_with_teardown,
};
use super::model::{DocumentStatus, NewRecipient, RecipientRole};
use super::record::{
    record_countersign, record_decline, record_manual_accept, record_manual_change_request, MAX_CCS,
};
use super::render::CcClosing;
use super::send::{
    preview_document_email, send_document, send_document_traced, with_carried_ccs,
    DocumentSendStep, SendContext,
};
use super::store::{
    carried_over_ccs, cc_recipients, get_document, latest_version, recipients, versions,
};
use super::sync::sync_documents;
use super::testing::{
    fixture_pdf, pat, sam, seed_client, seed_document, test_conn, FakeDocumentPublisher,
    FakeMailer, FakeResponseSource,
};
use super::wire::{DocumentResponse, ResponseAction};
use crate::invoicing::gateway::Unavailable;
use crate::invoicing::greeting::PREVIEW_LINK_PLACEHOLDER;

fn alex() -> NewRecipient {
    NewRecipient::new(RecipientRole::Cc, "Alex Example", "alex@cedar.test")
}

fn ctx(dir: &Path) -> SendContext<'_> {
    SendContext {
        data_dir: dir,
        company: "Initech",
        response_url: Some("https://docs.example.test/d/respond"),
        today: "2026-10-05",
        greeting: Some("Hi {{FULL_NAME}}, here it is."),
        expected_checksum: None,
    }
}

struct Sent {
    id: i64,
    publisher: FakeDocumentPublisher,
    source: FakeResponseSource,
    mailer: FakeMailer,
}

/// "Website rebuild" for Cedar Systems, sent to Pat (signer), Sam
/// (collaborator) and Alex (CC).
fn sent_with_cc(conn: &Connection, dir: &Path) -> Sent {
    let id = seed_document(
        conn,
        dir,
        seed_client(conn, "Cedar Systems"),
        "Website rebuild",
    );
    let sent = Sent {
        id,
        publisher: FakeDocumentPublisher::default(),
        source: FakeResponseSource::default(),
        mailer: FakeMailer::default(),
    };
    send_document(
        conn,
        id,
        &[alex(), pat(), sam()],
        &ctx(dir),
        &sent.publisher,
        &sent.mailer,
        &sent.source,
    )
    .unwrap();
    sent
}

fn token_of(conn: &Connection, id: i64, role: RecipientRole) -> String {
    let version = latest_version(conn, id).unwrap();
    recipients(conn, version.id)
        .unwrap()
        .into_iter()
        .chain(cc_recipients(conn, version.id).unwrap())
        .find(|r| r.role == role)
        .unwrap()
        .token
}

#[test]
fn a_send_emails_each_cc_after_the_signer_with_a_read_only_link() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    let doc = get_document(&conn, s.id).unwrap();
    let mail = s.mailer.sent.borrow();
    let to: Vec<&str> = mail.iter().map(|m| m.to.as_str()).collect();
    assert_eq!(
        to,
        [
            "Pat Example <pat@cedar.test>",
            "Sam Example <sam@cedar.test>",
            "Alex Example <alex@cedar.test>"
        ],
        "the CC is told after the signer has the document"
    );
    let cc_mail = &mail[2];
    assert_eq!(
        cc_mail.subject,
        "Sent for signature: Website rebuild for Initech"
    );
    assert!(
        cc_mail.text.starts_with("Hello Alex Example,"),
        "{}",
        cc_mail.text
    );
    assert!(cc_mail.text.contains("sent to Pat Example for signature"));
    assert!(cc_mail.text.contains("There is nothing for you to sign"));
    let cc_token = token_of(&conn, s.id, RecipientRole::Cc);
    assert!(cc_mail
        .text
        .contains(&format!("/d/{}/{cc_token}/", doc.token)));
    assert_eq!(cc_mail.attachments.len(), 1, "the PDF, as everyone gets");

    for m in &mail[..2] {
        assert!(
            m.text.contains("Cc: Alex Example <alex@cedar.test>"),
            "{} is told who is copied",
            m.to
        );
    }
    let signer_page = s
        .publisher
        .page(&doc.token, &token_of(&conn, s.id, RecipientRole::Signer))
        .unwrap();
    assert!(signer_page.contains("<tr><th>Cc</th><td>Alex Example</td></tr>"));
}

#[test]
fn the_cc_page_has_no_form_and_names_no_other_link() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    let doc = get_document(&conn, s.id).unwrap();
    let signer = token_of(&conn, s.id, RecipientRole::Signer);
    let collaborator = token_of(&conn, s.id, RecipientRole::Collaborator);
    let cc = token_of(&conn, s.id, RecipientRole::Cc);
    assert!(cc != signer && cc != collaborator);
    let page = s.publisher.page(&doc.token, &cc).unwrap();
    for absent in [
        "<form",
        "data-endpoint",
        "data-actions",
        "respond-accept",
        "respond-changes",
        "Request changes",
        "Decline",
        "<script",
        signer.as_str(),
        collaborator.as_str(),
    ] {
        assert!(!page.contains(absent), "the CC page carries {absent}");
    }
    assert!(page.contains("<tr><th>Copy for</th><td>Alex Example</td></tr>"));
    assert!(page.contains("<tr><th>Signer</th><td>Pat Example</td></tr>"));
    assert!(page.contains("Pat Example has been asked to sign it"));
}

#[test]
fn a_cc_token_is_never_in_the_manifest_and_sync_ignores_a_response_left_under_it() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    let doc = get_document(&conn, s.id).unwrap();
    let version = latest_version(&conn, s.id).unwrap();
    let cc = token_of(&conn, s.id, RecipientRole::Cc);
    let manifest = s.source.last_manifest(&doc.token).unwrap();
    assert!(manifest.recipients.iter().all(|r| r.token != cc));
    assert_eq!(manifest.recipients.len(), 2);

    // A response stored at the edge under the CC's token, as if the Worker
    // had taken one: an acceptance, then a change request, each tried alone.
    for action in [ResponseAction::Accept, ResponseAction::RequestChanges] {
        let source = FakeResponseSource::default();
        source.put_response(
            &doc.token,
            version.number,
            &cc,
            DocumentResponse {
                action,
                version: version.number,
                checksum: version.checksum.clone(),
                recipient_token: cc.clone(),
                typed_name: Some("Pat Example".into()),
                title: None,
                consent: Some(true),
                note: Some("Change the dates".into()),
                received_at: "2026-10-06T17:04:11Z".into(),
                ip: Some("203.0.113.7".into()),
                user_agent: Some("UA".into()),
            },
        );
        let report = sync_documents(&conn, "Initech", &source, Some(&s.publisher), None).unwrap();
        assert_eq!(report.recorded, 0, "{action:?}");
        assert_eq!(
            get_document(&conn, s.id).unwrap().status,
            DocumentStatus::Sent
        );
    }
}

#[test]
fn a_mail_failure_on_a_cc_leaves_the_send_standing_with_a_warning() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let mailer = FakeMailer {
        fail_on_call: Some(2),
        ..FakeMailer::default()
    };
    let publisher = FakeDocumentPublisher::default();
    let outcome = send_document_traced(
        &conn,
        id,
        &[pat(), sam(), alex()],
        &ctx(dir.path()),
        &publisher,
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap();
    let version = latest_version(&conn, id).unwrap();
    assert!(version.sent_at.is_some(), "the signer's send stands");
    assert_eq!(recipients(&conn, version.id).unwrap().len(), 2);
    assert_eq!(cc_recipients(&conn, version.id).unwrap().len(), 1);
    let doc = get_document(&conn, id).unwrap();
    let cc = token_of(&conn, id, RecipientRole::Cc);
    assert!(
        publisher.page(&doc.token, &cc).is_some(),
        "the CC's page is live"
    );
    let warning = outcome
        .warnings
        .iter()
        .find(|w| w.contains("alex@cedar.test"))
        .expect("a warning names the CC");
    assert!(
        warning.contains(&format!("/d/{}/{cc}/", doc.token)),
        "{warning}"
    );
}

#[test]
fn a_mail_failure_on_the_signer_rolls_everything_back_and_emails_no_cc() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let mailer = FakeMailer {
        fail_on_call: Some(0),
        ..FakeMailer::default()
    };
    let failure = send_document_traced(
        &conn,
        id,
        &[alex(), pat(), sam()],
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap_err();
    assert_eq!(failure.step, DocumentSendStep::Email);
    assert!(failure.emailed.is_empty());
    assert!(!failure.completed.contains(&DocumentSendStep::Cc));
    assert!(
        mailer.sent.borrow().iter().all(|m| !m.to.contains("alex@")),
        "no CC is emailed"
    );
    let version = latest_version(&conn, id).unwrap();
    assert!(version.sent_at.is_none());
    assert!(recipients(&conn, version.id).unwrap().is_empty());
    assert!(cc_recipients(&conn, version.id).unwrap().is_empty());
    assert_eq!(
        get_document(&conn, id).unwrap().status,
        DocumentStatus::Draft
    );
}

#[test]
fn the_trace_marks_the_cc_step_after_the_record() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let outcome = send_document_traced(
        &conn,
        id,
        &[pat(), alex()],
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    )
    .unwrap();
    let steps: Vec<DocumentSendStep> = outcome.steps.iter().map(|(s, _)| *s).collect();
    assert_eq!(
        &steps[steps.len() - 3..],
        [
            DocumentSendStep::Email,
            DocumentSendStep::Record,
            DocumentSendStep::Cc
        ]
    );
}

#[test]
fn no_published_page_shows_a_cc_address_even_for_a_nameless_cc() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let lee = NewRecipient::new(RecipientRole::Cc, "", "lee@cedar.test");
    let publisher = FakeDocumentPublisher::default();
    let mailer = FakeMailer::default();
    send_document(
        &conn,
        id,
        &[pat(), sam(), alex(), lee],
        &ctx(dir.path()),
        &publisher,
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap();
    let doc = get_document(&conn, id).unwrap();
    let version = latest_version(&conn, id).unwrap();
    let everyone = recipients(&conn, version.id)
        .unwrap()
        .into_iter()
        .chain(cc_recipients(&conn, version.id).unwrap());
    for r in everyone {
        let page = publisher.page(&doc.token, &r.token).unwrap();
        assert!(
            page.contains("<tr><th>Cc</th><td>Alex Example, CC 2</td></tr>"),
            "{}: {page}",
            r.email
        );
        assert!(!page.contains("alex@cedar.test") && !page.contains("lee@cedar.test"));
    }
    let to_pat = &mailer.sent.borrow()[0];
    assert!(
        to_pat
            .text
            .contains("Cc: Alex Example <alex@cedar.test>, lee@cedar.test"),
        "the email keeps the addresses: {}",
        to_pat.text
    );
}

#[test]
fn a_send_copies_at_most_ten_people() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let mut set = vec![pat()];
    set.extend((0..=MAX_CCS).map(|i| {
        NewRecipient::new(
            RecipientRole::Cc,
            &format!("CC {i}"),
            &format!("cc{i}@cedar.test"),
        )
    }));
    let mailer = FakeMailer::default();
    let err = send_document(
        &conn,
        id,
        &set,
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("at most 10"), "{err}");
    assert!(mailer.sent.borrow().is_empty());
    set.pop();
    send_document(
        &conn,
        id,
        &set,
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap();
}

#[test]
fn a_carried_over_cc_who_is_now_named_is_left_out_with_a_note() {
    let (merged, notes) = with_carried_ccs(
        vec![NewRecipient::new(
            RecipientRole::Signer,
            "Alex Example",
            "ALEX@cedar.test",
        )],
        vec![
            alex(),
            NewRecipient::new(RecipientRole::Cc, "Lee Example", "lee@cedar.test"),
        ],
    );
    let emails: Vec<&str> = merged.iter().map(|r| r.email.as_str()).collect();
    assert_eq!(emails, ["ALEX@cedar.test", "lee@cedar.test"]);
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0].contains("alex@cedar.test") && notes[0].contains("signer"),
        "{}",
        notes[0]
    );
}

#[test]
fn the_preview_of_a_cc_email_is_the_body_sent() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let greeting = Some("Hi {{FULL_NAME}}, here it is.");
    let preview =
        preview_document_email(&conn, dir.path(), id, &[pat(), alex()], "Initech", greeting)
            .unwrap();
    let mailer = FakeMailer::default();
    send_document(
        &conn,
        id,
        &[pat(), alex()],
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap();
    let doc = get_document(&conn, id).unwrap();
    let cc = token_of(&conn, id, RecipientRole::Cc);
    let sent = mailer.sent.borrow();
    let previewed = preview
        .emails
        .iter()
        .find(|e| e.to == "Alex Example <alex@cedar.test>")
        .unwrap();
    let link = format!("https://docs.example.test/d/{}/{cc}/index.html", doc.token);
    let sent_cc = sent.iter().find(|m| m.to.contains("alex@")).unwrap();
    assert_eq!(previewed.subject, sent_cc.subject);
    assert_eq!(
        previewed.body.replace(PREVIEW_LINK_PLACEHOLDER, &link),
        sent_cc.text,
        "{link}"
    );
}

#[test]
fn after_an_online_change_request_the_cc_page_still_carries_no_script() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    let doc = get_document(&conn, s.id).unwrap();
    let version = latest_version(&conn, s.id).unwrap();
    let signer = token_of(&conn, s.id, RecipientRole::Signer);
    s.source.put_response(
        &doc.token,
        version.number,
        &signer,
        DocumentResponse {
            action: ResponseAction::RequestChanges,
            version: version.number,
            checksum: version.checksum.clone(),
            recipient_token: signer.clone(),
            typed_name: Some("Pat Example".into()),
            title: None,
            consent: None,
            note: Some("Move the launch to May".into()),
            received_at: "2026-10-06T17:04:11Z".into(),
            ip: Some("203.0.113.7".into()),
            user_agent: Some("UA".into()),
        },
    );
    let report = sync_documents(&conn, "Initech", &s.source, Some(&s.publisher), None).unwrap();
    assert_eq!(report.recorded, 1);
    let cc = s
        .publisher
        .page(&doc.token, &token_of(&conn, s.id, RecipientRole::Cc))
        .unwrap();
    assert!(cc.contains("Pat Example asked for changes on"), "{cc}");
    assert!(!cc.contains("<script"), "{cc}");
    assert!(!cc.contains("<time"), "{cc}");
    assert!(!cc.contains("Move the launch"));
    let signer_page = s.publisher.page(&doc.token, &signer).unwrap();
    assert!(
        signer_page.contains("<script"),
        "the signer's page localizes the time"
    );
}

#[test]
fn a_cc_must_not_repeat_another_address() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let echo = NewRecipient::new(RecipientRole::Cc, "Pat again", "PAT@cedar.test");
    let err = send_document(
        &conn,
        id,
        &[pat(), echo],
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("named twice"), "{err}");
}

#[test]
fn the_email_preview_shows_the_cc_message_last() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let preview =
        preview_document_email(&conn, dir.path(), id, &[alex(), pat()], "Initech", None).unwrap();
    let roles: Vec<&str> = preview.emails.iter().map(|e| e.role.as_str()).collect();
    assert_eq!(roles, ["signer", "cc"]);
    assert_eq!(
        preview.emails[1].subject,
        "Sent for signature: Website rebuild for Initech"
    );
}

#[test]
fn a_cc_sees_that_changes_were_asked_for_but_not_the_note() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    record_manual_change_request(
        &conn,
        s.id,
        "Pat Example",
        "Move the launch to May",
        "2026-10-06",
    )
    .unwrap();
    republish_after_change(&conn, s.id, "Initech", Some(&s.publisher), Some(&s.source));
    let doc = get_document(&conn, s.id).unwrap();
    let cc = s
        .publisher
        .page(&doc.token, &token_of(&conn, s.id, RecipientRole::Cc))
        .unwrap();
    assert!(cc.contains("Changes have been requested"));
    assert!(cc.contains("Pat Example asked for changes on October 6."));
    assert!(!cc.contains("Move the launch"));
    let signer = s
        .publisher
        .page(&doc.token, &token_of(&conn, s.id, RecipientRole::Signer))
        .unwrap();
    assert!(signer.contains("Move the launch to May"));
}

#[test]
fn ccs_carry_over_a_revise_and_get_the_new_versions_email_on_a_fresh_link() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    let doc = get_document(&conn, s.id).unwrap();
    let old_cc = token_of(&conn, s.id, RecipientRole::Cc);
    record_manual_change_request(&conn, s.id, "Pat Example", "Fix the dates", "2026-10-06")
        .unwrap();
    revise_with_republish(
        &conn,
        dir.path(),
        s.id,
        &fixture_pdf("v2"),
        "2026-10-07",
        "Initech",
        Some(&s.publisher),
        Some(&s.source),
    )
    .unwrap();
    assert!(s
        .publisher
        .page(&doc.token, &old_cc)
        .unwrap()
        .contains("being revised"));

    let carried = carried_over_ccs(&conn, s.id).unwrap();
    assert_eq!(carried, [alex()]);
    let mailer = FakeMailer::default();
    let mut next = vec![pat()];
    next.extend(carried);
    send_document(
        &conn,
        s.id,
        &next,
        &ctx(dir.path()),
        &s.publisher,
        &mailer,
        &s.source,
    )
    .unwrap();

    let new_cc = token_of(&conn, s.id, RecipientRole::Cc);
    assert_ne!(new_cc, old_cc);
    let mail = mailer.sent.borrow();
    let cc_mail = mail.iter().find(|m| m.to.contains("alex@")).unwrap();
    assert!(cc_mail.text.contains("(version 2)"));
    assert!(cc_mail.text.contains(&new_cc));
    assert!(s
        .publisher
        .page(&doc.token, &old_cc)
        .unwrap()
        .contains("superseded by version 2"));
    let v1 = &versions(&conn, s.id).unwrap()[0];
    assert_eq!(cc_recipients(&conn, v1.id).unwrap()[0].token, old_cc);
}

#[test]
fn a_cc_gets_the_signed_copy_a_collaborator_gets() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    record_manual_accept(&conn, s.id, "Pat Example", None, "2026-10-06").unwrap();
    record_countersign(&conn, s.id, "Lee Example", None, "2026-10-07").unwrap();
    let mailer = FakeMailer::default();
    complete_execution(
        &conn,
        dir.path(),
        s.id,
        "Initech",
        Ok(&s.publisher),
        Some(&s.source),
        Ok(&mailer),
    );
    let mail = mailer.sent.borrow();
    assert_eq!(mail.len(), 3);
    let (collab, cc) = (&mail[1], &mail[2]);
    assert_eq!(cc.to, "Alex Example <alex@cedar.test>");
    assert_eq!(cc.subject, "Signed: Website rebuild for Initech");
    assert!(cc.text.contains("fully signed"));
    assert_eq!(
        cc.attachments, collab.attachments,
        "the redacted record, never the signer's own"
    );
    let doc = get_document(&conn, s.id).unwrap();
    let page = s
        .publisher
        .page(&doc.token, &token_of(&conn, s.id, RecipientRole::Cc))
        .unwrap();
    assert!(page.contains("Countersigned by Lee Example"));
    assert!(!page.contains("<form"));
}

#[test]
fn withdrawing_tears_the_cc_page_down_and_tells_only_the_ccs() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    withdraw_with_teardown(
        &conn,
        s.id,
        "2026-10-06",
        "Initech",
        Some(&s.publisher),
        Some(&s.source),
    )
    .unwrap();
    let doc = get_document(&conn, s.id).unwrap();
    let page = s
        .publisher
        .page(&doc.token, &token_of(&conn, s.id, RecipientRole::Cc))
        .unwrap();
    assert!(page.contains("This document has been withdrawn."));

    let mailer = FakeMailer::default();
    let warnings = notify_ccs_of_closing(
        &conn,
        s.id,
        "Initech",
        CcClosing::Withdrawn,
        Some(&s.publisher),
        Ok(&mailer),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let mail = mailer.sent.borrow();
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].to, "Alex Example <alex@cedar.test>");
    assert_eq!(mail[0].subject, "Withdrawn: Website rebuild for Initech");
    assert!(mail[0].text.contains("Initech has withdrawn this document"));
    assert!(mail[0].attachments.is_empty());
}

#[test]
fn declining_tells_the_ccs_and_a_document_without_ccs_tells_nobody() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    record_decline(&conn, s.id, Some("Not this quarter"), "2026-10-06").unwrap();
    let mailer = FakeMailer::default();
    notify_ccs_of_closing(
        &conn,
        s.id,
        "Initech",
        CcClosing::Declined,
        Some(&s.publisher),
        Ok(&mailer),
    );
    let mail = mailer.sent.borrow();
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].subject, "Declined: Website rebuild for Initech");
    assert!(mail[0].text.contains("was declined"));
    assert!(!mail[0].text.contains("Not this quarter"));

    let (dir2, conn2) = test_conn();
    let (plain, p, _) = super::testing::sent_document_with_fakes(&conn2, dir2.path());
    let unset = Unavailable {
        service: "Mailgun",
        keys: &["mailgun_api_key"],
        state: crate::invoicing::gateway::UnavailableState::NotConfigured,
    };
    let warnings = notify_ccs_of_closing::<_, FakeMailer>(
        &conn2,
        plain,
        "Initech",
        CcClosing::Withdrawn,
        Some(&p),
        Err(&unset),
    );
    assert!(
        warnings.is_empty(),
        "no CCs, so no mailer is needed: {warnings:?}"
    );
}

/// The four emails a CC gets over a signing, as sent with `sign_off` saved:
/// sent, signed, declined and withdrawn, each from its own document. The sent
/// one is checked against its preview on the way.
fn cc_emails_with(sign_off: Option<&str>) -> [String; 4] {
    let save = |conn: &Connection| {
        if let Some(sign_off) = sign_off {
            crate::db::set_metadata(conn, "company_name", "Initech").unwrap();
            crate::db::set_metadata(conn, crate::invoicing::greeting::SIGN_OFF_KEY, sign_off)
                .unwrap();
        }
    };
    let cc_mail = |mailer: &FakeMailer| {
        mailer
            .sent
            .borrow()
            .iter()
            .find(|m| m.to.contains("alex@"))
            .expect("the CC is emailed")
            .text
            .clone()
    };

    let (dir, conn) = test_conn();
    save(&conn);
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let preview = preview_document_email(
        &conn,
        dir.path(),
        id,
        &[pat(), alex()],
        "Initech",
        Some("Hi {{FULL_NAME}}, here it is."),
    )
    .unwrap();
    let (publisher, mailer, source) = (
        FakeDocumentPublisher::default(),
        FakeMailer::default(),
        FakeResponseSource::default(),
    );
    let outcome = send_document_traced(
        &conn,
        id,
        &[pat(), alex()],
        &ctx(dir.path()),
        &publisher,
        &mailer,
        &source,
    )
    .unwrap();
    let sent = cc_mail(&mailer);
    let link = &outcome
        .links
        .iter()
        .find(|l| l.email.contains("alex@"))
        .unwrap()
        .url;
    let previewed = preview
        .emails
        .iter()
        .find(|e| e.to.contains("alex@"))
        .unwrap();
    assert_eq!(previewed.body.replace(PREVIEW_LINK_PLACEHOLDER, link), sent);

    record_manual_accept(&conn, id, "Pat Example", None, "2026-10-06").unwrap();
    record_countersign(&conn, id, "Lee Example", None, "2026-10-07").unwrap();
    let mailer = FakeMailer::default();
    complete_execution(
        &conn,
        dir.path(),
        id,
        "Initech",
        Ok(&publisher),
        Some(&source),
        Ok(&mailer),
    );
    let signed = cc_mail(&mailer);

    let closing = |closing: CcClosing| {
        let (dir, conn) = test_conn();
        save(&conn);
        let s = sent_with_cc(&conn, dir.path());
        match closing {
            CcClosing::Declined => record_decline(&conn, s.id, None, "2026-10-06").unwrap(),
            CcClosing::Withdrawn => {
                withdraw_with_teardown(
                    &conn,
                    s.id,
                    "2026-10-06",
                    "Initech",
                    Some(&s.publisher),
                    Some(&s.source),
                )
                .unwrap();
            }
        }
        let mailer = FakeMailer::default();
        let warnings = notify_ccs_of_closing(
            &conn,
            s.id,
            "Initech",
            closing,
            Some(&s.publisher),
            Ok(&mailer),
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        cc_mail(&mailer)
    };
    // Each document has its own tokens, so the link is set aside to compare
    // one run's emails with another's.
    let unlinked = |text: String| {
        text.lines()
            .map(|line| {
                if line.starts_with("https://docs.example.test/d/") {
                    "<link>"
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    [
        sent,
        signed,
        closing(CcClosing::Declined),
        closing(CcClosing::Withdrawn),
    ]
    .map(unlinked)
}

#[test]
fn the_sign_off_closes_every_cc_email_and_an_empty_one_changes_nothing() {
    let bare = cc_emails_with(None);
    let empty = cc_emails_with(Some(""));
    assert_eq!(
        bare, empty,
        "an empty sign-off leaves every CC email as it was"
    );
    let signed = cc_emails_with(Some("Thanks,\n${companyName}"));
    for (bare, signed) in bare.iter().zip(&signed) {
        assert_eq!(
            *signed,
            format!("{}\n\nThanks,\nInitech\n", bare.trim_end())
        );
    }
}

#[test]
fn a_bad_saved_sign_off_refuses_a_send_with_ccs_and_leaves_a_closing_email_without_it() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    crate::db::set_metadata(
        &conn,
        crate::invoicing::greeting::SIGN_OFF_KEY,
        "Thanks, ${documentTitle}",
    )
    .unwrap();
    let mailer = FakeMailer::default();
    assert!(send_document(
        &conn,
        id,
        &[pat(), alex()],
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &mailer,
        &FakeResponseSource::default(),
    )
    .is_err());
    assert!(
        mailer.sent.borrow().is_empty(),
        "nobody, CC included, is emailed"
    );

    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    crate::db::set_metadata(
        &conn,
        crate::invoicing::greeting::SIGN_OFF_KEY,
        "Thanks, ${documentTitle}",
    )
    .unwrap();
    record_decline(&conn, s.id, None, "2026-10-06").unwrap();
    let mailer = FakeMailer::default();
    let warnings = notify_ccs_of_closing(
        &conn,
        s.id,
        "Initech",
        CcClosing::Declined,
        Some(&s.publisher),
        Ok(&mailer),
    );
    assert_eq!(
        mailer.sent.borrow().len(),
        1,
        "the decline is recorded, so the CC still hears"
    );
    assert!(!mailer.sent.borrow()[0].text.contains("Thanks,"));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("without the email sign-off"),
        "{warnings:?}"
    );
}

#[test]
fn replacing_a_revision_keeps_the_carried_ccs_and_they_get_the_new_pdf() {
    use super::replace::replace_draft_pdf;
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    let doc = get_document(&conn, s.id).unwrap();
    let old_cc = token_of(&conn, s.id, RecipientRole::Cc);
    record_manual_change_request(&conn, s.id, "Pat Example", "Fix the dates", "2026-10-06")
        .unwrap();
    revise_with_republish(
        &conn,
        dir.path(),
        s.id,
        &fixture_pdf("v2"),
        "2026-10-07",
        "Initech",
        Some(&s.publisher),
        Some(&s.source),
    )
    .unwrap();
    let v1_page = s.publisher.page(&doc.token, &old_cc).unwrap();

    let corrected = fixture_pdf("v2, corrected");
    let out = replace_draft_pdf(&conn, dir.path(), s.id, &corrected, "2026-10-08").unwrap();

    assert_eq!(out.version, 2);
    assert_eq!(
        s.publisher.page(&doc.token, &old_cc).unwrap(),
        v1_page,
        "the sent version's CC page is not touched by a draft's replace"
    );
    let v1 = &versions(&conn, s.id).unwrap()[0];
    assert_eq!(cc_recipients(&conn, v1.id).unwrap()[0].token, old_cc);
    let carried = carried_over_ccs(&conn, s.id).unwrap();
    assert_eq!(carried, [alex()]);

    let mailer = FakeMailer::default();
    let (next, notes) = with_carried_ccs(vec![pat()], carried);
    assert!(notes.is_empty(), "{notes:?}");
    send_document(
        &conn,
        s.id,
        &next,
        &ctx(dir.path()),
        &s.publisher,
        &mailer,
        &s.source,
    )
    .unwrap();

    let new_cc = token_of(&conn, s.id, RecipientRole::Cc);
    assert_ne!(new_cc, old_cc);
    let mail = mailer.sent.borrow();
    let cc_mail = mail.iter().find(|m| m.to.contains("alex@")).unwrap();
    assert!(cc_mail.text.contains("(version 2)"));
    assert_eq!(cc_mail.attachments.len(), 1);
    assert_eq!(
        cc_mail.attachments[0].1, corrected,
        "the CC gets the replaced PDF"
    );
    let v2 = latest_version(&conn, s.id).unwrap();
    assert_eq!(v2.checksum, out.checksum);
    assert!(s.publisher.page(&doc.token, &new_cc).is_some());
}

#[test]
fn a_draft_frozen_with_a_cc_mid_send_refuses_a_replace() {
    use super::model::gen_document_token;
    use super::record::freeze_recipients;
    use super::replace::replace_draft_pdf;
    use crate::error::NigelError;
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let v = latest_version(&conn, id).unwrap();
    freeze_recipients(
        &conn,
        v.id,
        &v.checksum,
        &[
            (pat(), gen_document_token()),
            (alex(), gen_document_token()),
        ],
    )
    .unwrap();

    let err =
        replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("x"), "2026-10-09").unwrap_err();

    assert!(matches!(
        err,
        NigelError::Conflict {
            code: "send_in_progress",
            ..
        }
    ));
    assert_eq!(latest_version(&conn, id).unwrap().checksum, v.checksum);
    assert_eq!(cc_recipients(&conn, v.id).unwrap().len(), 1);
}

#[test]
fn saved_templates_write_each_role_its_own_email_and_the_preview_matches() {
    use crate::invoicing::email_templates::{save, EmailKind};
    let (dir, conn) = test_conn();
    save(
        &conn,
        EmailKind::DocumentSigner,
        "Sign ${documentTitle}, ${firstName}",
        "Sign here: ${signingLink}",
    )
    .unwrap();
    save(
        &conn,
        EmailKind::DocumentCc,
        "Copy: ${documentTitle}",
        "${signerName} is signing. Watch: ${ccLink}",
    )
    .unwrap();
    let s = sent_with_cc(&conn, dir.path());
    let mail = s.mailer.sent.borrow();
    let signer = mail.iter().find(|m| m.to.contains("pat@")).unwrap();
    assert_eq!(signer.subject, "Sign Website rebuild, Pat");
    assert!(
        signer.text.starts_with("Sign here: https://"),
        "{}",
        signer.text
    );
    assert_eq!(signer.attachments.len(), 1, "the PDF is still attached");
    let collaborator = mail.iter().find(|m| m.to.contains("sam@")).unwrap();
    assert_eq!(
        collaborator.subject, "Please review: Website rebuild for Initech",
        "an unchanged email keeps the built-in wording"
    );
    let cc = mail.iter().find(|m| m.to.contains("alex@")).unwrap();
    assert_eq!(cc.subject, "Copy: Website rebuild");
    assert!(
        cc.text
            .starts_with("Pat Example is signing. Watch: https://"),
        "{}",
        cc.text
    );
}

#[test]
fn a_bad_saved_closing_template_still_tells_the_ccs_in_the_built_in_wording() {
    use crate::invoicing::email_templates::{EmailKind, Part};
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    record_decline(&conn, s.id, None, "2026-10-06").unwrap();
    crate::db::set_metadata(
        &conn,
        &EmailKind::CcDeclined.metadata_key(Part::Body),
        "Hi ${frstName}",
    )
    .unwrap();
    let mailer = FakeMailer::default();
    let warnings = notify_ccs_of_closing(
        &conn,
        s.id,
        "Initech",
        CcClosing::Declined,
        Some(&s.publisher),
        Ok(&mailer),
    );
    let mail = mailer.sent.borrow();
    assert_eq!(mail.len(), 1);
    assert!(mail[0].text.contains("was declined"));
    assert!(
        warnings.iter().any(|w| w.contains("built-in wording")),
        "{warnings:?}"
    );
}

#[test]
fn a_closing_email_still_goes_to_the_ccs_of_a_version_with_no_client_name() {
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    record_decline(&conn, s.id, None, "2026-10-06").unwrap();
    conn.execute("UPDATE document_versions SET client_name = NULL", [])
        .unwrap();
    let mailer = FakeMailer::default();
    let warnings = notify_ccs_of_closing(
        &conn,
        s.id,
        "Initech",
        CcClosing::Declined,
        Some(&s.publisher),
        Ok(&mailer),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let mail = mailer.sent.borrow();
    assert_eq!(mail.len(), 1);
    assert!(mail[0].text.contains("was declined"));
}

#[test]
fn a_bad_saved_signed_template_still_emails_the_signed_copies_in_the_built_in_wording() {
    use crate::invoicing::email_templates::{EmailKind, Part};
    let (dir, conn) = test_conn();
    let s = sent_with_cc(&conn, dir.path());
    record_manual_accept(&conn, s.id, "Pat Example", None, "2026-10-06").unwrap();
    record_countersign(&conn, s.id, "Lee Example", None, "2026-10-07").unwrap();
    crate::db::set_metadata(
        &conn,
        &EmailKind::Signed.metadata_key(Part::Body),
        "Done: ${nope}",
    )
    .unwrap();
    let mailer = FakeMailer::default();
    let warnings = complete_execution(
        &conn,
        dir.path(),
        s.id,
        "Initech",
        Ok(&s.publisher),
        Some(&s.source),
        Ok(&mailer),
    );
    let mail = mailer.sent.borrow();
    assert_eq!(mail.len(), 3, "every recipient still gets the signed copy");
    assert!(mail.iter().all(|m| m.text.contains("fully signed")));
    assert!(mail.iter().all(|m| !m.text.contains("${")));
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("signed copies were emailed in the built-in wording")),
        "{warnings:?}"
    );
}
