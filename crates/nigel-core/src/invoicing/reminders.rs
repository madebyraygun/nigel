//! Payment reminders: which offsets of an invoice's cadence are discharged, and
//! the run that discharges the ones now due.
//!
//! The shape is the one recurring schedules set: no daemon, a run that does
//! whatever is due, keyed on `UNIQUE (invoice_id, offset_days)` in
//! `invoice_reminders`. A row means the offset is **discharged**: claimed by a
//! run that is sending it (`sending`), emailed (`sent`), or stood in for by a
//! later one (`superseded`). A run claims an offset before it emails, so an
//! email goes at most once; one whose outcome a run could not learn stays
//! `sending` rather than risk a second email to a client.
//!
//! The global switch lives in the books (`metadata.reminders_enabled`), beside
//! the rows and the per-invoice switches it governs, so loading other books
//! never points live reminders at a database that did not opt in.
//!
//! A reminder states nothing new: it quotes a balance the database already
//! holds and points at a page the client was already sent. So a run sends
//! unattended, with no draft and no review step, and reads nothing but the
//! invoice, its payments and its client's addresses.

use std::collections::HashMap;

use chrono::{Duration, NaiveDate};
use rusqlite::Connection;
use serde::Serialize;

use crate::error::{NigelError, Result};
use crate::invoicing::cadence::{
    finished_marks, former_cadence, resolve_cadence, resolve_cadence_for_display, Adopting,
    Cadence, CadenceSource, PassOver, Standing,
};
use crate::invoicing::client_emails::{reminder_email, Composed, ReminderEmail};
use crate::invoicing::clients::get_client;
use crate::invoicing::document::MoneySummary;
use crate::invoicing::email_templates::{EmailKind, SavedTemplate};
use crate::invoicing::gateway::{Mailer, OutgoingMail, PaymentGateway};
use crate::invoicing::greeting::{PreviewEmail, PreviewRole, ReminderWording};
use crate::invoicing::invoices::{
    get_invoice, paid_amount, parse_date, validate_date, OPEN_STATUSES,
};
use crate::invoicing::r2::public_url;
use crate::invoicing::send::{require_recipients, Recipients};
use crate::invoicing::sync::{sync_all_report, SyncReport};
use crate::models::{Client, Invoice};

/// The metadata key that holds the global switch.
const GLOBAL_SWITCH: &str = "reminders_enabled";

/// Whether these books send reminders. Off until the operator turns it on, so
/// an upgrade never starts mailing clients by itself.
pub fn reminders_switched_on(conn: &Connection) -> Result<bool> {
    Ok(crate::db::read_metadata(conn, GLOBAL_SWITCH)?.as_deref() == Some("1"))
}

/// Turn reminders off for these books.
pub fn switch_reminders_off(conn: &Connection) -> Result<()> {
    crate::db::set_metadata(conn, GLOBAL_SWITCH, "0")
}

/// Turn reminders on for these books on `today`. Books that have sent
/// reminders before pass over what fell while they were off, so turning them
/// back on never sends a step late. Already on, nothing changes.
pub fn switch_reminders_on(conn: &Connection, legacy: Option<&[i64]>, today: &str) -> Result<()> {
    if reminders_switched_on(conn)? {
        return Ok(());
    }
    let today = validate_date(today, "today")?;
    let policy = reminder_policy_turning_on(conn, legacy)?;
    let tx = conn.unchecked_transaction()?;
    policy.standing.record(&tx, &policy.cadence, &today)?;
    crate::db::set_metadata(&tx, GLOBAL_SWITCH, "1")?;
    tx.commit()?;
    Ok(())
}

/// The policy these books run under: their own switch, their own cadence —
/// or `legacy`, settings.json's deprecated `reminder_offsets`, until one is
/// saved — and how they stand with it: what a cadence change passes over and
/// which invoices are finished.
///
/// `legacy` is handed in because nothing under `invoicing/` reads settings.
pub fn reminder_policy(conn: &Connection, legacy: Option<&[i64]>) -> Result<ReminderPolicy> {
    let (cadence, source) = resolve_cadence(conn, legacy)?;
    policy_on(conn, cadence, source, legacy, Adopting::Running)
}

/// [`reminder_policy`] as it would stand the moment reminders are turned on:
/// what the first run would send.
pub fn reminder_policy_turning_on(
    conn: &Connection,
    legacy: Option<&[i64]>,
) -> Result<ReminderPolicy> {
    let (cadence, source) = resolve_cadence(conn, legacy)?;
    let adopting = if reminders_switched_on(conn)? {
        Adopting::Running
    } else {
        Adopting::TurningOn
    };
    let mut policy = policy_on(conn, cadence, source, legacy, adopting)?;
    policy.enabled = true;
    Ok(policy)
}

/// [`reminder_policy`] for a screen: a saved cadence this version cannot read
/// is shown as the one that would apply without it, with a sentence saying
/// so, rather than failing a request whose write has already committed.
pub fn reminder_policy_for_display(
    conn: &Connection,
    legacy: Option<&[i64]>,
) -> Result<(ReminderPolicy, Option<String>)> {
    let (cadence, source, warning) = resolve_cadence_for_display(conn, legacy)?;
    let policy = policy_on(conn, cadence, source, legacy, Adopting::Running)?;
    Ok((policy, warning))
}

fn policy_on(
    conn: &Connection,
    cadence: Cadence,
    source: CadenceSource,
    legacy: Option<&[i64]>,
    adopting: Adopting,
) -> Result<ReminderPolicy> {
    Ok(ReminderPolicy {
        enabled: reminders_switched_on(conn)?,
        standing: Standing::of(conn, &cadence, &former_cadence(legacy), adopting)?,
        cadence,
        source,
    })
}

/// The global switch, the cadence and how the books stand with it: what a
/// run is handed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderPolicy {
    pub enabled: bool,
    cadence: Cadence,
    source: CadenceSource,
    standing: Standing,
}

impl ReminderPolicy {
    /// A policy on `cadence` that passes nothing over and finishes nothing.
    pub fn with_cadence(enabled: bool, cadence: Cadence) -> Self {
        Self {
            enabled,
            cadence,
            source: CadenceSource::Books,
            standing: Standing::fresh(),
        }
    }

    /// A policy on a list of offsets, as settings.json held them.
    pub fn new(enabled: bool, offsets: &[i64]) -> Self {
        Self::with_cadence(enabled, Cadence::from_offsets(offsets))
    }

    /// The same policy, passing over what `pass_over` says.
    pub fn passing_over(mut self, pass_over: PassOver) -> Self {
        self.standing.pass_over = pass_over;
        self
    }

    /// What a run under this policy passes over.
    pub fn pass_over(&self) -> PassOver {
        self.standing.pass_over
    }

    /// Whether `invoice_id`, due on `due`, is finished on `today`: see
    /// [`crate::invoicing::cadence::FINISHED_STAYS_FINISHED`].
    pub fn is_finished(&self, invoice_id: i64, due: NaiveDate, today: NaiveDate) -> bool {
        self.standing.is_finished(invoice_id, due, today)
    }

    pub fn cadence(&self) -> &Cadence {
        &self.cadence
    }

    pub fn source(&self) -> CadenceSource {
        self.source
    }

    /// Whether the cadence sends anything at all.
    pub fn is_empty(&self) -> bool {
        self.cadence.before.is_empty() && self.cadence.after.is_empty() && !self.cadence.repeats()
    }
}

/// How an offset was discharged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReminderOutcome {
    /// A run claimed it and is emailing it, or could not confirm whether the
    /// email went. Treated as sent: no run sends it again.
    Sending,
    /// An email went out for this offset.
    Sent,
    /// A later offset's email stood in for this one, or it fell behind one
    /// already sent.
    Superseded,
}

