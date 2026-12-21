//! The emails a withdrawal sends: one to the signer and each collaborator of
//! the latest sent version, in `document-withdrawn`, and one to each person
//! copied, in `cc-withdrawn`. A document that was never sent emails nobody.
//!
//! The withdrawal is committed and its pages replaced before any of these is
//! sent; a failed email is reported, never a reason to undo it.

use rusqlite::Connection;

use super::model::{DocumentVersion, Recipient, RecipientRole};
use super::render::CcClosing;
use super::store::{cc_recipients, get_document, latest_sent_version, recipients};
use crate::error::Result;
use crate::invoicing::cancellation::{Addressee, CancellationEmails, NotEmailed};
use crate::invoicing::client_emails::{
    cc_closing_email, document_withdrawn_email, CcClosingEmail, Composed, DocumentWithdrawnEmail,
};
use crate::invoicing::email_templates::{load_or_built_in, EmailKind};
use crate::invoicing::gateway::{DocumentPublisher, Mailer, OutgoingMail, Unavailable};
use crate::invoicing::greeting::{document_default, resolve_greeting, GreetingKind};
use crate::invoicing::r2::document_page_url;

/// The latest sent version and everyone on it, signer first, then the
/// collaborators, then the people copied.
struct Audience {
    version: DocumentVersion,
    people: Vec<Recipient>,
}

fn audience(conn: &Connection, id: i64) -> Result<Option<Audience>> {
    let Some(version) = latest_sent_version(conn, id)? else {
        return Ok(None);
    };
    let mut people = recipients(conn, version.id)?;
    people.sort_by_key(|r| (r.role != RecipientRole::Signer, r.position, r.id));
    people.extend(cc_recipients(conn, version.id)?);
    Ok(Some(Audience { version, people }))
}

fn addressee(r: &Recipient) -> Addressee {
    Addressee {
        role: r.role.as_str(),
        name: Some(r.name.clone()),
        email: r.email.clone(),
    }
}

/// Who withdrawing document `id` would email, in the order they are emailed;
/// empty for a document that was never sent.
pub fn withdrawal_audience(conn: &Connection, id: i64) -> Result<Vec<Addressee>> {
    Ok(audience(conn, id)?
        .map(|a| a.people.iter().map(addressee).collect())
        .unwrap_or_default())
}

/// The greeting a withdrawal email to a signer or collaborator opens with:
/// the one the version was sent with, else the saved document default, unless
/// `requested` replaces it (an empty string is none). Placeholders are left
/// unfilled.
pub fn withdrawal_greeting(
    conn: &Connection,
    id: i64,
    requested: Option<&str>,
) -> Result<Option<String>> {
    let sent = latest_sent_version(conn, id)?.and_then(|v| v.email_greeting);
    let default = match sent {
        Some(text) => text,
        None => document_default(conn)?,
    };
    resolve_greeting(requested, &default, GreetingKind::Document)
}

/// What a withdrawal's emails say beyond the template.
pub struct WithdrawalWords<'a> {
    pub company: &'a str,
    /// From [`withdrawal_greeting`].
    pub greeting: Option<&'a str>,
    pub note: Option<&'a str>,
}

/// Email everyone on the latest sent version of the withdrawn document `id`.
pub fn notify_withdrawal<P: DocumentPublisher, M: Mailer>(
    conn: &Connection,
    id: i64,
    words: &WithdrawalWords<'_>,
    publisher: Option<&P>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> CancellationEmails {
    let loaded = (|| -> Result<_> {
        let document = get_document(conn, id)?;
        Ok(audience(conn, id)?.map(|a| (document, a)))
    })();
    let (document, Audience { version, people }) = match loaded {
        Ok(Some(loaded)) if !loaded.1.people.is_empty() => loaded,
        Ok(_) => return CancellationEmails::default(),
        Err(e) => {
            let mut report = CancellationEmails::default();
            report.notes.push(format!(
                "Warning: nobody was emailed about the withdrawal, because document #{id} could not be loaded ({e})."
            ));
            return report;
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
    for r in &people {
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
            Err(e) => report.not_emailed.push(NotEmailed {
                addressee: who,
                reason: e.to_string(),
            }),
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
