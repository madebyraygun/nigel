//! The subject and body of every email Nigel sends a client, as plain-text
//! templates the operator may edit under Settings → Emails.
//!
//! A template uses the greetings' `${name}` syntax and checks: an unknown
//! name or an unclosed `${` is refused, and so is a subject over
//! [`SUBJECT_MAX_CHARS`] or a body over [`BODY_MAX_CHARS`]. A subject may not
//! hold a line break or another control character, and a body must carry the
//! link its email exists to deliver.
//!
//! The built-in wording is the default and is not stored: only a subject or
//! body that differs from it is saved, in the `metadata` table. An email with
//! nothing saved is rendered by the built-in renderers, and
//! [`EmailKind::default_body`] is their wording written as a template, the
//! text the editor starts from; the two read the same.
//!
//! Filling a body leaves out a block with nothing to say. A paragraph that is
//! only placeholders, perhaps after a short label such as `Notes:`, is left out
//! when they all come out empty; so is a line of nothing but empty
//! placeholders. Any other words the operator wrote stay.

use std::collections::BTreeMap;

use rusqlite::Connection;
use serde::Serialize;

use crate::error::{NigelError, Result};
use crate::invoicing::greeting::{
    check_names, placeholder_tokens, refused, GreetingProblem, GreetingValues,
};

/// The longest subject template, in characters.
pub const SUBJECT_MAX_CHARS: usize = 200;
/// The longest body template, in characters.
pub const BODY_MAX_CHARS: usize = 10_000;
/// The longest label a paragraph of placeholders may open with and still be
/// left out when they are all empty, such as `Notes:` or `Pay now:`.
const LABEL_MAX_CHARS: usize = 40;
const LABEL_WORDS_MAX: usize = 3;

/// One email a client receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum EmailKind {
    /// The email that carries an invoice, sent by hand or on a schedule.
    Invoice,
    /// A payment reminder, before or after the due date.
    Reminder,
    /// A document to its signer.
    DocumentSigner,
    /// A document to a collaborator, who reviews and may request changes.
    DocumentCollaborator,
    /// A document to someone copied on its signing.
    DocumentCc,
    /// To a CC, when the signer declined.
    CcDeclined,
    /// To a CC, when the operator withdrew the document.
    CcWithdrawn,
    /// The signed copy, to every recipient once a document is executed.
    Signed,
    /// A reminder to a signer or collaborator that a sent document still
    /// waits on them, with the link they were sent.
    DocumentReminder,
    /// To someone copied, when a reminder goes out: the document still
    /// waits on its signer, who has been reminded, with their read-only link.
    DocumentReminderCc,
    /// To a signer or collaborator, when the operator withdrew a document
    /// they were sent.
    DocumentWithdrawn,
    /// To whoever an invoice was emailed to, when it is voided.
    InvoiceVoided,
}

/// Which half of a template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Subject,
    Body,
}

impl Part {
    fn word(self) -> &'static str {
        match self {
            Part::Subject => "subject",
            Part::Body => "body",
        }
    }
}

/// The placeholders every email offers.
const SHARED: &[&str] = &[
    "greeting",
    "signOff",
    "firstName",
    "fullName",
    "clientName",
    "companyName",
];

/// The placeholders that fill with more than one line, which a subject may
/// not name.
const MULTI_LINE: &[&str] = &[
    "greeting",
    "signOff",
    "invoiceDetails",
    "lineItems",
    "totals",
    "notes",
    "terms",
    "paymentInstructions",
    "ccLine",
    "signedBy",
    "note",
];

const INVOICE: &[&str] = &[
    "invoiceNumber",
    "amountDue",
    "dueDate",
    "subject",
    "invoiceDetails",
    "lineItems",
    "totals",
    "notes",
    "terms",
    "paymentInstructions",
    "payLink",
];

const REMINDER: &[&str] = &[
    "invoiceNumber",
    "amountDue",
    "dueDate",
    "daysOverdue",
    "dueStatus",
    "dueSummary",
    "payLink",
];

