use super::*;
use crate::documents::lifecycle::withdraw_with_teardown;
use crate::documents::model::{DocumentStatus, NewRecipient};
use crate::documents::record::add_version;
use crate::documents::send::{send_document, SendContext};
use crate::documents::testing::{
    fixture_pdf, pat, sam, seed_client, seed_document, sent_document_with_fakes, test_conn,
    FakeDocumentPublisher, FakeMailer, FakeResponseSource,
};
use crate::documents::wire::{DocumentResponse, ResponseAction};
use crate::invoicing::cancellation::{note_caution, Opening};
use crate::invoicing::client_emails::RESPONSES_UNCHECKED_LINE;
use crate::invoicing::email_templates::save;
use crate::invoicing::gateway::UnavailableState;
use crate::invoicing::greeting::GreetingKind;
use crate::invoicing::wiring::DOCUMENT_MAILER_KEYS;

fn lee() -> NewRecipient {
    NewRecipient {
        role: RecipientRole::Cc,
        name: "Lee Example".into(),
        email: "lee@cedar.test".into(),
    }
}

/// A document sent on 2026-10-05 to `people`, opening with `greeting`.
fn sent_to(
    conn: &Connection,
    dir: &std::path::Path,
    people: &[NewRecipient],
    greeting: Option<&str>,
) -> i64 {
    let id = seed_document(
        conn,
        dir,
        seed_client(conn, "Cedar Systems"),
        "Website rebuild",
    );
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

/// Read who it emails, withdraw it, and email them, as every front end does.
fn withdraw_and_notify<M: Mailer>(
    conn: &Connection,
    id: i64,
    words: &WithdrawalWords<'_>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> CancellationEmails {
    let audience = withdrawal_audience(conn, id).unwrap();
    withdraw_with_teardown(
        conn,
        id,
        "2026-10-12",
        "Initech",
        Some(&FakeDocumentPublisher::default()),
        Some(&FakeResponseSource::default()),
    )
    .unwrap();
    notify_withdrawal(
        conn,
        id,
        audience.as_ref(),
        words,
        Some(&FakeDocumentPublisher::default()),
        mailer,
    )
}

/// Refuses one address with `error` and delivers the rest.
struct RefusesOne {
    address: &'static str,
    error: fn() -> NigelError,
    rest: FakeMailer,
}

impl Mailer for RefusesOne {
    fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
        if mail.to == self.address {
            return Err((self.error)());
        }
        self.rest.send(mail)
    }
}

fn words<'a>(greeting: Option<&'a str>, note: Option<&'a str>) -> WithdrawalWords<'a> {
    WithdrawalWords {
        company: "Initech",
        greeting,
        note,
        responses_checked: true,
    }
}

fn emails(report: &CancellationEmails) -> Vec<String> {
    report.emailed.iter().map(Addressee::address).collect()
}

#[test]
fn the_signer_collaborator_and_cc_are_each_emailed_after_the_withdrawal_is_saved() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), sam(), lee()], None);
    assert_eq!(
        withdrawal_addressees(&conn, id)
            .unwrap()
            .iter()
            .map(|a| (a.role, a.email.as_str()))
            .collect::<Vec<_>>(),
        [
            ("signer", "pat@cedar.test"),
            ("collaborator", "sam@cedar.test"),
            ("cc", "lee@cedar.test")
        ]
    );
    let mailer = FakeMailer::default();
    let report = withdraw_and_notify(
        &conn,
        id,
        &words(None, Some("A corrected version will follow.")),
        Ok(&mailer),
    );
    assert_eq!(
        emails(&report),
        [
            "Pat Example <pat@cedar.test>",
            "Sam Example <sam@cedar.test>",
            "Lee Example <lee@cedar.test>"
        ]
    );
    assert!(report.not_emailed.is_empty());
    let sent = mailer.sent.borrow();
    assert!(sent[0].text.starts_with("Hi Pat,\n\nInitech has withdrawn Website rebuild, which was sent to you on October 5, 2026"), "{}", sent[0].text);
    assert!(sent[1].text.starts_with("Hi Sam,"), "{}", sent[1].text);
    assert!(
        sent[2].text.starts_with("Hello Lee Example,"),
        "a CC is greeted by name"
    );
    assert!(
        sent[2].text.contains(FakeDocumentPublisher::BASE),
        "{}",
        sent[2].text
    );
    for mail in sent.iter() {
        assert!(
            mail.text.contains("\n\nA corrected version will follow.\n"),
            "{}",
            mail.text
        );
        assert!(!mail.text.contains(RESPONSES_UNCHECKED_LINE));
        assert_eq!(mail.subject, "Withdrawn: Website rebuild for Initech");
    }
    assert_eq!(
        crate::documents::store::get_document(&conn, id)
            .unwrap()
            .status,
        DocumentStatus::Withdrawn
    );
}

