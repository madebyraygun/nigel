//! Revise, withdraw and the republish after any change. The change is committed first; closing the response
//! manifest and rewriting the published pages follow best-effort, and whatever
//! could not be reached comes back as warnings.
use std::path::Path;

use rusqlite::Connection;

use super::model::{Document, DocumentStatus, DocumentVersion, RecipientRole, SignatureRole};
use super::record::{add_version, record_withdrawal};
use super::render::{
    relative_pdf_href, render_recipient_page, withdrawn_page_html, CcClosing, Copied,
    ExecutedLinks, PageContext, PageRecipient, PageState, RequestedChange, Stamp,
};
use super::store::{
    cc_recipients, change_requests, get_document, latest_sent_version, page_recipients, signatures,
    version_client_name, versions,
};
use super::wire::{manifest_for, ManifestState};
use crate::error::Result;
use crate::invoicing::client_emails::{cc_closing_email, closing_kind, CcClosingEmail, Composed};
use crate::invoicing::email_templates::load_or_built_in;
use crate::invoicing::gateway::{
    DocumentPublisher, Mailer, OutgoingMail, ResponseSource, Unavailable,
};
use crate::invoicing::mailgun::format_address;
use crate::invoicing::r2::document_page_url;

#[derive(Debug, Clone)]
pub struct ReviseOutcome {
    pub version: i64,
    pub warnings: Vec<String>,
}

fn latest_sent(conn: &Connection, id: i64) -> Result<Option<DocumentVersion>> {
    Ok(versions(conn, id)?
        .into_iter()
        .rev()
        .find(|v| v.sent_at.is_some()))
}

#[allow(clippy::too_many_arguments)]
pub fn revise_with_republish<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    data_dir: &Path,
    id: i64,
    pdf: &[u8],
    today: &str,
    company: &str,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Result<ReviseOutcome> {
    let document = get_document(conn, id)?;
    let sent = latest_sent(conn, id)?;
    let version = add_version(conn, data_dir, id, pdf, today)?;
    let warnings = match sent {
        Some(sent) => close_and_republish(
            conn,
            &document,
            &sent,
            company,
            &PageState::Revising,
            publisher,
            source,
        ),
        None => Vec::new(),
    };
    Ok(ReviseOutcome { version, warnings })
}

pub fn withdraw_with_teardown<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    id: i64,
    today: &str,
    company: &str,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Result<Vec<String>> {
    let document = get_document(conn, id)?;
    let sent: Vec<DocumentVersion> = versions(conn, id)?
        .into_iter()
        .filter(|v| v.sent_at.is_some())
        .collect();
    record_withdrawal(conn, id, today)?;
    let newest = sent.len().saturating_sub(1);
    let mut warnings = Vec::new();
    for (i, version) in sent.iter().enumerate() {
        warnings.extend(teardown(
            conn,
            &document,
            version,
            i == newest,
            &|_| withdrawn_page_html(company, &document.title),
            publisher,
            source,
        ));
    }
    Ok(warnings)
}

/// A stored signature reduced to what a page prints: role, name, title, date.
type Signed = (SignatureRole, String, Option<String>, String);
type Loaded = (Document, DocumentVersion, Vec<Signed>, Vec<RequestedChange>);

/// Close the manifest and rewrite every page of the latest sent version to
/// show the document's current state, then every page of the earlier sent
/// versions as superseded, which repairs one a send could not rewrite. An
/// executed page drawn here offers no signing record; [`super::execute`]
/// republishes it with one.
pub fn republish_after_change<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    id: i64,
    company: &str,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Vec<String> {
    republish_with_links(
        conn,
        id,
        company,
        ExecutedLinks::default(),
        publisher,
        source,
    )
}

