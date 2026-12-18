//! Reminding the people a sent document still waits on.
//!
//! A reminder emails the signer and each collaborator of the latest sent
//! version the link they were already sent, and records that it did. It takes
//! a mailer and the documents base address and nothing that writes to R2, so
//! no version is made, no page is republished and the live pages read exactly
//! as they did. The people copied are never reminded: nothing waits on them.
use rusqlite::{params, Connection};

use super::guards::{ensure_allowed, ensure_client_active_for_documents, Action};
use super::model::{Document, DocumentStatus, DocumentVersion, Recipient, RecipientRole};
use super::send::RecipientLink;
use super::store::{
    change_requests, get_document, latest_sent_version, latest_version, recipients, reminders,
    signatures,
};
use super::sync::{sync_document, DocumentSyncLine};
use crate::error::{NigelError, Result};
use crate::invoicing::client_emails::{document_reminder_email, Composed, DocumentReminderEmail};
use crate::invoicing::email_templates::{EmailKind, SavedTemplate};
use crate::invoicing::gateway::{DocumentPublisher, Mailer, OutgoingMail, ResponseSource};
use crate::invoicing::greeting::{
    saved_sign_off, EmailPreview, PreviewEmail, PreviewRole, PREVIEW_LINK_PLACEHOLDER,
};
use crate::invoicing::mailgun::format_address;
use crate::invoicing::r2::document_page_url;

pub struct ReminderContext<'a> {
    pub company: &'a str,
    /// The address the document's pages are served under, which the links
    /// are built from.
    pub documents_base: &'a str,
    /// The day the reminder is sent, `YYYY-MM-DD`, recorded against it.
    pub today: &'a str,
    /// The opening of every reminder, its placeholders unfilled; `None`
    /// greets each recipient by name.
    pub greeting: Option<&'a str>,
}

/// Who a reminder goes to, and what about.
pub struct ReminderTarget {
    pub document: Document,
    pub version: DocumentVersion,
    /// The client's name as the version was sent.
    pub client_name: String,
    /// The signer first, then the collaborators, each still to respond.
    pub recipients: Vec<Recipient>,
}

#[derive(Debug, Clone)]
pub struct ReminderOutcome {
    pub version: i64,
    pub reminded: Vec<RecipientLink>,
    pub warnings: Vec<String>,
}

/// The document's latest sent version and the people on it still to respond,
/// or the refusal: a reminder is for a document waiting on the client, so
/// only one that is `sent` takes one.
pub fn reminder_target(conn: &Connection, document_id: i64) -> Result<ReminderTarget> {
    let document = get_document(conn, document_id)?;
    let sent = latest_sent_version(conn, document_id)?;
    if document.status == DocumentStatus::Draft && sent.is_some() {
        let draft = latest_version(conn, document_id)?;
        return Err(NigelError::Conflict {
            code: "document_being_revised",
            message: format!(
                "Document #{document_id} is being revised: version {} is an unsent draft. Send the revision rather than a reminder.",
                draft.number
            ),
        });
    }
    ensure_allowed(document_id, document.status, Action::Remind)?;
    ensure_client_active_for_documents(conn, document.client_id)?;
    let version = sent.ok_or_else(|| {
        NigelError::Other(format!(
            "Document #{document_id} is sent but has no sent version."
        ))
    })?;

    let answered: Vec<i64> = signatures(conn, version.id)?
        .into_iter()
        .filter_map(|s| s.recipient_id)
        .chain(
            change_requests(conn, version.id)?
                .into_iter()
                .filter_map(|c| c.recipient_id),
        )
        .collect();
    let mut waiting: Vec<Recipient> = recipients(conn, version.id)?
        .into_iter()
        .filter(|r| r.role.responds() && !answered.contains(&r.id))
        .collect();
    waiting.sort_by_key(|r| (r.role != RecipientRole::Signer, r.position, r.id));
    if waiting.is_empty() {
        return Err(NigelError::Conflict {
            code: "document_nobody_to_remind",
            message: format!(
                "Document #{document_id} has nobody left to remind: everyone on version {} has responded.",
                version.number
            ),
        });
    }
    let client_name = match &version.client_name {
        Some(name) => name.clone(),
        None => crate::invoicing::clients::get_client(conn, document.client_id)?.name,
    };
    Ok(ReminderTarget {
        document,
        version,
        client_name,
        recipients: waiting,
    })
}

