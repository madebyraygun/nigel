use rusqlite::Connection;

use nigel_core::db::get_connection;
use nigel_core::error::{NigelError, Result};
use nigel_core::invoicing::cadence::{
    sample_dates, save_cadence, Cadence, CadenceSource, PassOver,
};
use nigel_core::invoicing::document::money;
use nigel_core::invoicing::greeting::{format_email_preview, EmailPreview};
use nigel_core::invoicing::invoices::get_invoice_by_number;
use nigel_core::invoicing::reminders::{
    held_back_alert, preview_reminder_emails, preview_reminders, reminder_policy,
    reminder_policy_turning_on, reminders_switched_on, run_reminders, set_reminders_enabled,
    switch_reminders_off, switch_reminders_on, Delivery, Reminded, ReminderRunReport,
    ReminderSenders, SendState, Skipped,
};
use nigel_core::invoicing::stripe::StripeClient;
use nigel_core::invoicing::sync::SyncReport;
use nigel_core::invoicing::wiring::{build_reminder_clients, company_name};
use nigel_core::settings::{get_data_dir, invoicing_config_from, try_load_settings};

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

/// How many passed-over offsets a line names before it abbreviates.
const OFFSETS_SHOWN: usize = 5;

/// `-3, +1, +7`; a long list keeps its first and last few:
/// `-3, +7, +14 … +105, +112 (17 in all)`.
fn offset_list(offsets: &[i64]) -> String {
    let join = |offsets: &[i64]| {
        offsets
            .iter()
            .map(|offset| format!("{offset:+}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if offsets.len() <= OFFSETS_SHOWN {
        return join(offsets);
    }
    format!(
        "{} … {} ({} in all)",
        join(&offsets[..3]),
        join(&offsets[offsets.len() - 2..]),
        offsets.len()
    )
}

fn open_books() -> Result<Connection> {
    get_connection(&get_data_dir().join("nigel.db"))
}

/// Send every reminder due. The command a cron job or a launchd agent runs.
///
/// With the global switch off it says so and exits clean, so a cron line
/// installed ahead of the decision is harmless. A live run reconciles Stripe
/// payments first and refuses without a Stripe key; a dry run syncs nothing and
/// previews against the payments already recorded. The exit status is non-zero
/// when a reminder that was due did not go, or went and was not recorded.
///
/// `show_email`, on a dry run, prints each email in full after the list.
pub fn run(today: &str, dry_run: bool, show_email: bool) -> Result<()> {
    let settings = try_load_settings()?;
    let conn = open_books()?;
    let policy = reminder_policy(&conn, settings.reminder_offsets.as_deref())?;

    let report = if dry_run {
        let public_base = invoicing_config_from(&settings).public_base_url;
        preview_reminder_emails(&conn, today, &policy, public_base.as_deref())?
    } else if !policy.enabled {
        println!("{}", headline(&ReminderRunReport::default()));
        return Ok(());
    } else {
        let cfg = invoicing_config_from(&settings);
        let secret_key = cfg.stripe_secret_key.clone().ok_or_else(|| {
            NigelError::Invalid(
                "stripe_secret_key is not set. A reminder run checks Stripe for payments first, \
                 so it never chases a client for a balance they have paid; set the key, or turn \
                 reminders off with `nigel invoice remind disable`."
                    .to_string(),
            )
        })?;
        let gateway = StripeClient { secret_key };
        let data_dir = get_data_dir();
        let republish_cfg = invoicing_config_from(&settings);
        let clients = build_reminder_clients(cfg, &company_name(&conn))?;
        for warning in clients.warnings() {
            eprintln!("notice: {warning}");
        }
        let report = run_reminders(
            &conn,
            today,
            &policy,
            Delivery::Send(&ReminderSenders {
                mailer: clients.mail(),
                public_base: clients.public_base(),
                gateway: &gateway,
            }),
        )?;
        if let Some(sync) = &report.sync {
            for line in sync_lines(sync) {
                eprintln!("{line}");
            }
            for warning in crate::cli::invoice::republish_all(
                &conn,
                &sync.recorded_invoices,
                &republish_cfg,
                &data_dir,
            ) {
                eprintln!("notice: {warning}");
            }
        }
        crate::cli::notify::deliver(&conn);
        if let Some(alert) = held_back_alert(&report) {
            let outcome = nigel_core::notices::alert_configured(&conn, &alert, today);
            eprintln!(
                "notice: reminders held back by the email template; {}",
                outcome.line()
            );
        }
        report
    };

    print_report(&report);
    if let Some(problem) = &report.template_problem {
        eprintln!(
            "notice: no reminder was sent, because the saved payment reminder template cannot be used: {problem} Fix it in Settings \u{2192} Emails, or with `nigel email show reminder`."
        );
    }
    for note in &report.notes {
        eprintln!("notice: {note}");
    }
    if show_email {
        print!("{}", email_previews(&report));
    }
    if report.has_failures() {
        return Err(NigelError::Other(
            "Some reminders were not sent, or went and could not be recorded. \
             See the lines above."
                .to_string(),
        ));
    }
    Ok(())
}

/// `nigel invoice remind run --dry-run --through`: each day's run from `from`
/// through `through`, simulated on a copy of the books.
pub fn simulate(from: &str, through: &str) -> Result<()> {
    let settings = try_load_settings()?;
    let conn = open_books()?;
    let scratch = std::env::temp_dir().join(format!(
        "nigel-remind-simulation-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let days = nigel_core::invoicing::reminders::simulate_reminders(
        &conn,
        &scratch,
        from,
        through,
        settings.reminder_offsets.as_deref(),
    );
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", scratch.display()));
    }
    print!("{}", simulation_text(from, through, &days?));
    Ok(())
}

/// The days of a simulation, as `simulate` prints them.
fn simulation_text(from: &str, through: &str, days: &[(String, ReminderRunReport)]) -> String {
    let mut out = format!(
        "Runs simulated each day from {from} through {through}, going by the payments recorded \
         so far. Nothing was sent and the books are unchanged.\n"
    );
    let mut count = 0;
    for (day, report) in days {
        let lines: Vec<String> = report
            .reminders
            .iter()
            .filter(|r| r.state != SendState::NothingToSend)
            .map(|r| {
                let mut shown = r.clone();
                if shown.state == SendState::Sent {
                    count += 1;
                    shown.state = SendState::WouldSend;
                }
                line(&shown)
            })
            .collect();
        if !lines.is_empty() {
            out.push_str(&format!("{day}\n{}\n", lines.join("\n")));
        }
    }
    if let Some((_, first)) = days.first() {
        if !first.skipped.is_empty() {
            out.push_str("Not reminded:\n");
            for skipped in &first.skipped {
                out.push_str(&format!("{}\n", skipped_line(skipped)));
            }
        }
    }
    out.push_str(&format!("{count} reminder(s) in {} day(s).\n", days.len()));
    out
}

/// What the payment sync before a live run did, as `notice:` lines.
fn sync_lines(sync: &SyncReport) -> Vec<String> {
    let mut lines: Vec<String> = sync
        .failures
        .iter()
        .map(|f| {
            format!(
                "notice: invoice sync failed for #{}: {}",
                f.number, f.message
            )
        })
        .collect();
    if sync.recorded > 0 {
        lines.push(format!(
            "notice: recorded {} new invoice payment(s)",
            sync.recorded
        ));
    }
    lines
}

fn due_count(report: &ReminderRunReport) -> usize {
    report
        .reminders
        .iter()
        .filter(|r| r.offset_days.is_some())
        .count()
}

fn headline(report: &ReminderRunReport) -> String {
    let due = due_count(report);
    match (report.enabled, report.dry_run) {
        (false, true) => format!(
            "Reminders are off. If they were on, the first run would send {due} reminder(s), \
             going by the payments recorded so far. Nothing was synced, sent or recorded. \
             Turn them on with `{ENABLE_HINT}`."
        ),
        (false, false) => format!(
            "Reminders are off. Nothing was sent. `nigel invoice remind run --dry-run` shows \
             what the first run would send; turn them on with `{ENABLE_HINT}`."
        ),
        (true, true) => format!(
            "Dry run: {due} reminder(s) would be sent, going by the payments recorded so far. \
             Nothing was synced, sent or recorded."
        ),
        (true, false) => {
            let sent = report.reminders.iter().filter(|r| r.state.sent()).count();
            format!("Sent {sent} reminder(s).")
        }
    }
}

fn line(reminded: &Reminded) -> String {
    let label = reminded.offset_days.map(offset_label).unwrap_or_default();
    let state = match &reminded.state {
        SendState::NothingToSend => "nothing to send".to_string(),
        SendState::WouldSend => format!("would send ({label})"),
        SendState::Sent => format!("sent ({label})"),
        SendState::NotSent(reason) => format!("not sent: {reason}"),
        SendState::SentUnrecorded(reason) => {
            format!("sent ({label}), but recording it failed: {reason}. It will not be sent again")
        }
        SendState::Unconfirmed(reason) => format!(
            "unconfirmed ({label}): {reason}. It will not be sent again; the Mailgun log says \
             whether it went"
        ),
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

fn print_lines(report: &ReminderRunReport) {
    for reminded in &report.reminders {
        println!("{}", line(reminded));
    }
    for skipped in &report.skipped {
        println!("{}", skipped_line(skipped));
    }
}

fn print_report(report: &ReminderRunReport) {
    println!("{}", headline(report));
    print_lines(report);
}

/// Every email a dry run would send, as the terminal preview prints them, or
/// a line saying there are none.
fn email_previews(report: &ReminderRunReport) -> String {
    let emails: Vec<_> = report
        .reminders
        .iter()
        .filter_map(|r| r.email.clone())
        .collect();
    if emails.is_empty() {
        return "No reminder emails to show.\n".to_string();
    }
    format!(
        "\n{}",
        format_email_preview(&EmailPreview {
            emails,
            link_placeholders: Vec::new(),
        })
    )
}

fn skipped_line(skipped: &Skipped) -> String {
    format!(
        "  #{}  {}  skipped: {}",
        skipped.number, skipped.client_name, skipped.reason
    )
}

/// The per-invoice switch.
pub fn set_for_invoice(number: i64, enabled: bool) -> Result<()> {
    let conn = open_books()?;
    let invoice = get_invoice_by_number(&conn, number)?;
    let resumed = set_reminders_enabled(&conn, invoice.id, enabled, &crate::cli::today())?;
    if !enabled {
        println!("Reminders are off for invoice #{number}. It will not be chased.");
        return Ok(());
    }
    if resumed {
        println!(
            "Reminders are on for invoice #{number}, and it stays chased: it gets the next step \
             of the cadence on its day; steps that already fell are passed over."
        );
    } else {
        println!("Reminders are on for invoice #{number}.");
    }
    if !reminders_switched_on(&conn)? {
        println!("Reminders are off for these books, so nothing is sent until `{ENABLE_HINT}`.");
    }
    Ok(())
}

/// The global switch, kept in the books it governs. Turning it on shows what
/// the first run would send and asks first; `yes` answers for a script.
pub fn set_global(enabled: bool, yes: bool, today: &str) -> Result<()> {
    let conn = open_books()?;
    if !enabled {
        switch_reminders_off(&conn)?;
        println!("Reminders are off. `nigel invoice remind run` sends nothing.");
        return Ok(());
    }
    if reminders_switched_on(&conn)? {
        println!("Reminders are already on for these books.");
        return Ok(());
    }
    let settings = try_load_settings()?;
    let legacy = settings.reminder_offsets.as_deref();
    let policy = reminder_policy_turning_on(&conn, legacy)?;
    if policy.is_empty() {
        println!(
            "`reminder_offsets` in settings.json is empty, so there is nothing to send. \
             Set a cadence with `nigel invoice remind cadence set`. Reminders stay off."
        );
        return Ok(());
    }
    let preview = preview_reminders(&conn, today, &policy)?;
    println!("Cadence: {}.", policy.cadence().summary());
    if let Some(note) = source_note(policy.source()) {
        println!("{note}");
    }
    println!(
        "The first run would send {} reminder(s), going by the payments recorded so far:",
        due_count(&preview)
    );
    print_lines(&preview);
    if !crate::cli::confirm_or_refuse(
        "Turn reminders on for these books? [y/N]",
        "Reminders were not turned on: confirm in a terminal, or pass --yes.",
        yes,
    )? {
        println!("Reminders stay off.");
        return Ok(());
    }
    switch_reminders_on(&conn, legacy, today)?;
    println!("Reminders are on. `nigel invoice remind run` sends what is due; schedule it daily.");
    Ok(())
}

/// What a reader needs told about where the cadence came from, if anything.
fn source_note(source: CadenceSource) -> Option<&'static str> {
    match source {
        CadenceSource::Books => None,
        CadenceSource::Default => Some("This is the default; no cadence is saved in these books."),
        CadenceSource::Settings => Some(
            "This comes from `reminder_offsets` in settings.json, which is deprecated. Save a \
             cadence in the books with `nigel invoice remind cadence set`, then remove the key.",
        ),
    }
}

/// How many repeating steps a sample schedule shows.
const SAMPLE_REPEATS: usize = 3;

/// The cadence as text: the summary, where it came from, the switch, and the
/// dates a sample invoice due on `due` would be reminded on.
fn cadence_text(cadence: &Cadence, source: CadenceSource, on: bool, due: &str) -> Result<String> {
    let due_day = chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d")
        .map_err(|_| NigelError::Invalid(format!("--due must be YYYY-MM-DD, got {due}")))?;
    let mut text = format!("Cadence: {}.\n", cadence.summary());
    if let Some(note) = source_note(source) {
        text.push_str(note);
        text.push('\n');
    }
    text.push_str(if on {
        "Reminders are on for these books.\n"
    } else {
        "Reminders are off for these books. Turn them on with `nigel invoice remind enable`.\n"
    });
    let (dates, more) = sample_dates(cadence, due_day, SAMPLE_REPEATS);
    text.push_str(&format!("\nFor an invoice due {due}:\n"));
    for date in &dates {
        text.push_str(&format!(
            "  {}  {}\n",
            date.date,
            offset_label(date.offset_days)
        ));
    }
    if let (true, Some(then)) = (more, cadence.repeat_phrase()) {
        text.push_str(&format!("  then {then}\n"));
    }
    Ok(text)
}

/// How far from today the sample invoice is due when no date is given.
const SAMPLE_DUE_IN_DAYS: i64 = 30;

/// `nigel invoice remind cadence`: the cadence these books run under, with
/// the dates a sample invoice due on `due` — 30 days from `today` by default —
/// would be reminded on.
pub fn show_cadence(due: Option<&str>, today: &str) -> Result<()> {
    let settings = try_load_settings()?;
    let conn = open_books()?;
    let policy = reminder_policy(&conn, settings.reminder_offsets.as_deref())?;
    let due = match due {
        Some(due) => due.to_string(),
        None => (chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d")
            .map_err(|e| NigelError::Other(e.to_string()))?
            + chrono::Duration::days(SAMPLE_DUE_IN_DAYS))
        .format("%Y-%m-%d")
        .to_string(),
    };
    print!(
        "{}",
        cadence_text(policy.cadence(), policy.source(), policy.enabled, &due)?
    );
    Ok(())
}

/// `nigel invoice remind cadence set`: save a cadence in these books.
pub fn set_cadence(cadence: Cadence, today: &str) -> Result<()> {
    let settings = try_load_settings()?;
    let conn = open_books()?;
    let legacy = settings.reminder_offsets.as_deref();
    let before = nigel_core::invoicing::cadence::resolve_cadence(&conn, legacy)
        .ok()
        .map(|(cadence, _)| cadence);
    let saved = save_cadence(&conn, cadence, legacy, today)?;
    println!("Cadence saved: {}.", saved.cadence.summary());
    if !saved.finished.is_empty() {
        println!(
            "These books now keep a cadence of their own. Marked finished — past the last \
             reminder of the cadence they used before — and taken out of reminders \
             (`nigel invoice remind on <number>` keeps one chased):"
        );
        for mark in &saved.finished {
            let invoice = nigel_core::invoicing::invoices::get_invoice(&conn, mark.invoice)?;
            let client = nigel_core::invoicing::clients::get_client(&conn, invoice.client_id)?;
            println!("  #{}  {}", invoice.number, client.name);
        }
    }
    let passes_over = reminder_policy(&conn, legacy)?.pass_over() == PassOver::BeforeToday;
    if before.as_ref() != Some(&saved.cadence) && passes_over {
        println!(
            "It takes effect at the next run: steps that fell before it for open invoices are \
             passed over, not sent late, and a run sends at most one reminder per invoice."
        );
    }
    if legacy.is_some() {
        println!(
            "`reminder_offsets` in settings.json is no longer read for these books; you can \
             remove it."
        );
    }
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
            state: SendState::Sent,
            email: None,
        }
    }

    fn report(reminders: Vec<Reminded>, enabled: bool, dry_run: bool) -> ReminderRunReport {
        ReminderRunReport {
            enabled,
            dry_run,
            reminders,
            ..ReminderRunReport::default()
        }
    }

    fn with(state: SendState) -> Reminded {
        Reminded {
            state,
            ..reminded()
        }
    }

    #[test]
    fn the_cadence_text_lists_a_sample_schedule_and_how_it_goes_on() {
        let text = cadence_text(
            &Cadence::default(),
            CadenceSource::Default,
            false,
            "2027-01-15",
        )
        .unwrap();
        assert_eq!(
            text,
            "Cadence: 3 days before, 7 days after, then every week until paid.\n\
             This is the default; no cadence is saved in these books.\n\
             Reminders are off for these books. Turn them on with `nigel invoice remind enable`.\n\
             \n\
             For an invoice due 2027-01-15:\n\
             \x20 2027-01-12  3 days before due\n\
             \x20 2027-01-22  7 days after due\n\
             \x20 2027-01-29  14 days after due\n\
             \x20 2027-02-05  21 days after due\n\
             \x20 2027-02-12  28 days after due\n\
             \x20 then every week until paid\n"
        );
    }

    #[test]
    fn a_cadence_from_settings_says_it_is_deprecated() {
        let text = cadence_text(
            &Cadence::from_offsets(&[-5, 10]),
            CadenceSource::Settings,
            true,
            "2027-01-15",
        )
        .unwrap();
        assert!(
            text.contains("settings.json, which is deprecated"),
            "{text}"
        );
        assert!(text.contains("Reminders are on"), "{text}");
        assert!(!text.contains("then every"), "{text}");
        assert!(cadence_text(
            &Cadence::default(),
            CadenceSource::Books,
            true,
            "15/01/2027"
        )
        .is_err());
    }

    #[test]
    fn offsets_read_as_distances_from_the_due_date() {
        assert_eq!(offset_label(-3), "3 days before due");
        assert_eq!(offset_label(-1), "1 day before due");
        assert_eq!(offset_label(0), "on the due date");
        assert_eq!(offset_label(1), "1 day after due");
        assert_eq!(offset_label(30), "30 days after due");
        assert_eq!(offset_list(&[-3, 1, 7]), "-3, +1, +7");
        let weekly: Vec<i64> = std::iter::once(-3).chain((1..=16).map(|w| w * 7)).collect();
        assert_eq!(offset_list(&weekly), "-3, +7, +14 … +105, +112 (17 in all)");
    }

    #[test]
    fn a_sent_line_names_the_invoice_the_balance_and_what_was_passed_over() {
        assert_eq!(
            line(&reminded()),
            "  #1249  Cedar Systems  $2,400.00  due 2026-08-14  sent (14 days after due)  \
             passed over: +1, +7"
        );
    }

    #[test]
    fn a_dry_run_line_says_would_send() {
        let text = line(&with(SendState::WouldSend));
        assert!(
            text.contains("would send (14 days after due)"),
            "got: {text}"
        );
    }

    #[test]
    fn an_unsent_line_carries_the_reason() {
        let text = line(&with(SendState::NotSent(
            "client 'Cedar Systems' has no email".into(),
        )));
        assert!(
            text.contains("not sent: client 'Cedar Systems' has no email"),
            "got: {text}"
        );
    }

    #[test]
    fn a_send_that_was_not_recorded_reads_as_sent_never_as_not_sent() {
        let text = line(&with(SendState::SentUnrecorded(
            "database is locked".into(),
        )));
        assert!(text.contains("sent (14 days after due), but recording it failed"));
        assert!(!text.contains("not sent"), "got: {text}");
        assert!(text.contains("will not be sent again"));
        let unrecorded = report(
            vec![with(SendState::SentUnrecorded("locked".into()))],
            true,
            false,
        );
        assert_eq!(headline(&unrecorded), "Sent 1 reminder(s).");
        assert!(unrecorded.has_failures());
    }

    #[test]
    fn an_unconfirmed_send_says_it_will_not_be_retried() {
        let text = line(&with(SendState::Unconfirmed("timed out".into())));
        assert!(text.contains("unconfirmed (14 days after due): timed out"));
        assert!(text.contains("will not be sent again"));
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
        assert!(headline(&off).starts_with("Reminders are off. Nothing was sent."));
        assert_eq!(
            headline(&report(vec![reminded()], true, false)),
            "Sent 1 reminder(s)."
        );
        assert_eq!(
            headline(&report(vec![with(SendState::WouldSend)], true, true)),
            "Dry run: 1 reminder(s) would be sent, going by the payments recorded so far. \
             Nothing was synced, sent or recorded."
        );
        let first = headline(&report(vec![with(SendState::WouldSend)], false, true));
        assert!(
            first.contains("the first run would send 1 reminder(s)"),
            "{first}"
        );
        // An invoice whose due offsets all fell behind one already sent is
        // listed, and is not counted as a send.
        let passed_only = Reminded {
            offset_days: None,
            state: SendState::NothingToSend,
            ..reminded()
        };
        assert_eq!(
            headline(&report(vec![passed_only], true, false)),
            "Sent 0 reminder(s)."
        );
    }

    #[test]
    fn show_email_prints_each_email_in_full_and_needs_a_dry_run() {
        use nigel_core::invoicing::greeting::{PreviewEmail, PreviewRole};
        let email = PreviewEmail {
            label: None,
            role: PreviewRole::Client,
            to: "Pat Example <pat@cedar.test>".into(),
            cc: Vec::new(),
            subject: "Reminder: invoice 1249".into(),
            body: "Hi Pat,\n\nInvoice 1249 was due 2026-08-14.\n\nThanks,\nInitech".into(),
            attachments: Vec::new(),
        };
        let text = email_previews(&report(
            vec![Reminded {
                email: Some(email),
                ..with(SendState::WouldSend)
            }],
            true,
            true,
        ));
        for line in [
            "To: Pat Example <pat@cedar.test>",
            "Subject: Reminder: invoice 1249",
            "Hi Pat,\n\nInvoice 1249 was due 2026-08-14.\n\nThanks,\nInitech",
        ] {
            assert!(text.contains(line), "missing {line:?} in:\n{text}");
        }
        assert_eq!(
            email_previews(&report(vec![], true, true)),
            "No reminder emails to show.\n"
        );

        use clap::Parser;
        let parse = |args: &[&str]| {
            crate::cli::Cli::try_parse_from(
                ["nigel", "invoice", "remind", "run"].iter().chain(args),
            )
        };
        assert!(parse(&["--show-email"]).is_err(), "--show-email alone");
        assert!(parse(&["--dry-run", "--show-email"]).is_ok());
    }

    #[test]
    fn a_live_run_refuses_a_date_other_than_today() {
        use clap::Parser;
        let live = crate::cli::Cli::try_parse_from([
            "nigel",
            "invoice",
            "remind",
            "run",
            "--today",
            "2026-09-01",
        ]);
        assert!(live.is_err(), "--today without --dry-run");
        assert!(crate::cli::Cli::try_parse_from([
            "nigel",
            "invoice",
            "remind",
            "run",
            "--today",
            "2026-09-01",
            "--dry-run",
        ])
        .is_ok());
    }
}
