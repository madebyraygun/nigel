//! The emails a withdrawal sends: one to the signer and each collaborator of
//! the latest sent version, in `document-withdrawn`, and one to each person
//! copied, in `cc-withdrawn`. A document that was never sent emails nobody.
//!
//! The withdrawal is committed and its pages replaced before any of these is
//! sent; a failed email is reported, never a reason to undo it.

use rusqlite::Connection;

use super::guards::{ensure_allowed, Action};
use super::model::{DocumentVersion, Recipient, RecipientRole};
use super::render::CcClosing;
use super::status::document_status;
use super::store::{cc_recipients, get_document, latest_sent_version, recipients};
use super::sync::sync_document;
use crate::error::{NigelError, Result};
use crate::invoicing::cancellation::{Addressee, CancellationEmails, NotEmailed};
use crate::invoicing::client_emails::{
    cc_closing_email, document_withdrawn_email, CcClosingEmail, Composed, DocumentWithdrawnEmail,
};
use crate::invoicing::email_templates::{load_or_built_in, EmailKind};
use crate::invoicing::gateway::{
    DocumentPublisher, Mailer, OutgoingMail, ResponseSource, Unavailable,
};
use crate::invoicing::r2::document_page_url;

/// The latest sent version and everyone on it, signer first, then the
/// collaborators, then the people copied: who a withdrawal emails. It is read
/// before the withdrawal and handed to [`notify_withdrawal`], so the people
/// emailed are the people the operator was shown.
#[derive(Debug, Clone)]
pub struct WithdrawalAudience {
    version: DocumentVersion,
    people: Vec<Recipient>,
}

impl WithdrawalAudience {
    /// Everyone it emails, in the order it emails them.
    pub fn addressees(&self) -> Vec<Addressee> {
        self.people.iter().map(addressee).collect()
    }
}

/// Who withdrawing document `id` would email; `None` for a document that was
/// never sent.
pub fn withdrawal_audience(conn: &Connection, id: i64) -> Result<Option<WithdrawalAudience>> {
    let Some(version) = latest_sent_version(conn, id)? else {
        return Ok(None);
    };
    let mut people = recipients(conn, version.id)?;
    people.sort_by_key(|r| (r.role != RecipientRole::Signer, r.position, r.id));
    people.extend(cc_recipients(conn, version.id)?);
    Ok(Some(WithdrawalAudience { version, people }))
}

/// [`withdrawal_audience`] as the people it emails; empty for a document that
/// was never sent.
pub fn withdrawal_addressees(conn: &Connection, id: i64) -> Result<Vec<Addressee>> {
    Ok(withdrawal_audience(conn, id)?
        .map(|a| a.addressees())
        .unwrap_or_default())
}

fn addressee(r: &Recipient) -> Addressee {
    Addressee {
        role: r.role.as_str(),
        name: Some(r.name.clone()),
        email: r.email.clone(),
    }
}

/// Whether the online responses were fetched before a withdrawal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseCheck {
    /// The document is not open for responses, so there is nothing to fetch.
    NotNeeded,
    /// Fetched, and nothing new stops the withdrawal. Any response recorded
    /// while fetching, such as a change request, is listed.
    Checked(Vec<String>),
    /// They could not be fetched, for this reason.
    Unchecked(String),
    /// Fetched, but these could not be recorded, so what they said is not in
    /// the books.
    Unrecorded(Vec<String>),
}

impl ResponseCheck {
    /// Whether the emails may leave out what becomes of a response already
    /// given.
    pub fn checked(&self) -> bool {
        matches!(self, ResponseCheck::NotNeeded | ResponseCheck::Checked(_))
    }