/// Fetches the document's online responses and records any new one, so nobody
/// who has already answered is reminded. The launch sync is best-effort and
/// carries on past a failure; this one refuses the reminder instead, since a
/// signature it could not fetch may be sitting there. `source` is `None` when
/// the response store is not configured, which refuses too.
pub fn check_responses<R: ResponseSource, P: DocumentPublisher>(
    conn: &Connection,
    document_id: i64,
    company: &str,
    source: Option<&R>,
    publisher: Option<&P>,
) -> Result<DocumentSyncLine> {
    let unchecked = |why: String| {
        NigelError::Conflict {
        code: "document_responses_unchecked",
        message: format!(
            "No reminder was sent: document #{document_id}'s online responses could not be checked ({why}), and someone may already have signed. Run `nigel document sync`, then try again."
        ),
    }
    };
    let source = source.ok_or_else(|| unchecked("the response store is not configured".into()))?;
    sync_document(conn, document_id, company, source, publisher).map_err(|e| match e {
        NigelError::NotFound(_) => e,
        other => unchecked(other.to_string()),
    })
}

/// The version's send day, `YYYY-MM-DD`.
fn sent_on(version: &DocumentVersion) -> &str {
    version
        .sent_at
        .as_deref()
        .map_or("", |at| at.get(..10).unwrap_or(at))
}

fn compose(
    template: &SavedTemplate,
    target: &ReminderTarget,
    recipient: &Recipient,
    url: &str,
    company: &str,
    greeting: Option<&str>,
    sign_off: Option<&str>,
) -> Composed {
    document_reminder_email(
        template,
        &DocumentReminderEmail {
            company,
            client_name: &target.client_name,
            title: &target.document.title,
            version: target.version.number,
            sent_on: sent_on(&target.version),
            role: recipient.role,
            name: &recipient.name,
            url,
            greeting,
            sign_off,
        },
    )
}

/// [`reminder_target`] without anyone already reminded about the version on
/// `today`, and a note for each one left out, so running the command again
/// after a partial failure emails only the people it missed. Refused when that
/// leaves nobody.
pub fn due_today(
    conn: &Connection,
    document_id: i64,
    today: &str,
) -> Result<(ReminderTarget, Vec<String>)> {
    let mut target = reminder_target(conn, document_id)?;
    let reminded: Vec<String> = reminders(conn, target.version.id)?
        .into_iter()
        .filter(|r| r.sent_at == today)
        .map(|r| r.email.trim().to_lowercase())
        .collect();
    let (skipped, due): (Vec<Recipient>, Vec<Recipient>) = target
        .recipients
        .into_iter()
        .partition(|r| reminded.contains(&r.email.trim().to_lowercase()));
    if due.is_empty() {
        return Err(NigelError::Conflict {
            code: "document_already_reminded",
            message: format!(
                "Everyone waiting on document #{document_id} was already reminded today; nothing was sent."
            ),
        });
    }
    target.recipients = due;
    let notes = skipped
        .iter()
        .map(|r| {
            format!(
                "{} was already reminded today, so is not emailed again.",
                format_address(Some(&r.name), &r.email)
            )
        })
        .collect();
    Ok((target, notes))
}