/// [`republish_after_change`], with an executed page linking the published
/// signing record and executed copy in `links`.
pub(crate) fn republish_with_links<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    id: i64,
    company: &str,
    links: ExecutedLinks<'_>,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Vec<String> {
    let load = || -> Result<Option<Loaded>> {
        let document = get_document(conn, id)?;
        let Some(version) = latest_sent(conn, id)? else {
            return Ok(None);
        };
        let stamps = signatures(conn, version.id)?
            .into_iter()
            .map(|s| {
                (
                    s.role,
                    s.name,
                    s.title,
                    s.signed_at.chars().take(10).collect(),
                )
            })
            .collect();
        let requests = change_requests(conn, version.id)?
            .into_iter()
            .map(|c| RequestedChange {
                name: c.name,
                note: c.note,
                at: c.requested_at,
            })
            .collect();
        Ok(Some((document, version, stamps, requests)))
    };
    let (document, version, stamps, requests) = match load() {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return Vec::new(),
        Err(e) => return vec![format!("Warning: could not load the document ({e}).")],
    };
    let stamp = |role: SignatureRole| {
        stamps
            .iter()
            .find(|(r, ..)| *r == role)
            .map(|(_, name, title, date)| Stamp {
                name,
                title: title.as_deref(),
                date,
            })
    };
    let state = match (document.status, stamp(SignatureRole::Client)) {
        (DocumentStatus::Accepted, Some(client)) => PageState::Accepted(client),
        (DocumentStatus::Executed, Some(client)) => match stamp(SignatureRole::Countersign) {
            Some(countersign) => PageState::Executed {
                client,
                countersign,
                links,
            },
            None => return Vec::new(),
        },
        (DocumentStatus::ChangesRequested, _) => PageState::ChangesRequested {
            requests: &requests,
        },
        (DocumentStatus::Declined, _) => PageState::Declined,
        _ => return Vec::new(),
    };
    let mut warnings = close_and_republish(
        conn, &document, &version, company, &state, publisher, source,
    );
    if let Some(publisher) = publisher {
        warnings.extend(supersede_earlier_versions(
            conn,
            &document,
            version.number,
            company,
            publisher,
        ));
    }
    warnings
}

/// Rewrite every page of each sent version before `latest` as superseded by
/// it, with no form, for the recipients that version was sent to. The response
/// manifest is the document's one manifest and now describes `latest`, so it
/// is left alone.
pub(crate) fn supersede_earlier_versions<P: DocumentPublisher>(
    conn: &Connection,
    document: &Document,
    latest: i64,
    company: &str,
    publisher: &P,
) -> Vec<String> {
    let earlier = match versions(conn, document.id) {
        Ok(all) => all
            .into_iter()
            .filter(|v| v.number < latest && v.sent_at.is_some()),
        Err(e) => {
            return vec![format!(
                "Warning: could not load the earlier versions to mark them superseded ({e})."
            )]
        }
    };
    let state = PageState::Superseded { latest };
    let mut warnings = Vec::new();
    for version in earlier {
        warnings.extend(republish_version(
            conn,
            document,
            &version,
            company,
            &state,
            false,
            Some(publisher),
            None::<&NoSource>,
        ));
    }
    warnings
}

/// The `ResponseSource` a republish that leaves the manifest alone names.
enum NoSource {}

impl ResponseSource for NoSource {
    fn fetch(&self, _: &str, _: i64, _: &str) -> Result<Option<Vec<u8>>> {
        match *self {}
    }

    fn put_manifest(&self, _: &str, _: &super::wire::Manifest) -> Result<()> {
        match *self {}
    }
}

pub(crate) fn close_and_republish<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    document: &Document,
    version: &DocumentVersion,
    company: &str,
    state: &PageState<'_>,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Vec<String> {
    republish_version(
        conn, document, version, company, state, true, publisher, source,
    )
}

