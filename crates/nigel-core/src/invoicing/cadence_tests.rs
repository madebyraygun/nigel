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
    switch_reminders_on, Delivery, ReminderOutcome, ReminderRunReport, ReminderSenders,
};
use crate::models::{Client, Invoice};

fn test_conn() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = get_connection(&dir.path().join("t.db")).unwrap();
    init_db(&conn).unwrap();
    // Switched on without recording a cadence beside the switch.
    crate::db::set_metadata(&conn, "reminders_enabled", "1").unwrap();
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

/// Reminder rows written straight into the books, with no cadence recorded
/// beside them.
fn seed_history(conn: &Connection, id: i64, rows: &[(i64, &str, &str)]) {
    for (offset, decided_on, outcome) in rows {
        conn.execute(
            "INSERT INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, offset, decided_on, outcome],
        )
        .unwrap();
    }
}

fn metadata(conn: &Connection, key: &str) -> Option<String> {
    crate::db::read_metadata(conn, key).unwrap()
}

/// The days each sent reminder was decided on, by offset.
fn sent_on(conn: &Connection, id: i64) -> Vec<(i64, String)> {
    reminder_rows(conn, id)
        .unwrap()
        .into_iter()
        .filter(|row| row.outcome == Sent)
        .map(|row| (row.offset_days, row.decided_on))
        .collect()
}

/// An invoice part-way through `-3, +1, +7, +14, +30` on books with no cadence
/// recorded: due 9 Dec, its −3 sent on 6 Dec and its +1 a day late on 11 Dec. Under
/// the new default its +7 goes on 16 Dec and its +14 on 23 Dec.
#[test]
fn an_invoice_part_way_through_its_cadence_gets_its_next_step_on_its_day() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Juniper Labs", "2026-12-09", "2026-11-09");
    seed_history(
        &conn,
        id,
        &[(-3, "2026-12-06", "sent"), (1, "2026-12-11", "sent")],
    );
    assert_eq!(metadata(&conn, "reminder_cadence_since"), None);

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
            (7, "2026-12-16"),
            (14, "2026-12-23"),
            (21, "2026-12-30"),
            (28, "2027-01-06")
        ],
        "the next few, not an endless list"
    );
    assert_eq!(state.then.as_deref(), Some("every week until paid"));

    for day in days("2026-12-12", "2026-12-15") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(sent_count(&outbox), 0, "nothing between +1 and +7");
    assert_eq!(
        metadata(&conn, "reminder_cadence_since").as_deref(),
        Some("2026-12-12"),
        "the first run records the day"
    );
    run(&conn, "2026-12-16", None, &outbox);
    assert_eq!(sent_count(&outbox), 1);
    for day in days("2026-12-17", "2026-12-23") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(
        sent_on(&conn, id),
        vec![
            (-3, "2026-12-06".to_string()),
            (1, "2026-12-11".to_string()),
            (7, "2026-12-16".to_string()),
            (14, "2026-12-23".to_string())
        ]
    );
}

/// The same invoice when the books are first run on 17 Dec, the day after
/// its +7 fell: the +7 is passed over, not sent late, and the +14 goes on 23
/// Dec.
#[test]
fn a_first_run_after_a_step_fell_passes_it_over_and_sends_the_next_on_its_day() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Juniper Labs", "2026-12-09", "2026-11-09");
    seed_history(
        &conn,
        id,
        &[(-3, "2026-12-06", "sent"), (1, "2026-12-11", "sent")],
    );

    let report = run(&conn, "2026-12-17", None, &outbox);
    assert_eq!(sent_count(&outbox), 0);
    assert_eq!(report.reminders[0].superseded, vec![7]);
    for day in days("2026-12-18", "2026-12-22") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(sent_count(&outbox), 0);
    run(&conn, "2026-12-23", None, &outbox);
    assert_eq!(
        rows(&conn, id),
        vec![(-3, Sent), (1, Sent), (7, Superseded), (14, Sent)]
    );
}

