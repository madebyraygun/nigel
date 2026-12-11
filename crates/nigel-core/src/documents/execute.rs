//! What follows a countersignature. The countersignature is committed first;
//! the signing record, the republished pages and the confirmation email then
//! follow best-effort, in that order, and whatever could not be done comes back
//! as warnings. Nothing here undoes the countersignature.
//!
//! The publisher and the mailer arrive as `Result`s: `Err` is why that client
//! is not available, which the warnings put into words.
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::lifecycle::republish_with_links;
use super::model::{RecipientRole, SignatureRole};
use super::render::{
    attachment_name, relative_executed_copy_href, relative_signing_record_href, signed_by_line,
    Attached, ExecutedLinks,
};
use super::signing_record::{
    executed_copy_rel, executed_copy_warning, generate_signing_record, plain_text,
    set_executed_public_checksum, signing_record_rel, GeneratedRecord, PDF_UNAVAILABLE,
    RECORD_UNAVAILABLE,
};
use super::store::{
    get_document, latest_sent_version, page_recipients, read_version_pdf, signatures,
};
use crate::error::{NigelError, Result};
use crate::invoicing::client_emails::{signed_email, Composed, SignedEmail};
use crate::invoicing::email_templates::{load_or_built_in, EmailKind};
use crate::invoicing::gateway::{
    Attachment, DocumentPublisher, Mailer, OutgoingMail, ResponseSource, Unavailable,
};
use crate::invoicing::mailgun::{ensure_message_fits, format_address};
use crate::invoicing::r2::document_page_url;

/// How to regenerate and republish a signing record and its pages, from either
/// surface.
pub fn republish_hint(id: i64) -> String {
    format!(
        "To republish, run `nigel document signing-record {id}` or choose Republish signing record on the document in the web UI."
    )
}

/// What the operator does when a signed copy was not emailed.
const SEND_YOURSELF: &str = "send the signed PDF and the signing record to the recipients yourself";

/// Generate the signing record, publish it, then republish the pages linking
/// it and email every recipient of the executed version a signed copy.
pub fn complete_execution<P: DocumentPublisher, R: ResponseSource, M: Mailer>(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    company: &str,
    publisher: std::result::Result<&P, &Unavailable>,
    source: Option<&R>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let record = match generate_signing_record(conn, data_dir, id, company) {
        Ok(Some(record)) => {
            if let Err(why) = &record.executed {
                warnings.push(executed_copy_warning(why));
            }
            Some(record)
        }
        Ok(None) => {
            warnings.push(RECORD_UNAVAILABLE.to_string());
            None
        }
        Err(e) => {
            warnings.push(format!(
                "Warning: the signing record could not be generated ({e}). {}",
                republish_hint(id)
            ));
            None
        }
    };
    publish_record_and_pages(
        conn,
        id,
        company,
        record.as_ref(),
        publisher,
        source,
        &mut warnings,
    );
    email_signed_copies(
        conn,
        data_dir,
        id,
        company,
        record.as_ref(),
        publisher.ok(),
        mailer,
        &mut warnings,
    );
    warnings
}

/// A regenerated record: where its local copy is, whether it was published,
/// and what else could not be republished.
#[derive(Debug)]
pub struct RegeneratedRecord {
    pub path: PathBuf,
    /// Where the executed copy was written, when one could be made.
    pub executed_path: Option<PathBuf>,
    pub filename: String,
    /// The record itself reached the public bucket.
    pub published: bool,
    /// The executed copy reached the public bucket. `false` when none was
    /// made.
    pub executed_published: bool,
    /// Why there was no publisher to try, when there was none.
    pub unavailable: Option<Unavailable>,
    pub warnings: Vec<String>,
}

impl RegeneratedRecord {
    /// The record is up, and so is the executed copy when one was made.
    pub fn fully_published(&self) -> bool {
        self.published && (self.executed_path.is_none() || self.executed_published)
    }

    /// A publish was expected and did not happen: the operator configured R2,
    /// at least in part, and the record, or an executed copy that was made,
    /// is not up.
    pub fn failed(&self) -> bool {
        !self.fully_published() && self.unavailable.as_ref().is_none_or(|u| u.is_configured())
    }
}

/// Regenerate an executed document's signing record, write it locally, and
/// republish it and the pages linking it when a publisher is available.
/// Refused for a document that is not executed or a build without PDF
/// support; nothing is emailed.
pub fn regenerate_signing_record<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    company: &str,
    publisher: std::result::Result<&P, &Unavailable>,
    source: Option<&R>,
) -> Result<RegeneratedRecord> {
    let record = generate_signing_record(conn, data_dir, id, company)?
        .ok_or_else(|| NigelError::Invalid(PDF_UNAVAILABLE.to_string()))?;
    let mut warnings = Vec::new();
    if let Err(why) = &record.executed {
        warnings.push(executed_copy_warning(why));
    }
    let published = publish_record_and_pages(
        conn,
        id,
        company,
        Some(&record),
        publisher,
        source,
        &mut warnings,
    );
    Ok(RegeneratedRecord {
        path: data_dir.join(signing_record_rel(id, record.version)),
        executed_path: record
            .executed
            .is_ok()
            .then(|| data_dir.join(executed_copy_rel(id, record.version))),
        filename: record.filename,
        published: published.record,
        executed_published: published.executed_copy,
        unavailable: publisher.err().cloned(),
        warnings,
    })
}