#[test]
fn the_email_opens_plainly_rather_than_with_the_message_the_document_was_sent_with() {
    let (dir, conn) = test_conn();
    let id = sent_to(
        &conn,
        dir.path(),
        &[pat()],
        Some("Hi ${firstName},\n\nHere is the agreement we discussed. Please sign it by Friday."),
    );
    let mailer = FakeMailer::default();
    withdraw_and_notify(&conn, id, &words(None, None), Ok(&mailer));
    let text = &mailer.sent.borrow()[0].text;
    assert!(
        text.starts_with("Hi Pat,\n\nInitech has withdrawn"),
        "{text}"
    );
    assert!(!text.contains("Please sign it"), "{text}");
}

#[test]
fn a_message_replaces_the_opening_and_an_empty_one_drops_it() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat()], None);
    let custom = Opening::from_request(Some("Dear ${fullName},"), GreetingKind::Document).unwrap();
    let mailer = FakeMailer::default();
    withdraw_and_notify(&conn, id, &words(custom.as_greeting(), None), Ok(&mailer));
    assert!(mailer.sent.borrow()[0]
        .text
        .starts_with("Dear Pat Example,\n\nInitech has withdrawn"));

    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat()], None);
    let without = Opening::from_request(Some(""), GreetingKind::Document).unwrap();
    let mailer = FakeMailer::default();
    withdraw_and_notify(&conn, id, &words(without.as_greeting(), None), Ok(&mailer));
    assert!(
        mailer.sent.borrow()[0]
            .text
            .starts_with("Initech has withdrawn"),
        "{}",
        mailer.sent.borrow()[0].text
    );
}

#[test]
fn a_draft_that_never_went_out_emails_nobody() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Draft",
    );
    assert!(withdrawal_audience(&conn, id).unwrap().is_none());
    let mailer = FakeMailer::default();
    let report = withdraw_and_notify(&conn, id, &words(None, None), Ok(&mailer));
    assert_eq!(report, CancellationEmails::default());
    assert!(mailer.sent.borrow().is_empty());
}

#[test]
fn a_revision_back_at_draft_emails_the_people_on_the_version_that_went_out() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), lee()], None);
    add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-08").unwrap();
    assert_eq!(
        crate::documents::store::get_document(&conn, id)
            .unwrap()
            .status,
        DocumentStatus::Draft
    );
    let mailer = FakeMailer::default();
    let report = withdraw_and_notify(&conn, id, &words(None, None), Ok(&mailer));
    assert_eq!(
        emails(&report),
        [
            "Pat Example <pat@cedar.test>",
            "Lee Example <lee@cedar.test>"
        ]
    );
}

#[test]
fn a_failed_email_is_reported_and_the_rest_still_go() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), sam(), lee()], None);
    let mailer = RefusesOne {
        address: "Sam Example <sam@cedar.test>",
        error: || NigelError::MailRefused("mailgun 500: boom".into()),
        rest: FakeMailer::default(),
    };
    let report = withdraw_and_notify(&conn, id, &words(None, None), Ok(&mailer));
    assert_eq!(
        emails(&report),
        [
            "Pat Example <pat@cedar.test>",
            "Lee Example <lee@cedar.test>"
        ]
    );
    assert_eq!(report.not_emailed.len(), 1);
    assert_eq!(report.not_emailed[0].addressee.email, "sam@cedar.test");
    assert_eq!(report.not_emailed[0].reason, "mailgun 500: boom");
    assert!(!report.not_emailed[0].unconfirmed);
    assert_eq!(
        crate::documents::store::get_document(&conn, id)
            .unwrap()
            .status,
        DocumentStatus::Withdrawn,
        "a failed email never undoes the withdrawal"
    );
}

