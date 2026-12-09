//! Delivering the queued operator notices from a terminal run.
use rusqlite::Connection;

use nigel_core::fmt::printable;
use nigel_core::invoicing::wiring::deliver_notices;
use nigel_core::notices::NoticeReport;
use nigel_core::settings::{invoicing_config, notice_config};

/// The `notice:` lines a run prints for what its delivery did.
pub fn format_notice_report(report: &NoticeReport) -> Vec<String> {
    let mut lines: Vec<String> = report
        .failure_lines()
        .iter()
        .map(|l| format!("notice: {}", printable(l)))
        .collect();
    if report.sent > 0 {
        lines.push(format!(
            "notice: emailed {} operator notice(s)",
            report.sent
        ));
    }
    lines
}

/// Send whatever notices are queued, best-effort: the event they describe is
/// already recorded, so nothing here can fail the command.
pub fn deliver(conn: &Connection) {
    match deliver_notices(conn, &notice_config(), &invoicing_config()) {
        Ok(report) => {
            for line in format_notice_report(&report) {
                eprintln!("{line}");
            }
        }
        Err(e) => eprintln!(
            "notice: operator notices skipped: {}",
            printable(&e.to_string())
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nigel_core::notices::{NoticeFailure, NoticeKind};

    #[test]
    fn a_failure_and_the_sent_count_print_as_notices() {
        let report = NoticeReport {
            sent: 2,
            skipped: 0,
            failures: vec![NoticeFailure {
                kind: NoticeKind::InvoicePayment,
                about: Some("invoice #1249".into()),
                message: "mailgun 503: unavailable".into(),
            }],
        };
        assert_eq!(
            format_notice_report(&report),
            vec![
                "notice: operator notice for invoice #1249 not sent, will retry: mailgun 503: unavailable",
                "notice: emailed 2 operator notice(s)",
            ]
        );
    }

    #[test]
    fn a_quiet_run_prints_nothing() {
        let report = NoticeReport {
            skipped: 3,
            ..NoticeReport::default()
        };
        assert!(format_notice_report(&report).is_empty());
    }
}