/// Which of the record and the executed copy reached the public bucket.
#[derive(Debug, Clone, Copy, Default)]
struct Published {
    record: bool,
    executed_copy: bool,
}

/// Publish the record and the executed copy, then the pages: a page links each
/// only once it is up, so no page ever points at an object that is not there.
/// The public copy's checksum is stored once it is up and cleared when its
/// publish fails.
fn publish_record_and_pages<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    id: i64,
    company: &str,
    record: Option<&GeneratedRecord>,
    publisher: std::result::Result<&P, &Unavailable>,
    source: Option<&R>,
    warnings: &mut Vec<String>,
) -> Published {
    let mut published = false;
    let mut copy_published = false;
    match (record, publisher) {
        (Some(record), Ok(publisher)) => {
            let uploaded = get_document(conn, id).and_then(|document| {
                publisher.publish_signing_record(
                    &document.token,
                    record.version,
                    &record.filename,
                    &record.redacted,
                )
            });
            match uploaded {
                Ok(_) => published = true,
                Err(e) => warnings.push(format!(
                    "Warning: the countersignature is recorded, but the signing record could not be published ({e}). {}",
                    republish_hint(id)
                )),
            }
            if let Ok(copy) = &record.executed {
                let uploaded = get_document(conn, id).and_then(|document| {
                    publisher.publish_executed_copy(
                        &document.token,
                        record.version,
                        &copy.filename,
                        &copy.redacted,
                    )
                });
                copy_published = uploaded.is_ok();
                let public = copy_published
                    .then(|| crate::documents::model::checksum_of(copy.redacted.as_bytes()));
                if let Err(e) = &uploaded {
                    warnings.push(format!(
                        "Warning: the countersignature is recorded, but the executed copy could not be published ({e}). {}",
                        republish_hint(id)
                    ));
                }
                if let Err(e) =
                    set_executed_public_checksum(conn, id, record.version, public.as_deref())
                {
                    warnings.push(format!(
                        "Warning: the published executed copy's checksum could not be stored ({e}). {}",
                        republish_hint(id)
                    ));
                }
            }
        }
        (Some(_), Err(unavailable)) => warnings.push(format!(
            "Warning: {}, so the signing record was not published; it is kept in the data directory. To publish it, {}. {}",
            unavailable.why(),
            unavailable.fix(),
            republish_hint(id)
        )),
        (None, _) => {}
    }
    let record_href = record.map(|r| relative_signing_record_href(r.version));
    let copy_href = record.map(|r| relative_executed_copy_href(r.version));
    let links = ExecutedLinks {
        executed_copy: copy_href.as_deref().filter(|_| copy_published),
        signing_record: record_href.as_deref().filter(|_| published),
    };
    let page_warnings = republish_with_links(conn, id, company, links, publisher.ok(), source);
    warnings.extend(
        page_warnings
            .into_iter()
            .map(|w| format!("{w} {}", republish_hint(id))),
    );
    Published {
        record: published,
        executed_copy: copy_published,
    }
}