#[test]
fn a_timed_out_email_is_unconfirmed_rather_than_not_sent() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat()], None);
    let mailer = RefusesOne {
        address: "Pat Example <pat@cedar.test>",
        error: || NigelError::Other("mailgun request: operation timed out".into()),
        rest: FakeMailer::default(),
    };
    let report = withdraw_and_notify(&conn, id, &words(None, None), Ok(&mailer));
    assert!(report.not_emailed[0].unconfirmed);
    assert!(report.lines()[0].starts_with("Warning: it is not confirmed that Pat Example"));
}

#[test]
fn with_no_mailer_everyone_is_reported_as_not_emailed() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), lee()], None);
    let unavailable = Unavailable {
        service: "Mailgun",
        keys: DOCUMENT_MAILER_KEYS,
        state: UnavailableState::NotConfigured,
    };
    let report =
        withdraw_and_notify::<FakeMailer>(&conn, id, &words(None, None), Err(&unavailable));
    assert!(report.emailed.is_empty());
    assert_eq!(
        report
            .not_emailed
            .iter()
            .map(|n| n.addressee.email.as_str())
            .collect::<Vec<_>>(),
        ["pat@cedar.test", "lee@cedar.test"]
    );
    assert!(
        report.not_emailed[0].reason.contains("Mailgun"),
        "{}",
        report.not_emailed[0].reason
    );
}

#[test]
fn the_people_emailed_are_the_people_read_before_the_withdrawal() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat()], None);
    let shown = withdrawal_audience(&conn, id).unwrap();
    // Revised and sent to someone else while the confirmation was open.
    add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-08").unwrap();
    let kim = NewRecipient {
        role: RecipientRole::Signer,
        name: "Kim Example".into(),
        email: "kim@cedar.test".into(),
    };
    send_document(
        &conn,
        id,
        &[kim],
        &SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: None,
            today: "2026-10-08",
            greeting: None,
            expected_checksum: None,
        },
        &FakeDocumentPublisher::default(),
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    )
    .unwrap();
    let now = withdrawal_addressees(&conn, id).unwrap();
    let shown_emails: Vec<String> = shown
        .as_ref()
        .unwrap()
        .addressees()
        .into_iter()
        .map(|a| a.email)
        .collect();
    let refused = crate::invoicing::cancellation::ensure_shown(&shown_emails, &now).unwrap_err();
    assert!(refused.to_string().contains("Kim Example"), "{refused}");
}

#[test]
fn two_withdrawals_at_once_leave_only_one_to_email() {
    for _ in 0..20 {
        let (dir, conn) = test_conn();
        let id = sent_to(&conn, dir.path(), &[pat()], None);
        let path = dir.path().join("t.db");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, barrier) = (path.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let conn = crate::db::get_connection(&path).unwrap();
                    barrier.wait();
                    withdraw_with_teardown(
                        &conn,
                        id,
                        "2026-10-12",
                        "Initech",
                        Some(&FakeDocumentPublisher::default()),
                        Some(&FakeResponseSource::default()),
                    )
                    .is_ok()
                })
            })
            .collect();
        let succeeded = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(succeeded, 1);
    }
}

#[test]
fn an_acceptance_waiting_online_refuses_the_withdrawal_once_fetched() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    let document = get_document(&conn, id).unwrap();
    let version = latest_sent_version(&conn, id).unwrap().unwrap();
    let signer = recipients(&conn, version.id).unwrap().remove(0);
    source.put_response(
        &document.token,
        1,
        &signer.token,
        DocumentResponse {
            action: ResponseAction::Accept,
            version: 1,
            checksum: version.checksum.clone(),
            recipient_token: signer.token.clone(),
            typed_name: Some("Pat Example".into()),
            title: None,
            consent: Some(true),
            note: None,
            received_at: "2026-10-06T17:04:11Z".into(),
            ip: None,
            user_agent: None,
        },
    );
    let err =
        check_before_withdrawal(&conn, id, "Initech", Some(&source), Some(&publisher)).unwrap_err();
    assert!(matches!(err, NigelError::Conflict { .. }), "{err}");
    assert_eq!(
        crate::documents::store::get_document(&conn, id)
            .unwrap()
            .status,
        DocumentStatus::Accepted,
        "the acceptance is recorded, not lost"
    );
}

