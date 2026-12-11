//! `nigel email` — the client email templates Settings → Emails edits: list
//! them, show one, set it, reset it, preview it from a sample record and send
//! that sample to yourself as a test.

use rusqlite::Connection;

use nigel_core::db::get_connection;
use nigel_core::error::{NigelError, Result};
use nigel_core::fmt::printable;
use nigel_core::invoicing::client_emails::{sample, send_test};
use nigel_core::invoicing::email_templates::{self, EmailKind, EmailTemplateView, SavedTemplate};
use nigel_core::invoicing::greeting::{format_email_preview, EmailPreview};
use nigel_core::settings::{
    get_data_dir, invoicing_config_from, notice_config_from, try_load_settings,
};

fn open_books() -> Result<Connection> {
    get_connection(&get_data_dir().join("nigel.db"))
}

fn kind_of(key: &str) -> Result<EmailKind> {
    EmailKind::from_key(key).ok_or_else(|| {
        let known: Vec<&str> = EmailKind::ALL.iter().map(|k| k.key()).collect();
        NigelError::Invalid(format!(
            "There is no email called {}. The emails are: {}.",
            printable(key),
            known.join(", ")
        ))
    })
}

fn state(view: &EmailTemplateView) -> &'static str {
    match (&view.problem, view.edited) {
        (Some(_), _) => "Needs attention",
        (None, true) => "Edited",
        (None, false) => "Default",
    }
}

/// One line per email: its key, whether it is edited, and its name, with the
/// problem under any saved template that cannot be used.
pub(crate) fn format_list(views: &[EmailTemplateView]) -> String {
    let width = views.iter().map(|v| v.key.len()).max().unwrap_or(0);
    let state_width = views.iter().map(|v| state(v).len()).max().unwrap_or(0);
    views
        .iter()
        .map(|v| {
            let mut line = format!("{:width$}  {:state_width$}  {}\n", v.key, state(v), v.label);
            if let Some(problem) = &v.problem {
                line.push_str(&format!(
                    "{:width$}  {}\n",
                    "",
                    printable(&format!(
                        "{problem} Fix it with `nigel email set {}` or `nigel email reset {}`.",
                        v.key, v.key
                    ))
                ));
            }
            line
        })
        .collect()
}

/// The template in effect and the placeholders it may name.
pub(crate) fn format_show(view: &EmailTemplateView) -> String {
    let mut out = format!(
        "{} ({}), {}\n{}\n",
        view.label,
        view.key,
        state(view).to_lowercase(),
        view.description,
    );
    if let Some(problem) = &view.problem {
        out.push_str(&format!(
            "\nThis saved template cannot be used: {}\n",
            printable(problem)
        ));
    }
    out.push_str(&format!(
        "\nSubject:\n  {}\n\nBody:\n",
        printable(&view.subject)
    ));
    for line in view.body.lines() {
        if line.trim().is_empty() {
            out.push('\n');
        } else {
            out.push_str(&format!("  {}\n", printable(line)));
        }
    }
    out.push_str("\nPlaceholders:\n");
    for p in &view.placeholders {
        let mut notes = Vec::new();
        if p.required {
            notes.push("required in the body");
        }
        if !p.in_subject {
            notes.push("body only");
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join(", "))
        };
        out.push_str(&format!("  ${{{}}}{notes} {}\n", p.name, p.description));
    }
    out
}

fn view(conn: &Connection, kind: EmailKind) -> Result<EmailTemplateView> {
    EmailTemplateView::load(conn, kind)
}

/// The saved template, or a refusal that says how to fix it.
fn in_effect(conn: &Connection, kind: EmailKind) -> Result<SavedTemplate> {
    SavedTemplate::load(conn, kind).map_err(|e| {
        NigelError::Invalid(format!(
            "{e} Fix it with `nigel email set {key}`, or go back to the default with `nigel email reset {key}`.",
            key = kind.key()
        ))
    })
}

pub fn list() -> Result<()> {
    let conn = open_books()?;
    print!("{}", format_list(&email_templates::list(&conn)?));
    Ok(())
}

pub fn show(key: &str) -> Result<()> {
    let kind = kind_of(key)?;
    let conn = open_books()?;
    print!("{}", format_show(&view(&conn, kind)?));
    Ok(())
}

/// The text of `--body` or `--body-file`; `-` reads standard input.
fn body_text(body: Option<String>, body_file: Option<String>) -> Result<Option<String>> {
    match (body, body_file) {
        (Some(body), None) => Ok(Some(body)),
        (None, Some(path)) if path == "-" => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
            Ok(Some(text))
        }
        (None, Some(path)) => Ok(Some(std::fs::read_to_string(&path)?)),
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err(NigelError::Invalid(
            "Give the body once: --body or --body-file, not both.".into(),
        )),
    }
}