impl ReminderOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Superseded => "superseded",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "sending" => Ok(Self::Sending),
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
/// Settles on the state asked for. Rows already written stay.
///
/// Turning it on resumes the invoice — clears a finished mark, keeps adoption
/// from marking it, and passes over steps that fell before `today` — when it
/// was off, is marked finished, or these books have reminder history and
/// have not adopted yet, so adoption might mark it. Answers whether it did.
pub fn set_reminders_enabled(
    conn: &Connection,
    invoice_id: i64,
    enabled: bool,
    today: &str,
) -> Result<bool> {
    use crate::invoicing::cadence::{adopted, any_reminder_rows, finished_marks, resume_invoice};
    let today = validate_date(today, "today")?;
    let tx = conn.unchecked_transaction()?;
    let was_on = reminders_enabled(&tx, invoice_id)?;
    tx.execute(
        "UPDATE invoices SET reminders_enabled = ?1 WHERE id = ?2",
        rusqlite::params![enabled, invoice_id],
    )?;
    let resumes = enabled
        && (!was_on
            || finished_marks(&tx)?.contains_key(&invoice_id)
            || (!adopted(&tx)? && any_reminder_rows(&tx)?));
    if resumes {
        resume_invoice(&tx, invoice_id, &today)?;
    }
    tx.commit()?;
    Ok(resumes)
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

/// The latest offset an email went out for, or may have.
fn latest_sent(rows: &[ReminderRow]) -> Option<i64> {
    rows.iter()
        .filter(|row| row.outcome != ReminderOutcome::Superseded)
        .map(|row| row.offset_days)
        .max()
}

/// Whether an offset may still be emailed: after the latest one that was,
/// after the day the invoice was sent, and on or after `first_day`, the day
/// the cadence in effect was adopted. An invoice sent late, or backdated, does
/// not chase the client the next morning for days that passed before they had
/// it, and a cadence change never sends a step that fell before the change.
fn sendable(
    due: NaiveDate,
    published: Option<NaiveDate>,
    first_day: Option<NaiveDate>,
    latest_sent: Option<i64>,
    offset: i64,
) -> bool {
    latest_sent.is_none_or(|sent| offset > sent)
        && published.is_none_or(|published| offset_date(due, offset) > published)
        && first_day.is_none_or(|first| offset_date(due, offset) >= first)
}

/// Decide one invoice.
///
/// Of the offsets now passed and not yet discharged, the largest is sent and
/// the rest are superseded: a machine shut for three weeks sends one current
/// message rather than three in a minute. Nothing earlier than the latest
/// offset already sent is ever sent, so an offset added to the cadence behind
/// an escalation cannot fire a gentle nudge after it, and nothing falling on or
/// before the day the invoice was sent is, nor anything that fell before the
/// cadence in effect was adopted: a cadence change passes those over. A
/// finished invoice has nothing planned.
fn plan(
    invoice_id: i64,
    due: NaiveDate,
    published: Option<NaiveDate>,
    today: NaiveDate,
    policy: &ReminderPolicy,
    rows: &[ReminderRow],
) -> Plan {
    if policy.is_finished(invoice_id, due, today) {
        return Plan::default();
    }
    let latest_sent = latest_sent(rows);
    let first_day = policy.standing.first_day(invoice_id, today);
    let passed: Vec<i64> = policy
        .cadence
        .offsets_through((today - due).num_days())
        .into_iter()
        .filter(|offset| rows.iter().all(|row| row.offset_days != *offset))
        .collect();
    let send = passed
        .iter()
        .copied()
        .filter(|offset| sendable(due, published, first_day, latest_sent, *offset))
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
    /// It had every step of a cadence that did not repeat before the one in
    /// effect took over, and is not restarted.
    Finished,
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
    /// Empty whenever `stopped` is set. A repeating cadence lists its next
    /// few steps, not every one.
    pub pending: Vec<PendingReminder>,
    /// How the cadence goes on past the last of `pending` — `every week until
    /// paid` — or `None` when `pending` is all there is.
    pub then: Option<String>,
    pub stopped: Option<ReminderStop>,
}

impl ReminderState {
    /// What a screen shows when the state could not be read: nothing to come,
    /// and no claim about either switch it has not read.
    pub fn unknown() -> Self {
        Self {
            enabled: true,
            global_enabled: true,
            history: Vec::new(),
            pending: Vec::new(),
            then: None,
            stopped: None,
        }
    }
}

/// How many repeating steps an invoice's pending list shows.
pub const PENDING_REPEATS: usize = 3;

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
    } else if policy.standing.is_marked(invoice.id) {
        Some(ReminderStop::Finished)
    } else if !enabled {
        Some(ReminderStop::InvoiceOff)
    } else if invoice
        .due_date
        .as_deref()
        .map(|due| parse_date(due, "due"))
        .transpose()?
        .is_some_and(|due| policy.standing.would_mark(invoice.id, due, today))
    {
        Some(ReminderStop::Finished)
    } else if !policy.enabled {
        Some(ReminderStop::GlobalOff)
    } else {
        None
    };

    let (pending, more) = match (stopped, invoice.due_date.as_deref()) {
        (None, Some(due)) => {
            let due = parse_date(due, "due")?;
            let published = published_day(invoice);
            let next = plan(invoice.id, due, published, today, policy, &history).send;
            let latest_sent = latest_sent(&history);
            let first_day = policy.standing.first_day(invoice.id, today);
            let (upcoming, more) = policy
                .cadence
                .upcoming((today - due).num_days(), PENDING_REPEATS);
            let pending = next
                .into_iter()
                .chain(upcoming)
                .filter(|offset| history.iter().all(|row| row.offset_days != *offset))
                .filter(|offset| sendable(due, published, first_day, latest_sent, *offset))
                .map(|offset| PendingReminder {
                    offset_days: offset,
                    due_on: offset_date(due, offset).format("%Y-%m-%d").to_string(),
                })
                .collect();
            (pending, more)
        }
        _ => (Vec::new(), false),
    };

    Ok(ReminderState {
        // A finished invoice reads as off, so turning it on is what restarts it.
        enabled: enabled && stopped != Some(ReminderStop::Finished),
        global_enabled: policy.enabled,
        history,
        pending,
        then: more.then(|| policy.cadence.repeat_phrase()).flatten(),
        stopped,
    })
}

/// What a sending run needs beyond the database.
pub struct ReminderSenders<'a, M, G> {
    pub mailer: &'a M,
    /// `public_base_url`: where published invoice pages are served.
    pub public_base: &'a str,
    /// Where payments are reconciled before anything is sent: a reminder
    /// quoting a balance the client has just paid is the one email this
    /// feature must never send.
    pub gateway: &'a G,
}

/// Whether a run sends or only reports what it would send.
pub enum Delivery<'a, M, G> {
    /// Report only, against the payments already recorded: no sync, no email,
    /// no row. Each reminder that would go carries the email it would be, its
    /// link built on `public_base` when one is known and
    /// [`PREVIEW_PAGE_LINK`] otherwise.
    DryRun {
        public_base: Option<&'a str>,
    },
    Send(&'a ReminderSenders<'a, M, G>),
}

/// What became of the email an invoice was due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "reason")]
pub enum SendState {
    /// Every due offset fell behind one already sent: they were marked passed
    /// and there was nothing to mail.
    NothingToSend,
    /// A dry run: what a live run would send.
    WouldSend,
    Sent,
    /// The email did not go and nothing was recorded, so the next run tries
    /// again.
    NotSent(String),
    /// The email went and recording that failed. The offset stays claimed, so
    /// no run sends it again.
    SentUnrecorded(String),
    /// Whether the email went is unknown — Mailgun's answer never arrived — or
    /// its claim could not be released. The offset stays claimed, so no run
    /// sends it again; the Mailgun log says whether it went.
    Unconfirmed(String),
}

impl SendState {
    /// An email left for the client, as far as Nigel knows.
    pub fn sent(&self) -> bool {
        matches!(self, Self::Sent | Self::SentUnrecorded(_))
    }

