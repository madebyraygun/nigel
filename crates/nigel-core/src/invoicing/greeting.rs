//! The operator's own opening paragraph on an invoice, document or reminder
//! email, the one sign-off that closes every email a client receives, and the
//! email preview both send dialogs show before anything goes out.
//!
//! A greeting is plain text that rides in the email body only: it is never
//! drawn on the published page or in the PDF. Each kind has a saved default in
//! the `metadata` table. An invoice or document send may replace it or clear
//! it; a reminder, which goes unattended, always uses the saved one. The
//! sign-off belongs to the books, not to a send: there is no per-send override.

use rusqlite::Connection;
use serde::Serialize;

use crate::error::{NigelError, Result};
use crate::fmt::printable;

/// The longest greeting or sign-off accepted, counted in characters after
/// trimming.
pub const EMAIL_GREETING_MAX_CHARS: usize = 2000;

/// The `metadata` key holding the default greeting for invoice emails.
pub const INVOICE_GREETING_KEY: &str = "invoice_email_greeting";

/// The `metadata` key holding the default greeting for document emails.
pub const DOCUMENT_GREETING_KEY: &str = "document_email_greeting";

/// The `metadata` key holding the greeting that opens a payment reminder.
pub const REMINDER_GREETING_KEY: &str = "reminder_email_greeting";

/// The `metadata` key holding the sign-off that closes every client email.
pub const SIGN_OFF_KEY: &str = "email_sign_off";

/// What an email preview prints where a link that only exists after the send
/// would go: the invoice's published page, or a recipient's personal page.
pub const PREVIEW_LINK_PLACEHOLDER: &str = "[link created when sent]";

/// Why a greeting was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GreetingProblem {
    /// Longer than [`EMAIL_GREETING_MAX_CHARS`] after trimming.
    TooLong,
    /// Names a placeholder its kind does not offer; this is the first such
    /// name, as written between `${` and `}`.
    UnknownPlaceholder(String),
    /// Opens a placeholder with `${` and never closes it.
    UnclosedPlaceholder,
    /// An email template left empty.
    Empty,
    /// An email subject template holding a line break.
    LineBreak,
    /// An email template without a placeholder its email must carry; this is
    /// the first such name.
    MissingPlaceholder(String),
    /// An email template longer than its part allows; the limit.
    TemplateTooLong(usize),
    /// An email subject template holding a control character, such as a tab
    /// or NUL.
    ControlCharacter,
}

/// A refused greeting: the sentence to show, what was wrong, and the settings
/// field it came from when the refusal is a settings write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GreetingRefusal {
    pub message: String,
    pub problem: GreetingProblem,
    pub field: Option<&'static str>,
}

impl std::fmt::Display for GreetingRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub(crate) fn refused(message: String, problem: GreetingProblem) -> NigelError {
    NigelError::GreetingInvalid(Box::new(GreetingRefusal {
        message,
        problem,
        field: None,
    }))
}

/// `err` with `prefix` in front of its sentence and, for a greeting refusal,
/// `field` recorded on it. Any other error passes through unchanged.
pub fn refusal_in_context(
    err: NigelError,
    prefix: &str,
    field: Option<&'static str>,
) -> NigelError {
    match err {
        NigelError::GreetingInvalid(refusal) => {
            NigelError::GreetingInvalid(Box::new(GreetingRefusal {
                message: format!("{prefix}{}", refusal.message),
                field: field.or(refusal.field),
                ..*refusal
            }))
        }
        other => other,
    }
}

/// A greeting trimmed, with an empty one as none, or the refusal for one over
/// [`EMAIL_GREETING_MAX_CHARS`].
pub fn clean_greeting(text: &str) -> Result<Option<String>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let chars = trimmed.chars().count();
    if chars > EMAIL_GREETING_MAX_CHARS {
        return Err(refused(
            format!(
                "An email greeting or sign-off can be at most {EMAIL_GREETING_MAX_CHARS} characters; this one is {chars}."
            ),
            GreetingProblem::TooLong,
        ));
    }
    Ok(Some(trimmed.to_string()))
}

