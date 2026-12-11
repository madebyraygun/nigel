//! Replacing the PDF of a draft: the latest version while it is unsent, which
//! is a newly filed document or an unsent revision. The version keeps its
//! number, path and row; only the file and its checksum change. A sent version
//! never changes, so once the latest is sent a new file goes through
//! `revise_with_republish` instead.
//!
//! A replace and a send of the same draft can run at once (the server opens a
//! connection per request). They meet on the version row: the swap runs in one
//! `BEGIN IMMEDIATE` transaction that refuses while recipients are frozen on
//! the version, and a send's freeze and record refuse when the checksum is no
//! longer the one it loaded. Whichever comes second fails; a send that loses
//! at its freeze has published and emailed nothing. A send's rollback puts
//! back the recipients of an earlier send it took over from when nothing else
//! is frozen, so while any send may still be running a replace is refused. A
//! send that stopped part-way and left recipients frozen keeps refusing every
//! replace, which says a send is in progress, until the draft is sent.
//!
//! The old file is overwritten, not kept as a version. What Nigel holds of it
//! elsewhere is only what an earlier send that failed part-way left: the PDF
//! and pages it published, and the copies it emailed before the failure. The
//! next send publishes over them.
//!
//! The new file is written and synced under a unique name beside the old one
//! before the write lock is taken. Under the lock the old file is moved aside
//! as `.vN.pdf.replaced-…`, the new one renamed into place, the directory
//! synced and the checksum committed; any failure moves the old file back and
//! rolls the row back. A crash part-way can leave the version's file missing
//! (between the two renames) or not matching its checksum (between the rename
//! and the commit, or a power loss that undid the rename after the commit).
//! In each case the file holding the recorded checksum is beside it, moved
//! aside or staged; the read error names it, and the next replace of the
//! version puts it back before it starts. That replace also removes a
//! moved-aside file a crash after the commit left, and staging files older
//! than an hour.
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::documents::guards::{self, ensure_allowed, Action};
use crate::documents::model::{checksum_of, gen_document_token, DocumentStatus};
use crate::documents::store::{
    ensure_not_filed, ensure_pdf, get_document, latest_sent_version, latest_version,
    write_version_file,
};
use crate::error::{NigelError, Result};
use crate::invoicing::invoices::validate_date;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceOutcome {
    /// The number of the version whose file was replaced.
    pub version: i64,
    pub checksum: String,
}

/// How old a staging file must be before a replace removes it as left by a
/// crash rather than written by a replace still running.
const STALE_STAGING: Duration = Duration::from_secs(60 * 60);

const STAGING: &str = "replacing";
const ASIDE: &str = "replaced";

fn latest_is_sent(id: i64, number: i64, sent_at: &str) -> NigelError {
    NigelError::Conflict {
        code: "version_sent",
        message: format!(
            "Version {number} of document #{id} was sent on {}, so its PDF cannot be replaced. Use `document revise` to add a new version.",
            &sent_at[..sent_at.len().min(10)]
        ),
    }
}

fn send_in_progress(id: i64) -> NigelError {
    NigelError::Conflict {
        code: "send_in_progress",
        message: format!("Document #{id} has a send in progress, so its PDF cannot be replaced."),
    }
}

fn document_changed(id: i64) -> NigelError {
    NigelError::Conflict {
        code: "document_changed",
        message: format!(
            "Document #{id} changed while its PDF was being replaced; reload it and try again."
        ),
    }
}

/// `.vN.pdf.<tag>-<unique>` beside `rel`: unique per call, so two replaces
/// never share a file.
fn sibling(rel: &str, tag: &str) -> String {
    let path = Path::new(rel);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(
        ".{name}.{tag}-{}-{}",
        std::process::id(),
        gen_document_token()
    ))
    .to_string_lossy()
    .into_owned()
}

/// The files beside `rel` whose names carry `tag`.
fn siblings_tagged(data_dir: &Path, rel: &str, tag: &str) -> Vec<PathBuf> {
    let path = data_dir.join(rel);
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Vec::new();
    };
    let prefix = format!(".{}.{tag}-", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| e.path())
        .collect()
}