    /// Something a person has to look at: what a scheduled job must see in
    /// the exit status.
    pub fn is_failure(&self) -> bool {
        matches!(
            self,
            Self::NotSent(_) | Self::SentUnrecorded(_) | Self::Unconfirmed(_)
        )
    }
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
    pub state: SendState,
    /// On a dry run, the email a live run would send.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<PreviewEmail>,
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

/// Why a finished invoice is not reminded again: see
/// [`crate::invoicing::cadence::FINISHED_STAYS_FINISHED`].
pub const FINISHED: &str =
    "finished — past the last reminder of the cadence these books used before; turn its \
     reminders on (`remind on <number>` or its Reminders switch) to keep it chased";

/// Why an invoice with no payment link is never reminded.
pub const NEVER_SENT_FROM_NIGEL: &str =
    "no payment link — it was never sent from Nigel, so there may be no page to point at";

/// What one run did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderRunReport {
    /// The global switch as the run found it. A live run with it off looks at
    /// nothing; a dry run with it off previews what the first run would send.
    pub enabled: bool,
    pub dry_run: bool,
    pub reminders: Vec<Reminded>,
    /// Open invoices that would be in scope and are never mailed. Not a
    /// failure: nothing about them changes from one run to the next.
    pub skipped: Vec<Skipped>,
    /// The payment sync a live run does first. `None` on a dry run.
    pub sync: Option<SyncReport>,
    /// Why the saved reminder template cannot be used, when it cannot. The
    /// run still syncs payments, and every reminder due is reported unsent
    /// with this reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_problem: Option<String>,
    /// What the run has to say about how its emails were written, once each.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl ReminderRunReport {
    /// A reminder that was due and did not go, or went and was not recorded —
    /// what a scheduled job must see in the exit status.
    pub fn has_failures(&self) -> bool {
        self.reminders.iter().any(|r| r.state.is_failure())
    }
}

/// What a dry-run email prints for the invoice's page when no
/// `public_base_url` is configured to build the real link from.
pub const PREVIEW_PAGE_LINK: &str = "[the invoice's published page]";

/// One reminder: the saved template, or the built-in wording with the saved
/// reminder greeting filled for this client and the shared sign-off.
#[allow(clippy::too_many_arguments)]
fn reminder_message(
    invoice: &Invoice,
    summary: &MoneySummary,
    days_past_due: i64,
    page_url: &str,
    client: &Client,
    recipients: &Recipients,
    company: &str,
    wording: &ReminderWording,
    template: &SavedTemplate,
) -> Composed {
    reminder_email(
        template,
        &ReminderEmail {
            invoice,
            money: summary,
            days_past_due,
            company,
            client_name: &client.name,
            recipient_name: recipients.to_name.as_deref(),
            page_url,
            wording,
        },
    )
}

/// The subject line of a reminder.
pub fn reminder_subject(number: i64) -> String {
    format!("Reminder: invoice {number}")
}

/// What a run would do, against the payments already recorded: the same
/// selection, reported, with no sync, no email and no row. With the global
/// switch off it is what the first run after switching it on would send.
pub fn preview_reminders(
    conn: &Connection,
    today: &str,
    policy: &ReminderPolicy,
) -> Result<ReminderRunReport> {
    preview_reminder_emails(conn, today, policy, None)
}

/// [`preview_reminders`], with each email's link built on `public_base`.
pub fn preview_reminder_emails(
    conn: &Connection,
    today: &str,
    policy: &ReminderPolicy,
    public_base: Option<&str>,
) -> Result<ReminderRunReport> {
    run_reminders::<crate::invoicing::mailgun::MailgunClient, crate::invoicing::stripe::StripeClient>(
        conn,
        today,
        policy,
        Delivery::DryRun { public_base },
    )
}

/// What a run each day from `from` through `through` would send, going by the
/// payments already recorded. The days are run, in order, on `scratch`: a copy
/// of the books made here, so each day sees what the days before it would
/// have sent. Nothing is emailed, Stripe is not asked, and the books are not
/// touched. Books with reminders off are run as if turned on on `from`.
pub fn simulate_reminders(
    conn: &Connection,
    scratch: &std::path::Path,
    from: &str,
    through: &str,
    legacy: Option<&[i64]>,
) -> Result<Vec<(String, ReminderRunReport)>> {
    let from = parse_date(&validate_date(from, "from")?, "from")?;
    let through = parse_date(&validate_date(through, "through")?, "through")?;
    if through < from {
        return Err(NigelError::Invalid(format!(
            "--through {through} is before the first day, {from}."
        )));
    }
    let mut copy = crate::db::get_connection(scratch)?;
    {
        let backup = rusqlite::backup::Backup::new(conn, &mut copy)?;
        backup.run_to_completion(256, std::time::Duration::ZERO, None)?;
    }
    let from_text = from.format("%Y-%m-%d").to_string();
    let marked_before = finished_marks(&copy)?;
    switch_reminders_on(&copy, legacy, &from_text)?;
    let mut marked_on_turning_on = Vec::new();
    for invoice_id in finished_marks(&copy)?.into_keys() {
        if !marked_before.contains_key(&invoice_id) {
            let invoice = get_invoice(&copy, invoice_id)?;
            marked_on_turning_on.push(Skipped {
                invoice_id,
                number: invoice.number,
                client_name: get_client(&copy, invoice.client_id)?.name,
                reason: FINISHED,
            });
        }
    }

    let mut days = Vec::new();
    let mut day = from;
    while day <= through {
        let today = day.format("%Y-%m-%d").to_string();
        let policy = reminder_policy(&copy, legacy)?;
        let report = run_reminders(
            &copy,
            &today,
            &policy,
            Delivery::Send(&ReminderSenders {
                mailer: &Unsent,
                public_base: "https://simulated.invalid",
                gateway: &NoNewPayments,
            }),
        )?;
        days.push((today, report));
        day += Duration::days(1);
    }
    if let Some((_, first)) = days.first_mut() {
        first.skipped.splice(0..0, marked_on_turning_on);
    }
    Ok(days)
}

/// The mailer a simulation sends through: nothing leaves the machine.
struct Unsent;
impl Mailer for Unsent {
    fn send(&self, _mail: &OutgoingMail<'_>) -> Result<()> {
        Ok(())
    }
}

/// The gateway a simulation syncs against: no payment beyond those recorded.
struct NoNewPayments;
impl PaymentGateway for NoNewPayments {
    fn create_payment_link(
        &self,
        _invoice: &Invoice,
        _client: &Client,
    ) -> Result<crate::invoicing::gateway::PaymentLink> {
        Err(NigelError::Invalid(
            "a simulation creates no payment link".into(),
        ))
    }
    fn paid_sessions(&self, _link: &str) -> Result<Vec<crate::invoicing::gateway::PaidSession>> {
        Ok(Vec::new())
    }
    fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
        Err(NigelError::Invalid(
            "a simulation deactivates nothing".into(),
        ))
    }
}

