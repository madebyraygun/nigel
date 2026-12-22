use super::*;
use crate::invoicing::email_templates::save;
use std::cell::RefCell;

/// Every part of `kind` saved as its own default text: what the template
/// path renders when nothing was changed.
fn defaults(kind: EmailKind) -> SavedTemplate {
    SavedTemplate {
        subject: Some(kind.default_subject().to_string()),
        body: Some(kind.default_body().to_string()),
    }
}

fn invoice_fixture(notes: Option<&str>, terms: Option<&str>, due: Option<&str>) -> Invoice {
    let (invoice, _) = sample_invoice();
    Invoice {
        notes: notes.map(str::to_string),
        terms: terms.map(str::to_string),
        due_date: due.map(str::to_string),
        ..invoice
    }
}

#[test]
fn the_default_invoice_template_reads_exactly_as_the_built_in_email() {
    let (_, items) = sample_invoice();
    for invoice in [
        invoice_fixture(Some("Thanks, Acme."), Some("Net 30"), Some("2026-12-02")),
        invoice_fixture(None, Some("Net 30.\nLate fee 1.5%/mo."), Some("2026-12-02")),
        invoice_fixture(None, None, None),
    ] {
        for paid in [0.0, 400.0] {
            for payment in ["", "Bank: Example Bank\nRouting 000000000"] {
                for greeting in [None, Some("Hi ${firstName}, invoice ${invoiceNumber}.")] {
                    for sign_off in [None, Some("Thanks,\nInitech")] {
                        for recipient in [Some("Pat Example"), None] {
                            let money = MoneySummary::of(&invoice, paid);
                            let email = InvoiceEmail {
                                invoice: &invoice,
                                items: &items,
                                money: &money,
                                payment_instructions: payment,
                                company: "Initech",
                                client_name: "Cedar Systems",
                                recipient_name: recipient,
                                page_url: "https://pay.example/i/tok/index.html",
                                greeting,
                                sign_off,
                            };
                            assert_eq!(
                                invoice_email(&defaults(EmailKind::Invoice), &email),
                                invoice_email(&SavedTemplate::default(), &email),
                                "{invoice:?} {paid} {payment:?} {greeting:?} {sign_off:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn the_default_reminder_template_reads_exactly_as_the_built_in_email_either_side_of_the_due_date() {
    for due in [Some("2026-12-02"), None] {
        let invoice = invoice_fixture(None, None, due);
        for days in [-3, -1, 0, 1, 12] {
            for greeting in [None, Some("Hi ${firstName}, you are ${dueStatus}.")] {
                for sign_off in [None, Some("Thanks,\nInitech")] {
                    let money = MoneySummary::of(&invoice, 100.0);
                    let wording = ReminderWording {
                        greeting: greeting.map(str::to_string),
                        sign_off: sign_off.map(str::to_string),
                    };
                    let email = ReminderEmail {
                        invoice: &invoice,
                        money: &money,
                        days_past_due: days,
                        company: "Initech",
                        client_name: "Cedar Systems",
                        recipient_name: None,
                        page_url: "https://pay.example/i/tok/index.html",
                        wording: &wording,
                    };
                    assert_eq!(
                        reminder_email(&defaults(EmailKind::Reminder), &email),
                        reminder_email(&SavedTemplate::default(), &email),
                        "{due:?} {days} {greeting:?} {sign_off:?}"
                    );
                }
            }
        }
    }
}

fn ctx<'a>(cc: &'a [Copied], signer: &'a str) -> PageContext<'a> {
    PageContext {
        company: "Initech",
        client_name: "Cedar Systems",
        kind: "proposal",
        title: "Website rebuild",
        token: "doc",
        version: 2,
        checksum: "",
        pdf_href: "",
        logo_src: None,
        signer,
        cc,
    }
}

#[test]
fn the_default_document_templates_read_exactly_as_the_built_in_emails() {
    let copied = [
        Copied {
            name: "Sam Example".into(),
            email: "sam@cedar.example".into(),
        },
        Copied {
            name: String::new(),
            email: "ops@cedar.example".into(),
        },
    ];
    let defaults = DocumentTemplates {
        signer: defaults(EmailKind::DocumentSigner),
        collaborator: defaults(EmailKind::DocumentCollaborator),
        cc: defaults(EmailKind::DocumentCc),
    };
    for cc in [&copied[..], &[]] {
        for signer in ["Pat Example", ""] {
            for role in [
                RecipientRole::Signer,
                RecipientRole::Collaborator,
                RecipientRole::Cc,
            ] {
                for greeting in [None, Some("Hi ${firstName}, here is ${documentTitle}.")] {
                    for sign_off in [None, Some("Thanks,\nInitech")] {
                        let page = ctx(cc, signer);
                        let recipient = PageRecipient {
                            token: "r",
                            role,
                            name: "Pat Example",
                        };
                        let url = "https://docs.example/d/doc/r/index.html";
                        assert_eq!(
                            document_email(&defaults, &page, &recipient, url, greeting, sign_off),
                            document_email(
                                &DocumentTemplates::default(),
                                &page,
                                &recipient,
                                url,
                                greeting,
                                sign_off
                            ),
                            "{role:?} {signer:?} {greeting:?} {sign_off:?} {}",
                            cc.len()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_default_closing_and_signed_templates_read_exactly_as_the_built_in_emails() {
    let lines = [
        "Accepted by Pat Example, on behalf of Cedar Systems, on 2026-11-20.".to_string(),
        "Countersigned by Jo Example on 2026-11-21.".to_string(),
    ];
    for url in [Some("https://docs.example/d/doc/r/index.html"), None] {
        for sign_off in [None, Some("Thanks,\nInitech")] {
            for (closing, note) in [
                (CcClosing::Declined, None),
                (CcClosing::Withdrawn, None),
                (
                    CcClosing::Withdrawn,
                    Some("A corrected version will follow."),
                ),
            ] {
                let email = CcClosingEmail {
                    closing,
                    name: "Sam Example",
                    company: "Initech",
                    client_name: "Cedar Systems",
                    title: "Website rebuild",
                    version: 2,
                    url,
                    sign_off,
                    note,
                };
                assert_eq!(
                    cc_closing_email(&defaults(closing_kind(closing)), &email),
                    cc_closing_email(&SavedTemplate::default(), &email),
                    "{closing:?} {url:?} {sign_off:?} {note:?}"
                );
            }
            for attached in [
                Attached::ExecutedCopy,
                Attached::SignedAndRecord,
                Attached::SignedOnly,
            ] {
                for signed_by in [&lines[..], &[]] {
                    let email = SignedEmail {
                        name: "Pat Example",
                        company: "Initech",
                        client_name: "Cedar Systems",
                        title: "Website rebuild",
                        version: 2,
                        signed_by,
                        url,
                        attached,
                        sign_off,
                    };
                    assert_eq!(
                        signed_email(&defaults(EmailKind::Signed), &email),
                        signed_email(&SavedTemplate::default(), &email),
                        "{attached:?} {url:?} {sign_off:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn with_nothing_saved_the_invoice_email_is_todays_email_byte_for_byte() {
    let (invoice, items) = sample_invoice();
    let money = MoneySummary::of(&invoice, 0.0);
    let composed = invoice_email(
        &SavedTemplate::default(),
        &InvoiceEmail {
            invoice: &invoice,
            items: &items,
            money: &money,
            payment_instructions: "",
            company: "Initech",
            client_name: "Cedar Systems",
            recipient_name: Some("Pat Example"),
            page_url: "https://pay.example/p",
            greeting: Some("Hi ${firstName},"),
            sign_off: Some("Thanks,\nInitech"),
        },
    );
    assert_eq!(composed.subject, "Invoice #1001 from Initech");
    assert_eq!(
        composed.body,
        "Hi Pat,\n\n\
         Invoice #1001 from Initech\n\n\
         Invoice ID: 1001\nIssue Date: 2026-11-02\nDue Date: 2026-12-02 (Net 30)\n\n\
         Website maintenance  1 x $1,200.00  $1,200.00\nHosting  3 x $50.00  $150.00\n\n\
         Total: $1,350.00\n\n\
         Pay now: https://pay.example/p\n\n\
         Notes:\nThanks for your business.\n\n\
         The invoice is also attached as a PDF.\n\n\
         Thanks,\nInitech"
    );
}

#[test]
fn with_nothing_saved_the_document_email_is_todays_email_byte_for_byte() {
    let cc = [Copied {
        name: "Sam Example".into(),
        email: "sam@cedar.example".into(),
    }];
    let composed = document_email(
        &DocumentTemplates::default(),
        &ctx(&cc, "Pat Example"),
        &PageRecipient {
            token: "r",
            role: RecipientRole::Signer,
            name: "Pat Example",
        },
        "https://docs.example/r",
        None,
        Some("Thanks,\nInitech"),
    );
    assert_eq!(
        composed.subject,
        "Please review and sign: Website rebuild for Initech"
    );
    assert_eq!(
        composed.body,
        "Hello Pat Example,\n\n\
         Please review the attached document and respond using the link below.\n\n\
         Website rebuild (version 2)\nCc: Sam Example <sam@cedar.example>\n\
         https://docs.example/r\n\nThanks,\nInitech\n"
    );
}

#[test]
fn an_edited_template_fills_every_placeholder_and_a_missing_name_reads_as_the_client() {
    let invoice = invoice_fixture(None, None, Some("2026-12-02"));
    let money = MoneySummary::of(&invoice, 0.0);
    let wording = ReminderWording {
        greeting: None,
        sign_off: Some("Thanks,\nInitech".into()),
    };
    let template = SavedTemplate {
        subject: Some("${companyName}: invoice ${invoiceNumber} is ${dueStatus}".into()),
        body: Some(
            "Hi ${firstName} (${fullName}, ${clientName}),\n\n${amountDue} was due ${dueDate}, \
             ${daysOverdue} days ago.\n${dueSummary}\n\n${greeting}\n\nPay: ${payLink}\n\n${signOff}"
                .into(),
        ),
    };
    let composed = reminder_email(
        &template,
        &ReminderEmail {
            invoice: &invoice,
            money: &money,
            days_past_due: 2,
            company: "Initech",
            client_name: "Cedar Systems",
            recipient_name: None,
            page_url: "https://pay.example/p",
            wording: &wording,
        },
    );
    assert_eq!(composed.subject, "Initech: invoice 1001 is 2 days overdue");
    assert_eq!(
        composed.body,
        "Hi Cedar Systems (Cedar Systems, Cedar Systems),\n\n$1,350.00 was due 2026-12-02, \
         2 days ago.\nInvoice 1001 was due 2026-12-02 \u{2014} 2 days ago.\n\n\
         Pay: https://pay.example/p\n\nThanks,\nInitech"
    );
}

#[test]
fn every_email_kind_renders_an_edited_template() {
    let template = |kind: EmailKind| SavedTemplate {
        subject: Some("Edited ${firstName}".into()),
        body: Some(format!(
            "Edited for ${{firstName}}.{}",
            kind.required()
                .iter()
                .map(|r| format!(" ${{{r}}}"))
                .collect::<String>()
        )),
    };
    let (_dir, conn) = test_conn();
    for kind in EmailKind::ALL {
        let preview = sample(&conn, kind, &template(kind)).unwrap();
        let expected = if kind == EmailKind::Reminder { 2 } else { 1 };
        assert_eq!(preview.emails.len(), expected, "{kind:?}");
        for email in &preview.emails {
            assert!(
                email.subject.starts_with("Edited "),
                "{kind:?} {}",
                email.subject
            );
            assert!(
                email.body.starts_with("Edited for "),
                "{kind:?} {}",
                email.body
            );
            if !kind.required().is_empty() {
                assert!(
                    email.body.contains(PREVIEW_LINK_PLACEHOLDER),
                    "{kind:?} {}",
                    email.body
                );
            }
        }
        let default = sample(&conn, kind, &SavedTemplate::default()).unwrap();
        assert!(!default.emails[0].body.contains("${"), "{kind:?}");
        assert!(!default.emails[0].to.is_empty());
    }
}

fn test_conn() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = crate::db::get_connection(&dir.path().join("t.db")).unwrap();
    crate::db::init_db(&conn).unwrap();
    (dir, conn)
}

/// To, cc, subject and body of one sent email.
type Sent = (String, Vec<String>, String, String);

#[derive(Default)]
struct Recorder(RefCell<Vec<Sent>>);

impl Mailer for Recorder {
    fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
        self.0.borrow_mut().push((
            mail.to.to_string(),
            mail.cc.to_vec(),
            mail.subject.to_string(),
            mail.text.to_string(),
        ));
        Ok(())
    }
}

#[test]
fn a_test_goes_to_the_operator_alone_and_says_it_is_a_test() {
    let (_dir, conn) = test_conn();
    save(
        &conn,
        EmailKind::Invoice,
        "Bill ${invoiceNumber}",
        "Hi ${firstName}: ${payLink}",
    )
    .unwrap();
    let mailer = Recorder::default();
    let template = SavedTemplate::load(&conn, EmailKind::Invoice).unwrap();
    let sent = send_test(
        &conn,
        EmailKind::Invoice,
        &template,
        " owner@initech.example ",
        &mailer,
    )
    .unwrap();
    let recorded = mailer.0.borrow();
    let [(to, cc, subject, body)] = &recorded[..] else {
        panic!("one message, got {}", recorded.len());
    };
    assert_eq!(to, "owner@initech.example");
    assert!(cc.is_empty());
    assert_eq!(subject, "[Test] Bill 1001");
    assert!(
        body.starts_with("This is a test of your \u{201c}Invoice\u{201d} email"),
        "{body}"
    );
    assert!(body.ends_with("Hi Pat: [link created when sent]"), "{body}");
    assert!(!body.contains(SAMPLE_ADDRESS) && !to.contains(SAMPLE_ADDRESS));
    assert_eq!(sent.to, "owner@initech.example");

    for bad in [
        "",
        "   ",
        "not-an-address",
        "a@b.example\r\nBcc: x@y.example",
    ] {
        assert!(
            send_test(&conn, EmailKind::Invoice, &template, bad, &mailer).is_err(),
            "{bad:?}"
        );
    }
    assert_eq!(mailer.0.borrow().len(), 1, "a refused test sends nothing");
}

#[test]
fn the_reminder_sample_shows_the_heads_up_and_the_overdue_chase() {
    let (_dir, conn) = test_conn();
    let template = SavedTemplate {
        subject: Some("Invoice ${invoiceNumber} is ${dueStatus}".into()),
        body: None,
    };
    let preview = sample(&conn, EmailKind::Reminder, &template).unwrap();
    let labels: Vec<_> = preview.emails.iter().map(|e| e.label.as_deref()).collect();
    assert_eq!(
        labels,
        [Some("3 days before the due date"), Some("3 days overdue")]
    );
    assert_eq!(preview.emails[0].subject, "Invoice 1001 is due in 3 days");
    assert_eq!(preview.emails[1].subject, "Invoice 1001 is 3 days overdue");
    assert_ne!(preview.emails[0].body, preview.emails[1].body);
    let json = serde_json::to_value(&preview).unwrap();
    assert_eq!(json["emails"][0]["label"], "3 days before the due date");
    let invoice = sample(&conn, EmailKind::Invoice, &SavedTemplate::default()).unwrap();
    assert!(serde_json::to_value(&invoice).unwrap()["emails"][0]
        .get("label")
        .is_none());
}

#[test]
fn a_send_notes_when_the_saved_subject_filled_to_nothing() {
    let (mut invoice, items) = sample_invoice();
    invoice.due_date = None;
    let money = MoneySummary::of(&invoice, 0.0);
    let email = |template: &SavedTemplate| {
        invoice_email(
            template,
            &InvoiceEmail {
                invoice: &invoice,
                items: &items,
                money: &money,
                payment_instructions: "",
                company: "Initech",
                client_name: "Cedar Systems",
                recipient_name: None,
                page_url: "https://pay.example/p",
                greeting: None,
                sign_off: None,
            },
        )
    };
    let built_in = email(&SavedTemplate::default());
    assert_eq!(built_in.note, None);
    let composed = email(&SavedTemplate {
        subject: Some("${dueDate}".into()),
        body: None,
    });
    assert_eq!(composed.subject, built_in.subject);
    assert_eq!(
        composed.note.as_deref(),
        Some(subject_fallback_note(EmailKind::Invoice).as_str())
    );
}

fn withdrawn(greeting: Option<&'static str>, note: Option<&'static str>) -> Composed {
    document_withdrawn_email(
        &SavedTemplate::default(),
        &DocumentWithdrawnEmail {
            company: "Initech",
            client_name: "Cedar Systems",
            title: "Website rebuild",
            version: 2,
            sent_on: "2026-11-12",
            name: "Pat Example",
            greeting,
            sign_off: Some("Thanks,\nInitech"),
            note,
            responses_checked: true,
        },
    )
}

#[test]
fn the_withdrawn_email_names_the_document_and_carries_the_note_only_when_there_is_one() {
    let email = withdrawn(None, Some("A corrected version will follow."));
    assert_eq!(email.subject, "Withdrawn: Website rebuild for Initech");
    assert_eq!(
        email.body,
        "Hello Pat Example,\n\nInitech has withdrawn Website rebuild (version 2), which was sent to you on November 12, 2026, so it will not be signed. There is nothing more for you to do.\n\nA corrected version will follow.\n\nThanks,\nInitech\n"
    );
    assert_eq!(
        withdrawn(Some("Hi ${firstName},"), None).body,
        "Hi Pat,\n\nInitech has withdrawn Website rebuild (version 2), which was sent to you on November 12, 2026, so it will not be signed. There is nothing more for you to do.\n\nThanks,\nInitech\n"
    );
    assert_eq!(
        withdrawn(Some(""), None).body,
        "Initech has withdrawn Website rebuild (version 2), which was sent to you on November 12, 2026, so it will not be signed. There is nothing more for you to do.\n\nThanks,\nInitech\n",
        "an empty greeting opens with none"
    );
}

#[test]
fn a_withdrawn_email_whose_responses_were_not_checked_says_what_becomes_of_one() {
    let email = document_withdrawn_email(
        &SavedTemplate::default(),
        &DocumentWithdrawnEmail {
            company: "Initech",
            client_name: "Cedar Systems",
            title: "Website rebuild",
            version: 1,
            sent_on: "2026-11-12",
            name: "Pat Example",
            greeting: None,
            sign_off: None,
            note: None,
            responses_checked: false,
        },
    );
    assert_eq!(
        email.body,
        "Hello Pat Example,\n\nInitech has withdrawn Website rebuild, which was sent to you on November 12, 2026, so it will not be signed. There is nothing more for you to do.\n\nIf you had already signed it or replied, that response will not go ahead.\n"
    );
}

fn voided(pay_link: PayLinkState, note: Option<&'static str>) -> Composed {
    voided_with(pay_link, true, Some("Hi ${firstName},"), note)
}

fn voided_with(
    pay_link: PayLinkState,
    payments_checked: bool,
    greeting: Option<&'static str>,
    note: Option<&'static str>,
) -> Composed {
    let invoice = invoice_fixture(None, None, Some("2026-12-02"));
    invoice_voided_email(
        &SavedTemplate::default(),
        &InvoiceVoidedEmail {
            invoice: &invoice,
            company: "Initech",
            client_name: "Cedar Systems",
            recipient_name: Some("Pat Example"),
            sent_on: "2026-11-02",
            pay_link,
            payments_checked,
            greeting,
            sign_off: Some("Thanks,\nInitech"),
            note,
        },
    )
}

#[test]
fn the_voided_email_opens_plainly_unless_a_greeting_is_given() {
    assert!(voided_with(PayLinkState::Off, true, None, None)
        .body
        .starts_with("Hello Pat Example,\n\nInvoice #1001"));
    assert!(voided_with(PayLinkState::Off, true, Some(""), None)
        .body
        .starts_with("Invoice #1001"));
}

#[test]
fn a_voided_email_whose_payments_were_not_checked_never_says_nothing_is_owed() {
    let body = voided_with(PayLinkState::StillLive, false, None, None).body;
    assert!(!body.contains("Nothing is owed"), "{body}");
    assert!(
        body.contains("has been cancelled. If you have already paid it, please reply to this email so we can put it right.\n\nPlease don't pay through the link in the earlier email."),
        "{body}"
    );
}

#[test]
fn the_voided_email_says_nothing_is_owed_and_only_claims_the_link_is_off_when_it_is() {
    let off = voided(PayLinkState::Off, Some("A corrected invoice will follow."));
    assert_eq!(off.subject, "Cancelled: invoice #1001 from Initech");
    assert_eq!(
        off.body,
        "Hi Pat,\n\nInvoice #1001 for $1,350.00, sent on November 2, 2026, has been cancelled. Nothing is owed on it.\n\nThe payment link has been turned off.\n\nA corrected invoice will follow.\n\nThanks,\nInitech"
    );
    let live = voided(PayLinkState::StillLive, None);
    assert!(
        live.body.contains("Nothing is owed on it.\n\nPlease don't pay through the link in the earlier email.\n\nThanks,"),
        "{}",
        live.body
    );
    assert!(!live.body.contains("turned off"), "{}", live.body);
    let none = voided(PayLinkState::None, None);
    assert!(
        none.body.contains("Nothing is owed on it.\n\nThanks,"),
        "{}",
        none.body
    );
}
