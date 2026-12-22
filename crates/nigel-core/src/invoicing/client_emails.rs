//! Each client email assembled from its parts: the values its template fills
//! with, and the built-in wording it falls back to when no template is saved.
//! Every send, preview and dry run builds its email here, and so does the
//! Settings → Emails preview, from a sample record.

use rusqlite::Connection;

use crate::documents::model::RecipientRole;
use crate::documents::render::{
    cc_closing_subject, cc_email_line, email_subject, hello, render_cc_closing_email_text,
    render_document_email_text, render_signed_email_text, signed_subject, signer_or_default,
    Attached, CcClosing, Copied, PageContext, PageRecipient,
};
use crate::error::{NigelError, Result};
use crate::invoicing::document::{money, MoneySummary};
use crate::invoicing::email_templates::{
    fill_body, fill_subject, subject_fallback_note, EmailKind, SavedTemplate, TemplateValues,
};
use crate::invoicing::gateway::{Mailer, OutgoingMail};
use crate::invoicing::greeting::{
    append_sign_off, fill_placeholders, saved_sign_off, EmailPreview, GreetingKind, GreetingValues,
    PreviewEmail, PreviewRole, ReminderWording, PREVIEW_LINK_PLACEHOLDER,
};
use crate::invoicing::reminders::reminder_subject;
use crate::invoicing::render_text::{
    due_status, due_summary, render_email_text, render_reminder_text, InvoiceBlocks,
};
use crate::invoicing::send::invoice_email_subject;
use crate::models::{Invoice, InvoiceLineItem};

/// A subject and a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composed {
    pub subject: String,
    pub body: String,
    /// What the send should say about how the email was written: the saved
    /// subject filled to nothing and the built-in one was used.
    pub note: Option<String>,
}

/// What an invoice email is made from.
pub struct InvoiceEmail<'a> {
    pub invoice: &'a Invoice,
    pub items: &'a [InvoiceLineItem],
    pub money: &'a MoneySummary,
    pub payment_instructions: &'a str,
    pub company: &'a str,
    pub client_name: &'a str,
    /// The billing contact's name, when the contact has one.
    pub recipient_name: Option<&'a str>,
    pub page_url: &'a str,
    /// The greeting this send opens with, its placeholders unfilled.
    pub greeting: Option<&'a str>,
    pub sign_off: Option<&'a str>,
}

fn invoice_greeting_values(
    invoice: &Invoice,
    balance: f64,
    company: &str,
    client_name: &str,
    recipient_name: Option<&str>,
) -> GreetingValues {
    GreetingValues {
        full_name: recipient_name.unwrap_or_default().to_string(),
        client_name: client_name.to_string(),
        company_name: company.trim().to_string(),
        invoice_number: invoice.number.to_string(),
        amount_due: money(balance, &invoice.currency),
        due_date: invoice.due_date.clone().unwrap_or_default(),
        ..GreetingValues::default()
    }
}

pub fn invoice_email(template: &SavedTemplate, e: &InvoiceEmail<'_>) -> Composed {
    let names = invoice_greeting_values(
        e.invoice,
        e.money.balance,
        e.company,
        e.client_name,
        e.recipient_name,
    );
    let greeting = e.greeting.map(|text| fill_placeholders(text, &names));
    let values = TemplateValues::from_greeting(&names, greeting.as_deref(), e.sign_off)
        .with("invoiceNumber", names.invoice_number.clone())
        .with("amountDue", names.amount_due.clone())
        .with("dueDate", names.due_date.clone());
    let (subject, fell_back) = template.subject(&values, || {
        invoice_email_subject(e.company, e.invoice.number)
    });
    let blocks = InvoiceBlocks::of(e.invoice, e.items, e.money, e.payment_instructions);
    let values = values
        .with("subject", subject.clone())
        .with("invoiceDetails", blocks.details)
        .with("lineItems", blocks.line_items)
        .with("totals", blocks.totals)
        .with("notes", blocks.notes)
        .with("terms", blocks.terms)
        .with("paymentInstructions", blocks.payment)
        .with("payLink", e.page_url);
    let body = template.body(EmailKind::Invoice, &values, || {
        append_sign_off(
            render_email_text(
                e.invoice,
                e.items,
                e.money,
                e.payment_instructions,
                &subject,
                e.page_url,
                greeting.as_deref(),
            ),
            e.sign_off,
        )
    });
    Composed {
        subject,
        body,
        note: fell_back.then(|| subject_fallback_note(EmailKind::Invoice)),
    }
}

