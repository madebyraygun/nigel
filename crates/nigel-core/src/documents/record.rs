//! The transitions that write rows: new versions, the frozen recipient set,
//! sending, manual and online responses, decline, countersign and withdraw.
//! The response, decline, countersign and withdraw writes are refused by the
//! guard table before they write; the recipient and send writes require the
//! latest version to be unsent. None writes a status: the status is derived
//! from the rows.
use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::documents::guards::{self, ensure_allowed, Action};
use crate::documents::model::{
    checksum_of, validate_moment, validate_note, validate_recipient, DocumentStatus, NewRecipient,
    Recipient, RecipientRole, ResponseKind, SIGNER_TEXT_MAX_CHARS,
};
use crate::documents::status::document_status;
use crate::documents::store::{
    ensure_pdf, get_document, latest_sent_version, latest_version, page_recipients,
    version_file_rel, write_version_file,
};
use crate::error::{NigelError, Result};
use crate::invoicing::invoices::validate_date;
use crate::invoicing::mailgun::validate_header_value;

fn touch(conn: &Connection, document_id: i64, date: &str) -> Result<()> {
    conn.execute(
        "UPDATE documents SET updated_at = ?2 WHERE id = ?1",
        params![document_id, &date[..10]],
    )?;
    Ok(())
}

pub fn add_version(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
) -> Result<i64> {
    let document = get_document(conn, id)?;
    ensure_allowed(id, document.status, Action::Revise)?;
    guards::ensure_client_active_for_documents(conn, document.client_id)?;
    ensure_pdf(pdf)?;
    let today = validate_date(today, "revision date")?;
    let checksum = checksum_of(pdf);

    let tx = conn.unchecked_transaction()?;
    let earlier: Option<i64> = tx
        .query_row(
            "SELECT number FROM document_versions WHERE document_id = ?1 AND checksum = ?2
              ORDER BY number LIMIT 1",
            params![id, checksum],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(number) = earlier {
        return Err(NigelError::Conflict {
            code: "unchanged_revision",
            message: format!(
                "This PDF is identical to version {number} of document #{id}; a revision needs different content."
            ),
        });
    }
    let number = latest_version(&tx, id)?.number + 1;
    let rel = version_file_rel(id, number);
    tx.execute(
        "INSERT INTO document_versions (document_id, number, file_path, checksum, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, number, rel, checksum, today],
    )?;
    touch(&tx, id, &today)?;
    if let Err(e) = write_version_file(data_dir, &rel, pdf) {
        let _ = std::fs::remove_file(data_dir.join(&rel));
        return Err(e);
    }
    if let Err(e) = tx.commit() {
        let _ = std::fs::remove_file(data_dir.join(&rel));
        return Err(e.into());
    }
    Ok(number)
}

fn version_sent(version_id: i64) -> NigelError {
    NigelError::Conflict {
        code: "version_sent",
        message: format!(
            "Version {version_id} is already sent or superseded; its recipients are fixed."
        ),
    }
}

fn ensure_latest_unsent(conn: &Connection, version_id: i64) -> Result<i64> {
    let row: Option<(i64, Option<String>, bool)> = conn
        .query_row(
            "SELECT v.document_id, v.sent_at,
                    v.number = (SELECT MAX(number) FROM document_versions WHERE document_id = v.document_id)
               FROM document_versions v WHERE v.id = ?1",
            [version_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        None => Err(NigelError::NotFound(format!(
            "Document version not found: id {version_id}"
        ))),
        Some((document_id, None, true)) => Ok(document_id),
        Some(_) => Err(version_sent(version_id)),
    }
}

/// The most people one version can copy.
pub const MAX_CCS: usize = 10;

/// The checks a send's recipients must pass before anything is written: one
/// signer, each recipient and CC valid, and no address named twice across
/// them.
pub fn validate_recipient_set<'a>(
    recipients: impl IntoIterator<Item = &'a NewRecipient> + Clone,
) -> Result<()> {
    let signers = recipients
        .clone()
        .into_iter()
        .filter(|r| r.role == RecipientRole::Signer)
        .count();
    if signers != 1 {
        return Err(NigelError::Conflict {
            code: "signer_count",
            message: format!(
                "A document is sent to exactly one signer; this send names {signers}."
            ),
        });
    }
    let copied = recipients
        .clone()
        .into_iter()
        .filter(|r| r.role == RecipientRole::Cc)
        .count();
    if copied > MAX_CCS {
        return Err(NigelError::Invalid(format!(
            "A document can copy at most {MAX_CCS} people; this send copies {copied}."
        )));
    }
    let mut seen = HashSet::new();
    for r in recipients {
        validate_recipient(r)?;
        if !seen.insert(r.email.trim().to_lowercase()) {
            return Err(NigelError::Invalid(format!(
                "{} is named twice; each address can appear once.",
                r.email
            )));
        }
    }
    Ok(())
}

/// The refusal when the version's PDF is no longer the one a send loaded or
/// the sender looked at: a replace landed first.
pub fn pdf_changed() -> NigelError {
    NigelError::Conflict {
        code: "pdf_changed",
        message: "The draft's PDF was replaced, so this send was stopped. Check the new PDF and send again.".into(),
    }
}

/// The version's checksum is still `checksum`, read inside `tx`.
fn ensure_checksum(tx: &Connection, version_id: i64, checksum: &str) -> Result<()> {
    let current: String = tx.query_row(
        "SELECT checksum FROM document_versions WHERE id = ?1",
        [version_id],
        |r| r.get(0),
    )?;
    if current == checksum {
        Ok(())
    } else {
        Err(pdf_changed())
    }
}

/// The recipient and CC rows a freeze took over from an earlier send of the
/// same version, kept whole so that send's rollback can put them back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Displaced {
    recipients: Vec<(String, String, String, String, i64)>,
    ccs: Vec<(String, String, String, i64)>,
}