/// Which email a greeting opens — or, for [`GreetingKind::SignOff`], that it
/// closes them all — and so which placeholders it may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GreetingKind {
    Invoice,
    Document,
    Reminder,
    SignOff,
}

/// The placeholders any greeting may name.
const SHARED_PLACEHOLDERS: &[&str] = &["firstName", "fullName", "clientName", "companyName"];

/// The placeholders only an invoice greeting may name.
const INVOICE_PLACEHOLDERS: &[&str] = &["invoiceNumber", "amountDue", "dueDate"];

/// The placeholders only a document greeting may name.
const DOCUMENT_PLACEHOLDERS: &[&str] = &["documentTitle"];

/// The placeholders only a reminder greeting may name.
const REMINDER_PLACEHOLDERS: &[&str] = &[
    "invoiceNumber",
    "amountDue",
    "dueDate",
    "daysOverdue",
    "dueStatus",
];

/// The placeholders the sign-off may name. It closes every email alike, so it
/// offers only what every email shares and does not vary by recipient.
const SIGN_OFF_PLACEHOLDERS: &[&str] = &["companyName"];

impl GreetingKind {
    /// The `metadata` key holding this kind's saved default.
    pub fn key(self) -> &'static str {
        match self {
            GreetingKind::Invoice => INVOICE_GREETING_KEY,
            GreetingKind::Document => DOCUMENT_GREETING_KEY,
            GreetingKind::Reminder => REMINDER_GREETING_KEY,
            GreetingKind::SignOff => SIGN_OFF_KEY,
        }
    }

    /// The settings field this kind's saved default is written through.
    pub fn settings_field(self) -> &'static str {
        match self {
            GreetingKind::Invoice => "invoiceEmailGreeting",
            GreetingKind::Document => "documentEmailGreeting",
            GreetingKind::Reminder => "reminderEmailGreeting",
            GreetingKind::SignOff => "emailSignOff",
        }
    }

    /// How a sentence names this kind's text: `invoice email greeting`,
    /// `email sign-off`.
    pub fn label(self) -> &'static str {
        match self {
            GreetingKind::Invoice => "invoice email greeting",
            GreetingKind::Document => "document email greeting",
            GreetingKind::Reminder => "reminder email greeting",
            GreetingKind::SignOff => "email sign-off",
        }
    }

    /// The saved default, empty when none is set. A failed read is an error,
    /// never an empty greeting.
    pub fn saved_default(self, conn: &Connection) -> Result<String> {
        Ok(crate::db::read_metadata(conn, self.key())?.unwrap_or_default())
    }

    /// Every placeholder a greeting of this kind may name, written `${name}`.
    pub fn placeholders(self) -> Vec<&'static str> {
        let own = match self {
            GreetingKind::Invoice => INVOICE_PLACEHOLDERS,
            GreetingKind::Document => DOCUMENT_PLACEHOLDERS,
            GreetingKind::Reminder => REMINDER_PLACEHOLDERS,
            GreetingKind::SignOff => return SIGN_OFF_PLACEHOLDERS.to_vec(),
        };
        SHARED_PLACEHOLDERS.iter().chain(own).copied().collect()
    }
}

/// Each `${name}` in `text`, in order, as `(start, end, name)` byte offsets
/// covering the whole token. A `${` with no closing `}` is plain text.
pub(crate) fn placeholder_tokens(text: &str) -> Vec<(usize, usize, &str)> {
    let mut tokens = Vec::new();
    let mut from = 0;
    while let Some(offset) = text[from..].find("${") {
        let start = from + offset;
        let Some(close) = text[start + 2..].find('}') else {
            break;
        };
        let end = start + 2 + close + 1;
        tokens.push((start, end, &text[start + 2..end - 1]));
        from = end;
    }
    tokens
}

/// Refuses a greeting that names a placeholder its kind does not offer, or
/// opens one with `${` and never closes it, so a typo is caught before it
/// reaches a client as literal `${…}` text.
pub fn check_placeholders(text: &str, kind: GreetingKind) -> Result<()> {
    check_names(text, &kind.placeholders())
}