/// What a payment reminder is made from.
pub struct ReminderEmail<'a> {
    pub invoice: &'a Invoice,
    pub money: &'a MoneySummary,
    pub days_past_due: i64,
    pub company: &'a str,
    pub client_name: &'a str,
    pub recipient_name: Option<&'a str>,
    pub page_url: &'a str,
    pub wording: &'a ReminderWording,
}

pub fn reminder_email(template: &SavedTemplate, e: &ReminderEmail<'_>) -> Composed {
    let names = GreetingValues {
        days_overdue: e.days_past_due.max(0).to_string(),
        due_status: e
            .invoice
            .due_date
            .as_ref()
            .map(|_| due_status(e.days_past_due))
            .unwrap_or_default(),
        ..invoice_greeting_values(
            e.invoice,
            e.money.balance,
            e.company,
            e.client_name,
            e.recipient_name,
        )
    };
    let greeting = e.wording.greeting_for(&names);
    let sign_off = e.wording.sign_off.as_deref();
    let values = TemplateValues::from_greeting(&names, greeting.as_deref(), sign_off)
        .with("invoiceNumber", names.invoice_number.clone())
        .with("amountDue", names.amount_due.clone())
        .with("dueDate", names.due_date.clone())
        .with("daysOverdue", names.days_overdue.clone())
        .with("dueStatus", names.due_status.clone())
        .with("dueSummary", due_summary(e.invoice, e.days_past_due))
        .with("payLink", e.page_url);
    let (subject, fell_back) = template.subject(&values, || reminder_subject(e.invoice.number));
    let body = template.body(EmailKind::Reminder, &values, || {
        append_sign_off(
            render_reminder_text(
                e.invoice,
                e.money,
                e.days_past_due,
                e.page_url,
                greeting.as_deref(),
            ),
            sign_off,
        )
    });
    Composed {
        subject,
        body,
        note: fell_back.then(|| subject_fallback_note(EmailKind::Reminder)),
    }
}

/// The template a document email to `role` uses.
pub fn document_kind(role: RecipientRole) -> EmailKind {
    match role {
        RecipientRole::Signer => EmailKind::DocumentSigner,
        RecipientRole::Collaborator => EmailKind::DocumentCollaborator,
        RecipientRole::Cc => EmailKind::DocumentCc,
    }
}

/// The saved templates of the three document emails, read once per send.
#[derive(Debug, Clone, Default)]
pub struct DocumentTemplates {
    pub signer: SavedTemplate,
    pub collaborator: SavedTemplate,
    pub cc: SavedTemplate,
}

impl DocumentTemplates {
    pub fn load(conn: &Connection) -> Result<Self> {
        Ok(Self {
            signer: SavedTemplate::load(conn, EmailKind::DocumentSigner)?,
            collaborator: SavedTemplate::load(conn, EmailKind::DocumentCollaborator)?,
            cc: SavedTemplate::load(conn, EmailKind::DocumentCc)?,
        })
    }

    fn for_role(&self, role: RecipientRole) -> &SavedTemplate {
        match role {
            RecipientRole::Signer => &self.signer,
            RecipientRole::Collaborator => &self.collaborator,
            RecipientRole::Cc => &self.cc,
        }
    }
}

/// One recipient's document email. `greeting` is the send's, its
/// placeholders unfilled; a CC is greeted by name whatever it says.
pub fn document_email(
    templates: &DocumentTemplates,
    ctx: &PageContext<'_>,
    recipient: &PageRecipient<'_>,
    url: &str,
    greeting: Option<&str>,
    sign_off: Option<&str>,
) -> Composed {
    let kind = document_kind(recipient.role);
    let template = templates.for_role(recipient.role);
    let names = GreetingValues {
        full_name: recipient.name.to_string(),
        client_name: ctx.client_name.to_string(),
        company_name: ctx.company.to_string(),
        document_title: ctx.title.to_string(),
        ..GreetingValues::default()
    };
    let opening = match greeting.filter(|_| recipient.role != RecipientRole::Cc) {
        Some(text) => fill_placeholders(text, &names),
        None => hello(recipient.name),
    };
    let link = match recipient.role {
        RecipientRole::Signer => "signingLink",
        RecipientRole::Collaborator => "reviewLink",
        RecipientRole::Cc => "ccLink",
    };
    let values = TemplateValues::from_greeting(&names, Some(&opening), sign_off)
        .with("documentTitle", ctx.title)
        .with("version", ctx.version.to_string())
        .with("signerName", signer_or_default(ctx.signer))
        .with("ccLine", cc_email_line(ctx.cc))
        .with(link, url);
    let (subject, fell_back) = template.subject(&values, || {
        email_subject(ctx.company, ctx.title, recipient.role)
    });
    let body = template.body(kind, &values, || {
        append_sign_off(
            render_document_email_text(ctx, recipient, url, greeting),
            sign_off,
        )
    });
    Composed {
        subject,
        body,
        note: fell_back.then(|| subject_fallback_note(kind)),
    }
}