/// Discharge every reminder offset now due.
///
/// An invoice is in scope when money is owed on it (stored status `sent`,
/// `partial` or `overdue`, with a balance), it has a due date, and both its own
/// switch and the global one are on. Paid, void and draft invoices are simply
/// never selected. An invoice with no payment link is listed as skipped and
/// never mailed — see [`sent_from_nigel`].
///
/// A live run first reconciles Stripe payments: a sync that fails as a whole
/// refuses the run, and an invoice whose own sync failed is reported unsent,
/// since its balance may be one the client has already paid.
///
/// Each email is claimed before it goes: the offset's row is written as
/// `sending` under `BEGIN IMMEDIATE`, after the rows are read again, so two
/// runs at once cannot both send it. A sent email turns the row `sent`. A send
/// Mailgun definitely refused releases the claim, so the next run retries; one
/// whose outcome is unknown keeps it, and is never sent again by a run. One
/// unsendable invoice does not stop the others.
pub fn run_reminders<M: Mailer, G: PaymentGateway>(
    conn: &Connection,
    today: &str,
    policy: &ReminderPolicy,
    delivery: Delivery<'_, M, G>,
) -> Result<ReminderRunReport> {
    let today_text = validate_date(today, "run")?;
    let today = parse_date(&today_text, "run")?;
    let mut report = ReminderRunReport {
        enabled: policy.enabled,
        dry_run: matches!(delivery, Delivery::DryRun { .. }),
        ..ReminderRunReport::default()
    };
    let (senders, preview_base) = match delivery {
        Delivery::DryRun { public_base } => (None, public_base),
        Delivery::Send(_) if !policy.enabled => return Ok(report),
        Delivery::Send(senders) => (Some(senders), None),
    };
    // Read once, before anything is sent: a saved greeting that fails its
    // check refuses the run rather than reach a client half-filled. A saved
    // template that fails holds back every reminder, and the sync still runs.
    let wording = ReminderWording::saved(conn)?;
    let template = match SavedTemplate::load(conn, EmailKind::Reminder) {
        Ok(template) => template,
        Err(e) => {
            report.template_problem = Some(e.to_string());
            SavedTemplate::default()
        }
    };
    let held_back = report.template_problem.as_deref().map(template_held_back);
    let company = crate::invoicing::wiring::company_name(conn);
    let unsynced: HashMap<i64, String> = match senders {
        Some(senders) => {
            // Fixed before anything is sent, so later runs pass over what this
            // one passes over.
            let marked_before = finished_marks(conn)?;
            policy.standing.record(conn, &policy.cadence, &today_text)?;
            for invoice_id in finished_marks(conn)?.into_keys() {
                if !marked_before.contains_key(&invoice_id) {
                    let invoice = get_invoice(conn, invoice_id)?;
                    report.skipped.push(Skipped {
                        invoice_id,
                        number: invoice.number,
                        client_name: get_client(conn, invoice.client_id)?.name,
                        reason: FINISHED,
                    });
                }
            }
            let sync = sync_all_report(conn, &today_text, senders.gateway).map_err(|e| {
                NigelError::Other(format!(
                    "the payment sync failed, so no reminder was sent: {e}"
                ))
            })?;
            let failed = sync
                .failures
                .iter()
                .map(|f| (f.number, f.message.clone()))
                .collect();
            report.sync = Some(sync);
            failed
        }
        None => HashMap::new(),
    };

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
        if policy.is_finished(invoice_id, due, today) {
            report.skipped.push(Skipped {
                invoice_id,
                number: invoice.number,
                client_name: get_client(conn, invoice.client_id)?.name,
                reason: FINISHED,
            });
            continue;
        }
        let published = published_day(&invoice);
        let rows = reminder_rows(conn, invoice_id)?;
        let plan = plan(invoice_id, due, published, today, policy, &rows);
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
            state: SendState::NothingToSend,
            email: None,
        };
        let days_past_due = (today - due).num_days();

        let Some(senders) = senders else {
            if let (Some(_), Some(reason)) = (plan.send, &held_back) {
                reminded.state = SendState::NotSent(reason.clone());
            } else if plan.send.is_some() {
                reminded.state = match require_recipients(conn, &client) {
                    Ok(recipients) => {
                        let page_url = preview_base
                            .map(|base| public_url(base, &invoice.token))
                            .unwrap_or_else(|| PREVIEW_PAGE_LINK.to_string());
                        let message = reminder_message(
                            &invoice,
                            &summary,
                            days_past_due,
                            &page_url,
                            &client,
                            &recipients,
                            &company,
                            &wording,
                            &template,
                        );
                        if let Some(note) = message.note {
                            push_once(&mut report.notes, note);
                        }
                        reminded.email = Some(PreviewEmail {
                            label: None,
                            role: PreviewRole::Client,
                            subject: message.subject,
                            body: message.body,
                            to: recipients.to,
                            cc: recipients.cc,
                            attachments: Vec::new(),
                        });
                        SendState::WouldSend
                    }
                    Err(e) => SendState::NotSent(e.to_string()),
                };
            }
            report.reminders.push(reminded);
            continue;
        };
        if let Some(message) = unsynced.get(&invoice.number) {
            reminded.state = SendState::NotSent(format!(
                "its payments could not be checked with Stripe, so the balance may be out of \
                 date: {message}"
            ));
            report.reminders.push(reminded);
            continue;
        }

        let Some(offset) = plan.send else {
            // Nothing to mail: the offsets fell behind one already sent, and
            // marking them passed is the whole job.
            if let Err(e) = record_superseded(conn, invoice_id, &today_text, &plan.supersede) {
                reminded.state = SendState::NotSent(e.to_string());
            }
            report.reminders.push(reminded);
            continue;
        };
        if let Some(reason) = &held_back {
            reminded.state = SendState::NotSent(reason.clone());
            report.reminders.push(reminded);
            continue;
        }
        let recipients = match require_recipients(conn, &client) {
            Ok(recipients) => recipients,
            Err(e) => {
                reminded.state = SendState::NotSent(e.to_string());
                report.reminders.push(reminded);
                continue;
            }
        };
        match claim(conn, invoice_id, offset, &today_text, |rows| {
            plan_for(conn, invoice_id, due, published, today, policy, rows)
        }) {
            Ok(true) => {}
            // Another run claimed it, or a payment landed, since the selection.
            Ok(false) => continue,
            Err(e) => {
                reminded.state = SendState::NotSent(e.to_string());
                report.reminders.push(reminded);
                continue;
            }
        }

        // Read again under the claim: the balance the email quotes is the one
        // the database holds now.
        let invoice = get_invoice(conn, invoice_id)?;
        let summary = MoneySummary::of(&invoice, paid_amount(conn, invoice_id)?);
        reminded.balance = summary.balance;
        let page_url = public_url(senders.public_base, &invoice.token);
        let message = reminder_message(
            &invoice,
            &summary,
            days_past_due,
            &page_url,
            &client,
            &recipients,
            &company,
            &wording,
            &template,
        );
        if let Some(note) = message.note.clone() {
            push_once(&mut report.notes, note);
        }
        let sent = senders.mailer.send(&OutgoingMail {
            to: &recipients.to,
            cc: &recipients.cc,
            subject: &message.subject,
            text: &message.body,
            attachments: &[],
        });
        reminded.state = match sent {
            Ok(()) => match mark_sent(conn, invoice_id, offset, &today_text, &plan.supersede) {
                Ok(()) => SendState::Sent,
                Err(e) => SendState::SentUnrecorded(e.to_string()),
            },
            Err(e) if definitely_not_sent(&e) => match release(conn, invoice_id, offset) {
                Ok(()) => SendState::NotSent(e.to_string()),
                Err(release_error) => SendState::Unconfirmed(format!(
                    "{e}; releasing its claim failed too ({release_error})"
                )),
            },
            Err(e) => SendState::Unconfirmed(e.to_string()),
        };
        report.reminders.push(reminded);
    }

    Ok(report)
}

/// Why a reminder due was not sent when the saved template cannot be used.
fn template_held_back(problem: &str) -> String {
    format!("the saved payment reminder template cannot be used ({problem}); fix it in Settings \u{2192} Emails")
}

fn push_once(notes: &mut Vec<String>, note: String) {
    if !notes.contains(&note) {
        notes.push(note);
    }
}

/// The email that tells the operator a run held reminders back because the
/// saved template cannot be used, or `None` when nothing was held back.
pub fn held_back_alert(
    report: &ReminderRunReport,
) -> Option<crate::invoicing::email_templates::OperatorAlert> {
    let problem = report.template_problem.as_deref()?;
    let items: Vec<String> = report
        .reminders
        .iter()
        .filter(|r| r.offset_days.is_some() && matches!(r.state, SendState::NotSent(_)))
        .map(|r| {
            format!(
                "#{} for {}, {} due {}",
                r.number,
                r.client_name,
                crate::invoicing::document::money(r.balance, &r.currency),
                r.due_date
            )
        })
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(
        crate::invoicing::email_templates::OperatorAlert::template_blocked(
            EmailKind::Reminder,
            "payment reminder(s)",
            &items,
            problem,
            "The next reminder run sends them once it is fixed.",
        ),
    )
}

