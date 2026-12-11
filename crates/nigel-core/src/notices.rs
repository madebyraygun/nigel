//! Emails to the operator about what happened in the books: a client's
//! acceptance of a document, and every recorded payment.
//!
//! The write that records an event queues its notice in the same transaction
//! ([`enqueue`]), and every surface that records one calls [`deliver_pending`]
//! afterwards. So a notice exists exactly when its event was newly recorded, a
//! failed send leaves the event standing and the row pending for the next run,
//! and nothing recorded before the queue existed is ever announced.
//!
//! Like `src/invoicing/`, nothing here reads settings except
//! [`deliver_configured`], the entry point every surface calls: the recipient,
//! the mailer and the web address arrive as parameters.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::documents::model::DocumentStatus;
use crate::documents::status::document_status;
use crate::error::Result;
use crate::invoicing::document::money;
use crate::invoicing::gateway::{Mailer, OutgoingMail};
use crate::invoicing::invoices::is_settled;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// `source_id` is a `document_signatures` row with role `client`.
    DocumentAccepted,
    /// `source_id` is an `invoice_payments` row.
    InvoicePayment,
}

impl NoticeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NoticeKind::DocumentAccepted => "document_accepted",
            NoticeKind::InvoicePayment => "invoice_payment",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "document_accepted" => Some(NoticeKind::DocumentAccepted),
            "invoice_payment" => Some(NoticeKind::InvoicePayment),
            _ => None,
        }
    }
}

/// Queue the notice for an event the caller has just written, inside the
/// caller's transaction. A second call for the same event adds nothing.
pub(crate) fn enqueue(conn: &Connection, kind: NoticeKind, source_id: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO operator_notices (kind, source_id) VALUES (?1, ?2)",
        params![kind.as_str(), source_id],
    )?;
    Ok(())
}

/// Mark every pending notice that no run is sending as decided without sending
/// it. What a run does when no recipient is set, so switching notices on later
/// does not release a backlog, and what the demo does with the events it seeds.
/// A row another run has claimed is left to that run.
pub fn discharge_pending(conn: &Connection) -> Result<u32> {
    let n = conn.execute(
        "UPDATE operator_notices SET outcome = 'skipped', decided_at = datetime('now'),
                claimed_at = NULL
          WHERE outcome IS NULL
            AND (claimed_at IS NULL OR claimed_at <= datetime('now', ?1))",
        [STALE_CLAIM],
    )?;
    Ok(n as u32)
}

/// How many notices one HTTP request sends. The request holds the database
/// gate while it sends, so after a mail outage it takes a few and leaves the
/// rest to the timer rather than waiting out one timeout per notice.
pub const SENDS_PER_REQUEST: usize = 3;

/// Deliver the pending notices with the settings in effect. When settings.json
/// cannot be read, nothing is discharged: every notice stays pending and is
/// reported with the reason, since a missing recipient there is not the
/// operator's choice.
pub fn deliver_configured(conn: &Connection, max_sends: Option<usize>) -> Result<NoticeReport> {
    use crate::settings::{invoicing_config_from, notice_config_from, try_load_settings};
    match try_load_settings() {
        Ok(s) => crate::invoicing::wiring::deliver_notices(
            conn,
            &notice_config_from(&s),
            &invoicing_config_from(&s),
            max_sends,
        ),
        Err(e) => deliver_pending(
            conn,
            &Outlet::<crate::invoicing::mailgun::MailgunClient>::Unavailable(e.to_string()),
            None,
            max_sends,
        ),
    }
}

/// Where a run's notices go.
pub enum Outlet<'a, M: Mailer> {
    /// No recipient is set: pending notices are discharged unsent.
    Off,
    /// Nothing can send them: settings.json is unreadable, or a recipient is
    /// set and the mailer is not. Every pending notice is a failure carrying
    /// this reason and stays pending.
    Unavailable(String),
    Mail {
        to: &'a str,
        mailer: &'a M,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticeFailure {
    pub kind: NoticeKind,
    /// The document or invoice number the notice is about, when it could be
    /// read.
    pub about: Option<String>,
    pub message: String,
    /// The notice is still queued and the next run tries it again. `false`
    /// when another run settled it while this one was failing to send it.
    pub will_retry: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticeReport {
    pub sent: u32,
    pub skipped: u32,
    pub failures: Vec<NoticeFailure>,
}

impl NoticeReport {
    /// One sentence per failure, the way a run prints its other per-item ones.
    pub fn failure_lines(&self) -> Vec<String> {
        self.failures
            .iter()
            .map(|f| {
                let what = match &f.about {
                    Some(about) => format!("operator notice for {about}"),
                    None => "operator notice".to_string(),
                };
                let then = if f.will_retry {
                    "will retry"
                } else {
                    "another run has since settled it"
                };
                format!("{what} not sent, {then}: {}", f.message)
            })
            .collect()
    }
}

/// What became of an alert: an email to the operator sent at once rather than
/// queued, about client emails a run could not send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertOutcome {
    /// Sent to this address.
    Sent(String),
    /// No `notify_email` is set, so there was nobody to tell.
    NoRecipient,
    /// It could not be sent, and why.
    Failed(String),
    /// One about this email already went out on this day.
    AlreadySent,
}