/// What a document reminder is made from.
pub struct DocumentReminderEmail<'a> {
    pub company: &'a str,
    pub client_name: &'a str,
    pub title: &'a str,
    pub version: i64,
    /// The day the version was sent, `YYYY-MM-DD`.
    pub sent_on: &'a str,
    pub role: RecipientRole,
    pub name: &'a str,
    pub url: &'a str,
    /// The signer's name, which a CC's reminder says the document waits on.
    pub signer: &'a str,
    /// The reminder's greeting, its placeholders unfilled; `None` greets the
    /// recipient by name. A CC is greeted by name whatever it says.
    pub greeting: Option<&'a str>,
    pub sign_off: Option<&'a str>,
}

/// The template a document reminder to `role` uses.
pub fn reminder_kind(role: RecipientRole) -> EmailKind {
    match role {
        RecipientRole::Cc => EmailKind::DocumentReminderCc,
        RecipientRole::Signer | RecipientRole::Collaborator => EmailKind::DocumentReminder,
    }
}

/// What a reminder asks of `role`.
fn waiting_for(role: RecipientRole) -> &'static str {
    match role {
        RecipientRole::Signer => "your signature",
        RecipientRole::Collaborator | RecipientRole::Cc => "your review",
    }
}

/// A reminder to one recipient, in the template [`reminder_kind`] names for
/// their role, which the caller loads. Its built-in wording is the default
/// template filled, so the two cannot drift apart.
pub fn document_reminder_email(
    template: &SavedTemplate,
    e: &DocumentReminderEmail<'_>,
) -> Composed {
    let kind = reminder_kind(e.role);
    let names = GreetingValues {
        full_name: e.name.to_string(),
        client_name: e.client_name.to_string(),
        company_name: e.company.to_string(),
        document_title: e.title.to_string(),
        ..GreetingValues::default()
    };
    let opening = match e.greeting.filter(|_| e.role != RecipientRole::Cc) {
        Some(text) => fill_placeholders(text, &names),
        None => hello(e.name),
    };
    let name = if e.version > 1 {
        format!("{} (version {})", e.title, e.version)
    } else {
        e.title.to_string()
    };
    let values = TemplateValues::from_greeting(&names, Some(&opening), e.sign_off)
        .with("documentTitle", e.title)
        .with("documentName", name)
        .with("version", e.version.to_string())
        .with("sentDate", crate::fmt::long_date(e.sent_on))
        .with("waitingFor", waiting_for(e.role))
        .with("signerName", signer_or_default(e.signer))
        .with(
            if e.role == RecipientRole::Cc {
                "ccLink"
            } else {
                "documentLink"
            },
            e.url,
        );
    let (subject, fell_back) =
        template.subject(&values, || fill_subject(kind.default_subject(), &values));
    let body = template.body(kind, &values, || {
        fill_body(kind, kind.default_body(), &values)
    });
    Composed {
        subject,
        body,
        note: fell_back.then(|| subject_fallback_note(kind)),
    }
}

/// What a CC's closing note is made from.
pub struct CcClosingEmail<'a> {
    pub closing: CcClosing,
    pub name: &'a str,
    pub company: &'a str,
    pub client_name: &'a str,
    pub title: &'a str,
    pub version: i64,
    pub url: Option<&'a str>,
    pub sign_off: Option<&'a str>,
    /// The operator's own line, which only a withdrawal carries.
    pub note: Option<&'a str>,
}

pub fn closing_kind(closing: CcClosing) -> EmailKind {
    match closing {
        CcClosing::Declined => EmailKind::CcDeclined,
        CcClosing::Withdrawn => EmailKind::CcWithdrawn,
    }
}

