use super::*;
use crate::documents::model::NewRecipient;
use crate::documents::record::{
    add_version, record_countersign, record_decline, record_manual_accept,
    record_manual_change_request, record_withdrawal,
};
use crate::documents::send::{send_document, SendContext};
use crate::documents::store::{document_record, latest_version, versions};
use crate::documents::testing::{
    fixture_pdf, pat, sam, seed_client, seed_document, sent_document_with_fakes, test_conn,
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

fn lee() -> NewRecipient {
    NewRecipient {
        role: RecipientRole::Cc,
        name: "Lee Example".into(),
        email: "lee@cedar.test".into(),
    }
}

/// A document sent on 2026-10-05 to `people`, opening with `greeting`, for
/// a client of its own.
fn sent_to(
    conn: &rusqlite::Connection,
    dir: &std::path::Path,
    people: &[NewRecipient],
    greeting: Option<&str>,
) -> i64 {
    let clients: i64 = conn
        .query_row("SELECT COUNT(*) FROM clients", [], |r| r.get(0))
        .unwrap();
    let client = ["Cedar Systems", "Juniper Labs", "Globex"][clients as usize];
    let id = seed_document(conn, dir, seed_client(conn, client), "Website rebuild");
    send_document(
        conn,
        id,
        people,
        &SendContext {
            data_dir: dir,
            company: "Initech",
            response_url: None,
            today: "2026-10-05",
            greeting,
            expected_checksum: None,
        },
        &FakeDocumentPublisher::default(),
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    )
    .unwrap();
    id
}

#[test]
fn the_people_copied_are_reminded_last_with_their_own_read_only_link() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), sam(), lee()], None);
    let document = get_document(&conn, id).unwrap();
    let version = latest_version(&conn, id).unwrap();
    let mut people = recipients(&conn, version.id).unwrap();
    people.extend(cc_recipients(&conn, version.id).unwrap());
    let link_of = |email: &str| {
        let r = people.iter().find(|r| r.email == email).unwrap();
        document_page_url(FakeDocumentPublisher::BASE, &document.token, &r.token)
    };

    let preview = preview_reminder(&conn, id, "Initech", None, "2026-10-12").unwrap();
    let mailer = FakeMailer::default();
    let outcome = send_reminder(&conn, id, &ctx(), &mailer).unwrap();
    let sent = mailer.sent.borrow();
    assert_eq!(
        sent.iter().map(|m| m.to.as_str()).collect::<Vec<_>>(),
        [
            "Pat Example <pat@cedar.test>",
            "Sam Example <sam@cedar.test>",
            "Lee Example <lee@cedar.test>"
        ],
        "the people asked to respond first, then the people copied"
    );
    let cc = &sent[2];
    assert_eq!(
        cc.subject,
        "Awaiting signature: Website rebuild for Initech"
    );
    assert!(cc.text.starts_with("Hello Lee Example,\n\n"), "{}", cc.text);
    assert!(
        cc.text.contains(
            "Website rebuild, sent on October 5, 2026, is still waiting for Pat Example's signature, and we've sent them a reminder."
        ),
        "{}",
        cc.text
    );
    assert!(cc
        .text
        .contains("Your read-only copy is at the link below."));
    assert!(cc.text.contains(&link_of("lee@cedar.test")), "{}", cc.text);
    assert!(
        !cc.text.contains(&link_of("pat@cedar.test")),
        "never the signer's link"
    );
    assert!(cc.attachments.is_empty());
    assert_eq!(preview.emails[2].role, PreviewRole::Cc);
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
    }

    let record = document_record(&conn, id).unwrap();
    assert_eq!(
        record.versions[0]
            .reminders
            .iter()
            .map(|r| (r.role, r.email.as_str()))
            .collect::<Vec<_>>(),
        [
            (RecipientRole::Signer, "pat@cedar.test"),
            (RecipientRole::Collaborator, "sam@cedar.test"),
            (RecipientRole::Cc, "lee@cedar.test"),
        ]
    );
}

#[test]
fn the_cc_reminder_is_its_own_template_and_can_be_edited() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), lee()], None);
    crate::invoicing::email_templates::save(
        &conn,
        EmailKind::DocumentReminderCc,
        "Still with ${signerName}: ${documentTitle}",
        "${greeting} Copy: ${ccLink}",
    )
    .unwrap();
    let mailer = FakeMailer::default();
    send_reminder(&conn, id, &ctx(), &mailer).unwrap();
    let sent = mailer.sent.borrow();
    assert_eq!(sent[0].subject, "Reminder: Website rebuild for Initech");
    assert_eq!(sent[1].subject, "Still with Pat Example: Website rebuild");
    assert!(
        sent[1].text.starts_with("Hello Lee Example, Copy: "),
        "{}",
        sent[1].text
    );
}