/// Refuses `text` when it names a placeholder outside `known`, or opens one
/// with `${` and never closes it.
pub(crate) fn check_names(text: &str, known: &[&str]) -> Result<()> {
    let tokens = placeholder_tokens(text);
    let rest = tokens.last().map_or(0, |&(_, end, _)| end);
    if text[rest..].contains("${") {
        return Err(refused(
            "A placeholder opened with ${ is never closed with }. Write it as ${name}.".into(),
            GreetingProblem::UnclosedPlaceholder,
        ));
    }
    let unknown: Vec<&str> = tokens
        .into_iter()
        .map(|(_, _, name)| name)
        .filter(|name| !known.contains(&name.trim()))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let listed = |names: &[&str]| {
        names
            .iter()
            .map(|n| format!("${{{n}}}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(refused(
        format!(
            "Unknown placeholder {}. Available: {}.",
            listed(&unknown),
            listed(known)
        ),
        GreetingProblem::UnknownPlaceholder(unknown[0].trim().to_string()),
    ))
}

/// The values one email fills its greeting's placeholders with.
#[derive(Debug, Clone, Default)]
pub struct GreetingValues {
    pub full_name: String,
    pub client_name: String,
    pub company_name: String,
    pub invoice_number: String,
    pub amount_due: String,
    pub due_date: String,
    pub document_title: String,
    pub days_overdue: String,
    pub due_status: String,
}

impl GreetingValues {
    /// The first word of the recipient's name, after one leading title such
    /// as `Dr.` or `Ms`: `Dr. Pat Example` is `Pat`. The whole name stands
    /// when the title is not simply followed by a first name: before a
    /// surname alone (`Dr. Example`), before another title
    /// (`Prof. Dr. Sam Example`), or before `and` or `&`
    /// (`Mr and Mrs Example`). A title alone, or no name, gives the client's,
    /// so `Hi ${firstName},` never reads `Hi Dr.,`, `Hi and,` or `Hi ,`.
    fn first_name(&self) -> String {
        self.own_first_name()
            .unwrap_or_else(|| self.client_name.clone())
    }

    /// The recipient's first name by the rule above, or `None` when they have
    /// no name or only a title.
    fn own_first_name(&self) -> Option<String> {
        let words: Vec<&str> = self.full_name.split_whitespace().collect();
        match words.as_slice() {
            [] => None,
            [first, ..] if !is_title(first) => Some(first.to_string()),
            [_] => None,
            [_, next, _, ..] if !is_title(next) && !is_joiner(next) => Some(next.to_string()),
            _ => Some(words.join(" ")),
        }
    }

    /// How a cancellation email opens when no greeting was written: `Hi` and
    /// the recipient's first name, or `Hi,` when they have no name.
    pub fn hi(&self) -> String {
        match self.own_first_name() {
            Some(name) => format!("Hi {name},"),
            None => "Hi,".to_string(),
        }
    }

    pub(crate) fn value(&self, name: &str) -> Option<String> {
        Some(match name {
            "firstName" => self.first_name(),
            "fullName" if self.full_name.trim().is_empty() => self.client_name.clone(),
            "fullName" => self.full_name.trim().to_string(),
            "clientName" => self.client_name.clone(),
            "companyName" => self.company_name.clone(),
            "invoiceNumber" => self.invoice_number.clone(),
            "amountDue" => self.amount_due.clone(),
            "dueDate" => self.due_date.clone(),
            "documentTitle" => self.document_title.clone(),
            "daysOverdue" => self.days_overdue.clone(),
            "dueStatus" => self.due_status.clone(),
            _ => return None,
        })
    }
}

/// The titles written before a name, compared without case or a closing
/// full stop.
const NAME_TITLES: &[&str] = &[
    "dr",
    "mr",
    "mrs",
    "ms",
    "miss",
    "mx",
    "prof",
    "professor",
    "rev",
    "sir",
    "dame",
];

fn is_title(word: &str) -> bool {
    let bare = word.strip_suffix('.').unwrap_or(word).to_lowercase();
    NAME_TITLES.contains(&bare.as_str())
}

/// A word joining two people in one name: `Mr and Mrs Example`.
fn is_joiner(word: &str) -> bool {
    word == "&" || word.eq_ignore_ascii_case("and")
}

/// `greeting` with each placeholder replaced by its value. A known name with
/// no value — `${dueDate}` on an invoice with no due date — becomes empty; only
/// a name this module does not recognise stays as written, and
/// [`check_placeholders`] has refused those already.
pub fn fill_placeholders(greeting: &str, values: &GreetingValues) -> String {
    let mut out = String::with_capacity(greeting.len());
    let mut last = 0;
    for (start, end, name) in placeholder_tokens(greeting) {
        out.push_str(&greeting[last..start]);
        match values.value(name.trim()) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&greeting[start..end]),
        }
        last = end;
    }
    out.push_str(&greeting[last..]);
    out
}