pub fn cc_closing_email(template: &SavedTemplate, e: &CcClosingEmail<'_>) -> Composed {
    let names = GreetingValues {
        full_name: e.name.to_string(),
        client_name: e.client_name.to_string(),
        company_name: e.company.to_string(),
        ..GreetingValues::default()
    };
    let values = TemplateValues::from_greeting(&names, Some(&hello(e.name)), e.sign_off)
        .with("documentTitle", e.title)
        .with("version", e.version.to_string())
        .with("ccLink", e.url.unwrap_or_default())
        .with("note", e.note.unwrap_or_default());
    let (subject, fell_back) = template.subject(&values, || {
        cc_closing_subject(e.company, e.title, e.closing)
    });
    let body = template.body(closing_kind(e.closing), &values, || {
        append_sign_off(
            render_cc_closing_email_text(
                e.name, e.company, e.title, e.version, e.closing, e.url, e.note,
            ),
            e.sign_off,
        )
    });
    Composed {
        subject,
        body,
        note: fell_back.then(|| subject_fallback_note(closing_kind(e.closing))),
    }
}

/// What the email to a withdrawn document's signer or collaborator is made
/// from.
pub struct DocumentWithdrawnEmail<'a> {
    pub company: &'a str,
    pub client_name: &'a str,
    pub title: &'a str,
    pub version: i64,
    /// The day the version was sent, `YYYY-MM-DD`.
    pub sent_on: &'a str,
    pub name: &'a str,
    /// The greeting, its placeholders unfilled; `None` greets the recipient
    /// by name, and an empty one opens with none.
    pub greeting: Option<&'a str>,
    pub sign_off: Option<&'a str>,
    pub note: Option<&'a str>,
    /// Whether the online responses were checked before the withdrawal. When
    /// they were not, someone may already have signed, and the email says
    /// what becomes of that.
    pub responses_checked: bool,
}

/// What a withdrawal email says when the online responses could not be
/// checked first.
pub const RESPONSES_UNCHECKED_LINE: &str =
    "If you had already signed it or replied, that response will not go ahead.";

/// What a voided invoice's email says when Stripe could not be checked for a
/// payment first.
pub const PAYMENTS_UNCHECKED_LINE: &str =
    "If you have already paid it, please reply to this email so we can put it right.";

/// What a voided invoice's email says once Stripe has been checked.
pub const NOTHING_OWED_LINE: &str = "Nothing is owed on it.";

/// The email to one signer or collaborator of a withdrawn document. Its
/// built-in wording is the default template filled.
pub fn document_withdrawn_email(
    template: &SavedTemplate,
    e: &DocumentWithdrawnEmail<'_>,
) -> Composed {
    let kind = EmailKind::DocumentWithdrawn;
    let names = GreetingValues {
        full_name: e.name.to_string(),
        client_name: e.client_name.to_string(),
        company_name: e.company.to_string(),
        document_title: e.title.to_string(),
        ..GreetingValues::default()
    };
    let opening = match e.greeting {
        Some(text) => fill_placeholders(text, &names),
        None => hello(e.name),
    };
    let values = TemplateValues::from_greeting(&names, Some(&opening), e.sign_off)
        .with("documentTitle", e.title)
        .with("documentName", document_name(e.title, e.version))
        .with("version", e.version.to_string())
        .with("sentDate", crate::fmt::long_date(e.sent_on))
        .with(
            "responseStatus",
            if e.responses_checked {
                ""
            } else {
                RESPONSES_UNCHECKED_LINE
            },
        )
        .with("note", e.note.unwrap_or_default());
    filled(kind, template, &values)
}

/// How a void left the payment link, which is all the voided email may say
/// about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayLinkState {
    /// There was no link, and no page still offering to take payment.
    None,
    /// The link was turned off.
    Off,
    /// Something that takes payment is still live.
    StillLive,
}

impl PayLinkState {
    pub fn sentence(self) -> &'static str {
        match self {
            PayLinkState::None => "",
            PayLinkState::Off => "The payment link has been turned off.",
            PayLinkState::StillLive => "Please don't pay through the link in the earlier email.",
        }
    }
}

