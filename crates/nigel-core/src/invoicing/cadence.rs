//! The payment-reminder cadence: when, relative to an invoice's due date, a
//! reminder goes out.
//!
//! A cadence has four parts: days **before** the due date, days **after** it,
//! an optional interval to **repeat** at after the last "after" day, and an
//! optional **stop**, in days overdue, past which the repeats end. Each books
//! file keeps its own in `metadata.reminder_cadence`, beside the switch in
//! `metadata.reminders_enabled`.
//!
//! The engine works in offsets — days from the due date, negative before it —
//! because `invoice_reminders` is keyed on them. A repeating cadence is an
//! endless list of offsets, so it is only ever read up to a bound.
//!
//! **A change never sends a step late.** Books that have sent reminders keep
//! the cadence they last ran under in `metadata.reminder_cadence_applied`.
//! Whenever the cadence in effect differs from it — saved in the books,
//! settings.json edited, a default moved — or reminders are turned back on,
//! the day is recorded in `metadata.reminder_cadence_since`, and a step that
//! fell before that day is passed over rather than sent. Books that have never
//! sent a reminder have nothing to protect, and their first run catches each
//! overdue invoice up with one email.

use std::collections::BTreeSet;

use chrono::NaiveDate;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::error::{NigelError, Result};

/// The most days any part of a cadence may name.
pub const MAX_DAYS: i64 = 365;

/// The metadata key that holds the saved cadence, as JSON.
const CADENCE_KEY: &str = "reminder_cadence";

/// The metadata key that holds the day the cadence in effect took effect.
const SINCE_KEY: &str = "reminder_cadence_since";

/// The metadata key that holds the cadence these books last ran under, as
/// JSON: what the cadence in effect is compared with.
const APPLIED_KEY: &str = "reminder_cadence_applied";

/// The metadata key that holds the invoices [`FINISHED_STAYS_FINISHED`] keeps
/// from being reminded again, as a JSON array of invoice ids.
const FINISHED_KEY: &str = "reminder_cadence_finished";

/// Whether an invoice that had every step of a cadence that does not repeat
/// stays finished when a cadence that repeats takes over. `true` leaves it
/// alone; `false` restarts it at the new cadence's next step.
pub const FINISHED_STAYS_FINISHED: bool = true;

/// `-3, +1, +7, +14, +30`: the cadence books with reminder history and no
/// recorded cadence ran under, and the value a settings.json carries in
/// `reminder_offsets` whether or not anyone chose it — so finding it there
/// says nothing about what the operator chose.
pub const FORMER_DEFAULT_OFFSETS: [i64; 5] = [-3, 1, 7, 14, 30];

/// When reminders go out, relative to the due date.
///
/// Days are held as signed integers so a refusal can name the value that was
/// sent; [`Cadence::validate`] is what keeps them positive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cadence {
    /// Days before the due date, smallest first.
    #[serde(default)]
    pub before: Vec<i64>,
    /// Days after the due date, smallest first.
    #[serde(default)]
    pub after: Vec<i64>,
    /// Repeat this many days apart after the last "after" day — or after the
    /// due date when there is none. `None` sends nothing past the last step.
    #[serde(default)]
    pub every: Option<i64>,
    /// Repeats end once an invoice is this many days overdue. `None` repeats
    /// until the invoice is paid.
    #[serde(default)]
    pub stop_after_days: Option<i64>,
}

impl Default for Cadence {
    /// Three days before, seven days after, then every week until paid.
    fn default() -> Self {
        Self {
            before: vec![3],
            after: vec![7],
            every: Some(7),
            stop_after_days: None,
        }
    }
}

/// Where the cadence in effect came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadenceSource {
    /// Saved in these books.
    Books,
    /// `reminder_offsets` in settings.json, read until one is saved in the
    /// books. Deprecated.
    Settings,
    /// Nothing saved anywhere: [`Cadence::default`].
    Default,
}

impl Cadence {
    /// A cadence from `settings.json`'s `reminder_offsets`: negative offsets
    /// are days before, the rest days after, and nothing repeats. Not
    /// validated — it is read as the operator wrote it, `0` (the due date
    /// itself) included.
    pub fn from_offsets(offsets: &[i64]) -> Self {
        let mut before: Vec<i64> = offsets.iter().filter(|o| **o < 0).map(|o| -o).collect();
        let mut after: Vec<i64> = offsets.iter().copied().filter(|o| *o >= 0).collect();
        before.sort_unstable();
        before.dedup();
        after.sort_unstable();
        after.dedup();
        Self {
            before,
            after,
            every: None,
            stop_after_days: None,
        }
    }

