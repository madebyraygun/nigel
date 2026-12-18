use super::*;
use crate::documents::model::NewRecipient;
use crate::documents::record::{
    add_version, record_countersign, record_decline, record_manual_accept,
    record_manual_change_request, record_withdrawal,
};
use crate::documents::send::{send_document, SendContext};
use crate::documents::store::{document_record, latest_version, versions};
use crate::documents::testing::{
    fixture_pdf, pat, seed_client, seed_document, sent_document_with_fakes, test_conn,
    FakeDocumentPublisher, FakeMailer, FakeResponseSource,
};

fn ctx() -> ReminderContext<'static> {
    ReminderContext {
        company: "Initech",
        documents_base: FakeDocumentPublisher::BASE,
        today: "2026-10-12",
        greeting: None,
    }
}

fn code(err: NigelError) -> &'static str {
    match err {
        NigelError::Conflict { code, .. } => code,
        other => panic!("expected a conflict, got {other}"),
    }
}

#[test]
fn the_signer_and_collaborator_get_their_existing_links_and_each_is_recorded() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    let document = get_document(&conn, id).unwrap();
    let version = latest_version(&conn, id).unwrap();
    let people = recipients(&conn, version.id).unwrap();
    let published = publisher.keys();
    let manifests = source.manifests.borrow().len();

    let mailer = FakeMailer::default();
    let outcome = send_reminder(&conn, id, &ctx(), &mailer).unwrap();

    assert_eq!(outcome.version, version.number);
    let sent = mailer.sent.borrow();
    assert_eq!(
        sent.iter().map(|m| m.to.as_str()).collect::<Vec<_>>(),
        [
            "Pat Example <pat@cedar.test>",
            "Sam Example <sam@cedar.test>"
        ],
        "the signer first, then the collaborator"
    );
    for (mail, r) in sent.iter().zip(&people) {
        let link = document_page_url(FakeDocumentPublisher::BASE, &document.token, &r.token);
        assert!(mail.text.contains(&link), "{}", mail.text);
        assert!(
            mail.text
                .contains("reminder that Website rebuild, sent on October 5, 2026,"),
            "{}",
            mail.text
        );
        assert!(mail.attachments.is_empty());
        assert_eq!(mail.subject, "Reminder: Website rebuild for Initech");
    }
    assert!(sent[0].text.starts_with("Hello Pat Example,"));
    assert!(sent[0].text.contains("waiting for your signature"));
    assert!(sent[1].text.contains("waiting for your review"));

    let record = document_record(&conn, id).unwrap();
    let reminders = &record.versions.last().unwrap().reminders;
    assert_eq!(
        reminders
            .iter()
            .map(|r| (r.role, r.email.as_str(), r.sent_at.as_str()))
            .collect::<Vec<_>>(),
        [
            (RecipientRole::Signer, "pat@cedar.test", "2026-10-12"),
            (RecipientRole::Collaborator, "sam@cedar.test", "2026-10-12"),
        ]
    );

    assert_eq!(publisher.keys(), published, "nothing is republished");
    assert_eq!(source.manifests.borrow().len(), manifests);
    assert_eq!(versions(&conn, id).unwrap().len(), 1, "no new version");
    let after = latest_version(&conn, id).unwrap();
    assert_eq!(after.sent_at, version.sent_at);
    assert_eq!(
        get_document(&conn, id).unwrap().status,
        DocumentStatus::Sent
    );
    assert_eq!(
        recipients(&conn, version.id)
            .unwrap()
            .iter()
            .map(|r| r.token.clone())
            .collect::<Vec<_>>(),
        people.iter().map(|r| r.token.clone()).collect::<Vec<_>>(),
        "every link stays the one first sent"
    );
}

#[test]
fn a_revised_document_names_its_version_in_the_reminder() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-08").unwrap();
    send_document(
        &conn,
        id,
        &[pat()],
        &SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: None,
            today: "2026-10-09",
            greeting: None,
            expected_checksum: None,
        },
        &publisher,
        &FakeMailer::default(),
        &source,
    )
    .unwrap();
    let mailer = FakeMailer::default();
    send_reminder(&conn, id, &ctx(), &mailer).unwrap();
    let sent = mailer.sent.borrow();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .text
            .contains("reminder that Website rebuild (version 2), sent on October 9, 2026,"),
        "{}",
        sent[0].text
    );
}

fn waiting_signature(
    conn: &rusqlite::Connection,
    id: i64,
) -> crate::documents::wire::DocumentResponse {
    let version = latest_version(conn, id).unwrap();
    let signer = recipients(conn, version.id)
        .unwrap()
        .into_iter()
        .find(|r| r.role == RecipientRole::Signer)
        .unwrap();
    crate::documents::wire::DocumentResponse {
        action: crate::documents::wire::ResponseAction::Accept,
        version: version.number,
        checksum: version.checksum,
        recipient_token: signer.token,
        typed_name: Some("Pat Example".into()),
        title: None,
        consent: Some(true),
        note: None,
        received_at: "2026-10-11T09:00:00Z".into(),
        ip: Some("203.0.113.7".into()),
        user_agent: Some("UA".into()),
    }
}