/// Email each recipient of the executed version, one message apiece, with the
/// signed PDF and the signing record attached, then sum up who was missed. The
/// signer gets the full record, with their own IP address and browser; a
/// collaborator or a CC gets the redacted one.
#[allow(clippy::too_many_arguments)]
fn email_signed_copies<P: DocumentPublisher, M: Mailer>(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    company: &str,
    record: Option<&GeneratedRecord>,
    publisher: Option<&P>,
    mailer: std::result::Result<&M, &Unavailable>,
    warnings: &mut Vec<String>,
) {
    let mailer = match mailer {
        Ok(mailer) => mailer,
        Err(unavailable) => {
            warnings.push(format!(
                "Warning: {}, so no signed copy was emailed. {SEND_YOURSELF_CAP}, and {} to email them for future documents.",
                unavailable.why(),
                unavailable.fix()
            ));
            return;
        }
    };
    let load = || -> Result<_> {
        let document = get_document(conn, id)?;
        let version = latest_sent_version(conn, id)?
            .ok_or_else(|| NigelError::Other(format!("Document #{id} has no sent version.")))?;
        let pdf = read_version_pdf(data_dir, &version)?;
        let frozen = page_recipients(conn, version.id)?;
        let client = plain_text(&version.client_name.clone().unwrap_or_default());
        let signed_by = signatures(conn, version.id)?
            .iter()
            .map(|s| {
                signed_by_line(
                    s.role,
                    &plain_text(&s.name),
                    s.title.as_deref().map(plain_text).as_deref(),
                    (s.role == SignatureRole::Client).then_some(client.as_str()),
                    s.signed_at.get(..10).unwrap_or(&s.signed_at),
                )
            })
            .collect::<Vec<_>>();
        Ok((document, version, pdf, frozen, signed_by, client))
    };
    let (document, version, pdf, frozen, signed_by, client) = match load() {
        Ok(loaded) => loaded,
        Err(e) => {
            warnings.push(format!(
                "Warning: no signed copy was emailed, because the document could not be loaded ({e}). Check that its PDF is still in the data directory, then {SEND_YOURSELF}."
            ));
            return;
        }
    };
    if frozen.is_empty() {
        warnings.push(format!(
            "Warning: version {} has no recipients on record, so no signed copy was emailed.",
            version.number
        ));
        return;
    }
    // The signature is already recorded, so a sign-off that cannot be read
    // costs the confirmation its closing line, never the confirmation itself.
    let (sign_off, sign_off_error) = match crate::invoicing::greeting::saved_sign_off(conn) {
        Ok(sign_off) => (sign_off, None),
        Err(e) => (None, Some(e)),
    };
    let (template, template_error) = load_or_built_in(conn, EmailKind::Signed);
    let pdf_name = attachment_name(&document.title, version.number);
    let executed = record.and_then(|r| r.executed.as_ref().ok());
    let attachments_for = |role: RecipientRole| {
        if let Some(copy) = executed {
            return vec![Attachment {
                filename: &copy.filename,
                content_type: "application/pdf",
                bytes: match role {
                    RecipientRole::Signer => &copy.bytes,
                    RecipientRole::Collaborator | RecipientRole::Cc => copy.redacted.as_bytes(),
                },
            }];
        }
        let mut attachments = vec![Attachment {
            filename: &pdf_name,
            content_type: "application/pdf",
            bytes: &pdf,
        }];
        if let Some(record) = record {
            attachments.push(Attachment {
                filename: &record.filename,
                content_type: "application/pdf",
                bytes: match role {
                    RecipientRole::Signer => &record.bytes,
                    RecipientRole::Collaborator | RecipientRole::Cc => record.redacted.as_bytes(),
                },
            });
        }
        attachments
    };
    let largest = [RecipientRole::Signer, RecipientRole::Collaborator]
        .map(&attachments_for)
        .into_iter()
        .max_by_key(|a| a.iter().map(|x| x.bytes.len()).sum::<usize>())
        .unwrap_or_default();
    if let Err(e) = ensure_message_fits(&largest, "") {
        warnings.push(format!(
            "Warning: no signed copy was emailed: {e} {SEND_YOURSELF_CAP} another way."
        ));
        return;
    }
    let attached = match (executed, record) {
        (Some(_), _) => Attached::ExecutedCopy,
        (None, Some(_)) => Attached::SignedAndRecord,
        (None, None) => Attached::SignedOnly,
    };
    let mut missed = Vec::new();
    let mut subject_note = None;
    for r in &frozen {
        let url = publisher.map(|p| document_page_url(p.public_base(), &document.token, &r.token));
        let Composed {
            subject,
            body: text,
            note,
        } = signed_email(
            &template,
            &SignedEmail {
                name: &r.name,
                company,
                client_name: &client,
                title: &document.title,
                version: version.number,
                signed_by: &signed_by,
                url: url.as_deref(),
                attached,
                sign_off: sign_off.as_deref(),
            },
        );
        subject_note = subject_note.or(note);
        let to = format_address(Some(&r.name), &r.email);
        let sent = mailer.send(&OutgoingMail {
            to: &to,
            cc: &[],
            subject: &subject,
            text: &text,
            attachments: &attachments_for(r.role),
        });
        if let Err(e) = sent {
            warnings.push(format!(
                "Warning: the signed copy could not be emailed to {to} ({e})."
            ));
            missed.push(to);
        }
    }
    if let Some(e) = sign_off_error.filter(|_| missed.len() < frozen.len()) {
        warnings.push(format!(
            "Warning: the signed copies were emailed without the email sign-off ({e})."
        ));
    }
    if let Some(e) = template_error.filter(|_| missed.len() < frozen.len()) {
        warnings.push(format!(
            "Warning: the signed copies were emailed in the built-in wording ({e})."
        ));
    }
    warnings.extend(subject_note.filter(|_| missed.len() < frozen.len()));
    if !missed.is_empty() {
        warnings.push(format!(
            "Warning: emailed the signed copy to {} of {} recipients; not sent to {}. Send them the signed PDF and the signing record yourself.",
            frozen.len() - missed.len(),
            frozen.len(),
            missed.join(", ")
        ));
    }
}