    /// Refuse what cannot be a cadence: a day before outside 1–365, a day
    /// after outside 0–365 (0 is the due date itself), a day listed twice, a
    /// repeat under a day, a stop without a repeat or before the first repeat,
    /// or nothing at all.
    pub fn validate(&self) -> Result<()> {
        let invalid = |message: String| Err(NigelError::Invalid(message));
        for (days, side, least) in [(&self.before, "before", 1), (&self.after, "after", 0)] {
            for (i, day) in days.iter().enumerate() {
                if !(least..=MAX_DAYS).contains(day) {
                    return invalid(format!(
                        "Days {side} the due date must be whole days from {least} to \
                         {MAX_DAYS}; {day} is not."
                    ));
                }
                if days[..i].contains(day) {
                    return invalid(format!(
                        "{} {side} the due date is listed twice.",
                        day_count(*day)
                    ));
                }
            }
        }
        if let Some(every) = self.every {
            if !(1..=MAX_DAYS).contains(&every) {
                return invalid(format!(
                    "Reminders repeat every 1 to {MAX_DAYS} days; {every} is not."
                ));
            }
        }
        if let Some(stop) = self.stop_after_days {
            if self.every.is_none() {
                return invalid(
                    "A stop applies to repeating reminders: set how often they repeat, or \
                     repeat until paid."
                        .to_string(),
                );
            }
            if !(1..=MAX_DAYS).contains(&stop) {
                return invalid(format!(
                    "Repeats stop between 1 and {MAX_DAYS} days overdue; {stop} is not."
                ));
            }
            let first = self.repeat_base() + self.every.unwrap_or(0);
            if stop < first {
                return invalid(format!(
                    "The first repeat falls {} overdue, so a stop at {} allows none. Make the \
                     stop {first} days or later.",
                    day_count(first),
                    day_count(stop)
                ));
            }
        }
        if self.before.is_empty() && self.after.is_empty() && self.every.is_none() {
            return invalid(
                "A cadence needs at least one reminder: a day before or after the due date, or \
                 a repeat."
                    .to_string(),
            );
        }
        Ok(())
    }

    /// The same cadence with each list in ascending order.
    fn normalized(mut self) -> Self {
        self.before.sort_unstable();
        self.after.sort_unstable();
        self
    }

    /// Whether the cadence goes on past its last listed day.
    pub fn repeats(&self) -> bool {
        self.every.is_some()
    }

    /// The offset the repeats count from: the last "after" day, or the due date.
    fn repeat_base(&self) -> i64 {
        self.after.iter().copied().max().unwrap_or(0).max(0)
    }

    /// The listed offsets, ascending and distinct.
    fn listed(&self) -> Vec<i64> {
        let mut offsets: Vec<i64> = self
            .before
            .iter()
            .map(|d| -d)
            .chain(self.after.iter().copied())
            .collect();
        offsets.sort_unstable();
        offsets.dedup();
        offsets
    }

    /// Every offset up to and including `max`, ascending.
    pub fn offsets_through(&self, max: i64) -> Vec<i64> {
        let mut offsets: Vec<i64> = self.listed().into_iter().filter(|o| *o <= max).collect();
        if let Some(every) = self.every.filter(|every| *every > 0) {
            let end = self.stop_after_days.map_or(max, |stop| stop.min(max));
            let mut next = self.repeat_base() + every;
            while next <= end {
                offsets.push(next);
                next += every;
            }
        }
        offsets
    }

    /// The offsets after `from`: every listed one, and at most `repeats` of the
    /// repeating ones. The second value is whether the cadence goes on past the
    /// last one returned.
    pub fn upcoming(&self, from: i64, repeats: usize) -> (Vec<i64>, bool) {
        let listed: Vec<i64> = self.listed().into_iter().filter(|o| *o > from).collect();
        let Some(every) = self.every.filter(|every| *every > 0) else {
            return (listed, false);
        };
        let mut offsets = listed;
        let mut next = self.repeat_base() + every;
        if next <= from {
            next += (from - next) / every * every + every;
        }
        let in_range = |offset: i64| self.stop_after_days.is_none_or(|stop| offset <= stop);
        let mut taken = 0;
        while taken < repeats && in_range(next) {
            offsets.push(next);
            next += every;
            taken += 1;
        }
        (offsets, in_range(next))
    }

    /// How often the repeats go, and until when: `every week until paid`.
    pub fn repeat_phrase(&self) -> Option<String> {
        let every = self.every?;
        Some(format!(
            "{} {}",
            interval_phrase(every),
            self.until_phrase()
        ))
    }

