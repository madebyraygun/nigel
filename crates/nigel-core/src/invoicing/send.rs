use crate::invoicing::sent_to::{record_sent_to, SentRole, SentTo};
use rusqlite::Connection;
use serde::{Serialize, Serializer};

use crate::error::{NigelError, Result};
use crate::invoicing::client_emails::{invoice_email, Composed, InvoiceEmail};
use crate::invoicing::clients::get_client;
use crate::invoicing::email_templates::{EmailKind, SavedTemplate};
use crate::invoicing::gateway::{AssetPublisher, Mailer, PaymentGateway, INVOICE_ATTACHMENT};
use crate::invoicing::greeting::{
    saved_sign_off, EmailPreview, PreviewEmail, PreviewRole, PREVIEW_LINK_PLACEHOLDER,
};
use crate::invoicing::invoices::{
    ensure_not_void, get_invoice, mark_published, set_email_greeting, set_payment_link,
};
use crate::invoicing::logo;
use crate::invoicing::render::{
    invoice_figures, pay_button_for, render_with_logo, usable_logo, RenderedInvoice,
};
use crate::invoicing::render_html::Branding;
use crate::models::Client;

/// What a send that reaches the render step needs and a build without the `pdf`
/// feature cannot give it. A constant because the API answers this one failure
/// as `501 feature_disabled` while every other render failure is a `500`.
pub const PDF_REQUIRED_MESSAGE: &str = "PDF support not compiled in (build with --features pdf)";

/// The stages of a send, in execution order.
///
/// `Config` belongs to the caller — resolving the invoicing settings and
/// building the three clients happens before the orchestration is reachable —
/// and is named here so that the one failure vocabulary covers the whole
/// operation a user pressed one button for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendStep {
    Config,
    Load,
    Precheck,
    PaymentLink,
    Render,
    Publish,
    Email,
    Record,
}

impl SendStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Load => "load",
            Self::Precheck => "precheck",
            Self::PaymentLink => "payment_link",
            Self::Render => "render",
            Self::Publish => "publish",
            Self::Email => "email",
            Self::Record => "record",
        }
    }
}

/// How a step that did not fail turned out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    Ok,
    /// A resend: the Stripe payment link this invoice already carries is the one
    /// the client was given, so no second link is created.
    Reused,
}

impl StepOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Reused => "reused",
        }
    }
}

// Serialized through `as_str` rather than a derive, so the wire word and the
// word an error message carries cannot drift apart.
impl Serialize for SendStep {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl Serialize for StepOutcome {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// A send that went all the way through, with what each step did.
#[derive(Debug, Clone)]
pub struct SendOutcome {
    pub public_url: String,
    pub payment_link_url: Option<String>,
    /// The invoice's status once the send was recorded.
    pub status: String,
    pub steps: Vec<(SendStep, StepOutcome)>,
    /// What the send went ahead despite. A letterhead logo that could not be
    /// published beside the page is the only one today: the page falls back to
    /// carrying the image inline, which is a client's mail reader showing the
    /// business name instead of a mark — not a failed invoice. Data rather than
    /// a print, the way `VoidOutcome::warnings()` is, so a terminal, the TUI and
    /// a browser each render it where it can be read.
    pub warnings: Vec<String>,
}

/// A send that stopped, and where.
///
/// `email_sent` is the field a front end's wording turns on: every failure
/// before it is safe to retry, and a failure at `Record` after the mail went out
/// is not — the client already has the invoice.
#[derive(Debug)]
pub struct SendFailure {
    pub step: SendStep,
    pub completed: Vec<SendStep>,
    pub email_sent: bool,
    /// The invoice's status as it stands after the failure, or `None` when the
    /// invoice could not be read at all.
    pub invoice_status: Option<String>,
    pub source: NigelError,
}

/// The address a send needs, or the refusal both front ends print.
///
/// A missing address is a conflict rather than a plain error because it is a
/// fact about the client record that a screen can act on — over HTTP it becomes
/// a `409` naming the client, not a `500`.
pub fn require_email(client: &Client) -> Result<String> {
    client.email.clone().ok_or_else(|| NigelError::Conflict {
        code: "client_missing_email",
        message: format!("client '{}' has no email", client.name),
    })
}

/// Who one invoice email goes to: the billing contact, and everyone else on
/// the client, already formatted as header values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipients {
    pub to: String,
    /// The billing contact's name, when the contact has one.
    pub to_name: Option<String>,
    pub cc: Vec<String>,
    /// The same people, unformatted, To first: what a send records.
    pub people: Vec<SentTo>,
}

/// Every address a send reaches, or the refusal a client with none gets.
///
/// Wraps [`require_email`], so the refusal, its code and its sentence are the
/// ones that already ship: a client with no contacts still reads as "has no
/// email", which is what it is.
pub fn require_recipients(conn: &Connection, client: &Client) -> Result<Recipients> {
    let billing = require_email(client)?;
    let contacts = crate::invoicing::clients::list_contacts(conn, client.id)?;

    let mut to = billing.clone();
    let mut to_name = None;
    let mut to_email = billing;
    let mut cc = Vec::new();
    let mut copied = Vec::new();
    for contact in &contacts {
        let formatted =
            crate::invoicing::mailgun::format_address(contact.name.as_deref(), &contact.email);
        if contact.is_billing {
            to = formatted;
            to_name = contact.name.clone();
            to_email = contact.email.clone();
        } else {
            cc.push(formatted);
            copied.push(SentTo {
                role: SentRole::Cc,
                name: contact.name.clone(),
                email: contact.email.clone(),
            });
        }
    }
    let people = std::iter::once(SentTo {
        role: SentRole::To,
        name: to_name.clone(),
        email: to_email,
    })
    .chain(copied)
    .collect();
    Ok(Recipients {
        to,
        to_name,
        cc,
        people,
    })
}

/// An invoice worth sending has something to charge for.
pub fn ensure_payable(invoice: &crate::models::Invoice) -> Result<()> {
    if invoice.total > 0.0 {
        return Ok(());
    }
    Err(NigelError::Conflict {
        code: "invoice_not_payable",
        message: format!(
            "Invoice #{} has no amount to charge and cannot be sent",
            invoice.number
        ),
    })
}

/// The subject line of an invoice email, naming the company when there is one.
pub fn invoice_email_subject(company: &str, number: i64) -> String {
    match company.trim() {
        "" => format!("Invoice #{number}"),
        company => format!("Invoice #{number} from {company}"),
    }
}

/// The email a send of this invoice would deliver, built by the subject and
/// body functions the send uses, with the published page's address as
/// [`PREVIEW_LINK_PLACEHOLDER`]. Reads the database and nothing else: no
/// payment link, no upload, no mail.
///
/// An invoice the send would refuse at its precheck — void, a client with no
/// address, nothing to charge — is refused here with the same error.
pub fn preview_invoice_email(
    conn: &Connection,
    invoice_id: i64,
    company: &str,
    payment_instructions: &str,
    greeting: Option<&str>,
) -> Result<EmailPreview> {
    let invoice = get_invoice(conn, invoice_id)?;
    let client = get_client(conn, invoice.client_id)?;
    ensure_not_void(&invoice, "sent")?;
    let recipients = require_recipients(conn, &client)?;
    ensure_payable(&invoice)?;
    let sign_off = saved_sign_off(conn)?;
    let template = SavedTemplate::load(conn, EmailKind::Invoice)?;

    let (items, money) = invoice_figures(conn, &invoice)?;
    let Composed { subject, body, .. } = invoice_email(
        &template,
        &InvoiceEmail {
            invoice: &invoice,
            items: &items,
            money: &money,
            payment_instructions,
            company,
            client_name: &client.name,
            recipient_name: recipients.to_name.as_deref(),
            page_url: PREVIEW_LINK_PLACEHOLDER,
            greeting,
            sign_off: sign_off.as_deref(),
        },
    );
    Ok(EmailPreview {
        emails: vec![PreviewEmail {
            label: None,
            role: PreviewRole::Client,
            to: recipients.to,
            cc: recipients.cc,
            subject,
            body,
            attachments: vec![INVOICE_ATTACHMENT.into()],
        }],
        link_placeholders: vec![PREVIEW_LINK_PLACEHOLDER.into()],
    })
}

#[derive(Default)]
struct Trace {
    steps: Vec<(SendStep, StepOutcome)>,
}

impl Trace {
    fn done(&mut self, step: SendStep, outcome: StepOutcome) {
        self.steps.push((step, outcome));
    }