const DOCUMENT_SIGNER: &[&str] = &["documentTitle", "version", "ccLine", "signingLink"];
const DOCUMENT_COLLABORATOR: &[&str] = &["documentTitle", "version", "ccLine", "reviewLink"];
const DOCUMENT_CC: &[&str] = &["documentTitle", "version", "signerName", "ccLine", "ccLink"];
const CC_DECLINED: &[&str] = &["documentTitle", "version", "ccLink"];
const CC_WITHDRAWN: &[&str] = &["documentTitle", "version", "ccLink", "note"];
const DOCUMENT_WITHDRAWN: &[&str] = &[
    "documentTitle",
    "documentName",
    "version",
    "sentDate",
    "responseStatus",
    "note",
];
const INVOICE_VOIDED: &[&str] = &[
    "invoiceNumber",
    "invoiceTotal",
    "sentDate",
    "owedStatus",
    "payLinkStatus",
    "note",
];
const DOCUMENT_REMINDER: &[&str] = &[
    "documentTitle",
    "documentName",
    "version",
    "sentDate",
    "waitingFor",
    "documentLink",
];
const DOCUMENT_REMINDER_CC: &[&str] = &[
    "documentTitle",
    "documentName",
    "version",
    "sentDate",
    "signerName",
    "ccLink",
];
const SIGNED: &[&str] = &[
    "documentTitle",
    "version",
    "attached",
    "signedBy",
    "documentLink",
];

impl EmailKind {
    pub const ALL: [EmailKind; 12] = [
        EmailKind::Invoice,
        EmailKind::Reminder,
        EmailKind::DocumentSigner,
        EmailKind::DocumentCollaborator,
        EmailKind::DocumentCc,
        EmailKind::CcDeclined,
        EmailKind::CcWithdrawn,
        EmailKind::Signed,
        EmailKind::DocumentReminder,
        EmailKind::DocumentReminderCc,
        EmailKind::DocumentWithdrawn,
        EmailKind::InvoiceVoided,
    ];

    /// The name the CLI and the API know the email by.
    pub fn key(self) -> &'static str {
        match self {
            EmailKind::Invoice => "invoice",
            EmailKind::Reminder => "reminder",
            EmailKind::DocumentSigner => "document-signer",
            EmailKind::DocumentCollaborator => "document-collaborator",
            EmailKind::DocumentCc => "document-cc",
            EmailKind::CcDeclined => "cc-declined",
            EmailKind::CcWithdrawn => "cc-withdrawn",
            EmailKind::Signed => "signed",
            EmailKind::DocumentReminder => "document-reminder",
            EmailKind::DocumentReminderCc => "document-reminder-cc",
            EmailKind::DocumentWithdrawn => "document-withdrawn",
            EmailKind::InvoiceVoided => "invoice-voided",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The email's name in a list: `Invoice`, `Document to the signer`.
    pub fn label(self) -> &'static str {
        match self {
            EmailKind::Invoice => "Invoice",
            EmailKind::Reminder => "Payment reminder",
            EmailKind::DocumentSigner => "Document to the signer",
            EmailKind::DocumentCollaborator => "Document to a collaborator",
            EmailKind::DocumentCc => "Document to someone copied",
            EmailKind::CcDeclined => "Declined, to someone copied",
            EmailKind::CcWithdrawn => "Withdrawn, to someone copied",
            EmailKind::Signed => "Signed copy",
            EmailKind::DocumentReminder => "Document reminder",
            EmailKind::DocumentReminderCc => "Document reminder, to someone copied",
            EmailKind::DocumentWithdrawn => "Withdrawn, to the signer and collaborators",
            EmailKind::InvoiceVoided => "Invoice voided",
        }
    }

