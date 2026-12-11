//! A send and a replace of the same draft running at once, in each order they
//! can meet. The server opens a connection per request, so the other request
//! runs here on a second connection from inside a publisher call.
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::model::{checksum_of, DocumentStatus};
use super::replace::{replace_draft_pdf, replace_draft_pdf_with, ReplaceOptions};
use super::send::{send_document, send_document_traced, DocumentSendStep, SendContext};
use super::store::{get_document, latest_version, page_recipients, read_version_pdf};
use super::testing::{
    fixture_pdf, pat, seed_client, seed_document, test_conn, FakeDocumentPublisher, FakeMailer,
    FakeResponseSource,
};
use crate::error::{NigelError, Result};
use crate::invoicing::gateway::DocumentPublisher;

/// When, inside the send, the other request's replace runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    /// `public_base`: after Load, before Freeze.
    BeforeFreeze,
    /// `publish_pdf`: after Freeze, before the emails and the record.
    AfterFreeze,
}

struct ReplacingPublisher {
    inner: FakeDocumentPublisher,
    db: PathBuf,
    data_dir: PathBuf,
    id: i64,
    new_pdf: Vec<u8>,
    at: At,
    options: ReplaceOptions,
    fired: Cell<bool>,
    replaced: RefCell<Option<Result<String>>>,
}

impl ReplacingPublisher {
    fn new(dir: &Path, id: i64, new_pdf: &[u8], at: At, options: ReplaceOptions) -> Self {
        Self {
            inner: FakeDocumentPublisher::default(),
            db: dir.join("t.db"),
            data_dir: dir.to_path_buf(),
            id,
            new_pdf: new_pdf.to_vec(),
            at,
            options,
            fired: Cell::new(false),
            replaced: RefCell::new(None),
        }
    }

    fn fire(&self, at: At) {
        if self.at != at || self.fired.replace(true) {
            return;
        }
        let other = crate::db::get_connection(&self.db).unwrap();
        let result = replace_draft_pdf_with(
            &other,
            &self.data_dir,
            self.id,
            &self.new_pdf,
            "2026-10-05",
            self.options,
        )
        .map(|o| o.checksum);
        *self.replaced.borrow_mut() = Some(result);
    }

    fn published_pdfs(&self) -> Vec<Vec<u8>> {
        self.inner
            .objects
            .borrow()
            .iter()
            .filter(|(k, _)| k.ends_with("/document.pdf"))
            .map(|(_, b)| b.clone())
            .collect()
    }
}

impl DocumentPublisher for ReplacingPublisher {
    fn publish_pdf(&self, t: &str, v: i64, pdf: &[u8]) -> Result<String> {
        self.fire(At::AfterFreeze);
        self.inner.publish_pdf(t, v, pdf)
    }
    fn publish_page(&self, t: &str, rt: &str, html: &[u8]) -> Result<String> {
        self.inner.publish_page(t, rt, html)
    }
    fn publish_signing_record(
        &self,
        t: &str,
        v: i64,
        f: &str,
        pdf: &super::signing_record::Redacted,
    ) -> Result<String> {
        self.inner.publish_signing_record(t, v, f, pdf)
    }
    fn publish_executed_copy(
        &self,
        t: &str,
        v: i64,
        f: &str,
        pdf: &super::signing_record::Redacted,
    ) -> Result<String> {
        self.inner.publish_executed_copy(t, v, f, pdf)
    }
    fn public_base(&self) -> &str {
        self.fire(At::BeforeFreeze);
        self.inner.public_base()
    }
}

fn ctx(dir: &Path) -> SendContext<'_> {
    SendContext {
        data_dir: dir,
        company: "Initech",
        response_url: Some("https://docs.example.test/d/respond"),
        today: "2026-10-05",
        greeting: None,
        expected_checksum: None,
    }
}

fn draft(conn: &Connection, dir: &Path) -> (i64, Vec<u8>) {
    let id = seed_document(
        conn,
        dir,
        seed_client(conn, "Cedar Systems"),
        "Website rebuild",
    );
    let old = read_version_pdf(dir, &latest_version(conn, id).unwrap()).unwrap();
    (id, old)
}

fn code(err: &NigelError) -> &'static str {
    match err {
        NigelError::Conflict { code, .. } => code,
        other => panic!("not a conflict: {other:?}"),
    }
}