impl AlertOutcome {
    /// The `notice:` sentence a run prints for it.
    pub fn line(&self) -> String {
        match self {
            AlertOutcome::Sent(to) => format!("emailed {to} about it"),
            AlertOutcome::NoRecipient => {
                "set notify_email to be emailed about this when a scheduled run hits it".into()
            }
            AlertOutcome::Failed(why) => format!("could not email you about it: {why}"),
            AlertOutcome::AlreadySent => {
                "you were already emailed about it today, so not again".into()
            }
        }
    }
}

/// The `metadata` key holding the day the last alert about `kind` was sent.
fn alert_sent_key(kind: crate::invoicing::email_templates::EmailKind) -> String {
    format!("operator_alert_sent.{}", kind.key())
}

/// Send `alert` through `outlet`, at most once a day for its email: a run
/// on `today` after one has already been emailed sends nothing. Only a send
/// that went out is remembered, so a failed one is tried again on the next
/// run. Never fails the run that calls it.
pub fn send_alert<M: Mailer>(
    conn: &Connection,
    outlet: &Outlet<'_, M>,
    alert: &crate::invoicing::email_templates::OperatorAlert,
    today: &str,
) -> AlertOutcome {
    let key = alert_sent_key(alert.kind);
    if crate::db::get_metadata(conn, &key).as_deref() == Some(today) {
        return AlertOutcome::AlreadySent;
    }
    let outcome = match outlet {
        Outlet::Off => AlertOutcome::NoRecipient,
        Outlet::Unavailable(why) => AlertOutcome::Failed(why.clone()),
        Outlet::Mail { to, mailer } => match mailer.send(&OutgoingMail {
            to,
            cc: &[],
            subject: &one_line(&alert.subject),
            text: &alert.text,
            attachments: &[],
        }) {
            Ok(()) => AlertOutcome::Sent((*to).to_string()),
            Err(e) => AlertOutcome::Failed(e.to_string()),
        },
    };
    if let AlertOutcome::Sent(to) = &outcome {
        if let Err(e) = crate::db::set_metadata(conn, &key, today) {
            return AlertOutcome::Failed(format!(
                "sent to {to}, but could not record it, so the next run may send it again: {e}"
            ));
        }
    }
    outcome
}

/// [`send_alert`] with the settings in effect, the way [`deliver_configured`]
/// reads them.
pub fn alert_configured(
    conn: &Connection,
    alert: &crate::invoicing::email_templates::OperatorAlert,
    today: &str,
) -> AlertOutcome {
    use crate::settings::{invoicing_config_from, notice_config_from, try_load_settings};
    match try_load_settings() {
        Ok(s) => crate::invoicing::wiring::alert_operator(
            conn,
            &notice_config_from(&s),
            &invoicing_config_from(&s),
            alert,
            today,
        ),
        Err(e) => AlertOutcome::Failed(e.to_string()),
    }
}

/// A claim older than this belongs to a run that died mid-send and may be
/// taken over.
const STALE_CLAIM: &str = "-10 minutes";