    /// When the email goes out, in a sentence.
    pub fn description(self) -> &'static str {
        match self {
            EmailKind::Invoice => {
                "Carries each invoice, sent by hand or on a schedule, with the PDF attached."
            }
            EmailKind::Reminder => {
                "Reminds a client of an unpaid invoice, before the due date or after it."
            }
            EmailKind::DocumentSigner => {
                "Sends a document to its signer, with the PDF attached and the link to sign."
            }
            EmailKind::DocumentCollaborator => {
                "Sends a document to a collaborator, who can review it and request changes."
            }
            EmailKind::DocumentCc => {
                "Tells someone copied on a signing that the document went out, with the PDF attached."
            }
            EmailKind::CcDeclined => "Tells the people copied that the signer declined.",
            EmailKind::CcWithdrawn => "Tells the people copied that you withdrew the document.",
            EmailKind::Signed => {
                "Sends every recipient the signed copy once the document is fully signed."
            }
            EmailKind::DocumentReminder => {
                "Reminds the signer and collaborators that a sent document is still waiting on them, with the link they were sent."
            }
            EmailKind::DocumentReminderCc => {
                "Tells the people copied that a sent document is still waiting for signature and the signer has been reminded, with their read-only link."
            }
            EmailKind::DocumentWithdrawn => {
                "Tells the signer and collaborators of a sent document that you withdrew it."
            }
            EmailKind::InvoiceVoided => {
                "Tells the people an invoice was emailed to that it is cancelled and nothing is owed on it."
            }
        }
    }

    fn own(self) -> &'static [&'static str] {
        match self {
            EmailKind::Invoice => INVOICE,
            EmailKind::Reminder => REMINDER,
            EmailKind::DocumentSigner => DOCUMENT_SIGNER,
            EmailKind::DocumentCollaborator => DOCUMENT_COLLABORATOR,
            EmailKind::DocumentCc => DOCUMENT_CC,
            EmailKind::CcDeclined => CC_DECLINED,
            EmailKind::CcWithdrawn => CC_WITHDRAWN,
            EmailKind::DocumentWithdrawn => DOCUMENT_WITHDRAWN,
            EmailKind::InvoiceVoided => INVOICE_VOIDED,
            EmailKind::Signed => SIGNED,
            EmailKind::DocumentReminder => DOCUMENT_REMINDER,
            EmailKind::DocumentReminderCc => DOCUMENT_REMINDER_CC,
        }
    }

    /// Every placeholder this email's `part` may name.
    pub fn placeholders(self, part: Part) -> Vec<&'static str> {
        SHARED
            .iter()
            .chain(self.own())
            .copied()
            .filter(|name| part == Part::Body || (!MULTI_LINE.contains(name) && *name != "subject"))
            .collect()
    }

    /// The placeholders a body must carry: the link the email exists to
    /// deliver.
    pub fn required(self) -> &'static [&'static str] {
        match self {
            EmailKind::Invoice | EmailKind::Reminder => &["payLink"],
            EmailKind::DocumentSigner => &["signingLink"],
            EmailKind::DocumentCollaborator => &["reviewLink"],
            EmailKind::DocumentCc | EmailKind::DocumentReminderCc => &["ccLink"],
            EmailKind::DocumentReminder => &["documentLink"],
            EmailKind::CcDeclined
            | EmailKind::CcWithdrawn
            | EmailKind::Signed
            | EmailKind::DocumentWithdrawn
            | EmailKind::InvoiceVoided => &[],
        }
    }

    /// The built-in subject, written as a template.
    pub fn default_subject(self) -> &'static str {
        match self {
            EmailKind::Invoice => "Invoice #${invoiceNumber} from ${companyName}",
            EmailKind::Reminder => "Reminder: invoice ${invoiceNumber}",
            EmailKind::DocumentSigner => {
                "Please review and sign: ${documentTitle} for ${companyName}"
            }
            EmailKind::DocumentCollaborator => "Please review: ${documentTitle} for ${companyName}",
            EmailKind::DocumentCc => "Sent for signature: ${documentTitle} for ${companyName}",
            EmailKind::CcDeclined => "Declined: ${documentTitle} for ${companyName}",
            EmailKind::CcWithdrawn => "Withdrawn: ${documentTitle} for ${companyName}",
            EmailKind::Signed => "Signed: ${documentTitle} for ${companyName}",
            EmailKind::DocumentReminder => "Reminder: ${documentTitle} for ${companyName}",
            EmailKind::DocumentReminderCc => {
                "Awaiting signature: ${documentTitle} for ${companyName}"
            }
            EmailKind::DocumentWithdrawn => "Withdrawn: ${documentTitle} for ${companyName}",
            EmailKind::InvoiceVoided => "Canceled: invoice #${invoiceNumber} from ${companyName}",
        }
    }

    /// The built-in body, written as a template.
    pub fn default_body(self) -> &'static str {
        match self {
            EmailKind::Invoice => "${greeting}\n\n${subject}\n\n${invoiceDetails}\n\n${lineItems}\n\n${totals}\n\nPay now: ${payLink}\n\nNotes:\n${notes}\n\nTerms:\n${terms}\n\nPayment:\n${paymentInstructions}\n\nThe invoice is also attached as a PDF.\n\n${signOff}",
            EmailKind::Reminder => "${greeting}\n\n${dueSummary}\n\nAmount outstanding: ${amountDue}\n\nPay now: ${payLink}\n\nIf you've already paid, please ignore this.\n\n${signOff}",
            EmailKind::DocumentSigner => "${greeting}\n\nPlease review the attached document and respond using the link below.\n\n${documentTitle} (version ${version})\n${ccLine}\n${signingLink}\n\n${signOff}",
            EmailKind::DocumentCollaborator => "${greeting}\n\nThe attached document is shared for your review. You can request changes using the link below.\n\n${documentTitle} (version ${version})\n${ccLine}\n${reviewLink}\n\n${signOff}",
            EmailKind::DocumentCc => "${greeting}\n\nThe attached document has been sent to ${signerName} for signature, and you are copied for your records. There is nothing for you to sign; the link below shows where signing stands, and you will be emailed when it is complete.\n\n${documentTitle} (version ${version})\n${ccLine}\n${ccLink}\n\n${signOff}",
            EmailKind::CcDeclined => "${greeting}\n\nThis document was declined, so it will not be signed. Nothing further is needed from you.\n\n${documentTitle} (version ${version})\n${ccLink}\n\n${signOff}",
            EmailKind::CcWithdrawn => "${greeting}\n\n${companyName} has withdrawn this document, so it will not be signed. Nothing further is needed from you.\n\n${note}\n\n${documentTitle} (version ${version})\n${ccLink}\n\n${signOff}",
            EmailKind::Signed => "${greeting}\n\nThis document is now fully signed; ${attached}.\n\n${documentTitle} (version ${version})\n${signedBy}\n${documentLink}\n\n${signOff}",
            EmailKind::DocumentReminder => "${greeting}\n\nThis is a quick reminder that ${documentName}, sent on ${sentDate}, is still waiting for ${waitingFor}. You can review it and respond using your link below.\n\n${documentLink}\n\nIf you've already responded, thank you, and please ignore this.\n\n${signOff}",
            EmailKind::DocumentReminderCc => "${greeting}\n\n${documentName}, sent on ${sentDate}, is still waiting for ${signerName}'s signature, and we've sent them a reminder. You are copied for your records, so there is nothing for you to do. Your read-only copy is at the link below.\n\n${ccLink}\n\n${signOff}",
            EmailKind::DocumentWithdrawn => "${greeting}\n\n${companyName} has withdrawn ${documentName}, which was sent to you on ${sentDate}, so it will not be signed. There is nothing more for you to do.\n\n${responseStatus}\n\n${note}\n\n${signOff}",
            EmailKind::InvoiceVoided => "${greeting}\n\nInvoice #${invoiceNumber} for ${invoiceTotal}, sent on ${sentDate}, has been canceled. ${owedStatus}\n\n${payLinkStatus}\n\n${note}\n\n${signOff}",
        }
    }

    /// What happens to this email while its saved template cannot be used.
    pub fn while_unusable(self) -> &'static str {
        match self {
            EmailKind::Invoice => "Until it is fixed or reset, invoices cannot be sent, and a schedule's autosends are left as drafts.",
            EmailKind::Reminder => "Until it is fixed or reset, no payment reminder is sent.",
            EmailKind::DocumentSigner | EmailKind::DocumentCollaborator | EmailKind::DocumentCc => {
                "Until it is fixed or reset, documents cannot be sent."
            }
            EmailKind::CcDeclined | EmailKind::CcWithdrawn | EmailKind::Signed => {
                "Until it is fixed or reset, this email goes out in the built-in wording."
            }
            EmailKind::DocumentReminder | EmailKind::DocumentReminderCc => {
                "Until it is fixed or reset, document reminders cannot be sent."
            }
            EmailKind::DocumentWithdrawn | EmailKind::InvoiceVoided => {
                "Until it is fixed or reset, this email goes out in the built-in wording."
            }
        }
    }

    /// The default for one part.
    pub fn default_text(self, part: Part) -> &'static str {
        match part {
            Part::Subject => self.default_subject(),
            Part::Body => self.default_body(),
        }
    }

    /// Whether the body ends in a line break, as every document email's
    /// built-in body does.
    fn trailing_newline(self) -> bool {
        !matches!(
            self,
            EmailKind::Invoice | EmailKind::Reminder | EmailKind::InvoiceVoided
        )
    }

    /// The `metadata` key a changed `part` is saved under.
    pub fn metadata_key(self, part: Part) -> String {
        format!("email_template.{}.{}", self.key(), part.word())
    }

    /// What one placeholder fills with in this email, in a sentence.
    pub fn describe(self, name: &str) -> &'static str {
        match (self, name) {
            (EmailKind::Invoice | EmailKind::Reminder, "greeting") => {
                "Your greeting from Letterhead, or nothing when it is empty."
            }
            (
                EmailKind::DocumentSigner
                | EmailKind::DocumentCollaborator
                | EmailKind::DocumentReminder,
                "greeting",
            ) => {
                "Your document greeting from Letterhead, or \u{201c}Hello\u{201d} and the recipient's name when it is empty."
            }
            (EmailKind::InvoiceVoided | EmailKind::DocumentWithdrawn, "greeting") => {
                "\u{201c}Hello\u{201d} and the recipient's name, or the message given when cancelling."
            }
            (_, "greeting") => "\u{201c}Hello\u{201d} and the recipient's name.",
            (_, "signOff") => "Your email sign-off from Letterhead, or nothing when it is empty.",
            (_, "firstName") => {
                "The recipient's first name, after any title such as Dr., or the client's name when there is none."
            }
            (_, "fullName") => "The recipient's full name, or the client's name when there is none.",
            (_, "clientName") => "The client's name.",
            (_, "companyName") => "Your business name from Letterhead.",
            (_, "invoiceNumber") => "The invoice number.",
            (EmailKind::Reminder, "amountDue") => "What is still owed, after any payments.",
            (_, "amountDue") => "The balance due.",
            (_, "dueDate") => "The due date, or nothing when there is none.",
            (_, "daysOverdue") => "How many days past the due date, 0 until it has passed.",
            (_, "dueStatus") => "\u{201c}due in 3 days\u{201d}, \u{201c}due today\u{201d} or \u{201c}2 days overdue\u{201d}.",
            (_, "dueSummary") => {
                "The built-in sentence: \u{201c}Invoice 1001 was due 2026-08-14 \u{2014} 2 days ago.\u{201d}"
            }
            (_, "subject") => "This email's subject line.",
            (_, "invoiceDetails") => "The invoice number, dates and terms, one per line.",
            (_, "lineItems") => "One line per item: description, quantity, rate and amount.",
            (_, "totals") => "The total, and what is paid and due when part is paid.",
            (_, "notes") => "The invoice notes.",
            (_, "terms") => "Terms too long to sit beside the due date.",
            (_, "paymentInstructions") => "Your payment instructions from Letterhead.",
            (_, "payLink") => "The link to the invoice page, where the client pays.",
            (_, "documentTitle") => "The document's title.",
            (_, "version") => "The version number.",
            (_, "signerName") => "The signer's name, or \u{201c}the signer\u{201d}.",
            (_, "ccLine") => "\u{201c}Cc:\u{201d} and everyone copied, or nothing when nobody is.",
            (_, "signingLink") => "The signer's link, where they review and sign.",
            (_, "reviewLink") => "The collaborator's link, where they review and request changes.",
            (EmailKind::DocumentCc, "ccLink") => {
                "Their link, which shows where signing stands."
            }
            (EmailKind::DocumentReminderCc, "ccLink") => {
                "Their read-only link to the document, the same one they were sent."
            }
            (_, "ccLink") => "Their link to the document, when it is published.",
            (_, "attached") => {
                "What is attached: \u{201c}the signed copy is attached\u{201d} or similar."
            }
            (_, "signedBy") => "One line per signature: who signed and when.",
            (_, "documentName") => {
                "The document's title, with \u{201c}(version 2)\u{201d} after it from the second version on."
            }
            (EmailKind::InvoiceVoided, "sentDate") => {
                "The date the invoice was sent, written out: \u{201c}December 11, 2026\u{201d}."
            }
            (_, "sentDate") => "The date the document was sent, written out: \u{201c}December 11, 2026\u{201d}.",
            (_, "waitingFor") => {
                "\u{201c}your signature\u{201d} for the signer, \u{201c}your review\u{201d} for a collaborator."
            }
            (EmailKind::DocumentReminder, "documentLink") => {
                "Their link to the document, the same one they were sent."
            }
            (_, "documentLink") => "Their link to the signed document, when it is published.",
            (_, "invoiceTotal") => "The invoice's total, as it was sent.",
            (_, "payLinkStatus") => {
                "\u{201c}The payment link has been turned off.\u{201d} once it is, \u{201c}Please don't pay through the link in the earlier email.\u{201d} when it could not be, or nothing when there was no link."
            }
            (_, "owedStatus") => {
                "\u{201c}Nothing is owed on it.\u{201d} once Stripe has been checked for a payment, or a line asking the client to reply if they have already paid when it could not be."
            }
            (_, "responseStatus") => {
                "Nothing once the online responses have been checked; when they could not be, a line saying that if they've already signed, the document will be voided."
            }
            (_, "note") => "The line you add when cancelling, or nothing when you add none.",
            _ => "",
        }
    }
}

