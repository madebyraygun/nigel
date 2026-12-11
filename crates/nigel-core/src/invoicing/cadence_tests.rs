//! A cadence change on books part-way through the old one: steps that fell
//! before the change are passed over, never sent late, and no run sends more
//! than one reminder per invoice.

use std::cell::RefCell;

use rusqlite::Connection;

use super::*;
use crate::db::{get_connection, init_db};
use crate::error::Result;
use crate::invoicing::clients::add_client;
use crate::invoicing::gateway::{Mailer, OutgoingMail, PaidSession, PaymentGateway, PaymentLink};
use crate::invoicing::invoices::{
    create_invoice, get_invoice, mark_published, paid_amount, set_payment_link, NewLineItem,
};
use crate::invoicing::reminders::{
    preview_reminders, reminder_policy, reminder_rows, reminder_state, run_reminders,
    switch_reminders, Delivery, ReminderOutcome, ReminderRunReport, ReminderSenders,
};
use crate::models::{Client, Invoice};

fn test_conn() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = get_connection(&dir.path().join("t.db")).unwrap();
    init_db(&conn).unwrap();
    switch_reminders(&conn, true).unwrap();
    (dir, conn)
}

#[derive(Default)]
struct Outbox {
    /// The subject of every email, in order.
    sent: RefCell<Vec<String>>,
}
impl Mailer for Outbox {
    fn send(&self, mail: &OutgoingMail<'_>) -> Result<()> {
        self.sent.borrow_mut().push(mail.subject.to_string());
        Ok(())
    }
}

/// A Stripe with no payments to report.
struct NoPayments;
impl PaymentGateway for NoPayments {
    fn create_payment_link(&self, _: &Invoice, _: &Client) -> Result<PaymentLink> {
        unreachable!("a reminder run creates no payment link")
    }
    fn paid_sessions(&self, _: &str) -> Result<Vec<PaidSession>> {
        Ok(Vec::new())
    }
    fn deactivate_payment_link(&self, _: &str) -> Result<()> {
        unreachable!("a reminder run deactivates nothing")
    }
}

/// An invoice sent from Nigel on `published`, due on `due`.
fn invoice(conn: &Connection, client: &str, due: &str, published: &str) -> i64 {
    let client = add_client(conn, client, Some("ap@client.test"), None, None).unwrap();
    let items = vec![NewLineItem {
        description: "Consulting".into(),
        quantity: 1.0,
        unit_amount: 1800.0,
    }];
    let id = create_invoice(
        conn,
        client,
        published,
        Some(due),
        "USD",
        &items,
        None,
        None,
    )
    .unwrap();
    set_payment_link(
        conn,
        id,
        "plink_test",
        "https://pay.example.test/plink_test",
    )
    .unwrap();
    mark_published(conn, id, published).unwrap();
    id
}

