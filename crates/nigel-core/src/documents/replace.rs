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
//! longer the one it loaded. Whichever comes second fails, and nothing it
//! would have sent goes out.
//!
//! The old file is overwritten, not kept as a version. What Nigel holds of it
//! elsewhere is only what an earlier send that failed part-way left: the PDF
//! and pages it published, and the copies it emailed before the failure. The
//! next send publishes over them.
//!
//! On disk the new file is written beside the old one under a unique name,
//! the old one is moved aside, the new one renamed into place, and the
//! checksum committed; any failure moves the old file back and rolls the row
//! back. A crash part-way can leave the file and the checksum disagreeing
//! (`document show` reports it as changed, and the old file is beside it as
//! `.vN.pdf.replaced-…`); replacing again repairs it. Staging files a crash
//! left behind are removed by the next replace of that version.
use std::path::Path;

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

/// How a replace treats a send that has not finished.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplaceOptions {
    /// Clear the recipients a send left frozen on the version and replace
    /// anyway. For a send that stopped part-way and will not finish; a send
    /// still running is then refused when it tries to record itself.
    pub abandon_send: bool,
}

fn latest_is_sent(id: i64, number: i64, sent_at: &str) -> NigelError {
    NigelError::Conflict {
        code: "version_sent",
        message: format!(
            "Version {number} of document #{id} was sent on {}, so its PDF cannot be replaced. Use `document revise` to add a new version.",
            &sent_at[..sent_at.len().min(10)]
        ),
    }
}

fn send_in_progress(id: i64, number: i64) -> NigelError {
    NigelError::Conflict {
        code: "send_in_progress",
        message: format!(
            "Version {number} of document #{id} has recipients recorded for a send that has not finished. If a send is running, try again once it finishes. If a send stopped part-way, replace with --abandon-send (abandonSend on the API) to clear it."
        ),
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

/// `.vN.pdf.<tag>-<unique>` beside `rel`: unique per call, so two replaces in
/// one process never share a file.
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

/// Remove the staging files earlier replaces of `rel` left behind. Run under
/// the write lock, which every replace holds while it has a staging file, so
/// none of them belongs to a replace still running. The moved-aside old files
/// are left: after a crash one may be the only copy of the PDF.
fn remove_stale_staging(data_dir: &Path, rel: &str) {
    let path = data_dir.join(rel);
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let prefix = format!(".{}.replacing-", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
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
    write: &|dir, rel, pdf| write_version_file(dir, rel, pdf),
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
    replace_draft_pdf_with(conn, data_dir, id, pdf, today, ReplaceOptions::default())
}

pub fn replace_draft_pdf_with(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
    options: ReplaceOptions,
) -> Result<ReplaceOutcome> {
    replace(conn, data_dir, id, pdf, today, options, &REAL)
}

fn replace(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
    options: ReplaceOptions,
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
        if !options.abandon_send {
            return Err(send_in_progress(id, version.number));
        }
        tx.execute(
            "DELETE FROM document_recipients WHERE version_id = ?1",
            [version.id],
        )?;
        tx.execute(
            "DELETE FROM document_cc_recipients WHERE version_id = ?1",
            [version.id],
        )?;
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

    remove_stale_staging(data_dir, &version.file_path);
    let staging_rel = sibling(&version.file_path, "replacing");
    let staging = data_dir.join(&staging_rel);
    let final_path = data_dir.join(&version.file_path);
    let aside = data_dir.join(sibling(&version.file_path, "replaced"));
    if let Err(e) = (hooks.write)(data_dir, &staging_rel, pdf) {
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }
    let unchanged = |e: &dyn std::fmt::Display| {
        NigelError::Other(format!(
            "Could not move the new PDF into place for document #{id} ({e}); the old PDF is unchanged."
        ))
    };
    // A draft whose file went missing is repaired by a replace, with nothing
    // to move aside.
    let had_old = final_path.is_file();
    if had_old {
        if let Err(e) = (hooks.rename)(&final_path, &aside) {
            let _ = std::fs::remove_file(&staging);
            return Err(unchanged(&e));
        }
    }
    let put_back = || -> std::io::Result<()> {
        let _ = std::fs::remove_file(&staging);
        if had_old {
            (hooks.rename)(&aside, &final_path)
        } else {
            Ok(())
        }
    };
    if let Err(e) = (hooks.rename)(&staging, &final_path) {
        return Err(match put_back() {
            Ok(()) => unchanged(&e),
            Err(back) => NigelError::Other(format!(
                "Could not move the new PDF into place for document #{id} ({e}), nor the old one back ({back}); the old PDF is at {}.",
                aside.display()
            )),
        });
    }
    if let Err(e) = tx.commit() {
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
    Ok(ReplaceOutcome {
        version: version.number,
        checksum,
    })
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
        fixture_pdf, pat, seed_client, seed_document, sent_document_with_fakes, test_conn,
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
            ReplaceOptions::default(),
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
            ReplaceOptions::default(),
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
            ReplaceOptions::default(),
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
            ReplaceOptions::default(),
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
            ReplaceOptions::default(),
            &hooks,
        )
        .unwrap_err();

        refused(&err, "send_in_progress");
        assert_eq!(snapshot(&conn, dir.path(), id), before);
        assert!(leftovers(dir.path(), &conn, id).is_empty());
    }

    #[test]
    fn abandoning_a_stopped_send_clears_its_recipients_and_replaces() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let v = latest_version(&conn, id).unwrap();
        freeze_recipients(
            &conn,
            v.id,
            &v.checksum,
            &[
                (pat(), gen_document_token()),
                (
                    NewRecipient::new(RecipientRole::Cc, "Alex Example", "alex@cedar.test"),
                    gen_document_token(),
                ),
            ],
        )
        .unwrap();
        let pdf = fixture_pdf("corrected");

        let err = replace_draft_pdf(&conn, dir.path(), id, &pdf, "2026-10-09").unwrap_err();
        refused(&err, "send_in_progress");
        assert!(err.to_string().contains("--abandon-send"), "{err}");

        let out = replace_draft_pdf_with(
            &conn,
            dir.path(),
            id,
            &pdf,
            "2026-10-09",
            ReplaceOptions { abandon_send: true },
        )
        .unwrap();

        assert_eq!(out.checksum, checksum_of(&pdf));
        assert!(crate::documents::store::page_recipients(&conn, v.id)
            .unwrap()
            .is_empty());
        let v = latest_version(&conn, id).unwrap();
        assert_eq!(read_version_pdf(dir.path(), &v).unwrap(), pdf);
    }

    #[test]
    fn a_replace_removes_the_staging_files_a_crash_left_and_keeps_a_moved_aside_pdf() {
        let (dir, conn) = test_conn();
        let id = draft(&conn, dir.path());
        let v = latest_version(&conn, id).unwrap();
        let file = dir.path().join(&v.file_path);
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let stale = file.with_file_name(format!(".{name}.replacing-1-abc"));
        let aside = file.with_file_name(format!(".{name}.replaced-1-abc"));
        std::fs::write(&stale, b"half").unwrap();
        std::fs::write(&aside, b"old").unwrap();

        replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("x"), "2026-10-09").unwrap();

        assert!(!stale.exists());
        assert!(aside.exists());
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