#[test]
fn responses_that_cannot_be_fetched_are_unchecked_and_the_email_says_so() {
    let (dir, conn) = test_conn();
    let (id, publisher, _) = sent_document_with_fakes(&conn, dir.path());
    let failing = FakeResponseSource {
        fail_fetch: true,
        ..FakeResponseSource::default()
    };
    let check =
        check_before_withdrawal(&conn, id, "Initech", Some(&failing), Some(&publisher)).unwrap();
    assert!(matches!(check, ResponseCheck::Unchecked(_)), "{check:?}");
    assert_eq!(
        check_before_withdrawal::<FakeResponseSource, FakeDocumentPublisher>(
            &conn, id, "Initech", None, None
        )
        .unwrap(),
        ResponseCheck::Unchecked("the response store is not configured".into())
    );
    let refusal = responses_unchecked(
        id,
        "r2 down",
        "pass --skip-response-check to withdraw it anyway",
    );
    assert!(refusal.to_string().contains("--skip-response-check"));

    let mailer = FakeMailer::default();
    withdraw_and_notify(
        &conn,
        id,
        &WithdrawalWords {
            responses_checked: false,
            ..words(None, None)
        },
        Ok(&mailer),
    );
    let sent = mailer.sent.borrow();
    assert!(
        sent[0].text.contains(RESPONSES_UNCHECKED_LINE),
        "{}",
        sent[0].text
    );
    assert!(
        sent[0].text.contains("so it will not be signed."),
        "the approved sentence stays: {}",
        sent[0].text
    );
}

/// A response to version 1, as the Worker writes it.
fn response(
    version: &crate::documents::model::DocumentVersion,
    recipient_token: &str,
    action: ResponseAction,
    at: &str,
) -> DocumentResponse {
    let accept = matches!(action, ResponseAction::Accept);
    DocumentResponse {
        action,
        version: version.number,
        checksum: version.checksum.clone(),
        recipient_token: recipient_token.into(),
        typed_name: accept.then(|| "Pat Example".into()),
        title: None,
        consent: accept.then_some(true),
        note: (!accept).then(|| "Move the start date".into()),
        received_at: at.into(),
        ip: None,
        user_agent: None,
    }
}

#[test]
fn a_response_that_cannot_be_recorded_refuses_unless_told_to_go_ahead() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    let document = get_document(&conn, id).unwrap();
    let version = latest_sent_version(&conn, id).unwrap().unwrap();
    let people = recipients(&conn, version.id).unwrap();
    source.put_response(
        &document.token,
        1,
        &people[1].token,
        response(
            &version,
            &people[1].token,
            ResponseAction::RequestChanges,
            "2026-10-06T10:00:00Z",
        ),
    );
    source.put_response(
        &document.token,
        1,
        &people[0].token,
        response(
            &version,
            &people[0].token,
            ResponseAction::Accept,
            "2026-10-06T10:05:00Z",
        ),
    );
    let check =
        check_before_withdrawal(&conn, id, "Initech", Some(&source), Some(&publisher)).unwrap();
    let ResponseCheck::Unrecorded(lines) = &check else {
        panic!("expected the acceptance to be named as not recorded: {check:?}");
    };
    assert!(lines.iter().any(|l| l.contains("Pat Example")), "{lines:?}");
    assert!(!check.checked());
    assert!(check.caution().unwrap().contains("could not record"));

    let refused = check
        .clone()
        .or_refuse(
            id,
            false,
            "pass --skip-response-check to withdraw it anyway",
        )
        .unwrap_err();
    assert!(refused.to_string().contains("Pat Example"), "{refused}");
    assert!(
        refused.to_string().contains("--skip-response-check"),
        "{refused}"
    );
    assert_eq!(check.clone().or_refuse(id, true, "").unwrap(), check);
}

#[test]
fn a_change_request_found_by_the_check_is_recorded_and_said() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    crate::documents::testing::respond_online(
        &conn,
        &source,
        id,
        0,
        ResponseAction::RequestChanges,
        "2026-10-06T10:00:00Z",
    );
    let check =
        check_before_withdrawal(&conn, id, "Initech", Some(&source), Some(&publisher)).unwrap();
    assert!(check.checked(), "{check:?}");
    let said = check.recorded();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("Recorded while checking the responses: Pat Example"),
        "{said:?}"
    );
    assert_eq!(
        get_document(&conn, id).unwrap().status,
        DocumentStatus::ChangesRequested
    );
}