/// A live run on `today` under the books' policy, `legacy` standing in for
/// settings.json's `reminder_offsets`.
fn run(
    conn: &Connection,
    today: &str,
    legacy: Option<&[i64]>,
    outbox: &Outbox,
) -> ReminderRunReport {
    let policy = reminder_policy(conn, legacy).unwrap();
    run_reminders(
        conn,
        today,
        &policy,
        Delivery::Send(&ReminderSenders {
            mailer: outbox,
            public_base: "https://billing.example.test/i",
            gateway: &NoPayments,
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

fn sent_count(outbox: &Outbox) -> usize {
    outbox.sent.borrow().len()
}

/// Each day from `from` to `to`, inclusive, as `YYYY-MM-DD`.
fn days(from: &str, to: &str) -> Vec<String> {
    let mut day = NaiveDate::parse_from_str(from, "%Y-%m-%d").unwrap();
    let end = NaiveDate::parse_from_str(to, "%Y-%m-%d").unwrap();
    let mut out = Vec::new();
    while day <= end {
        out.push(day.format("%Y-%m-%d").to_string());
        day += chrono::Duration::days(1);
    }
    out
}

use ReminderOutcome::{Sent, Superseded};

const OLD: Option<&[i64]> = Some(&FORMER_DEFAULT_OFFSETS);

/// The case that prompted the change: an invoice that had its +1 reminder
/// under the old cadence today hears nothing more until +7 under the new one.
#[test]
fn after_the_plus_one_under_the_old_cadence_the_next_under_the_new_default_is_plus_seven() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Juniper Labs", "2026-12-10", "2026-11-10");
    run(&conn, "2026-12-07", OLD, &outbox);
    run(&conn, "2026-12-11", OLD, &outbox);
    assert_eq!(rows(&conn, id), vec![(-3, Sent), (1, Sent)]);

    // The upgrade: settings.json names no cadence, so the new default applies.
    let policy = reminder_policy(&conn, None).unwrap();
    let state = reminder_state(
        &conn,
        &get_invoice(&conn, id).unwrap(),
        paid_amount(&conn, id).unwrap(),
        &policy,
        "2026-12-11",
    )
    .unwrap();
    let pending: Vec<(i64, &str)> = state
        .pending
        .iter()
        .map(|p| (p.offset_days, p.due_on.as_str()))
        .collect();
    assert_eq!(
        pending,
        vec![
            (7, "2026-12-17"),
            (14, "2026-12-24"),
            (21, "2026-12-31"),
            (28, "2027-01-07")
        ],
        "the next few, not an endless list"
    );
    assert_eq!(state.then.as_deref(), Some("every week until paid"));

    for day in days("2026-12-12", "2026-12-16") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(sent_count(&outbox), 2, "nothing between +1 and +7");
    run(&conn, "2026-12-17", None, &outbox);
    assert_eq!(sent_count(&outbox), 3);
    assert_eq!(rows(&conn, id), vec![(-3, Sent), (1, Sent), (7, Sent)]);
}

/// Saving a cadence whose steps already passed for an invoice passes them
/// over: the +21 the new cadence puts two days back is never sent.
#[test]
fn saving_a_cadence_passes_over_its_steps_that_already_fell() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Cedar Systems", "2026-11-01", "2026-10-01");
    for day in ["2026-10-29", "2026-11-02", "2026-11-08", "2026-11-15"] {
        run(&conn, day, OLD, &outbox);
    }
    assert_eq!(sent_count(&outbox), 4);

    save_cadence(&conn, Cadence::default(), OLD, "2026-11-24").unwrap();
    let report = run(&conn, "2026-11-24", OLD, &outbox);

    assert_eq!(
        sent_count(&outbox),
        4,
        "+21 fell before the change: not sent late"
    );
    assert_eq!(report.reminders[0].offset_days, None);
    assert_eq!(report.reminders[0].superseded, vec![21]);
    run(&conn, "2026-11-29", OLD, &outbox);
    assert_eq!(sent_count(&outbox), 5, "+28 is the new cadence's own");
    assert_eq!(
        rows(&conn, id),
        vec![
            (-3, Sent),
            (1, Sent),
            (7, Sent),
            (14, Sent),
            (21, Superseded),
            (28, Sent)
        ]
    );
}

/// A cadence far denser than the old one, saved over books with invoices at
/// different points: the next run sends at most one email per invoice, and
/// only for a step that falls on the day of the change.
#[test]
fn a_denser_cadence_never_bursts() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let early = invoice(&conn, "Acme", "2026-11-20", "2026-10-20");
    let middle = invoice(&conn, "Globex", "2026-11-10", "2026-10-10");
    let late = invoice(&conn, "Initech", "2026-10-15", "2026-09-15");
    for day in days("2026-10-10", "2026-11-25") {
        run(&conn, &day, OLD, &outbox);
    }
    let before = sent_count(&outbox);

    let daily = Cadence {
        before: vec![10, 5, 1],
        after: vec![1, 2],
        every: Some(1),
        stop_after_days: None,
    };
    save_cadence(&conn, daily, OLD, "2026-11-26").unwrap();
    let report = run(&conn, "2026-11-26", OLD, &outbox);

    assert_eq!(sent_count(&outbox) - before, 3, "one each, today's step");
    for reminded in &report.reminders {
        assert!(reminded.state.sent(), "{reminded:?}");
    }
    for id in [early, middle, late] {
        let sent_on_the_day = reminder_rows(&conn, id)
            .unwrap()
            .into_iter()
            .filter(|row| row.decided_on == "2026-11-26" && row.outcome == Sent)
            .count();
        assert_eq!(sent_on_the_day, 1, "invoice {id}");
    }
    // The +1 to +5 the new cadence puts before today for `early` are passed over.
    assert!(rows(&conn, early).contains(&(2, Superseded)));
    // A second run the same day sends nothing.
    run(&conn, "2026-11-26", OLD, &outbox);
    assert_eq!(sent_count(&outbox) - before, 3);
}

/// A machine shut for days after a change still catches up — with one email,
/// for the latest step since the change — and never reaches behind it.
#[test]
fn a_run_days_after_a_change_catches_up_from_the_change_only() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Harbor & Vale", "2026-11-01", "2026-10-01");
    run(&conn, "2026-11-02", OLD, &outbox);
    let every_three = Cadence {
        before: vec![],
        after: vec![1],
        every: Some(3),
        stop_after_days: None,
    };
    // Steps +4, +7, +10 … ; the change lands on +8.
    save_cadence(&conn, every_three, OLD, "2026-11-09").unwrap();
    let report = run(&conn, "2026-11-14", OLD, &outbox);

    assert_eq!(sent_count(&outbox), 2);
    assert_eq!(report.reminders[0].offset_days, Some(13));
    assert_eq!(report.reminders[0].superseded, vec![4, 7, 10]);
    assert_eq!(
        rows(&conn, id),
        vec![
            (-3, Superseded),
            (1, Sent),
            (4, Superseded),
            (7, Superseded),
            (10, Superseded),
            (13, Sent)
        ]
    );
}