/// Books with months of history and no cadence recorded, with invoices at
/// every point of `-3, +1, +7, +14, +30`, run daily under the default: no
/// reminder goes out on any day but its own, no run sends more than one per
/// invoice, and an invoice that had every step of the cadence it ran under is
/// not restarted.
#[test]
fn books_with_history_run_daily_send_every_step_on_its_own_day() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let finished = invoice(&conn, "Acme", "2026-06-01", "2026-05-01");
    seed_history(
        &conn,
        finished,
        &[
            (-3, "2026-05-29", "sent"),
            (1, "2026-06-02", "sent"),
            (7, "2026-06-08", "sent"),
            (14, "2026-06-15", "sent"),
            (30, "2026-07-01", "sent"),
        ],
    );
    let part_way = invoice(&conn, "Juniper Labs", "2026-12-09", "2026-11-09");
    seed_history(
        &conn,
        part_way,
        &[(-3, "2026-12-06", "sent"), (1, "2026-12-11", "sent")],
    );
    let behind_by_a_late_send = invoice(&conn, "Globex", "2026-11-20", "2026-12-01");
    let not_yet_due = invoice(&conn, "Initech", "2027-01-10", "2026-12-10");

    let mut previous = 0;
    for day in days("2026-12-12", "2027-02-28") {
        run(&conn, &day, None, &outbox);
        let now = sent_count(&outbox);
        assert!(now - previous <= 3, "{day}: one per invoice at most");
        previous = now;
    }

    let due = |id: i64| {
        NaiveDate::parse_from_str(
            get_invoice(&conn, id).unwrap().due_date.as_deref().unwrap(),
            "%Y-%m-%d",
        )
        .unwrap()
    };
    for id in [part_way, behind_by_a_late_send, not_yet_due] {
        for (offset, decided_on) in sent_on(&conn, id) {
            if decided_on.as_str() < "2026-12-12" {
                continue;
            }
            let day = (due(id) + chrono::Duration::days(offset))
                .format("%Y-%m-%d")
                .to_string();
            assert_eq!(decided_on, day, "invoice {id} +{offset} was sent late");
        }
    }
    assert_eq!(
        rows(&conn, finished).len(),
        5,
        "a finished invoice is not restarted"
    );
    assert_eq!(
        sent_on(&conn, not_yet_due)
            .into_iter()
            .map(|(offset, _)| offset)
            .collect::<Vec<_>>(),
        vec![-3, 7, 14, 21, 28, 35, 42, 49]
    );
    assert!(sent_on(&conn, behind_by_a_late_send)
        .iter()
        .all(|(o, _)| *o > 11));
}

/// An invoice that had every step of a cadence that does not repeat stays
/// finished when a repeating one takes over: no weekly reminder starts months
/// after its last one.
#[test]
fn an_invoice_that_finished_a_cadence_that_does_not_repeat_is_not_restarted() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Acme", "2026-06-01", "2026-05-01");
    seed_history(
        &conn,
        id,
        &[
            (-3, "2026-05-29", "sent"),
            (1, "2026-06-02", "sent"),
            (7, "2026-06-08", "sent"),
            (14, "2026-06-15", "sent"),
            (30, "2026-07-01", "sent"),
        ],
    );
    let state = |today: &str| {
        reminder_state(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            paid_amount(&conn, id).unwrap(),
            &reminder_policy(&conn, None).unwrap(),
            today,
        )
        .unwrap()
    };
    assert_eq!(
        state("2026-12-11").stopped,
        Some(crate::invoicing::reminders::ReminderStop::Finished),
        "shown as finished before any run"
    );
    for day in days("2026-12-12", "2027-01-31") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(sent_count(&outbox), 0);
    assert_eq!(rows(&conn, id).len(), 5);
    assert_eq!(
        state("2027-01-31").stopped,
        Some(crate::invoicing::reminders::ReminderStop::Finished)
    );
}

/// Adoption goes by date, not by what was sent: an invoice whose +30 fell
/// while reminders were off is as finished as one that had it. The mark says
/// when and why, and turns the invoice's own reminders off.
#[test]
fn an_invoice_whose_former_last_step_fell_while_reminders_were_off_is_finished_at_adoption() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Juniper Labs", "2026-06-01", "2026-05-01");
    seed_history(
        &conn,
        id,
        &[(-3, "2026-05-29", "sent"), (1, "2026-06-02", "sent")],
    );
    run(&conn, "2026-12-12", None, &outbox);

    let marks = finished_marks(&conn).unwrap();
    let mark = &marks[&id];
    assert_eq!(mark.on, "2026-12-12");
    assert!(
        mark.reason.contains("fell on 2026-07-01"),
        "{}",
        mark.reason
    );
    assert!(!crate::invoicing::reminders::reminders_enabled(&conn, id).unwrap());
    for day in days("2026-12-13", "2027-01-31") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(sent_count(&outbox), 0);
    assert_eq!(
        metadata(&conn, "reminder_cadence_adopted").as_deref(),
        Some("2026-12-12")
    );
}

