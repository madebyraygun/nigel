//! A send and a replace of the same draft running at once, in each order they
//! can meet. The server opens a connection per request, so the other request
//! runs here on a second connection from inside a publisher call.
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::model::{checksum_of, DocumentStatus};
use super::replace::replace_draft_pdf;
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
    fired: Cell<bool>,
    replaced: RefCell<Option<Result<String>>>,
}

impl ReplacingPublisher {
    fn new(dir: &Path, id: i64, new_pdf: &[u8], at: At) -> Self {
        Self {
            inner: FakeDocumentPublisher::default(),
            db: dir.join("t.db"),
            data_dir: dir.to_path_buf(),
            id,
            new_pdf: new_pdf.to_vec(),
            at,
            fired: Cell::new(false),
            replaced: RefCell::new(None),
        }
    }

    fn fire(&self, at: At) {
        if self.at != at || self.fired.replace(true) {
            return;
        }
        let other = crate::db::get_connection(&self.db).unwrap();
        let result =
            replace_draft_pdf(&other, &self.data_dir, self.id, &self.new_pdf, "2026-10-05")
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
    let publisher = ReplacingPublisher::new(dir.path(), id, &new_pdf, At::BeforeFreeze);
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
    let publisher =
        ReplacingPublisher::new(dir.path(), id, &fixture_pdf("too late"), At::AfterFreeze);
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

/// A publisher that runs `hook` once, at `at`.
struct Hooked<F: Fn()> {
    inner: FakeDocumentPublisher,
    at: At,
    hook: F,
    fired: Cell<bool>,
}

impl<F: Fn()> Hooked<F> {
    fn new(at: At, hook: F) -> Self {
        Self {
            inner: FakeDocumentPublisher::default(),
            at,
            hook,
            fired: Cell::new(false),
        }
    }

    fn fire(&self, at: At) {
        if self.at == at && !self.fired.replace(true) {
            (self.hook)();
        }
    }
}

impl<F: Fn()> DocumentPublisher for Hooked<F> {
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

/// Send A loads; a replace lands; send B loads the new PDF and freezes; A then
/// fails at its freeze. A's rollback must leave B's recipients, so B is
/// recorded with them.
#[test]
fn a_send_that_loses_at_freeze_leaves_the_winning_sends_recipients() {
    use std::sync::{Arc, Barrier};

    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    drop(conn);
    let db = dir.path().join("t.db");
    let data = dir.path().to_path_buf();
    let start_b = Arc::new(Barrier::new(2));
    let b_frozen = Arc::new(Barrier::new(2));
    let a_done = Arc::new(Barrier::new(2));

    let a = {
        let (db, data) = (db.clone(), data.clone());
        let (start_b, b_frozen, a_done) = (start_b.clone(), b_frozen.clone(), a_done.clone());
        std::thread::spawn(move || {
            let conn = crate::db::get_connection(&db).unwrap();
            let publisher = Hooked::new(At::BeforeFreeze, || {
                let other = crate::db::get_connection(&db).unwrap();
                replace_draft_pdf(
                    &other,
                    &data,
                    id,
                    &fixture_pdf("replaced while A loads"),
                    "2026-10-05",
                )
                .expect("nothing is frozen yet");
                start_b.wait();
                b_frozen.wait();
            });
            let mailer = FakeMailer::default();
            let failure = send_document_traced(
                &conn,
                id,
                &[pat()],
                &ctx(&data),
                &publisher,
                &mailer,
                &FakeResponseSource::default(),
            )
            .err();
            let emailed = mailer.sent.borrow().len();
            a_done.wait();
            failure.map(|f| (f.step, code(&f.source), f.cleanup_warnings, emailed))
        })
    };
    let b = {
        let (db, data) = (db.clone(), data.clone());
        std::thread::spawn(move || {
            start_b.wait();
            let conn = crate::db::get_connection(&db).unwrap();
            let publisher = Hooked::new(At::AfterFreeze, || {
                b_frozen.wait();
                a_done.wait();
            });
            send_document(
                &conn,
                id,
                &[pat()],
                &ctx(&data),
                &publisher,
                &FakeMailer::default(),
                &FakeResponseSource::default(),
            )
            .map(|o| o.links.len())
            .map_err(|e| e.to_string())
        })
    };
    let (step, reason, cleanup, emailed) = a.join().unwrap().expect("send A fails");
    let links = b.join().unwrap().expect("send B succeeds");

    assert_eq!((step, reason), (DocumentSendStep::Freeze, "pdf_changed"));
    assert!(cleanup.is_empty(), "{cleanup:?}");
    assert_eq!(emailed, 0);
    let conn = crate::db::get_connection(&db).unwrap();
    let v = latest_version(&conn, id).unwrap();
    assert!(v.sent_at.is_some());
    assert_eq!(page_recipients(&conn, v.id).unwrap().len(), links);
    assert_eq!(links, 1);
}

/// Another send re-freezes the version while this one publishes: this send's
/// record is refused rather than recorded over the other's recipients, and
/// its rollback leaves them.
#[test]
fn a_send_whose_recipients_were_replaced_is_not_recorded_and_leaves_the_others() {
    use super::model::gen_document_token;
    use super::record::freeze_recipients;

    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let other_token = gen_document_token();
    let publisher = Hooked::new(At::AfterFreeze, || {
        let other = crate::db::get_connection(&dir.path().join("t.db")).unwrap();
        let v = latest_version(&other, id).unwrap();
        freeze_recipients(&other, v.id, &v.checksum, &[(pat(), other_token.clone())])
            .expect("the other send freezes over this one");
    });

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

    assert_eq!(failure.step, DocumentSendStep::Record);
    assert_eq!(code(&failure.source), "recipients_changed");
    let v = latest_version(&conn, id).unwrap();
    assert!(v.sent_at.is_none());
    let left: Vec<String> = page_recipients(&conn, v.id)
        .unwrap()
        .into_iter()
        .map(|r| r.token)
        .collect();
    assert_eq!(left, [other_token]);
}

/// Send A freezes and is uploading; send B takes over A's recipients and
/// fails at its own publish. B's rollback puts A's rows back, so a replace is
/// still refused while A runs, and a later send C sends the PDF A loaded.
#[test]
fn a_failed_send_that_took_over_a_running_send_puts_its_recipients_back() {
    let (dir, conn) = test_conn();
    let (id, old_pdf) = draft(&conn, dir.path());
    let db = dir.path().join("t.db");
    let a_token = RefCell::new(String::new());
    let b_failure = RefCell::new(None);
    let replaced = RefCell::new(None);
    let c_mailer = FakeMailer::default();
    let c_publisher = FakeDocumentPublisher::default();
    let c_recorded = RefCell::new(None);

    let publisher = Hooked::new(At::AfterFreeze, || {
        let other = crate::db::get_connection(&db).unwrap();
        let v = latest_version(&other, id).unwrap();
        *a_token.borrow_mut() = page_recipients(&other, v.id).unwrap()[0].token.clone();
        let failing = FakeDocumentPublisher {
            fail_when_key_contains: Some("document.pdf".into()),
            ..Default::default()
        };
        let b = send_document_traced(
            &other,
            id,
            &[pat()],
            &ctx(dir.path()),
            &failing,
            &FakeMailer::default(),
            &FakeResponseSource::default(),
        );
        *b_failure.borrow_mut() = b.err().map(|f| (f.step, f.cleanup_warnings));
        let frozen: Vec<String> = page_recipients(&other, v.id)
            .unwrap()
            .into_iter()
            .map(|r| r.token)
            .collect();
        assert_eq!(frozen, [a_token.borrow().clone()], "A's rows are back");

        *replaced.borrow_mut() = Some(
            replace_draft_pdf(&other, dir.path(), id, &fixture_pdf("new"), "2026-10-05")
                .map(|o| o.checksum),
        );
        *c_recorded.borrow_mut() = Some(
            send_document(
                &other,
                id,
                &[pat()],
                &ctx(dir.path()),
                &c_publisher,
                &c_mailer,
                &FakeResponseSource::default(),
            )
            .map(|o| o.version)
            .map_err(|e| e.to_string()),
        );
    });

    let a = send_document_traced(
        &conn,
        id,
        &[pat()],
        &ctx(dir.path()),
        &publisher,
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    );

    let (b_step, b_cleanup) = b_failure.borrow_mut().take().expect("B fails");
    assert_eq!(b_step, DocumentSendStep::Publish);
    assert!(b_cleanup.is_empty(), "{b_cleanup:?}");
    let replaced = replaced.borrow_mut().take().unwrap();
    assert_eq!(code(&replaced.unwrap_err()), "send_in_progress");
    assert_eq!(c_recorded.borrow_mut().take().unwrap(), Ok(1));
    let a = a.expect_err("A is not recorded over C");
    assert_eq!(a.step, DocumentSendStep::Record);

    let v = latest_version(&conn, id).unwrap();
    assert!(v.sent_at.is_some());
    assert_eq!(
        v.checksum,
        checksum_of(&old_pdf),
        "recorded: the PDF A and C sent"
    );
    assert_eq!(read_version_pdf(dir.path(), &v).unwrap(), old_pdf);
    for published in publisher
        .inner
        .objects
        .borrow()
        .iter()
        .chain(c_publisher.objects.borrow().iter())
        .filter(|(k, _)| k.ends_with("/document.pdf"))
    {
        assert_eq!(published.1, old_pdf, "{}", published.0);
    }
    assert_eq!(c_mailer.sent.borrow()[0].attachments[0].1, old_pdf);
    let c_tokens: Vec<String> = page_recipients(&conn, v.id)
        .unwrap()
        .into_iter()
        .map(|r| r.token)
        .collect();
    assert_eq!(c_tokens.len(), 1);
    assert_ne!(c_tokens[0], *a_token.borrow());
}

/// A freezes, B takes over from A, C takes over from B; B then fails. B's
/// rollback must not put A's rows back over C's.
#[test]
fn a_rollback_puts_nothing_back_over_a_later_sends_recipients() {
    use super::model::gen_document_token;
    use super::record::{freeze_recipients_displacing, unfreeze_restoring};

    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let v = latest_version(&conn, id).unwrap();
    let freeze = |label: &str| {
        let token = format!("{label}-{}", gen_document_token());
        let (_, displaced) =
            freeze_recipients_displacing(&conn, v.id, &v.checksum, &[(pat(), token.clone())])
                .unwrap();
        (token, displaced)
    };
    let tokens = |conn: &Connection| -> Vec<String> {
        page_recipients(conn, v.id)
            .unwrap()
            .into_iter()
            .map(|r| r.token)
            .collect()
    };

    let (a, from_nobody) = freeze("a");
    assert!(from_nobody.is_empty());
    let (b, from_a) = freeze("b");
    let (c, _) = freeze("c");

    unfreeze_restoring(&conn, v.id, &[b], &from_a).unwrap();
    assert_eq!(tokens(&conn), std::slice::from_ref(&c), "C's rows stand");
    assert!(!tokens(&conn).contains(&a), "A's rows stay out");

    unfreeze_restoring(&conn, v.id, &[c], &Default::default()).unwrap();
    assert!(tokens(&conn).is_empty());
}

/// With nothing frozen after its own rows go, a rollback puts back exactly the
/// rows its freeze took over, CCs included.
#[test]
fn a_rollback_with_nothing_else_frozen_puts_back_the_rows_it_took_over() {
    use super::model::{gen_document_token, NewRecipient, RecipientRole};
    use super::record::{freeze_recipients_displacing, unfreeze_restoring};

    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let v = latest_version(&conn, id).unwrap();
    let alex = NewRecipient::new(RecipientRole::Cc, "Alex Example", "alex@cedar.test");
    let (first, _) = freeze_recipients_displacing(
        &conn,
        v.id,
        &v.checksum,
        &[(pat(), gen_document_token()), (alex, gen_document_token())],
    )
    .unwrap();
    let (second, displaced) =
        freeze_recipients_displacing(&conn, v.id, &v.checksum, &[(pat(), gen_document_token())])
            .unwrap();

    unfreeze_restoring(&conn, v.id, &[second[0].token.clone()], &displaced).unwrap();

    let rows = |r: Vec<super::model::Recipient>| -> Vec<_> {
        r.into_iter()
            .map(|r| (r.role, r.name, r.email, r.token, r.position))
            .collect()
    };
    assert_eq!(rows(page_recipients(&conn, v.id).unwrap()), rows(first));
}

/// Send C's freeze commits in the gap after send S's: S takes as its own only
/// the tokens it froze, so its failure leaves C's rows and a replace is still
/// refused while C runs.
#[test]
fn a_freeze_committing_just_after_another_is_not_taken_as_its_own() {
    use super::model::gen_document_token;
    use super::record::{freeze_recipients_displacing, AFTER_FREEZE_COMMIT};

    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let db = dir.path().join("t.db");
    let c_token = gen_document_token();
    let fired = std::rc::Rc::new(std::cell::Cell::new(false));
    AFTER_FREEZE_COMMIT.with(|h| {
        let (db, c_token, fired) = (db.clone(), c_token.clone(), fired.clone());
        *h.borrow_mut() = Some(Box::new(move || {
            if fired.replace(true) {
                return;
            }
            let other = crate::db::get_connection(&db).unwrap();
            let v = latest_version(&other, id).unwrap();
            freeze_recipients_displacing(&other, v.id, &v.checksum, &[(pat(), c_token.clone())])
                .unwrap();
        }));
    });
    let failing = FakeDocumentPublisher {
        fail_when_key_contains: Some("document.pdf".into()),
        ..Default::default()
    };
    let s = send_document_traced(
        &conn,
        id,
        &[pat()],
        &ctx(dir.path()),
        &failing,
        &FakeMailer::default(),
        &FakeResponseSource::default(),
    );
    AFTER_FREEZE_COMMIT.with(|h| *h.borrow_mut() = None);

    assert!(fired.get());
    let s = s.expect_err("S fails at its publish");
    assert_eq!(s.step, DocumentSendStep::Publish);
    assert!(s.cleanup_warnings.is_empty(), "{:?}", s.cleanup_warnings);
    let v = latest_version(&conn, id).unwrap();
    let left: Vec<String> = page_recipients(&conn, v.id)
        .unwrap()
        .into_iter()
        .map(|r| r.token)
        .collect();
    assert_eq!(left, [c_token], "C's rows stand");
    let r = replace_draft_pdf(
        &conn,
        dir.path(),
        id,
        &fixture_pdf("while C is live"),
        "2026-10-05",
    );
    assert_eq!(code(&r.unwrap_err()), "send_in_progress");
}

/// A taken-over row whose id another row has since been given is put back
/// under a new id: its token is what the earlier send knows it by.
#[test]
fn a_put_back_row_whose_id_was_taken_gets_a_new_one() {
    use super::model::gen_document_token;
    use super::record::{freeze_recipients_displacing, unfreeze_restoring};

    let (dir, conn) = test_conn();
    let (id, _) = draft(&conn, dir.path());
    let v = latest_version(&conn, id).unwrap();
    let a = gen_document_token();
    freeze_recipients_displacing(&conn, v.id, &v.checksum, &[(pat(), a.clone())]).unwrap();
    let a_id = page_recipients(&conn, v.id).unwrap()[0].id;
    let b = gen_document_token();
    let (_, from_a) =
        freeze_recipients_displacing(&conn, v.id, &v.checksum, &[(pat(), b.clone())]).unwrap();
    let other = seed_document(&conn, dir.path(), seed_client(&conn, "Juniper Labs"), "NDA");
    let ov = latest_version(&conn, other).unwrap();
    let elsewhere = gen_document_token();
    freeze_recipients_displacing(&conn, ov.id, &ov.checksum, &[(pat(), elsewhere.clone())])
        .unwrap();
    for (id, token) in [(a_id + 1000, &b), (a_id, &elsewhere)] {
        conn.execute(
            "UPDATE document_recipients SET id = ?1 WHERE token = ?2",
            rusqlite::params![id, token],
        )
        .unwrap();
    }

    unfreeze_restoring(&conn, v.id, std::slice::from_ref(&b), &from_a).unwrap();

    let back = page_recipients(&conn, v.id).unwrap();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].token, a);
}