    /// `until paid`, `until 90 days overdue`.
    fn until_phrase(&self) -> String {
        match self.stop_after_days {
            Some(stop) => format!("until {} overdue", day_count(stop)),
            None => "until paid".to_string(),
        }
    }

    /// The cadence in a sentence: `3 days before, 7 days after, then every
    /// week until paid`.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.before.is_empty() {
            let mut days = self.before.clone();
            days.sort_unstable_by(|a, b| b.cmp(a));
            parts.push(format!("{} before", day_list(&days)));
        }
        if self.after.contains(&0) {
            parts.push("on the due date".to_string());
        }
        let mut after: Vec<i64> = self.after.iter().copied().filter(|d| *d > 0).collect();
        after.sort_unstable();
        if !after.is_empty() {
            parts.push(format!("{} after", day_list(&after)));
        }
        match self.every {
            Some(every) => {
                let from = if after.is_empty() {
                    " after the due date"
                } else {
                    ""
                };
                parts.push(format!(
                    "then {}{from} {}",
                    interval_phrase(every),
                    self.until_phrase()
                ));
                parts.join(", ")
            }
            None if parts.is_empty() => "no reminders".to_string(),
            None => format!("{}, and no more after that", join_and(&parts)),
        }
    }
}

/// `every day`, `every week`, `every 2 weeks`, `every 10 days`.
fn interval_phrase(every: i64) -> String {
    match every {
        1 => "every day".to_string(),
        7 => "every week".to_string(),
        n if n > 0 && n % 7 == 0 => format!("every {} weeks", n / 7),
        n => format!("every {n} days"),
    }
}

/// `1 day`, `3 days`.
fn day_count(days: i64) -> String {
    if days == 1 {
        "1 day".to_string()
    } else {
        format!("{days} days")
    }
}

/// `3 days`, `7 and 3 days`, `1, 7 and 14 days`.
fn day_list(days: &[i64]) -> String {
    let unit = if days == [1] { "day" } else { "days" };
    let numbers: Vec<String> = days.iter().map(i64::to_string).collect();
    format!("{} {unit}", join_and(&numbers))
}

/// `a`, `a and b`, `a, b and c`.
fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Which steps a run may no longer send because they fell before the cadence
/// in effect was adopted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassOver {
    /// Nothing is passed over: these books have never sent a reminder, or have
    /// run under one cadence from the start.
    Nothing,
    /// Steps before this day are passed over: the cadence in effect took
    /// effect then.
    Before(NaiveDate),
    /// Steps before the day of the run are passed over: the cadence in effect
    /// is not the one these books last ran under, or reminders are being
    /// turned back on. A live run records the day it ran.
    BeforeToday,
}

impl PassOver {
    /// The first day a step may be sent on, for a run on `today`.
    pub fn first_day(self, today: NaiveDate) -> Option<NaiveDate> {
        match self {
            Self::Nothing => None,
            Self::Before(day) => Some(day),
            Self::BeforeToday => Some(today),
        }
    }
}

/// A cadence stored as JSON in the books, read without failing: a value this
/// version cannot read is reported, never fatal, so a save can replace it.
enum Stored {
    Absent,
    Readable(Cadence),
    Unreadable(String),
}

fn stored(conn: &Connection, key: &str) -> Result<Stored> {
    Ok(match crate::db::read_metadata(conn, key)? {
        None => Stored::Absent,
        Some(json) => match serde_json::from_str(&json) {
            Ok(cadence) => Stored::Readable(cadence),
            Err(e) => Stored::Unreadable(e.to_string()),
        },
    })
}

fn unreadable(e: &str) -> NigelError {
    NigelError::Other(format!(
        "the reminder cadence saved in these books cannot be read ({e}); save one to replace it"
    ))
}

/// The cadence saved in these books, if any.
pub fn saved_cadence(conn: &Connection) -> Result<Option<Cadence>> {
    match stored(conn, CADENCE_KEY)? {
        Stored::Absent => Ok(None),
        Stored::Readable(cadence) => Ok(Some(cadence)),
        Stored::Unreadable(e) => Err(unreadable(&e)),
    }
}

/// The cadence these books run under, and where it came from: the one saved
/// in the books, else `legacy` — settings.json's `reminder_offsets` — else the
/// default. A saved cadence this version cannot read is an error: a run
/// refuses rather than guess.
pub fn resolve_cadence(
    conn: &Connection,
    legacy: Option<&[i64]>,
) -> Result<(Cadence, CadenceSource)> {
    if let Some(cadence) = saved_cadence(conn)? {
        return Ok((cadence, CadenceSource::Books));
    }
    Ok(unsaved_cadence(legacy))
}