/// What a voided invoice's email is made from.
pub struct InvoiceVoidedEmail<'a> {
    pub invoice: &'a Invoice,
    pub company: &'a str,
    pub client_name: &'a str,
    /// The person the email is addressed to, when they have a name.
    pub recipient_name: Option<&'a str>,
    /// The day the invoice was sent, `YYYY-MM-DD`.
    pub sent_on: &'a str,
    pub pay_link: PayLinkState,
    /// Whether Stripe was checked for a payment before the void. Only then
    /// may the email say that nothing is owed.
    pub payments_checked: bool,
    /// The greeting, its placeholders unfilled; `None` greets the recipient
    /// by name, and an empty one opens with none.
    pub greeting: Option<&'a str>,
    pub sign_off: Option<&'a str>,
    pub note: Option<&'a str>,
}

/// The email that tells a client an invoice is void. Its built-in wording is
/// the default template filled.
pub fn invoice_voided_email(template: &SavedTemplate, e: &InvoiceVoidedEmail<'_>) -> Composed {
    let kind = EmailKind::InvoiceVoided;
    let names = invoice_greeting_values(
        e.invoice,
        e.invoice.total,
        e.company,
        e.client_name,
        e.recipient_name,
    );
    let greeting = match e.greeting {
        Some(text) => fill_placeholders(text, &names),
        None => hello(e.recipient_name.unwrap_or(e.client_name)),
    };
    let values = TemplateValues::from_greeting(&names, Some(&greeting), e.sign_off)
        .with("invoiceNumber", names.invoice_number.clone())
        .with("invoiceTotal", money(e.invoice.total, &e.invoice.currency))
        .with("sentDate", crate::fmt::long_date(e.sent_on))
        .with(
            "owedStatus",
            if e.payments_checked {
                NOTHING_OWED_LINE
            } else {
                PAYMENTS_UNCHECKED_LINE
            },
        )
        .with("payLinkStatus", e.pay_link.sentence())
        .with("note", e.note.unwrap_or_default());
    filled(kind, template, &values)
}

/// A title, with its version after it from the second version on.
fn document_name(title: &str, version: i64) -> String {
    if version > 1 {
        format!("{title} (version {version})")
    } else {
        title.to_string()
    }
}

/// `template` filled with `values`, falling back to `kind`'s defaults.
fn filled(kind: EmailKind, template: &SavedTemplate, values: &TemplateValues) -> Composed {
    let (subject, fell_back) =
        template.subject(values, || fill_subject(kind.default_subject(), values));
    let body = template.body(kind, values, || {
        fill_body(kind, kind.default_body(), values)
    });
    Composed {
        subject,
        body,
        note: fell_back.then(|| subject_fallback_note(kind)),
    }
}

/// What a signed copy's email is made from.
pub struct SignedEmail<'a> {
    pub name: &'a str,
    pub company: &'a str,
    pub client_name: &'a str,
    pub title: &'a str,
    pub version: i64,
    pub signed_by: &'a [String],
    pub url: Option<&'a str>,
    pub attached: Attached,
    pub sign_off: Option<&'a str>,
}

pub fn signed_email(template: &SavedTemplate, e: &SignedEmail<'_>) -> Composed {
    let names = GreetingValues {
        full_name: e.name.to_string(),
        client_name: e.client_name.to_string(),
        company_name: e.company.to_string(),
        ..GreetingValues::default()
    };
    let values = TemplateValues::from_greeting(&names, Some(&hello(e.name)), e.sign_off)
        .with("documentTitle", e.title)
        .with("version", e.version.to_string())
        .with("attached", e.attached.clause())
        .with("signedBy", e.signed_by.join("\n"))
        .with("documentLink", e.url.unwrap_or_default());
    let (subject, fell_back) = template.subject(&values, || signed_subject(e.company, e.title));
    let body = template.body(EmailKind::Signed, &values, || {
        append_sign_off(
            render_signed_email_text(e.name, e.title, e.version, e.signed_by, e.url, e.attached),
            e.sign_off,
        )
    });
    Composed {
        subject,
        body,
        note: fell_back.then(|| subject_fallback_note(EmailKind::Signed)),
    }
}

// -- the sample record ------------------------------------------------------