/// Send the pending notices, oldest first, at most `max_sends` of them when a
/// limit is given; the rest wait for the next run.
///
/// Each row is claimed before it is sent, so two runs at the same moment (the
/// timer and the web server, say) cannot both send it. A sent row is marked
/// `sent`; a failed one is released with its error and retried on the next
/// run. A notice whose event has since been deleted is skipped. One row that
/// cannot be claimed or rendered is reported and the run goes on to the next.
pub fn deliver_pending<M: Mailer>(
    conn: &Connection,
    outlet: &Outlet<'_, M>,
    web_url: Option<&str>,
    max_sends: Option<usize>,
) -> Result<NoticeReport> {
    let mut report = NoticeReport::default();
    let (to, mailer) = match outlet {
        Outlet::Off => {
            report.skipped = discharge_pending(conn)?;
            return Ok(report);
        }
        Outlet::Unavailable(why) => {
            for (_, kind, source_id) in pending(conn)? {
                report.failures.push(NoticeFailure {
                    kind,
                    about: render(conn, kind, source_id, web_url)
                        .ok()
                        .flatten()
                        .map(|n| n.about),
                    message: why.clone(),
                    will_retry: true,
                });
            }
            return Ok(report);
        }
        Outlet::Mail { to, mailer } => (*to, *mailer),
    };

    let mut attempts = 0;
    for (id, kind, source_id) in pending(conn)? {
        if max_sends.is_some_and(|max| attempts >= max) {
            break;
        }
        match claim(conn, id) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                report.failures.push(NoticeFailure {
                    kind,
                    about: None,
                    message: e.to_string(),
                    will_retry: true,
                });
                continue;
            }
        }
        let notice = match render(conn, kind, source_id, web_url) {
            Ok(Some(notice)) => notice,
            Ok(None) => {
                conn.execute(
                    "UPDATE operator_notices SET outcome = 'skipped', decided_at = datetime('now')
                      WHERE id = ?1",
                    [id],
                )?;
                report.skipped += 1;
                continue;
            }
            Err(e) => {
                report
                    .failures
                    .push(release(conn, id, kind, None, e.to_string())?);
                continue;
            }
        };
        attempts += 1;
        let sent = mailer.send(&OutgoingMail {
            to,
            cc: &[],
            subject: &notice.subject,
            text: &notice.text,
            attachments: &[],
        });
        match sent {
            Ok(()) => {
                conn.execute(
                    "UPDATE operator_notices SET outcome = 'sent', decided_at = datetime('now'),
                            attempts = attempts + 1, last_error = NULL
                      WHERE id = ?1",
                    [id],
                )?;
                report.sent += 1;
            }
            Err(e) => {
                report
                    .failures
                    .push(release(conn, id, kind, Some(notice.about), e.to_string())?);
            }
        }
    }
    Ok(report)
}

/// Give a claimed row back with the error that stopped it, for the next run to
/// retry, unless another run has decided it in the meantime.
fn release(
    conn: &Connection,
    id: i64,
    kind: NoticeKind,
    about: Option<String>,
    message: String,
) -> Result<NoticeFailure> {
    let n = conn.execute(
        "UPDATE operator_notices SET claimed_at = NULL, attempts = attempts + 1,
                last_error = ?2
          WHERE id = ?1 AND outcome IS NULL",
        params![id, message],
    )?;
    Ok(NoticeFailure {
        kind,
        about,
        message,
        will_retry: n == 1,
    })
}

fn pending(conn: &Connection) -> Result<Vec<(i64, NoticeKind, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, source_id FROM operator_notices WHERE outcome IS NULL ORDER BY id",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get(2)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, kind, source)| NoticeKind::parse(&kind).map(|k| (id, k, source)))
        .collect())
}

fn claim(conn: &Connection, id: i64) -> Result<bool> {
    let n = conn.execute(
        "UPDATE operator_notices SET claimed_at = datetime('now')
          WHERE id = ?1 AND outcome IS NULL
            AND (claimed_at IS NULL OR claimed_at <= datetime('now', ?2))",
        params![id, STALE_CLAIM],
    )?;
    Ok(n == 1)
}

/// One rendered notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// "document #12" or "invoice #1249", for a report line.
    pub about: String,
    pub subject: String,
    pub text: String,
}

/// The email for one queued event, or `None` when the event is gone.
pub fn render(
    conn: &Connection,
    kind: NoticeKind,
    source_id: i64,
    web_url: Option<&str>,
) -> Result<Option<Notice>> {
    let web_url = web_url
        .map(|u| u.trim().trim_end_matches('/'))
        .filter(|u| !u.is_empty());
    match kind {
        NoticeKind::DocumentAccepted => render_acceptance(conn, source_id, web_url),
        NoticeKind::InvoicePayment => render_payment(conn, source_id, web_url),
    }
}