/// The file beside the version's at `rel` that an interrupted replace left
/// holding the recorded `checksum` — moved aside, or staged and never renamed
/// in durably — if there is one: what a missing or changed file's error names.
pub fn restorable(data_dir: &Path, rel: &str, checksum: &str) -> Option<PathBuf> {
    siblings_tagged(data_dir, rel, ASIDE)
        .into_iter()
        .chain(siblings_tagged(data_dir, rel, STAGING))
        .find(|p| std::fs::read(p).is_ok_and(|b| checksum_of(&b) == checksum))
}

/// Sync the directory holding `path`, so a rename in it survives power loss.
fn sync_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Undo what a crash part-way through an earlier replace of the version left,
/// under the write lock, which every replace holds while it moves files. When
/// the version's file is missing or does not hold the recorded checksum, a
/// moved-aside file that does is put back, or else a staging file that does
/// (a commit whose rename was lost to power loss). Any other moved-aside file
/// is left over from a replace that committed, and is removed, as is a
/// staging file older than [`STALE_STAGING`]; a newer one may belong to a
/// replace still writing it outside the lock.
fn recover(data_dir: &Path, rel: &str, checksum: &str) -> Result<()> {
    let path = data_dir.join(rel);
    let current_ok = std::fs::read(&path).is_ok_and(|b| checksum_of(&b) == checksum);
    if !current_ok {
        if let Some(found) = restorable(data_dir, rel, checksum) {
            std::fs::rename(&found, &path)?;
            sync_dir(&path)?;
        }
    }
    for aside in siblings_tagged(data_dir, rel, ASIDE) {
        let _ = std::fs::remove_file(&aside);
    }
    for staging in siblings_tagged(data_dir, rel, STAGING) {
        let stale = std::fs::metadata(&staging)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= STALE_STAGING));
        if stale {
            let _ = std::fs::remove_file(&staging);
        }
    }
    Ok(())
}

/// Write the staging file and sync it to disk, so the rename under the lock
/// publishes complete bytes.
fn write_synced(data_dir: &Path, rel: &str, pdf: &[u8]) -> Result<()> {
    write_version_file(data_dir, rel, pdf)?;
    std::fs::File::open(data_dir.join(rel))?.sync_all()?;
    Ok(())
}

type WriteFn<'a> = &'a dyn Fn(&Path, &str, &[u8]) -> Result<()>;
type RenameFn<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<()>;

/// The seams the tests use to interleave another request or fail a step.
struct Hooks<'a> {
    before_swap: &'a dyn Fn(),
    write: WriteFn<'a>,
    rename: RenameFn<'a>,
}

const REAL: Hooks<'static> = Hooks {
    before_swap: &|| {},
    write: &|dir, rel, pdf| write_synced(dir, rel, pdf),
    rename: &|from, to| std::fs::rename(from, to),
};

/// Swap the PDF of document `id`'s latest version, which must be unsent.
pub fn replace_draft_pdf(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
) -> Result<ReplaceOutcome> {
    replace(conn, data_dir, id, pdf, today, &REAL)
}