/// Who a sample email is addressed to. Fictional, so a preview never shows a
/// real client and a test never names one.
pub const SAMPLE_CLIENT: &str = "Cedar Systems";
pub const SAMPLE_CONTACT: &str = "Pat Example";
pub const SAMPLE_ADDRESS: &str = "pat@cedar.example";
pub const SAMPLE_SIGNER: &str = "Pat Example";
pub const SAMPLE_CC: &str = "Sam Example";
pub const SAMPLE_CC_ADDRESS: &str = "sam@cedar.example";

fn sample_invoice() -> (Invoice, Vec<InvoiceLineItem>) {
    let item = |position, description: &str, quantity: f64, unit_amount: f64| InvoiceLineItem {
        id: None,
        invoice_id: None,
        description: description.into(),
        quantity,
        unit_amount,
        line_total: quantity * unit_amount,
        position,
    };
    let items = vec![
        item(0, "Website maintenance", 1.0, 1200.0),
        item(1, "Hosting", 3.0, 50.0),
    ];
    let invoice = Invoice {
        id: 0,
        number: 1001,
        client_id: 0,
        issue_date: "2026-11-02".into(),
        due_date: Some("2026-12-02".into()),
        status: "sent".into(),
        currency: "USD".into(),
        subtotal: 1350.0,
        tax: 0.0,
        total: 1350.0,
        notes: Some("Thanks for your business.".into()),
        terms: Some("Net 30".into()),
        token: String::new(),
        stripe_payment_link_id: None,
        stripe_payment_link_url: None,
        published_at: None,
        voided_at: None,
    };
    (invoice, items)
}

const SAMPLE_DOCUMENT: &str = "Website rebuild proposal";
const SAMPLE_SENT_ON: &str = "2026-11-12";
/// The line a sample cancellation carries, so a preview shows where it goes.
const SAMPLE_NOTE: &str = "A corrected version will follow.";

/// Days from the due date the sample reminders are written for: one this
/// many days before it, a heads-up, and one this many days after, a chase.
const SAMPLE_DAYS_PAST_DUE: i64 = 3;