    fn into_failure(
        self,
        conn: &Connection,
        invoice_id: i64,
        step: SendStep,
        source: NigelError,
    ) -> SendFailure {
        SendFailure {
            step,
            email_sent: self.steps.iter().any(|(s, _)| *s == SendStep::Email),
            completed: self.steps.iter().map(|(s, _)| *s).collect(),
            // Re-read rather than remembered: a failure at `Record` can land
            // either side of the row being written, and the status a screen
            // renders has to be the one in the database.
            invoice_status: get_invoice(conn, invoice_id).ok().map(|i| i.status),
            source,
        }
    }
}

/// Send an invoice, reporting what each step did.
///
/// The orchestration itself: Stripe link, render, publish, email, mark
/// published. Any failure leaves the invoice a draft, and names the step it
/// stopped at.
///
/// `greeting` is the opening paragraph of the email, already resolved and
/// trimmed; it is recorded on the invoice as the one its latest send carried.
#[allow(clippy::too_many_arguments)]
pub fn send_invoice_traced<G: PaymentGateway, P: AssetPublisher, M: Mailer>(
    conn: &Connection,
    invoice_id: i64,
    today: &str,
    branding: &Branding<'_>,
    greeting: Option<&str>,
    gateway: &G,
    publisher: &P,
    mailer: &M,
) -> std::result::Result<SendOutcome, SendFailure> {
    let mut trace = Trace::default();
    match run(
        conn, invoice_id, today, branding, greeting, gateway, publisher, mailer, &mut trace,
    ) {
        Ok(outcome) => Ok(outcome),
        Err((step, source)) => Err(trace.into_failure(conn, invoice_id, step, source)),
    }
}

/// [`send_invoice_traced`]'s body, written with `?` — every fallible call tags
/// itself with the step it belongs to, and the trace turns the pair into the
/// failure the caller sees.
#[allow(clippy::too_many_arguments)]
fn run<G: PaymentGateway, P: AssetPublisher, M: Mailer>(
    conn: &Connection,
    invoice_id: i64,
    today: &str,
    branding: &Branding<'_>,
    greeting: Option<&str>,
    gateway: &G,
    publisher: &P,
    mailer: &M,
    trace: &mut Trace,
) -> std::result::Result<SendOutcome, (SendStep, NigelError)> {
    use SendStep::*;

    let mut invoice = get_invoice(conn, invoice_id).map_err(|e| (Load, e))?;
    let client = get_client(conn, invoice.client_id).map_err(|e| (Load, e))?;
    trace.done(Load, StepOutcome::Ok);

    // Before the Stripe link, so a void invoice or a client with no address
    // costs no network call.
    ensure_not_void(&invoice, "sent").map_err(|e| (Precheck, e))?;
    let recipients = require_recipients(conn, &client).map_err(|e| (Precheck, e))?;
    ensure_payable(&invoice).map_err(|e| (Precheck, e))?;
    let sign_off = saved_sign_off(conn).map_err(|e| (Precheck, e))?;
    let template = SavedTemplate::load(conn, EmailKind::Invoice).map_err(|e| (Precheck, e))?;
    trace.done(Precheck, StepOutcome::Ok);

    // Create the Stripe link once; reuse on resend.
    let link_outcome = if invoice.stripe_payment_link_url.is_none() {
        let link = gateway
            .create_payment_link(&invoice, &client)
            .map_err(|e| (PaymentLink, e))?;
        set_payment_link(conn, invoice_id, &link.id, &link.url).map_err(|e| (PaymentLink, e))?;
        invoice = get_invoice(conn, invoice_id).map_err(|e| (PaymentLink, e))?;
        StepOutcome::Ok
    } else {
        StepOutcome::Reused
    };
    trace.done(PaymentLink, link_outcome);

    let pay_url = invoice.stripe_payment_link_url.clone();

    // The logo verdict is reached once for this document: the address the page
    // points at is derived from the bytes, and reaching the verdict decodes the
    // image. Both renders below share it.
    let logo = usable_logo(branding.logo);
    let pending = logo::pending(logo.as_ref(), publisher);
    // The same rule preview and republish apply: a settled or cancelled invoice
    // gets no working Pay button, which is what makes re-sending a paid invoice
    // publish an honest page.
    let render = |branding: &Branding<'_>| {
        render_with_logo(
            conn,
            &invoice,
            &client,
            pay_button_for(&invoice),
            branding,
            logo.as_ref(),
        )
    };