#[test]
fn a_signature_waiting_in_the_store_is_recorded_and_the_reminder_refused() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    let document = get_document(&conn, id).unwrap();
    source.put_response(
        &document.token,
        1,
        &waiting_signature(&conn, id).recipient_token,
        waiting_signature(&conn, id),
    );

    let line = check_responses(&conn, id, "Initech", Some(&source), Some(&publisher)).unwrap();
    assert_eq!(line.recorded.len(), 1);
    assert_eq!(
        get_document(&conn, id).unwrap().status,
        DocumentStatus::Accepted
    );
    let mailer = FakeMailer::default();
    let err = send_reminder(&conn, id, &ctx(), &mailer).unwrap_err();
    assert_eq!(code(err), "document_accepted");
    assert!(mailer.sent.borrow().is_empty());
}

#[test]
fn a_response_check_that_cannot_reach_the_store_refuses_the_reminder() {
    let (dir, conn) = test_conn();
    let (id, publisher, _) = sent_document_with_fakes(&conn, dir.path());
    let failing = FakeResponseSource {
        fail_fetch: true,
        ..FakeResponseSource::default()
    };
    let err = check_responses(&conn, id, "Initech", Some(&failing), Some(&publisher)).unwrap_err();
    let message = err.to_string();
    assert_eq!(code(err), "document_responses_unchecked");
    assert!(message.starts_with(&format!(
        "No reminder was sent: document #{id}'s online responses could not be checked (r2 500: fake fetch refused)"
    )), "{message}");

    let err = check_responses::<FakeResponseSource, FakeDocumentPublisher>(
        &conn,
        id,
        "Initech",
        None,
        Some(&publisher),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("(the response store is not configured)"),
        "{err}"
    );
    assert_eq!(code(err), "document_responses_unchecked");
}

#[test]
fn a_reminder_on_a_later_day_is_recorded_beside_the_first() {
    let (dir, conn) = test_conn();
    let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
    send_reminder(&conn, id, &ctx(), &FakeMailer::default()).unwrap();
    let later = ReminderContext {
        today: "2026-10-19",
        ..ctx()
    };
    let mailer = FakeMailer::default();
    send_reminder(&conn, id, &later, &mailer).unwrap();
    assert_eq!(mailer.sent.borrow().len(), 2);
    let record = document_record(&conn, id).unwrap();
    assert_eq!(record.versions[0].reminders.len(), 4);
}

#[test]
fn a_retry_the_same_day_emails_only_the_people_missed() {
    let (dir, conn) = test_conn();
    let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
    let failing = FakeMailer {
        fail_on_call: Some(1),
        ..FakeMailer::default()
    };
    send_reminder(&conn, id, &ctx(), &failing).unwrap_err();

    let preview = preview_reminder(&conn, id, "Initech", None, "2026-10-12").unwrap();
    assert_eq!(preview.emails.len(), 1);
    assert_eq!(preview.emails[0].to, "Sam Example <sam@cedar.test>");

    let mailer = FakeMailer::default();
    let outcome = send_reminder(&conn, id, &ctx(), &mailer).unwrap();
    let sent = mailer.sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "Sam Example <sam@cedar.test>");
    assert_eq!(
        outcome.warnings,
        ["Pat Example <pat@cedar.test> was already reminded today, so is not emailed again."]
    );
    assert_eq!(
        document_record(&conn, id).unwrap().versions[0]
            .reminders
            .len(),
        2
    );
}

#[test]
fn a_second_run_the_same_day_sends_nothing_and_says_so() {
    let (dir, conn) = test_conn();
    let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
    send_reminder(&conn, id, &ctx(), &FakeMailer::default()).unwrap();
    let mailer = FakeMailer::default();
    let err = send_reminder(&conn, id, &ctx(), &mailer).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("Everyone waiting on document #{id} was already reminded today; nothing was sent.")
    );
    assert_eq!(code(err), "document_already_reminded");
    assert!(mailer.sent.borrow().is_empty());
    assert_eq!(
        document_record(&conn, id).unwrap().versions[0]
            .reminders
            .len(),
        2
    );
}

#[test]
fn the_people_copied_are_not_reminded() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Website rebuild",
    );
    let cc = NewRecipient {
        role: RecipientRole::Cc,
        name: "Lee Example".into(),
        email: "lee@cedar.test".into(),
    };
    send_document(
        &conn,
        id,
        &[pat(), cc],
        &SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: None,
            today: "2026-10-05",
            greeting: None,
            expected_checksum: None,
        },
        &FakeDocumentPublisher::default(),
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    )
    .unwrap();
    let mailer = FakeMailer::default();
    send_reminder(&conn, id, &ctx(), &mailer).unwrap();
    let sent = mailer.sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "Pat Example <pat@cedar.test>");
}