/// `kind` with `subject` and `body` as its template, filled from a sample
/// record with the letterhead's real greeting, sign-off and business name.
/// Reads the database and writes nothing.
pub fn sample(
    conn: &Connection,
    kind: EmailKind,
    template: &SavedTemplate,
) -> Result<EmailPreview> {
    let company = crate::invoicing::wiring::company_name(conn);
    let company = company.trim();
    let sign_off = saved_sign_off(conn)?;
    let sign_off = sign_off.as_deref();
    let to = crate::invoicing::mailgun::format_address(Some(SAMPLE_CONTACT), SAMPLE_ADDRESS);
    let link = PREVIEW_LINK_PLACEHOLDER;
    let mut heads_up: Option<Composed> = None;
    let (role, composed, attachments) = match kind {
        EmailKind::Invoice => {
            let (invoice, items) = sample_invoice();
            let money = MoneySummary::of(&invoice, 0.0);
            let profile = crate::invoicing::wiring::company_profile(conn);
            let greeting = GreetingKind::Invoice.saved_default(conn)?;
            let greeting = crate::invoicing::greeting::resolve_greeting(
                None,
                &greeting,
                GreetingKind::Invoice,
            )?;
            let composed = invoice_email(
                template,
                &InvoiceEmail {
                    invoice: &invoice,
                    items: &items,
                    money: &money,
                    payment_instructions: profile.payment_instructions(),
                    company,
                    client_name: SAMPLE_CLIENT,
                    recipient_name: Some(SAMPLE_CONTACT),
                    page_url: link,
                    greeting: greeting.as_deref(),
                    sign_off,
                },
            );
            (
                PreviewRole::Client,
                composed,
                vec![crate::invoicing::gateway::INVOICE_ATTACHMENT.to_string()],
            )
        }
        EmailKind::Reminder => {
            let (invoice, _) = sample_invoice();
            let money = MoneySummary::of(&invoice, 0.0);
            let wording = ReminderWording::saved(conn)?;
            let at = |days_past_due| {
                reminder_email(
                    template,
                    &ReminderEmail {
                        invoice: &invoice,
                        money: &money,
                        days_past_due,
                        company,
                        client_name: SAMPLE_CLIENT,
                        recipient_name: Some(SAMPLE_CONTACT),
                        page_url: link,
                        wording: &wording,
                    },
                )
            };
            heads_up = Some(at(-SAMPLE_DAYS_PAST_DUE));
            (PreviewRole::Client, at(SAMPLE_DAYS_PAST_DUE), Vec::new())
        }
        EmailKind::DocumentSigner | EmailKind::DocumentCollaborator | EmailKind::DocumentCc => {
            let role = match kind {
                EmailKind::DocumentSigner => RecipientRole::Signer,
                EmailKind::DocumentCollaborator => RecipientRole::Collaborator,
                _ => RecipientRole::Cc,
            };
            let greeting = GreetingKind::Document.saved_default(conn)?;
            let greeting = crate::invoicing::greeting::resolve_greeting(
                None,
                &greeting,
                GreetingKind::Document,
            )?;
            let cc = [Copied {
                name: SAMPLE_CC.into(),
                email: SAMPLE_CC_ADDRESS.into(),
            }];
            let ctx = PageContext {
                company,
                client_name: SAMPLE_CLIENT,
                kind: "proposal",
                title: SAMPLE_DOCUMENT,
                token: "",
                version: 1,
                checksum: "",
                pdf_href: "",
                logo_src: None,
                signer: SAMPLE_SIGNER,
                cc: &cc,
            };
            let name = if role == RecipientRole::Cc {
                SAMPLE_CC
            } else {
                SAMPLE_CONTACT
            };
            let templates = DocumentTemplates {
                signer: template.clone(),
                collaborator: template.clone(),
                cc: template.clone(),
            };
            let composed = document_email(
                &templates,
                &ctx,
                &PageRecipient {
                    token: "",
                    role,
                    name,
                },
                link,
                greeting.as_deref(),
                sign_off,
            );
            let preview_role = match role {
                RecipientRole::Signer => PreviewRole::Signer,
                RecipientRole::Collaborator => PreviewRole::Collaborator,
                RecipientRole::Cc => PreviewRole::Cc,
            };
            (
                preview_role,
                composed,
                vec![crate::documents::render::attachment_name(
                    SAMPLE_DOCUMENT,
                    1,
                )],
            )
        }
        EmailKind::CcDeclined | EmailKind::CcWithdrawn => {
            let closing = if kind == EmailKind::CcDeclined {
                CcClosing::Declined
            } else {
                CcClosing::Withdrawn
            };
            let composed = cc_closing_email(
                template,
                &CcClosingEmail {
                    closing,
                    name: SAMPLE_CC,
                    company,
                    client_name: SAMPLE_CLIENT,
                    title: SAMPLE_DOCUMENT,
                    version: 1,
                    url: Some(link),
                    sign_off,
                    note: (closing == CcClosing::Withdrawn).then_some(SAMPLE_NOTE),
                },
            );
            (PreviewRole::Cc, composed, Vec::new())
        }
        EmailKind::DocumentWithdrawn => {
            let composed = document_withdrawn_email(
                template,
                &DocumentWithdrawnEmail {
                    company,
                    client_name: SAMPLE_CLIENT,
                    title: SAMPLE_DOCUMENT,
                    version: 1,
                    sent_on: SAMPLE_SENT_ON,
                    name: SAMPLE_SIGNER,
                    greeting: None,
                    sign_off,
                    note: Some(SAMPLE_NOTE),
                    responses_checked: true,
                },
            );
            (PreviewRole::Signer, composed, Vec::new())
        }
        EmailKind::InvoiceVoided => {
            let (invoice, _) = sample_invoice();
            let composed = invoice_voided_email(
                template,
                &InvoiceVoidedEmail {
                    invoice: &invoice,
                    company,
                    client_name: SAMPLE_CLIENT,
                    recipient_name: Some(SAMPLE_CONTACT),
                    sent_on: &invoice.issue_date,
                    pay_link: PayLinkState::Off,
                    payments_checked: true,
                    greeting: None,
                    sign_off,
                    note: Some(SAMPLE_NOTE),
                },
            );
            (PreviewRole::Client, composed, Vec::new())
        }
        EmailKind::DocumentReminder => {
            let greeting = GreetingKind::Document.saved_default(conn)?;
            let greeting = crate::invoicing::greeting::resolve_greeting(
                None,
                &greeting,
                GreetingKind::Document,
            )?;
            let composed = document_reminder_email(
                template,
                &DocumentReminderEmail {
                    company,
                    client_name: SAMPLE_CLIENT,
                    title: SAMPLE_DOCUMENT,
                    version: 1,
                    sent_on: SAMPLE_SENT_ON,
                    role: RecipientRole::Signer,
                    name: SAMPLE_CONTACT,
                    url: link,
                    signer: SAMPLE_SIGNER,
                    greeting: greeting.as_deref(),
                    sign_off,
                },
            );
            (PreviewRole::Signer, composed, Vec::new())
        }
        EmailKind::DocumentReminderCc => {
            let composed = document_reminder_email(
                template,
                &DocumentReminderEmail {
                    company,
                    client_name: SAMPLE_CLIENT,
                    title: SAMPLE_DOCUMENT,
                    version: 1,
                    sent_on: SAMPLE_SENT_ON,
                    role: RecipientRole::Cc,
                    name: SAMPLE_CC,
                    url: link,
                    signer: SAMPLE_SIGNER,
                    greeting: None,
                    sign_off,
                },
            );
            (PreviewRole::Cc, composed, Vec::new())
        }
        EmailKind::Signed => {
            let signed_by = [crate::documents::render::signed_by_line(
                crate::documents::model::SignatureRole::Client,
                SAMPLE_SIGNER,
                Some("Director of Operations"),
                Some(SAMPLE_CLIENT),
                "2026-11-20",
            )];
            let composed = signed_email(
                template,
                &SignedEmail {
                    name: SAMPLE_CONTACT,
                    company,
                    client_name: SAMPLE_CLIENT,
                    title: SAMPLE_DOCUMENT,
                    version: 1,
                    signed_by: &signed_by,
                    url: Some(link),
                    attached: Attached::ExecutedCopy,
                    sign_off,
                },
            );
            (
                PreviewRole::Signer,
                composed,
                vec![crate::documents::render::attachment_name(
                    SAMPLE_DOCUMENT,
                    1,
                )],
            )
        }
    };
    let to = if matches!(role, PreviewRole::Cc) {
        crate::invoicing::mailgun::format_address(Some(SAMPLE_CC), SAMPLE_CC_ADDRESS)
    } else {
        to
    };
    let email = |label: Option<String>, composed: Composed| PreviewEmail {
        label,
        role,
        to: to.clone(),
        cc: Vec::new(),
        subject: composed.subject,
        body: composed.body,
        attachments: attachments.clone(),
    };
    let emails = match heads_up {
        Some(before) => vec![
            email(
                Some(format!("{SAMPLE_DAYS_PAST_DUE} days before the due date")),
                before,
            ),
            email(
                Some(format!("{SAMPLE_DAYS_PAST_DUE} days overdue")),
                composed,
            ),
        ],
        None => vec![email(None, composed)],
    };
    Ok(EmailPreview {
        emails,
        link_placeholders: vec![PREVIEW_LINK_PLACEHOLDER.into()],
    })
}

