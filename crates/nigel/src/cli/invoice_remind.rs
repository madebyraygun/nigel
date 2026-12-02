use nigel_core::db::get_connection;
use nigel_core::error::{NigelError, Result};
use nigel_core::invoicing::document::money;
use nigel_core::invoicing::invoices::get_invoice_by_number;
use nigel_core::invoicing::reminders::{
    preview_reminders, run_reminders, set_reminders_enabled, Delivery, Reminded, ReminderRunReport,
    ReminderSenders, Skipped,
};
use nigel_core::invoicing::wiring::{build_reminder_clients, company_name};
use nigel_core::settings::{
    get_data_dir, invoicing_config, reminder_policy_from, save_settings, try_load_settings,
};

const ENABLE_HINT: &str = "nigel invoice remind enable";

/// An offset as a reader says it: `3 days before due`, `7 days after due`.
pub(crate) fn offset_label(offset: i64) -> String {
    let days = |n: i64| if n == 1 { "day" } else { "days" };
    match offset {
        0 => "on the due date".to_string(),
        n if n < 0 => format!("{} {} before due", -n, days(-n)),
        n => format!("{n} {} after due", days(n)),
    }
}

fn offset_list(offsets: &[i64]) -> String {
    offsets
        .iter()
        .map(|offset| format!("{offset:+}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Send every reminder due. The command a cron job or a launchd agent runs.
///
/// With the global switch off it says so and exits clean, so a cron line
/// installed ahead of the decision is harmless. The exit status is non-zero
/// when a reminder that was due did not go.
pub fn run(today: &str, dry_run: bool) -> Result<()> {
    let policy = reminder_policy_from(&try_load_settings()?);
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;

    let report = if dry_run || !policy.enabled {
        preview_reminders(&conn, today, &policy)?
    } else {
        let clients = build_reminder_clients(invoicing_config(), &company_name(&conn))?;
        for warning in clients.warnings() {
            eprintln!("notice: {warning}");
        }
        run_reminders(
            &conn,
            today,
            &policy,
            Delivery::Send(&ReminderSenders {
                mailer: clients.mail(),
                public_base: clients.public_base(),
            }),
        )?
    };

    print_report(&report);
    if report.has_failures() {
        return Err(NigelError::Other(
            "Some reminders were not sent. See the lines above.".to_string(),
        ));
    }
    Ok(())
}

fn headline(report: &ReminderRunReport) -> String {
    if !report.enabled {
        return format!("Reminders are off. Nothing was sent. Turn them on with `{ENABLE_HINT}`.");
    }
    let due = report
        .reminders
        .iter()
        .filter(|r| r.offset_days.is_some())
        .count();
    if report.dry_run {
        return format!("Dry run: {due} reminder(s) would be sent. Nothing was sent or recorded.");
    }
    let sent = report.reminders.iter().filter(|r| r.sent).count();
    format!("Sent {sent} reminder(s).")
}

fn line(reminded: &Reminded, dry_run: bool) -> String {
    let state = match (&reminded.not_sent, reminded.offset_days) {
        (Some(reason), _) => format!("not sent: {reason}"),
        (None, Some(offset)) if dry_run => format!("would send ({})", offset_label(offset)),
        (None, Some(offset)) => format!("sent ({})", offset_label(offset)),
        (None, None) => "nothing to send".to_string(),
    };
    let passed = if reminded.superseded.is_empty() {
        String::new()
    } else {
        format!("  passed over: {}", offset_list(&reminded.superseded))
    };
    format!(
        "  #{}  {}  {}  due {}  {state}{passed}",
        reminded.number,
        reminded.client_name,
        money(reminded.balance, &reminded.currency),
        reminded.due_date,
    )
}

fn print_report(report: &ReminderRunReport) {
    println!("{}", headline(report));
    for reminded in &report.reminders {
        println!("{}", line(reminded, report.dry_run));
    }
    for skipped in &report.skipped {
        println!("{}", skipped_line(skipped));
    }
}

fn skipped_line(skipped: &Skipped) -> String {
    format!(
        "  #{}  {}  skipped: {}",
        skipped.number, skipped.client_name, skipped.reason
    )
}

/// The per-invoice switch.
pub fn set_for_invoice(number: i64, enabled: bool) -> Result<()> {
    let conn = get_connection(&get_data_dir().join("nigel.db"))?;
    let invoice = get_invoice_by_number(&conn, number)?;
    set_reminders_enabled(&conn, invoice.id, enabled)?;
    if !enabled {
        println!("Reminders are off for invoice #{number}. It will not be chased.");
        return Ok(());
    }
    println!("Reminders are on for invoice #{number}.");
    if !try_load_settings()?.reminders_enabled {
        println!(
            "Reminders are off for this installation, so nothing is sent until `{ENABLE_HINT}`."
        );
    }
    Ok(())
}

/// The global switch, in settings.json.
pub fn set_global(enabled: bool) -> Result<()> {
    let mut settings = try_load_settings()?;
    settings.reminders_enabled = enabled;
    save_settings(&settings)?;
    if !enabled {
        println!("Reminders are off. `nigel invoice remind run` sends nothing.");
        return Ok(());
    }
    let policy = reminder_policy_from(&settings);
    if policy.offsets().is_empty() {
        println!(
            "Reminders are on, but `reminder_offsets` in settings.json is empty, \
             so there is nothing to send."
        );
        return Ok(());
    }
    println!(
        "Reminders are on. Cadence: {} days from each invoice's due date.",
        offset_list(policy.offsets())
    );
    println!(
        "`nigel invoice remind run` sends what is due; schedule it daily. \
         `nigel invoice remind run --dry-run` shows what the first run will send."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reminded() -> Reminded {
        Reminded {
            invoice_id: 1,
            number: 1249,
            client_name: "Cedar Systems".into(),
            due_date: "2026-08-14".into(),
            balance: 2400.0,
            currency: "USD".into(),
            offset_days: Some(14),
            superseded: vec![1, 7],
            sent: true,
            not_sent: None,
        }
    }

    fn report(reminders: Vec<Reminded>, dry_run: bool) -> ReminderRunReport {
        ReminderRunReport {
            enabled: true,
            dry_run,
            reminders,
            skipped: Vec::new(),
        }
    }

    #[test]
    fn offsets_read_as_distances_from_the_due_date() {
        assert_eq!(offset_label(-3), "3 days before due");
        assert_eq!(offset_label(-1), "1 day before due");
        assert_eq!(offset_label(0), "on the due date");
        assert_eq!(offset_label(1), "1 day after due");
        assert_eq!(offset_label(30), "30 days after due");
        assert_eq!(offset_list(&[-3, 1, 7]), "-3, +1, +7");
    }

    #[test]
    fn a_sent_line_names_the_invoice_the_balance_and_what_was_passed_over() {
        assert_eq!(
            line(&reminded(), false),
            "  #1249  Cedar Systems  $2,400.00  due 2026-08-14  sent (14 days after due)  \
             passed over: +1, +7"
        );
    }

    #[test]
    fn a_dry_run_line_says_would_send() {
        let text = line(&reminded(), true);
        assert!(
            text.contains("would send (14 days after due)"),
            "got: {text}"
        );
    }

    #[test]
    fn an_unsent_line_carries_the_reason() {
        let unsent = Reminded {
            sent: false,
            not_sent: Some("client 'Cedar Systems' has no email".into()),
            ..reminded()
        };
        let text = line(&unsent, false);
        assert!(
            text.contains("not sent: client 'Cedar Systems' has no email"),
            "got: {text}"
        );
    }

    #[test]
    fn a_skipped_line_names_the_invoice_and_the_reason() {
        let skipped = Skipped {
            invoice_id: 2,
            number: 1100,
            client_name: "Harbor & Vale".into(),
            reason: nigel_core::invoicing::reminders::NEVER_SENT_FROM_NIGEL,
        };
        assert_eq!(
            skipped_line(&skipped),
            "  #1100  Harbor & Vale  skipped: no payment link — it was never sent from Nigel, \
             so there may be no page to point at"
        );
    }

    #[test]
    fn the_headline_says_which_kind_of_run_it_was() {
        let off = ReminderRunReport::default();
        assert!(headline(&off).starts_with("Reminders are off."));
        assert_eq!(
            headline(&report(vec![reminded()], false)),
            "Sent 1 reminder(s)."
        );
        assert_eq!(
            headline(&report(vec![reminded()], true)),
            "Dry run: 1 reminder(s) would be sent. Nothing was sent or recorded."
        );
        // An invoice whose due offsets all fell behind one already sent is
        // listed, and is not counted as a send.
        let passed_only = Reminded {
            offset_days: None,
            sent: false,
            ..reminded()
        };
        assert_eq!(
            headline(&report(vec![passed_only], false)),
            "Sent 0 reminder(s)."
        );
    }
}
