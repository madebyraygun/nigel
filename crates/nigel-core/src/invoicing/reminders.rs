//! Payment reminders: which offsets of an invoice's cadence are discharged, and
//! the run that discharges the ones now due.
//!
//! The shape is the one recurring schedules set: no daemon, a run that does
//! whatever is due, idempotent on a natural key. Here the key is
//! `UNIQUE (invoice_id, offset_days)` on `invoice_reminders` — a row means the
//! offset is **discharged**, by an email (`sent`) or by a later one standing in
//! for it (`superseded`).
//!
//! A reminder states nothing new: it quotes a balance the database already
//! holds and points at a page the client was already sent. So a run sends
//! unattended, with no draft and no review step, and reads nothing but the
//! invoice, its payments and its client's addresses.

use chrono::{Duration, NaiveDate};
use rusqlite::Connection;
use serde::Serialize;

use crate::error::{NigelError, Result};
use crate::invoicing::clients::get_client;
use crate::invoicing::document::MoneySummary;
use crate::invoicing::gateway::{Mailer, OutgoingMail};
use crate::invoicing::invoices::{
    get_invoice, paid_amount, parse_date, validate_date, OPEN_STATUSES,
};
use crate::invoicing::r2::public_url;
use crate::invoicing::render_text::render_reminder_text;
use crate::invoicing::send::require_recipients;
use crate::models::Invoice;

/// The cadence a fresh installation adopts once reminders are switched on:
/// days relative to the due date, negative before it.
pub const DEFAULT_OFFSETS: [i64; 5] = [-3, 1, 7, 14, 30];

/// The global switch and the cadence, as the front end resolved them.
///
/// Injected rather than read: nothing under `invoicing/` reads settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderPolicy {
    pub enabled: bool,
    offsets: Vec<i64>,
}

impl ReminderPolicy {
    /// `offsets` in any order, with repeats; the policy holds them ascending
    /// and distinct.
    pub fn new(enabled: bool, offsets: &[i64]) -> Self {
        let mut offsets = offsets.to_vec();
        offsets.sort_unstable();
        offsets.dedup();
        Self { enabled, offsets }
    }

    pub fn offsets(&self) -> &[i64] {
        &self.offsets
    }
}

/// How an offset was discharged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReminderOutcome {
    /// An email went out for this offset.
    Sent,
    /// A later offset's email stood in for this one, or it fell behind one
    /// already sent.
    Superseded,
}

impl ReminderOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Superseded => "superseded",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "sent" => Ok(Self::Sent),
            "superseded" => Ok(Self::Superseded),
            other => Err(NigelError::Other(format!(
                "invalid reminder outcome: {other}"
            ))),
        }
    }
}

/// One discharged offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderRow {
    pub offset_days: i64,
    /// The run date that discharged it.
    pub decided_on: String,
    pub outcome: ReminderOutcome,
}

/// Every discharged offset of one invoice, earliest offset first.
pub fn reminder_rows(conn: &Connection, invoice_id: i64) -> Result<Vec<ReminderRow>> {
    let mut stmt = conn.prepare(
        "SELECT offset_days, decided_on, outcome FROM invoice_reminders
         WHERE invoice_id = ?1 ORDER BY offset_days",
    )?;
    let rows = stmt
        .query_map([invoice_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(offset_days, decided_on, outcome)| {
            Ok(ReminderRow {
                offset_days,
                decided_on,
                outcome: ReminderOutcome::parse(&outcome)?,
            })
        })
        .collect()
}

/// The per-invoice switch: whether this invoice takes part in the cadence.
pub fn reminders_enabled(conn: &Connection, invoice_id: i64) -> Result<bool> {
    conn.query_row(
        "SELECT reminders_enabled FROM invoices WHERE id = ?1",
        [invoice_id],
        |r| r.get(0),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => {
            NigelError::NotFound(format!("Invoice not found: id {invoice_id}"))
        }
        other => NigelError::Db(other),
    })
}

/// Take one invoice out of the cadence, or put it back.
///
/// Settles on the state asked for, so a repeat is a no-op. Rows already
/// written stay: switching back on resumes from what is still undischarged.
pub fn set_reminders_enabled(conn: &Connection, invoice_id: i64, enabled: bool) -> Result<()> {
    let changed = conn.execute(
        "UPDATE invoices SET reminders_enabled = ?1 WHERE id = ?2",
        rusqlite::params![enabled, invoice_id],
    )?;
    if changed == 0 {
        return Err(NigelError::NotFound(format!(
            "Invoice not found: id {invoice_id}"
        )));
    }
    Ok(())
}

/// What one invoice's undischarged, already-passed offsets come to.
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    /// The one offset an email goes out for.
    send: Option<i64>,
    /// The offsets that email stands in for, or that fell behind one already
    /// sent.
    supersede: Vec<i64>,
}

impl Plan {
    fn is_empty(&self) -> bool {
        self.send.is_none() && self.supersede.is_empty()
    }
}

/// The day an offset falls on.
fn offset_date(due: NaiveDate, offset_days: i64) -> NaiveDate {
    due + Duration::days(offset_days)
}