/// The values one email fills its template with, by placeholder name.
#[derive(Debug, Clone, Default)]
pub struct TemplateValues(BTreeMap<&'static str, String>);

impl TemplateValues {
    /// The names every email shares, filled the way a greeting fills them: a
    /// missing recipient name reads as the client's.
    pub fn from_greeting(
        values: &GreetingValues,
        greeting: Option<&str>,
        sign_off: Option<&str>,
    ) -> Self {
        let mut map = BTreeMap::new();
        for name in ["firstName", "fullName", "clientName", "companyName"] {
            map.insert(name, values.value(name).unwrap_or_default());
        }
        map.insert("greeting", greeting.unwrap_or_default().trim().to_string());
        map.insert("signOff", sign_off.unwrap_or_default().trim().to_string());
        Self(map)
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.0.insert(name, value.into());
        self
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name.trim()).map(String::as_str)
    }
}

/// A template with each placeholder replaced; one with no value stays as
/// written, and the checks have refused those already.
fn substitute(text: &str, values: &TemplateValues) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end, name) in placeholder_tokens(text) {
        out.push_str(&text[last..start]);
        out.push_str(values.get(name).unwrap_or(&text[start..end]));
        last = end;
    }
    out.push_str(&text[last..]);
    out
}

/// Whether `text` names placeholders and every one of them comes out empty.
fn only_empty_placeholders(text: &str, values: &TemplateValues) -> bool {
    let tokens = placeholder_tokens(text);
    !tokens.is_empty()
        && tokens
            .iter()
            .all(|(_, _, name)| values.get(name).is_some_and(|v| v.trim().is_empty()))
}