/// What a test email's subject starts with.
pub const TEST_SUBJECT_PREFIX: &str = "[Test] ";

/// The sample email, marked as a test, sent to `operator` and nobody else.
/// Returns the message as sent. Attachments are not sent: a test is about
/// the wording.
pub fn send_test<M: Mailer>(
    conn: &Connection,
    kind: EmailKind,
    template: &SavedTemplate,
    operator: &str,
    mailer: &M,
) -> Result<PreviewEmail> {
    let operator = operator.trim();
    if operator.is_empty() || !operator.contains('@') {
        return Err(NigelError::Invalid(
            "There is no address of yours to send a test to.".into(),
        ));
    }
    crate::invoicing::mailgun::validate_header_value(operator, "your address")?;
    let preview = sample(conn, kind, template)?;
    let sample = preview
        .emails
        .into_iter()
        .last()
        .ok_or_else(|| NigelError::Other("The sample email was not built.".into()))?;
    let subject = format!("{TEST_SUBJECT_PREFIX}{}", sample.subject);
    let body = format!(
        "This is a test of your \u{201c}{}\u{201d} email, sent only to you. It is filled with sample values, not a client's, and no client received it.\n\n----------\n\n{}",
        kind.label(),
        sample.body
    );
    mailer.send(&OutgoingMail {
        to: operator,
        cc: &[],
        subject: &subject,
        text: &body,
        attachments: &[],
    })?;
    Ok(PreviewEmail {
        label: None,
        role: sample.role,
        to: operator.to_string(),
        cc: Vec::new(),
        subject,
        body,
        attachments: Vec::new(),
    })
}

#[cfg(test)]
#[path = "client_emails_tests.rs"]
mod tests;