/// Decide one invoice.
///
/// Of the offsets now passed and not yet discharged, the largest is sent and
/// the rest are superseded: a machine shut for three weeks sends one current
/// message rather than three in a minute. Nothing earlier than the latest
/// offset already sent is ever sent, so an offset added to the cadence behind
/// an escalation cannot fire a gentle nudge after it.
fn plan(due: NaiveDate, today: NaiveDate, offsets: &[i64], rows: &[ReminderRow]) -> Plan {
    let latest_sent = rows
        .iter()
        .filter(|row| row.outcome == ReminderOutcome::Sent)
        .map(|row| row.offset_days)
        .max();
    let passed: Vec<i64> = offsets
        .iter()
        .copied()
        .filter(|offset| offset_date(due, *offset) <= today)
        .filter(|offset| rows.iter().all(|row| row.offset_days != *offset))
        .collect();
    let send = passed
        .iter()
        .copied()
        .filter(|offset| latest_sent.is_none_or(|sent| *offset > sent))
        .max();
    let supersede = passed
        .into_iter()
        .filter(|offset| Some(*offset) != send)
        .collect();
    Plan { send, supersede }
}

/// An offset that will still be mailed if nothing about the invoice changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingReminder {
    pub offset_days: i64,
    /// The day it falls on. On or before the day asked about means the next
    /// run sends it.
    pub due_on: String,
}

/// Why nothing is pending for an invoice, in the order a reader would check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderStop {
    Void,
    Paid,
    /// Not sent yet, so there is nothing to remind anyone of.
    Draft,
    NoDueDate,
    /// See [`sent_from_nigel`].
    NoPaymentLink,
    /// The per-invoice switch.
    InvoiceOff,
    /// The global switch.
    GlobalOff,
}

/// One invoice's reminders as a screen shows them: what was decided, what is
/// still to come, and why nothing is when nothing is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderState {
    /// The per-invoice switch.
    pub enabled: bool,
    /// The global switch.
    pub global_enabled: bool,
    pub history: Vec<ReminderRow>,
    /// Empty whenever `stopped` is set.
    pub pending: Vec<PendingReminder>,
    pub stopped: Option<ReminderStop>,
}

/// Read one invoice's reminder state on `today`.
///
/// `invoice` is the stored row and `paid` its payments to date. `pending` is
/// what [`run_reminders`] would do from here: of the offsets already passed
/// only the one a run would send is listed, since the rest will be superseded
/// by it, and nothing at or behind the latest offset already sent is.
pub fn reminder_state(
    conn: &Connection,
    invoice: &Invoice,
    paid: f64,
    policy: &ReminderPolicy,
    today: &str,
) -> Result<ReminderState> {
    let today = parse_date(&validate_date(today, "reference")?, "reference")?;
    let enabled = reminders_enabled(conn, invoice.id)?;
    let history = reminder_rows(conn, invoice.id)?;
    let balance = MoneySummary::of(invoice, paid).balance;

    let stopped = if invoice.voided_at.is_some() {
        Some(ReminderStop::Void)
    } else if invoice.published_at.is_none() {
        Some(ReminderStop::Draft)
    } else if balance <= 0.0 {
        Some(ReminderStop::Paid)
    } else if invoice.due_date.is_none() {
        Some(ReminderStop::NoDueDate)
    } else if !sent_from_nigel(invoice) {
        Some(ReminderStop::NoPaymentLink)
    } else if !enabled {
        Some(ReminderStop::InvoiceOff)
    } else if !policy.enabled {
        Some(ReminderStop::GlobalOff)
    } else {
        None
    };

    let pending = match (stopped, invoice.due_date.as_deref()) {
        (None, Some(due)) => {
            let due = parse_date(due, "due")?;
            let next = plan(due, today, policy.offsets(), &history).send;
            let latest_sent = history
                .iter()
                .filter(|row| row.outcome == ReminderOutcome::Sent)
                .map(|row| row.offset_days)
                .max();
            policy
                .offsets()
                .iter()
                .copied()
                .filter(|offset| history.iter().all(|row| row.offset_days != *offset))
                .filter(|offset| latest_sent.is_none_or(|sent| *offset > sent))
                .filter(|offset| offset_date(due, *offset) > today || Some(*offset) == next)
                .map(|offset| PendingReminder {
                    offset_days: offset,
                    due_on: offset_date(due, offset).format("%Y-%m-%d").to_string(),
                })
                .collect()
        }
        _ => Vec::new(),
    };

    Ok(ReminderState {
        enabled,
        global_enabled: policy.enabled,
        history,
        pending,
        stopped,
    })
}

/// What a sending run needs beyond the database.
pub struct ReminderSenders<'a, M> {
    pub mailer: &'a M,
    /// `public_base_url`: where published invoice pages are served.
    pub public_base: &'a str,
}

/// Whether a run sends or only reports what it would send.
pub enum Delivery<'a, M> {
    /// Report only: no email, no row.
    DryRun,
    Send(&'a ReminderSenders<'a, M>),
}