/// Adoption happens once: an invoice whose former +30 falls after it is
/// never finished, and a later save marks nothing.
#[test]
fn adoption_happens_once() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let old = invoice(&conn, "Acme", "2026-06-01", "2026-05-01");
    seed_history(&conn, old, &[(30, "2026-07-01", "sent")]);
    let later = invoice(&conn, "Globex", "2026-12-01", "2026-11-01");
    save_cadence(&conn, Cadence::default(), None, "2026-12-05").unwrap();
    assert_eq!(
        finished_marks(&conn)
            .unwrap()
            .into_keys()
            .collect::<Vec<_>>(),
        vec![old]
    );

    for day in days("2026-12-05", "2027-01-20") {
        run(&conn, &day, None, &outbox);
    }
    save_cadence(&conn, Cadence::default(), None, "2027-01-20").unwrap();
    save_cadence(
        &conn,
        Cadence {
            before: vec![],
            after: vec![7],
            every: None,
            stop_after_days: None,
        },
        None,
        "2027-01-21",
    )
    .unwrap();
    run(&conn, "2027-01-21", None, &outbox);
    assert_eq!(finished_marks(&conn).unwrap().len(), 1, "nothing new");
    assert!(
        sent_on(&conn, later).contains(&(42, "2027-01-12".to_string())),
        "its former +30 fell on 31 Dec, after adoption: still reminded"
    );
    assert_eq!(
        metadata(&conn, "reminder_cadence_adopted").as_deref(),
        Some("2026-12-05")
    );
}

/// Keep-reminding turned off and saved, then on and saved again, finishes
/// nobody: an invoice that had the no-repeat cadence's last step carries on.
#[test]
fn editing_the_cadence_back_and_forth_finishes_nobody() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Cedar Systems", "2026-11-01", "2026-10-01");
    for day in days("2026-10-25", "2026-11-08") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(rows(&conn, id), vec![(-3, Sent), (7, Sent)]);

    let no_repeat = Cadence {
        every: None,
        ..Cadence::default()
    };
    save_cadence(&conn, no_repeat, None, "2026-11-09").unwrap();
    run(&conn, "2026-11-09", None, &outbox);
    save_cadence(&conn, Cadence::default(), None, "2026-11-10").unwrap();
    for day in days("2026-11-10", "2026-11-15") {
        run(&conn, &day, None, &outbox);
    }
    assert!(finished_marks(&conn).unwrap().is_empty());
    assert_eq!(
        sent_on(&conn, id).last(),
        Some(&(14, "2026-11-15".to_string()))
    );
}

/// A step added past the old last one is sent on its day.
#[test]
fn extending_a_cadence_sends_its_new_step() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Harbor & Vale", "2026-11-01", "2026-10-01");
    let short = Cadence {
        before: vec![],
        after: vec![7, 14],
        every: None,
        stop_after_days: None,
    };
    save_cadence(&conn, short.clone(), None, "2026-10-01").unwrap();
    for day in days("2026-10-25", "2026-11-20") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(rows(&conn, id), vec![(7, Sent), (14, Sent)]);

    let longer = Cadence {
        after: vec![7, 14, 60],
        ..short
    };
    save_cadence(&conn, longer, None, "2026-11-20").unwrap();
    for day in days("2026-11-20", "2027-01-05") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(
        sent_on(&conn, id).last(),
        Some(&(60, "2026-12-31".to_string()))
    );
    assert!(finished_marks(&conn).unwrap().is_empty());
}