    /// One line for each response the check recorded, to say beside the
    /// withdrawal that went ahead.
    pub fn recorded(&self) -> Vec<String> {
        match self {
            ResponseCheck::Checked(lines) => lines
                .iter()
                .map(|line| format!("Recorded while checking the responses: {line}."))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// What a confirmation says before a withdrawal going ahead without a
    /// complete check; `None` when there was one.
    pub fn caution(&self) -> Option<String> {
        match self {
            ResponseCheck::Unchecked(why) => Some(format!(
                "The online responses could not be checked ({why}); someone may already have signed. The emails will say that if they've already signed, the document will be voided."
            )),
            ResponseCheck::Unrecorded(lines) => Some(format!(
                "A response arrived that Nigel could not record: {} The emails will say that if they've already signed, the document will be voided.",
                lines.join(" ")
            )),
            _ => None,
        }
    }

    /// Refuse a check that was not complete unless `skip` says to go ahead
    /// anyway; `how` names that way in the caller's terms.
    pub fn or_refuse(self, id: i64, skip: bool, how: &str) -> Result<Self> {
        match (&self, skip) {
            (ResponseCheck::Unchecked(why), false) => Err(responses_unchecked(id, why, how)),
            (ResponseCheck::Unrecorded(lines), false) => Err(NigelError::Conflict {
                code: "document_responses_unchecked",
                message: format!(
                    "Document #{id} was not withdrawn: a response arrived that Nigel could not record. {} Check it with `nigel document show {id}`, or {how}.",
                    lines.join(" ")
                ),
            }),
            _ => Ok(self),
        }
    }
}

/// Fetch document `id`'s online responses and record any new one, as a
/// reminder does, so a document already signed online is never withdrawn
/// with an email saying it will not be signed. Any document with a sent
/// version is checked, including one back at draft after a revision. A
/// response that moves the document past withdrawing, such as an acceptance,
/// refuses here. A fetch that fails, or a response that cannot be recorded,
/// is not a refusal on its own: it is answered as `Unchecked` or
/// `Unrecorded`, and [`ResponseCheck::or_refuse`] refuses unless the operator
/// chose to go ahead without it.
pub fn check_before_withdrawal<R: ResponseSource, P: DocumentPublisher>(
    conn: &Connection,
    id: i64,
    company: &str,
    source: Option<&R>,
    publisher: Option<&P>,
) -> Result<ResponseCheck> {
    let status = document_status(conn, id)?;
    ensure_allowed(id, status, Action::Withdraw)?;
    if latest_sent_version(conn, id)?.is_none() {
        return Ok(ResponseCheck::NotNeeded);
    }
    let Some(source) = source else {
        return Ok(ResponseCheck::Unchecked(
            "the response store is not configured".into(),
        ));
    };
    match sync_document(conn, id, company, source, publisher) {
        Ok(line) => {
            ensure_allowed(id, document_status(conn, id)?, Action::Withdraw)?;
            Ok(match line.refused.is_empty() {
                true => ResponseCheck::Checked(line.recorded),
                false => ResponseCheck::Unrecorded(line.refused),
            })
        }
        Err(NigelError::NotFound(what)) => Err(NigelError::NotFound(what)),
        Err(e) => Ok(ResponseCheck::Unchecked(e.to_string())),
    }
}

/// What a confirmation says when the saved withdrawn email cannot say that
/// the responses were not checked.
pub fn response_caution(conn: &Connection) -> Option<String> {
    crate::invoicing::cancellation::missing_placeholder_caution(
        &crate::invoicing::cancellation::templates_without(
            conn,
            &[EmailKind::DocumentWithdrawn],
            "responseStatus",
        ),
        "responseStatus",
        "it cannot tell the signer that the document will be voided if they've already signed",
    )
}

/// The refusal for a withdrawal whose responses could not be checked. `how`
/// names the way to go ahead anyway, in the caller's own terms.
pub fn responses_unchecked(id: i64, why: &str, how: &str) -> NigelError {
    NigelError::Conflict {
        code: "document_responses_unchecked",
        message: format!(
            "Document #{id} was not withdrawn: its online responses could not be checked ({why}), and someone may already have signed. Try again once they can be fetched, or {how}."
        ),
    }
}

/// What a withdrawal's emails say beyond the template.
pub struct WithdrawalWords<'a> {
    pub company: &'a str,
    /// From [`crate::invoicing::cancellation::Opening::as_greeting`].
    pub greeting: Option<&'a str>,
    pub note: Option<&'a str>,
    /// From [`ResponseCheck::checked`].
    pub responses_checked: bool,
}

/// Email everyone in `audience`, read before document `id` was withdrawn.
pub fn notify_withdrawal<P: DocumentPublisher, M: Mailer>(
    conn: &Connection,
    id: i64,
    audience: Option<&WithdrawalAudience>,
    words: &WithdrawalWords<'_>,
    publisher: Option<&P>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> CancellationEmails {
    let Some(WithdrawalAudience { version, people }) = audience.filter(|a| !a.people.is_empty())
    else {
        return CancellationEmails::default();
    };
    let document = match get_document(conn, id) {
        Ok(document) => document,
        Err(e) => {
            return CancellationEmails::none_sent(
                people.iter().map(addressee).collect(),
                &format!("document #{id} could not be loaded: {e}"),
            )
        }
    };
    let mailer = match mailer {
        Ok(mailer) => mailer,
        Err(unavailable) => {
            return CancellationEmails::unavailable(
                people.iter().map(addressee).collect(),
                unavailable,
            )
        }
    };
    let client = version.client_name.clone().unwrap_or_default();
    let sent_on = version
        .sent_at
        .as_deref()
        .map_or("", |at| at.get(..10).unwrap_or(at));
    let (sign_off, sign_off_error) = match crate::invoicing::greeting::saved_sign_off(conn) {
        Ok(sign_off) => (sign_off, None),
        Err(e) => (None, Some(e)),
    };
    let (responding, responding_error) = load_or_built_in(conn, EmailKind::DocumentWithdrawn);
    let (copied, copied_error) = load_or_built_in(conn, EmailKind::CcWithdrawn);

    let mut report = CancellationEmails::default();
    for r in people {
        let Composed {
            subject,
            body,
            note,
        } = if r.role == RecipientRole::Cc {
            let url =
                publisher.map(|p| document_page_url(p.public_base(), &document.token, &r.token));
            cc_closing_email(
                &copied,
                &CcClosingEmail {
                    closing: CcClosing::Withdrawn,
                    name: &r.name,
                    company: words.company,
                    client_name: &client,
                    title: &document.title,
                    version: version.number,
                    url: url.as_deref(),
                    sign_off: sign_off.as_deref(),
                    note: words.note,
                },
            )
        } else {
            document_withdrawn_email(
                &responding,
                &DocumentWithdrawnEmail {
                    company: words.company,
                    client_name: &client,
                    title: &document.title,
                    version: version.number,
                    sent_on,
                    name: &r.name,
                    greeting: words.greeting,
                    sign_off: sign_off.as_deref(),
                    note: words.note,
                    responses_checked: words.responses_checked,
                },
            )
        };
        let who = addressee(r);
        let to = who.address();
        match mailer.send(&OutgoingMail {
            to: &to,
            cc: &[],
            subject: &subject,
            text: &body,
            attachments: &[],
        }) {
            Ok(()) => {
                report.emailed.push(who);
                if let Some(note) = note.filter(|n| !report.notes.contains(n)) {
                    report.notes.push(note);
                }
            }
            Err(e) => report.not_emailed.push(NotEmailed::failed(who, &e)),
        }
    }
    if !report.emailed.is_empty() {
        if let Some(e) = sign_off_error {
            report.notes.push(format!(
                "Warning: the withdrawal emails went without the email sign-off ({e})."
            ));
        }
        for e in [responding_error, copied_error].into_iter().flatten() {
            report.notes.push(format!(
                "Warning: a withdrawal email went in the built-in wording ({e})."
            ));
        }
    }
    report
}

#[cfg(test)]
#[path = "withdraw_notice_tests.rs"]
mod tests;