/// Books that have never sent a reminder have no cadence to change from:
/// turning reminders on catches each invoice up with one email, as before.
#[test]
fn books_that_never_sent_catch_up_on_their_first_run() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Acme", "2026-11-01", "2026-10-01");
    assert_eq!(pass_over(&conn).unwrap(), PassOver::Nothing);
    run(&conn, "2026-11-20", None, &outbox);
    assert_eq!(sent_count(&outbox), 1);
    assert_eq!(
        rows(&conn, id),
        vec![(-3, Superseded), (7, Superseded), (14, Sent)]
    );
}

/// A dry run previews the pass-over a live run would apply and records
/// nothing.
#[test]
fn a_dry_run_previews_the_pass_over_and_records_nothing() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    invoice(&conn, "Initech", "2026-11-01", "2026-10-01");
    run(&conn, "2026-11-02", OLD, &outbox);
    conn.execute(
        "DELETE FROM metadata WHERE key = 'reminder_cadence_since'",
        [],
    )
    .unwrap();
    assert_eq!(pass_over(&conn).unwrap(), PassOver::BeforeToday);

    let policy = reminder_policy(&conn, None).unwrap();
    let preview = preview_reminders(&conn, "2026-11-10", &policy).unwrap();

    assert_eq!(preview.reminders[0].offset_days, None, "+7 fell yesterday");
    assert_eq!(preview.reminders[0].superseded, vec![7]);
    assert_eq!(
        pass_over(&conn).unwrap(),
        PassOver::BeforeToday,
        "nothing recorded"
    );
}

/// Repeats end at the stop.
#[test]
fn repeats_end_at_the_stop() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Globex", "2026-10-01", "2026-09-01");
    let capped = Cadence {
        before: vec![],
        after: vec![7],
        every: Some(7),
        stop_after_days: Some(21),
    };
    save_cadence(&conn, capped, None, "2026-09-01").unwrap();
    for day in days("2026-10-01", "2026-12-01") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(rows(&conn, id), vec![(7, Sent), (14, Sent), (21, Sent)]);
    let state = reminder_state(
        &conn,
        &get_invoice(&conn, id).unwrap(),
        paid_amount(&conn, id).unwrap(),
        &reminder_policy(&conn, None).unwrap(),
        "2026-12-01",
    )
    .unwrap();
    assert!(state.pending.is_empty());
    assert_eq!(state.then, None);
}