    // The address is pure, so the page can be rendered against it before the
    // object exists — which is what lets the upload wait until the render has
    // succeeded, below.
    let mut rendered = render(&branding.with_logo_url(pending.url())).map_err(|e| (Render, e))?;
    let mut pdf = rendered
        .pdf
        .take()
        .ok_or((Render, NigelError::Other(PDF_REQUIRED_MESSAGE.into())))?;
    trace.done(Render, StepOutcome::Ok);

    // Only now: a broken custom template, or a build that cannot make the PDF,
    // costs no object in the bucket at all.
    let logo_warning = logo::publish(conn, &pending, publisher);
    if logo_warning.is_some() {
        // A published page may only point at an object that is there, so this
        // one falls back to carrying the bytes inline — exactly what a preview
        // carries. The template rendered a moment ago, so this is belt and
        // braces; if it somehow will not, the hosted address stands rather than
        // the send losing its attachment.
        if let Ok(RenderedInvoice {
            html,
            pdf: Some(inline),
            ..
        }) = render(branding)
        {
            rendered.html = html;
            pdf = inline;
        }
    }

    let public_url = publisher
        .publish(&invoice.token, rendered.html.as_bytes(), &pdf)
        .map_err(|e| (Publish, e))?;
    trace.done(Publish, StepOutcome::Ok);

    // The message a client reads is plain text: the same figures the page and
    // the PDF draw, the link to the published page, the PDF attached. The page
    // HTML goes to the bucket and nowhere else.
    let Composed {
        subject,
        body,
        note,
    } = invoice_email(
        &template,
        &InvoiceEmail {
            invoice: &invoice,
            items: &rendered.items,
            money: &rendered.money,
            payment_instructions: branding.payment_instructions,
            company: branding.company,
            client_name: &client.name,
            recipient_name: recipients.to_name.as_deref(),
            page_url: &public_url,
            greeting,
            sign_off: sign_off.as_deref(),
        },
    );
    mailer
        .send_invoice(&recipients.to, &recipients.cc, &subject, &body, &pdf)
        .map_err(|e| (Email, e))?;
    trace.done(Email, StepOutcome::Ok);

    set_email_greeting(conn, invoice_id, greeting).map_err(|e| (Record, e))?;
    record_sent_to(conn, invoice_id, today, &recipients.people).map_err(|e| (Record, e))?;
    mark_published(conn, invoice_id, today).map_err(|e| (Record, e))?;
    let status = get_invoice(conn, invoice_id)
        .map_err(|e| (Record, e))?
        .status;
    trace.done(Record, StepOutcome::Ok);

    Ok(SendOutcome {
        public_url,
        payment_link_url: pay_url,
        status,
        steps: std::mem::take(&mut trace.steps),
        warnings: logo_warning.into_iter().chain(note).collect(),
    })
}

/// The send without its step trace, for the callers whose wording predates one
/// — the CLI and the TUI, which want the address and the sentences and nothing
/// about which of eight steps reused a payment link.
#[allow(clippy::too_many_arguments)]
pub fn send_invoice<G: PaymentGateway, P: AssetPublisher, M: Mailer>(
    conn: &Connection,
    invoice_id: i64,
    today: &str,
    branding: &Branding<'_>,
    greeting: Option<&str>,
    gateway: &G,
    publisher: &P,
    mailer: &M,
) -> Result<SendOutcome> {
    send_invoice_traced(
        conn, invoice_id, today, branding, greeting, gateway, publisher, mailer,
    )
    .map_err(|failure| failure.source)
}

// Sending needs a real PDF to publish and attach, so these exercise the orchestration
// only in the `pdf` build; without the feature the seam renders no PDF and send refuses.
#[cfg(all(test, feature = "pdf"))]
mod tests {
    use super::*;
    use crate::db::{get_connection, init_db};
    use crate::error::{NigelError, Result};
    use crate::invoicing::clients::add_client;
    use crate::invoicing::gateway::fake_logo_publishing;
    use crate::invoicing::gateway::OutgoingMail;
    use crate::invoicing::gateway::{
        AssetPublisher, Mailer, PaidSession, PaymentGateway, PaymentLink,
    };
    use crate::invoicing::invoices::{create_invoice, get_invoice, NewLineItem};
    use crate::invoicing::render_html::DEFAULT_TEMPLATE;
    use crate::migrations::run_migrations;
    use crate::models::{Client, Invoice};
    use std::cell::RefCell;