/// A subject is one line: anything a name or title carried that could break
/// it becomes a space.
fn one_line(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if crate::invoicing::mailgun::is_forbidden_header_char(c) {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// The day part of a stored moment, which is either a date or an RFC 3339
/// timestamp.
fn day(moment: &str) -> &str {
    moment.get(..10).unwrap_or(moment)
}

fn render_acceptance(
    conn: &Connection,
    signature_id: i64,
    web_url: Option<&str>,
) -> Result<Option<Notice>> {
    type Row = (
        i64,
        String,
        String,
        i64,
        String,
        Option<String>,
        String,
        String,
    );
    let row: Option<Row> = conn
        .query_row(
            "SELECT d.id, d.title, COALESCE(v.client_name, c.name), v.number,
                    s.name, s.title, s.signed_at, s.method
               FROM document_signatures s
               JOIN document_versions v ON v.id = s.version_id
               JOIN documents d ON d.id = v.document_id
               JOIN clients c ON c.id = d.client_id
              WHERE s.id = ?1",
            [signature_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((id, title, client, version, signer, signer_title, signed_at, method)) = row else {
        return Ok(None);
    };
    let status = document_status(conn, id)?;

    let signer = match signer_title.as_deref() {
        Some(t) => format!("{signer}, {t}"),
        None => signer,
    };
    let how = if method == "online" {
        "on the response page"
    } else {
        "recorded by hand"
    };
    let mut text = format!(
        "{client} accepted document #{id}, \"{title}\" (version {version}).\n\n\
         Accepted by {signer} on {date}, {how}.\n\n",
        date = day(&signed_at),
    );
    if status == DocumentStatus::Accepted {
        text.push_str(&format!(
            "It is waiting for your countersignature. To countersign it:\n\n  \
             nigel document countersign {id} --name \"<your name>\"\n"
        ));
        if let Some(url) = web_url {
            text.push_str(&format!(
                "\nor open it in Nigel and choose Countersign:\n\n  {url}/#/documents?id={id}\n"
            ));
        }
    } else {
        text.push_str(&format!(
            "It has moved on since: the document is now {}.\n",
            status.as_str()
        ));
    }
    let subject = if status == DocumentStatus::Accepted {
        format!("Accepted: {title} (document #{id}) — awaiting your countersignature")
    } else {
        format!("Accepted: {title} (document #{id})")
    };
    Ok(Some(Notice {
        about: format!("document #{id}"),
        subject: one_line(&subject),
        text,
    }))
}

fn render_payment(
    conn: &Connection,
    payment_id: i64,
    web_url: Option<&str>,
) -> Result<Option<Notice>> {
    type Row = (f64, String, String, i64, f64, String, String, f64);
    let row: Option<Row> = conn
        .query_row(
            "SELECT p.amount, p.paid_date, p.method, i.number, i.total, i.currency, c.name,
                    (SELECT COALESCE(SUM(q.amount), 0) FROM invoice_payments q
                      WHERE q.invoice_id = p.invoice_id AND q.id <= p.id)
               FROM invoice_payments p
               JOIN invoices i ON i.id = p.invoice_id
               JOIN clients c ON c.id = i.client_id
              WHERE p.id = ?1",
            [payment_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((amount, paid_date, method, number, total, currency, client, paid_to_date)) = row
    else {
        return Ok(None);
    };
    let settled = is_settled(total, paid_to_date);
    let standing = if settled {
        format!("Invoice #{number} is now paid in full.")
    } else {
        format!(
            "Invoice #{number} still has a balance of {} of {}.",
            money(total - paid_to_date, &currency),
            money(total, &currency)
        )
    };
    let mut text = format!(
        "A payment of {amount} from {client} was recorded against invoice #{number}, \
         paid {paid_date} by {method}.\n\n{standing}\n\n\
         See it with:\n\n  nigel invoice show {number}\n",
        amount = money(amount, &currency),
    );
    if let Some(url) = web_url {
        text.push_str(&format!("\nor in Nigel:\n\n  {url}/#/invoices/{number}\n"));
    }
    let subject = if settled {
        format!("Paid in full: invoice #{number} from {client}")
    } else {
        format!(
            "Payment received: invoice #{number} from {client}, {} still owing",
            money(total - paid_to_date, &currency)
        )
    };
    Ok(Some(Notice {
        about: format!("invoice #{number}"),
        subject: one_line(&subject),
        text,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::record::{
        record_countersign, record_manual_accept, record_manual_change_request,
    };
    use crate::documents::store::{get_document, latest_version, recipients};
    use crate::documents::sync::sync_documents;
    use crate::documents::testing::{
        accept_online, sent_document_with_fakes, test_conn, FakeMailer,
    };
    use crate::documents::wire::{DocumentResponse, ResponseAction};
    use crate::invoicing::clients::add_client;
    use crate::invoicing::gateway::{PaidSession, PaymentGateway, PaymentLink};
    use crate::invoicing::invoices::{
        create_invoice, mark_published, paid_amount, record_payment, refresh_status,
        set_payment_link, NewLineItem,
    };
    use crate::invoicing::sync::sync_invoice;
    use crate::models::{Client, Invoice};

    const TO: &str = "owner@example.test";

    fn mail<'a>(mailer: &'a FakeMailer) -> Outlet<'a, FakeMailer> {
        Outlet::Mail { to: TO, mailer }
    }

    fn deliver(conn: &Connection, mailer: &FakeMailer) -> NoticeReport {
        deliver_pending(conn, &mail(mailer), None, None).unwrap()
    }

    fn pending_count(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM operator_notices WHERE outcome IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// A published invoice for 1,200.00 to Juniper Labs, due a month out.
    fn open_invoice(conn: &Connection) -> (i64, i64) {
        let client = add_client(conn, "Juniper Labs", Some("ap@juniper.test"), None, None).unwrap();
        let items = [NewLineItem {
            description: "Design sprint".into(),
            quantity: 1.0,
            unit_amount: 1_200.0,
        }];
        let id = create_invoice(
            conn,
            client,
            "2026-11-02",
            Some("2026-12-02"),
            "USD",
            &items,
            None,
            None,
        )
        .unwrap();
        mark_published(conn, id, "2026-11-02").unwrap();
        refresh_status(conn, id, "2026-11-02").unwrap();
        let number = crate::invoicing::invoices::get_invoice(conn, id)
            .unwrap()
            .number;
        (id, number)
    }

    struct Gw(Vec<PaidSession>);
    impl PaymentGateway for Gw {
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            unreachable!()
        }
        fn create_payment_link(&self, _i: &Invoice, _c: &Client) -> Result<PaymentLink> {
            unreachable!()
        }
        fn paid_sessions(&self, _id: &str) -> Result<Vec<PaidSession>> {
            Ok(self.0.clone())
        }
    }

    fn accept_response(conn: &Connection, id: i64) -> (String, DocumentResponse) {
        let doc = get_document(conn, id).unwrap();
        let version = latest_version(conn, id).unwrap();
        let signer = recipients(conn, version.id).unwrap()[0].clone();
        (
            doc.token,
            DocumentResponse {
                action: ResponseAction::Accept,
                version: version.number,
                checksum: version.checksum.clone(),
                recipient_token: signer.token.clone(),
                typed_name: Some("Pat Example".into()),
                title: Some("Director".into()),
                consent: Some(true),
                note: None,
                received_at: "2026-11-05T15:30:00Z".into(),
                ip: Some("203.0.113.7".into()),
                user_agent: Some("UA".into()),
            },
        )
    }

    #[test]
    fn a_synced_acceptance_sends_one_notice_and_a_resync_sends_none() {
        let (dir, conn) = test_conn();
        let (id, p, src) = sent_document_with_fakes(&conn, dir.path());
        let (token, response) = accept_response(&conn, id);
        let signer_token = response.recipient_token.clone();
        src.put_response(&token, 1, &signer_token, response);

        sync_documents(&conn, "Initech", &src, Some(&p), None).unwrap();
        let mailer = FakeMailer::default();
        let report = deliver(&conn, &mailer);
        assert_eq!(report.sent, 1);
        let sent = mailer.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].to, TO);
        assert!(sent[0].subject.contains(&format!("document #{id}")));
        assert!(sent[0].text.contains("Website rebuild"));
        assert!(sent[0].text.contains("Pat Example, Director"));
        assert!(sent[0].text.contains("2026-11-05"));
        assert!(sent[0].text.contains("waiting for your countersignature"));
        assert!(sent[0]
            .text
            .contains(&format!("nigel document countersign {id}")));
        drop(sent);

        sync_documents(&conn, "Initech", &src, Some(&p), None).unwrap();
        let again = deliver(&conn, &mailer);
        assert_eq!(again.sent, 0);
        assert_eq!(mailer.sent.borrow().len(), 1);
    }

    #[test]
    fn a_manual_acceptance_sends_one_notice_and_other_responses_send_none() {
        let (dir, conn) = test_conn();
        let (changes, _, _) = sent_document_with_fakes(&conn, dir.path());
        record_manual_change_request(&conn, changes, "Pat Example", "Fix the dates", "2026-11-05")
            .unwrap();
        let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
        record_manual_accept(&conn, id, "Pat Example", None, "2026-11-05").unwrap();

        let mailer = FakeMailer::default();
        assert_eq!(deliver(&conn, &mailer).sent, 1);
        assert!(mailer.sent.borrow()[0].text.contains("recorded by hand"));

        record_countersign(&conn, id, "Sam Example", None, "2026-11-06").unwrap();
        assert_eq!(deliver(&conn, &mailer).sent, 0);
        assert_eq!(mailer.sent.borrow().len(), 1);
    }

    #[test]
    fn an_acceptance_countersigned_before_its_notice_went_says_so() {
        let (dir, conn) = test_conn();
        let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
        accept_online(&conn, id, "Pat Example", "UA");
        record_countersign(&conn, id, "Sam Example", None, "2026-11-06").unwrap();

        let mailer = FakeMailer::default();
        deliver(&conn, &mailer);
        let text = &mailer.sent.borrow()[0].text;
        assert!(text.contains("now executed"), "{text}");
        assert!(!text.contains("countersign {id}"));
        let subject = &mailer.sent.borrow()[0].subject;
        assert!(!subject.contains("countersignature"), "{subject}");
    }

    #[test]
    fn the_acceptance_notice_links_the_web_page_when_a_public_url_is_set() {
        let (dir, conn) = test_conn();
        let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
        accept_online(&conn, id, "Pat Example", "UA");
        let mailer = FakeMailer::default();
        deliver_pending(
            &conn,
            &mail(&mailer),
            Some("https://books.example.test/"),
            None,
        )
        .unwrap();
        assert!(mailer.sent.borrow()[0]
            .text
            .contains(&format!("https://books.example.test/#/documents?id={id}")));
    }

    #[test]
    fn each_payment_by_hand_sends_one_notice_naming_the_balance_or_paid_in_full() {
        let (_d, conn) = test_conn();
        let (id, number) = open_invoice(&conn);
        let mailer = FakeMailer::default();

        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        assert_eq!(deliver(&conn, &mailer).sent, 1);
        {
            let sent = mailer.sent.borrow();
            assert!(sent[0].subject.contains(&format!("invoice #{number}")));
            assert!(sent[0].subject.contains("Juniper Labs"));
            assert!(sent[0].text.contains("A payment of $400.00"));
            assert!(sent[0].text.contains("2026-11-10"));
            assert!(sent[0].text.contains("balance of $800.00 of $1,200.00"));
        }

        record_payment(
            &conn,
            id,
            800.0,
            "2026-11-20",
            "direct_deposit",
            None,
            "2026-11-20",
        )
        .unwrap();
        assert_eq!(deliver(&conn, &mailer).sent, 1);
        let sent = mailer.sent.borrow();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].subject.starts_with("Paid in full"));
        assert!(sent[1].text.contains("now paid in full"));
    }

    /// A notice goes to the operator, not a client, so the client-email
    /// sign-off never closes one.
    #[test]
    fn a_notice_carries_no_email_sign_off() {
        let (_d, conn) = test_conn();
        crate::db::set_metadata(&conn, "company_name", "Initech").unwrap();
        crate::db::set_metadata(
            &conn,
            crate::invoicing::greeting::SIGN_OFF_KEY,
            "Thanks,\n${companyName}",
        )
        .unwrap();
        let (id, _) = open_invoice(&conn);
        let mailer = FakeMailer::default();
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        assert_eq!(deliver(&conn, &mailer).sent, 1);
        let sent = mailer.sent.borrow();
        assert!(!sent[0].text.contains("Thanks,"), "{}", sent[0].text);
    }

    #[test]
    fn a_stripe_session_sends_one_notice_and_seeing_it_again_sends_none() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        set_payment_link(&conn, id, "pl_1", "https://pay.example.test/x").unwrap();
        let gw = Gw(vec![PaidSession {
            session_id: "cs_1".into(),
            amount: 1_200.0,
            paid_at: None,
        }]);
        let mailer = FakeMailer::default();

        assert_eq!(sync_invoice(&conn, id, "2026-11-12", &gw).unwrap(), 1);
        assert_eq!(deliver(&conn, &mailer).sent, 1);
        assert!(mailer.sent.borrow()[0].text.contains("by stripe"));

        assert_eq!(sync_invoice(&conn, id, "2026-11-13", &gw).unwrap(), 0);
        assert_eq!(deliver(&conn, &mailer).sent, 0);
        assert_eq!(mailer.sent.borrow().len(), 1);
    }

    #[test]
    fn a_failed_send_leaves_the_payment_recorded_and_is_retried_on_the_next_run() {
        let (_d, conn) = test_conn();
        let (id, number) = open_invoice(&conn);
        record_payment(&conn, id, 1_200.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();

        let down = FakeMailer {
            fail_on_call: Some(0),
            ..FakeMailer::default()
        };
        let report = deliver(&conn, &down);
        assert_eq!(report.sent, 0);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(
            report.failures[0].about.as_deref(),
            Some(format!("invoice #{number}").as_str())
        );
        assert!(report.failure_lines()[0].contains("will retry"));
        assert_eq!(paid_amount(&conn, id).unwrap(), 1_200.0);
        assert_eq!(pending_count(&conn), 1);

        let up = FakeMailer::default();
        assert_eq!(deliver(&conn, &up).sent, 1);
        assert_eq!(deliver(&conn, &up).sent, 0);
        assert_eq!(up.sent.borrow().len(), 1);
        let attempts: i64 = conn
            .query_row("SELECT attempts FROM operator_notices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(attempts, 2);
    }

    #[test]
    fn a_failed_acceptance_notice_is_retried_and_the_acceptance_stands() {
        let (dir, conn) = test_conn();
        let (id, _, _) = sent_document_with_fakes(&conn, dir.path());
        accept_online(&conn, id, "Pat Example", "UA");
        let down = FakeMailer {
            fail_on_call: Some(0),
            ..FakeMailer::default()
        };
        assert_eq!(deliver(&conn, &down).failures.len(), 1);
        assert_eq!(
            crate::documents::status::document_status(&conn, id).unwrap(),
            DocumentStatus::Accepted
        );
        let up = FakeMailer::default();
        assert_eq!(deliver(&conn, &up).sent, 1);
    }

    #[test]
    fn events_recorded_before_the_upgrade_send_nothing() {
        let (dir, conn) = test_conn();
        let (doc, _, _) = sent_document_with_fakes(&conn, dir.path());
        accept_online(&conn, doc, "Pat Example", "UA");
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();

        // The books as the previous version left them: the events, no queue.
        conn.execute_batch("DROP TABLE operator_notices").unwrap();
        crate::db::set_metadata(&conn, "schema_version", "25").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();

        let mailer = FakeMailer::default();
        let report = deliver(&conn, &mailer);
        assert_eq!((report.sent, report.skipped), (0, 0));
        assert!(mailer.sent.borrow().is_empty());

        record_payment(&conn, id, 800.0, "2026-11-20", "ach", None, "2026-11-20").unwrap();
        assert_eq!(deliver(&conn, &mailer).sent, 1, "new events still notify");
    }

    #[test]
    fn with_no_recipient_nothing_is_sent_and_switching_on_later_releases_no_backlog() {
        let (dir, conn) = test_conn();
        let (doc, _, _) = sent_document_with_fakes(&conn, dir.path());
        accept_online(&conn, doc, "Pat Example", "UA");
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();

        let report = deliver_pending(&conn, &Outlet::<FakeMailer>::Off, None, None).unwrap();
        assert_eq!((report.sent, report.skipped), (0, 2));
        assert_eq!(pending_count(&conn), 0);

        let mailer = FakeMailer::default();
        assert_eq!(deliver(&conn, &mailer).sent, 0);
        assert!(mailer.sent.borrow().is_empty());
    }

    #[test]
    fn an_unconfigured_mailer_reports_each_notice_and_keeps_it_queued() {
        let (_d, conn) = test_conn();
        let (id, number) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        let report = deliver_pending(
            &conn,
            &Outlet::<FakeMailer>::Unavailable("missing invoicing config: mailgun_api_key".into()),
            None,
            None,
        )
        .unwrap();
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].about, Some(format!("invoice #{number}")));
        assert_eq!(pending_count(&conn), 1);
    }

    #[test]
    fn a_notice_claimed_by_another_run_is_not_sent_twice() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        conn.execute(
            "UPDATE operator_notices SET claimed_at = datetime('now')",
            [],
        )
        .unwrap();
        let mailer = FakeMailer::default();
        assert_eq!(deliver(&conn, &mailer).sent, 0);

        conn.execute(
            "UPDATE operator_notices SET claimed_at = datetime('now', '-1 hour')",
            [],
        )
        .unwrap();
        assert_eq!(
            deliver(&conn, &mailer).sent,
            1,
            "a stale claim is taken over"
        );
    }

    #[test]
    fn a_notice_whose_payment_was_deleted_is_skipped() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        conn.execute("DELETE FROM invoice_payments", []).unwrap();
        let mailer = FakeMailer::default();
        let report = deliver(&conn, &mailer);
        assert_eq!((report.sent, report.skipped), (0, 1));
        assert_eq!(pending_count(&conn), 0);
    }

    #[test]
    fn the_wiring_with_no_recipient_discharges_without_any_mail_config() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        let report = crate::invoicing::wiring::deliver_notices(
            &conn,
            &crate::settings::NoticeConfig::default(),
            &crate::settings::InvoicingConfig::default(),
            None,
        )
        .unwrap();
        assert_eq!((report.sent, report.skipped), (0, 1));
    }

    #[test]
    fn the_wiring_with_a_recipient_and_no_mailgun_names_the_missing_key() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        let notice = crate::settings::NoticeConfig {
            recipient: Some(TO.into()),
            web_url: None,
        };
        let report = crate::invoicing::wiring::deliver_notices(
            &conn,
            &notice,
            &crate::settings::InvoicingConfig::default(),
            None,
        )
        .unwrap();
        assert_eq!(report.failures.len(), 1);
        assert!(report.failures[0].message.contains("mailgun_api_key"));
        assert_eq!(pending_count(&conn), 1);

        let bad = crate::settings::NoticeConfig {
            recipient: Some("owner\r\nBcc: x@example.test".into()),
            web_url: None,
        };
        let report = crate::invoicing::wiring::deliver_notices(
            &conn,
            &bad,
            &crate::settings::InvoicingConfig::default(),
            None,
        )
        .unwrap();
        assert!(report.failures[0].message.contains("notify_email"));
    }

    #[test]
    fn an_unreadable_settings_file_holds_every_notice_and_says_why() {
        let _config = crate::settings::TempConfigDir::new();
        let (_d, conn) = test_conn();
        let (id, number) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        let path = crate::settings::config_dir().join("settings.json");
        let broken = format!("{{\"notify_email\": \"{TO}\",}}");
        std::fs::write(&path, &broken).unwrap();

        for _ in 0..2 {
            let report = deliver_configured(&conn, None).unwrap();
            assert_eq!((report.sent, report.skipped), (0, 0));
            assert_eq!(report.failures.len(), 1);
            assert_eq!(report.failures[0].about, Some(format!("invoice #{number}")));
            let line = &report.failure_lines()[0];
            assert!(line.contains("settings.json"), "{line}");
            assert!(line.contains("will retry"), "{line}");
            assert_eq!(pending_count(&conn), 1);
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }

    #[test]
    fn a_discharge_leaves_a_freshly_claimed_row_to_the_run_sending_it() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        conn.execute(
            "UPDATE operator_notices SET claimed_at = datetime('now')",
            [],
        )
        .unwrap();
        assert_eq!(discharge_pending(&conn).unwrap(), 0);
        let (outcome, claimed): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT outcome, claimed_at FROM operator_notices",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(outcome, None);
        assert!(claimed.is_some(), "the claim is left in place");

        conn.execute(
            "UPDATE operator_notices SET claimed_at = datetime('now', '-1 hour')",
            [],
        )
        .unwrap();
        assert_eq!(discharge_pending(&conn).unwrap(), 1, "a stale claim is not");
    }

    /// A mailer that fails, and while it does another run settles the notice.
    struct SettledElsewhere<'a>(&'a Connection);

    impl Mailer for SettledElsewhere<'_> {
        fn send(&self, _mail: &OutgoingMail<'_>) -> Result<()> {
            self.0
                .execute(
                    "UPDATE operator_notices SET outcome = 'sent', claimed_at = NULL",
                    [],
                )
                .unwrap();
            Err(crate::error::NigelError::Other("mailgun 500: boom".into()))
        }
    }

    #[test]
    fn a_failed_send_on_a_notice_settled_elsewhere_does_not_promise_a_retry() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        let mailer = SettledElsewhere(&conn);
        let report = deliver_pending(
            &conn,
            &Outlet::Mail {
                to: TO,
                mailer: &mailer,
            },
            None,
            None,
        )
        .unwrap();
        assert_eq!(report.failures.len(), 1);
        assert!(!report.failures[0].will_retry);
        let line = &report.failure_lines()[0];
        assert!(!line.contains("will retry"), "{line}");
        let outcome: String = conn
            .query_row("SELECT outcome FROM operator_notices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(outcome, "sent");
    }

    #[test]
    fn a_notice_that_cannot_be_rendered_is_reported_and_the_run_goes_on() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        record_payment(&conn, id, 400.0, "2026-11-10", "ach", None, "2026-11-10").unwrap();
        record_payment(&conn, id, 400.0, "2026-11-12", "ach", None, "2026-11-12").unwrap();
        conn.execute(
            "UPDATE invoice_payments SET paid_date = X'00'
              WHERE id = (SELECT MIN(id) FROM invoice_payments)",
            [],
        )
        .unwrap();

        let mailer = FakeMailer::default();
        let report = deliver(&conn, &mailer);
        assert_eq!(report.sent, 1, "the next notice still goes");
        assert_eq!(report.failures.len(), 1);
        assert!(report.failures[0].will_retry);
        let (claimed, error): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT claimed_at, last_error FROM operator_notices WHERE outcome IS NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(claimed, None, "the claim is released");
        assert!(error.is_some());
    }

    #[test]
    fn a_limited_run_sends_that_many_and_leaves_the_rest_queued() {
        let (_d, conn) = test_conn();
        let (id, _) = open_invoice(&conn);
        for day in ["2026-11-10", "2026-11-11", "2026-11-12"] {
            record_payment(&conn, id, 100.0, day, "ach", None, day).unwrap();
        }
        let mailer = FakeMailer::default();
        let report = deliver_pending(&conn, &mail(&mailer), None, Some(2)).unwrap();
        assert_eq!(report.sent, 2);
        assert_eq!(pending_count(&conn), 1);
        assert_eq!(deliver(&conn, &mailer).sent, 1);
    }

    #[test]
    fn the_demo_queues_nothing() {
        let (_d, conn) = test_conn();
        crate::demo::seed_demo(&conn).unwrap();
        assert_eq!(pending_count(&conn), 0);
    }

    #[test]
    fn a_subject_never_carries_a_line_break() {
        assert_eq!(one_line("Website\r\nrebuild"), "Website  rebuild");
    }
}
