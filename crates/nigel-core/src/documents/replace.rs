//! Replacing the PDF of a draft: the latest version while it is unsent, which
//! is a newly filed document or an unsent revision. The version keeps its
//! number, path and row; only the file and its checksum change. A sent version
//! never changes, so once the latest is sent a new file goes through
//! `revise_with_republish` instead.
//!
//! Nothing outside the version row holds an unsent version's file or checksum:
//! responses, published pages and executed copies all hang off sent versions
//! (`sync` reads only `latest_sent_version`), so the old file is overwritten
//! rather than kept.
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::documents::guards::{self, ensure_allowed, Action};
use crate::documents::model::{checksum_of, DocumentStatus};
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

fn latest_is_sent(id: i64, number: i64, sent_at: &str) -> NigelError {
    NigelError::Conflict {
        code: "version_sent",
        message: format!(
            "Version {number} of document #{id} was sent on {}, so its PDF cannot be replaced. Use `document revise` to add a new version.",
            &sent_at[..sent_at.len().min(10)]
        ),
    }
}

/// The staging file beside the version's, so the rename into place stays on
/// one filesystem.
fn staging_path(final_path: &Path) -> PathBuf {
    let name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    final_path.with_file_name(format!(".{name}.replacing-{}", std::process::id()))
}

/// Swap the PDF of document `id`'s latest version, which must be unsent. Every
/// check runs before anything is written; a failure at any step leaves the old
/// file and its checksum as they were.
pub fn replace_draft_pdf(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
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
    let recipients: i64 = conn.query_row(
        "SELECT COUNT(*) FROM document_recipients WHERE version_id = ?1",
        [version.id],
        |r| r.get(0),
    )?;
    if recipients > 0 {
        return Err(NigelError::Conflict {
            code: "send_in_progress",
            message: format!(
                "Version {} of document #{id} is being sent; try again once the send finishes.",
                version.number
            ),
        });
    }

    let final_path = data_dir.join(&version.file_path);
    let staging = staging_path(&final_path);
    let staging_rel = staging
        .strip_prefix(data_dir)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| version.file_path.clone());
    if let Err(e) = write_version_file(data_dir, &staging_rel, pdf) {
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }

    let swap = || -> Result<()> {
        let tx = conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE document_versions SET checksum = ?1
              WHERE id = ?2 AND checksum = ?3 AND sent_at IS NULL",
            params![checksum, version.id, version.checksum],
        )?;
        if changed != 1 {
            return Err(NigelError::Conflict {
                code: "document_changed",
                message: format!(
                    "Document #{id} changed while its PDF was being replaced; reload it and try again."
                ),
            });
        }
        tx.execute(
            "UPDATE documents SET updated_at = ?2 WHERE id = ?1",
            params![id, today],
        )?;
        tx.commit()?;
        Ok(())
    };
    if let Err(e) = swap() {
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&staging, &final_path) {
        let _ = std::fs::remove_file(&staging);
        let restored = conn.execute(
            "UPDATE document_versions SET checksum = ?1 WHERE id = ?2 AND checksum = ?3",
            params![version.checksum, version.id, checksum],
        );
        return Err(match restored {
            Ok(_) => NigelError::Other(format!(
                "Could not move the new PDF into place for document #{id} ({e}); the old PDF is unchanged."
            )),
            Err(re) => NigelError::Other(format!(
                "Could not move the new PDF into place for document #{id} ({e}), and its old checksum could not be restored ({re}); `document show {id}` will report the file as changed."
            )),
        });
    }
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

    #[test]
    fn a_failed_write_leaves_the_old_pdf_and_checksum() {
        let (dir, conn) = test_conn();
        let client = seed_client(&conn, "Cedar Systems");
        let id = seed_document(&conn, dir.path(), client, "Website rebuild");
        let before = snapshot(&conn, dir.path(), id);
        let v = latest_version(&conn, id).unwrap();
        std::fs::create_dir(staging_path(&dir.path().join(&v.file_path))).unwrap();

        let result = replace_draft_pdf(&conn, dir.path(), id, &fixture_pdf("x"), "2026-10-09");

        assert!(result.is_err());
        assert_eq!(snapshot(&conn, dir.path(), id), before);
        let v = latest_version(&conn, id).unwrap();
        assert!(read_version_pdf(dir.path(), &v).is_ok());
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