/// Change the subject, the body or both; a part not given keeps what is in
/// effect.
pub fn set(
    key: &str,
    subject: Option<String>,
    body: Option<String>,
    body_file: Option<String>,
) -> Result<()> {
    let kind = kind_of(key)?;
    let body = body_text(body, body_file)?;
    if subject.is_none() && body.is_none() {
        return Err(NigelError::Invalid(
            "Nothing to change: give --subject, --body or --body-file.".into(),
        ));
    }
    let conn = open_books()?;
    let current = view(&conn, kind)?;
    let saved = email_templates::save(
        &conn,
        kind,
        subject.as_deref().unwrap_or(&current.subject),
        body.as_deref().unwrap_or(&current.body),
    )?;
    println!(
        "Saved the {} email{}.",
        kind.label().to_lowercase(),
        if saved.is_edited() {
            ""
        } else {
            "; it matches the default, so the default is in effect"
        }
    );
    Ok(())
}

pub fn reset(key: &str) -> Result<()> {
    let kind = kind_of(key)?;
    let conn = open_books()?;
    email_templates::reset(&conn, kind)?;
    println!(
        "The {} email is back to the default.",
        kind.label().to_lowercase()
    );
    Ok(())
}

/// The email in effect, filled from a sample record.
pub fn preview(key: &str) -> Result<()> {
    let kind = kind_of(key)?;
    let conn = open_books()?;
    let template = in_effect(&conn, kind)?;
    print!("{}", format_email_preview(&sample(&conn, kind, &template)?));
    Ok(())
}

/// The email in effect, filled from a sample record, marked as a test and
/// sent to notify_email alone, the address Nigel's notices to you go to.
pub fn test(key: &str) -> Result<()> {
    let kind = kind_of(key)?;
    let conn = open_books()?;
    let settings = try_load_settings()?;
    let to = notice_config_from(&settings)
        .recipient
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| {
            NigelError::Invalid(
                "There is no address of yours to send a test to. Set notify_email, the address Nigel's notices to you go to, and try again.".into(),
            )
        })?;
    let mailer = nigel_core::invoicing::wiring::build_test_mailer(
        &invoicing_config_from(&settings),
        &nigel_core::invoicing::wiring::company_name(&conn),
    )
    .map_err(|e| {
        NigelError::Invalid(format!("A test cannot be sent until email is set up: {e}"))
    })?;
    let template = in_effect(&conn, kind)?;
    let sent = send_test(&conn, kind, &template, &to, &mailer)?;
    println!(
        "Sent a test of the {} email to {}. No client received it.\n",
        kind.label().to_lowercase(),
        printable(&sent.to)
    );
    print!(
        "{}",
        format_email_preview(&EmailPreview {
            emails: vec![sent],
            link_placeholders: Vec::new(),
        })
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_marks_each_email_default_or_edited() {
        let mut views: Vec<EmailTemplateView> = EmailKind::ALL
            .iter()
            .map(|k| EmailTemplateView::of(*k, &SavedTemplate::default()))
            .collect();
        views[1].edited = true;
        let text = format_list(&views);
        assert_eq!(text.lines().count(), EmailKind::ALL.len());
        assert!(text.lines().next().unwrap().starts_with("invoice "));
        assert!(
            text.contains("reminder               Edited   Payment reminder"),
            "{text}"
        );
        assert!(text.contains("Default  Signed copy"), "{text}");
    }

    #[test]
    fn a_broken_template_is_listed_as_needing_attention_with_how_to_fix_it() {
        let mut views: Vec<EmailTemplateView> = EmailKind::ALL
            .iter()
            .map(|k| EmailTemplateView::of(*k, &SavedTemplate::default()))
            .collect();
        views[1].edited = true;
        views[1].problem = Some("The body must include ${payLink}.".into());
        let text = format_list(&views);
        assert_eq!(text.lines().count(), EmailKind::ALL.len() + 1);
        assert!(
            text.contains("reminder               Needs attention  Payment reminder\n"),
            "{text}"
        );
        assert!(
            text.contains("The body must include ${payLink}. Fix it with `nigel email set reminder` or `nigel email reset reminder`."),
            "{text}"
        );
        let shown = format_show(&views[1]);
        assert!(
            shown.starts_with("Payment reminder (reminder), needs attention\n"),
            "{shown}"
        );
        assert!(
            shown.contains(
                "This saved template cannot be used: The body must include ${payLink}.\n"
            ),
            "{shown}"
        );
    }

    #[test]
    fn show_prints_the_template_and_marks_required_and_body_only_placeholders() {
        let text = format_show(&EmailTemplateView::of(
            EmailKind::Invoice,
            &SavedTemplate::default(),
        ));
        assert!(text.starts_with("Invoice (invoice), default\n"), "{text}");
        assert!(text.contains("Subject:\n  Invoice #${invoiceNumber} from ${companyName}\n"));
        assert!(text.contains("  Pay now: ${payLink}\n"), "{text}");
        assert!(
            text.contains("  ${payLink} (required in the body) "),
            "{text}"
        );
        assert!(text.contains("  ${lineItems} (body only) "), "{text}");
    }

    #[test]
    fn an_unknown_email_names_the_ones_there_are() {
        let err = kind_of("invoices").unwrap_err();
        assert!(
            err.to_string()
                .contains("invoice, reminder, document-signer"),
            "{err}"
        );
        assert!(body_text(Some("a".into()), Some("b".into())).is_err());
    }
}
