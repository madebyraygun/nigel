//! The subject and body of every email Nigel sends a client, as plain-text
//! templates the operator may edit under Settings → Emails.
//!
//! A template uses the greetings' `${name}` syntax and checks: an unknown
//! name or an unclosed `${` is refused, and so is anything over
//! [`EMAIL_GREETING_MAX_CHARS`]. A subject may not hold a line break, and a
//! body must carry the link its email exists to deliver.
//!
//! The built-in wording is the default and is not stored: only a subject or
//! body that differs from it is saved, in the `metadata` table. An email with
//! nothing saved is rendered by the same functions that rendered it before
//! templates existed, so it reads exactly as it always has. [`EmailKind::default_body`]
//! is that wording written as a template, the text the editor starts from.
//!
//! Filling a body follows two rules, so a block with nothing to say leaves no
//! gap: a paragraph whose placeholders all come out empty is left out, and so
//! is a line that holds nothing but placeholders that all come out empty.

use std::collections::BTreeMap;

use rusqlite::Connection;
use serde::Serialize;

use crate::error::{NigelError, Result};
use crate::invoicing::greeting::{
    check_names, placeholder_tokens, refused, GreetingProblem, GreetingValues,
    EMAIL_GREETING_MAX_CHARS,
};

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
const CC_CLOSING: &[&str] = &["documentTitle", "version", "ccLink"];
const SIGNED: &[&str] = &[
    "documentTitle",
    "version",
    "attached",
    "signedBy",
    "documentLink",
];

impl EmailKind {
    pub const ALL: [EmailKind; 8] = [
        EmailKind::Invoice,
        EmailKind::Reminder,
        EmailKind::DocumentSigner,
        EmailKind::DocumentCollaborator,
        EmailKind::DocumentCc,
        EmailKind::CcDeclined,
        EmailKind::CcWithdrawn,
        EmailKind::Signed,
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
        }
    }

    fn own(self) -> &'static [&'static str] {
        match self {
            EmailKind::Invoice => INVOICE,
            EmailKind::Reminder => REMINDER,
            EmailKind::DocumentSigner => DOCUMENT_SIGNER,
            EmailKind::DocumentCollaborator => DOCUMENT_COLLABORATOR,
            EmailKind::DocumentCc => DOCUMENT_CC,
            EmailKind::CcDeclined | EmailKind::CcWithdrawn => CC_CLOSING,
            EmailKind::Signed => SIGNED,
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
            EmailKind::DocumentCc => &["ccLink"],
            EmailKind::CcDeclined | EmailKind::CcWithdrawn | EmailKind::Signed => &[],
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
            EmailKind::CcWithdrawn => "${greeting}\n\n${companyName} has withdrawn this document, so it will not be signed. Nothing further is needed from you.\n\n${documentTitle} (version ${version})\n${ccLink}\n\n${signOff}",
            EmailKind::Signed => "${greeting}\n\nThis document is now fully signed; ${attached}.\n\n${documentTitle} (version ${version})\n${signedBy}\n${documentLink}\n\n${signOff}",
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
        !matches!(self, EmailKind::Invoice | EmailKind::Reminder)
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
            (EmailKind::DocumentSigner | EmailKind::DocumentCollaborator, "greeting") => {
                "Your document greeting from Letterhead, or \u{201c}Hello\u{201d} and the recipient's name when it is empty."
            }
            (_, "greeting") => "\u{201c}Hello\u{201d} and the recipient's name.",
            (_, "signOff") => "Your email sign-off from Letterhead, or nothing when it is empty.",
            (_, "firstName") => {
                "The recipient's first name, or the client's name when there is none."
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
            (_, "ccLink") => "Their link to the document, when it is published.",
            (_, "attached") => {
                "What is attached: \u{201c}the signed copy is attached\u{201d} or similar."
            }
            (_, "signedBy") => "One line per signature: who signed and when.",
            (_, "documentLink") => "Their link to the signed document, when it is published.",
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

/// Whether a line holds nothing but placeholders that all come out empty.
fn empty_placeholder_line(line: &str, values: &TemplateValues) -> bool {
    let tokens = placeholder_tokens(line);
    let mut rest = String::new();
    let mut last = 0;
    for (start, end, _) in &tokens {
        rest.push_str(&line[last..*start]);
        last = *end;
    }
    rest.push_str(&line[last..]);
    rest.trim().is_empty() && only_empty_placeholders(line, values)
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

/// A body template filled. Paragraphs are separated by blank lines; one whose
/// placeholders all come out empty is left out, and within the rest so is a
/// line of nothing but empty placeholders.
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
        .filter(|lines| !only_empty_placeholders(&lines.join("\n"), values))
        .map(|lines| {
            lines
                .into_iter()
                .filter(|line| !empty_placeholder_line(line, values))
                .map(|line| substitute(line, values))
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
    if chars > EMAIL_GREETING_MAX_CHARS {
        return Err(refused(
            format!(
                "{what} can be at most {EMAIL_GREETING_MAX_CHARS} characters; this one is {chars}."
            ),
            GreetingProblem::TooLong,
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
    /// saved.
    pub fn subject(&self, values: &TemplateValues, built_in: impl FnOnce() -> String) -> String {
        match &self.subject {
            Some(template) => fill_subject(template, values),
            None => built_in(),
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
        }
    }
}

/// Every email, in the order the list shows them. A saved template that
/// fails its check is shown as an error rather than hidden.
pub fn list(conn: &Connection) -> Result<Vec<EmailTemplateView>> {
    EmailKind::ALL
        .into_iter()
        .map(|kind| {
            Ok(EmailTemplateView::of(
                kind,
                &SavedTemplate::load(conn, kind)?,
            ))
        })
        .collect()
}

#[cfg(test)]
#[path = "email_templates_tests.rs"]
mod tests;