/// Whether a failed send certainly left no email behind: Mailgun answered
/// with a refusal, the connection was never made, or the message could not be
/// built. Anything else — a timeout, a lost answer — may have been delivered.
fn definitely_not_sent(error: &NigelError) -> bool {
    matches!(error, NigelError::MailRefused(_) | NigelError::Invalid(_))
}

/// The plan for one invoice as the database stands, or `None` when it has
/// nothing to send any more.
fn plan_for(
    conn: &Connection,
    invoice_id: i64,
    due: NaiveDate,
    published: Option<NaiveDate>,
    today: NaiveDate,
    policy: &ReminderPolicy,
    rows: &[ReminderRow],
) -> Result<Option<Plan>> {
    let invoice = get_invoice(conn, invoice_id)?;
    let balance = MoneySummary::of(&invoice, paid_amount(conn, invoice_id)?).balance;
    if balance <= 0.0 || invoice.voided_at.is_some() || !reminders_enabled(conn, invoice_id)? {
        return Ok(None);
    }
    Ok(Some(plan(invoice_id, due, published, today, policy, rows)))
}

/// Claim `offset` under a write lock taken before the rows are read, so a
/// second run waits and then sees the claim. `decide` plans the invoice again
/// from the rows as they stand; the claim is made only when that plan still
/// sends `offset`, and `false` means another run or a payment got there first.
fn claim(
    conn: &Connection,
    invoice_id: i64,
    offset: i64,
    decided_on: &str,
    decide: impl FnOnce(&[ReminderRow]) -> Result<Option<Plan>>,
) -> Result<bool> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let claimed = (|| {
        let rows = reminder_rows(conn, invoice_id)?;
        let still_due = decide(&rows)?.is_some_and(|plan| plan.send == Some(offset));
        if still_due {
            conn.execute(
                "INSERT INTO invoice_reminders
                     (invoice_id, offset_days, decided_on, outcome, claimed_at)
                 VALUES (?1, ?2, ?3, 'sending', datetime('now'))",
                rusqlite::params![invoice_id, offset, decided_on],
            )?;
        }
        Ok(still_due)
    })();
    claimed
        .and_then(|still_due| {
            conn.execute_batch("COMMIT")?;
            Ok(still_due)
        })
        .inspect_err(|_| {
            let _ = conn.execute_batch("ROLLBACK");
        })
}

/// Turn a claim into a sent row, and mark the offsets it stood in for.
fn mark_sent(
    conn: &Connection,
    invoice_id: i64,
    offset: i64,
    decided_on: &str,
    superseded: &[i64],
) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE invoice_reminders SET outcome = 'sent', decided_on = ?3, claimed_at = NULL
          WHERE invoice_id = ?1 AND offset_days = ?2 AND outcome = 'sending'",
        rusqlite::params![invoice_id, offset, decided_on],
    )?;
    insert_superseded(&tx, invoice_id, decided_on, superseded)?;
    tx.commit()?;
    Ok(())
}

/// Give a claim back after a send that certainly did not go.
fn release(conn: &Connection, invoice_id: i64, offset: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM invoice_reminders
          WHERE invoice_id = ?1 AND offset_days = ?2 AND outcome = 'sending'",
        rusqlite::params![invoice_id, offset],
    )?;
    Ok(())
}

/// Whether this invoice went out through Nigel's own send.
///
/// A proxy, and the only one the database holds: nothing records that a page
/// was uploaded, and `published_at` is also set by the InvoiceShelf import,
/// which uploads nothing.
pub fn sent_from_nigel(invoice: &Invoice) -> bool {
    invoice.stripe_payment_link_url.is_some()
}

/// The day an invoice was sent, when the stored value reads as one.
fn published_day(invoice: &Invoice) -> Option<NaiveDate> {
    let published = invoice.published_at.as_deref()?;
    NaiveDate::parse_from_str(published.get(..10)?, "%Y-%m-%d").ok()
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

/// Mark offsets passed with no email of their own.
fn record_superseded(
    conn: &Connection,
    invoice_id: i64,
    decided_on: &str,
    offsets: &[i64],
) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    insert_superseded(&tx, invoice_id, decided_on, offsets)?;
    tx.commit()?;
    Ok(())
}