#[allow(clippy::too_many_arguments)]
fn republish_version<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    document: &Document,
    version: &DocumentVersion,
    company: &str,
    state: &PageState<'_>,
    close_manifest: bool,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Vec<String> {
    let client_name = match version_client_name(document, version) {
        Ok(name) => name,
        Err(e) => return vec![format!("Warning: could not load the client ({e}).")],
    };
    let everyone = match page_recipients(conn, version.id) {
        Ok(r) => r,
        Err(e) => return vec![format!("Warning: could not load the recipients ({e}).")],
    };
    let signer = everyone
        .iter()
        .find(|r| r.role == RecipientRole::Signer)
        .map_or("", |r| r.name.as_str());
    let cc: Vec<Copied> = everyone
        .iter()
        .filter(|r| r.role == RecipientRole::Cc)
        .map(|r| Copied {
            name: r.name.clone(),
            email: r.email.clone(),
        })
        .collect();
    let href = relative_pdf_href(version.number);
    let logo = super::send::page_logo_src(conn, publisher.map(|p| p.public_base()));
    let ctx = PageContext {
        company,
        client_name: &client_name,
        kind: &document.kind,
        title: &document.title,
        token: &document.token,
        version: version.number,
        checksum: &version.checksum,
        pdf_href: &href,
        logo_src: logo.as_deref(),
        signer,
        cc: &cc,
    };
    teardown(
        conn,
        document,
        version,
        close_manifest,
        &|recipient| render_recipient_page(&ctx, recipient, state),
        publisher,
        source,
    )
}