/// Turning a finished invoice's own reminders back on clears its mark and
/// restarts it at the next step on its day; what fell before is passed over.
#[test]
fn turning_a_finished_invoices_reminders_on_restarts_it_from_its_next_step() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Initech", "2026-06-01", "2026-05-01");
    seed_history(&conn, id, &[(30, "2026-07-01", "sent")]);
    run(&conn, "2026-12-12", None, &outbox);
    assert!(finished_marks(&conn).unwrap().contains_key(&id));

    crate::invoicing::reminders::set_reminders_enabled(&conn, id, true, "2026-12-20").unwrap();
    assert!(finished_marks(&conn).unwrap().is_empty());
    for day in days("2026-12-20", "2026-12-28") {
        run(&conn, &day, None, &outbox);
    }
    let since: Vec<_> = sent_on(&conn, id)
        .into_iter()
        .filter(|(_, on)| on.as_str() >= "2026-12-01")
        .collect();
    assert_eq!(
        since,
        vec![
            (203, "2026-12-21".to_string()),
            (210, "2026-12-28".to_string())
        ]
    );
}

/// An invoice's own switch off and back on passes over what fell while it
/// was off, as the books' switch does: nothing goes late.
#[test]
fn an_invoices_own_switch_turned_back_on_sends_nothing_that_fell_while_it_was_off() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Globex", "2026-11-01", "2026-10-01");
    for day in days("2026-10-29", "2026-11-09") {
        run(&conn, &day, None, &outbox);
    }
    crate::invoicing::reminders::set_reminders_enabled(&conn, id, false, "2026-11-10").unwrap();
    for day in days("2026-11-10", "2026-11-24") {
        run(&conn, &day, None, &outbox);
    }
    crate::invoicing::reminders::set_reminders_enabled(&conn, id, true, "2026-11-25").unwrap();
    for day in days("2026-11-25", "2026-11-29") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(
        sent_on(&conn, id),
        vec![
            (-3, "2026-10-29".to_string()),
            (7, "2026-11-08".to_string()),
            (28, "2026-11-29".to_string())
        ]
    );
    assert_eq!(
        rows(&conn, id),
        vec![
            (-3, Sent),
            (7, Sent),
            (14, Superseded),
            (21, Superseded),
            (28, Sent)
        ]
    );
}

/// The rule is about the cadence that was replaced: under one that repeats
/// there is no last step to have had, so nothing is finished.
#[test]
fn nothing_is_finished_by_replacing_a_cadence_that_repeats() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Acme", "2026-06-01", "2026-05-01");
    save_cadence(&conn, Cadence::default(), None, "2026-05-01").unwrap();
    for day in days("2026-05-25", "2026-07-15") {
        run(&conn, &day, None, &outbox);
    }
    let fortnightly = Cadence {
        before: vec![3],
        after: vec![7],
        every: Some(14),
        stop_after_days: None,
    };
    save_cadence(&conn, fortnightly, None, "2026-07-16").unwrap();
    let sent = sent_count(&outbox);
    for day in days("2026-07-16", "2026-08-15") {
        run(&conn, &day, None, &outbox);
    }
    assert!(sent_count(&outbox) > sent, "still reminded");
    assert!(rows(&conn, id).contains(&(63, Sent)));
}

/// A cadence change nobody saved — `reminder_offsets` removed from
/// settings.json — takes effect on the day it is first run under, like a
/// saved one: the +21 that fell three days earlier is not sent late.
#[test]
fn a_cadence_change_made_in_settings_json_is_never_sent_late() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Harbor & Vale", "2026-11-01", "2026-10-01");
    let legacy: Option<&[i64]> = Some(&[-5, 10, 60]);
    for day in days("2026-10-25", "2026-11-21") {
        run(&conn, &day, legacy, &outbox);
    }
    assert_eq!(rows(&conn, id), vec![(-5, Sent), (10, Sent)]);

    // The key is removed on 25 Nov: the default is in effect from that run.
    let report = run(&conn, "2026-11-25", None, &outbox);
    assert_eq!(sent_count(&outbox), 2, "+21 fell on 22 Nov: not sent late");
    assert_eq!(report.reminders[0].superseded, vec![-3, 7, 14, 21]);
    for day in days("2026-11-26", "2026-11-29") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(
        sent_on(&conn, id).last(),
        Some(&(28, "2026-11-29".to_string()))
    );
}

/// Books that have never sent a reminder catch up on their first run, and a
/// step that falls between their first and second runs is still sent.
#[test]
fn a_step_between_the_first_and_second_runs_of_new_books_is_sent() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Cedar Systems", "2026-11-01", "2026-10-01");
    run(&conn, "2026-11-05", None, &outbox);
    assert_eq!(rows(&conn, id), vec![(-3, Sent)], "caught up with one");
    run(&conn, "2026-11-09", None, &outbox);
    assert_eq!(
        rows(&conn, id),
        vec![(-3, Sent), (7, Sent)],
        "+7 fell on 8 Nov, after the first run"
    );
}

