use super::*;
use crate::documents::lifecycle::withdraw_with_teardown;
use crate::documents::model::{DocumentStatus, NewRecipient};
use crate::documents::record::add_version;
use crate::documents::send::{send_document, SendContext};
use crate::documents::testing::{
    fixture_pdf, pat, sam, seed_client, seed_document, test_conn, FakeDocumentPublisher,
    FakeMailer, FakeResponseSource,
};
use crate::invoicing::gateway::UnavailableState;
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

fn withdraw(conn: &Connection, id: i64) {
    withdraw_with_teardown(
        conn,
        id,
        "2026-10-12",
        "Initech",
        Some(&FakeDocumentPublisher::default()),
        Some(&FakeResponseSource::default()),
    )
    .unwrap();
}

/// Refuses one address and delivers the rest.
struct RefusesOne {
    address: &'static str,
    rest: FakeMailer,
}

impl Mailer for RefusesOne {
    fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
        if mail.to == self.address {
            return Err(crate::error::NigelError::Other("mailgun 500: boom".into()));
        }
        self.rest.send(mail)
    }
}

fn words<'a>(greeting: Option<&'a str>, note: Option<&'a str>) -> WithdrawalWords<'a> {
    WithdrawalWords {
        company: "Initech",
        greeting,
        note,
    }
}

fn emails(report: &CancellationEmails) -> Vec<String> {
    report.emailed.iter().map(Addressee::address).collect()
}

#[test]
fn the_signer_collaborator_and_cc_are_each_emailed_after_the_withdrawal_is_saved() {
    let (dir, conn) = test_conn();
    let id = sent_to(
        &conn,
        dir.path(),
        &[pat(), sam(), lee()],
        Some("Hi ${firstName},"),
    );
    assert_eq!(
        withdrawal_audience(&conn, id)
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
    let greeting = withdrawal_greeting(&conn, id, None).unwrap();
    assert_eq!(greeting.as_deref(), Some("Hi ${firstName},"));
    withdraw(&conn, id);

    let mailer = FakeMailer::default();
    let report = notify_withdrawal(
        &conn,
        id,
        &words(
            greeting.as_deref(),
            Some("A corrected version will follow."),
        ),
        Some(&FakeDocumentPublisher::default()),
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
fn a_draft_that_never_went_out_emails_nobody() {
    let (dir, conn) = test_conn();
    let id = seed_document(
        &conn,
        dir.path(),
        seed_client(&conn, "Cedar Systems"),
        "Draft",
    );
    assert!(withdrawal_audience(&conn, id).unwrap().is_empty());
    withdraw(&conn, id);
    let mailer = FakeMailer::default();
    let report = notify_withdrawal(
        &conn,
        id,
        &words(None, None),
        Some(&FakeDocumentPublisher::default()),
        Ok(&mailer),
    );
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
    withdraw(&conn, id);
    let mailer = FakeMailer::default();
    let report = notify_withdrawal(
        &conn,
        id,
        &words(None, None),
        Some(&FakeDocumentPublisher::default()),
        Ok(&mailer),
    );
    assert_eq!(
        emails(&report),
        [
            "Pat Example <pat@cedar.test>",
            "Lee Example <lee@cedar.test>"
        ]
    );
    assert!(
        mailer.sent.borrow()[0]
            .text
            .starts_with("Hello Pat Example,"),
        "no greeting saved anywhere greets by name"
    );
}

#[test]
fn a_failed_email_is_reported_and_the_rest_still_go() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), sam(), lee()], None);
    withdraw(&conn, id);
    let mailer = RefusesOne {
        address: "Sam Example <sam@cedar.test>",
        rest: FakeMailer::default(),
    };
    let report = notify_withdrawal(
        &conn,
        id,
        &words(None, None),
        Some(&FakeDocumentPublisher::default()),
        Ok(&mailer),
    );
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
    assert_eq!(
        crate::documents::store::get_document(&conn, id)
            .unwrap()
            .status,
        DocumentStatus::Withdrawn,
        "a failed email never undoes the withdrawal"
    );
}

#[test]
fn with_no_mailer_everyone_is_reported_as_not_emailed() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat(), lee()], None);
    withdraw(&conn, id);
    let unavailable = Unavailable {
        service: "Mailgun",
        keys: DOCUMENT_MAILER_KEYS,
        state: UnavailableState::NotConfigured,
    };
    let report = notify_withdrawal::<FakeDocumentPublisher, FakeMailer>(
        &conn,
        id,
        &words(None, None),
        None,
        Err(&unavailable),
    );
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
fn a_requested_greeting_replaces_the_sent_one_and_an_empty_one_drops_it() {
    let (dir, conn) = test_conn();
    let id = sent_to(&conn, dir.path(), &[pat()], Some("Hi ${firstName},"));
    assert_eq!(
        withdrawal_greeting(&conn, id, Some("Dear ${fullName},"))
            .unwrap()
            .as_deref(),
        Some("Dear ${fullName},")
    );
    assert_eq!(withdrawal_greeting(&conn, id, Some("")).unwrap(), None);
}