#[allow(clippy::too_many_arguments)]
fn teardown<P: DocumentPublisher, R: ResponseSource>(
    conn: &Connection,
    document: &Document,
    version: &DocumentVersion,
    close_manifest: bool,
    render: &dyn Fn(&PageRecipient<'_>) -> String,
    publisher: Option<&P>,
    source: Option<&R>,
) -> Vec<String> {
    let frozen = match page_recipients(conn, version.id) {
        Ok(r) if r.is_empty() => return Vec::new(),
        Ok(r) => r,
        Err(e) => return vec![format!("Warning: could not load the recipients ({e}).")],
    };
    let n = version.number;
    let mut warnings = Vec::new();

    if close_manifest {
        match source {
            None => warnings.push(format!(
                "Warning: r2_private_bucket is not configured, so version {n}'s response manifest is still open."
            )),
            Some(source) => {
                let manifest = manifest_for(version, &frozen, ManifestState::Closed);
                if let Err(e) = source.put_manifest(&document.token, &manifest) {
                    warnings.push(format!("Warning: could not close the response manifest ({e})."));
                }
            }
        }
    }

    match publisher {
        None => warnings.push(format!(
            "Warning: the change is recorded, but the R2 publisher is not configured, so the published pages for version {n} still show the old state."
        )),
        Some(publisher) => {
            for r in &frozen {
                let page = render(&PageRecipient {
                        token: &r.token,
                        role: r.role,
                        name: &r.name,
                    },
                );
                if let Err(e) = publisher.publish_page(&document.token, &r.token, page.as_bytes())
                {
                    warnings.push(format!(
                        "Warning: version {n}: could not republish {}'s page ({e}).",
                        r.name
                    ));
                }
            }
        }
    }
    warnings
}

/// Email each CC of the latest sent version that the document was declined or
/// withdrawn, one message apiece with their page's address, after the change
/// is committed. A version with no CCs sends nothing; whatever could not be
/// sent comes back as warnings.
pub fn notify_ccs_of_closing<P: DocumentPublisher, M: Mailer>(
    conn: &Connection,
    id: i64,
    company: &str,
    closing: CcClosing,
    publisher: Option<&P>,
    mailer: std::result::Result<&M, &Unavailable>,
) -> Vec<String> {
    let load = || -> Result<_> {
        let document = get_document(conn, id)?;
        let Some(version) = latest_sent_version(conn, id)? else {
            return Ok(None);
        };
        let ccs = cc_recipients(conn, version.id)?;
        let client = version.client_name.clone().unwrap_or_default();
        Ok(Some((document, version, ccs, client)))
    };
    let (document, version, ccs, client) = match load() {
        Ok(Some(loaded)) if !loaded.2.is_empty() => loaded,
        Ok(_) => return Vec::new(),
        Err(e) => {
            return vec![format!(
                "Warning: the people copied on document #{id} were not emailed, because it could not be loaded ({e})."
            )]
        }
    };
    let everyone = ccs
        .iter()
        .map(|r| format_address(Some(&r.name), &r.email))
        .collect::<Vec<_>>()
        .join(", ");
    let mailer = match mailer {
        Ok(mailer) => mailer,
        Err(unavailable) => {
            return vec![format!(
                "Warning: {}, so the people copied ({everyone}) were not told; let them know yourself, and {} to email them for future documents.",
                unavailable.why(),
                unavailable.fix()
            )]
        }
    };
    // The decline or withdrawal is already recorded, so a sign-off that cannot
    // be read costs these emails their closing line, never the emails.
    let (sign_off, sign_off_error) = match crate::invoicing::greeting::saved_sign_off(conn) {
        Ok(sign_off) => (sign_off, None),
        Err(e) => (None, Some(e)),
    };
    let (template, template_error) = load_or_built_in(conn, closing_kind(closing));
    let mut warnings = Vec::new();
    let mut missed = 0;
    let mut subject_note = None;
    for r in &ccs {
        let url = publisher.map(|p| document_page_url(p.public_base(), &document.token, &r.token));
        let Composed {
            subject,
            body: text,
            note,
        } = cc_closing_email(
            &template,
            &CcClosingEmail {
                closing,
                name: &r.name,
                company,
                client_name: &client,
                title: &document.title,
                version: version.number,
                url: url.as_deref(),
                sign_off: sign_off.as_deref(),
                note: None,
            },
        );
        subject_note = subject_note.or(note);
        let to = format_address(Some(&r.name), &r.email);
        if let Err(e) = mailer.send(&OutgoingMail {
            to: &to,
            cc: &[],
            subject: &subject,
            text: &text,
            attachments: &[],
        }) {
            warnings.push(format!(
                "Warning: could not email {to}, who is copied on document #{id} ({e}); let them know yourself."
            ));
            missed += 1;
        }
    }
    if let Some(e) = sign_off_error.filter(|_| missed < ccs.len()) {
        warnings.push(format!(
            "Warning: the people copied were emailed without the email sign-off ({e})."
        ));
    }
    if let Some(e) = template_error.filter(|_| missed < ccs.len()) {
        warnings.push(format!(
            "Warning: the people copied were emailed in the built-in wording ({e})."
        ));
    }
    warnings.extend(subject_note.filter(|_| missed < ccs.len()));
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::model::{DocumentStatus, RecipientRole};
    use crate::documents::record::{
        record_countersign, record_manual_accept, record_manual_change_request,
    };
    use crate::documents::send::{send_document, SendContext};
    use crate::documents::store::{get_document, latest_version, recipients, signatures, versions};
    use crate::documents::testing::{
        fixture_pdf, pat, sam, seed_client, seed_document, sent_document_with_fakes, test_conn,
        FakeDocumentPublisher, FakeMailer, FakeResponseSource,
    };
    use crate::documents::wire::ManifestState;

    #[test]
    fn revise_closes_the_manifest_and_republishes_every_live_page_as_being_revised() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        record_manual_change_request(&conn, id, "Sam Example", "Fix the dates", "2026-10-06")
            .unwrap();
        let out = revise_with_republish(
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
        assert_eq!((out.version, out.warnings.len()), (2, 0));
        let doc = get_document(&conn, id).unwrap();
        assert_eq!(
            s.last_manifest(&doc.token).unwrap().state,
            ManifestState::Closed
        );
        let v1 = &versions(&conn, id).unwrap()[0];
        for r in recipients(&conn, v1.id).unwrap() {
            let page = p.page(&doc.token, &r.token).unwrap();
            assert!(page.contains("being revised") && !page.contains("<form"));
        }
    }

    #[test]
    fn the_next_send_after_a_revise_reuses_the_document_token_with_new_recipient_tokens() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        record_manual_change_request(&conn, id, "Sam Example", "Fix the dates", "2026-10-06")
            .unwrap();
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
        let token = get_document(&conn, id).unwrap().token;
        let ctx = SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: None,
            today: "2026-10-08",
            greeting: None,
            expected_checksum: None,
        };
        send_document(
            &conn,
            id,
            &[pat(), sam()],
            &ctx,
            &p,
            &FakeMailer::default(),
            &s,
        )
        .unwrap();
        let all = versions(&conn, id).unwrap();
        let old: Vec<String> = recipients(&conn, all[0].id)
            .unwrap()
            .into_iter()
            .map(|r| r.token)
            .collect();
        let new: Vec<String> = recipients(&conn, all[1].id)
            .unwrap()
            .into_iter()
            .map(|r| r.token)
            .collect();
        assert!(new.iter().all(|t| !old.contains(t)));
        assert_eq!(get_document(&conn, id).unwrap().token, token);
        assert_eq!(s.last_manifest(&token).unwrap().version, 2);
    }

    #[test]
    fn sending_a_later_version_marks_every_page_of_the_earlier_one_superseded() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        record_manual_change_request(&conn, id, "Sam Example", "Fix the dates", "2026-10-06")
            .unwrap();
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
        let ctx = SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: Some("https://docs.example.test/d/respond"),
            today: "2026-10-08",
            greeting: None,
            expected_checksum: None,
        };
        // Version 2 goes to the signer alone; Sam's version 1 page is still live.
        let outcome =
            send_document(&conn, id, &[pat()], &ctx, &p, &FakeMailer::default(), &s).unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);

        let token = get_document(&conn, id).unwrap().token;
        let all = versions(&conn, id).unwrap();
        let old = recipients(&conn, all[0].id).unwrap();
        assert_eq!(old.len(), 2);
        for r in &old {
            let page = p.page(&token, &r.token).unwrap();
            assert!(
                page.contains("superseded by version 2") && !page.contains("<form"),
                "{}: {page}",
                r.name
            );
        }
        for r in recipients(&conn, all[1].id).unwrap() {
            let page = p.page(&token, &r.token).unwrap();
            assert!(page.contains("<form") && !page.contains("superseded"));
        }
        let manifest = s.last_manifest(&token).unwrap();
        assert_eq!((manifest.version, manifest.state), (2, ManifestState::Open));
    }

    #[test]
    fn a_supersede_the_send_could_not_finish_names_the_version_and_the_next_republish_repairs_it() {
        let (dir, conn) = test_conn();
        let (id, mut p, s) = sent_document_with_fakes(&conn, dir.path());
        record_manual_change_request(&conn, id, "Sam Example", "Fix the dates", "2026-10-06")
            .unwrap();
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
        let v1 = versions(&conn, id).unwrap()[0].clone();
        let pat_v1 = recipients(&conn, v1.id)
            .unwrap()
            .into_iter()
            .find(|r| r.name == "Pat Example")
            .unwrap();
        p.fail_when_key_contains = Some(pat_v1.token.clone());
        let ctx = SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: None,
            today: "2026-10-08",
            greeting: None,
            expected_checksum: None,
        };
        let outcome =
            send_document(&conn, id, &[pat()], &ctx, &p, &FakeMailer::default(), &s).unwrap();
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(
            outcome.warnings[0]
                .starts_with("Warning: version 1: could not republish Pat Example's page"),
            "{:?}",
            outcome.warnings
        );
        let token = get_document(&conn, id).unwrap().token;
        assert!(p
            .page(&token, &pat_v1.token)
            .unwrap()
            .contains("being revised"));

        p.fail_when_key_contains = None;
        record_manual_accept(&conn, id, "Pat Example", None, "2026-10-09").unwrap();
        let warnings = republish_after_change(&conn, id, "Initech", Some(&p), Some(&s));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(p
            .page(&token, &pat_v1.token)
            .unwrap()
            .contains("superseded by version 2"));
    }

    #[test]
    fn a_first_send_supersedes_nothing() {
        let (dir, conn) = test_conn();
        let (id, p, _) = sent_document_with_fakes(&conn, dir.path());
        let token = get_document(&conn, id).unwrap().token;
        let v1 = &versions(&conn, id).unwrap()[0];
        for r in recipients(&conn, v1.id).unwrap() {
            assert!(!p.page(&token, &r.token).unwrap().contains("superseded"));
        }
    }

    #[test]
    fn withdraw_commits_first_and_reports_what_it_could_not_reach() {
        let (dir, conn) = test_conn();
        let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
        let warnings = withdraw_with_teardown::<FakeDocumentPublisher, FakeResponseSource>(
            &conn,
            id,
            "2026-10-06",
            "Initech",
            None,
            None,
        )
        .unwrap();
        assert_eq!(warnings.len(), 2);
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::Withdrawn
        );
    }

    #[test]
    fn withdrawing_a_sent_document_closes_the_manifest_and_replaces_every_page() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        let warnings =
            withdraw_with_teardown(&conn, id, "2026-10-06", "Initech", Some(&p), Some(&s)).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let doc = get_document(&conn, id).unwrap();
        let manifest = s.last_manifest(&doc.token).unwrap();
        assert_eq!(
            (manifest.state, manifest.version),
            (ManifestState::Closed, 1)
        );
        let v1 = latest_version(&conn, id).unwrap();
        for r in recipients(&conn, v1.id).unwrap() {
            let page = p.page(&doc.token, &r.token).unwrap();
            assert!(
                page.contains("This document has been withdrawn.") && !page.contains("<form"),
                "{}",
                r.name
            );
        }
    }

    #[test]
    fn withdrawing_after_a_second_send_closes_the_newest_manifest_and_replaces_both_versions_pages()
    {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        record_manual_change_request(&conn, id, "Sam Example", "Fix the dates", "2026-10-06")
            .unwrap();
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
        let ctx = SendContext {
            data_dir: dir.path(),
            company: "Initech",
            response_url: Some("https://docs.example.test/d/respond"),
            today: "2026-10-08",
            greeting: None,
            expected_checksum: None,
        };
        send_document(
            &conn,
            id,
            &[pat(), sam()],
            &ctx,
            &p,
            &FakeMailer::default(),
            &s,
        )
        .unwrap();
        let token = get_document(&conn, id).unwrap().token;
        let manifests_before = s.manifests.borrow().len();

        let warnings =
            withdraw_with_teardown(&conn, id, "2026-10-09", "Initech", Some(&p), Some(&s)).unwrap();

        assert!(warnings.is_empty(), "{warnings:?}");
        let written: Vec<_> = s.manifests.borrow()[manifests_before..].to_vec();
        assert_eq!(written.len(), 1, "the manifest is closed once");
        assert_eq!(
            (written[0].1.state, written[0].1.version),
            (ManifestState::Closed, 2)
        );
        let all = versions(&conn, id).unwrap();
        assert_eq!(all.len(), 2);
        for v in &all {
            for r in recipients(&conn, v.id).unwrap() {
                let page = p.page(&token, &r.token).unwrap();
                assert!(
                    page.contains("This document has been withdrawn.") && !page.contains("<form"),
                    "v{} {}",
                    v.number,
                    r.name
                );
            }
        }
    }

    #[test]
    fn a_partial_republish_failure_is_a_warning_not_an_error() {
        let (dir, conn) = test_conn();
        let (id, _, s) = sent_document_with_fakes(&conn, dir.path());
        let v = latest_version(&conn, id).unwrap();
        let sam_token = recipients(&conn, v.id)
            .unwrap()
            .into_iter()
            .find(|r| r.role == RecipientRole::Collaborator)
            .unwrap()
            .token;
        let p = FakeDocumentPublisher {
            fail_when_key_contains: Some(sam_token),
            ..Default::default()
        };
        let warnings =
            withdraw_with_teardown(&conn, id, "2026-10-06", "Initech", Some(&p), Some(&s)).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Sam Example"));
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::Withdrawn
        );
    }

    #[test]
    fn withdrawing_a_draft_touches_nothing() {
        let (dir, conn) = test_conn();
        let id = seed_document(
            &conn,
            dir.path(),
            seed_client(&conn, "Cedar Systems"),
            "Website rebuild",
        );
        let (p, s) = (
            FakeDocumentPublisher::default(),
            FakeResponseSource::default(),
        );
        assert!(
            withdraw_with_teardown(&conn, id, "2026-10-06", "Initech", Some(&p), Some(&s))
                .unwrap()
                .is_empty()
        );
        assert!(p.keys().is_empty() && s.manifests.borrow().is_empty());
    }

    #[test]
    fn accepting_republishes_every_page_stamped_and_without_a_form() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        let client_id = get_document(&conn, id).unwrap().client_id;
        conn.execute(
            "UPDATE clients SET name = 'Cedar Holdings' WHERE id = ?1",
            [client_id],
        )
        .unwrap();
        record_manual_accept(&conn, id, "Pat Example", None, "2026-10-06").unwrap();
        assert!(republish_after_change(&conn, id, "Initech", Some(&p), Some(&s)).is_empty());
        let doc = get_document(&conn, id).unwrap();
        assert_eq!(
            s.last_manifest(&doc.token).unwrap().state,
            ManifestState::Closed
        );
        for r in recipients(&conn, latest_version(&conn, id).unwrap().id).unwrap() {
            let page = p.page(&doc.token, &r.token).unwrap();
            assert!(
                page.contains("Accepted by Pat Example, on behalf of Cedar Systems, on 2026-10-06")
                    && !page.contains("Cedar Holdings")
                    && !page.contains("<form"),
                "a rename after the send leaves the page naming the client it was sent for"
            );
        }
    }

    #[test]
    fn countersigning_stamps_both_signatures() {
        let (dir, conn) = test_conn();
        let (id, p, s) = sent_document_with_fakes(&conn, dir.path());
        record_manual_accept(&conn, id, "Pat Example", None, "2026-10-06").unwrap();
        record_countersign(&conn, id, "Sam Example", None, "2026-10-07").unwrap();
        republish_after_change(&conn, id, "Initech", Some(&p), Some(&s));
        let doc = get_document(&conn, id).unwrap();
        let signer = &recipients(&conn, latest_version(&conn, id).unwrap().id).unwrap()[0];
        let page = p.page(&doc.token, &signer.token).unwrap();
        assert!(
            page.contains("Pat Example")
                && page.contains("Sam Example")
                && page.contains("2026-10-07")
        );
    }

    #[test]
    fn a_failed_republish_never_loses_the_signature() {
        let (dir, conn) = test_conn();
        let (id, _, s) = sent_document_with_fakes(&conn, dir.path());
        record_manual_accept(&conn, id, "Pat Example", None, "2026-10-06").unwrap();
        let failing = FakeDocumentPublisher {
            fail_when_key_contains: Some("index.html".into()),
            ..Default::default()
        };
        assert_eq!(
            republish_after_change(&conn, id, "Initech", Some(&failing), Some(&s)).len(),
            2
        );
        assert_eq!(
            get_document(&conn, id).unwrap().status,
            DocumentStatus::Accepted
        );
        assert_eq!(
            signatures(&conn, latest_version(&conn, id).unwrap().id)
                .unwrap()
                .len(),
            1
        );
    }
}