/// [`resolve_cadence`] for a screen: a saved cadence this version cannot read
/// is shown as the one that would apply without it, with a sentence saying so.
pub fn resolve_cadence_for_display(
    conn: &Connection,
    legacy: Option<&[i64]>,
) -> Result<(Cadence, CadenceSource, Option<String>)> {
    Ok(match stored(conn, CADENCE_KEY)? {
        Stored::Readable(cadence) => (cadence, CadenceSource::Books, None),
        Stored::Absent => {
            let (cadence, source) = unsaved_cadence(legacy);
            (cadence, source, None)
        }
        Stored::Unreadable(e) => {
            let (cadence, source) = unsaved_cadence(legacy);
            (cadence, source, Some(unreadable(&e).to_string()))
        }
    })
}

fn unsaved_cadence(legacy: Option<&[i64]>) -> (Cadence, CadenceSource) {
    match legacy {
        Some(offsets) => (Cadence::from_offsets(offsets), CadenceSource::Settings),
        None => (Cadence::default(), CadenceSource::Default),
    }
}

/// The cadence books ran under before they recorded one: settings.json's
/// `reminder_offsets`, else the default those offsets had.
pub fn former_cadence(legacy: Option<&[i64]>) -> Cadence {
    Cadence::from_offsets(legacy.unwrap_or(&FORMER_DEFAULT_OFFSETS))
}

/// Validate and save a cadence for these books on `today`, and hand back
/// what was stored. A saved cadence this version cannot read is replaced.
/// For books that have sent reminders, a cadence that differs from the one
/// they last ran under takes effect `today`: steps that fell before it are
/// passed over. Saving the same cadence again changes nothing.
pub fn save_cadence(
    conn: &Connection,
    cadence: Cadence,
    legacy: Option<&[i64]>,
    today: &str,
) -> Result<Cadence> {
    cadence.validate()?;
    let cadence = cadence.normalized();
    let today = crate::invoicing::invoices::validate_date(today, "today")?;
    let json = serde_json::to_string(&cadence).map_err(|e| NigelError::Other(e.to_string()))?;
    let tx = conn.unchecked_transaction()?;
    crate::db::set_metadata(&tx, CADENCE_KEY, &json)?;
    let standing = Standing::of(&tx, &cadence, &former_cadence(legacy), Adopting::Running)?;
    standing.record(&tx, &cadence, &today)?;
    tx.commit()?;
    Ok(cadence)
}

/// What is being done when the books' standing is read: a run, or reminders
/// being turned on, which passes over what fell while they were off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adopting {
    Running,
    TurningOn,
}

/// How these books stand with the cadence in effect: what a run passes over,
/// which invoices are finished, and what a live run records so later runs
/// agree with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub pass_over: PassOver,
    /// Invoices not reminded again: see [`FINISHED_STAYS_FINISHED`].
    pub finished: BTreeSet<i64>,
    /// Whether the cadence in effect is not the one recorded as applied.
    record_applied: bool,
}

impl Standing {
    /// Nothing passed over and nothing finished.
    pub fn fresh() -> Self {
        Self {
            pass_over: PassOver::Nothing,
            finished: BTreeSet::new(),
            record_applied: false,
        }
    }

    /// Read how these books stand with `effective`. `former` is the cadence
    /// books that never recorded one ran under: [`former_cadence`].
    pub fn of(
        conn: &Connection,
        effective: &Cadence,
        former: &Cadence,
        adopting: Adopting,
    ) -> Result<Self> {
        let applied = stored(conn, APPLIED_KEY)?;
        let same = matches!(&applied, Stored::Readable(c) if c == effective);
        let mut finished = finished_invoices(conn)?;
        let pass_over = if !any_reminder_rows(conn)? {
            PassOver::Nothing
        } else if same && adopting == Adopting::Running {
            match crate::db::read_metadata(conn, SINCE_KEY)? {
                Some(day) => {
                    PassOver::Before(NaiveDate::parse_from_str(&day, "%Y-%m-%d").map_err(|e| {
                        NigelError::Other(format!(
                            "invalid {SINCE_KEY} in these books: {day} ({e})"
                        ))
                    })?)
                }
                None => PassOver::Nothing,
            }
        } else {
            let prior = match &applied {
                Stored::Readable(cadence) => cadence,
                Stored::Absent | Stored::Unreadable(_) => former,
            };
            if FINISHED_STAYS_FINISHED {
                finished.extend(completed(conn, prior)?);
            }
            PassOver::BeforeToday
        };
        Ok(Self {
            pass_over,
            finished,
            record_applied: !same,
        })
    }