fn replace(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
    hooks: &Hooks<'_>,
) -> Result<ReplaceOutcome> {
    let document = get_document(conn, id)?;
    if matches!(
        document.status,
        DocumentStatus::Sent | DocumentStatus::ChangesRequested
    ) {
        if let Some(sent) = latest_sent_version(conn, id)? {
            return Err(latest_is_sent(
                id,
                sent.number,
                sent.sent_at.as_deref().unwrap_or_default(),
            ));
        }
    }
    ensure_allowed(id, document.status, Action::Replace)?;
    guards::ensure_client_active_for_documents(conn, document.client_id)?;
    ensure_pdf(pdf)?;
    let today = validate_date(today, "replace date")?;
    let checksum = checksum_of(pdf);
    let version = latest_version(conn, id)?;

    let earlier: Option<i64> = conn
        .query_row(
            "SELECT number FROM document_versions WHERE document_id = ?1 AND checksum = ?2
              ORDER BY number LIMIT 1",
            params![id, checksum],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(number) = earlier {
        return Err(NigelError::Conflict {
            code: "unchanged_pdf",
            message: if number == version.number {
                format!("This PDF is already version {number} of document #{id}.")
            } else {
                format!(
                    "This PDF is identical to version {number} of document #{id}; choose a different file."
                )
            },
        });
    }
    ensure_not_filed(conn, document.client_id, &checksum, Some(id))?;

    let staging_rel = sibling(&version.file_path, STAGING);
    let staging = data_dir.join(&staging_rel);
    if let Err(e) = (hooks.write)(data_dir, &staging_rel, pdf) {
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }
    let result = swap(
        conn, data_dir, id, &version, &checksum, &today, &staging, hooks,
    );
    if result.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    result.map(|()| ReplaceOutcome {
        version: version.number,
        checksum,
    })
}

/// Under the write lock: check the version is still the unsent one the checks
/// ran against with nothing frozen on it, then move the old file aside, the
/// staged one into place, and commit.
#[allow(clippy::too_many_arguments)]
fn swap(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    version: &crate::documents::model::DocumentVersion,
    checksum: &str,
    today: &str,
    staging: &Path,
    hooks: &Hooks<'_>,
) -> Result<()> {
    (hooks.before_swap)();

    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let row: Option<(String, Option<String>, bool, i64)> = tx
        .query_row(
            "SELECT v.checksum, v.sent_at,
                    v.number = (SELECT MAX(number) FROM document_versions WHERE document_id = v.document_id),
                    (SELECT COUNT(*) FROM document_recipients WHERE version_id = v.id)
                  + (SELECT COUNT(*) FROM document_cc_recipients WHERE version_id = v.id)
               FROM document_versions v WHERE v.id = ?1",
            [version.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((current, sent_at, latest, frozen)) = row else {
        return Err(document_changed(id));
    };
    if let Some(sent_at) = sent_at {
        return Err(latest_is_sent(id, version.number, &sent_at));
    }
    if !latest || current != version.checksum {
        return Err(document_changed(id));
    }
    if frozen > 0 {
        return Err(send_in_progress(id));
    }
    let changed = tx.execute(
        "UPDATE document_versions SET checksum = ?1
          WHERE id = ?2 AND checksum = ?3 AND sent_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM document_recipients WHERE version_id = ?2)
            AND NOT EXISTS (SELECT 1 FROM document_cc_recipients WHERE version_id = ?2)",
        params![checksum, version.id, version.checksum],
    )?;
    if changed != 1 {
        return Err(document_changed(id));
    }
    tx.execute(
        "UPDATE documents SET updated_at = ?2 WHERE id = ?1",
        params![id, today],
    )?;

    recover(data_dir, &version.file_path, &version.checksum)?;
    let final_path = data_dir.join(&version.file_path);
    let aside = data_dir.join(sibling(&version.file_path, ASIDE));
    let unchanged = |e: &dyn std::fmt::Display| {
        NigelError::Other(format!(
            "Could not move the new PDF into place for document #{id} ({e}); the old PDF is unchanged."
        ))
    };
    // A draft whose file went missing is repaired by a replace, with nothing
    // to move aside.
    let had_old = final_path.is_file();
    if had_old {
        (hooks.rename)(&final_path, &aside).map_err(|e| unchanged(&e))?;
    }
    let put_back = || -> std::io::Result<()> {
        if had_old {
            (hooks.rename)(&aside, &final_path)
        } else {
            Ok(())
        }
    };
    if let Err(e) = (hooks.rename)(staging, &final_path) {
        return Err(match put_back() {
            Ok(()) => unchanged(&e),
            Err(back) => NigelError::Other(format!(
                "Could not move the new PDF into place for document #{id} ({e}), nor the old one back ({back}); the old PDF is at {}.",
                aside.display()
            )),
        });
    }
    let committed = sync_dir(&final_path)
        .map_err(NigelError::from)
        .and_then(|()| tx.commit().map_err(NigelError::from));
    if let Err(e) = committed {
        let _ = std::fs::remove_file(&final_path);
        return Err(match put_back() {
            Ok(()) => unchanged(&e),
            Err(back) => NigelError::Other(format!(
                "Could not record the new PDF for document #{id} ({e}), nor move the old one back ({back}); the old PDF is at {}.",
                aside.display()
            )),
        });
    }
    let _ = std::fs::remove_file(&aside);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::lifecycle::revise_with_republish;
    use crate::documents::model::{gen_document_token, NewRecipient, RecipientRole};
    use crate::documents::record::{freeze_recipients, record_withdrawal};
    use crate::documents::store::{
        document_record, file_document, read_version_pdf, versions, NewDocument,
    };
    use crate::documents::testing::{
        fixture_pdf, seed_client, seed_document, sent_document_with_fakes, test_conn,
        FakeResponseSource,
    };

    fn snapshot(conn: &Connection, dir: &Path, id: i64) -> (String, String, Vec<u8>) {
        let v = latest_version(conn, id).unwrap();
        let doc = get_document(conn, id).unwrap();
        (
            v.checksum.clone(),
            doc.updated_at,
            std::fs::read(dir.join(&v.file_path)).unwrap(),
        )
    }

    #[test]
    fn a_draft_takes_a_new_pdf_and_keeps_its_client_kind_and_title() {
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Cedar Systems");
        let id = seed_document(&conn, dir.path(), client, "Website rebuild");
        let before = get_document(&conn, id).unwrap();
        let pdf = fixture_pdf("replacement");

        let out = replace_draft_pdf(&conn, dir.path(), id, &pdf, "2026-10-09").unwrap();

        assert_eq!(out.version, 1);
        assert_eq!(out.checksum, checksum_of(&pdf));
        let record = document_record(&conn, id).unwrap();
        assert_eq!(record.versions.len(), 1);
        let v1 = &record.versions[0].version;
        assert_eq!(v1.checksum, checksum_of(&pdf));
        assert_eq!(read_version_pdf(dir.path(), v1).unwrap(), pdf);
        let after = &record.document;
        assert_eq!(
            (after.client_id, after.kind_id, after.title.as_str()),
            (before.client_id, before.kind_id, before.title.as_str())
        );
        assert_eq!(after.status, DocumentStatus::Draft);
        assert_eq!(after.updated_at, "2026-10-09");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path().join(format!("documents/{id}")))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, ["v1.pdf"]);
    }

    #[test]
    fn the_replaced_file_stays_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Cedar Systems");
        let id = seed_document(&conn, dir.path(), client, "Private");
        replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("new"), "2026-10-09").unwrap();
        let v = latest_version(&conn, id).unwrap();
        let mode = std::fs::metadata(dir.path().join(&v.file_path))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn a_sent_document_is_refused_naming_the_sent_version_and_revise() {
        let (dir, conn) = test_conn();
        let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
        let before = snapshot(&conn, dir.path(), id);

        let err = replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("late"), "2026-10-09")
            .unwrap_err();

        assert!(matches!(
            err,
            NigelError::Conflict {
                code: "version_sent",
                ..
            }
        ));
        let message = err.to_string();
        assert!(message.contains("Version 1"), "{message}");
        assert!(message.contains("2026-10-05"), "{message}");
        assert!(message.contains("document revise"), "{message}");
        assert_eq!(snapshot(&conn, dir.path(), id), before);
    }

    #[test]
    fn an_unsent_revision_is_a_draft_and_takes_a_new_pdf() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        revise_with_republish(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("v2"),
            "2026-10-07",
            "Initech",
            Some(&p),
            Some(&s),
        )
        .unwrap();
        let v1_before = versions(&conn, id).unwrap()[0].clone();

        let pdf = fixture_pdf("v2, corrected");
        let out = replace_draft_pdf(&conn, dir.path(), id, &pdf, "2026-10-08").unwrap();

        assert_eq!(out.version, 2);
        let all = versions(&conn, id).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].checksum, v1_before.checksum);
        assert!(read_version_pdf(dir.path(), &all[0]).is_ok());
        assert_eq!(read_version_pdf(dir.path(), &all[1]).unwrap(), pdf);
    }

    #[test]
    fn document_sync_skips_a_draft_so_never_reads_a_version_being_replaced() {
        use crate::documents::sync::sync_documents;
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        revise_with_republish(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("v2"),
            "2026-10-07",
            "Initech",
            Some(&p),
            Some(&s),
        )
        .unwrap();
        replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("v2b"), "2026-10-08").unwrap();
        let before = snapshot(&conn, dir.path(), id);
        let refusing = FakeResponseSource {
            fail_fetch: true,
            ..Default::default()
        };

        let report = sync_documents(&conn, "Initech", &refusing, Some(&p), None).unwrap();

        assert_eq!((report.documents_checked, report.recorded), (0, 0));
        assert!(report.failures.is_empty(), "a fetch was attempted");
        assert_eq!(snapshot(&conn, dir.path(), id), before);
    }

    #[test]
    fn a_bad_pdf_is_refused_and_the_draft_is_unchanged() {
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Cedar Systems");
        let id = seed_document(&conn, dir.path(), client, "Website rebuild");
        let before = snapshot(&conn, dir.path(), id);

        for bytes in [
            &b"<!doctype html><p>%PDF-1.7</p>"[..],
            &b"%PDF"[..],
            &b""[..],
        ] {
            let err = replace_draft_pdf(&conn, dir.path(), id, bytes, "2026-10-09").unwrap_err();
            assert!(matches!(err, NigelError::Invalid(_)), "{bytes:?}");
            assert_eq!(snapshot(&conn, dir.path(), id), before);
        }
    }

    #[test]
    fn the_same_file_or_an_earlier_versions_file_is_refused() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        let v1_pdf = read_version_pdf(dir.path(), &latest_version(&conn, id).unwrap()).unwrap();
        revise_with_republish(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("v2"),
            "2026-10-07",
            "Initech",
            Some(&p),
            Some(&s),
        )
        .unwrap();
        let before = snapshot(&conn, dir.path(), id);

        let same =
            replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("v2"), "2026-10-08").unwrap_err();
        assert!(same.to_string().contains("already version 2"), "{same}");
        let earlier = replace_draft_pdf(&conn, dir.path(), id, &v1_pdf, "2026-10-08").unwrap_err();
        assert!(
            earlier.to_string().contains("identical to version 1"),
            "{earlier}"
        );
        assert_eq!(snapshot(&conn, dir.path(), id), before);
    }

    #[test]
    fn a_pdf_filed_as_another_live_document_for_the_client_is_refused() {
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Cedar Systems");
        let pdf = fixture_pdf("taken");
        let other = file_document(
            &conn,
            dir.path(),
            &NewDocument {
                client_id: client,
                kind: "Proposal",
                title: "Retainer",
            },
            &pdf,
            "2026-10-05",
        )
        .unwrap();
        let id = seed_document(&conn, dir.path(), client, "Website rebuild");
        let before = snapshot(&conn, dir.path(), id);

        let err = replace_draft_pdf(&conn, dir.path(), id, &pdf, "2026-10-09").unwrap_err();
        assert!(matches!(
            err,
            NigelError::Conflict {
                code: "duplicate_document",
                ..
            }
        ));
        assert!(err.to_string().contains(&format!("#{other}")));
        assert_eq!(snapshot(&conn, dir.path(), id), before);
    }

    #[test]
    fn a_withdrawn_draft_or_an_archived_client_is_refused() {
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Harbor & Vale");
        let withdrawn = seed_document(&conn, dir.path(), client, "Withdrawn");
        record_withdrawal(&conn, withdrawn, "2026-10-05").unwrap();
        let err = replace_draft_pdf(
            &conn,
            dir.path(),
            withdrawn,
            &fixture_pdf("x"),
            "2026-10-09",
        )
        .unwrap_err();
        assert!(matches!(
            err,
            NigelError::Conflict {
                code: "document_terminal",
                ..
            }
        ));

        let draft = seed_document(&conn, dir.path(), client, "Draft");
        crate::invoicing::clients::archive_client(&conn, client, "2026-10-06").unwrap();
        let err = replace_draft_pdf(&conn, dir.path(), draft, &fixture_pdf("y"), "2026-10-09")
            .unwrap_err();
        assert!(err.to_string().contains("unarchive it"), "{err}");
    }

    #[test]
    fn a_draft_mid_send_is_refused() {
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Juniper Labs");
        let id = seed_document(&conn, dir.path(), client, "Website rebuild");
        let v = latest_version(&conn, id).unwrap();
        freeze_recipients(
            &conn,
            v.id,
            &v.checksum,
            &[(
                NewRecipient::new(RecipientRole::Signer, "Pat Example", "pat@juniper.test"),
                gen_document_token(),
            )],
        )
        .unwrap();
        let before = snapshot(&conn, dir.path(), id);
        let err =
            replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("x"), "2026-10-09").unwrap_err();
        assert!(matches!(
            err,
            NigelError::Conflict {
                code: "send_in_progress",
                ..
            }
        ));
        assert_eq!(snapshot(&conn, dir.path(), id), before);
    }

    /// The hidden files beside the version's PDF: staging and moved-aside.
    fn leftovers(dir: &Path, conn: &Connection, id: i64) -> Vec<String> {
        let v = latest_version(conn, id).unwrap();
        let path = dir.join(&v.file_path);
        let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        names.sort();
        names
    }

    fn second_conn(dir: &Path) -> Connection {
        crate::db::get_connection(&dir.join("t.db")).unwrap()
    }

    fn draft(conn: &Connection, dir: &Path) -> i64 {
        let client = seed_client(conn, "Cedar Systems");
        seed_document(conn, dir, client, "Website rebuild")
    }

    fn refused(err: &NigelError, expected: &str) {
        assert!(
            matches!(err, NigelError::Conflict { code, .. } if *code == expected),
            "{err:?}"
        );
    }

    #[test]
    fn a_failed_write_leaves_the_old_pdf_and_checksum() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let before = snapshot(&conn, dir.path(), id);
        let hooks = Hooks {
            write: &|_, _, _| Err(NigelError::Other("disk full".into())),
            ..REAL
        };

        let result = replace(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("x"),
            "2026-10-09",
            &hooks,
        );

        assert!(result.is_err());
        assert_eq!(snapshot(&conn, dir.path(), id), before);
        assert!(leftovers(dir.path(), &conn, id).is_empty());
    }

    #[test]
    fn a_failed_rename_into_place_puts_the_old_pdf_back() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let before = snapshot(&conn, dir.path(), id);
        let hooks = Hooks {
            rename: &|from, to| {
                if from.to_string_lossy().contains(".replacing-") {
                    Err(std::io::Error::other("cross-device link"))
                } else {
                    std::fs::rename(from, to)
                }
            },
            ..REAL
        };

        let err = replace(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("x"),
            "2026-10-09",
            &hooks,
        )
        .unwrap_err();

        assert!(
            err.to_string().contains("the old PDF is unchanged"),
            "{err}"
        );
        assert_eq!(snapshot(&conn, dir.path(), id), before);
        assert!(leftovers(dir.path(), &conn, id).is_empty());
    }

    #[test]
    fn a_failed_move_aside_leaves_the_old_pdf_and_checksum() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let before = snapshot(&conn, dir.path(), id);
        let hooks = Hooks {
            rename: &|_, _| Err(std::io::Error::other("permission denied")),
            ..REAL
        };

        let err = replace(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("x"),
            "2026-10-09",
            &hooks,
        )
        .unwrap_err();

        assert!(
            err.to_string().contains("the old PDF is unchanged"),
            "{err}"
        );
        assert_eq!(snapshot(&conn, dir.path(), id), before);
        assert!(leftovers(dir.path(), &conn, id).is_empty());
    }

    #[test]
    fn a_replace_that_lands_first_makes_the_other_one_document_changed() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let theirs = fixture_pdf("theirs");
        let hooks = Hooks {
            before_swap: &|| {
                replace_draft_pdf(
                    &second_conn(dir.path()),
                    dir.path(),
                    id,
                    &theirs,
                    "2026-10-09",
                )
                .expect("the other replace lands");
            },
            ..REAL
        };

        let err = replace(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("mine"),
            "2026-10-09",
            &hooks,
        )
        .unwrap_err();

        refused(&err, "document_changed");
        let v = latest_version(&conn, id).unwrap();
        assert_eq!(v.checksum, checksum_of(&theirs));
        assert_eq!(read_version_pdf(dir.path(), &v).unwrap(), theirs);
        assert!(leftovers(dir.path(), &conn, id).is_empty());
    }

    #[test]
    fn concurrent_replaces_leave_the_file_matching_its_checksum() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let path = dir.path().to_path_buf();
        for round in 0..10 {
            let threads: Vec<_> = (0..2)
                .map(|t| {
                    let path = path.clone();
                    std::thread::spawn(move || {
                        let conn = second_conn(&path);
                        let pdf = fixture_pdf(&format!("round {round}, thread {t}"));
                        replace_draft_pdf(&conn, &path, id, &pdf, "2026-10-09")
                    })
                })
                .collect();
            let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            assert!(results.iter().any(Result::is_ok), "{results:?}");
            for err in results.iter().filter_map(|r| r.as_ref().err()) {
                refused(err, "document_changed");
            }
            let v = latest_version(&conn, id).unwrap();
            assert!(read_version_pdf(dir.path(), &v).is_ok(), "round {round}");
            assert!(leftovers(dir.path(), &conn, id).is_empty(), "round {round}");
        }
    }

    #[test]
    fn a_send_frozen_between_the_checks_and_the_swap_refuses_the_replace() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let before = snapshot(&conn, dir.path(), id);
        let v = latest_version(&conn, id).unwrap();
        let hooks = Hooks {
            before_swap: &|| {
                freeze_recipients(
                    &second_conn(dir.path()),
                    v.id,
                    &v.checksum,
                    &[(
                        NewRecipient::new(RecipientRole::Signer, "Pat Example", "pat@cedar.test"),
                        gen_document_token(),
                    )],
                )
                .expect("the send freezes");
            },
            ..REAL
        };

        let err = replace(
            &conn,
            dir.path(),
            id,
            &fixture_pdf("x"),
            "2026-10-09",
            &hooks,
        )
        .unwrap_err();

        refused(&err, "send_in_progress");
        assert_eq!(snapshot(&conn, dir.path(), id), before);
        assert!(leftovers(dir.path(), &conn, id).is_empty());
    }

    /// The version's file, and a sibling of it named `.{name}.{tag}-crash`.
    fn beside(dir: &Path, conn: &Connection, id: i64, tag: &str) -> (PathBuf, PathBuf) {
        let file = dir.join(&latest_version(conn, id).unwrap().file_path);
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let other = file.with_file_name(format!(".{name}.{tag}-crash"));
        (file, other)
    }

    fn age(path: &Path, by: Duration) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - by)
            .unwrap();
    }

    #[test]
    fn a_replace_removes_old_staging_and_a_moved_aside_pdf_a_committed_replace_left() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let (_, old_staging) = beside(dir.path(), &conn, id, STAGING);
        let running = old_staging.with_file_name(format!(
            "{}-running",
            old_staging.file_name().unwrap().to_string_lossy()
        ));
        let (_, leftover_aside) = beside(dir.path(), &conn, id, ASIDE);
        std::fs::write(&old_staging, b"half").unwrap();
        age(&old_staging, STALE_STAGING + Duration::from_secs(60));
        std::fs::write(&running, b"being written").unwrap();
        std::fs::write(&leftover_aside, fixture_pdf("an older file")).unwrap();

        replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("x"), "2026-10-09").unwrap();

        assert!(!old_staging.exists(), "a crash's staging file is removed");
        assert!(
            running.exists(),
            "a staging file a replace may still be writing is kept"
        );
        assert!(
            !leftover_aside.exists(),
            "a committed replace's leftover is removed"
        );
    }

    #[test]
    fn a_crash_between_the_renames_is_undone_by_the_next_replace() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let original = snapshot(&conn, dir.path(), id).2;
        let (file, aside) = beside(dir.path(), &conn, id, ASIDE);
        std::fs::rename(&file, &aside).unwrap();

        let v = latest_version(&conn, id).unwrap();
        let err = read_version_pdf(dir.path(), &v).unwrap_err();
        assert!(
            err.to_string().contains(&aside.display().to_string()),
            "the error names the moved-aside file: {err}"
        );

        recover(dir.path(), &v.file_path, &v.checksum).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), original);
        assert!(!aside.exists());
    }

    #[test]
    fn a_crash_between_the_rename_and_the_commit_is_undone_by_the_next_replace() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let (file, aside) = beside(dir.path(), &conn, id, ASIDE);
        std::fs::rename(&file, &aside).unwrap();
        std::fs::write(&file, fixture_pdf("never committed")).unwrap();
        let v = latest_version(&conn, id).unwrap();
        let err = read_version_pdf(dir.path(), &v).unwrap_err();
        assert!(
            err.to_string().contains(&aside.display().to_string()),
            "{err}"
        );

        let pdf = fixture_pdf("the replace after the crash");
        replace_draft_pdf(&conn, dir.path(), id, &pdf, "2026-10-09").unwrap();

        let v = latest_version(&conn, id).unwrap();
        assert_eq!(read_version_pdf(dir.path(), &v).unwrap(), pdf);
        assert!(leftovers(dir.path(), &conn, id).is_empty());
    }

    #[test]
    fn a_moved_aside_file_with_other_bytes_is_not_offered_as_the_restore() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let (file, aside) = beside(dir.path(), &conn, id, ASIDE);
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&aside, fixture_pdf("some other file")).unwrap();

        let v = latest_version(&conn, id).unwrap();
        let err = read_version_pdf(dir.path(), &v).unwrap_err();

        assert!(
            !err.to_string().contains(&aside.display().to_string()),
            "{err}"
        );
        assert!(
            err.to_string().contains("Restore it from a backup"),
            "{err}"
        );
    }

    #[test]
    fn a_staged_file_holding_the_recorded_checksum_is_put_back() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let original = snapshot(&conn, dir.path(), id).2;
        let (file, staging) = beside(dir.path(), &conn, id, STAGING);
        std::fs::rename(&file, &staging).unwrap();
        let v = latest_version(&conn, id).unwrap();
        let err = read_version_pdf(dir.path(), &v).unwrap_err();
        assert!(
            err.to_string().contains(&staging.display().to_string()),
            "{err}"
        );

        recover(dir.path(), &v.file_path, &v.checksum).unwrap();

        assert_eq!(std::fs::read(&file).unwrap(), original);
        assert!(!staging.exists());
    }

    #[test]
    fn a_draft_whose_file_is_missing_is_repaired_by_a_replace() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let v = latest_version(&conn, id).unwrap();
        std::fs::remove_file(dir.path().join(&v.file_path)).unwrap();
        let pdf = fixture_pdf("restored");

        replace_draft_pdf(&conn, dir.path(), id, &pdf, "2026-10-09").unwrap();

        let v = latest_version(&conn, id).unwrap();
        assert_eq!(read_version_pdf(dir.path(), &v).unwrap(), pdf);
    }

    #[test]
    fn a_missing_document_is_not_found() {
        let (dir, conn) = test_conn();
        assert!(matches!(
            replace_draft_pdf(&conn, dir.path(), 99, &fixture_pdf("x"), "2026-10-09"),
            Err(NigelError::NotFound(_))
        ));
    }
}