/// `text` with every placeholder taken out: the operator's own words.
fn own_words(text: &str) -> String {
    let mut rest = String::new();
    let mut last = 0;
    for (start, end, _) in placeholder_tokens(text) {
        rest.push_str(&text[last..start]);
        last = end;
    }
    rest.push_str(&text[last..]);
    rest
}

/// Whether a line holds nothing but placeholders that all come out empty.
fn empty_placeholder_line(line: &str, values: &TemplateValues) -> bool {
    own_words(line).trim().is_empty() && only_empty_placeholders(line, values)
}

/// Whether a paragraph has nothing to say: its placeholders all come out
/// empty and it has no words of its own, or only a [`label`] that opens it
/// with every placeholder after.
fn empty_paragraph(text: &str, values: &TemplateValues) -> bool {
    if !only_empty_placeholders(text, values) {
        return false;
    }
    let tokens = placeholder_tokens(text);
    let first = tokens.first().map_or(text.len(), |(start, _, _)| *start);
    let before = text[..first].trim();
    own_words(&text[first..]).trim().is_empty() && (before.is_empty() || label(before))
}

/// A short label such as `Notes:` or `Payment instructions:` — one line of
/// at most `LABEL_WORDS_MAX` words ending in an ASCII colon, with no other
/// colon in it.
fn label(text: &str) -> bool {
    let Some(words) = text.strip_suffix(':') else {
        return false;
    };
    !text.contains('\n')
        && !words.contains(':')
        && text.chars().count() <= LABEL_MAX_CHARS
        && words.split_whitespace().count() <= LABEL_WORDS_MAX
}