    /// Fix this standing in the books on `today`, as a live run, a save or
    /// turning reminders on does: the cadence applied, the day it took effect
    /// when steps are passed over from today, and the invoices finished.
    pub fn record(&self, conn: &Connection, effective: &Cadence, today: &str) -> Result<()> {
        if self.pass_over == PassOver::BeforeToday {
            crate::db::set_metadata(conn, SINCE_KEY, today)?;
            let ids: Vec<i64> = self.finished.iter().copied().collect();
            let json = serde_json::to_string(&ids).map_err(|e| NigelError::Other(e.to_string()))?;
            crate::db::set_metadata(conn, FINISHED_KEY, &json)?;
        }
        if self.record_applied {
            let json =
                serde_json::to_string(effective).map_err(|e| NigelError::Other(e.to_string()))?;
            crate::db::set_metadata(conn, APPLIED_KEY, &json)?;
        }
        Ok(())
    }
}

fn any_reminder_rows(conn: &Connection) -> Result<bool> {
    Ok(
        conn.query_row("SELECT EXISTS (SELECT 1 FROM invoice_reminders)", [], |r| {
            r.get(0)
        })?,
    )
}

/// The invoices whose history reaches the last step of `prior`, when `prior`
/// does not repeat: they had every reminder it had for them.
fn completed(conn: &Connection, prior: &Cadence) -> Result<Vec<i64>> {
    if prior.repeats() {
        return Ok(Vec::new());
    }
    let Some(last) = prior.listed().last().copied() else {
        return Ok(Vec::new());
    };
    let mut stmt = conn.prepare(
        "SELECT invoice_id FROM invoice_reminders
         GROUP BY invoice_id HAVING MAX(offset_days) >= ?1",
    )?;
    let ids = stmt
        .query_map([last], |r| r.get(0))?
        .collect::<std::result::Result<Vec<i64>, _>>()?;
    Ok(ids)
}

/// The invoices recorded as finished.
pub fn finished_invoices(conn: &Connection) -> Result<BTreeSet<i64>> {
    let Some(json) = crate::db::read_metadata(conn, FINISHED_KEY)? else {
        return Ok(BTreeSet::new());
    };
    serde_json::from_str(&json)
        .map_err(|e| NigelError::Other(format!("invalid {FINISHED_KEY} in these books: {e}")))
}

/// The dates a reminder would go out for an invoice due on `due`: every
/// listed step and the first `repeats` repeating ones, with whether more
/// follow.
pub fn sample_dates(cadence: &Cadence, due: NaiveDate, repeats: usize) -> (Vec<SampleDate>, bool) {
    let (offsets, more) = cadence.upcoming(i64::MIN, repeats);
    let dates = offsets
        .into_iter()
        .map(|offset| SampleDate {
            offset_days: offset,
            date: (due + chrono::Duration::days(offset))
                .format("%Y-%m-%d")
                .to_string(),
        })
        .collect();
    (dates, more)
}

/// One step of a sample schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleDate {
    pub offset_days: i64,
    pub date: String,
}