/// The greeting one send uses: `None` asked for is the saved default, an empty
/// string is no greeting, and anything else is exactly that text, trimmed.
/// Placeholders are checked against `kind` and left unfilled: each email fills
/// them with its own recipient's values.
pub fn resolve_greeting(
    requested: Option<&str>,
    default: &str,
    kind: GreetingKind,
) -> Result<Option<String>> {
    let greeting = clean_greeting(requested.unwrap_or(default))?;
    if let Some(text) = &greeting {
        check_placeholders(text, kind)?;
    }
    Ok(greeting)
}

/// The saved default greeting for invoice emails, empty when none is set.
pub fn invoice_default(conn: &Connection) -> Result<String> {
    GreetingKind::Invoice.saved_default(conn)
}

/// The saved default greeting for document emails, empty when none is set.
pub fn document_default(conn: &Connection) -> Result<String> {
    GreetingKind::Document.saved_default(conn)
}

/// A saved value of `kind`, trimmed and checked as a settings write checks
/// it, `None` when unset. A value that reached the `metadata` table some other
/// way and fails the check is refused here rather than mailed to a client as
/// literal `${…}` text.
fn saved_checked(conn: &Connection, kind: GreetingKind) -> Result<Option<String>> {
    resolve_greeting(None, &kind.saved_default(conn)?, kind)
        .map_err(|e| refusal_in_context(e, &format!("The saved {}: ", kind.label()), None))
}

/// The saved sign-off with `${companyName}` filled, `None` when unset.
pub fn saved_sign_off(conn: &Connection) -> Result<Option<String>> {
    let Some(text) = saved_checked(conn, GreetingKind::SignOff)? else {
        return Ok(None);
    };
    let company = crate::db::read_metadata(conn, "company_name")?.unwrap_or_default();
    let filled = fill_placeholders(
        &text,
        &GreetingValues {
            company_name: company.trim().to_string(),
            ..GreetingValues::default()
        },
    );
    Ok(Some(filled).filter(|t| !t.trim().is_empty()))
}

/// `body` with the sign-off after its last line and a blank line before it.
/// A body that ended in a newline still does; with no sign-off it is returned
/// exactly as it was.
pub fn append_sign_off(body: String, sign_off: Option<&str>) -> String {
    let Some(sign_off) = sign_off.map(str::trim).filter(|s| !s.is_empty()) else {
        return body;
    };
    let text = body.trim_end_matches('\n');
    let tail = if text.len() < body.len() { "\n" } else { "" };
    format!("{text}\n\n{sign_off}{tail}")
}

/// What every reminder carries beyond its own figures: the saved reminder
/// greeting, its placeholders unfilled, and the shared sign-off, filled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReminderWording {
    pub greeting: Option<String>,
    pub sign_off: Option<String>,
}

impl ReminderWording {
    pub fn saved(conn: &Connection) -> Result<Self> {
        Ok(Self {
            greeting: saved_checked(conn, GreetingKind::Reminder)?,
            sign_off: saved_sign_off(conn)?,
        })
    }

    /// The greeting with its placeholders filled for one email.
    pub fn greeting_for(&self, values: &GreetingValues) -> Option<String> {
        self.greeting
            .as_deref()
            .map(|t| fill_placeholders(t, values))
    }
}

/// Every email one send would deliver, built by the functions the send itself
/// uses, with each link that does not exist yet replaced by a placeholder.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmailPreview {
    pub emails: Vec<PreviewEmail>,
    /// Every link placeholder the bodies carry, so a screen can mark them.
    pub link_placeholders: Vec<String>,
}