#[test]
fn a_replace_between_load_and_freeze_fails_the_send_before_anything_goes_out() {
    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let new_pdf = fixture_pdf("replaced mid-send");
    let publisher = ReplacingPublisher::new(
        dir.path(),
        id,
        &new_pdf,
        At::BeforeFreeze,
        ReplaceOptions::default(),
    );
    let mailer = FakeMailer::default();

    let failure = send_document_traced(
        &conn,
        id,
        &[pat()],
        &ctx(dir.path()),
        &publisher,
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap_err();

    assert!(matches!(publisher.replaced.borrow().as_ref(), Some(Ok(_))));
    assert_eq!(failure.step, DocumentSendStep::Freeze);
    assert_eq!(code(&failure.source), "pdf_changed");
    assert!(failure.source.to_string().contains("send was stopped"));
    assert!(publisher.published_pdfs().is_empty(), "nothing published");
    assert!(mailer.sent.borrow().is_empty(), "nothing emailed");
    let v = latest_version(&conn, id).unwrap();
    assert!(v.sent_at.is_none());
    assert!(page_recipients(&conn, v.id).unwrap().is_empty());
    assert_eq!(read_version_pdf(dir.path(), &v).unwrap(), new_pdf);

    let mailer = FakeMailer::default();
    let publisher = FakeDocumentPublisher::default();
    send_document(
        &conn,
        id,
        &[pat()],
        &ctx(dir.path()),
        &publisher,
        &mailer,
        &FakeResponseSource::default(),
    )
    .expect("sending again sends the new PDF");
    assert_eq!(mailer.sent.borrow()[0].attachments[0].1, new_pdf);
}

#[test]
fn a_replace_after_freeze_is_refused_and_the_send_delivers_the_pdf_it_records() {
    let (dir, conn) = test_conn();
    let (id, old_pdf) = draft(&conn, dir.path());
    let publisher = ReplacingPublisher::new(
        dir.path(),
        id,
        &fixture_pdf("too late"),
        At::AfterFreeze,
        ReplaceOptions::default(),
    );
    let mailer = FakeMailer::default();

    send_document(
        &conn,
        id,
        &[pat()],
        &ctx(dir.path()),
        &publisher,
        &mailer,
        &FakeResponseSource::default(),
    )
    .expect("the send stands");

    let replaced = publisher.replaced.borrow_mut().take().unwrap();
    assert_eq!(code(&replaced.unwrap_err()), "send_in_progress");
    let v = latest_version(&conn, id).unwrap();
    assert!(v.sent_at.is_some());
    assert_eq!(v.checksum, checksum_of(&old_pdf));
    assert_eq!(read_version_pdf(dir.path(), &v).unwrap(), old_pdf);
    assert_eq!(publisher.published_pdfs(), std::slice::from_ref(&old_pdf));
    assert_eq!(mailer.sent.borrow()[0].attachments[0].1, old_pdf);
}

#[test]
fn abandoning_a_send_that_is_still_running_fails_it_at_the_record() {
    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let new_pdf = fixture_pdf("abandoned under it");
    let publisher = ReplacingPublisher::new(
        dir.path(),
        id,
        &new_pdf,
        At::AfterFreeze,
        ReplaceOptions { abandon_send: true },
    );

    let failure = send_document_traced(
        &conn,
        id,
        &[pat()],
        &ctx(dir.path()),
        &publisher,
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    )
    .unwrap_err();

    assert!(matches!(publisher.replaced.borrow().as_ref(), Some(Ok(_))));
    assert_eq!(failure.step, DocumentSendStep::Record);
    assert_eq!(code(&failure.source), "pdf_changed");
    assert_eq!(failure.document_status, Some(DocumentStatus::Draft));
    let v = latest_version(&conn, id).unwrap();
    assert!(v.sent_at.is_none());
    assert_eq!(v.checksum, checksum_of(&new_pdf));
}

#[test]
fn a_replace_before_the_send_loads_is_simply_what_the_send_sends() {
    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let new_pdf = fixture_pdf("replaced first");
    replace_draft_pdf(&conn, dir.path(), id, &new_pdf, "2026-10-05").unwrap();
    let mailer = FakeMailer::default();

    send_document(
        &conn,
        id,
        &[pat()],
        &ctx(dir.path()),
        &FakeDocumentPublisher::default(),
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap();

    let v = latest_version(&conn, id).unwrap();
    assert_eq!(v.checksum, checksum_of(&new_pdf));
    assert_eq!(mailer.sent.borrow()[0].attachments[0].1, new_pdf);
}

#[test]
fn a_send_naming_the_pdf_it_previewed_is_refused_once_that_pdf_is_replaced() {
    let (dir, conn) = test_conn();
    let (id, old_pdf) = draft(&conn, dir.path());
    let previewed = checksum_of(&old_pdf);
    replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("new"), "2026-10-05").unwrap();
    let publisher = FakeDocumentPublisher::default();
    let mailer = FakeMailer::default();

    let failure = send_document_traced(
        &conn,
        id,
        &[pat()],
        &SendContext {
            expected_checksum: Some(&previewed),
            ..ctx(dir.path())
        },
        &publisher,
        &mailer,
        &FakeResponseSource::default(),
    )
    .unwrap_err();

    assert_eq!(failure.step, DocumentSendStep::Load);
    assert_eq!(code(&failure.source), "pdf_changed");
    assert!(publisher.objects.borrow().is_empty());
    assert!(mailer.sent.borrow().is_empty());
    assert_eq!(
        get_document(&conn, id).unwrap().status,
        DocumentStatus::Draft
    );
}