impl Displaced {
    pub fn is_empty(&self) -> bool {
        self.recipients.is_empty() && self.ccs.is_empty()
    }

    fn take(tx: &Connection, version_id: i64) -> Result<Self> {
        let recipients = tx
            .prepare(
                "SELECT role, name, email, token, position
                   FROM document_recipients WHERE version_id = ?1 ORDER BY id",
            )?
            .query_map([version_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let ccs = tx
            .prepare(
                "SELECT name, email, token, position
                   FROM document_cc_recipients WHERE version_id = ?1 ORDER BY id",
            )?
            .query_map([version_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        delete_frozen(tx, version_id)?;
        Ok(Self { recipients, ccs })
    }

    fn put_back(&self, tx: &Connection, version_id: i64) -> Result<()> {
        for (role, name, email, token, position) in &self.recipients {
            tx.execute(
                "INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![version_id, role, name, email, token, position],
            )?;
        }
        for (name, email, token, position) in &self.ccs {
            tx.execute(
                "INSERT INTO document_cc_recipients (version_id, name, email, token, position)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![version_id, name, email, token, position],
            )?;
        }
        Ok(())
    }
}

/// Record who a send goes to, on a version whose PDF is still `checksum`,
/// the one the send loaded.
pub fn freeze_recipients(
    conn: &Connection,
    version_id: i64,
    checksum: &str,
    set: &[(NewRecipient, String)],
) -> Result<Vec<Recipient>> {
    freeze_recipients_displacing(conn, version_id, checksum, set).map(|(frozen, _)| frozen)
}

/// [`freeze_recipients`], also answering the rows it took over from an
/// earlier send of the version — one that crashed, failed or is still running
/// — for this send's rollback to put back.
pub fn freeze_recipients_displacing(
    conn: &Connection,
    version_id: i64,
    checksum: &str,
    set: &[(NewRecipient, String)],
) -> Result<(Vec<Recipient>, Displaced)> {
    ensure_latest_unsent(conn, version_id)?;
    validate_recipient_set(set.iter().map(|(r, _)| r))?;
    let ordered = set
        .iter()
        .filter(|(r, _)| r.role == RecipientRole::Signer)
        .chain(
            set.iter()
                .filter(|(r, _)| r.role == RecipientRole::Collaborator),
        );
    let copied = set.iter().filter(|(r, _)| r.role == RecipientRole::Cc);

    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    ensure_latest_unsent(&tx, version_id)?;
    ensure_checksum(&tx, version_id, checksum)?;
    let displaced = Displaced::take(&tx, version_id)?;
    for (position, (r, token)) in ordered.enumerate() {
        tx.execute(
            "INSERT INTO document_recipients (version_id, role, name, email, token, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                version_id,
                r.role.as_str(),
                r.name.trim(),
                r.email.trim(),
                token,
                position as i64
            ],
        )?;
    }
    for (position, (r, token)) in copied.enumerate() {
        tx.execute(
            "INSERT INTO document_cc_recipients (version_id, name, email, token, position)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                version_id,
                r.name.trim(),
                r.email.trim(),
                token,
                position as i64
            ],
        )?;
    }
    let frozen = page_recipients(&tx, version_id)?;
    tx.commit()?;
    #[cfg(test)]
    AFTER_FREEZE_COMMIT.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook();
        }
    });
    Ok((frozen, displaced))
}