/// `INSERT OR IGNORE` because the unique key is the authority: a second writer
/// finds the row and adds nothing.
fn insert_superseded(
    conn: &Connection,
    invoice_id: i64,
    decided_on: &str,
    offsets: &[i64],
) -> Result<()> {
    for offset in offsets {
        conn.execute(
            "INSERT OR IGNORE INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
             VALUES (?1, ?2, ?3, 'superseded')",
            rusqlite::params![invoice_id, offset, decided_on],
        )?;
    }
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
    use crate::invoicing::render_text::render_reminder_text;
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
        /// Mailgun refuses: certainly nothing went.
        fail: bool,
        /// The answer is lost: whether anything went is unknown.
        lose_answer: bool,
    }
    impl Mailer for FakeMail {
        fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
            if self.fail {
                return Err(NigelError::MailRefused("mail down".into()));
            }
            if self.lose_answer {
                return Err(NigelError::Other("mailgun request: timed out".into()));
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

    /// A Stripe that answers every payment link with `sessions`, or fails
    /// for the links listed in `fail_for`.
    #[derive(Default)]
    struct FakeStripe {
        sessions: Vec<crate::invoicing::gateway::PaidSession>,
        fail_for: Vec<String>,
    }
    impl PaymentGateway for FakeStripe {
        fn create_payment_link(
            &self,
            _invoice: &Invoice,
            _client: &crate::models::Client,
        ) -> Result<crate::invoicing::gateway::PaymentLink> {
            unreachable!("a reminder run creates no payment link")
        }
        fn paid_sessions(
            &self,
            payment_link_id: &str,
        ) -> Result<Vec<crate::invoicing::gateway::PaidSession>> {
            if self.fail_for.iter().any(|id| id == payment_link_id) {
                return Err(NigelError::Other("stripe 503: unavailable".into()));
            }
            Ok(self.sessions.clone())
        }
        fn deactivate_payment_link(&self, _id: &str) -> Result<()> {
            unreachable!("a reminder run deactivates nothing")
        }
    }

    /// A cadence that does not repeat: `-3, +1, +7, +14, +30`.
    const DEFAULT_OFFSETS: [i64; 5] = crate::invoicing::cadence::FORMER_DEFAULT_OFFSETS;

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
        run_with(conn, today, policy, mail, &FakeStripe::default()).unwrap()
    }

    fn run_with<M: Mailer>(
        conn: &Connection,
        today: &str,
        policy: &ReminderPolicy,
        mail: &M,
        stripe: &FakeStripe,
    ) -> Result<ReminderRunReport> {
        run_reminders(
            conn,
            today,
            policy,
            Delivery::Send(&ReminderSenders {
                mailer: mail,
                public_base: BASE,
                gateway: stripe,
            }),
        )
    }

    fn rows(conn: &Connection, id: i64) -> Vec<(i64, ReminderOutcome)> {
        reminder_rows(conn, id)
            .unwrap()
            .into_iter()
            .map(|row| (row.offset_days, row.outcome))
            .collect()
    }

    use ReminderOutcome::{Sent, Superseded};

    /// A mailer that, while it sends, lets a second run loose on the same
    /// books through its own connection — two runs overlapping.
    struct Overlapping<'a> {
        db: &'a std::path::Path,
        mail: FakeMail,
        inner: FakeMail,
    }
    impl Mailer for Overlapping<'_> {
        fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
            let other = get_connection(self.db).unwrap();
            let report = run(&other, "2026-08-15", &default_policy(), &self.inner);
            assert!(!report.has_failures(), "{report:?}");
            self.mail.send(mail)
        }
    }

    #[test]
    fn two_overlapping_runs_send_one_email() {
        let (dir, conn) = test_conn();
        let id = seed(&conn);
        let mail = Overlapping {
            db: &dir.path().join("t.db"),
            mail: FakeMail::default(),
            inner: FakeMail::default(),
        };

        let report = run_with(
            &conn,
            "2026-08-15",
            &default_policy(),
            &mail,
            &FakeStripe::default(),
        )
        .unwrap();

        assert_eq!(report.reminders[0].state, SendState::Sent);
        assert_eq!(mail.mail.sent.borrow().len(), 1);
        assert!(
            mail.inner.sent.borrow().is_empty(),
            "the second run found the claim"
        );
        assert_eq!(rows(&conn, id), vec![(-3, Superseded), (1, Sent)]);
    }

    /// The window two overlapping runs can share: both planned from the same
    /// rows, and the other one claimed first. The claim plans again under the
    /// write lock and refuses, rather than trusting the plan it was handed.
    #[test]
    fn a_claim_made_on_a_stale_plan_finds_the_other_run_got_there_first() {
        let (dir, conn) = test_conn();
        let id = seed(&conn);
        let due = parse_date("2026-08-14", "due").unwrap();
        let today = parse_date("2026-08-15", "run").unwrap();
        let published = published_day(&get_invoice(&conn, id).unwrap());
        let policy = default_policy();
        let stale = plan(
            id,
            due,
            published,
            today,
            &policy,
            &reminder_rows(&conn, id).unwrap(),
        );
        assert_eq!(stale.send, Some(1));

        let other = get_connection(&dir.path().join("t.db")).unwrap();
        let first = claim(&other, id, 1, "2026-08-15", |rows| {
            plan_for(&other, id, due, published, today, &policy, rows)
        })
        .unwrap();
        let second = claim(&conn, id, 1, "2026-08-15", |rows| {
            plan_for(&conn, id, due, published, today, &policy, rows)
        })
        .unwrap();

        assert!(first);
        assert!(!second, "the re-read under the lock saw the claim");
        assert_eq!(rows(&conn, id), vec![(1, ReminderOutcome::Sending)]);
    }

    #[test]
    fn a_send_whose_record_fails_is_reported_once_as_sent_and_never_sent_again() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        conn.execute_batch(
            "CREATE TRIGGER refuse_the_mark BEFORE UPDATE ON invoice_reminders
             BEGIN SELECT RAISE(ABORT, 'database is locked'); END;",
        )
        .unwrap();
        let mail = FakeMail::default();

        let report = run(&conn, "2026-08-15", &default_policy(), &mail);

        let state = &report.reminders[0].state;
        assert!(
            matches!(state, SendState::SentUnrecorded(reason) if reason.contains("locked")),
            "{state:?}"
        );
        assert!(state.sent() && report.has_failures());
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(rows(&conn, id), vec![(1, ReminderOutcome::Sending)]);

        conn.execute_batch("DROP TRIGGER refuse_the_mark").unwrap();
        let again = run(&conn, "2026-08-16", &default_policy(), &mail);
        assert_eq!(mail.sent.borrow().len(), 1, "the claim holds it");
        assert!(!again.has_failures());
    }

    #[test]
    fn a_lost_mailgun_answer_keeps_the_claim_and_is_never_resent() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let lost = FakeMail {
            lose_answer: true,
            ..FakeMail::default()
        };

        let report = run(&conn, "2026-08-15", &default_policy(), &lost);

        assert!(matches!(
            report.reminders[0].state,
            SendState::Unconfirmed(_)
        ));
        assert!(report.has_failures());
        assert_eq!(rows(&conn, id), vec![(1, ReminderOutcome::Sending)]);

        let up = FakeMail::default();
        run(&conn, "2026-08-16", &default_policy(), &up);
        assert!(up.sent.borrow().is_empty());
        // The cadence carries on past it.
        run(&conn, "2026-08-21", &default_policy(), &up);
        assert_eq!(up.sent.borrow().len(), 1);
        let state = reminder_state(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            0.0,
            &default_policy(),
            "2026-08-21",
        )
        .unwrap();
        let held = state
            .history
            .iter()
            .find(|row| row.offset_days == 1)
            .unwrap();
        assert_eq!(held.outcome, ReminderOutcome::Sending);
    }

    #[test]
    fn a_live_run_checks_stripe_first_and_never_chases_a_paid_invoice() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let stripe = FakeStripe {
            sessions: vec![crate::invoicing::gateway::PaidSession {
                session_id: "cs_paid".into(),
                amount: 2400.0,
                paid_at: None,
            }],
            ..FakeStripe::default()
        };
        let mail = FakeMail::default();

        let report = run_with(&conn, "2026-09-30", &default_policy(), &mail, &stripe).unwrap();

        assert!(mail.sent.borrow().is_empty());
        assert!(report.reminders.is_empty());
        assert_eq!(report.sync.as_ref().unwrap().recorded, 1);
        assert_eq!(paid_amount(&conn, id).unwrap(), 2400.0);
    }

    #[test]
    fn an_invoice_whose_sync_failed_is_not_sent_and_the_rest_are() {
        let (_d, conn) = test_conn();
        let stuck = seed(&conn);
        let juniper =
            add_client(&conn, "Juniper Labs", Some("ap@juniper.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "Design sprint".into(),
            quantity: 1.0,
            unit_amount: 1200.0,
        }];
        let fine = create_invoice(
            &conn,
            juniper,
            "2026-07-15",
            Some("2026-08-14"),
            "USD",
            &items,
            None,
            None,
        )
        .unwrap();
        set_payment_link(
            &conn,
            fine,
            "plink_fine",
            "https://pay.example.test/plink_fine",
        )
        .unwrap();
        mark_published(&conn, fine, "2026-07-15").unwrap();
        let stripe = FakeStripe {
            fail_for: vec!["plink_test".into()],
            ..FakeStripe::default()
        };
        let mail = FakeMail::default();

        let report = run_with(&conn, "2026-08-15", &default_policy(), &mail, &stripe).unwrap();

        assert!(report.has_failures());
        let held = report
            .reminders
            .iter()
            .find(|r| r.invoice_id == stuck)
            .unwrap();
        assert!(
            matches!(&held.state, SendState::NotSent(reason) if reason.contains("Stripe")),
            "{held:?}"
        );
        assert!(rows(&conn, stuck).is_empty());
        assert_eq!(mail.sent.borrow().len(), 1);
        assert_eq!(mail.sent.borrow()[0].0, "ap@juniper.test");
    }

    #[test]
    fn a_sync_that_fails_as_a_whole_refuses_the_run() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let stripe = FakeStripe {
            fail_for: vec!["plink_test".into()],
            ..FakeStripe::default()
        };
        let mail = FakeMail::default();

        let err = run_with(&conn, "2026-08-15", &default_policy(), &mail, &stripe).unwrap_err();

        assert!(err.to_string().contains("no reminder was sent"), "{err}");
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());
    }

    #[test]
    fn a_late_sent_invoice_does_not_chase_days_before_it_was_sent() {
        let (_d, conn) = test_conn();
        let client = add_client(&conn, "Cedar Systems", Some("ap@cedar.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "Consulting".into(),
            quantity: 1.0,
            unit_amount: 2400.0,
        }];
        let id = create_invoice(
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
        set_payment_link(
            &conn,
            id,
            "plink_late",
            "https://pay.example.test/plink_late",
        )
        .unwrap();
        mark_published(&conn, id, "2026-08-29").unwrap();
        let mail = FakeMail::default();

        let report = run(&conn, "2026-08-30", &default_policy(), &mail);

        assert!(mail.sent.borrow().is_empty(), "nothing the morning after");
        assert_eq!(report.reminders[0].state, SendState::NothingToSend);
        assert_eq!(
            rows(&conn, id),
            vec![
                (-3, Superseded),
                (1, Superseded),
                (7, Superseded),
                (14, Superseded)
            ]
        );
        let state = reminder_state(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            0.0,
            &default_policy(),
            "2026-08-30",
        )
        .unwrap();
        assert_eq!(pending(&state), vec![(30, "2026-09-13")]);

        run(&conn, "2026-09-13", &default_policy(), &mail);
        assert_eq!(mail.sent.borrow().len(), 1);
    }

    #[test]
    fn a_dry_run_with_the_switch_off_previews_the_first_run() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);

        let report = preview_reminders(
            &conn,
            "2026-09-30",
            &ReminderPolicy::new(false, &DEFAULT_OFFSETS),
        )
        .unwrap();

        assert!(!report.enabled && report.dry_run);
        assert_eq!(report.reminders.len(), 1);
        assert_eq!(report.reminders[0].state, SendState::WouldSend);
        assert_eq!(report.reminders[0].offset_days, Some(30));
        assert!(report.sync.is_none(), "a preview syncs nothing");
        assert!(rows(&conn, id).is_empty());
    }

    #[test]
    fn the_global_switch_belongs_to_the_books_it_was_turned_on_in() {
        let (_a, opted_in) = test_conn();
        let (_b, other) = test_conn();
        assert!(!reminders_switched_on(&opted_in).unwrap(), "off by default");

        switch_reminders_on(&opted_in, None, "2026-08-01").unwrap();

        assert!(
            reminder_policy(&opted_in, Some(&DEFAULT_OFFSETS))
                .unwrap()
                .enabled
        );
        assert!(
            !reminder_policy(&other, Some(&DEFAULT_OFFSETS))
                .unwrap()
                .enabled
        );
        switch_reminders_off(&opted_in).unwrap();
        assert!(!reminders_switched_on(&opted_in).unwrap());
    }

    #[test]
    fn a_policy_holds_its_offsets_ascending_and_distinct() {
        assert_eq!(
            on(&[7, -3, 7, 1]).cadence().offsets_through(100),
            vec![-3, 1, 7]
        );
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
        assert_eq!(report.reminders[0].state, SendState::Sent);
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
    fn the_greeting_quotes_the_remainder_after_a_partial_payment_and_the_due_status() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        record_payment(&conn, id, 1000.0, "2026-08-18", "ach", None, "2026-08-18").unwrap();
        save_wording(&conn, "Hi ${firstName}, ${amountDue} is ${dueStatus}.", "");
        let mail = FakeMail::default();

        run(&conn, "2026-08-21", &default_policy(), &mail);

        let body = mail.sent.borrow()[0].2.clone();
        assert!(
            body.starts_with("Hi Cedar Systems, $1,400.00 is 7 days overdue.\n\n"),
            "{body}"
        );
    }

    #[test]
    fn a_saved_sign_off_that_fails_its_check_refuses_the_run_before_any_email() {
        let (_d, conn) = test_conn();
        seed(&conn);
        save_wording(&conn, "", "Thanks, ${companyName");
        let mail = FakeMail::default();
        let err = run_with(
            &conn,
            "2026-08-16",
            &default_policy(),
            &mail,
            &FakeStripe::default(),
        )
        .unwrap_err();
        assert!(
            err.to_string().starts_with("The saved email sign-off: "),
            "{err}"
        );
        assert!(mail.sent.borrow().is_empty());
    }

    #[test]
    fn a_saved_template_writes_the_reminder_and_its_dry_run() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        crate::invoicing::email_templates::save(
            &conn,
            EmailKind::Reminder,
            "Invoice ${invoiceNumber} is ${dueStatus}",
            "Hi ${firstName}, ${amountDue} is ${dueStatus}.\n\nPay: ${payLink}",
        )
        .unwrap();
        let token = get_invoice(&conn, id).unwrap().token;
        let report =
            preview_reminder_emails(&conn, "2026-08-16", &default_policy(), Some(BASE)).unwrap();
        let email = report.reminders[0].email.clone().unwrap();
        let mail = FakeMail::default();
        run(&conn, "2026-08-16", &default_policy(), &mail);
        let (_, subject, body) = mail.sent.borrow()[0].clone();
        assert_eq!(subject, email.subject);
        assert_eq!(body, email.body);
        assert!(
            subject.starts_with("Invoice ") && subject.contains(" is "),
            "{subject}"
        );
        assert!(body.starts_with("Hi Cedar Systems, "), "{body}");
        assert!(
            body.ends_with(&format!("Pay: {BASE}/{token}/index.html")),
            "{body}"
        );
    }

    #[test]
    fn a_saved_template_that_fails_its_check_holds_back_every_reminder_and_still_syncs() {
        let (_d, conn) = test_conn();
        seed(&conn);
        let key = EmailKind::Reminder.metadata_key(crate::invoicing::email_templates::Part::Body);
        crate::db::set_metadata(&conn, &key, "No link at all").unwrap();
        let mail = FakeMail::default();
        let report = run_with(
            &conn,
            "2026-08-16",
            &default_policy(),
            &mail,
            &FakeStripe::default(),
        )
        .expect("a bad template does not stop the run");
        assert!(mail.sent.borrow().is_empty(), "no client was emailed");
        let sync = report.sync.as_ref().expect("the payment sync still ran");
        assert_eq!(sync.invoices_checked, 1);
        assert!(report
            .template_problem
            .as_deref()
            .unwrap()
            .contains("${payLink}"));
        let [reminded] = &report.reminders[..] else {
            panic!("{:?}", report.reminders)
        };
        assert!(
            matches!(&reminded.state, SendState::NotSent(why) if why.contains("Settings \u{2192} Emails")),
            "{:?}",
            reminded.state
        );
        assert!(
            report.has_failures(),
            "a scheduled job sees it in the exit status"
        );

        let alert = held_back_alert(&report).expect("the operator is told");
        assert!(
            alert.subject.contains("1 payment reminder(s) not sent"),
            "{}",
            alert.subject
        );
        assert!(
            alert.text.contains("#1248 for Cedar Systems"),
            "{}",
            alert.text
        );
        assert!(alert.text.contains("${payLink}"), "{}", alert.text);
        let operator = FakeMail::default();
        let alert_on = |day: &str| {
            crate::notices::send_alert(
                &conn,
                &crate::notices::Outlet::Mail {
                    to: "owner@initech.example",
                    mailer: &operator,
                },
                &alert,
                day,
            )
        };
        assert_eq!(
            alert_on("2026-08-15"),
            crate::notices::AlertOutcome::Sent("owner@initech.example".into())
        );
        assert_eq!(operator.sent.borrow()[0].0, "owner@initech.example");
        assert_eq!(
            alert_on("2026-08-15"),
            crate::notices::AlertOutcome::AlreadySent,
            "an hourly timer or a rerun the same day does not repeat it"
        );
        assert_eq!(operator.sent.borrow().len(), 1);
        assert_eq!(
            alert_on("2026-08-16"),
            crate::notices::AlertOutcome::Sent("owner@initech.example".into()),
            "the next day it is sent again while the template is still broken"
        );
        assert_eq!(operator.sent.borrow().len(), 2);

        crate::invoicing::email_templates::reset(&conn, EmailKind::Reminder).unwrap();
        let report = run(&conn, "2026-08-16", &default_policy(), &mail);
        assert!(
            report.reminders.iter().any(|r| r.state.sent()),
            "nothing was claimed, so the next run sends it once fixed"
        );
        assert!(held_back_alert(&report).is_none());
    }

    #[test]
    fn a_dry_run_with_a_bad_template_shows_what_it_holds_back() {
        let (_d, conn) = test_conn();
        seed(&conn);
        let key = EmailKind::Reminder.metadata_key(crate::invoicing::email_templates::Part::Body);
        crate::db::set_metadata(&conn, &key, "No link at all").unwrap();
        let report =
            preview_reminder_emails(&conn, "2026-08-16", &default_policy(), Some(BASE)).unwrap();
        assert!(report.template_problem.is_some());
        assert!(report
            .reminders
            .iter()
            .all(|r| r.offset_days.is_none() || matches!(r.state, SendState::NotSent(_))));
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
    fn the_per_invoice_switch_stops_it_and_resumes_from_the_day_it_is_turned_back_on() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let mail = FakeMail::default();
        assert!(reminders_enabled(&conn, id).unwrap(), "on by default");

        set_reminders_enabled(&conn, id, false, "2026-08-01").unwrap();
        let off = run(&conn, "2026-08-15", &default_policy(), &mail);
        assert!(off.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());

        set_reminders_enabled(&conn, id, true, "2026-08-22").unwrap();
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
            set_reminders_enabled(&conn, 99, false, "2026-08-01"),
            Err(NigelError::NotFound(_))
        ));
        assert!(matches!(
            reminders_enabled(&conn, 99),
            Err(NigelError::NotFound(_))
        ));
    }

    #[test]
    fn a_live_run_with_the_global_switch_off_looks_at_nothing() {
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
        set_reminders_enabled(&conn, conn.last_insert_rowid(), false, "2026-08-01").unwrap();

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
        let policy = reminder_policy(&conn, Some(&DEFAULT_OFFSETS)).unwrap();
        let mail = FakeMail::default();

        let report = run(&conn, "2026-09-30", &policy, &mail);

        assert!(!report.enabled);
        assert!(report.reminders.is_empty());
        assert!(mail.sent.borrow().is_empty());
        assert!(rows(&conn, id).is_empty());
        // Switching it on is what starts the cadence, on the default offsets.
        switch_reminders_on(&conn, None, "2026-08-01").unwrap();
        run(
            &conn,
            "2026-09-30",
            &reminder_policy(&conn, Some(&DEFAULT_OFFSETS)).unwrap(),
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
                report.reminders[0].state,
                SendState::NotSent("client 'Cedar Systems' has no email".into())
            );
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
        assert_eq!(
            report.reminders[0].state,
            SendState::NotSent("mail down".into())
        );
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
        assert_eq!(report.reminders[0].state, SendState::WouldSend);
        assert!(rows(&conn, id).is_empty());

        // And the real run afterwards still has everything to do.
        let mail = FakeMail::default();
        run(&conn, "2026-09-01", &default_policy(), &mail);
        assert_eq!(mail.sent.borrow().len(), 1);
    }

    fn save_wording(conn: &Connection, greeting: &str, sign_off: &str) {
        use crate::invoicing::greeting::{REMINDER_GREETING_KEY, SIGN_OFF_KEY};
        crate::db::set_metadata(conn, REMINDER_GREETING_KEY, greeting).unwrap();
        crate::db::set_metadata(conn, SIGN_OFF_KEY, sign_off).unwrap();
        crate::db::set_metadata(conn, "company_name", "Initech").unwrap();
    }

    #[test]
    fn with_nothing_saved_the_reminder_is_the_bare_text() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        let invoice = get_invoice(&conn, id).unwrap();
        let mail = FakeMail::default();

        run(&conn, "2026-08-16", &default_policy(), &mail);

        let body = mail.sent.borrow()[0].2.clone();
        assert_eq!(
            body,
            render_reminder_text(
                &invoice,
                &MoneySummary::of(&invoice, 0.0),
                2,
                &public_url(BASE, &invoice.token),
                None,
            )
        );
    }

    #[test]
    fn a_sent_reminder_carries_the_saved_greeting_and_sign_off_filled_for_the_client() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        save_wording(
            &conn,
            "Hi ${firstName}, invoice ${invoiceNumber} is ${daysOverdue} days late.",
            "Thanks,\n${companyName}",
        );
        let number = get_invoice(&conn, id).unwrap().number;
        let mail = FakeMail::default();

        run(&conn, "2026-08-16", &default_policy(), &mail);

        let body = mail.sent.borrow()[0].2.clone();
        // The seeded client has a billing address and no contact name, so the
        // greeting falls back to the client's own name.
        assert!(
            body.starts_with(&format!(
                "Hi Cedar Systems, invoice {number} is 2 days late.\n\nInvoice {number} was due"
            )),
            "got: {body}"
        );
        assert!(
            body.ends_with("If you've already paid, please ignore this.\n\nThanks,\nInitech"),
            "got: {body}"
        );
    }

    #[test]
    fn a_named_billing_contact_is_greeted_by_first_name_and_days_overdue_is_zero_before_due() {
        let (_d, conn) = test_conn();
        let id = seed_with(&conn, None, Some("2026-08-14"));
        let client_id = get_invoice(&conn, id).unwrap().client_id;
        crate::invoicing::clients::set_contacts(
            &conn,
            client_id,
            &[crate::invoicing::clients::NewContact {
                email: "pat@cedar.test".into(),
                name: Some("Pat Example".into()),
                title: None,
                is_billing: true,
            }],
        )
        .unwrap();
        save_wording(&conn, "Hi ${firstName} (${daysOverdue}),", "");

        let report = preview_reminders(&conn, "2026-08-11", &default_policy()).unwrap();

        let email = report.reminders[0].email.as_ref().unwrap();
        assert!(email.body.starts_with("Hi Pat (0),\n\n"), "{}", email.body);
        assert!(
            email.body.ends_with("please ignore this."),
            "an empty sign-off adds nothing: {}",
            email.body
        );
    }

    #[test]
    fn a_dry_run_carries_the_email_a_live_run_would_send() {
        let (_d, conn) = test_conn();
        let id = seed(&conn);
        save_wording(&conn, "Hi ${firstName},", "Thanks,\nInitech");
        let token = get_invoice(&conn, id).unwrap().token;

        let report =
            preview_reminder_emails(&conn, "2026-08-16", &default_policy(), Some(BASE)).unwrap();
        let email = report.reminders[0].email.clone().unwrap();
        assert!(rows(&conn, id).is_empty(), "a preview records nothing");

        let mail = FakeMail::default();
        run(&conn, "2026-08-16", &default_policy(), &mail);
        let (to, subject, body) = mail.sent.borrow()[0].clone();
        assert_eq!(email.to, to);
        assert_eq!(email.subject, subject);
        assert_eq!(email.body, body);
        assert!(
            body.contains(&format!("{BASE}/{token}/index.html")),
            "{body}"
        );

        // With no base URL known, the link is a marked stand-in.
        let report = preview_reminders(&conn, "2026-09-30", &default_policy()).unwrap();
        let body = &report.reminders[0].email.as_ref().unwrap().body;
        assert!(
            body.contains(&format!("Pay now: {PREVIEW_PAGE_LINK}")),
            "{body}"
        );
    }

    #[test]
    fn a_saved_greeting_that_fails_its_check_refuses_the_run_before_any_email() {
        let (_d, conn) = test_conn();
        seed(&conn);
        save_wording(&conn, "Hi ${frstName},", "");
        let mail = FakeMail::default();
        let err = run_reminders(
            &conn,
            "2026-08-16",
            &default_policy(),
            Delivery::Send(&ReminderSenders {
                mailer: &mail,
                public_base: BASE,
                gateway: &FakeStripe::default(),
            }),
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("The saved reminder email greeting: "),
            "{err}"
        );
        assert!(mail.sent.borrow().is_empty());
        assert!(preview_reminders(&conn, "2026-08-16", &default_policy()).is_err());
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

        set_reminders_enabled(&conn, id, false, "2026-08-01").unwrap();
        let invoice_off = state(&conn, id, &default_policy(), today);
        assert_eq!(invoice_off.stopped, Some(ReminderStop::InvoiceOff));
        assert!(!invoice_off.enabled);
        assert!(invoice_off.pending.is_empty());
        set_reminders_enabled(&conn, id, true, "2026-08-01").unwrap();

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
        set_reminders_enabled(&conn, id, false, "2026-08-01").unwrap();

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
                "then": null,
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