/// The reminders [`send_reminder`] would email on `today`, each link as
/// [`PREVIEW_LINK_PLACEHOLDER`]. Reads the database and nothing else.
pub fn preview_reminder(
    conn: &Connection,
    document_id: i64,
    company: &str,
    greeting: Option<&str>,
    today: &str,
) -> Result<EmailPreview> {
    let (target, _) = due_today(conn, document_id, today)?;
    let template = SavedTemplate::load(conn, EmailKind::DocumentReminder)?;
    let sign_off = saved_sign_off(conn)?;
    let emails = target
        .recipients
        .iter()
        .map(|r| {
            let Composed { subject, body, .. } = compose(
                &template,
                &target,
                r,
                PREVIEW_LINK_PLACEHOLDER,
                company,
                greeting,
                sign_off.as_deref(),
            );
            PreviewEmail {
                label: None,
                role: match r.role {
                    RecipientRole::Signer => PreviewRole::Signer,
                    _ => PreviewRole::Collaborator,
                },
                to: format_address(Some(&r.name), &r.email),
                cc: Vec::new(),
                subject,
                body,
                attachments: Vec::new(),
            }
        })
        .collect();
    Ok(EmailPreview {
        emails,
        link_placeholders: vec![PREVIEW_LINK_PLACEHOLDER.into()],
    })
}

/// Emails each person [`due_today`] names their existing link, and records a
/// reminder for each one emailed. A failure stops at that recipient;
/// the ones already emailed stay recorded and are named in the error.
pub fn send_reminder<M: Mailer>(
    conn: &Connection,
    document_id: i64,
    ctx: &ReminderContext<'_>,
    mailer: &M,
) -> Result<ReminderOutcome> {
    let (target, mut notes) = due_today(conn, document_id, ctx.today)?;
    let template = SavedTemplate::load(conn, EmailKind::DocumentReminder)?;
    let sign_off = saved_sign_off(conn)?;
    let mut reminded = Vec::with_capacity(target.recipients.len());
    for r in &target.recipients {
        let url = document_page_url(ctx.documents_base, &target.document.token, &r.token);
        let Composed {
            subject,
            body,
            note,
        } = compose(
            &template,
            &target,
            r,
            &url,
            ctx.company,
            ctx.greeting,
            sign_off.as_deref(),
        );
        let to = format_address(Some(&r.name), &r.email);
        let sent = mailer.send(&OutgoingMail {
            to: &to,
            cc: &[],
            subject: &subject,
            text: &body,
            attachments: &[],
        });
        if let Err(e) = sent {
            let already = reminded
                .iter()
                .map(|l: &RecipientLink| format_address(Some(&l.name), &l.email))
                .collect::<Vec<_>>();
            let message = if already.is_empty() {
                format!("The reminder to {to} could not be sent: {e}")
            } else {
                format!(
                    "The reminder to {to} could not be sent: {e}. Already reminded, and recorded: {}. Running it again today emails only the rest.",
                    already.join(", ")
                )
            };
            return Err(NigelError::Other(message));
        }
        let recorded = conn.execute(
            "INSERT INTO document_reminders (version_id, role, name, email, sent_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                target.version.id,
                r.role.as_str(),
                r.name,
                r.email,
                ctx.today
            ],
        );
        if let Err(e) = recorded {
            let emailed = reminded
                .iter()
                .map(|l: &RecipientLink| format_address(Some(&l.name), &l.email))
                .chain(std::iter::once(to.clone()))
                .collect::<Vec<_>>();
            return Err(NigelError::Other(format!(
                "The reminder to {to} was emailed but could not be recorded ({e}). Emailed so far: {}.",
                emailed.join(", ")
            )));
        }
        notes.extend(note);
        reminded.push(RecipientLink {
            role: r.role,
            name: r.name.clone(),
            email: r.email.clone(),
            url,
        });
    }
    notes.dedup();
    Ok(ReminderOutcome {
        version: target.version.number,
        reminded,
        warnings: notes,
    })
}

#[cfg(test)]
#[path = "remind_tests.rs"]
mod tests;