/// Who one previewed message goes to.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PreviewRole {
    /// The client an invoice is billed to.
    Client,
    /// A document's signer.
    Signer,
    /// A document's collaborator.
    Collaborator,
    /// Someone copied on a document's signing.
    Cc,
}

impl PreviewRole {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviewRole::Client => "client",
            PreviewRole::Signer => "signer",
            PreviewRole::Collaborator => "collaborator",
            PreviewRole::Cc => "cc",
        }
    }
}

/// One message as it would go out.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEmail {
    /// What sets this message apart from the others in the preview, when the
    /// role alone does not, such as a reminder's stage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub role: PreviewRole,
    /// The `To` header, as `Name <email>` or a bare address.
    pub to: String,
    /// Everyone copied. An invoice copies the client's other contacts; a
    /// document email has none.
    pub cc: Vec<String>,
    pub subject: String,
    /// The plain-text body.
    pub body: String,
    /// The attachment file names.
    pub attachments: Vec<String>,
}

/// The preview printed for a terminal: each message's headers, attachments and
/// body, with a note naming the placeholder when one appears. Every value goes
/// through [`printable`], since a contact's name or a greeting may carry
/// control characters the terminal would act on.
pub fn format_email_preview(preview: &EmailPreview) -> String {
    let rule = "-".repeat(60);
    let mut out = String::new();
    for email in &preview.emails {
        out.push_str(&rule);
        out.push('\n');
        out.push_str(&format!("To: {}\n", printable(&email.to)));
        if !email.cc.is_empty() {
            out.push_str(&format!("Cc: {}\n", printable(&email.cc.join(", "))));
        }
        out.push_str(&format!("Subject: {}\n", printable(&email.subject)));
        if !email.attachments.is_empty() {
            out.push_str(&format!(
                "Attachments: {}\n",
                printable(&email.attachments.join(", "))
            ));
        }
        out.push('\n');
        out.push_str(&printable(email.body.trim_end()));
        out.push('\n');
    }
    out.push_str(&rule);
    out.push('\n');
    for placeholder in &preview.link_placeholders {
        out.push_str(&format!(
            "{placeholder} stands in for a link the send creates.\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_fill_and_a_missing_name_falls_back_to_the_client() {
        let values = GreetingValues {
            full_name: "Pat Example".into(),
            client_name: "Cedar Systems".into(),
            company_name: "Initech".into(),
            invoice_number: "1001".into(),
            amount_due: "USD 1,250.00".into(),
            due_date: "2026-12-01".into(),
            ..GreetingValues::default()
        };
        assert_eq!(
            fill_placeholders(
                "Hi ${firstName} (${fullName}): ${companyName} invoice ${ invoiceNumber } for ${clientName}, ${amountDue} due ${dueDate}.",
                &values
            ),
            "Hi Pat (Pat Example): Initech invoice 1001 for Cedar Systems, USD 1,250.00 due 2026-12-01."
        );
        let nameless = GreetingValues {
            client_name: "Cedar Systems".into(),
            ..GreetingValues::default()
        };
        assert_eq!(
            fill_placeholders("Hi ${firstName} / ${fullName}", &nameless),
            "Hi Cedar Systems / Cedar Systems"
        );
        assert_eq!(
            fill_placeholders("Costs ${ and $5 {x} ${unclosed", &values),
            "Costs ${ and $5 {x} ${unclosed"
        );
    }

    #[test]
    fn a_cancellation_greets_by_first_name_or_with_hi_alone() {
        let hi = |name: &str| {
            GreetingValues {
                full_name: name.into(),
                client_name: "Cedar Systems".into(),
                ..GreetingValues::default()
            }
            .hi()
        };
        assert_eq!(hi("Pat Example"), "Hi Pat,");
        assert_eq!(hi("Dr. Pat Example"), "Hi Pat,");
        assert_eq!(hi("Dr. Example"), "Hi Dr. Example,");
        assert_eq!(hi("Mr and Mrs Example"), "Hi Mr and Mrs Example,");
        assert_eq!(hi(""), "Hi,", "no name never falls back to the client's");
        assert_eq!(hi("  "), "Hi,");
        assert_eq!(hi("Dr."), "Hi,", "a title alone is no name");
    }

    #[test]
    fn the_first_name_skips_a_title_and_never_reads_as_one() {
        let first = |name: &str| {
            fill_placeholders(
                "Hi ${firstName},",
                &GreetingValues {
                    full_name: name.into(),
                    client_name: "Cedar Systems".into(),
                    ..GreetingValues::default()
                },
            )
        };
        assert_eq!(first("Dr. Pat Example"), "Hi Pat,");
        assert_eq!(first("dr pat example"), "Hi pat,");
        assert_eq!(
            first("Prof. Dr. Sam Example"),
            "Hi Prof. Dr. Sam Example,",
            "a second title"
        );
        assert_eq!(first("Mr and Mrs Example"), "Hi Mr and Mrs Example,");
        assert_eq!(first("Mr & Mrs Example"), "Hi Mr & Mrs Example,");
        assert_eq!(first("Mr AND Mrs Example"), "Hi Mr AND Mrs Example,");
        assert_eq!(
            first("Sam and Pat Example"),
            "Hi Sam,",
            "no title, the first word"
        );
        assert_eq!(first("Ms Sam Example"), "Hi Sam,");
        assert_eq!(first("Pat Example"), "Hi Pat,");
        assert_eq!(
            first("Drew Example"),
            "Hi Drew,",
            "a name that starts like a title"
        );
        assert_eq!(
            first("Dr. Example"),
            "Hi Dr. Example,",
            "a title and a surname"
        );
        assert_eq!(first("Dr."), "Hi Cedar Systems,", "a title is not a name");
        assert_eq!(first("  "), "Hi Cedar Systems,");
    }

    #[test]
    fn unknown_placeholders_are_refused_per_kind() {
        assert!(
            check_placeholders("Hi ${firstName}, ${invoiceNumber}", GreetingKind::Invoice).is_ok()
        );
        assert!(
            check_placeholders("Hi ${firstName}, ${documentTitle}", GreetingKind::Document).is_ok()
        );
        let err = check_placeholders("${invoiceNumber}", GreetingKind::Document).unwrap_err();
        assert!(
            matches!(
                &err,
                NigelError::GreetingInvalid(refusal)
                    if refusal.problem == GreetingProblem::UnknownPlaceholder("invoiceNumber".into())
            ),
            "{err:?}"
        );
        assert!(err.to_string().contains("${invoiceNumber}"), "{err}");
        assert!(err.to_string().contains("${documentTitle}"), "{err}");
        assert!(resolve_greeting(Some("Hi ${frstName}"), "", GreetingKind::Invoice).is_err());
        assert!(
            resolve_greeting(None, "Hi ${frstName}", GreetingKind::Invoice).is_err(),
            "a saved default is checked too"
        );
    }

    #[test]
    fn a_reminder_greeting_offers_the_invoice_placeholders_and_days_overdue() {
        assert!(check_placeholders(
            "Hi ${firstName} ${fullName} ${clientName} ${companyName} ${invoiceNumber} \
             ${amountDue} ${dueDate} ${daysOverdue}",
            GreetingKind::Reminder
        )
        .is_ok());
        assert!(check_placeholders("You are ${dueStatus}.", GreetingKind::Reminder).is_ok());
        let err = check_placeholders("${documentTitle}", GreetingKind::Reminder).unwrap_err();
        assert!(err.to_string().contains("${daysOverdue}"), "{err}");
        assert!(err.to_string().contains("${dueStatus}"), "{err}");
        assert!(check_placeholders("${dueStatus}", GreetingKind::Invoice).is_err());
        assert!(
            check_placeholders("${daysOverdue}", GreetingKind::Invoice).is_err(),
            "an invoice email has no days overdue"
        );
        assert_eq!(
            GreetingKind::Reminder.settings_field(),
            "reminderEmailGreeting"
        );
        assert_eq!(GreetingKind::Reminder.label(), "reminder email greeting");
    }

    #[test]
    fn an_unclosed_placeholder_is_refused_for_every_kind() {
        for kind in [
            GreetingKind::Invoice,
            GreetingKind::Document,
            GreetingKind::Reminder,
            GreetingKind::SignOff,
        ] {
            for text in [
                "Hi ${firstName,",
                "Thanks, ${companyName} ${",
                "${companyName",
            ] {
                let err = check_placeholders(text, kind).unwrap_err();
                assert!(
                    matches!(
                        &err,
                        NigelError::GreetingInvalid(refusal)
                            if refusal.problem == GreetingProblem::UnclosedPlaceholder
                    ),
                    "{kind:?} {text:?}: {err:?}"
                );
            }
            assert!(
                resolve_greeting(None, "Hi ${firstName,", kind).is_err(),
                "a saved {kind:?} value is checked too"
            );
            assert!(check_placeholders("Costs $5 {net}", kind).is_ok());
        }
    }

    #[test]
    fn the_sign_off_offers_only_the_company_name() {
        assert!(check_placeholders("Thanks,\n${companyName}", GreetingKind::SignOff).is_ok());
        for other in ["firstName", "clientName", "invoiceNumber", "documentTitle"] {
            assert!(
                check_placeholders(&format!("${{{other}}}"), GreetingKind::SignOff).is_err(),
                "{other} varies by email"
            );
        }
        assert_eq!(GreetingKind::SignOff.settings_field(), "emailSignOff");
        assert_eq!(GreetingKind::SignOff.label(), "email sign-off");
        assert!(resolve_greeting(
            None,
            &"a".repeat(EMAIL_GREETING_MAX_CHARS + 1),
            GreetingKind::SignOff
        )
        .is_err());
    }

    #[test]
    fn the_sign_off_follows_the_last_line_after_a_blank_line() {
        assert_eq!(
            append_sign_off("Body.".into(), Some("Thanks,\nInitech")),
            "Body.\n\nThanks,\nInitech"
        );
        assert_eq!(
            append_sign_off("Body.\n".into(), Some("  Thanks  ")),
            "Body.\n\nThanks\n",
            "a trailing newline is kept and not doubled"
        );
        assert_eq!(append_sign_off("Body.\n".into(), None), "Body.\n");
        assert_eq!(append_sign_off("Body.".into(), Some(" \n ")), "Body.");
    }

    #[test]
    fn a_reminder_greeting_fills_and_a_missing_name_reads_as_the_client() {
        let wording = ReminderWording {
            greeting: Some("Hi ${firstName},".into()),
            sign_off: None,
        };
        let nameless = GreetingValues {
            client_name: "Cedar Systems".into(),
            days_overdue: "2".into(),
            ..GreetingValues::default()
        };
        assert_eq!(
            wording.greeting_for(&nameless).as_deref(),
            Some("Hi Cedar Systems,")
        );
        let named = GreetingValues {
            full_name: "Pat Example".into(),
            ..nameless
        };
        assert_eq!(wording.greeting_for(&named).as_deref(), Some("Hi Pat,"));
        assert_eq!(ReminderWording::default().greeting_for(&named), None);
    }

    #[test]
    fn the_saved_wording_is_trimmed_checked_filled_and_empty_when_unset() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        assert_eq!(
            ReminderWording::saved(&conn).unwrap(),
            ReminderWording::default()
        );
        assert_eq!(saved_sign_off(&conn).unwrap(), None);
        crate::db::set_metadata(&conn, "company_name", "Initech").unwrap();
        crate::db::set_metadata(&conn, REMINDER_GREETING_KEY, "  Hi ${firstName},  ").unwrap();
        crate::db::set_metadata(&conn, SIGN_OFF_KEY, " Thanks,\n${companyName} ").unwrap();
        assert_eq!(
            ReminderWording::saved(&conn).unwrap(),
            ReminderWording {
                greeting: Some("Hi ${firstName},".into()),
                sign_off: Some("Thanks,\nInitech".into()),
            }
        );
        crate::db::set_metadata(&conn, SIGN_OFF_KEY, "${firstName}").unwrap();
        let err = saved_sign_off(&conn).unwrap_err();
        assert!(
            err.to_string().starts_with("The saved email sign-off: "),
            "{err}"
        );
    }

    #[test]
    fn absent_is_the_default_empty_is_none_and_text_is_trimmed() {
        assert_eq!(
            resolve_greeting(None, "  Thanks, Acme.  ", GreetingKind::Invoice).unwrap(),
            Some("Thanks, Acme.".into())
        );
        assert_eq!(
            resolve_greeting(Some(""), "Thanks, Acme.", GreetingKind::Invoice).unwrap(),
            None
        );
        assert_eq!(
            resolve_greeting(Some("   "), "Thanks, Acme.", GreetingKind::Invoice).unwrap(),
            None
        );
        assert_eq!(
            resolve_greeting(
                Some("  Hi Globex\nSee attached. "),
                "Thanks",
                GreetingKind::Invoice
            )
            .unwrap(),
            Some("Hi Globex\nSee attached.".into())
        );
        assert_eq!(
            resolve_greeting(None, "", GreetingKind::Invoice).unwrap(),
            None
        );
    }

    #[test]
    fn a_saved_default_is_empty_when_unset_and_an_error_when_unreadable() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(
            invoice_default(&conn).is_err(),
            "a failed read is not an empty greeting"
        );
        conn.execute_batch("CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        assert_eq!(invoice_default(&conn).unwrap(), "");
        crate::db::set_metadata(&conn, DOCUMENT_GREETING_KEY, "Hi ${firstName}").unwrap();
        assert_eq!(document_default(&conn).unwrap(), "Hi ${firstName}");
    }

    #[test]
    fn the_terminal_preview_neutralises_control_characters() {
        let preview = EmailPreview {
            emails: vec![PreviewEmail {
                label: None,
                role: PreviewRole::Client,
                to: "Acme\x1b[2J <ap@acme.example>".into(),
                cc: vec!["Ops\u{202E} <ops@acme.example>".into()],
                subject: "Invoice\r #1001".into(),
                body: "Hi\x07 Acme\nLine two\n".into(),
                attachments: vec!["invoice\x1b.pdf".into()],
            }],
            link_placeholders: Vec::new(),
        };
        let text = format_email_preview(&preview);
        assert!(
            !text.chars().any(|c| c != '\n' && c.is_control()),
            "{text:?}"
        );
        assert!(!text.contains('\u{202E}'), "{text:?}");
        assert!(text.contains("Hi  Acme\nLine two"), "{text:?}");
    }

    #[test]
    fn the_limit_counts_characters_after_trimming() {
        let at_limit = "é".repeat(EMAIL_GREETING_MAX_CHARS);
        assert!(clean_greeting(&format!("  {at_limit}  "))
            .unwrap()
            .is_some());
        let over = "a".repeat(EMAIL_GREETING_MAX_CHARS + 1);
        let err = clean_greeting(&over).unwrap_err();
        assert!(
            matches!(
                &err,
                NigelError::GreetingInvalid(refusal) if refusal.problem == GreetingProblem::TooLong
            ),
            "{err:?}"
        );
        assert!(
            resolve_greeting(None, &over, GreetingKind::Invoice).is_err(),
            "a default is checked too"
        );
    }

    #[test]
    fn the_terminal_preview_prints_headers_attachments_body_and_the_placeholder_note() {
        let preview = EmailPreview {
            emails: vec![PreviewEmail {
                label: None,
                role: PreviewRole::Client,
                to: "Juniper Labs <ap@juniper.example>".into(),
                cc: vec!["ops@juniper.example".into()],
                subject: "Invoice #1001 from Initech".into(),
                body: format!("Thanks!\n\nPay now: {PREVIEW_LINK_PLACEHOLDER}\n"),
                attachments: vec!["invoice.pdf".into()],
            }],
            link_placeholders: vec![PREVIEW_LINK_PLACEHOLDER.into()],
        };
        let text = format_email_preview(&preview);
        for line in [
            "To: Juniper Labs <ap@juniper.example>",
            "Cc: ops@juniper.example",
            "Subject: Invoice #1001 from Initech",
            "Attachments: invoice.pdf",
            "Thanks!\n\nPay now: [link created when sent]",
            "[link created when sent] stands in for a link the send creates.",
        ] {
            assert!(text.contains(line), "missing {line:?} in:\n{text}");
        }
    }
}