/// One invoice a run had something to do for.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminded {
    pub invoice_id: i64,
    pub number: i64,
    pub client_name: String,
    pub due_date: String,
    /// What is still owed — the figure the email quotes.
    pub balance: f64,
    pub currency: String,
    /// The offset the email is for; `None` when every due offset fell behind
    /// one already sent and there was nothing to mail.
    pub offset_days: Option<i64>,
    /// The offsets marked passed without an email of their own.
    pub superseded: Vec<i64>,
    /// An email left for `offset_days`. Always `false` on a dry run.
    pub sent: bool,
    /// Why the email did not go, when one was due and did not. Nothing is
    /// recorded for such an invoice, so the next run tries again.
    pub not_sent: Option<String>,
}

/// An open invoice a run left alone, and why.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub invoice_id: i64,
    pub number: i64,
    pub client_name: String,
    pub reason: &'static str,
}

/// Why an invoice with no payment link is never reminded.
pub const NEVER_SENT_FROM_NIGEL: &str =
    "no payment link — it was never sent from Nigel, so there may be no page to point at";

/// What one run did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderRunReport {
    /// The global switch as the run found it. Off means nothing was looked at.
    pub enabled: bool,
    pub dry_run: bool,
    pub reminders: Vec<Reminded>,
    /// Open invoices that would be in scope and are never mailed. Not a
    /// failure: nothing about them changes from one run to the next.
    pub skipped: Vec<Skipped>,
}

impl ReminderRunReport {
    /// A reminder that was due and did not go — what a scheduled job must see
    /// in the exit status.
    pub fn has_failures(&self) -> bool {
        self.reminders.iter().any(|r| r.not_sent.is_some())
    }
}

/// The subject line of a reminder.
pub fn reminder_subject(number: i64) -> String {
    format!("Reminder: invoice {number}")
}

/// What a run with nothing configured to send through would do: the same
/// selection, reported, with no email and no row.
pub fn preview_reminders(
    conn: &Connection,
    today: &str,
    policy: &ReminderPolicy,
) -> Result<ReminderRunReport> {
    run_reminders::<crate::invoicing::mailgun::MailgunClient>(conn, today, policy, Delivery::DryRun)
}

/// Discharge every reminder offset now due.
///
/// An invoice is in scope when money is owed on it (stored status `sent`,
/// `partial` or `overdue`, with a balance), it has a due date, and both its own
/// switch and the global one are on. Paid, void and draft invoices are simply
/// never selected. An invoice with no payment link is listed as skipped and
/// never mailed — see [`sent_from_nigel`].
///
/// The email goes first and the rows after it, in one transaction: a reminder
/// that could not be sent — a client with no address, a mail outage — leaves
/// no row at all and is reported, so the next run sends it once the cause is
/// fixed. One unsendable invoice does not stop the others.
pub fn run_reminders<M: Mailer>(
    conn: &Connection,
    today: &str,
    policy: &ReminderPolicy,
    delivery: Delivery<'_, M>,
) -> Result<ReminderRunReport> {
    let today_text = validate_date(today, "run")?;
    let today = parse_date(&today_text, "run")?;
    let mut report = ReminderRunReport {
        enabled: policy.enabled,
        dry_run: matches!(delivery, Delivery::DryRun),
        reminders: Vec::new(),
        skipped: Vec::new(),
    };
    if !policy.enabled {
        return Ok(report);
    }

    for invoice_id in in_scope(conn)? {
        let invoice = get_invoice(conn, invoice_id)?;
        let Some(due_text) = invoice.due_date.clone() else {
            continue;
        };
        let summary = MoneySummary::of(&invoice, paid_amount(conn, invoice_id)?);
        if summary.balance <= 0.0 {
            continue;
        }
        // A reminder's whole purpose is the link, and a send from Nigel is the
        // only thing that publishes the page behind it. That send always
        // creates the payment link, so its absence marks an invoice that
        // arrived another way — an import — and may have no page at all.
        if !sent_from_nigel(&invoice) {
            report.skipped.push(Skipped {
                invoice_id,
                number: invoice.number,
                client_name: get_client(conn, invoice.client_id)?.name,
                reason: NEVER_SENT_FROM_NIGEL,
            });
            continue;
        }
        let due = parse_date(&due_text, "due")?;
        let rows = reminder_rows(conn, invoice_id)?;
        let plan = plan(due, today, policy.offsets(), &rows);
        if plan.is_empty() {
            continue;
        }

        let client = get_client(conn, invoice.client_id)?;
        let mut reminded = Reminded {
            invoice_id,
            number: invoice.number,
            client_name: client.name.clone(),
            due_date: due_text,
            balance: summary.balance,
            currency: invoice.currency.clone(),
            offset_days: plan.send,
            superseded: plan.supersede.clone(),
            sent: false,
            not_sent: None,
        };

        let outcome = match plan.send {
            // Nothing to mail: the offsets fell behind one already sent, and
            // marking them passed is the whole job.
            None => match delivery {
                Delivery::DryRun => Ok(()),
                Delivery::Send(_) => record(conn, invoice_id, &today_text, &plan),
            },
            Some(_) => require_recipients(conn, &client).and_then(|recipients| {
                let Delivery::Send(senders) = &delivery else {
                    return Ok(());
                };
                let page_url = public_url(senders.public_base, &invoice.token);
                senders.mailer.send(&OutgoingMail {
                    to: &recipients.to,
                    cc: &recipients.cc,
                    subject: &reminder_subject(invoice.number),
                    text: &render_reminder_text(
                        &invoice,
                        &summary,
                        (today - due).num_days(),
                        &page_url,
                    ),
                    attachments: &[],
                })?;
                reminded.sent = true;
                record(conn, invoice_id, &today_text, &plan)
            }),
        };
        if let Err(e) = outcome {
            reminded.not_sent = Some(e.to_string());
        }
        report.reminders.push(reminded);
    }

    Ok(report)
}

