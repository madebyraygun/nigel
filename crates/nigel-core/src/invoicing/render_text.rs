//! The plain-text bodies of the invoice email and the payment reminder.
//!
//! The email deliberately carries no HTML: mail clients render a full web page
//! badly, and the page itself is one click away. What a client reads in their
//! mail client is this text — the same figures the page and the PDF draw,
//! through the same [`MoneySummary`] and [`meta_rows`] — plus the link that
//! opens the published page and the PDF riding as the attachment.

use crate::invoicing::document::{meta_rows, money, payment_lines, terms_block_text, MoneySummary};
use crate::models::{Invoice, InvoiceLineItem};

/// The parts of an invoice email drawn from the invoice itself, each the text
/// of one block, empty when the invoice has nothing for it. The built-in body
/// and an edited template place the same text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InvoiceBlocks {
    /// `Invoice ID: …`, `Issue Date: …` and the other metadata rows.
    pub details: String,
    /// One line per item: description, quantity, unit amount and amount.
    pub line_items: String,
    /// `Total: …` and, when they apply, `Paid` and `Balance due`.
    pub totals: String,
    /// The invoice's notes, trimmed.
    pub notes: String,
    /// Terms long enough to need their own block; single-line terms ride
    /// beside the due date in `details` instead.
    pub terms: String,
    /// The payment instructions, one line each.
    pub payment: String,
}