#[cfg(test)]
thread_local! {
    /// Runs on the freezing thread just after a freeze commits, so a test can
    /// land another send's freeze in that gap.
    pub static AFTER_FREEZE_COMMIT: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

/// The refusal when the recipients frozen on a version are no longer the ones
/// a send froze: another send of the same draft replaced them.
fn recipients_changed() -> NigelError {
    NigelError::Conflict {
        code: "recipients_changed",
        message: "Another send of this draft replaced this send's recipients, so this send was not recorded. Check the document before sending again.".into(),
    }
}

/// The recipients and CCs frozen on the version are exactly `tokens`.
fn ensure_frozen_tokens(tx: &Connection, version_id: i64, tokens: &[String]) -> Result<()> {
    let frozen: Vec<String> = tx
        .prepare(
            "SELECT token FROM document_recipients WHERE version_id = ?1
             UNION ALL
             SELECT token FROM document_cc_recipients WHERE version_id = ?1",
        )?
        .query_map([version_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut frozen = frozen;
    let mut ours = tokens.to_vec();
    frozen.sort();
    ours.sort();
    if frozen == ours {
        Ok(())
    } else {
        Err(recipients_changed())
    }
}

fn delete_frozen(conn: &Connection, version_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM document_recipients WHERE version_id = ?1",
        [version_id],
    )?;
    conn.execute(
        "DELETE FROM document_cc_recipients WHERE version_id = ?1",
        [version_id],
    )?;
    Ok(())
}

/// Remove the recipients and CCs one send froze, named by their `tokens`,
/// leaving any another send froze since.
pub fn unfreeze(conn: &Connection, version_id: i64, tokens: &[String]) -> Result<()> {
    unfreeze_restoring(conn, version_id, tokens, &Displaced::default())
}

/// [`unfreeze`], then, when nothing is left frozen on the version, put back
/// the rows this send's freeze took over: an earlier send that may still be
/// running keeps its recipients, so a replace stays refused and that send can
/// still record itself. When another send has frozen since, its rows stand.
pub fn unfreeze_restoring(
    conn: &Connection,
    version_id: i64,
    tokens: &[String],
    displaced: &Displaced,
) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    ensure_latest_unsent(&tx, version_id)?;
    for token in tokens {
        tx.execute(
            "DELETE FROM document_recipients WHERE version_id = ?1 AND token = ?2",
            params![version_id, token],
        )?;
        tx.execute(
            "DELETE FROM document_cc_recipients WHERE version_id = ?1 AND token = ?2",
            params![version_id, token],
        )?;
    }
    if !displaced.is_empty() {
        let left: i64 = tx.query_row(
            "SELECT (SELECT COUNT(*) FROM document_recipients WHERE version_id = ?1)
                  + (SELECT COUNT(*) FROM document_cc_recipients WHERE version_id = ?1)",
            [version_id],
            |r| r.get(0),
        )?;
        if left == 0 {
            displaced.put_back(&tx, version_id)?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Record the version as sent, freezing `client_name` as the name its pages
/// were rendered with. `checksum` is the PDF the send loaded and delivered,
/// and `tokens` the recipients it froze, which must still be the frozen set.
pub fn mark_sent(
    conn: &Connection,
    version_id: i64,
    checksum: &str,
    tokens: &[String],
    client_name: &str,
    today: &str,
    email_greeting: Option<&str>,
) -> Result<()> {
    ensure_latest_unsent(conn, version_id)?;
    let today = validate_date(today, "send date")?;
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let document_id = ensure_latest_unsent(&tx, version_id)?;
    ensure_checksum(&tx, version_id, checksum)?;
    ensure_frozen_tokens(&tx, version_id, tokens)?;
    tx.execute(
        "UPDATE document_versions SET sent_at = ?2, client_name = ?3, email_greeting = ?4
          WHERE id = ?1",
        params![version_id, today, client_name, email_greeting],
    )?;
    touch(&tx, document_id, &today)?;
    tx.commit()?;
    Ok(())
}

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NigelError::Invalid("A name is required.".into()));
    }
    validate_header_value(name, "name")?;
    Ok(name.to_string())
}

/// An optional signer title: trimmed, blank as none, and refused when it is
/// too long or carries control characters.
pub fn clean_title(title: Option<&str>) -> Result<Option<String>> {
    let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if title.chars().count() > SIGNER_TEXT_MAX_CHARS {
        return Err(NigelError::Invalid(format!(
            "A title can be at most {SIGNER_TEXT_MAX_CHARS} characters."
        )));
    }
    if title.chars().any(char::is_control) {
        return Err(NigelError::Invalid(
            "A title must be plain text, with no control characters.".into(),
        ));
    }
    Ok(Some(title.to_string()))
}

struct Bound {
    version_id: i64,
    checksum: String,
}

fn bind_manual(conn: &Connection, id: i64, action: Action) -> Result<Bound> {
    let status = document_status(conn, id)?;
    ensure_allowed(id, status, action)?;
    let version = latest_sent_version(conn, id)?.ok_or_else(|| NigelError::Conflict {
        code: "document_wrong_state",
        message: format!("Document #{id} has no sent version to record against."),
    })?;
    Ok(Bound {
        version_id: version.id,
        checksum: version.checksum,
    })
}

fn record_manual_signature(
    conn: &Connection,
    id: i64,
    name: &str,
    title: Option<&str>,
    date: &str,
    action: Action,
    role: &str,
) -> Result<()> {
    let name = clean_name(name)?;
    let title = clean_title(title)?;
    let at = validate_moment(date, "response date")?;
    let bound = bind_manual(conn, id, action)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO document_signatures (version_id, recipient_id, role, name, title, method, signed_at, checksum)
         VALUES (?1, NULL, ?2, ?3, ?4, 'manual', ?5, ?6)",
        params![bound.version_id, role, name, title, at, bound.checksum],
    )?;
    if action == Action::Accept {
        crate::notices::enqueue(
            &tx,
            crate::notices::NoticeKind::DocumentAccepted,
            tx.last_insert_rowid(),
        )?;
    }
    touch(&tx, id, &at)?;
    tx.commit()?;
    Ok(())
}

pub fn record_manual_accept(
    conn: &Connection,
    id: i64,
    name: &str,
    title: Option<&str>,
    date: &str,
) -> Result<()> {
    record_manual_signature(conn, id, name, title, date, Action::Accept, "client")
}

pub fn record_countersign(
    conn: &Connection,
    id: i64,
    name: &str,
    title: Option<&str>,
    date: &str,
) -> Result<()> {
    record_manual_signature(
        conn,
        id,
        name,
        title,
        date,
        Action::Countersign,
        "countersign",
    )
}

pub fn record_manual_change_request(
    conn: &Connection,
    id: i64,
    name: &str,
    note: &str,
    date: &str,
) -> Result<()> {
    let name = clean_name(name)?;
    let note = validate_note(note)?;
    let at = validate_moment(date, "response date")?;
    let bound = bind_manual(conn, id, Action::RequestChanges)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO document_change_requests (version_id, recipient_id, name, method, requested_at, note, checksum)
         VALUES (?1, NULL, ?2, 'manual', ?3, ?4, ?5)",
        params![bound.version_id, name, at, note, bound.checksum],
    )?;
    touch(&tx, id, &at)?;
    tx.commit()?;
    Ok(())
}