/// Whether this invoice went out through Nigel's own send.
///
/// A proxy, and the only one the database holds: nothing records that a page
/// was uploaded, and `published_at` is also set by the InvoiceShelf import,
/// which uploads nothing.
pub fn sent_from_nigel(invoice: &Invoice) -> bool {
    invoice.stripe_payment_link_url.is_some()
}

/// The invoices a run looks at, lowest number first.
fn in_scope(conn: &Connection) -> Result<Vec<i64>> {
    let statuses = OPEN_STATUSES
        .iter()
        .map(|status| format!("'{status}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = conn.prepare(&format!(
        "SELECT id FROM invoices
         WHERE status IN ({statuses})
           AND due_date IS NOT NULL
           AND voided_at IS NULL
           AND reminders_enabled = 1
         ORDER BY number"
    ))?;
    let ids = stmt
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<Vec<i64>, _>>()?;
    Ok(ids)
}

/// Write one invoice's decisions. `INSERT OR IGNORE` because the unique key is
/// the authority: a second writer finds the row and adds nothing.
fn record(conn: &Connection, invoice_id: i64, decided_on: &str, plan: &Plan) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    let decisions = plan
        .send
        .map(|offset| (offset, ReminderOutcome::Sent))
        .into_iter()
        .chain(
            plan.supersede
                .iter()
                .map(|offset| (*offset, ReminderOutcome::Superseded)),
        );
    for (offset, outcome) in decisions {
        tx.execute(
            "INSERT OR IGNORE INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![invoice_id, offset, decided_on, outcome.as_str()],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{get_connection, init_db};
    use crate::invoicing::clients::{add_client, set_billing_email};
    use crate::invoicing::invoices::{
        create_invoice, mark_published, record_payment, set_payment_link, void_invoice, NewLineItem,
    };
    use std::cell::RefCell;

    const BASE: &str = "https://billing.example.test/i";

    fn test_conn() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        (dir, conn)
    }

    #[derive(Default)]
    struct FakeMail {
        /// (to, subject, body) of every message, in order.
        sent: RefCell<Vec<(String, String, String)>>,
        attachments: RefCell<usize>,
        fail: bool,
    }
    impl Mailer for FakeMail {
        fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
            if self.fail {
                return Err(NigelError::Other("mail down".into()));
            }
            *self.attachments.borrow_mut() += mail.attachments.len();
            self.sent.borrow_mut().push((
                mail.to.to_string(),
                mail.subject.to_string(),
                mail.text.to_string(),
            ));
            Ok(())
        }
    }

    fn on(offsets: &[i64]) -> ReminderPolicy {
        ReminderPolicy::new(true, offsets)
    }

    fn default_policy() -> ReminderPolicy {
        on(&DEFAULT_OFFSETS)
    }

    /// A published invoice for 2,400.00, issued 2026-07-15 and due 2026-08-14.
    fn seed_with(conn: &Connection, email: Option<&str>, due: Option<&str>) -> i64 {
        let client = add_client(conn, "Cedar Systems", email, None, None).unwrap();
        let items = vec![NewLineItem {
            description: "Consulting".into(),
            quantity: 1.0,
            unit_amount: 2400.0,
        }];
        let id =
            create_invoice(conn, client, "2026-07-15", due, "USD", &items, None, None).unwrap();
        publish(conn, id);
        id
    }

    /// What a send from Nigel leaves behind: the payment link and the
    /// published mark.
    fn publish(conn: &Connection, id: i64) {
        set_payment_link(
            conn,
            id,
            "plink_test",
            "https://pay.example.test/plink_test",
        )
        .unwrap();
        mark_published(conn, id, "2026-07-15").unwrap();
    }

    fn seed(conn: &Connection) -> i64 {
        seed_with(conn, Some("ap@cedar.test"), Some("2026-08-14"))
    }

    fn run(
        conn: &Connection,
        today: &str,
        policy: &ReminderPolicy,
        mail: &FakeMail,
    ) -> ReminderRunReport {
        run_reminders(
            conn,
            today,
            policy,
            Delivery::Send(&ReminderSenders {
                mailer: mail,
                public_base: BASE,
            }),
        )
        .unwrap()
    }

    fn rows(conn: &Connection, id: i64) -> Vec<(i64, ReminderOutcome)> {
        reminder_rows(conn, id)
            .unwrap()
            .into_iter()
            .map(|row| (row.offset_days, row.outcome))
            .collect()
    }

    use ReminderOutcome::{Sent, Superseded};

    #[test]
    fn a_policy_holds_its_offsets_ascending_and_distinct() {
        assert_eq!(on(&[7, -3, 7, 1]).offsets(), &[-3, 1, 7]);
    }

    #[test]
    fn a_passed_offset_sends_one_email_to_the_billing_contact() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();

        let report = run(&conn, "2026-08-11", &default_policy(), &mail);

        let sent = mail.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "ap@cedar.test");
        assert_eq!(sent[0].1, "Reminder: invoice 1248");
        assert_eq!(*mail.attachments.borrow(), 0);
        assert_eq!(rows(&conn, id), vec![(-3, Sent)]);
        assert_eq!(report.reminders.len(), 1);
        assert!(report.reminders[0].sent);
        assert_eq!(report.reminders[0].offset_days, Some(-3));
        assert!(!report.has_failures());
    }

    #[test]
    fn nothing_is_due_before_the_first_offset() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();

        let report = run(&conn, "2026-08-10", &default_policy(), &mail);

        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());
    }

    #[test]
    fn a_second_run_the_same_day_writes_nothing_and_sends_nothing() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        run(&conn, "2026-08-15", &default_policy(), &mail);
        let before = reminder_rows(&conn, id).unwrap();

        let again = run(&conn, "2026-08-15", &default_policy(), &mail);

        assert!(again.reminders.is_empty());
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(reminder_rows(&conn, id).unwrap(), before);
    }

    #[test]
    fn three_passed_offsets_send_the_largest_and_supersede_the_rest() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        run(&conn, "2026-08-11", &default_policy(), &mail);

        // Shut for three weeks: +1, +7 and +14 have all passed.
        let report = run(&conn, "2026-09-01", &default_policy(), &mail);

        assert_eq!(mail.sent.borrow().len(), 2, "one for -3, one for the gap");
        assert_eq!(
            rows(&conn, id),
            vec![(-3, Sent), (1, Superseded), (7, Superseded), (14, Sent)]
        );
        assert_eq!(report.reminders[0].offset_days, Some(14));
        assert_eq!(report.reminders[0].superseded, vec![1, 7]);
    }

    #[test]
    fn an_offset_added_behind_one_already_sent_is_superseded_never_sent() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        run(&conn, "2026-08-21", &on(&[7]), &mail);
        assert_eq!(rows(&conn, id), vec![(7, Sent)]);

        let report = run(&conn, "2026-08-22", &on(&[3, 7]), &mail);

        assert_eq!(mail.sent.borrow().len(), 1, "no nudge behind an escalation");
        assert_eq!(rows(&conn, id), vec![(3, Superseded), (7, Sent)]);
        assert_eq!(report.reminders[0].offset_days, None);
        assert_eq!(report.reminders[0].superseded, vec![3]);
        assert!(!report.has_failures());
    }

    #[test]
    fn a_partial_payment_keeps_the_cadence_running_and_quotes_the_remainder() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        run(&conn, "2026-08-15", &default_policy(), &mail);
        record_payment(&conn, id, 1000.0, "2026-08-18", "ach", None, "2026-08-18").unwrap();

        let report = run(&conn, "2026-08-21", &default_policy(), &mail);

        let sent = mail.sent.borrow();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].2.contains("$1,400.00"), "got: {}", sent[1].2);
        assert!(!sent[1].2.contains("2,400.00"), "got: {}", sent[1].2);
        assert_eq!(report.reminders[0].balance, 1400.0);
        assert_eq!(report.reminders[0].offset_days, Some(7));
    }

    #[test]
    fn the_email_links_the_published_page() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let token = get_invoice(&conn, id).unwrap().token;
        let mail = FakeMail::default();

        run(&conn, "2026-08-15", &default_policy(), &mail);

        let body = mail.sent.borrow()[0].2.clone();
        assert!(
            body.contains(&format!("Pay now: {BASE}/{token}/index.html")),
            "got: {body}"
        );
    }

    /// The distance in the body is the run date against the due date, not the
    /// offset being discharged: a catch-up run says how late it really is.
    #[test]
    fn the_email_says_how_far_from_the_due_date_the_run_is() {
        let (_d, conn) = test_conn();
        seed(&conn);
        let mail = FakeMail::default();

        run(&conn, "2026-08-11", &default_policy(), &mail);
        run(&conn, "2026-09-11", &default_policy(), &mail);

        let sent = mail.sent.borrow();
        assert!(
            sent[0]
                .2
                .starts_with("Invoice 1248 is due 2026-08-14 \u{2014} in 3 days."),
            "got: {}",
            sent[0].2
        );
        assert!(
            sent[1]
                .2
                .starts_with("Invoice 1248 was due 2026-08-14 \u{2014} 28 days ago."),
            "got: {}",
            sent[1].2
        );
        assert!(sent[1].2.contains("Amount outstanding: $2,400.00"));
        assert!(sent[1]
            .2
            .ends_with("If you've already paid, please ignore this."));
    }

    #[test]
    fn a_paid_invoice_stops() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        record_payment(&conn, id, 2400.0, "2026-08-01", "ach", None, "2026-08-01").unwrap();
        let mail = FakeMail::default();

        let report = run(&conn, "2026-09-30", &default_policy(), &mail);

        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());
    }

    #[test]
    fn a_void_invoice_stops() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        void_invoice(&conn, id, "2026-08-01").unwrap();
        let mail = FakeMail::default();

        let report = run(&conn, "2026-09-30", &default_policy(), &mail);

        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
    }

    #[test]
    fn an_invoice_with_no_due_date_stops() {
        let (_d, conn) = test_conn();
        let id = seed_with(&conn, Some("ap@cedar.test"), None);
        let mail = FakeMail::default();

        let report = run(&conn, "2026-09-30", &default_policy(), &mail);

        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());
    }

    #[test]
    fn a_draft_is_never_reminded() {
        let (_d, conn) = test_conn();
        let client = add_client(&conn, "Globex", Some("ap@globex.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "Hosting".into(),
            quantity: 1.0,
            unit_amount: 450.0,
        }];
        create_invoice(
            &conn,
            client,
            "2026-07-15",
            Some("2026-08-14"),
            "USD",
            &items,
            None,
            None,
        )
        .unwrap();
        let mail = FakeMail::default();

        let report = run(&conn, "2026-09-30", &default_policy(), &mail);

        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
    }

    #[test]
    fn the_per_invoice_switch_stops_it_and_resumes_from_what_is_undischarged() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        assert!(reminders_enabled(&conn, id).unwrap(), "on by default");

        set_reminders_enabled(&conn, id, false).unwrap();
        let off = run(&conn, "2026-08-15", &default_policy(), &mail);
        assert!(off.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());

        set_reminders_enabled(&conn, id, true).unwrap();
        run(&conn, "2026-08-22", &default_policy(), &mail);
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(
            rows(&conn, id),
            vec![(-3, Superseded), (1, Superseded), (7, Sent)]
        );
    }

    #[test]
    fn the_switch_on_an_unknown_invoice_is_not_found() {
        let (_d, conn) = test_conn();
        assert!(matches!(
            set_reminders_enabled(&conn, 99, false),
            Err(NigelError::NotFound(_))
        ));
        assert!(matches!(
            reminders_enabled(&conn, 99),
            Err(NigelError::NotFound(_))
        ));
    }

    #[test]
    fn the_global_switch_off_looks_at_nothing() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();

        let report = run(
            &conn,
            "2026-09-30",
            &ReminderPolicy::new(false, &DEFAULT_OFFSETS),
            &mail,
        );

        assert!(!report.enabled);
        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());
    }

    /// The shape the InvoiceShelf import writes: sent, a published date, a
    /// token, and no payment link — and no page behind the token.
    #[test]
    fn an_imported_invoice_with_no_payment_link_is_skipped_never_mailed() {
        let (_d, conn) = test_conn();
        let client =
            add_client(&conn, "Harbor & Vale", Some("ap@harbor.test"), None, None).unwrap();
        conn.execute(
            "INSERT INTO invoices (number, client_id, issue_date, due_date, status, currency,
                 subtotal, tax, total, token, published_at)
             VALUES (1100, ?1, '2026-07-15', '2026-08-14', 'sent', 'USD', 900, 0, 900,
                 'importedtoken0001', '2026-07-15')",
            [client],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        let mail = FakeMail::default();

        for day in ["2026-08-15", "2026-09-30"] {
            let report = run(&conn, day, &default_policy(), &mail);
            assert!(report.reminders.is_empty(), "{day}");
            assert_eq!(report.skipped.len(), 1, "{day}");
            assert_eq!(report.skipped[0].number, 1100);
            assert_eq!(report.skipped[0].client_name, "Harbor & Vale");
            assert_eq!(report.skipped[0].reason, NEVER_SENT_FROM_NIGEL);
            assert!(!report.has_failures(), "a skip is not a failure: {day}");
        }
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());

        let dry = preview_reminders(&conn, "2026-09-30", &default_policy()).unwrap();
        assert_eq!(dry.skipped.len(), 1);

        // Sending it from Nigel is what brings it into the cadence.
        publish(&conn, id);
        let report = run(&conn, "2026-09-30", &default_policy(), &mail);
        assert!(report.skipped.is_empty());
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(rows(&conn, id).last(), Some(&(30, Sent)));
    }

    /// A skip is for an invoice that would otherwise be chased: one that is
    /// switched off, paid or without a due date is simply not looked at.
    #[test]
    fn an_imported_invoice_that_is_out_of_scope_anyway_is_not_listed() {
        let (_d, conn) = test_conn();
        let client =
            add_client(&conn, "Harbor & Vale", Some("ap@harbor.test"), None, None).unwrap();
        conn.execute(
            "INSERT INTO invoices (number, client_id, issue_date, due_date, status, currency,
                 subtotal, tax, total, token, published_at)
             VALUES (1100, ?1, '2026-07-15', '2026-08-14', 'sent', 'USD', 900, 0, 900,
                 'importedtoken0001', '2026-07-15')",
            [client],
        )
        .unwrap();
        set_reminders_enabled(&conn, conn.last_insert_rowid(), false).unwrap();

        let report = run(&conn, "2026-09-30", &default_policy(), &FakeMail::default());

        assert!(report.skipped.is_empty());
    }

    #[test]
    fn a_database_upgraded_from_before_the_feature_sends_nothing() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        // Back to the schema an install had before reminders, then forward
        // again the way an upgrade's first command would.
        conn.execute_batch(
            "DROP TABLE invoice_reminders;
             ALTER TABLE invoices DROP COLUMN reminders_enabled;",
        )
        .unwrap();
        crate::db::set_metadata(&conn, "schema_version", "26").unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        // The settings file that install has carries neither key.
        let settings: crate::settings::Settings =
            serde_json::from_str(r#"{"data_dir": "/tmp/t"}"#).unwrap();
        let policy = crate::settings::reminder_policy_from(&settings);
        let mail = FakeMail::default();

        let report = run(&conn, "2026-09-30", &policy, &mail);

        assert!(!report.enabled);
        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());
        // Switching it on is what starts the cadence, on the default offsets.
        let switched_on = crate::settings::Settings {
            reminders_enabled: true,
            ..settings
        };
        run(
            &conn,
            "2026-09-30",
            &crate::settings::reminder_policy_from(&switched_on),
            &mail,
        );
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(rows(&conn, id).last(), Some(&(30, Sent)));
    }

    #[test]
    fn an_unsendable_client_is_reported_leaves_no_row_and_sends_once_fixed() {
        let (_d, conn) = test_conn();
        let id = seed_with(&conn, None, Some("2026-08-14"));
        let client = get_invoice(&conn, id).unwrap().client_id;
        let mail = FakeMail::default();

        for day in ["2026-08-15", "2026-08-16"] {
            let report = run(&conn, day, &default_policy(), &mail);
            assert!(report.has_failures(), "reported on every run: {day}");
            assert_eq!(
                report.reminders[0].not_sent.as_deref(),
                Some("client 'Cedar Systems' has no email")
            );
            assert!(!report.reminders[0].sent);
        }
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty(), "reported, not recorded");

        set_billing_email(&conn, client, Some("ap@cedar.test")).unwrap();
        let fixed = run(&conn, "2026-08-17", &default_policy(), &mail);

        assert!(!fixed.has_failures());
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(rows(&conn, id), vec![(-3, Superseded), (1, Sent)]);
    }

    #[test]
    fn a_mail_failure_leaves_no_row_so_the_next_run_retries() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let down = FakeMail {
            fail: true,
            ..FakeMail::default()
        };

        let report = run(&conn, "2026-08-15", &default_policy(), &down);

        assert!(report.has_failures());
        assert_eq!(report.reminders[0].not_sent.as_deref(), Some("mail down"));
        assert!(rows(&conn, id).is_empty());

        let up = FakeMail::default();
        run(&conn, "2026-08-15", &default_policy(), &up);
        assert_eq!(up.sent.borrow().len(), 1);
    }

    #[test]
    fn one_unsendable_invoice_does_not_stop_the_others() {
        let (_d, conn) = test_conn();
        seed_with(&conn, None, Some("2026-08-14"));
        let client =
            add_client(&conn, "Juniper Labs", Some("ap@juniper.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "Retainer".into(),
            quantity: 1.0,
            unit_amount: 900.0,
        }];
        let second = create_invoice(
            &conn,
            client,
            "2026-07-15",
            Some("2026-08-14"),
            "USD",
            &items,
            None,
            None,
        )
        .unwrap();
        publish(&conn, second);
        let mail = FakeMail::default();

        let report = run(&conn, "2026-08-15", &default_policy(), &mail);

        assert_eq!(report.reminders.len(), 2);
        assert!(report.has_failures());
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(mail.sent.borrow()[0].0, "ap@juniper.test");
    }

    #[test]
    fn a_dry_run_reports_what_would_go_and_writes_and_sends_nothing() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);

        let report = preview_reminders(&conn, "2026-09-01", &default_policy()).unwrap();

        assert!(report.dry_run);
        assert_eq!(report.reminders.len(), 1);
        assert_eq!(report.reminders[0].offset_days, Some(14));
        assert_eq!(report.reminders[0].superseded, vec![-3, 1, 7]);
        assert!(!report.reminders[0].sent);
        assert!(rows(&conn, id).is_empty());

        // And the real run afterwards still has everything to do.
        let mail = FakeMail::default();
        run(&conn, "2026-09-01", &default_policy(), &mail);
        assert_eq!(mail.sent.borrow().len(), 1);
    }

    #[test]
    fn a_dry_run_reports_an_unsendable_client() {
        let (_d, conn) = test_conn();
        seed_with(&conn, None, Some("2026-08-14"));

        let report = preview_reminders(&conn, "2026-08-15", &default_policy()).unwrap();

        assert!(report.has_failures());
    }

    fn state(conn: &Connection, id: i64, policy: &ReminderPolicy, today: &str) -> ReminderState {
        let invoice = get_invoice(conn, id).unwrap();
        let paid = paid_amount(conn, id).unwrap();
        reminder_state(conn, &invoice, paid, policy, today).unwrap()
    }

    fn pending(state: &ReminderState) -> Vec<(i64, &str)> {
        state
            .pending
            .iter()
            .map(|p| (p.offset_days, p.due_on.as_str()))
            .collect()
    }

    #[test]
    fn the_state_lists_every_offset_still_to_come_with_its_date() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);

        let state = state(&conn, id, &default_policy(), "2026-08-01");

        assert!(state.enabled && state.global_enabled);
        assert_eq!(state.stopped, None);
        assert!(state.history.is_empty());
        assert_eq!(
            pending(&state),
            vec![
                (-3, "2026-08-11"),
                (1, "2026-08-15"),
                (7, "2026-08-21"),
                (14, "2026-08-28"),
                (30, "2026-09-13"),
            ]
        );
    }

    #[test]
    fn the_state_agrees_with_what_the_next_run_does() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        run(&conn, "2026-08-11", &default_policy(), &mail);

        // +1 and +7 have passed with no row: a run sends +7 and supersedes +1,
        // so +1 is not something still to come.
        let before = state(&conn, id, &default_policy(), "2026-08-22");
        assert_eq!(
            before.history,
            vec![ReminderRow {
                offset_days: -3,
                decided_on: "2026-08-11".into(),
                outcome: Sent,
            }]
        );
        assert_eq!(
            pending(&before),
            vec![(7, "2026-08-21"), (14, "2026-08-28"), (30, "2026-09-13")]
        );

        run(&conn, "2026-08-22", &default_policy(), &mail);
        let after = state(&conn, id, &default_policy(), "2026-08-22");
        assert_eq!(after.history.len(), 3);
        assert_eq!(
            pending(&after),
            vec![(14, "2026-08-28"), (30, "2026-09-13")]
        );
    }

    #[test]
    fn an_offset_behind_the_latest_sent_is_not_pending() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        run(&conn, "2026-08-21", &on(&[7]), &FakeMail::default());

        let state = state(&conn, id, &on(&[3, 7, 14]), "2026-08-22");

        assert_eq!(pending(&state), vec![(14, "2026-08-28")]);
    }

    #[test]
    fn the_state_says_why_nothing_is_pending() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let off = ReminderPolicy::new(false, &DEFAULT_OFFSETS);
        let today = "2026-08-01";

        let global_off = state(&conn, id, &off, today);
        assert_eq!(global_off.stopped, Some(ReminderStop::GlobalOff));
        assert!(global_off.pending.is_empty());
        assert!(!global_off.global_enabled && global_off.enabled);

        set_reminders_enabled(&conn, id, false).unwrap();
        let invoice_off = state(&conn, id, &default_policy(), today);
        assert_eq!(invoice_off.stopped, Some(ReminderStop::InvoiceOff));
        assert!(!invoice_off.enabled);
        assert!(invoice_off.pending.is_empty());
        set_reminders_enabled(&conn, id, true).unwrap();

        conn.execute(
            "UPDATE invoices SET stripe_payment_link_id = NULL, stripe_payment_link_url = NULL",
            [],
        )
        .unwrap();
        assert_eq!(
            state(&conn, id, &default_policy(), today).stopped,
            Some(ReminderStop::NoPaymentLink)
        );
        publish(&conn, id);

        record_payment(&conn, id, 2400.0, today, "ach", None, today).unwrap();
        assert_eq!(
            state(&conn, id, &default_policy(), today).stopped,
            Some(ReminderStop::Paid)
        );

        let client = get_invoice(&conn, id).unwrap().client_id;
        let items = vec![NewLineItem {
            description: "Hosting".into(),
            quantity: 1.0,
            unit_amount: 450.0,
        }];
        let undated =
            create_invoice(&conn, client, "2026-07-15", None, "USD", &items, None, None).unwrap();
        publish(&conn, undated);
        assert_eq!(
            state(&conn, undated, &default_policy(), today).stopped,
            Some(ReminderStop::NoDueDate)
        );
        void_invoice(&conn, undated, today).unwrap();
        assert_eq!(
            state(&conn, undated, &default_policy(), today).stopped,
            Some(ReminderStop::Void)
        );

        let draft = create_invoice(
            &conn,
            client,
            "2026-07-15",
            Some("2026-08-14"),
            "USD",
            &items,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            state(&conn, draft, &default_policy(), today).stopped,
            Some(ReminderStop::Draft)
        );
    }

    #[test]
    fn the_state_serializes_in_the_wire_vocabulary() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        run(&conn, "2026-08-11", &default_policy(), &FakeMail::default());
        set_reminders_enabled(&conn, id, false).unwrap();

        let json = serde_json::to_value(state(&conn, id, &default_policy(), "2026-08-12")).unwrap();

        assert_eq!(
            json,
            serde_json::json!({
                "enabled": false,
                "globalEnabled": true,
                "history": [
                    {"offsetDays": -3, "decidedOn": "2026-08-11", "outcome": "sent"}
                ],
                "pending": [],
                "stopped": "invoice_off"
            })
        );
    }

    #[test]
    fn the_cadence_ends_with_its_last_offset() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        run(&conn, "2026-09-13", &default_policy(), &mail);
        assert_eq!(rows(&conn, id).last(), Some(&(30, Sent)));

        let later = run(&conn, "2027-01-01", &default_policy(), &mail);

        assert!(later.reminders.is_empty());
        assert_eq!(mail.sent.borrow().len(), 1);
    }

    #[test]
    fn a_malformed_run_date_is_refused() {
        let (_d, conn) = test_conn();
        assert!(preview_reminders(&conn, "26-8-9", &default_policy()).is_err());
    }
}