#[test]
fn the_same_day_skip_covers_the_people_copied() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), lee()], None);
    let failing = FakeMailer {
        fail_on_call: Some(1),
        ..FakeMailer::default()
    };
    send_reminder(&conn, id, &ctx(), &failing).unwrap();

    let preview = preview_reminder(&conn, id, "Initech", None, "2026-10-12").unwrap();
    assert_eq!(
        preview
            .emails
            .iter()
            .map(|e| e.to.as_str())
            .collect::<Vec<_>>(),
        ["Lee Example <lee@cedar.test>"],
        "only the CC the first run missed"
    );
    let mailer = FakeMailer::default();
    let outcome = send_reminder(&conn, id, &ctx(), &mailer).unwrap();
    assert_eq!(
        mailer
            .sent
            .borrow()
            .iter()
            .map(|m| m.to.as_str())
            .collect::<Vec<_>>(),
        ["Lee Example <lee@cedar.test>"]
    );
    assert_eq!(
        outcome.warnings,
        ["Pat Example <pat@cedar.test> was already reminded today, so is not emailed again."]
    );

    let again = FakeMailer::default();
    let err = send_reminder(&conn, id, &ctx(), &again).unwrap_err();
    assert_eq!(code(err), "document_already_reminded");
    assert!(
        again.sent.borrow().is_empty(),
        "the CC is not emailed twice"
    );
    assert_eq!(
        document_record(&conn, id).unwrap().versions[0]
            .reminders
            .iter()
            .map(|r| (r.role, r.email.as_str()))
            .collect::<Vec<_>>(),
        [
            (RecipientRole::Signer, "pat@cedar.test"),
            (RecipientRole::Cc, "lee@cedar.test"),
        ]
    );

    let tomorrow = FakeMailer::default();
    send_reminder(
        &conn,
        id,
        &ReminderContext {
            today: "2026-10-13",
            ..ctx()
        },
        &tomorrow,
    )
    .unwrap();
    assert_eq!(
        tomorrow.sent.borrow().len(),
        2,
        "a later day reminds them all"
    );
}

#[test]
fn a_cc_who_cannot_be_emailed_is_a_warning_and_the_rest_stand() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), lee()], None);
    let mailer = FakeMailer {
        fail_on_call: Some(1),
        ..FakeMailer::default()
    };
    let outcome = send_reminder(&conn, id, &ctx(), &mailer).unwrap();
    assert_eq!(outcome.reminded.len(), 1);
    assert!(
        outcome.warnings.iter().any(|w| w.starts_with(
            "Warning: Lee Example <lee@cedar.test> could not be emailed their reminder"
        )),
        "{:?}",
        outcome.warnings
    );
    let record = document_record(&conn, id).unwrap();
    assert_eq!(
        record.versions[0]
            .reminders
            .iter()
            .map(|r| r.role)
            .collect::<Vec<_>>(),
        [RecipientRole::Signer],
        "only the one emailed is recorded"
    );
}

#[test]
fn a_reminder_opens_with_the_greeting_the_version_was_sent_with() {
    let (dir, conn) = test_conn();
    crate::db::set_metadata(
        &conn,
        crate::invoicing::greeting::DOCUMENT_GREETING_KEY,
        "Hi ${firstName},",
    )
    .unwrap();
    let dr = NewRecipient {
        name: "Dr. Pat Example".into(),
        ..pat()
    };
    let id = sent_to(&conn, dir.path(), &[dr, lee()], Some("Hello Dr. Example,"));
    let target = reminder_target(&conn, id).unwrap();

    let saved = reminder_greeting(&conn, &target, None).unwrap();
    assert_eq!(
        saved.as_deref(),
        Some("Hello Dr. Example,"),
        "not the default"
    );
    let mailer = FakeMailer::default();
    let reminder = ReminderContext {
        greeting: saved.as_deref(),
        ..ctx()
    };
    send_reminder(&conn, id, &reminder, &mailer).unwrap();
    let sent = mailer.sent.borrow();
    assert!(
        sent[0].text.starts_with("Hello Dr. Example,\n\n"),
        "{}",
        sent[0].text
    );
    assert!(
        sent[1].text.starts_with("Hello Lee Example,\n\n"),
        "a CC is greeted by name: {}",
        sent[1].text
    );

    assert_eq!(
        reminder_greeting(&conn, &target, Some("Hi there,"))
            .unwrap()
            .as_deref(),
        Some("Hi there,"),
        "--message overrides"
    );
    assert_eq!(
        reminder_greeting(&conn, &target, Some("")).unwrap(),
        None,
        "--no-message"
    );
}

#[test]
fn a_version_sent_with_no_greeting_is_reminded_with_the_saved_default_filled_per_person() {
    let (dir, conn) = test_conn();
    let plain = sent_to(&conn, dir.path(), &[pat()], None);
    let target = reminder_target(&conn, plain).unwrap();
    assert_eq!(
        reminder_greeting(&conn, &target, None).unwrap(),
        None,
        "no greeting on the version and none saved: Hello and the name"
    );
    let mailer = FakeMailer::default();
    send_reminder(&conn, plain, &ctx(), &mailer).unwrap();
    assert!(mailer.sent.borrow()[0]
        .text
        .starts_with("Hello Pat Example,\n\n"));

    crate::db::set_metadata(
        &conn,
        crate::invoicing::greeting::DOCUMENT_GREETING_KEY,
        "Hi ${firstName},",
    )
    .unwrap();
    assert_eq!(
        reminder_greeting(&conn, &target, None).unwrap().as_deref(),
        Some("Hi ${firstName},"),
        "the saved document greeting, as before a version carried one"
    );

    let dr = NewRecipient {
        name: "Dr. Pat Example".into(),
        ..pat()
    };
    let filled = sent_to(&conn, dir.path(), &[dr], None);
    let greeting =
        reminder_greeting(&conn, &reminder_target(&conn, filled).unwrap(), None).unwrap();
    let mailer = FakeMailer::default();
    let reminder = ReminderContext {
        greeting: greeting.as_deref(),
        ..ctx()
    };
    send_reminder(&conn, filled, &reminder, &mailer).unwrap();
    assert!(
        mailer.sent.borrow()[0].text.starts_with("Hi Pat,\n\n"),
        "{}",
        mailer.sent.borrow()[0].text
    );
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