#[cfg(test)]
#[path = "cadence_tests.rs"]
mod run_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{get_connection, init_db};

    fn test_conn() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        (dir, conn)
    }

    fn cadence(before: &[i64], after: &[i64], every: Option<i64>, stop: Option<i64>) -> Cadence {
        Cadence {
            before: before.to_vec(),
            after: after.to_vec(),
            every,
            stop_after_days: stop,
        }
    }

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn the_default_is_three_before_seven_after_then_weekly_until_paid() {
        let c = Cadence::default();
        assert_eq!(c, cadence(&[3], &[7], Some(7), None));
        assert!(c.validate().is_ok());
        assert_eq!(
            c.summary(),
            "3 days before, 7 days after, then every week until paid"
        );
        assert_eq!(c.offsets_through(30), vec![-3, 7, 14, 21, 28]);
    }

    #[test]
    fn offsets_stop_at_the_bound_and_at_the_stop() {
        let c = cadence(&[3], &[1, 7], Some(7), Some(21));
        assert_eq!(c.offsets_through(100), vec![-3, 1, 7, 14, 21]);
        assert_eq!(c.offsets_through(-4), Vec::<i64>::new());
        assert_eq!(c.offsets_through(-3), vec![-3]);
        let once = cadence(&[], &[5], None, None);
        assert_eq!(once.offsets_through(400), vec![5]);
    }

    #[test]
    fn repeats_count_from_the_due_date_when_nothing_is_listed_after_it() {
        let c = cadence(&[2], &[], Some(10), None);
        assert_eq!(c.offsets_through(30), vec![-2, 10, 20, 30]);
        assert_eq!(
            c.summary(),
            "2 days before, then every 10 days after the due date until paid"
        );
    }

    #[test]
    fn upcoming_lists_a_few_repeats_and_says_whether_more_follow() {
        let c = Cadence::default();
        assert_eq!(c.upcoming(7, 3), (vec![14, 21, 28], true));
        assert_eq!(c.upcoming(-10, 2), (vec![-3, 7, 14, 21], true));
        assert_eq!(c.upcoming(15, 1), (vec![21], true));
        let stopping = cadence(&[], &[7], Some(7), Some(21));
        assert_eq!(stopping.upcoming(7, 3), (vec![14, 21], false));
        assert_eq!(stopping.upcoming(14, 1), (vec![21], false));
        let once = cadence(&[3], &[7], None, None);
        assert_eq!(once.upcoming(0, 3), (vec![7], false));
    }

    #[test]
    fn summaries_read_as_sentences() {
        assert_eq!(
            cadence(&[3, 7], &[1, 7, 14], Some(14), Some(90)).summary(),
            "7 and 3 days before, 1, 7 and 14 days after, then every 2 weeks until 90 days overdue"
        );
        assert_eq!(
            cadence(&[1], &[7], None, None).summary(),
            "1 day before and 7 days after, and no more after that"
        );
        assert_eq!(
            cadence(&[], &[], Some(1), None).summary(),
            "then every day after the due date until paid"
        );
        assert_eq!(
            Cadence::from_offsets(&[-3, 0, 1]).summary(),
            "3 days before, on the due date and 1 day after, and no more after that"
        );
    }

    #[test]
    fn validation_refuses_what_cannot_be_a_cadence() {
        let refused = |c: Cadence| match c.validate() {
            Err(NigelError::Invalid(message)) => message,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert!(refused(cadence(&[0], &[], None, None)).contains("from 1 to 365"));
        assert!(refused(cadence(&[], &[-1], None, None)).contains("from 0 to 365"));
        assert!(refused(cadence(&[], &[-1], None, None)).contains("-1 is not"));
        assert!(refused(cadence(&[], &[366], None, None)).contains("366 is not"));
        assert!(refused(cadence(&[3, 3], &[], None, None)).contains("listed twice"));
        assert!(refused(cadence(&[], &[7], Some(0), None)).contains("repeat every"));
        assert!(refused(cadence(&[], &[7], Some(400), None)).contains("400 is not"));
        assert!(refused(cadence(&[], &[7], None, Some(30))).contains("applies to repeating"));
        assert!(refused(cadence(&[], &[30], Some(7), Some(30))).contains("stop 37 days or later"));
        assert!(refused(cadence(&[], &[7], Some(30), Some(10)))
            .contains("The first repeat falls 37 days overdue, so a stop at 10 days allows none"));
        // A repeat that falls on the stop day goes.
        assert!(cadence(&[], &[7], Some(30), Some(37)).validate().is_ok());
        assert_eq!(
            cadence(&[], &[7], Some(30), Some(37)).offsets_through(100),
            vec![7, 37]
        );
        // The due date itself is a day after it.
        assert!(cadence(&[], &[0, 7], None, None).validate().is_ok());
        assert!(refused(cadence(&[], &[7], Some(7), Some(366))).contains("366 is not"));
        assert!(refused(cadence(&[], &[], None, None)).contains("at least one"));
        // A day before and the same day after are different steps.
        assert!(cadence(&[3], &[3], Some(1), Some(365)).validate().is_ok());
    }

    /// What a run sends (`offsets_through`) and what the panel and the
    /// preview list (`upcoming`, `sample_dates`) are the same steps.
    #[test]
    fn the_steps_a_run_sends_are_the_steps_the_panel_and_the_preview_list() {
        let mut cadences = Vec::new();
        for before in [vec![], vec![3], vec![10, 1]] {
            for after in [vec![], vec![0], vec![7], vec![1, 7, 14, 30]] {
                for every in [None, Some(1), Some(7), Some(30)] {
                    for stop in [None, Some(30), Some(60), Some(365)] {
                        let c = cadence(&before, &after, every, stop);
                        if c.validate().is_ok() {
                            cadences.push(c);
                        }
                    }
                }
            }
        }
        assert!(cadences.len() > 50);
        for c in &cadences {
            let all = c.offsets_through(MAX_DAYS * 4);
            for from in -15..=400 {
                let (listed, more) = c.upcoming(from, 5);
                let expected: Vec<i64> = all.iter().copied().filter(|o| *o > from).collect();
                assert_eq!(listed, expected[..listed.len()], "{c:?} from {from}");
                assert_eq!(more, expected.len() > listed.len(), "{c:?} from {from}");
            }
            for due in ["2026-02-27", "2026-12-30", "2028-02-28"] {
                let (dates, _) = sample_dates(c, day(due), 5);
                for sample in dates {
                    assert!(all.contains(&sample.offset_days), "{c:?}");
                    assert_eq!(
                        day(&sample.date) - day(due),
                        chrono::Duration::days(sample.offset_days)
                    );
                }
            }
        }
    }

    #[test]
    fn a_stored_cadence_may_leave_parts_out() {
        let partial: Cadence = serde_json::from_str(r#"{"after":[7]}"#).unwrap();
        assert_eq!(partial, cadence(&[], &[7], None, None));
    }

    #[test]
    fn legacy_offsets_become_a_cadence_that_does_not_repeat() {
        let c = Cadence::from_offsets(&FORMER_DEFAULT_OFFSETS);
        assert_eq!(c, cadence(&[3], &[1, 7, 14, 30], None, None));
        assert_eq!(c.offsets_through(1000), vec![-3, 1, 7, 14, 30]);
    }

    #[test]
    fn the_books_cadence_wins_over_settings_and_settings_over_the_default() {
        let (_dir, conn) = test_conn();
        assert_eq!(
            resolve_cadence(&conn, None).unwrap(),
            (Cadence::default(), CadenceSource::Default)
        );
        assert_eq!(
            resolve_cadence(&conn, Some(&[-5, 10])).unwrap(),
            (cadence(&[5], &[10], None, None), CadenceSource::Settings)
        );
        let saved = save_cadence(
            &conn,
            cadence(&[7, 2], &[10], Some(10), None),
            Some(&[-5, 10]),
            "2026-12-11",
        )
        .unwrap();
        assert_eq!(saved.before, vec![2, 7], "stored in order");
        assert_eq!(
            resolve_cadence(&conn, Some(&[-5, 10])).unwrap(),
            (saved, CadenceSource::Books)
        );
    }

    fn standing(conn: &Connection, effective: &Cadence) -> Standing {
        Standing::of(conn, effective, &former_cadence(None), Adopting::Running).unwrap()
    }

    /// What a live run under `effective` records on `today`.
    fn settle(conn: &Connection, effective: &Cadence, today: &str) {
        standing(conn, effective)
            .record(conn, effective, today)
            .unwrap();
    }

    /// One reminder row, so the books have sent something.
    fn seed_row(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Acme');
             INSERT INTO invoices (number, client_id, issue_date, due_date, status, currency, token)
                  VALUES (1, 1, '2026-11-01', '2026-12-01', 'sent', 'USD', 'tok');
             INSERT INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
                  VALUES (1, 1, '2026-12-02', 'sent');",
        )
        .unwrap();
    }

    #[test]
    fn saving_a_refused_cadence_stores_nothing() {
        let (_dir, conn) = test_conn();
        assert!(save_cadence(&conn, cadence(&[0], &[], None, None), None, "2026-12-11").is_err());
        assert_eq!(saved_cadence(&conn).unwrap(), None);
        assert_eq!(
            standing(&conn, &Cadence::default()).pass_over,
            PassOver::Nothing
        );
    }

    #[test]
    fn books_that_never_sent_pass_nothing_over_whatever_changes() {
        let (_dir, conn) = test_conn();
        let weekly = cadence(&[3], &[10], Some(7), None);
        save_cadence(&conn, Cadence::default(), None, "2026-12-01").unwrap();
        save_cadence(&conn, weekly.clone(), None, "2026-12-03").unwrap();
        assert_eq!(standing(&conn, &weekly).pass_over, PassOver::Nothing);
        assert_eq!(
            standing(&conn, &Cadence::default()).pass_over,
            PassOver::Nothing
        );
        // The first live run records what it ran under, and later runs under
        // it pass nothing over: what fell between them is still theirs.
        settle(&conn, &weekly, "2026-12-04");
        seed_row(&conn);
        assert_eq!(standing(&conn, &weekly).pass_over, PassOver::Nothing);
    }

    #[test]
    fn a_change_records_the_day_and_the_same_cadence_again_does_not() {
        let (_dir, conn) = test_conn();
        let first = cadence(&[3], &[10], Some(7), None);
        let second = cadence(&[3], &[14], Some(14), None);
        save_cadence(&conn, first.clone(), None, "2026-12-01").unwrap();
        seed_row(&conn);
        assert_eq!(standing(&conn, &first).pass_over, PassOver::Nothing);

        save_cadence(&conn, second.clone(), None, "2026-12-05").unwrap();
        assert_eq!(
            standing(&conn, &second).pass_over,
            PassOver::Before(day("2026-12-05"))
        );
        save_cadence(&conn, second.clone(), None, "2026-12-09").unwrap();
        assert_eq!(
            standing(&conn, &second).pass_over,
            PassOver::Before(day("2026-12-05")),
            "the same cadence again keeps the day it took effect"
        );
    }

    #[test]
    fn a_cadence_in_effect_that_was_never_saved_still_takes_effect_on_the_day_it_is_run() {
        let (_dir, conn) = test_conn();
        let legacy = Cadence::from_offsets(&[-5, 10]);
        seed_row(&conn);
        settle(&conn, &legacy, "2026-12-02");
        assert_eq!(
            standing(&conn, &legacy).pass_over,
            PassOver::Before(day("2026-12-02")),
            "sent under a cadence nobody recorded: recorded on the first run"
        );
        // reminder_offsets removed from settings.json: the default is now in
        // effect, unsaved. Until a run records it, the run's own day counts.
        let default = Cadence::default();
        assert_eq!(standing(&conn, &default).pass_over, PassOver::BeforeToday);
        settle(&conn, &default, "2026-12-24");
        assert_eq!(
            standing(&conn, &default).pass_over,
            PassOver::Before(day("2026-12-24"))
        );
        settle(&conn, &default, "2026-12-25");
        assert_eq!(
            standing(&conn, &default).pass_over,
            PassOver::Before(day("2026-12-24")),
            "recorded once"
        );
    }

    #[test]
    fn turning_reminders_on_passes_over_what_fell_while_they_were_off() {
        let (_dir, conn) = test_conn();
        let default = Cadence::default();
        let on = |conn: &Connection| {
            Standing::of(conn, &default, &former_cadence(None), Adopting::TurningOn).unwrap()
        };
        assert_eq!(on(&conn).pass_over, PassOver::Nothing, "nothing ever sent");
        seed_row(&conn);
        settle(&conn, &default, "2026-12-02");
        let standing = on(&conn);
        assert_eq!(standing.pass_over, PassOver::BeforeToday);
        standing.record(&conn, &default, "2027-02-01").unwrap();
        assert_eq!(
            self::standing(&conn, &default).pass_over,
            PassOver::Before(day("2027-02-01"))
        );
    }

    #[test]
    fn an_unreadable_saved_cadence_is_replaced_by_a_save_and_shown_with_a_warning() {
        let (_dir, conn) = test_conn();
        crate::db::set_metadata(&conn, CADENCE_KEY, "{not json").unwrap();
        assert!(resolve_cadence(&conn, None).is_err(), "a run refuses");
        let (shown, source, warning) = resolve_cadence_for_display(&conn, None).unwrap();
        assert_eq!(
            (shown, source),
            (Cadence::default(), CadenceSource::Default)
        );
        assert!(warning.unwrap().contains("save one to replace it"));

        save_cadence(&conn, Cadence::default(), None, "2026-12-11").unwrap();
        assert_eq!(saved_cadence(&conn).unwrap(), Some(Cadence::default()));
    }

    #[test]
    fn a_cadence_from_a_later_version_with_a_field_this_one_does_not_know_still_reads() {
        let (_dir, conn) = test_conn();
        crate::db::set_metadata(
            &conn,
            CADENCE_KEY,
            r#"{"before":[3],"after":[7],"every":7,"stopAfterDays":null,"quietDays":[6,0]}"#,
        )
        .unwrap();
        assert_eq!(saved_cadence(&conn).unwrap(), Some(Cadence::default()));
    }

    #[test]
    fn a_sample_schedule_lists_dates_from_the_due_date() {
        let (dates, more) = sample_dates(&Cadence::default(), day("2027-01-15"), 2);
        let pairs: Vec<(i64, &str)> = dates
            .iter()
            .map(|d| (d.offset_days, d.date.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                (-3, "2027-01-12"),
                (7, "2027-01-22"),
                (14, "2027-01-29"),
                (21, "2027-02-05")
            ]
        );
        assert!(more);
    }
}