    fn brand(contact_email: &str) -> Branding<'_> {
        Branding {
            company: "",
            contact_email,
            ..Branding::with_template(DEFAULT_TEMPLATE)
        }
    }

    fn test_conn() -> (tempfile::TempDir, rusqlite::Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        run_migrations(&conn).unwrap();
        (dir, conn)
    }

    struct FakeGw {
        create_calls: RefCell<u32>,
    }
    impl PaymentGateway for FakeGw {
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            unreachable!("deactivation belongs to void, not to this path")
        }
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            *self.create_calls.borrow_mut() += 1;
            Ok(PaymentLink {
                id: "pl_1".into(),
                url: "https://pay/x".into(),
            })
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            Ok(vec![])
        }
    }
    struct FakePub;
    impl AssetPublisher for FakePub {
        fn publish(&self, token: &str, _h: &[u8], _p: &[u8]) -> Result<String> {
            Ok(format!("https://billing.example.com/i/{token}/index.html"))
        }
        fn publish_page(&self, token: &str, _h: &[u8]) -> Result<String> {
            Ok(format!("https://billing.example.com/i/{token}/index.html"))
        }
        fake_logo_publishing!("https://billing.example.com/i");
    }
    #[derive(Default)]
    struct CapturePub {
        html: RefCell<String>,
        logos: RefCell<Vec<Vec<u8>>>,
    }
    impl AssetPublisher for CapturePub {
        fn publish(&self, token: &str, h: &[u8], _p: &[u8]) -> Result<String> {
            *self.html.borrow_mut() = String::from_utf8(h.to_vec()).unwrap();
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn publish_page(&self, token: &str, h: &[u8]) -> Result<String> {
            *self.html.borrow_mut() = String::from_utf8(h.to_vec()).unwrap();
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, bytes: &[u8], mime: &str) -> Result<String> {
            self.logos.borrow_mut().push(bytes.to_vec());
            Ok(self.logo_url(bytes, mime))
        }
    }
    struct FailPub;
    impl AssetPublisher for FailPub {
        fn publish(&self, _t: &str, _h: &[u8], _p: &[u8]) -> Result<String> {
            Err(NigelError::Other("upload down".into()))
        }
        fn publish_page(&self, _t: &str, _h: &[u8]) -> Result<String> {
            Err(NigelError::Other("upload down".into()))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, _bytes: &[u8], _mime: &str) -> Result<String> {
            Err(NigelError::Other("upload down".into()))
        }
    }
    #[derive(Default)]
    struct FakeMail {
        sent: RefCell<u32>,
        subject: RefCell<String>,
        /// Who the message went to, which is how the cc list is asserted
        /// without a network call.
        to: RefCell<String>,
        cc: RefCell<Vec<String>>,
        body: RefCell<String>,
    }
    impl Mailer for FakeMail {
        fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
            *self.sent.borrow_mut() += 1;
            *self.subject.borrow_mut() = mail.subject.to_string();
            *self.to.borrow_mut() = mail.to.to_string();
            *self.cc.borrow_mut() = mail.cc.to_vec();
            *self.body.borrow_mut() = mail.text.to_string();
            Ok(())
        }
    }

    fn seed(conn: &rusqlite::Connection) -> i64 {
        let cid = add_client(conn, "Acme", Some("a@b.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "W".into(),
            quantity: 1.0,
            unit_amount: 100.0,
        }];
        create_invoice(conn, cid, "2026-08-04", None, "USD", &items, None, None).unwrap()
    }

    #[test]
    fn happy_path_publishes_emails_and_marks_sent() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let url = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();
        assert!(url.public_url.starts_with("https://billing.example.com/i/"));
        let inv = get_invoice(&conn, id).unwrap();
        assert_eq!(inv.status, "sent");
        assert_eq!(inv.stripe_payment_link_id.as_deref(), Some("pl_1"));
        assert_eq!(*mail.sent.borrow(), 1);
    }

    /// The email is plain text: the figures, the page link, and nothing a mail
    /// client has to render. The page HTML goes to the bucket, never into the
    /// message.
    #[test]
    fn the_email_body_is_plain_text_with_the_page_link() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let outcome = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();

        let body = mail.body.borrow();
        assert!(
            body.contains(&format!("Pay now: {}", outcome.public_url)),
            "got: {body}"
        );
        assert!(body.contains("W  1 x $100.00  $100.00"), "got: {body}");
        assert!(body.contains("Total: $100.00"), "got: {body}");
        assert!(!body.contains('<'), "markup reached the email: {body}");
    }

    /// The preview is the email the send delivers, with the page link as the
    /// placeholder and the greeting's placeholders filled the same way, and the
    /// greeting the send carried is recorded as the template, unfilled.
    #[test]
    fn the_preview_matches_what_the_send_delivers() {
        let (_d, conn) = test_conn();
        let cid = add_client(&conn, "Acme", Some("a@b.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "W".into(),
            quantity: 1.0,
            unit_amount: 100.0,
        }];
        let id = create_invoice(
            &conn,
            cid,
            "2026-08-04",
            Some("2026-09-03"),
            "USD",
            &items,
            None,
            None,
        )
        .unwrap();
        let template = "Hi ${firstName}, ${invoiceNumber} for ${amountDue} due ${dueDate}";
        let greeting = Some(template);
        let branding = Branding {
            company: "Initech",
            payment_instructions: "Pay by bank transfer.",
            ..brand("billing@example.test")
        };
        let preview = preview_invoice_email(
            &conn,
            id,
            branding.company,
            branding.payment_instructions,
            greeting,
        )
        .unwrap();
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let outcome = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &branding,
            greeting,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();

        let [email] = preview.emails.as_slice() else {
            panic!("one email: {preview:?}");
        };
        let number = get_invoice(&conn, id).unwrap().number;
        let delivered = mail.body.borrow();
        assert_eq!(email.subject, *mail.subject.borrow());
        assert_eq!(email.to, *mail.to.borrow());
        assert_eq!(email.cc, *mail.cc.borrow());
        assert_eq!(email.attachments, ["invoice.pdf"]);
        assert_eq!(
            email
                .body
                .replace(PREVIEW_LINK_PLACEHOLDER, &outcome.public_url),
            *delivered
        );
        assert!(!delivered.contains("${"), "unfilled: {delivered}");
        assert!(
            delivered.starts_with(&format!("Hi Acme, {number} for $100.00 due 2026-09-03\n\n")),
            "{delivered}"
        );
        assert_eq!(
            crate::invoicing::invoices::email_greeting(&conn, id).unwrap(),
            Some(template.into())
        );
    }

    /// The saved sign-off closes the email and its preview after a blank line;
    /// with none saved, the email ends where it always has.
    #[test]
    fn the_saved_sign_off_closes_the_email_and_its_preview() {
        let (_d, conn) = test_conn();
        let send = |conn: &Connection, id: i64| {
            let mail = FakeMail::default();
            let gw = FakeGw {
                create_calls: RefCell::new(0),
            };
            let outcome = send_invoice(
                conn,
                id,
                "2026-08-04",
                &brand("billing@example.test"),
                None,
                &gw,
                &FakePub,
                &mail,
            )
            .unwrap();
            let body = mail.body.borrow().clone();
            (body, outcome.public_url)
        };
        let id = seed(&conn);
        let (bare, _) = send(&conn, id);
        assert!(
            bare.ends_with("\n\nThe invoice is also attached as a PDF."),
            "unchanged with no sign-off: {bare}"
        );

        crate::db::set_metadata(&conn, "company_name", "Initech").unwrap();
        crate::db::set_metadata(
            &conn,
            crate::invoicing::greeting::SIGN_OFF_KEY,
            "Thanks,\n${companyName}",
        )
        .unwrap();
        let branding = brand("billing@example.test");
        let preview = preview_invoice_email(
            &conn,
            id,
            branding.company,
            branding.payment_instructions,
            None,
        )
        .unwrap();
        let (signed, url) = send(&conn, id);
        assert_eq!(signed, format!("{bare}\n\nThanks,\nInitech"));
        assert_eq!(
            preview.emails[0]
                .body
                .replace(PREVIEW_LINK_PLACEHOLDER, &url),
            signed
        );
    }

    /// A named billing contact fills the name placeholders, and the copied
    /// contact changes nothing about them.
    #[test]
    fn a_named_billing_contact_fills_first_and_full_name() {
        use crate::invoicing::clients::{set_contacts, NewContact};

        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let client_id = get_invoice(&conn, id).unwrap().client_id;
        set_contacts(
            &conn,
            client_id,
            &[
                NewContact {
                    email: "pat@acme.test".into(),
                    name: Some("Pat Example".into()),
                    is_billing: true,
                    ..Default::default()
                },
                NewContact {
                    email: "ops@acme.test".into(),
                    name: Some("Sam Example".into()),
                    ..Default::default()
                },
            ],
        )
        .unwrap();
        let preview = preview_invoice_email(
            &conn,
            id,
            "Initech",
            "",
            Some("Hi ${firstName} (${fullName})"),
        )
        .unwrap();
        let [email] = preview.emails.as_slice() else {
            panic!("one email: {preview:?}");
        };
        assert!(
            email.body.starts_with("Hi Pat (Pat Example)\n\n"),
            "{}",
            email.body
        );
        assert_eq!(email.cc, ["Sam Example <ops@acme.test>"]);
    }

    #[test]
    fn the_preview_refuses_a_void_invoice_and_reaches_no_service() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        crate::invoicing::invoices::void_invoice(&conn, id, "2026-08-04").unwrap();
        let err = preview_invoice_email(&conn, id, "Initech", "", None).unwrap_err();
        assert!(
            matches!(err, NigelError::Conflict { code: "void", .. }),
            "{err:?}"
        );
    }

    /// AC #3: every contact is reached, the billing one as the `To`.
    #[test]
    fn a_send_reaches_every_contact_with_the_to_first() {
        use crate::invoicing::clients::{set_contacts, NewContact};

        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let client_id = get_invoice(&conn, id).unwrap().client_id;
        set_contacts(
            &conn,
            client_id,
            &[
                NewContact {
                    email: "ap@acme.test".into(),
                    name: Some("Ada Payne".into()),
                    is_billing: true,
                    ..Default::default()
                },
                NewContact {
                    email: "dana@acme.test".into(),
                    name: Some("Dana Chen".into()),
                    ..Default::default()
                },
                NewContact {
                    email: "sam@acme.test".into(),
                    ..Default::default()
                },
            ],
        )
        .unwrap();

        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();

        assert_eq!(*mail.to.borrow(), "Ada Payne <ap@acme.test>");
        assert_eq!(
            *mail.cc.borrow(),
            vec![
                "Dana Chen <dana@acme.test>".to_string(),
                "sam@acme.test".to_string()
            ],
            "in position order, the billing contact excluded"
        );
        let recorded: Vec<String> = crate::invoicing::sent_to::last_sent_to(&conn, id)
            .unwrap()
            .iter()
            .map(|p| format!("{:?} {}", p.role, p.address()))
            .collect();
        assert_eq!(
            recorded,
            [
                "To Ada Payne <ap@acme.test>",
                "Cc Dana Chen <dana@acme.test>",
                "Cc sam@acme.test"
            ],
            "the send records who it went to, for a void to write to"
        );
    }

    #[test]
    fn a_client_with_one_contact_sends_with_no_cc() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();

        assert_eq!(*mail.to.borrow(), "a@b.test");
        assert!(mail.cc.borrow().is_empty(), "an empty cc, never [\"\"]");
    }

    /// `format_address` applied to a recipient, not only to a sender.
    #[test]
    fn a_contact_name_with_a_comma_is_quoted_in_the_recipient_header() {
        use crate::invoicing::clients::{set_contacts, NewContact};

        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let client_id = get_invoice(&conn, id).unwrap().client_id;
        set_contacts(
            &conn,
            client_id,
            &[NewContact {
                email: "ap@acme.test".into(),
                name: Some("Payne, Ada".into()),
                is_billing: true,
                ..Default::default()
            }],
        )
        .unwrap();

        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();

        assert_eq!(*mail.to.borrow(), "\"Payne, Ada\" <ap@acme.test>");
    }

    /// The refusal a client with no address gets is the one that already ships.
    #[test]
    fn a_client_with_no_contacts_still_refuses_at_precheck_with_the_same_code() {
        let (_d, conn) = test_conn();
        let cid = add_client(&conn, "Globex", None, None, None).unwrap();
        let items = vec![NewLineItem {
            description: "W".into(),
            quantity: 1.0,
            unit_amount: 100.0,
        }];
        let id = create_invoice(&conn, cid, "2026-08-04", None, "USD", &items, None, None).unwrap();

        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let err = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap_err();

        assert!(
            matches!(
                err,
                NigelError::Conflict {
                    code: "client_missing_email",
                    ..
                }
            ),
            "got: {err:?}"
        );
        assert_eq!(err.to_string(), "client 'Globex' has no email");
        assert_eq!(*gw.create_calls.borrow(), 0, "no gateway call was made");
        assert_eq!(*mail.sent.borrow(), 0);
    }

    #[test]
    fn send_invoice_refuses_a_void_invoice_without_the_cli_wrapper() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        crate::invoicing::invoices::void_invoice(&conn, id, "2026-08-06").unwrap();
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();

        let err = send_invoice(
            &conn,
            id,
            "2026-08-07",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap_err();

        assert!(
            matches!(err, NigelError::Conflict { code: "void", .. }),
            "got: {err:?}"
        );
        // Refused before any network call, so no payment link was created.
        assert_eq!(*gw.create_calls.borrow(), 0);
        assert_eq!(*mail.sent.borrow(), 0);
    }

    #[test]
    fn publish_failure_leaves_draft_and_sends_no_email() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let err = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FailPub,
            &mail,
        );
        assert!(err.is_err());
        assert_eq!(get_invoice(&conn, id).unwrap().status, "draft");
        assert_eq!(*mail.sent.borrow(), 0);
    }

    #[test]
    fn published_html_carries_the_supplied_letterhead() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let publisher = CapturePub::default();
        let branding = Branding {
            company: "Bluepeak LLC",
            company_phone: "619.555.0123",
            payment_instructions: "Wells Fargo, routing 121000248",
            ..Branding::with_template(DEFAULT_TEMPLATE)
        };
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &branding,
            None,
            &gw,
            &publisher,
            &mail,
        )
        .unwrap();
        let html = publisher.html.borrow();
        assert!(html.contains("Bluepeak LLC"), "got: {html}");
        assert!(html.contains("ph. 619.555.0123"), "got: {html}");
        assert!(
            html.contains("Wells Fargo, routing 121000248"),
            "got: {html}"
        );
    }

    // ---------------------------------------------------------------------
    // The letterhead logo as an object beside the page
    // ---------------------------------------------------------------------

    /// A real PNG: it has to decode, because the render seam only lets through
    /// a logo both documents can draw, and only that logo is ever uploaded.
    fn logo_uri() -> String {
        crate::pdf::logo_uri(400, 60)
    }

    /// The bytes behind that URI, which is what the object should carry.
    fn logo_bytes() -> Vec<u8> {
        crate::invoicing::document::parse_logo(&logo_uri())
            .unwrap()
            .expect("a logo")
            .bytes
    }

    fn letterhead(logo: &str) -> Branding<'_> {
        Branding {
            company: "Bluepeak LLC",
            logo,
            contact_email: "billing@example.test",
            ..Branding::with_template(DEFAULT_TEMPLATE)
        }
    }

    /// AC-1. The published page points at an object beside it, so a mail client
    /// that displays remote images renders the mark. The bytes go up as their
    /// own object in the same send, before the message leaves.
    #[test]
    fn a_send_publishes_the_logo_and_points_the_page_at_it() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let publisher = CapturePub::default();
        let uri = logo_uri();

        let outcome = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &letterhead(&uri),
            None,
            &gw,
            &publisher,
            &mail,
        )
        .unwrap();

        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let logos = publisher.logos.borrow();
        assert_eq!(logos.len(), 1, "the image went up as its own object");
        assert_eq!(logos[0], logo_bytes());

        let hosted = publisher.logo_url(&logo_bytes(), "image/png");
        let html = publisher.html.borrow();
        assert!(
            html.contains(&format!("src=\"{hosted}\"")),
            "the page fetches it from {hosted}: {html}"
        );
        assert!(
            !html.contains("data:image/png;base64"),
            "and does not carry it: {html}"
        );
    }

    /// The whole reason for the content hash: the operator's mark is the same
    /// bytes on every invoice, so it is one object rather than one per send.
    #[test]
    fn resending_the_same_letterhead_uploads_the_logo_once() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let publisher = CapturePub::default();
        let uri = logo_uri();

        for _ in 0..3 {
            send_invoice(
                &conn,
                id,
                "2026-08-04",
                &letterhead(&uri),
                None,
                &gw,
                &publisher,
                &mail,
            )
            .unwrap();
        }

        assert_eq!(publisher.logos.borrow().len(), 1);
        let hosted = publisher.logo_url(&logo_bytes(), "image/png");
        assert!(publisher
            .html
            .borrow()
            .contains(&format!("src=\"{hosted}\"")));
    }

    /// AC-2. A logo is decoration on a document about money. The upload failing
    /// costs the page its remote image and nothing else — the invoice is
    /// published, emailed and marked sent, and the page still shows the mark.
    #[test]
    fn a_failed_logo_upload_never_fails_the_send() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let publisher = LogoRefusingPub::default();
        let uri = logo_uri();

        let outcome = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &letterhead(&uri),
            None,
            &gw,
            &publisher,
            &mail,
        )
        .expect("the send goes through");

        assert_eq!(get_invoice(&conn, id).unwrap().status, "sent");
        assert_eq!(*mail.sent.borrow(), 1);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(
            outcome.warnings[0].contains("logo bucket is on fire"),
            "the upstream's own words: {:?}",
            outcome.warnings
        );
        let html = publisher.html.borrow();
        assert!(
            html.contains("data:image/png;base64"),
            "the page falls back to carrying the bytes: {html}"
        );
    }

    /// No logo configured is not a failure and is not an upload.
    #[test]
    fn a_letterhead_with_no_logo_publishes_nothing_extra() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let publisher = CapturePub::default();

        let outcome = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &letterhead(""),
            None,
            &gw,
            &publisher,
            &mail,
        )
        .unwrap();

        assert!(outcome.warnings.is_empty());
        assert!(publisher.logos.borrow().is_empty());
    }

    /// A stored value neither document would draw is never uploaded either: the
    /// render seam's verdict is what the publisher asks.
    #[test]
    fn an_unusable_logo_is_not_uploaded() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let publisher = CapturePub::default();

        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &letterhead("data:image/png;base64,bm90IGEgcG5n"),
            None,
            &gw,
            &publisher,
            &mail,
        )
        .unwrap();

        assert!(publisher.logos.borrow().is_empty());
        assert!(!publisher.html.borrow().contains("<img"));
    }

    /// Publishes pages happily and refuses only the logo, which is the one
    /// failure that must not reach the caller as an error.
    #[derive(Default)]
    struct LogoRefusingPub {
        html: RefCell<String>,
    }
    impl AssetPublisher for LogoRefusingPub {
        fn publish(&self, token: &str, h: &[u8], _p: &[u8]) -> Result<String> {
            *self.html.borrow_mut() = String::from_utf8(h.to_vec()).unwrap();
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn publish_page(&self, token: &str, h: &[u8]) -> Result<String> {
            *self.html.borrow_mut() = String::from_utf8(h.to_vec()).unwrap();
            Ok(format!("https://billing.example.test/i/{token}/index.html"))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, _bytes: &[u8], _mime: &str) -> Result<String> {
            Err(NigelError::Other("r2 503: logo bucket is on fire".into()))
        }
    }

    #[test]
    fn send_renders_with_the_supplied_template() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let publisher = CapturePub::default();
        let branding = Branding {
            company: "",
            contact_email: "billing@example.test",
            ..Branding::with_template("<p>CUSTOM {{NUMBER}} {{CLIENT}} {{ROWS}} {{TOTAL}}</p>")
        };
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &branding,
            None,
            &gw,
            &publisher,
            &mail,
        )
        .unwrap();

        let html = publisher.html.borrow();
        assert!(html.contains("CUSTOM"), "got: {html}");
        assert!(!html.contains("Direct deposit"));
    }

    #[test]
    fn the_subject_names_the_company_when_there_is_one() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let branding = Branding {
            company: "Acme LLC",
            contact_email: "billing@example.test",
            ..Branding::with_template(DEFAULT_TEMPLATE)
        };
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &branding,
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();
        assert_eq!(*mail.subject.borrow(), "Invoice #1248 from Acme LLC");
    }

    #[test]
    fn the_subject_omits_the_from_clause_when_there_is_no_company() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();
        assert_eq!(*mail.subject.borrow(), "Invoice #1248");
    }

    // -----------------------------------------------------------------------
    // The step trace
    // -----------------------------------------------------------------------

    struct FailMail;
    impl Mailer for FailMail {
        fn send(&self, _mail: &OutgoingMail<'_>) -> Result<()> {
            Err(NigelError::Other("mailgun 401: Invalid private key".into()))
        }
    }

    /// A publisher that answers the way R2 does when the signature is wrong.
    struct ForbiddenPub;
    impl AssetPublisher for ForbiddenPub {
        fn publish(&self, _t: &str, _h: &[u8], _p: &[u8]) -> Result<String> {
            Err(NigelError::Other(
                "r2 403: <Error><Code>SignatureDoesNotMatch</Code></Error>".into(),
            ))
        }
        fn publish_page(&self, _t: &str, _h: &[u8]) -> Result<String> {
            Err(NigelError::Other(
                "r2 403: <Error><Code>SignatureDoesNotMatch</Code></Error>".into(),
            ))
        }
        fn public_base(&self) -> &str {
            "https://billing.example.test/i"
        }
        fn publish_logo(&self, _bytes: &[u8], _mime: &str) -> Result<String> {
            Err(NigelError::Other(
                "r2 403: <Error><Code>SignatureDoesNotMatch</Code></Error>".into(),
            ))
        }
    }

    fn steps(outcome: &SendOutcome) -> Vec<(SendStep, StepOutcome)> {
        outcome.steps.clone()
    }

    #[test]
    fn a_successful_send_reports_every_step_and_marks_a_resent_link_reused() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();

        let first = send_invoice_traced(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .expect("sends");

        assert_eq!(
            steps(&first),
            vec![
                (SendStep::Load, StepOutcome::Ok),
                (SendStep::Precheck, StepOutcome::Ok),
                (SendStep::PaymentLink, StepOutcome::Ok),
                (SendStep::Render, StepOutcome::Ok),
                (SendStep::Publish, StepOutcome::Ok),
                (SendStep::Email, StepOutcome::Ok),
                (SendStep::Record, StepOutcome::Ok),
            ]
        );
        assert_eq!(first.status, "sent");
        assert_eq!(first.payment_link_url.as_deref(), Some("https://pay/x"));
        assert!(first
            .public_url
            .starts_with("https://billing.example.com/i/"));

        let again = send_invoice_traced(
            &conn,
            id,
            "2026-08-05",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .expect("resends");
        assert!(
            steps(&again).contains(&(SendStep::PaymentLink, StepOutcome::Reused)),
            "got: {:?}",
            steps(&again)
        );
        assert_eq!(*gw.create_calls.borrow(), 1);
    }

    #[test]
    fn a_bad_saved_template_stops_the_send_before_stripe_r2_or_mail() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        crate::db::set_metadata(
            &conn,
            &EmailKind::Invoice.metadata_key(crate::invoicing::email_templates::Part::Body),
            "Here is your invoice.",
        )
        .unwrap();
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();

        let failure = send_invoice_traced(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &ForbiddenPub,
            &mail,
        )
        .unwrap_err();

        assert_eq!(failure.step, SendStep::Precheck);
        assert_eq!(failure.completed, vec![SendStep::Load]);
        assert!(!failure.email_sent);
        assert!(
            failure.source.to_string().contains("${payLink}"),
            "{}",
            failure.source
        );
        assert_eq!(*gw.create_calls.borrow(), 0, "no payment link was made");
        assert_eq!(*mail.sent.borrow(), 0);
        assert_eq!(get_invoice(&conn, id).unwrap().status, "draft");
    }

    #[test]
    fn a_send_says_when_the_saved_subject_filled_to_nothing() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        conn.execute("UPDATE invoices SET due_date = NULL WHERE id = ?1", [id])
            .unwrap();
        crate::db::set_metadata(
            &conn,
            &EmailKind::Invoice.metadata_key(crate::invoicing::email_templates::Part::Subject),
            "${dueDate}",
        )
        .unwrap();
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let outcome = send_invoice_traced(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .expect("sends");
        let number = get_invoice(&conn, id).unwrap().number;
        assert!(
            mail.subject.borrow().contains(&number.to_string()),
            "the built-in subject went: {}",
            mail.subject.borrow()
        );
        assert!(
            outcome
                .warnings
                .contains(&crate::invoicing::email_templates::subject_fallback_note(
                    EmailKind::Invoice
                )),
            "{:?}",
            outcome.warnings
        );
    }

    #[test]
    fn a_publish_failure_names_the_step_and_says_no_email_went_out() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();

        let failure = send_invoice_traced(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &ForbiddenPub,
            &mail,
        )
        .unwrap_err();

        assert_eq!(failure.step, SendStep::Publish);
        assert!(!failure.email_sent);
        assert_eq!(
            failure.completed,
            vec![
                SendStep::Load,
                SendStep::Precheck,
                SendStep::PaymentLink,
                SendStep::Render,
            ]
        );
        assert_eq!(failure.invoice_status.as_deref(), Some("draft"));
        assert!(
            failure.source.to_string().contains("SignatureDoesNotMatch"),
            "the upstream's own words: {}",
            failure.source
        );
        assert_eq!(get_invoice(&conn, id).unwrap().status, "draft");
        assert_eq!(*mail.sent.borrow(), 0);
    }

    /// The one failure that is not safe to retry.
    #[test]
    fn a_mail_failure_is_the_last_step_a_retry_is_still_safe_after() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };

        let failure = send_invoice_traced(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &FailMail,
        )
        .unwrap_err();

        assert_eq!(failure.step, SendStep::Email);
        assert!(!failure.email_sent, "the step that failed did not happen");
        assert!(failure.completed.contains(&SendStep::Publish));
        // Nothing was recorded, so the invoice is still a draft to resend.
        assert_eq!(get_invoice(&conn, id).unwrap().status, "draft");
    }

    #[test]
    fn a_saved_sign_off_that_fails_its_check_refuses_at_precheck_before_any_network_call() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        crate::db::set_metadata(
            &conn,
            crate::invoicing::greeting::SIGN_OFF_KEY,
            "Thanks, ${firstName",
        )
        .unwrap();
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let failure = send_invoice_traced(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap_err();

        assert_eq!(failure.step, SendStep::Precheck);
        assert_eq!(
            failure.completed,
            vec![SendStep::Load],
            "nothing was published"
        );
        assert!(
            failure
                .source
                .to_string()
                .starts_with("The saved email sign-off: "),
            "{}",
            failure.source
        );
        assert_eq!(*gw.create_calls.borrow(), 0, "no link was created");
        assert_eq!(*mail.sent.borrow(), 0);
        assert_eq!(get_invoice(&conn, id).unwrap().status, "draft");
        assert!(preview_invoice_email(&conn, id, "Initech", "", None).is_err());
    }

    #[test]
    fn a_client_with_no_email_fails_at_precheck_before_any_network_call() {
        let (_d, conn) = test_conn();
        let cid = add_client(&conn, "Globex", None, None, None).unwrap();
        let items = vec![NewLineItem {
            description: "W".into(),
            quantity: 1.0,
            unit_amount: 100.0,
        }];
        let id = create_invoice(&conn, cid, "2026-08-04", None, "USD", &items, None, None).unwrap();

        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        let failure = send_invoice_traced(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap_err();

        assert_eq!(failure.step, SendStep::Precheck);
        assert_eq!(failure.completed, vec![SendStep::Load]);
        assert!(
            matches!(
                failure.source,
                NigelError::Conflict {
                    code: "client_missing_email",
                    ..
                }
            ),
            "got: {:?}",
            failure.source
        );
        assert_eq!(*gw.create_calls.borrow(), 0, "no link was created");
        assert_eq!(*mail.sent.borrow(), 0);
    }

    #[test]
    fn a_void_invoice_fails_at_precheck_with_the_data_layers_own_conflict() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        crate::invoicing::invoices::void_invoice(&conn, id, "2026-08-06").unwrap();
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };

        let failure = send_invoice_traced(
            &conn,
            id,
            "2026-08-07",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &FakeMail::default(),
        )
        .unwrap_err();

        assert_eq!(failure.step, SendStep::Precheck);
        assert!(matches!(
            failure.source,
            NigelError::Conflict { code: "void", .. }
        ));
        assert_eq!(failure.invoice_status.as_deref(), Some("void"));
    }

    /// The wrapper's contract: `cli/invoice.rs` and every test above it see the
    /// public URL and the same error text they always did.
    #[test]
    fn send_invoice_still_returns_the_public_url_and_the_same_error_text() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();

        let url = send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();
        assert!(url.public_url.starts_with("https://billing.example.com/i/"));

        let (_d2, other) = test_conn();
        let second = seed(&other);
        let err = send_invoice(
            &other,
            second,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &ForbiddenPub,
            &mail,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("SignatureDoesNotMatch"),
            "got: {err}"
        );
    }

    #[test]
    fn resend_reuses_existing_payment_link() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let gw = FakeGw {
            create_calls: RefCell::new(0),
        };
        let mail = FakeMail::default();
        send_invoice(
            &conn,
            id,
            "2026-08-04",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();
        send_invoice(
            &conn,
            id,
            "2026-08-05",
            &brand("billing@example.test"),
            None,
            &gw,
            &FakePub,
            &mail,
        )
        .unwrap();
        assert_eq!(*gw.create_calls.borrow(), 1); // created once, reused second time
    }
}