impl InvoiceBlocks {
    pub fn of(
        invoice: &Invoice,
        items: &[InvoiceLineItem],
        money_summary: &MoneySummary,
        payment_instructions: &str,
    ) -> Self {
        Self {
            details: meta_rows(invoice)
                .iter()
                .map(|row| format!("{}: {}", row.label, row.value))
                .collect::<Vec<_>>()
                .join("\n"),
            line_items: items
                .iter()
                .map(|i| {
                    format!(
                        "{}  {} x {}  {}",
                        i.description,
                        i.quantity,
                        money(i.unit_amount, &invoice.currency),
                        money(i.line_total, &invoice.currency)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            totals: money_summary
                .lines()
                .iter()
                .map(|line| format!("{}: {}", line.label, money(line.amount, &invoice.currency)))
                .collect::<Vec<_>>()
                .join("\n"),
            notes: invoice
                .notes
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
            // The same rule as the page and the PDF, decided by the same
            // function.
            terms: terms_block_text(invoice).unwrap_or_default().to_string(),
            payment: payment_lines(payment_instructions).join("\n"),
        }
    }
}

/// Render the email body for one invoice.
///
/// `greeting`, when there is one, is the operator's own opening paragraph and
/// comes first. `subject` is the message's own subject line, repeated as the
/// next line so a client whose reader hides headers still sees who is billing
/// them. `page_url` is the published page — the one artifact that can take a
/// payment.
pub fn render_email_text(
    invoice: &Invoice,
    items: &[InvoiceLineItem],
    money_summary: &MoneySummary,
    payment_instructions: &str,
    subject: &str,
    page_url: &str,
    greeting: Option<&str>,
) -> String {
    let parts = InvoiceBlocks::of(invoice, items, money_summary, payment_instructions);
    let mut blocks: Vec<String> = greeting.map(str::to_string).into_iter().collect();
    blocks.push(subject.to_string());
    blocks.push(parts.details);
    blocks.push(parts.line_items);
    blocks.push(parts.totals);
    blocks.push(format!("Pay now: {page_url}"));
    if !parts.notes.is_empty() {
        blocks.push(format!("Notes:\n{}", parts.notes));
    }
    if !parts.terms.is_empty() {
        blocks.push(format!("Terms:\n{}", parts.terms));
    }
    if !parts.payment.is_empty() {
        blocks.push(format!("Payment:\n{}", parts.payment));
    }
    blocks.push("The invoice is also attached as a PDF.".into());
    blocks.join("\n\n")
}

/// `n` days, singular for one.
fn days(n: i64) -> String {
    if n == 1 {
        "1 day".to_string()
    } else {
        format!("{n} days")
    }
}

/// Where an invoice stands against its due date in a few words, for a
/// reminder greeting's `${dueStatus}`: `due in 3 days`, `due today`,
/// `2 days overdue`.
pub fn due_status(days_past_due: i64) -> String {
    match days_past_due {
        0 => "due today".to_string(),
        n if n < 0 => format!("due in {}", days(-n)),
        n => format!("{} overdue", days(n)),
    }
}

/// The reminder's sentence on where the invoice stands: `Invoice 1249 was due
/// 2026-08-14 — 28 days ago.`, `… is due today, …`, `… is due … — in 3 days.`,
/// or, with no due date, `Invoice 1249 is awaiting payment.`
pub fn due_summary(invoice: &Invoice, days_past_due: i64) -> String {
    let number = invoice.number;
    match (invoice.due_date.as_deref(), days_past_due) {
        (None, _) => format!("Invoice {number} is awaiting payment."),
        (Some(due), 0) => format!("Invoice {number} is due today, {due}."),
        (Some(due), n) if n > 0 => {
            format!("Invoice {number} was due {due} \u{2014} {} ago.", days(n))
        }
        (Some(due), n) => format!("Invoice {number} is due {due} \u{2014} in {}.", days(-n)),
    }
}

/// Render the body of a payment reminder.
///
/// Short on purpose: which invoice, how far it is from its due date, what is
/// still outstanding, and the link. No line items and no attachment — both are
/// one click away on the page, and repeating them makes a reminder read as a
/// second invoice.
///
/// The figure is `money_summary.balance`, the one the page and the PDF print
/// as the balance due, so a partially paid invoice quotes the remainder.
/// `days_past_due` is the run date minus the due date: positive reads as a
/// chase, zero and negative as a heads-up. An invoice with no due date is
/// never reminded; one that reaches here anyway gets the sentence without a
/// date rather than an invented one.
///
/// `greeting`, filled already, is the operator's own opening paragraph; absent,
/// or blank once filled, the body opens with the sentence above. The sign-off
/// is the caller's, as on every email.
pub fn render_reminder_text(
    invoice: &Invoice,
    money_summary: &MoneySummary,
    days_past_due: i64,
    page_url: &str,
    greeting: Option<&str>,
) -> String {
    let opening = due_summary(invoice, days_past_due);
    greeting
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .into_iter()
        .chain([
            opening,
            format!(
                "Amount outstanding: {}",
                money(money_summary.balance, &invoice.currency)
            ),
            format!("Pay now: {page_url}"),
            "If you've already paid, please ignore this.".to_string(),
        ])
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::{render_email_text, render_reminder_text};
    use crate::invoicing::document::MoneySummary;
    use crate::models::{Invoice, InvoiceLineItem};

    fn item(description: &str, quantity: f64, unit_amount: f64) -> InvoiceLineItem {
        InvoiceLineItem {
            id: None,
            invoice_id: None,
            description: description.into(),
            quantity,
            unit_amount,
            line_total: quantity * unit_amount,
            position: 0,
        }
    }

    fn invoice() -> Invoice {
        Invoice {
            id: 1,
            number: 1248,
            client_id: 1,
            issue_date: "2026-08-04".into(),
            due_date: Some("2026-09-03".into()),
            status: "draft".into(),
            currency: "USD".into(),
            subtotal: 190.0,
            tax: 0.0,
            total: 190.0,
            notes: Some("Thanks for your business".into()),
            terms: Some("Net 30".into()),
            token: "tok".into(),
            stripe_payment_link_id: None,
            stripe_payment_link_url: None,
            published_at: None,
            voided_at: None,
        }
    }

    fn summary(total: f64, paid: f64) -> MoneySummary {
        MoneySummary {
            subtotal: total,
            tax: 0.0,
            total,
            paid,
            balance: total - paid,
            credit: 0.0,
        }
    }

    fn body() -> String {
        render_email_text(
            &invoice(),
            &[item("Consulting", 1.0, 100.0), item("Hosting", 2.0, 45.0)],
            &summary(190.0, 0.0),
            "",
            "Invoice #1248 from Bluepeak LLC",
            "https://billing.example.test/i/tok/index.html",
            None,
        )
    }

    fn body_with(greeting: Option<&str>) -> String {
        render_email_text(
            &invoice(),
            &[item("Consulting", 1.0, 100.0)],
            &summary(100.0, 0.0),
            "",
            "Invoice #1248 from Initech",
            "https://billing.example.test/i/tok/index.html",
            greeting,
        )
    }

    #[test]
    fn a_greeting_is_the_opening_paragraph_above_the_subject_line() {
        let text = body_with(Some("Hi Acme team,\nThanks for a great month."));
        assert!(
            text.starts_with(
                "Hi Acme team,\nThanks for a great month.\n\nInvoice #1248 from Initech\n\n"
            ),
            "got: {text}"
        );
        // Nothing else moves: the rest is the body without a greeting.
        assert_eq!(
            text.split_once("\n\n").unwrap().1,
            body_with(None),
            "only the opening paragraph differs"
        );
    }

    #[test]
    fn the_body_opens_with_the_subject_line() {
        assert!(
            body().starts_with("Invoice #1248 from Bluepeak LLC"),
            "got: {}",
            body()
        );
    }

    #[test]
    fn the_metadata_rows_are_the_shared_ones() {
        let text = body();
        assert!(text.contains("Invoice ID: 1248"), "got: {text}");
        assert!(text.contains("Issue Date: 2026-08-04"), "got: {text}");
        // Single-line terms fold into the due date, exactly as on the page and
        // the PDF.
        assert!(
            text.contains("Due Date: 2026-09-03 (Net 30)"),
            "got: {text}"
        );
    }

    #[test]
    fn every_line_item_appears_with_quantity_unit_and_amount() {
        let text = body();
        assert!(
            text.contains("Consulting  1 x $100.00  $100.00"),
            "got: {text}"
        );
        assert!(text.contains("Hosting  2 x $45.00  $90.00"), "got: {text}");
    }

    #[test]
    fn the_money_lines_are_the_summary_lines() {
        let text = render_email_text(
            &invoice(),
            &[item("Consulting", 1.0, 100.0)],
            &summary(100.0, 40.0),
            "",
            "Invoice #1248",
            "https://x.test/i/t/index.html",
            None,
        );
        assert!(text.contains("Total: $100.00"), "got: {text}");
        assert!(text.contains("Paid: $40.00"), "got: {text}");
        assert!(text.contains("Balance due: $60.00"), "got: {text}");
    }

    #[test]
    fn the_pay_line_carries_the_page_url() {
        assert!(
            body().contains("Pay now: https://billing.example.test/i/tok/index.html"),
            "got: {}",
            body()
        );
    }

    #[test]
    fn the_attachment_sentence_closes_the_body() {
        assert!(
            body()
                .trim_end()
                .ends_with("The invoice is also attached as a PDF."),
            "got: {}",
            body()
        );
    }

    #[test]
    fn notes_and_payment_instructions_appear_when_set() {
        let text = render_email_text(
            &invoice(),
            &[item("Consulting", 1.0, 100.0)],
            &summary(100.0, 0.0),
            "Wells Fargo\nRouting 121000248",
            "Invoice #1248",
            "https://x.test/i/t/index.html",
            None,
        );
        assert!(
            text.contains("Notes:\nThanks for your business"),
            "got: {text}"
        );
        assert!(
            text.contains("Payment:\nWells Fargo\nRouting 121000248"),
            "got: {text}"
        );
    }

    #[test]
    fn multi_line_terms_get_their_own_block() {
        let mut inv = invoice();
        inv.terms = Some("Net 30.\nLate fee 1.5%/mo.".into());
        let text = render_email_text(
            &inv,
            &[item("Consulting", 1.0, 100.0)],
            &summary(100.0, 0.0),
            "",
            "Invoice #1248",
            "https://x.test/i/t/index.html",
            None,
        );
        assert!(text.contains("Due Date: 2026-09-03\n"), "got: {text}");
        assert!(
            text.contains("Terms:\nNet 30.\nLate fee 1.5%/mo."),
            "got: {text}"
        );
    }

    #[test]
    fn absent_values_omit_their_blocks() {
        let inv = Invoice {
            due_date: None,
            notes: None,
            terms: None,
            ..invoice()
        };
        let text = render_email_text(
            &inv,
            &[item("Consulting", 1.0, 100.0)],
            &summary(100.0, 0.0),
            "",
            "Invoice #1248",
            "https://x.test/i/t/index.html",
            None,
        );
        assert!(text.contains("Consulting"), "not vacuous: {text}");
        for absence in ["Due Date", "Notes", "Terms", "Payment:", "Paid"] {
            assert!(!text.contains(absence), "{absence} survived: {text}");
        }
    }

    #[test]
    fn a_non_usd_invoice_names_its_currency() {
        let mut inv = invoice();
        inv.currency = "EUR".into();
        let text = render_email_text(
            &inv,
            &[item("Consulting", 1.0, 100.0)],
            &summary(100.0, 0.0),
            "",
            "Invoice #1248",
            "https://x.test/i/t/index.html",
            None,
        );
        assert!(
            text.contains("Consulting  1 x EUR 100.00  EUR 100.00"),
            "got: {text}"
        );
        assert!(text.contains("Total: EUR 100.00"), "got: {text}");
        assert!(!text.contains('$'), "got: {text}");
    }

    const PAGE: &str = "https://billing.example.test/i/ab12cd34/index.html";

    fn due_on(due: &str, total: f64) -> Invoice {
        Invoice {
            number: 1249,
            due_date: Some(due.into()),
            subtotal: total,
            total,
            ..invoice()
        }
    }

    #[test]
    fn a_past_due_reminder_is_a_chase_and_reads_whole() {
        let inv = due_on("2026-08-14", 2400.0);
        assert_eq!(
            render_reminder_text(&inv, &MoneySummary::of(&inv, 0.0), 28, PAGE, None),
            "Invoice 1249 was due 2026-08-14 \u{2014} 28 days ago.\n\n\
             Amount outstanding: $2,400.00\n\n\
             Pay now: https://billing.example.test/i/ab12cd34/index.html\n\n\
             If you've already paid, please ignore this."
        );
    }

    #[test]
    fn a_reminder_opens_with_the_greeting() {
        let inv = due_on("2026-08-14", 2400.0);
        let summary = MoneySummary::of(&inv, 0.0);
        assert_eq!(
            render_reminder_text(&inv, &summary, 2, PAGE, Some("Hi Cedar Systems,")),
            "Hi Cedar Systems,\n\n\
             Invoice 1249 was due 2026-08-14 \u{2014} 2 days ago.\n\n\
             Amount outstanding: $2,400.00\n\n\
             Pay now: https://billing.example.test/i/ab12cd34/index.html\n\n\
             If you've already paid, please ignore this."
        );
        let bare = render_reminder_text(&inv, &summary, 2, PAGE, None);
        assert_eq!(
            render_reminder_text(&inv, &summary, 2, PAGE, Some("  ")),
            bare,
            "a blank greeting adds no empty paragraph"
        );
    }

    #[test]
    fn the_due_status_reads_like_the_body_and_counts_one_day_singular() {
        use super::due_status;
        assert_eq!(due_status(-3), "due in 3 days");
        assert_eq!(due_status(-1), "due in 1 day");
        assert_eq!(due_status(0), "due today");
        assert_eq!(due_status(1), "1 day overdue");
        assert_eq!(due_status(28), "28 days overdue");
    }

    #[test]
    fn a_before_due_reminder_is_a_heads_up() {
        let inv = due_on("2026-08-14", 2400.0);
        let text = render_reminder_text(&inv, &MoneySummary::of(&inv, 0.0), -3, PAGE, None);
        assert!(
            text.starts_with("Invoice 1249 is due 2026-08-14 \u{2014} in 3 days.\n\n"),
            "got: {text}"
        );
        assert!(!text.contains("was due"), "got: {text}");
        assert!(!text.contains("ago"), "got: {text}");
        // Everything under the opening sentence is the same body.
        let chase = render_reminder_text(&inv, &MoneySummary::of(&inv, 0.0), 7, PAGE, None);
        assert_eq!(
            text.split_once("\n\n").unwrap().1,
            chase.split_once("\n\n").unwrap().1
        );
    }

    #[test]
    fn one_day_is_singular_either_side_and_the_due_date_itself_says_today() {
        let inv = due_on("2026-08-14", 2400.0);
        let at = |days| render_reminder_text(&inv, &MoneySummary::of(&inv, 0.0), days, PAGE, None);
        assert!(at(1).contains("\u{2014} 1 day ago."), "got: {}", at(1));
        assert!(at(-1).contains("\u{2014} in 1 day."), "got: {}", at(-1));
        assert!(
            at(0).starts_with("Invoice 1249 is due today, 2026-08-14."),
            "got: {}",
            at(0)
        );
    }

    #[test]
    fn a_partially_paid_reminder_quotes_the_remainder_the_summary_calls_the_balance() {
        let inv = due_on("2026-08-14", 2400.0);
        let summary = MoneySummary::of(&inv, 1000.0);
        let text = render_reminder_text(&inv, &summary, 7, PAGE, None);
        assert!(
            text.contains("Amount outstanding: $1,400.00"),
            "got: {text}"
        );
        assert!(!text.contains("2,400.00"), "the original total: {text}");
        // The same figure the page and the PDF print as the balance due.
        let balance = summary
            .lines()
            .into_iter()
            .find(|line| line.label == "Balance due")
            .unwrap()
            .amount;
        assert!(
            text.contains(&crate::invoicing::document::money(balance, "USD")),
            "got: {text}"
        );
    }

    #[test]
    fn a_reminder_carries_no_line_items_notes_terms_or_attachment_sentence() {
        let inv = Invoice {
            notes: Some("Thanks for your business".into()),
            terms: Some("Net 30.\nLate fee 1.5%/mo.".into()),
            ..due_on("2026-08-14", 2400.0)
        };
        let text = render_reminder_text(&inv, &MoneySummary::of(&inv, 0.0), 7, PAGE, None);
        for absent in [
            "Consulting",
            "Thanks for your business",
            "Late fee",
            "Notes",
            "Terms",
            "Total",
            "attached",
            "PDF",
        ] {
            assert!(!text.contains(absent), "{absent} rode along: {text}");
        }
        assert_eq!(text.split("\n\n").count(), 4, "four short blocks: {text}");
    }

    #[test]
    fn a_non_usd_reminder_names_its_currency() {
        let inv = Invoice {
            currency: "EUR".into(),
            ..due_on("2026-08-14", 2400.0)
        };
        let text = render_reminder_text(&inv, &MoneySummary::of(&inv, 0.0), 7, PAGE, None);
        assert!(
            text.contains("Amount outstanding: EUR 2,400.00"),
            "got: {text}"
        );
        assert!(!text.contains('$'), "got: {text}");
    }

    #[test]
    fn a_reminder_with_no_due_date_invents_none() {
        let inv = Invoice {
            due_date: None,
            ..due_on("2026-08-14", 2400.0)
        };
        let text = render_reminder_text(&inv, &MoneySummary::of(&inv, 0.0), 0, PAGE, None);
        assert!(
            text.starts_with("Invoice 1249 is awaiting payment.\n\n"),
            "got: {text}"
        );
    }

    #[test]
    fn the_body_is_plain_text_with_no_markup() {
        let text = render_email_text(
            &invoice(),
            &[item("A <fancy> item & co", 1.0, 100.0)],
            &summary(100.0, 0.0),
            "",
            "Invoice #1248",
            "https://x.test/i/t/index.html",
            None,
        );
        // No escaping and no tags of our own: the text goes into a text/plain
        // part, where `&amp;` would read literally.
        assert!(text.contains("A <fancy> item & co"), "got: {text}");
        assert!(!text.contains("&amp;"), "got: {text}");
        assert!(!text.contains("<p>"), "got: {text}");
    }
}