#[test]
fn a_document_not_waiting_on_the_client_is_refused_and_nobody_is_emailed() {
    let (dir, conn) = test_conn();
    let draft = seed_document(&conn, dir.path(), seed_client(&conn, "Acme"), "Retainer");
    let (changes, _, _) = sent_document_with_fakes(&conn, dir.path());
    record_manual_change_request(&conn, changes, "Pat Example", "Fix the dates", "2026-10-06")
        .unwrap();
    let (accepted, _, _) = sent_document_with_fakes(&conn, dir.path());
    record_manual_accept(&conn, accepted, "Pat Example", None, "2026-10-06").unwrap();
    let (executed, _, _) = sent_document_with_fakes(&conn, dir.path());
    record_manual_accept(&conn, executed, "Pat Example", None, "2026-10-06").unwrap();
    record_countersign(&conn, executed, "Jo Example", None, "2026-10-07").unwrap();
    let (declined, _, _) = sent_document_with_fakes(&conn, dir.path());
    record_decline(&conn, declined, None, "2026-10-06").unwrap();
    let (withdrawn, _, _) = sent_document_with_fakes(&conn, dir.path());
    record_withdrawal(&conn, withdrawn, "2026-10-06").unwrap();

    let cases = [
        (draft, "document_wrong_state"),
        (changes, "document_wrong_state"),
        (accepted, "document_accepted"),
        (executed, "document_terminal"),
        (declined, "document_terminal"),
        (withdrawn, "document_terminal"),
    ];
    let mailer = FakeMailer::default();
    for (id, expected) in cases {
        let err = send_reminder(&conn, id, &ctx(), &mailer).unwrap_err();
        assert_eq!(code(err), expected, "document {id}");
        let err = preview_reminder(&conn, id, "Initech", None, "2026-10-12").unwrap_err();
        assert_eq!(code(err), expected, "preview of document {id}");
    }
    assert!(mailer.sent.borrow().is_empty());
    let recorded: i64 = conn
        .query_row("SELECT COUNT(*) FROM document_reminders", [], |r| r.get(0))
        .unwrap();
    assert_eq!(recorded, 0);
}

#[test]
fn a_document_under_revision_is_refused_with_its_own_sentence() {
    let (dir, conn) = test_conn();
    let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
    add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-08").unwrap();
    let mailer = FakeMailer::default();
    let err = send_reminder(&conn, id, &ctx(), &mailer).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Document #{id} is being revised: version 2 is an unsent draft. Send the revision rather than a reminder."
        )
    );
    assert_eq!(code(err), "document_being_revised");
    assert!(mailer.sent.borrow().is_empty());
}

#[test]
fn the_preview_reads_as_the_reminder_sent() {
    let (dir, conn) = test_conn();
    let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
    crate::db::set_metadata(&conn, "company_name", "Initech").unwrap();
    crate::db::set_metadata(
        &conn,
        crate::invoicing::greeting::SIGN_OFF_KEY,
        "Thanks,\n${companyName}",
    )
    .unwrap();
    let greeting = Some("Hi ${firstName},");
    let preview = preview_reminder(&conn, id, "Initech", greeting, "2026-10-12").unwrap();
    let mailer = FakeMailer::default();
    let outcome =
        send_reminder(&conn, id, &ReminderContext { greeting, ..ctx() }, &mailer).unwrap();
    let sent = mailer.sent.borrow();
    assert_eq!(preview.emails.len(), sent.len());
    for ((email, mail), link) in preview
        .emails
        .iter()
        .zip(sent.iter())
        .zip(&outcome.reminded)
    {
        assert_eq!(email.to, mail.to);
        assert_eq!(email.subject, mail.subject);
        assert_eq!(
            email.body.replace(PREVIEW_LINK_PLACEHOLDER, &link.url),
            mail.text
        );
        assert!(!mail.text.contains("${"), "unfilled: {}", mail.text);
        assert!(mail.text.ends_with("Thanks,\nInitech\n"), "{}", mail.text);
    }
    assert!(sent[0].text.starts_with("Hi Pat,"));
}

#[test]
fn a_failed_email_names_who_was_already_reminded_and_keeps_their_record() {
    let (dir, conn) = test_conn();
    let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
    let mailer = FakeMailer {
        fail_on_call: Some(1),
        ..FakeMailer::default()
    };
    let err = send_reminder(&conn, id, &ctx(), &mailer).unwrap_err();
    let message = err.to_string();
    assert!(
        message.contains("Sam Example <sam@cedar.test> could not be sent"),
        "{message}"
    );
    assert!(
        message.contains("Already reminded, and recorded: Pat Example <pat@cedar.test>."),
        "{message}"
    );
    let record = document_record(&conn, id).unwrap();
    assert_eq!(record.versions[0].reminders.len(), 1);
}