/// Turning reminders back on passes over what fell while they were off: the
/// first run after sends nothing until the next step's own day.
#[test]
fn turning_reminders_back_on_sends_nothing_that_fell_while_they_were_off() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Globex", "2026-11-01", "2026-10-01");
    for day in days("2026-10-29", "2026-11-08") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(rows(&conn, id), vec![(-3, Sent), (7, Sent)]);
    crate::invoicing::reminders::switch_reminders_off(&conn).unwrap();
    for day in days("2026-11-09", "2026-11-25") {
        run(&conn, &day, None, &outbox);
    }
    switch_reminders_on(&conn, None, "2026-11-26").unwrap();
    let report = run(&conn, "2026-11-26", None, &outbox);
    assert_eq!(sent_count(&outbox), 2, "+14 and +21 fell while off");
    assert_eq!(report.reminders[0].superseded, vec![14, 21]);
    for day in days("2026-11-27", "2026-11-29") {
        run(&conn, &day, None, &outbox);
    }
    assert_eq!(rows(&conn, id).last(), Some(&(28, Sent)));
    assert_eq!(sent_count(&outbox), 3);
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
    let late = invoice(&conn, "Initech", "2026-10-30", "2026-09-30");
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
    let standing = |conn: &Connection| {
        Standing::of(
            conn,
            &Cadence::default(),
            &former_cadence(OLD),
            Adopting::Running,
        )
        .unwrap()
        .pass_over
    };
    assert_eq!(
        standing(&conn),
        PassOver::BeforeToday,
        "OLD is not the default"
    );

    let policy = reminder_policy(&conn, None).unwrap();
    let preview = preview_reminders(&conn, "2026-11-10", &policy).unwrap();

    assert_eq!(preview.reminders[0].offset_days, None, "+7 fell yesterday");
    assert_eq!(preview.reminders[0].superseded, vec![7]);
    assert_eq!(standing(&conn), PassOver::BeforeToday, "nothing recorded");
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

/// Two weeks of runs simulated on a copy: each day lists who would be
/// emailed, later days see what earlier ones sent, and the books are
/// untouched.
#[test]
fn a_simulated_fortnight_lists_each_day_and_leaves_the_books_alone() {
    let (dir, conn) = test_conn();
    let part_way = invoice(&conn, "Juniper Labs", "2026-12-09", "2026-11-09");
    seed_history(
        &conn,
        part_way,
        &[(-3, "2026-12-06", "sent"), (1, "2026-12-11", "sent")],
    );
    let finished = invoice(&conn, "Acme", "2026-06-01", "2026-05-01");
    seed_history(
        &conn,
        finished,
        &[(-3, "2026-05-29", "sent"), (30, "2026-07-01", "sent")],
    );

    let days = crate::invoicing::reminders::simulate_reminders(
        &conn,
        &dir.path().join("scratch.db"),
        "2026-12-12",
        "2026-12-25",
        None,
    )
    .unwrap();

    assert_eq!(days.len(), 14);
    let sent: Vec<(&str, i64, Option<i64>)> = days
        .iter()
        .flat_map(|(day, report)| {
            report
                .reminders
                .iter()
                .filter(|r| r.state.sent())
                .map(move |r| (day.as_str(), r.number, r.offset_days))
        })
        .collect();
    let number = get_invoice(&conn, part_way).unwrap().number;
    assert_eq!(
        sent,
        vec![
            ("2026-12-16", number, Some(7)),
            ("2026-12-23", number, Some(14))
        ]
    );
    assert!(days[0]
        .1
        .skipped
        .iter()
        .any(|s| s.reason == crate::invoicing::reminders::FINISHED));
    assert_eq!(rows(&conn, part_way).len(), 2, "the books are untouched");
    assert_eq!(metadata(&conn, "reminder_cadence_since"), None);
}