pub fn record_decline(conn: &Connection, id: i64, note: Option<&str>, date: &str) -> Result<()> {
    let note = note.map(validate_note).transpose()?;
    let at = validate_moment(date, "decline date")?;
    ensure_allowed(id, document_status(conn, id)?, Action::Decline)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE documents SET declined_at = ?2, decline_note = ?3 WHERE id = ?1",
        params![id, at, note],
    )?;
    touch(&tx, id, &at)?;
    tx.commit()?;
    Ok(())
}

pub fn record_withdrawal(conn: &Connection, id: i64, date: &str) -> Result<()> {
    let at = validate_moment(date, "withdrawal date")?;
    ensure_allowed(id, document_status(conn, id)?, Action::Withdraw)?;
    let tx = conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE documents SET withdrawn_at = ?2 WHERE id = ?1 AND withdrawn_at IS NULL",
        params![id, at],
    )?;
    if changed == 0 {
        return Err(NigelError::Conflict {
            code: "document_terminal",
            message: format!("Document #{id} is already withdrawn."),
        });
    }
    touch(&tx, id, &at)?;
    tx.commit()?;
    Ok(())
}

pub struct OnlineResponse<'a> {
    pub version_id: i64,
    pub recipient_id: i64,
    pub kind: ResponseKind<'a>,
    pub received_at: &'a str,
    pub ip: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub checksum: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordOutcome {
    Recorded,
    AlreadyRecorded,
}

/// The published form takes responses only while the document is `sent`. A
/// change request closes it, so an acceptance that arrives in the same sync
/// window is refused rather than recorded over the outstanding request; the
/// manual verbs keep the wider guard table.
fn ensure_open_online(document_id: i64, status: DocumentStatus, action: Action) -> Result<()> {
    ensure_allowed(document_id, status, action)?;
    if status != DocumentStatus::Sent {
        return Err(NigelError::Conflict {
            code: "document_wrong_state",
            message: format!(
                "Document #{document_id} is {} and takes no more online responses on this version.",
                status.as_str()
            ),
        });
    }
    Ok(())
}

/// Whether an insert was refused by one of the `(version_id, recipient_id)`
/// unique indexes: another writer recorded this recipient's response first.
fn is_unique_violation(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(f, _)
            if f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    )
}