/// One line filled. Where a placeholder came out empty, the space it leaves
/// at either end of the line is trimmed.
fn fill_line(line: &str, values: &TemplateValues) -> String {
    let filled = substitute(line, values);
    let left_empty = placeholder_tokens(line)
        .iter()
        .any(|(_, _, name)| values.get(name).is_some_and(|v| v.is_empty()));
    if !left_empty {
        return filled;
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    format!("{indent}{}", filled.trim())
}

/// A subject template filled: one line, trimmed.
pub fn fill_subject(template: &str, values: &TemplateValues) -> String {
    substitute(template, values)
        .split(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A body template filled. Paragraphs are separated by blank lines; one with
/// nothing to say ([`empty_paragraph`]) is left out, and within the rest so is
/// a line of nothing but empty placeholders.
pub fn fill_body(kind: EmailKind, template: &str, values: &TemplateValues) -> String {
    let template = template.replace("\r\n", "\n");
    let mut paragraphs: Vec<Vec<&str>> = vec![Vec::new()];
    for line in template.split('\n') {
        if line.trim().is_empty() {
            if !paragraphs.last().is_some_and(Vec::is_empty) {
                paragraphs.push(Vec::new());
            }
        } else if let Some(last) = paragraphs.last_mut() {
            last.push(line);
        }
    }
    let mut out = paragraphs
        .into_iter()
        .filter(|lines| !lines.is_empty())
        .filter(|lines| !empty_paragraph(&lines.join("\n"), values))
        .map(|lines| {
            lines
                .into_iter()
                .filter(|line| !empty_placeholder_line(line, values))
                .map(|line| fill_line(line, values))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if kind.trailing_newline() {
        out.push('\n');
    }
    out
}

/// `text` trimmed and checked as `kind`'s `part`, or the refusal.
pub fn check_template(kind: EmailKind, part: Part, text: &str) -> Result<String> {
    let trimmed = text.trim();
    let what = format!("The {} {}", kind.label().to_lowercase(), part.word());
    if trimmed.is_empty() {
        return Err(refused(
            format!("{what} cannot be empty. Reset it to go back to the built-in wording."),
            GreetingProblem::Empty,
        ));
    }
    let chars = trimmed.chars().count();
    let max = match part {
        Part::Subject => SUBJECT_MAX_CHARS,
        Part::Body => BODY_MAX_CHARS,
    };
    if chars > max {
        return Err(refused(
            format!("{what} can be at most {max} characters; this one is {chars}."),
            GreetingProblem::TemplateTooLong(max),
        ));
    }
    if part == Part::Subject
        && trimmed
            .chars()
            .any(|c| matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}'))
    {
        return Err(refused(
            format!("{what} must be one line."),
            GreetingProblem::LineBreak,
        ));
    }
    if part == Part::Subject && trimmed.chars().any(char::is_control) {
        return Err(refused(
            format!("{what} cannot hold a control character, such as a tab."),
            GreetingProblem::ControlCharacter,
        ));
    }
    check_names(trimmed, &kind.placeholders(part))?;
    if part == Part::Body {
        let named: Vec<&str> = placeholder_tokens(trimmed)
            .into_iter()
            .map(|(_, _, name)| name.trim())
            .collect();
        if let Some(missing) = kind.required().iter().find(|r| !named.contains(r)) {
            return Err(refused(
                format!(
                    "{what} must include ${{{missing}}}, or the email would go out without its link."
                ),
                GreetingProblem::MissingPlaceholder((*missing).to_string()),
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// What is saved for one email: each part that differs from the built-in
/// wording, checked. `None` is the built-in wording.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedTemplate {
    pub subject: Option<String>,
    pub body: Option<String>,
}

impl SavedTemplate {
    /// The saved template for `kind`. A saved part that fails its check is
    /// refused rather than mailed with literal `${…}` text or without its
    /// link.
    pub fn load(conn: &Connection, kind: EmailKind) -> Result<Self> {
        let read = |part| -> Result<Option<String>> {
            match crate::db::read_metadata(conn, &kind.metadata_key(part))? {
                None => Ok(None),
                Some(text) => check_template(kind, part, &text).map(Some).map_err(|e| {
                    crate::invoicing::greeting::refusal_in_context(
                        e,
                        &format!("The saved {} email template: ", kind.label().to_lowercase()),
                        None,
                    )
                }),
            }
        };
        Ok(Self {
            subject: read(Part::Subject)?,
            body: read(Part::Body)?,
        })
    }

    pub fn is_edited(&self) -> bool {
        self.subject.is_some() || self.body.is_some()
    }

    /// The subject: the saved template filled, or `built_in` when none is
    /// saved. A saved one that fills to nothing gives way to `built_in` too,
    /// and the flag says so.
    pub fn subject(
        &self,
        values: &TemplateValues,
        built_in: impl FnOnce() -> String,
    ) -> (String, bool) {
        match &self.subject {
            Some(template) => match fill_subject(template, values) {
                filled if filled.is_empty() => (built_in(), true),
                filled => (filled, false),
            },
            None => (built_in(), false),
        }
    }

    /// The body: the saved template filled, or `built_in` when none is saved.
    pub fn body(
        &self,
        kind: EmailKind,
        values: &TemplateValues,
        built_in: impl FnOnce() -> String,
    ) -> String {
        match &self.body {
            Some(template) => fill_body(kind, template, values),
            None => built_in(),
        }
    }
}

/// The saved template, or the built-in wording and the reason when the saved
/// one cannot be used. For an email that goes out after the fact — a signed
/// copy, a CC's closing note — where the event is already recorded and a bad
/// template must cost the wording, never the email.
pub fn load_or_built_in(conn: &Connection, kind: EmailKind) -> (SavedTemplate, Option<NigelError>) {
    match SavedTemplate::load(conn, kind) {
        Ok(saved) => (saved, None),
        Err(e) => (SavedTemplate::default(), Some(e)),
    }
}

/// Save `subject` and `body` for `kind`, each checked. A part that matches
/// the built-in wording is not stored, so saving the default text is the same
/// as resetting it.
pub fn save(
    conn: &Connection,
    kind: EmailKind,
    subject: &str,
    body: &str,
) -> Result<SavedTemplate> {
    let subject = check_template(kind, Part::Subject, subject)?;
    let body = check_template(kind, Part::Body, body)?;
    let tx = conn.unchecked_transaction()?;
    for (part, text) in [(Part::Subject, &subject), (Part::Body, &body)] {
        if text.as_str() == kind.default_text(part) {
            delete_part(&tx, kind, part)?;
        } else {
            crate::db::set_metadata(&tx, &kind.metadata_key(part), text)?;
        }
    }
    tx.commit()?;
    SavedTemplate::load(conn, kind)
}

fn delete_part(conn: &Connection, kind: EmailKind, part: Part) -> Result<()> {
    conn.execute(
        "DELETE FROM metadata WHERE key = ?1",
        [kind.metadata_key(part)],
    )?;
    Ok(())
}

/// Go back to the built-in wording for `kind`.
pub fn reset(conn: &Connection, kind: EmailKind) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    delete_part(&tx, kind, Part::Subject)?;
    delete_part(&tx, kind, Part::Body)?;
    tx.commit()?;
    Ok(())
}

/// One placeholder as the editor lists it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlaceholderView {
    pub name: &'static str,
    pub description: &'static str,
    pub required: bool,
    /// Whether the subject may name it too.
    pub in_subject: bool,
}

/// One email as Settings → Emails shows it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmailTemplateView {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// `true` when either part differs from the built-in wording.
    pub edited: bool,
    /// The subject in effect: the saved one, or the default.
    pub subject: String,
    pub body: String,
    pub default_subject: &'static str,
    pub default_body: &'static str,
    pub placeholders: Vec<PlaceholderView>,
    /// Why the saved template cannot be used, when it cannot. The subject and
    /// body are then the saved text as it stands, for the operator to fix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl EmailTemplateView {
    pub fn of(kind: EmailKind, saved: &SavedTemplate) -> Self {
        let subject_names = kind.placeholders(Part::Subject);
        Self {
            key: kind.key(),
            label: kind.label(),
            description: kind.description(),
            edited: saved.is_edited(),
            subject: saved
                .subject
                .clone()
                .unwrap_or_else(|| kind.default_subject().to_string()),
            body: saved
                .body
                .clone()
                .unwrap_or_else(|| kind.default_body().to_string()),
            default_subject: kind.default_subject(),
            default_body: kind.default_body(),
            placeholders: kind
                .placeholders(Part::Body)
                .into_iter()
                .map(|name| PlaceholderView {
                    name,
                    description: kind.describe(name),
                    required: kind.required().contains(&name),
                    in_subject: subject_names.contains(&name),
                })
                .collect(),
            problem: None,
        }
    }

    /// `kind` as saved. A saved part that fails its check is shown as
    /// written, with the reason in [`Self::problem`], so it can be fixed or
    /// reset rather than hiding every email behind one refusal.
    pub fn load(conn: &Connection, kind: EmailKind) -> Result<Self> {
        let raw = |part| crate::db::read_metadata(conn, &kind.metadata_key(part));
        let saved = SavedTemplate {
            subject: raw(Part::Subject)?,
            body: raw(Part::Body)?,
        };
        let problem = [(Part::Subject, &saved.subject), (Part::Body, &saved.body)]
            .into_iter()
            .find_map(|(part, text)| {
                text.as_deref()
                    .and_then(|t| check_template(kind, part, t).err())
            })
            .map(|e| format!("{e} {}", kind.while_unusable()));
        Ok(Self {
            problem,
            ..Self::of(kind, &saved)
        })
    }
}

/// Every email, in the order the list shows them. A saved template that
/// fails its check is listed with its problem, beside the others.
pub fn list(conn: &Connection) -> Result<Vec<EmailTemplateView>> {
    EmailKind::ALL
        .into_iter()
        .map(|kind| EmailTemplateView::load(conn, kind))
        .collect()
}

/// The sentence a run or a send adds when a saved subject filled to nothing
/// and the built-in subject went instead.
pub fn subject_fallback_note(kind: EmailKind) -> String {
    format!(
        "The saved {} subject came out empty for this email, so the built-in subject was used. Check it in Settings \u{2192} Emails.",
        kind.label().to_lowercase()
    )
}

/// An email to the operator about client emails that a run left unsent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorAlert {
    /// The email whose template held the run back; one alert a day each.
    pub kind: EmailKind,
    pub subject: String,
    pub text: String,
}

impl OperatorAlert {
    /// `items`, each `what`, were not sent because the saved template for
    /// `kind` fails its check with `problem`; `then` says what happens once
    /// it is fixed.
    pub fn template_blocked(
        kind: EmailKind,
        what: &str,
        items: &[String],
        problem: &str,
        then: &str,
    ) -> Self {
        let label = kind.label();
        let key = kind.key();
        let list: String = items.iter().map(|item| format!("  - {item}\n")).collect();
        Self {
            kind,
            subject: format!(
                "Nigel: {} {what} not sent; the {} email needs fixing",
                items.len(),
                label.to_lowercase()
            ),
            text: format!(
                "Nigel did not send {} {what}, because the saved \u{201c}{label}\u{201d} email template cannot be used.\n\n{list}\nWhy: {problem}\n\nFix it in Settings \u{2192} Emails, or with `nigel email show {key}`, then `nigel email set {key}` or `nigel email reset {key}`. {then}\n",
                items.len()
            ),
        }
    }
}

#[cfg(test)]
#[path = "email_templates_tests.rs"]
mod tests;