const SEND_YOURSELF_CAP: &str =
    "Send the signed PDF and the signing record to the recipients yourself";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::model::DocumentStatus;
    use crate::documents::record::{record_countersign, record_manual_accept};
    use crate::documents::signing_record::executed_copy_rel;
    use crate::documents::store::recipients;
    use crate::documents::store::{latest_version, signatures};
    use crate::documents::testing::{
        sent_document_with_fakes, test_conn, FakeDocumentPublisher, FakeMailer, FakeResponseSource,
    };
    use crate::invoicing::gateway::UnavailableState;
    #[cfg(feature = "pdf")]
    use crate::invoicing::r2::document_signing_record_key;

    fn executed(conn: &Connection, dir: &Path) -> (i64, FakeDocumentPublisher, FakeResponseSource) {
        let (id, p, s) = sent_document_with_fakes(conn, dir);
        record_manual_accept(conn, id, "Pat Example", None, "2026-10-06").unwrap();
        record_countersign(conn, id, "Sam Example", None, "2026-10-07").unwrap();
        (id, p, s)
    }

    fn unset(service: &'static str) -> Unavailable {
        Unavailable {
            service,
            keys: &["a_key", "b_key"],
            state: UnavailableState::NotConfigured,
        }
    }

    fn still_executed(conn: &Connection, id: i64) {
        assert_eq!(
            get_document(conn, id).unwrap().status,
            DocumentStatus::Executed
        );
        let v = latest_version(conn, id).unwrap();
        assert_eq!(signatures(conn, v.id).unwrap().len(), 2);
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn countersigning_publishes_the_record_before_the_pages_that_link_it() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let document = get_document(&conn, id).unwrap();
        let version = latest_version(&conn, id).unwrap();
        let signed_before = std::fs::read(dir.path().join(&version.file_path)).unwrap();
        let before = p.keys().len();
        let m = FakeMailer::default();

        let warnings =
            complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        assert!(warnings.is_empty(), "{warnings:?}");

        let keys = p.keys()[before..].to_vec();
        let record_key = document_signing_record_key(&document.token, 1);
        assert_eq!(keys[0], record_key, "{keys:?}");
        assert_eq!(
            keys[1],
            crate::invoicing::r2::document_executed_copy_key(&document.token, 1)
        );
        assert!(keys[2..].iter().all(|k| k.ends_with("/index.html")));
        assert_eq!(keys.len(), 4);
        for r in recipients(&conn, version.id).unwrap() {
            let page = p.page(&document.token, &r.token).unwrap();
            assert!(page.contains(
                "<a class=\"button primary\" href=\"../v1/executed.pdf\">Download the executed copy</a>\
<a class=\"button secondary\" href=\"../v1/document.pdf\">Download the PDF</a>\
<a class=\"button secondary\" href=\"../v1/signing-record.pdf\">Download the signing record</a>"
            ));
        }
        let published = p.objects.borrow()[before].1.clone();
        assert!(published.starts_with(b"%PDF-"));
        assert!(
            dir.path().join(signing_record_rel(id, 1)).exists(),
            "the full record is kept locally"
        );
        assert_eq!(
            std::fs::read(dir.path().join(&version.file_path)).unwrap(),
            signed_before,
            "the signed PDF is untouched"
        );
        assert_eq!(
            crate::documents::model::checksum_of(&signed_before),
            version.checksum
        );
        let kept = std::fs::read(dir.path().join(executed_copy_rel(id, 1))).unwrap();
        let version = latest_version(&conn, id).unwrap();
        assert_eq!(
            version.executed_checksum,
            Some(crate::documents::model::checksum_of(&kept))
        );
        let public = p.objects.borrow()[before + 1].1.clone();
        assert_eq!(
            version.executed_public_checksum,
            Some(crate::documents::model::checksum_of(&public))
        );
        assert_ne!(version.executed_checksum, Some(version.checksum.clone()));
    }

    /// The executed copy is the signed PDF's pages, unchanged, followed by the
    /// record's, and the record it carries names the signed file's checksum.
    #[cfg(feature = "pdf")]
    #[test]
    fn the_executed_copy_appends_the_record_to_the_signed_pages() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let m = FakeMailer::default();
        complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        let version = latest_version(&conn, id).unwrap();
        let signed = std::fs::read(dir.path().join(&version.file_path)).unwrap();
        let record = std::fs::read(dir.path().join(signing_record_rel(id, 1))).unwrap();
        let copy = std::fs::read(dir.path().join(executed_copy_rel(id, 1))).unwrap();
        let pages = |bytes: &[u8]| {
            printpdf::lopdf::Document::load_mem(bytes)
                .unwrap()
                .get_pages()
                .len()
        };
        assert_eq!(pages(&copy), pages(&signed) + pages(&record));
        let text = crate::pdf::extract_text(&copy);
        assert!(
            text.contains("Signing record") && text.contains(&version.checksum),
            "{text}"
        );
        assert_eq!(
            crate::documents::model::checksum_of(&signed),
            version.checksum,
            "the signed PDF is unchanged"
        );
    }

    #[test]
    fn a_signed_pdf_that_cannot_be_merged_sends_the_two_files_and_says_why() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let version = latest_version(&conn, id).unwrap();
        std::fs::write(
            dir.path().join(&version.file_path),
            b"%PDF-1.4\nnot really a pdf\n%%EOF\n",
        )
        .unwrap();
        let m = FakeMailer::default();
        let warnings =
            complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        if cfg!(feature = "pdf") {
            assert!(
                warnings
                    .iter()
                    .any(|w| w.starts_with("Warning: no executed copy was made")),
                "{warnings:?}"
            );
            assert!(m
                .sent
                .borrow()
                .iter()
                .all(|mail| mail.attachments.len() == 2));
        }
        assert!(!dir.path().join(executed_copy_rel(id, 1)).exists());
        assert!(!p.keys().iter().any(|k| k.ends_with("executed.pdf")));
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn every_recipient_gets_the_executed_copy() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let document = get_document(&conn, id).unwrap();
        let version = latest_version(&conn, id).unwrap();
        let m = FakeMailer::default();
        complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        let full = std::fs::read(dir.path().join(executed_copy_rel(id, 1))).unwrap();
        let redacted = p
            .objects
            .borrow()
            .iter()
            .find(|(k, _)| k.ends_with("executed.pdf"))
            .map(|(_, b)| b.clone())
            .unwrap();
        let sent = m.sent.borrow();
        let frozen = recipients(&conn, version.id).unwrap();
        assert_eq!(sent.len(), frozen.len());
        for (mail, r) in sent.iter().zip(&frozen) {
            assert_eq!(mail.to, format_address(Some(&r.name), &r.email));
            assert_eq!(mail.subject, "Signed: Website rebuild for Initech");
            let copy = match r.role {
                crate::documents::model::RecipientRole::Signer => &full,
                crate::documents::model::RecipientRole::Collaborator
                | crate::documents::model::RecipientRole::Cc => &redacted,
            };
            assert_eq!(
                mail.attachments,
                vec![("Website-rebuild-v1-executed.pdf".to_string(), copy.clone())]
            );
            assert!(mail.text.contains("the executed copy"));
            assert!(mail.text.starts_with(&format!("Hello {},", r.name)));
            assert!(mail.text.contains("This document is now fully signed"));
            assert!(mail.text.contains("Website rebuild (version 1)"));
            assert!(mail.text.ends_with(&format!(
                "{}\n",
                document_page_url(FakeDocumentPublisher::BASE, &document.token, &r.token)
            )));
        }
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn a_failed_record_upload_is_a_warning_the_pages_omit_the_link_and_a_regenerate_republishes() {
        let (dir, conn) = test_conn();
        let (id, _, s) = executed(&conn, dir.path());
        let failing = FakeDocumentPublisher {
            fail_when_key_contains: Some("signing-record.pdf".into()),
            ..Default::default()
        };
        let m = FakeMailer::default();
        let warnings = complete_execution(
            &conn,
            dir.path(),
            id,
            "Initech",
            Ok(&failing),
            Some(&s),
            Ok(&m),
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("signing record could not be published")
                && warnings[0].ends_with(&republish_hint(id)),
            "{warnings:?}"
        );
        assert!(republish_hint(id).contains(&format!("nigel document signing-record {id}")));
        assert!(republish_hint(id).contains("Republish signing record"));
        still_executed(&conn, id);
        let document = get_document(&conn, id).unwrap();
        let version = latest_version(&conn, id).unwrap();
        for r in recipients(&conn, version.id).unwrap() {
            let page = failing.page(&document.token, &r.token).unwrap();
            assert!(
                page.contains("Countersigned by Sam Example") && !page.contains("signing record")
            );
        }
        assert_eq!(m.sent.borrow().len(), 2, "the email still goes");

        let again =
            regenerate_signing_record(&conn, dir.path(), id, "Initech", Ok(&failing), Some(&s))
                .unwrap();
        assert!(!again.published && again.failed());

        let p = FakeDocumentPublisher::default();
        let regenerated =
            regenerate_signing_record(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s)).unwrap();
        assert!(
            regenerated.warnings.is_empty(),
            "{:?}",
            regenerated.warnings
        );
        assert!(regenerated.published && !regenerated.failed());
        assert_eq!(
            regenerated.filename,
            "Website-rebuild-v1-signing-record.pdf"
        );
        assert!(regenerated.path.exists());
        assert_eq!(p.keys()[0], document_signing_record_key(&document.token, 1));
        for r in recipients(&conn, version.id).unwrap() {
            assert!(p
                .page(&document.token, &r.token)
                .unwrap()
                .contains("Download the signing record"));
        }
        assert_eq!(m.sent.borrow().len(), 2, "a regenerate emails nobody");
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn without_a_publisher_the_record_stays_local_and_a_regenerate_is_not_a_failure() {
        let (dir, conn) = test_conn();
        let (id, _, s) = executed(&conn, dir.path());
        let r2 = unset("R2");
        let m = FakeMailer::default();
        let warnings = complete_execution::<FakeDocumentPublisher, _, _>(
            &conn,
            dir.path(),
            id,
            "Initech",
            Err(&r2),
            Some(&s),
            Ok(&m),
        );
        assert!(
            warnings[0].starts_with(
                "Warning: R2 is not configured, so the signing record was not published; it is kept in the data directory. To publish it, set a_key, b_key."
            ),
            "{warnings:?}"
        );
        assert!(
            warnings[1..]
                .iter()
                .all(|w| w.ends_with(&republish_hint(id))),
            "page warnings carry the hint: {warnings:?}"
        );
        assert!(
            m.sent
                .borrow()
                .iter()
                .all(|mail| !mail.text.contains("http")),
            "no link without a publisher"
        );
        let regenerated = regenerate_signing_record::<FakeDocumentPublisher, _>(
            &conn,
            dir.path(),
            id,
            "Initech",
            Err(&r2),
            Some(&s),
        )
        .unwrap();
        assert!(!regenerated.published && !regenerated.failed());
    }

    /// The full record reaches only the operator and the signer; the public
    /// object and a collaborator's attachment carry no IP address or browser.
    #[cfg(feature = "pdf")]
    #[test]
    fn the_signer_gets_the_full_record_and_everyone_else_the_redacted_one() {
        use crate::documents::model::RecipientRole;
        use crate::documents::testing::accept_online;
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        accept_online(&conn, id, "Pat Example", "Mozilla/5.0 (X11) Firefox/131.0");
        record_countersign(&conn, id, "Sam Example", None, "2026-10-07").unwrap();
        let m = FakeMailer::default();
        let warnings =
            complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        assert!(warnings.is_empty(), "{warnings:?}");

        let has_network = |bytes: &[u8]| {
            let text = crate::pdf::extract_text(bytes);
            let ip = text.contains("203.0.113.7");
            assert_eq!(ip, text.contains("Mozilla"), "{text}");
            ip
        };
        let document = get_document(&conn, id).unwrap();
        let key = document_signing_record_key(&document.token, 1);
        let public = p
            .objects
            .borrow()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, b)| b.clone())
            .unwrap();
        assert!(!has_network(&public), "the public object is redacted");
        let kept = std::fs::read(dir.path().join(signing_record_rel(id, 1))).unwrap();
        assert!(has_network(&kept), "the operator's copy is full");

        let frozen = recipients(&conn, latest_version(&conn, id).unwrap().id).unwrap();
        let sent = m.sent.borrow();
        assert_eq!(sent.len(), 2);
        let copy_key = crate::invoicing::r2::document_executed_copy_key(&document.token, 1);
        let public_copy = p
            .objects
            .borrow()
            .iter()
            .find(|(k, _)| *k == copy_key)
            .map(|(_, b)| b.clone())
            .unwrap();
        assert!(
            !has_network(&public_copy),
            "the public executed copy is redacted"
        );
        let kept_copy = std::fs::read(dir.path().join(executed_copy_rel(id, 1))).unwrap();
        assert!(
            has_network(&kept_copy),
            "the operator's executed copy is full"
        );
        for (mail, r) in sent.iter().zip(&frozen) {
            let copy = &mail.attachments[0].1;
            match r.role {
                RecipientRole::Signer => {
                    assert!(has_network(copy), "{} gets the full record", r.name);
                    assert_eq!(copy, &kept_copy);
                }
                RecipientRole::Collaborator | RecipientRole::Cc => {
                    assert!(!has_network(copy), "{} gets the redacted one", r.name);
                    assert_eq!(copy, &public_copy);
                }
            }
        }
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn a_regenerate_makes_and_publishes_the_copy_for_a_document_executed_before_copies_existed() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let m = FakeMailer::default();
        complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        std::fs::remove_file(dir.path().join(executed_copy_rel(id, 1))).unwrap();
        conn.execute(
            "UPDATE document_versions SET executed_checksum = NULL, executed_public_checksum = NULL",
            [],
        )
        .unwrap();

        let fresh = FakeDocumentPublisher::default();
        let regenerated =
            regenerate_signing_record(&conn, dir.path(), id, "Initech", Ok(&fresh), Some(&s))
                .unwrap();
        assert!(
            regenerated.warnings.is_empty(),
            "{:?}",
            regenerated.warnings
        );
        assert!(regenerated.executed_published && regenerated.fully_published());
        assert!(!regenerated.failed());
        let kept = std::fs::read(regenerated.executed_path.as_ref().unwrap()).unwrap();
        let document = get_document(&conn, id).unwrap();
        let copy_key = crate::invoicing::r2::document_executed_copy_key(&document.token, 1);
        let public = fresh
            .objects
            .borrow()
            .iter()
            .find(|(k, _)| *k == copy_key)
            .map(|(_, b)| b.clone())
            .expect("the executed copy is published");
        let version = latest_version(&conn, id).unwrap();
        assert_eq!(
            version.executed_checksum,
            Some(crate::documents::model::checksum_of(&kept))
        );
        assert_eq!(
            version.executed_public_checksum,
            Some(crate::documents::model::checksum_of(&public))
        );
        for r in recipients(&conn, version.id).unwrap() {
            assert!(fresh
                .page(&document.token, &r.token)
                .unwrap()
                .contains("href=\"../v1/executed.pdf\""));
        }
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn a_failed_copy_upload_is_a_warning_the_pages_omit_it_and_its_public_checksum_is_cleared() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let failing = FakeDocumentPublisher {
            fail_when_key_contains: Some("executed.pdf".into()),
            ..Default::default()
        };
        let m = FakeMailer::default();
        let warnings = complete_execution(
            &conn,
            dir.path(),
            id,
            "Initech",
            Ok(&failing),
            Some(&s),
            Ok(&m),
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("executed copy could not be published")
                && warnings[0].ends_with(&republish_hint(id)),
            "{warnings:?}"
        );
        let document = get_document(&conn, id).unwrap();
        let version = latest_version(&conn, id).unwrap();
        for r in recipients(&conn, version.id).unwrap() {
            let page = failing.page(&document.token, &r.token).unwrap();
            assert!(!page.contains("executed.pdf"), "{page}");
            assert!(page.contains("href=\"../v1/signing-record.pdf\""), "{page}");
        }
        assert!(version.executed_checksum.is_some());
        assert_eq!(version.executed_public_checksum, None);
        assert_eq!(m.sent.borrow().len(), 2, "the email still goes");

        let regenerated =
            regenerate_signing_record(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s)).unwrap();
        assert!(regenerated.fully_published());
        assert!(latest_version(&conn, id)
            .unwrap()
            .executed_public_checksum
            .is_some());

        let again =
            regenerate_signing_record(&conn, dir.path(), id, "Initech", Ok(&failing), Some(&s))
                .unwrap();
        assert!(again.published && !again.executed_published);
        assert!(!again.fully_published() && again.failed());
        assert_eq!(
            latest_version(&conn, id).unwrap().executed_public_checksum,
            None
        );
    }

    #[test]
    fn the_saved_sign_off_closes_every_signed_copy_email() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        crate::db::set_metadata(&conn, "company_name", "Initech").unwrap();
        crate::db::set_metadata(
            &conn,
            crate::invoicing::greeting::SIGN_OFF_KEY,
            "Thanks,\n${companyName}",
        )
        .unwrap();
        let document = get_document(&conn, id).unwrap();
        let version = latest_version(&conn, id).unwrap();
        let m = FakeMailer::default();
        complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        let sent = m.sent.borrow();
        let frozen = recipients(&conn, version.id).unwrap();
        assert_eq!(sent.len(), frozen.len());
        for (mail, r) in sent.iter().zip(&frozen) {
            let url = document_page_url(FakeDocumentPublisher::BASE, &document.token, &r.token);
            assert!(
                mail.text.ends_with(&format!("{url}\n\nThanks,\nInitech\n")),
                "{}",
                mail.text
            );
        }
    }

    #[test]
    fn the_signed_email_names_who_accepted_for_the_client_and_who_countersigned() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let m = FakeMailer::default();
        complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        let sent = m.sent.borrow();
        assert!(!sent.is_empty());
        for mail in sent.iter() {
            assert!(
                mail.text.contains(
                    "Accepted by Pat Example, on behalf of Cedar Systems, on 2026-10-06."
                ),
                "{}",
                mail.text
            );
            assert!(
                mail.text
                    .contains("Countersigned by Sam Example on 2026-10-07."),
                "{}",
                mail.text
            );
        }
    }

    const SIGN_OFF_WARNING: &str =
        "Warning: the signed copies were emailed without the email sign-off";

    #[test]
    fn a_bad_saved_sign_off_still_sends_the_signed_copies_without_it_and_warns_once() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        crate::db::set_metadata(
            &conn,
            crate::invoicing::greeting::SIGN_OFF_KEY,
            "Thanks, ${firstName}",
        )
        .unwrap();
        let m = FakeMailer::default();
        let warnings =
            complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        let sent = m.sent.borrow();
        assert_eq!(sent.len(), 2, "every recipient still gets the signed copy");
        for mail in sent.iter() {
            assert!(!mail.text.contains("Thanks"), "{}", mail.text);
            assert!(mail.text.ends_with("/index.html\n"), "{}", mail.text);
        }
        assert_eq!(
            warnings
                .iter()
                .filter(|w| w.starts_with(SIGN_OFF_WARNING))
                .count(),
            1,
            "{warnings:?}"
        );
        still_executed(&conn, id);
    }

    #[test]
    fn the_sign_off_warning_waits_for_a_send_that_went() {
        struct Refuses;
        impl crate::invoicing::gateway::Mailer for Refuses {
            fn send(&self, _mail: &OutgoingMail<'_>) -> Result<()> {
                Err(NigelError::Other("mailgun 500: boom".into()))
            }
        }
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        crate::db::set_metadata(
            &conn,
            crate::invoicing::greeting::SIGN_OFF_KEY,
            "Thanks, ${firstName}",
        )
        .unwrap();
        let warnings = complete_execution(
            &conn,
            dir.path(),
            id,
            "Initech",
            Ok(&p),
            Some(&s),
            Ok(&Refuses),
        );
        assert!(
            !warnings.iter().any(|w| w.starts_with(SIGN_OFF_WARNING)),
            "nothing was emailed, so nothing went without a sign-off: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("emailed the signed copy to 0 of 2")),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_failed_send_names_the_address_and_a_summary_says_who_was_missed() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let m = FakeMailer {
            fail_on_call: Some(1),
            ..Default::default()
        };
        let warnings =
            complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        let mail_warnings: Vec<_> = warnings.iter().filter(|w| w.contains("emailed")).collect();
        assert_eq!(
            mail_warnings,
            [
                "Warning: the signed copy could not be emailed to Sam Example <sam@cedar.test> (mailgun 500: boom).",
                "Warning: emailed the signed copy to 1 of 2 recipients; not sent to Sam Example <sam@cedar.test>. Send them the signed PDF and the signing record yourself.",
            ],
            "{warnings:?}"
        );
        assert_eq!(m.sent.borrow().len(), 1, "the first recipient was emailed");
        still_executed(&conn, id);
    }

    #[test]
    fn missing_mail_configuration_is_one_sentence_with_what_to_do() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let mailgun = Unavailable {
            service: "Mailgun",
            keys: &["mailgun_api_key", "mailgun_domain", "from_email"],
            state: UnavailableState::Partial(vec!["from_email"]),
        };
        let warnings = complete_execution::<_, _, FakeMailer>(
            &conn,
            dir.path(),
            id,
            "Initech",
            Ok(&p),
            Some(&s),
            Err(&mailgun),
        );
        let mail: Vec<_> = warnings.iter().filter(|w| w.contains("Mailgun")).collect();
        assert_eq!(
            mail,
            ["Warning: Mailgun is only partly configured (missing: from_email), so no signed copy was emailed. Send the signed PDF and the signing record to the recipients yourself, and set from_email to email them for future documents."]
        );
        still_executed(&conn, id);
    }

    #[test]
    fn a_version_with_no_recipients_says_nobody_was_emailed() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let version = latest_version(&conn, id).unwrap();
        conn.execute(
            "DELETE FROM document_recipients WHERE version_id = ?1",
            [version.id],
        )
        .unwrap();
        let m = FakeMailer::default();
        let warnings =
            complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        assert!(
            warnings.contains(
                &"Warning: version 1 has no recipients on record, so no signed copy was emailed."
                    .to_string()
            ),
            "{warnings:?}"
        );
        assert!(m.sent.borrow().is_empty());
    }

    #[test]
    fn with_nothing_configured_the_countersignature_stands() {
        let (dir, conn) = test_conn();
        let (id, _, _) = executed(&conn, dir.path());
        let (r2, mailgun) = (unset("R2"), unset("Mailgun"));
        let warnings = complete_execution::<FakeDocumentPublisher, FakeResponseSource, FakeMailer>(
            &conn,
            dir.path(),
            id,
            "",
            Err(&r2),
            None,
            Err(&mailgun),
        );
        assert!(!warnings.is_empty());
        if cfg!(feature = "pdf") {
            assert!(dir.path().join(signing_record_rel(id, 1)).exists());
        } else {
            assert!(warnings.iter().any(|w| w == RECORD_UNAVAILABLE));
        }
        still_executed(&conn, id);
    }

    #[cfg(not(feature = "pdf"))]
    #[test]
    fn without_pdf_support_the_signed_copy_still_goes_out_alone() {
        let (dir, conn) = test_conn();
        let (id, p, s) = executed(&conn, dir.path());
        let m = FakeMailer::default();
        let warnings =
            complete_execution(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s), Ok(&m));
        assert_eq!(warnings, vec![RECORD_UNAVAILABLE.to_string()]);
        assert!(
            RECORD_UNAVAILABLE.starts_with("Warning: ")
                && RECORD_UNAVAILABLE.contains("`pdf` feature")
        );
        let sent = m.sent.borrow();
        assert!(sent.iter().all(|mail| mail.attachments.len() == 1));
        assert!(
            regenerate_signing_record(&conn, dir.path(), id, "Initech", Ok(&p), Some(&s)).is_err()
        );
    }
}