#[test]
fn a_signature_on_a_version_since_revised_is_still_checked() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    let document = get_document(&conn, id).unwrap();
    let version = latest_sent_version(&conn, id).unwrap().unwrap();
    let signer = recipients(&conn, version.id).unwrap().remove(0);
    source.put_response(
        &document.token,
        1,
        &signer.token,
        response(
            &version,
            &signer.token,
            ResponseAction::Accept,
            "2026-10-06T10:05:00Z",
        ),
    );
    add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-08").unwrap();
    assert_eq!(
        crate::documents::status::document_status(&conn, id).unwrap(),
        DocumentStatus::Draft
    );
    let outcome = check_before_withdrawal(&conn, id, "Initech", Some(&source), Some(&publisher))
        .and_then(|check| check.or_refuse(id, false, "pass --skip-response-check"));
    assert!(
        outcome.is_err(),
        "the signature on version 1 stops the withdrawal: {outcome:?}"
    );
}

#[test]
fn a_draft_needs_no_response_check() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Draft",
    );
    assert_eq!(
        check_before_withdrawal::<FakeResponseSource, FakeDocumentPublisher>(
            &conn, id, "Initech", None, None
        )
        .unwrap(),
        ResponseCheck::NotNeeded
    );
}

#[test]
fn the_note_goes_in_as_written_and_a_template_without_it_is_named_first() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), lee()], None);
    let mailer = FakeMailer::default();
    withdraw_and_notify(
        &conn,
        id,
        &words(None, Some("Call ${companyName}")),
        Ok(&mailer),
    );
    for mail in mailer.sent.borrow().iter() {
        assert!(mail.text.contains("Call ${companyName}"), "{}", mail.text);
    }

    assert_eq!(
        note_caution(
            &conn,
            &[EmailKind::DocumentWithdrawn, EmailKind::CcWithdrawn]
        ),
        None
    );
    save(
        &conn,
        EmailKind::CcWithdrawn,
        "Withdrawn: ${documentTitle}",
        "${greeting}\n\nWe have withdrawn ${documentTitle}.\n\n${ccLink}\n\n${signOff}",
    )
    .unwrap();
    let caution = note_caution(
        &conn,
        &[EmailKind::DocumentWithdrawn, EmailKind::CcWithdrawn],
    )
    .unwrap();
    assert!(caution.contains("has no ${note}"), "{caution}");
    assert!(
        caution.contains(EmailKind::CcWithdrawn.label()),
        "{caution}"
    );
}

#[test]
fn a_signature_found_after_an_unchecked_withdrawal_leaves_it_withdrawn() {
    let (dir, conn) = test_conn();
    let (id, publisher, source) = sent_document_with_fakes(&conn, dir.path());
    let unreachable = FakeResponseSource {
        fail_fetch: true,
        ..FakeResponseSource::default()
    };
    let check = check_before_withdrawal(&conn, id, "Initech", Some(&unreachable), Some(&publisher))
        .unwrap();
    assert!(matches!(check, ResponseCheck::Unchecked(_)), "{check:?}");
    withdraw_with_teardown(
        &conn,
        id,
        "2026-10-12",
        "Initech",
        Some(&publisher),
        Some(&source),
    )
    .unwrap();
    crate::documents::testing::respond_online(
        &conn,
        &source,
        id,
        0,
        ResponseAction::Accept,
        "2026-10-11T09:30:00Z",
    );
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |row| row.get(0)).unwrap() };
    let notices = count("SELECT COUNT(*) FROM operator_notices");
    let published = publisher.objects.borrow().len();

    let run =
        crate::documents::sync::sync_documents(&conn, "Initech", &source, Some(&publisher), None)
            .unwrap();
    assert_eq!(
        run.documents_checked, 0,
        "sync passes a withdrawn document by"
    );
    let line =
        crate::documents::sync::sync_document(&conn, id, "Initech", &source, Some(&publisher))
            .unwrap();
    assert!(line.recorded.is_empty(), "{:?}", line.recorded);
    assert_eq!(line.refused.len(), 1, "{:?}", line.refused);
    assert!(
        crate::documents::record::record_countersign(&conn, id, "Sam Example", None, "2026-10-13")
            .is_err(),
        "a withdrawn document cannot be countersigned into a signed copy"
    );

    assert_eq!(
        get_document(&conn, id).unwrap().status,
        DocumentStatus::Withdrawn
    );
    assert_eq!(count("SELECT COUNT(*) FROM document_signatures"), 0);
    assert_eq!(
        count("SELECT COUNT(*) FROM operator_notices"),
        notices,
        "nobody is told it was accepted"
    );
    assert_eq!(
        publisher.objects.borrow().len(),
        published,
        "nothing is published, so no signed copy goes out"
    );
}