/// Records one online response, once. The transaction is `IMMEDIATE`, so the
/// write lock is held from the first read: a second writer waits rather than
/// reading the same "not yet answered" and racing to the insert. A unique-index
/// violation on the insert is the same answer as the check, `AlreadyRecorded`.
pub fn record_online_response(conn: &Connection, r: &OnlineResponse<'_>) -> Result<RecordOutcome> {
    let tx = rusqlite::Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let (document_id, role, name, email): (i64, String, String, String) = tx
        .query_row(
            "SELECT v.document_id, rc.role, rc.name, rc.email
               FROM document_recipients rc JOIN document_versions v ON v.id = rc.version_id
              WHERE rc.id = ?1 AND rc.version_id = ?2",
            params![r.recipient_id, r.version_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| {
            NigelError::Invalid(format!(
                "Recipient {} is not on version {}.",
                r.recipient_id, r.version_id
            ))
        })?;
    let already: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM document_signatures WHERE version_id = ?1 AND recipient_id = ?2)
             OR EXISTS(SELECT 1 FROM document_change_requests WHERE version_id = ?1 AND recipient_id = ?2)",
        params![r.version_id, r.recipient_id],
        |row| row.get(0),
    )?;
    if already {
        return Ok(RecordOutcome::AlreadyRecorded);
    }
    let version = match latest_sent_version(&tx, document_id)? {
        Some(v) if v.id == r.version_id => v,
        _ => {
            return Err(NigelError::Conflict {
                code: "stale_version",
                message: format!(
                    "This response is for a version of document #{document_id} that is no longer the latest sent."
                ),
            })
        }
    };
    if r.checksum != version.checksum {
        return Err(NigelError::Conflict {
            code: "checksum_mismatch",
            message: format!(
                "The response was given on {} but version {} is {}.",
                r.checksum, version.number, version.checksum
            ),
        });
    }
    let status = document_status(&tx, document_id)?;
    let at = validate_moment(r.received_at, "response")?;
    match r.kind {
        ResponseKind::Accept { typed_name, title } => {
            if role != RecipientRole::Signer.as_str() {
                return Err(NigelError::Conflict {
                    code: "role_not_allowed",
                    message: format!(
                        "{name} is a collaborator on document #{document_id} and cannot accept it."
                    ),
                });
            }
            ensure_open_online(document_id, status, Action::Accept)?;
            let inserted = tx.execute(
                "INSERT INTO document_signatures (version_id, recipient_id, role, name, email, method, signed_at, typed_name, title, ip, user_agent, checksum)
                 VALUES (?1, ?2, 'client', ?3, ?4, 'online', ?5, ?6, ?7, ?8, ?9, ?10)",
                params![r.version_id, r.recipient_id, name, email, at, typed_name, title, r.ip, r.user_agent, r.checksum],
            );
            if inserted.as_ref().is_err_and(is_unique_violation) {
                return Ok(RecordOutcome::AlreadyRecorded);
            }
            inserted?;
            crate::notices::enqueue(
                &tx,
                crate::notices::NoticeKind::DocumentAccepted,
                tx.last_insert_rowid(),
            )?;
        }
        ResponseKind::RequestChanges { note } => {
            ensure_open_online(document_id, status, Action::RequestChanges)?;
            let note = validate_note(note)?;
            let inserted = tx.execute(
                "INSERT INTO document_change_requests (version_id, recipient_id, name, email, method, requested_at, note, ip, user_agent, checksum)
                 VALUES (?1, ?2, ?3, ?4, 'online', ?5, ?6, ?7, ?8, ?9)",
                params![r.version_id, r.recipient_id, name, email, at, note, r.ip, r.user_agent, r.checksum],
            );
            if inserted.as_ref().is_err_and(is_unique_violation) {
                return Ok(RecordOutcome::AlreadyRecorded);
            }
            inserted?;
        }
    }
    touch(&tx, document_id, &at)?;
    tx.commit()?;
    Ok(RecordOutcome::Recorded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::model::{gen_document_token, Method, SignatureRole};
    use crate::documents::status::document_status;
    use crate::documents::store::{
        change_requests, get_document, latest_version, recipients, signatures,
    };
    use crate::documents::testing::{fixture_pdf, seed_client, seed_document, test_conn};

    fn tokens(frozen: &[Recipient]) -> Vec<String> {
        frozen.iter().map(|r| r.token.clone()).collect()
    }

    fn sent_document(conn: &Connection, dir: &Path) -> (i64, i64, i64, i64) {
        let id = seed_document(conn, dir, seed_client(conn, "Cedar Systems"), "SOW");
        let v = latest_version(conn, id).unwrap();
        let recipients = freeze_recipients(
            conn,
            v.id,
            &v.checksum,
            &[
                (
                    NewRecipient {
                        role: RecipientRole::Signer,
                        name: "Pat Example".into(),
                        email: "pat@cedar.test".into(),
                    },
                    gen_document_token(),
                ),
                (
                    NewRecipient {
                        role: RecipientRole::Collaborator,
                        name: "Sam Example".into(),
                        email: "sam@cedar.test".into(),
                    },
                    gen_document_token(),
                ),
            ],
        )
        .unwrap();
        mark_sent(
            conn,
            v.id,
            &v.checksum,
            &tokens(&recipients),
            "Cedar Systems",
            "2026-10-02",
            None,
        )
        .unwrap();
        (id, v.id, recipients[0].id, recipients[1].id)
    }

    #[test]
    fn freezing_refuses_an_unnamed_recipient_or_a_malformed_address_and_writes_nothing() {
        let (dir, conn) = test_conn();
        let id = seed_document(
            &conn,
            dir.path(),
            seed_client(&conn, "Cedar Systems"),
            "SOW",
        );
        let v = latest_version(&conn, id).unwrap();
        let one = |role, name: &str, email: &str| {
            (
                NewRecipient {
                    role,
                    name: name.into(),
                    email: email.into(),
                },
                gen_document_token(),
            )
        };
        let signer = || one(RecipientRole::Signer, "Pat Example", "pat@cedar.test");

        let err = freeze_recipients(
            &conn,
            v.id,
            &v.checksum,
            &[one(RecipientRole::Signer, "  ", "pat@cedar.test")],
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                NigelError::Conflict {
                    code: "signer_name_required",
                    ..
                }
            ),
            "{err:?}"
        );
        let err = freeze_recipients(
            &conn,
            v.id,
            &v.checksum,
            &[
                signer(),
                one(RecipientRole::Collaborator, "", "sam@cedar.test"),
            ],
        )
        .unwrap_err();
        assert!(matches!(err, NigelError::Invalid(_)), "{err:?}");
        for bad in [
            "not-an-address",
            "@cedar.test",
            "sam@",
            "sam@cedar",
            "sam @cedar.test",
        ] {
            let err = freeze_recipients(
                &conn,
                v.id,
                &v.checksum,
                &[
                    signer(),
                    one(RecipientRole::Collaborator, "Sam Example", bad),
                ],
            )
            .unwrap_err();
            assert!(
                matches!(&err, NigelError::Invalid(m) if m.contains(bad.trim())),
                "{bad}: {err:?}"
            );
        }
        assert!(recipients(&conn, v.id).unwrap().is_empty());
    }

    #[test]
    fn a_send_needs_exactly_one_signer() {
        let (dir, conn) = test_conn();
        let id = seed_document(
            &conn,
            dir.path(),
            seed_client(&conn, "Cedar Systems"),
            "SOW",
        );
        let v = latest_version(&conn, id).unwrap();
        let collab = |e: &str| {
            (
                NewRecipient {
                    role: RecipientRole::Collaborator,
                    name: e.into(),
                    email: e.into(),
                },
                gen_document_token(),
            )
        };
        let signer = |e: &str| {
            (
                NewRecipient {
                    role: RecipientRole::Signer,
                    name: "Pat Example".into(),
                    email: e.into(),
                },
                gen_document_token(),
            )
        };
        for set in [
            vec![collab("sam@cedar.test")],
            vec![signer("a@cedar.test"), signer("b@cedar.test")],
        ] {
            let err = freeze_recipients(&conn, v.id, &v.checksum, &set).unwrap_err();
            assert!(matches!(
                err,
                NigelError::Conflict {
                    code: "signer_count",
                    ..
                }
            ));
        }
        assert_eq!(
            freeze_recipients(
                &conn,
                v.id,
                &v.checksum,
                &[signer("pat@cedar.test"), collab("sam@cedar.test")]
            )
            .unwrap()
            .len(),
            2
        );
    }

    #[test]
    fn the_signer_leads_the_frozen_order_and_a_refreeze_replaces_the_set() {
        let (dir, conn) = test_conn();
        let id = seed_document(
            &conn,
            dir.path(),
            seed_client(&conn, "Cedar Systems"),
            "SOW",
        );
        let v = latest_version(&conn, id).unwrap();
        let new = |role, name: &str, email: &str| {
            (
                NewRecipient {
                    role,
                    name: name.into(),
                    email: email.into(),
                },
                gen_document_token(),
            )
        };
        let frozen = freeze_recipients(
            &conn,
            v.id,
            &v.checksum,
            &[
                new(RecipientRole::Collaborator, "Sam Example", "sam@cedar.test"),
                new(RecipientRole::Signer, "Pat Example", "pat@cedar.test"),
            ],
        )
        .unwrap();
        assert_eq!(
            frozen
                .iter()
                .map(|r| (r.position, r.role))
                .collect::<Vec<_>>(),
            vec![(0, RecipientRole::Signer), (1, RecipientRole::Collaborator)]
        );
        let again = freeze_recipients(
            &conn,
            v.id,
            &v.checksum,
            &[new(RecipientRole::Signer, "Pat Example", "pat@cedar.test")],
        )
        .unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(
            crate::documents::store::recipients(&conn, v.id)
                .unwrap()
                .len(),
            1
        );
        unfreeze(&conn, v.id, &tokens(&again)).unwrap();
        assert!(crate::documents::store::recipients(&conn, v.id)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_duplicate_address_is_refused_ignoring_case() {
        let (dir, conn) = test_conn();
        let id = seed_document(
            &conn,
            dir.path(),
            seed_client(&conn, "Cedar Systems"),
            "SOW",
        );
        let v = latest_version(&conn, id).unwrap();
        let r = |role, e: &str| {
            (
                NewRecipient {
                    role,
                    name: "Pat Example".into(),
                    email: e.into(),
                },
                gen_document_token(),
            )
        };
        let err = freeze_recipients(
            &conn,
            v.id,
            &v.checksum,
            &[
                r(RecipientRole::Signer, "pat@cedar.test"),
                r(RecipientRole::Collaborator, "PAT@Cedar.test"),
            ],
        )
        .unwrap_err();
        assert!(matches!(err, NigelError::Invalid(_)));
    }

    #[test]
    fn a_sent_version_keeps_its_recipients() {
        let (dir, conn) = test_conn();
        let (_, v, _, _) = sent_document(&conn, dir.path());
        assert!(matches!(
            unfreeze(&conn, v, &[]),
            Err(NigelError::Conflict {
                code: "version_sent",
                ..
            })
        ));
    }

    #[test]
    fn a_second_response_for_one_recipient_and_version_is_a_no_op_across_both_tables() {
        let (dir, conn) = test_conn();
        let (id, v, signer, _) = sent_document(&conn, dir.path());
        let checksum = latest_version(&conn, id).unwrap().checksum;
        let first = OnlineResponse {
            version_id: v,
            recipient_id: signer,
            kind: ResponseKind::RequestChanges {
                note: "Fix the dates",
            },
            received_at: "2026-10-05T17:04:11Z",
            ip: Some("203.0.113.7"),
            user_agent: Some("UA"),
            checksum: &checksum,
        };
        assert_eq!(
            record_online_response(&conn, &first).unwrap(),
            RecordOutcome::Recorded
        );
        let accept = OnlineResponse {
            kind: ResponseKind::Accept {
                typed_name: "Pat Example",
                title: None,
            },
            ..first
        };
        assert_eq!(
            record_online_response(&conn, &accept).unwrap(),
            RecordOutcome::AlreadyRecorded
        );
        assert!(signatures(&conn, v).unwrap().is_empty());
    }

    #[test]
    fn a_response_written_between_the_check_and_the_insert_reads_as_already_recorded() {
        let (dir, conn) = test_conn();
        let (id, v, signer, _) = sent_document(&conn, dir.path());
        let checksum = latest_version(&conn, id).unwrap().checksum;
        // A writer that lands its row after the existence check has passed: the
        // trigger inserts the same recipient's acceptance just ahead of ours.
        conn.execute_batch(
            "CREATE TEMP TRIGGER concurrent_writer BEFORE INSERT ON document_signatures
             WHEN NEW.method = 'online' AND NEW.name <> 'first'
             BEGIN
                 INSERT INTO document_signatures
                     (version_id, recipient_id, role, name, method, signed_at, checksum)
                 VALUES (NEW.version_id, NEW.recipient_id, 'client', 'first', 'online',
                         NEW.signed_at, NEW.checksum);
             END;",
        )
        .unwrap();
        let accept = OnlineResponse {
            version_id: v,
            recipient_id: signer,
            kind: ResponseKind::Accept {
                typed_name: "Pat Example",
                title: None,
            },
            received_at: "2026-10-05T17:04:11Z",
            ip: None,
            user_agent: None,
            checksum: &checksum,
        };
        assert_eq!(
            record_online_response(&conn, &accept).unwrap(),
            RecordOutcome::AlreadyRecorded
        );
    }

    #[test]
    fn a_response_must_carry_the_checksum_it_was_shown() {
        let (dir, conn) = test_conn();
        let (_, v, signer, _) = sent_document(&conn, dir.path());
        let r = OnlineResponse {
            version_id: v,
            recipient_id: signer,
            kind: ResponseKind::Accept {
                typed_name: "Pat Example",
                title: None,
            },
            received_at: "2026-10-05T17:04:11Z",
            ip: None,
            user_agent: None,
            checksum: "sha256:00",
        };
        assert!(matches!(
            record_online_response(&conn, &r),
            Err(NigelError::Conflict {
                code: "checksum_mismatch",
                ..
            })
        ));
    }

    #[test]
    fn a_collaborator_cannot_accept() {
        let (dir, conn) = test_conn();
        let (id, v, _, collab) = sent_document(&conn, dir.path());
        let checksum = latest_version(&conn, id).unwrap().checksum;
        let r = OnlineResponse {
            version_id: v,
            recipient_id: collab,
            kind: ResponseKind::Accept {
                typed_name: "Sam Example",
                title: None,
            },
            received_at: "2026-10-05T17:04:11Z",
            ip: None,
            user_agent: None,
            checksum: &checksum,
        };
        assert!(matches!(
            record_online_response(&conn, &r),
            Err(NigelError::Conflict {
                code: "role_not_allowed",
                ..
            })
        ));
    }

    #[test]
    fn an_online_accept_stores_the_typed_name_and_the_recipients_own() {
        let (dir, conn) = test_conn();
        let (id, v, signer, _) = sent_document(&conn, dir.path());
        let checksum = latest_version(&conn, id).unwrap().checksum;
        let r = OnlineResponse {
            version_id: v,
            recipient_id: signer,
            kind: ResponseKind::Accept {
                typed_name: "P. Example",
                title: None,
            },
            received_at: "2026-10-05T17:04:11+00:00",
            ip: Some("203.0.113.7"),
            user_agent: Some("UA"),
            checksum: &checksum,
        };
        assert_eq!(
            record_online_response(&conn, &r).unwrap(),
            RecordOutcome::Recorded
        );
        let sig = &signatures(&conn, v).unwrap()[0];
        assert_eq!(sig.method, Method::Online);
        assert_eq!(sig.name, "Pat Example");
        assert_eq!(sig.typed_name.as_deref(), Some("P. Example"));
        assert_eq!(sig.signed_at, "2026-10-05T17:04:11Z");
        assert_eq!(sig.ip.as_deref(), Some("203.0.113.7"));
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::Accepted
        );
    }

    #[test]
    fn a_response_to_a_superseded_version_is_stale() {
        let (dir, conn) = test_conn();
        let (id, v, signer, _) = sent_document(&conn, dir.path());
        let checksum = latest_version(&conn, id).unwrap().checksum;
        record_manual_change_request(&conn, id, "Sam Example", "Fix the dates", "2026-10-06")
            .unwrap();
        add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-07").unwrap();
        let v2 = latest_version(&conn, id).unwrap();
        let frozen = freeze_recipients(
            &conn,
            v2.id,
            &v2.checksum,
            &[(
                NewRecipient {
                    role: RecipientRole::Signer,
                    name: "Pat Example".into(),
                    email: "pat@cedar.test".into(),
                },
                gen_document_token(),
            )],
        )
        .unwrap();
        mark_sent(
            &conn,
            v2.id,
            &v2.checksum,
            &tokens(&frozen),
            "Cedar Systems",
            "2026-10-08",
            None,
        )
        .unwrap();
        let r = OnlineResponse {
            version_id: v,
            recipient_id: signer,
            kind: ResponseKind::Accept {
                typed_name: "Pat Example",
                title: None,
            },
            received_at: "2026-10-09T10:00:00Z",
            ip: None,
            user_agent: None,
            checksum: &checksum,
        };
        assert!(matches!(
            record_online_response(&conn, &r),
            Err(NigelError::Conflict {
                code: "stale_version",
                ..
            })
        ));
    }

    #[test]
    fn manual_responses_bind_to_the_latest_sent_version_and_carry_no_evidence() {
        let (dir, conn) = test_conn();
        let (id, v, _, _) = sent_document(&conn, dir.path());
        record_manual_accept(&conn, id, "Pat Example", None, "2026-10-06").unwrap();
        let sig = &signatures(&conn, v).unwrap()[0];
        assert_eq!(
            (sig.method, sig.recipient_id, sig.ip.as_deref()),
            (Method::Manual, None, None)
        );
        assert_eq!(sig.checksum, latest_version(&conn, id).unwrap().checksum);
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::Accepted
        );
        record_countersign(&conn, id, "Sam Example", None, "2026-10-07").unwrap();
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::Executed
        );
        assert!(matches!(
            record_withdrawal(&conn, id, "2026-10-08"),
            Err(NigelError::Conflict {
                code: "document_terminal",
                ..
            })
        ));
    }

    #[test]
    fn an_accepted_document_with_an_unsent_next_version_reads_as_draft() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        record_manual_accept(&conn, id, "Pat Example", None, "2026-10-06").unwrap();
        assert_eq!(
            document_status(&conn, id).unwrap(),
            DocumentStatus::Accepted
        );
        conn.execute(
            "INSERT INTO document_versions (document_id, number, file_path, checksum, created_at)
             VALUES (?1, 2, 'documents/x/v2.pdf', 'sha256:02', '2026-10-07')",
            [id],
        )
        .unwrap();
        assert_eq!(document_status(&conn, id).unwrap(), DocumentStatus::Draft);
    }

    #[test]
    fn countersigning_an_accepted_document_derives_executed_from_the_rows() {
        let (dir, conn) = test_conn();
        let (id, v, _, _) = sent_document(&conn, dir.path());
        record_manual_accept(&conn, id, "Pat Example", None, "2026-10-06").unwrap();
        record_countersign(&conn, id, "Sam Example", None, "2026-10-07").unwrap();
        let roles: Vec<_> = signatures(&conn, v)
            .unwrap()
            .iter()
            .map(|s| s.role)
            .collect();
        assert_eq!(
            roles,
            vec![SignatureRole::Client, SignatureRole::Countersign]
        );
        assert_eq!(
            document_status(&conn, id).unwrap(),
            DocumentStatus::Executed
        );
    }

    #[test]
    fn a_signer_title_is_recorded_trimmed_and_a_blank_one_as_none() {
        let (dir, conn) = test_conn();
        let (id, v, _, _) = sent_document(&conn, dir.path());
        record_manual_accept(
            &conn,
            id,
            "Pat Example",
            Some("  Director of Operations "),
            "2026-10-06",
        )
        .unwrap();
        record_countersign(&conn, id, "Sam Example", Some("   "), "2026-10-07").unwrap();
        let titles: Vec<_> = signatures(&conn, v)
            .unwrap()
            .into_iter()
            .map(|s| s.title)
            .collect();
        assert_eq!(titles, [Some("Director of Operations".into()), None]);
    }

    #[test]
    fn a_title_is_measured_in_characters_up_to_the_limit() {
        let at_limit = "D".repeat(SIGNER_TEXT_MAX_CHARS);
        let multibyte = "é".repeat(SIGNER_TEXT_MAX_CHARS);
        assert_eq!(clean_title(Some(&at_limit)).unwrap(), Some(at_limit));
        assert_eq!(clean_title(Some(&multibyte)).unwrap(), Some(multibyte));
        assert!(matches!(
            clean_title(Some(&"é".repeat(SIGNER_TEXT_MAX_CHARS + 1))),
            Err(NigelError::Invalid(_))
        ));
    }

    #[test]
    fn a_title_that_is_too_long_or_carries_control_characters_is_refused() {
        let (dir, conn) = test_conn();
        let (id, v, _, _) = sent_document(&conn, dir.path());
        for title in ["D".repeat(201), "Director\u{7}".to_string()] {
            assert!(matches!(
                record_manual_accept(&conn, id, "Pat Example", Some(&title), "2026-10-06"),
                Err(NigelError::Invalid(_))
            ));
        }
        assert!(signatures(&conn, v).unwrap().is_empty());
    }

    #[test]
    fn countersigning_before_acceptance_is_refused() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        assert!(matches!(
            record_countersign(&conn, id, "Sam Example", None, "2026-10-07"),
            Err(NigelError::Conflict {
                code: "document_wrong_state",
                ..
            })
        ));
    }

    #[test]
    fn a_blank_name_is_refused() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        assert!(matches!(
            record_manual_accept(&conn, id, "  ", None, "2026-10-06"),
            Err(NigelError::Invalid(_))
        ));
    }

    #[test]
    fn withdrawing_a_sent_document_reads_as_withdrawn() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        record_withdrawal(&conn, id, "2026-10-06").unwrap();
        let doc = get_document(&conn, id).unwrap();
        assert_eq!(doc.status, DocumentStatus::Withdrawn);
        assert_eq!(doc.withdrawn_at.as_deref(), Some("2026-10-06"));
    }

    #[test]
    fn revise_after_a_change_request_makes_a_new_draft_version() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        record_manual_change_request(&conn, id, "Sam Example", "Fix the dates", "2026-10-06")
            .unwrap();
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::ChangesRequested
        );
        assert_eq!(
            add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-07").unwrap(),
            2
        );
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::Draft
        );
        assert!(matches!(
            add_version(&conn, dir.path(), id, &fixture_pdf("v3"), "2026-10-07"),
            Err(NigelError::Conflict {
                code: "document_wrong_state",
                ..
            })
        ));
    }

    #[test]
    fn a_revision_with_the_same_bytes_is_refused() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        let same = std::fs::read(
            dir.path()
                .join(latest_version(&conn, id).unwrap().file_path),
        )
        .unwrap();
        assert!(matches!(
            add_version(&conn, dir.path(), id, &same, "2026-10-07"),
            Err(NigelError::Conflict {
                code: "unchanged_revision",
                ..
            })
        ));
    }

    #[test]
    fn a_revision_for_an_archived_client_is_refused() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        let client_id = get_document(&conn, id).unwrap().client_id;
        crate::invoicing::clients::archive_client(&conn, client_id, "2026-10-03").unwrap();
        assert!(matches!(
            add_version(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-07"),
            Err(NigelError::Conflict {
                code: "client_archived",
                ..
            })
        ));
    }

    #[test]
    fn a_note_with_markup_is_stored_verbatim() {
        let (dir, conn) = test_conn();
        let (id, v, _, _) = sent_document(&conn, dir.path());
        let note = "<script>alert(1)</script> & <b>bold</b>";
        record_manual_change_request(&conn, id, "Sam Example", note, "2026-10-06").unwrap();
        assert_eq!(change_requests(&conn, v).unwrap()[0].note, note);
    }

    #[test]
    fn request_changes_is_refused_once_changes_were_requested() {
        let (dir, conn) = test_conn();
        let (id, _, _, _) = sent_document(&conn, dir.path());
        record_manual_change_request(&conn, id, "Sam Example", "One", "2026-10-06").unwrap();
        assert!(
            record_manual_change_request(&conn, id, "Sam Example", "Two", "2026-10-06").is_err()
        );
        record_decline(&conn, id, Some("Budget went elsewhere"), "2026-10-07").unwrap();
        let doc = get_document(&conn, id).unwrap();
        assert_eq!(doc.status, DocumentStatus::Declined);
        assert_eq!(doc.decline_note.as_deref(), Some("Budget went elsewhere"));
    }
}