/// `remind on` before adoption, for an invoice adoption would mark, keeps
/// it chased: adoption leaves it alone and it gets its next step on its day.
#[test]
fn remind_on_before_adoption_keeps_an_invoice_adoption_would_mark() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Juniper Labs", "2026-06-01", "2026-05-01");
    seed_history(&conn, id, &[(30, "2026-07-01", "sent")]);
    let state = |today: &str| {
        reminder_state(
            &conn,
            &get_invoice(&conn, id).unwrap(),
            paid_amount(&conn, id).unwrap(),
            &reminder_policy(&conn, None).unwrap(),
            today,
        )
        .unwrap()
    };
    let predicted = state("2026-12-11");
    assert_eq!(
        predicted.stopped,
        Some(crate::invoicing::reminders::ReminderStop::Finished)
    );
    assert!(!predicted.enabled, "shown off, so turning it on keeps it");

    let resumed =
        crate::invoicing::reminders::set_reminders_enabled(&conn, id, true, "2026-12-11").unwrap();
    assert!(resumed, "already on, but adoption would have marked it");
    assert_eq!(state("2026-12-11").stopped, None);
    for day in days("2026-12-12", "2026-12-21") {
        run(&conn, &day, None, &outbox);
    }
    assert!(finished_marks(&conn).unwrap().is_empty());
    assert!(crate::invoicing::reminders::reminders_enabled(&conn, id).unwrap());
    let since: Vec<_> = sent_on(&conn, id)
        .into_iter()
        .filter(|(_, on)| on.as_str() >= "2026-12-01")
        .collect();
    assert_eq!(
        since,
        vec![
            (196, "2026-12-14".to_string()),
            (203, "2026-12-21".to_string())
        ]
    );
}

/// Before adoption, an invoice whose own switch is off reads as off, not as
/// finished, and adoption leaves it unmarked.
#[test]
fn an_invoice_switched_off_before_adoption_reads_as_off() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let id = invoice(&conn, "Acme", "2026-06-01", "2026-05-01");
    seed_history(&conn, id, &[(30, "2026-07-01", "sent")]);
    crate::invoicing::reminders::set_reminders_enabled(&conn, id, false, "2026-12-10").unwrap();
    let state = reminder_state(
        &conn,
        &get_invoice(&conn, id).unwrap(),
        paid_amount(&conn, id).unwrap(),
        &reminder_policy(&conn, None).unwrap(),
        "2026-12-11",
    )
    .unwrap();
    assert_eq!(
        state.stopped,
        Some(crate::invoicing::reminders::ReminderStop::InvoiceOff)
    );
    run(&conn, "2026-12-12", None, &outbox);
    assert!(finished_marks(&conn).unwrap().is_empty());
}

/// An invoice that never went out from Nigel — an import — is not marked:
/// once it is sent from Nigel it joins the cadence like any other.
#[test]
fn an_imported_invoice_is_never_marked_finished() {
    let (_d, conn) = test_conn();
    let outbox = Outbox::default();
    let sent = invoice(&conn, "Acme", "2026-06-01", "2026-05-01");
    seed_history(&conn, sent, &[(30, "2026-07-01", "sent")]);
    let imported = invoice(&conn, "Globex", "2026-06-01", "2026-05-01");
    conn.execute(
        "UPDATE invoices SET stripe_payment_link_id = NULL, stripe_payment_link_url = NULL
         WHERE id = ?1",
        [imported],
    )
    .unwrap();
    run(&conn, "2026-12-12", None, &outbox);
    let marks = finished_marks(&conn).unwrap();
    assert!(marks.contains_key(&sent));
    assert!(!marks.contains_key(&imported));
    assert!(crate::invoicing::reminders::reminders_enabled(&conn, imported).unwrap());
}

/// The save that adopts says what it marked; a later one marks nothing.
#[test]
fn the_save_that_adopts_reports_what_it_marked() {
    let (_d, conn) = test_conn();
    let id = invoice(&conn, "Initech", "2026-06-01", "2026-05-01");
    seed_history(&conn, id, &[(30, "2026-07-01", "sent")]);
    let first = save_cadence(&conn, Cadence::default(), None, "2026-12-11").unwrap();
    assert_eq!(
        first.finished.iter().map(|m| m.invoice).collect::<Vec<_>>(),
        vec![id]
    );
    let again = save_cadence(&conn, Cadence::default(), None, "2026-12-12").unwrap();
    assert!(again.finished.is_empty());
}
