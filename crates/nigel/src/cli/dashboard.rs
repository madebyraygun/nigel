use chrono::Datelike;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use rand::seq::SliceRandom;
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Bar, BarChart, BarGroup, Paragraph},
    Frame,
};

use crate::browser::{BrowseAction, RegisterBrowser};
use crate::cli::account_manager::{AccountAction, AccountManager};
use crate::cli::category_manager::{CategoryAction, CategoryManager};
use crate::cli::client_manager::{ClientAction, ClientManager};
use crate::cli::import_manager::{ImportAction, ImportScreen};
use crate::cli::invoice_manager::{InvoiceAction, InvoiceManager};
use crate::cli::load_manager::{LoadAction, LoadScreen};
use crate::cli::reconcile_manager::{ReconcileAction, ReconcileScreen};
use crate::cli::review::{HandleResult, TransactionReviewer};
use crate::cli::rules_manager::{RulesAction, RulesManager};
use crate::cli::settings_manager::{SettingsAction, SettingsManager};
use crate::cli::snake::{SnakeAction, SnakeGame};
use crate::cli::undo_manager::{UndoAction, UndoScreen};
use crate::tui::{money_span, ReportView, ReportViewAction, FOOTER_STYLE, HEADER_STYLE};
use nigel_core::db::get_connection;
use nigel_core::error::Result;
use nigel_core::fmt::number;
use nigel_core::reports;
use nigel_core::reviewer::{get_categories, get_flagged_transactions};
use nigel_core::settings::{settings_file_exists, try_data_dir, try_load_settings};

const GREETINGS: &[&str] = &[
    "Kettle's on.",
    "Right then, let's have a look at the numbers.",
    "Lovely day to reconcile, innit?",
    "Books won't balance themselves.",
    "Back again? Brilliant.",
    "Another day, another CSV.",
    "Shall we see where the money's gone?",
    "Pull up a chair.",
    "Everything's in order. Well, mostly.",
    "No surprises today. Well... let's not get ahead of ourselves.",
    "Fancy a quick look at the numbers?",
    "Ah, there you are.",
    "The spreadsheets send their regards.",
    "Right then, where were we?",
];

const MENU_ITEMS: &[(&str, char)] = &[
    ("[b] Browse the register", 'b'),
    ("[i] Import a statement", 'i'),
    ("[r] Review flagged transactions", 'r'),
    ("[c] Reconcile an account", 'c'),
    ("[a] Add or modify accounts", 'a'),
    ("[t] Edit chart of accounts", 't'),
    ("[u] View or edit categorization rules", 'u'),
    ("[z] Undo last import", 'z'),
    ("[n] Invoices", 'n'),
    ("[k] Clients", 'k'),
    ("[v] View Reports", 'v'),
    ("[l] Load a different data file", 'l'),
    ("[p] Settings", 'p'),
    ("[s] Snake", 's'),
];

/// Number of menu items in the left column; remainder goes in the right column.
const MENU_LEFT_COUNT: usize = 8;

const REPORT_TYPES: &[&str] = &[
    "Profit & Loss",
    "Expense Breakdown",
    "Tax Summary",
    "Cash Flow",
    "Transaction Register",
    "Flagged Transactions",
    "Cash Position",
    "K-1 Prep (1120-S)",
    "A/R Aging",
    "Export All Reports",
];

/// The picker for personal books: `REPORT_TYPES` without the K-1 prep
/// worksheet, which only means something under the business chart of accounts.
const PERSONAL_REPORT_TYPES: &[&str] = &[
    "Profit & Loss",
    "Expense Breakdown",
    "Tax Summary",
    "Cash Flow",
    "Transaction Register",
    "Flagged Transactions",
    "Cash Position",
    "A/R Aging",
    "Export All Reports",
];

/// The report slug behind each canonical picker index. `REPORT_TYPES`,
/// `enter_report_view_with_date`, `do_export` and `do_text_export` are all
/// keyed by that bare index; this is what the guard test holds them to.
const REPORT_SLUGS: &[&str] = &[
    "pnl", "expenses", "tax", "cashflow", "register", "flagged", "balance", "k1-prep", "aging",
];

/// Canonical index of the picker's Export All Reports row — one past the
/// report slugs, the "all reports" index `do_export`/`do_text_export`
/// understand.
const EXPORT_ALL_IDX: usize = REPORT_SLUGS.len();

/// Picker and export index of the transaction register.
const REGISTER_IDX: usize = 4;

/// The rows the report picker shows for the given profile. Personal books drop
/// the K-1 worksheet; every dispatch index below stays keyed to the business
/// list, with `canonical_report_idx` translating a picker selection back.
fn report_picker_items(profile: nigel_core::db::Profile) -> &'static [&'static str] {
    match profile {
        nigel_core::db::Profile::Business => REPORT_TYPES,
        nigel_core::db::Profile::Personal => PERSONAL_REPORT_TYPES,
    }
}

/// Translate a picker selection into the canonical report index the dispatch
/// functions match on. The personal list drops K-1 (canonical 7), so every
/// personal selection at or past that row — the Export All row included —
/// sits one short of its canonical index; business selections are already
/// canonical.
fn canonical_report_idx(profile: nigel_core::db::Profile, selection: usize) -> usize {
    match profile {
        nigel_core::db::Profile::Personal if selection >= 7 => selection + 1,
        _ => selection,
    }
}

enum DashboardScreen {
    Home,
    Browse(RegisterBrowser),
    Import(ImportScreen),
    Review(TransactionReviewer),
    Accounts(AccountManager),
    Categories(CategoryManager),
    Invoices(InvoiceManager),
    Clients(ClientManager),
    Rules(RulesManager),
    Reconcile(ReconcileScreen),
    Load(LoadScreen),
    ReportPicker { selection: usize },
    ReportView(Box<dyn ReportView>),
    Undo(UndoScreen),
    Settings(SettingsManager),
    Snake(SnakeGame),
}

/// What the home screen says about money owed: the total and the oldest
/// bucket still carrying a balance.
struct ArSummary {
    outstanding: f64,
    oldest_bucket: &'static str,
}

/// `None` when nothing is outstanding — the home screen then renders exactly
/// as it did before invoicing existed. `CENT_SLACK` is the slack every other
/// invoicing surface settles a balance with.
fn ar_summary(report: &nigel_core::invoicing::invoices::AgingReport) -> Option<ArSummary> {
    if report.outstanding < nigel_core::invoicing::invoices::CENT_SLACK {
        return None;
    }
    // The buckets run current → 90+, so the oldest with money in it is the last.
    let oldest = report
        .buckets
        .iter()
        .rev()
        .find(|b| b.total > nigel_core::invoicing::invoices::CENT_SLACK)?;
    Some(ArSummary {
        outstanding: report.outstanding,
        oldest_bucket: oldest.label,
    })
}

struct HomeData {
    total_income: f64,
    total_expenses: f64,
    net: f64,
    txn_count: i64,
    flagged_count: usize,
    balances: Vec<(String, f64)>,
    cashflow_labels: Vec<String>,
    cashflow_income: Vec<u64>,
    cashflow_expenses: Vec<u64>,
    cashflow_year_range: String,
    top_expenses: Vec<(String, f64)>,
    ar: Option<ArSummary>,
}

struct Dashboard {
    screen: DashboardScreen,
    greeting: String,
    menu_selection: usize,
    home_data: Option<HomeData>,
    pending_report_view: Option<usize>,
    pending_export: Option<usize>,
    pending_text_export: Option<usize>,
    status_message: Option<String>,
    needs_reload: bool,
    /// Tracks which report index is currently displayed (for reload on date change)
    current_report_idx: Option<usize>,
    update_notification: Option<String>,
    /// Which chart of accounts this database keeps books under; refreshed with
    /// the home data so a data-directory switch picks up the new profile.
    profile: nigel_core::db::Profile,
}

impl Dashboard {
    fn new(user_name: Option<String>, update_notification: Option<String>) -> Self {
        let mut rng = rand::thread_rng();
        let random_greeting = GREETINGS.choose(&mut rng).unwrap_or(&"Hello.").to_string();
        let first_name = user_name
            .as_deref()
            .and_then(|n| n.split_whitespace().next())
            .unwrap_or("");
        let greeting = if first_name.is_empty() {
            format!("Nigel: {random_greeting}")
        } else {
            format!("Hello, {first_name}. {random_greeting}")
        };
        Self {
            screen: DashboardScreen::Home,
            greeting,
            menu_selection: 0,
            home_data: None,
            pending_report_view: None,
            pending_export: None,
            pending_text_export: None,
            status_message: None,
            needs_reload: false,
            current_report_idx: None,
            update_notification,
            profile: nigel_core::db::Profile::default(),
        }
    }

    fn load_data(&mut self, conn: &rusqlite::Connection) -> Result<()> {
        let now = chrono::Local::now();
        let year = now.year();

        self.profile = nigel_core::db::get_profile(conn);

        let pnl = reports::get_pnl(conn, Some(year), None, None, None)?;
        let balance = reports::get_balance(conn)?;
        let cashflow = reports::get_cashflow(conn, None, None)?;
        let flagged = reports::get_flagged(conn)?;

        // Top expenses: rolling 3 months
        let three_months_ago = now - chrono::Duration::days(90);
        let expense_from = format!("{}", three_months_ago.format("%Y-%m-01"));
        let expense_to = format!("{}", now.format("%Y-%m-%d"));
        let recent_pnl =
            reports::get_pnl(conn, None, None, Some(&expense_from), Some(&expense_to))?;

        let txn_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM transactions", [], |row| row.get(0))?;

        let balances: Vec<(String, f64)> = balance
            .accounts
            .iter()
            .map(|a| (a.name.clone(), a.balance))
            .collect();

        // Rolling 12 months: take the most recent 12 entries
        let recent_months = if cashflow.months.len() > 12 {
            &cashflow.months[cashflow.months.len() - 12..]
        } else {
            &cashflow.months
        };

        let cashflow_labels: Vec<String> = recent_months
            .iter()
            .map(|m| {
                let parts: Vec<&str> = m.month.split('-').collect();
                if parts.len() == 2 {
                    match parts[1] {
                        "01" => "Jan",
                        "02" => "Feb",
                        "03" => "Mar",
                        "04" => "Apr",
                        "05" => "May",
                        "06" => "Jun",
                        "07" => "Jul",
                        "08" => "Aug",
                        "09" => "Sep",
                        "10" => "Oct",
                        "11" => "Nov",
                        "12" => "Dec",
                        _ => &m.month,
                    }
                    .to_string()
                } else {
                    m.month.clone()
                }
            })
            .collect();

        let cashflow_income: Vec<u64> = recent_months
            .iter()
            .map(|m| m.inflows.max(0.0) as u64)
            .collect();

        let cashflow_expenses: Vec<u64> = recent_months
            .iter()
            .map(|m| m.outflows.abs().max(0.0) as u64)
            .collect();

        // Derive year range from first/last cashflow months (e.g. "2025 - 26")
        let cashflow_year_range =
            if let (Some(first), Some(last)) = (recent_months.first(), recent_months.last()) {
                let first_year = &first.month[..4];
                let last_year = &last.month[..4];
                if first_year == last_year {
                    first_year.to_string()
                } else {
                    // Short form: "2025 - 26"
                    format!("{} - {}", first_year, &last_year[2..])
                }
            } else {
                String::new()
            };

        // Top 5 expense categories from rolling 3-month window
        let top_expenses: Vec<(String, f64)> = recent_pnl
            .expenses
            .iter()
            .take(5)
            .map(|e| (e.name.clone(), e.total.abs()))
            .collect();

        // `.ok()`, never `?`: an invoicing failure must not blank the dashboard,
        // and the same expression is the "only when open invoices exist" gate.
        let ar = nigel_core::invoicing::invoices::ar_aging_detail(conn, &crate::cli::today())
            .ok()
            .and_then(|report| ar_summary(&report));

        self.home_data = Some(HomeData {
            total_income: pnl.total_income,
            total_expenses: pnl.total_expenses,
            net: pnl.net,
            txn_count,
            flagged_count: flagged.len(),
            balances,
            cashflow_labels,
            cashflow_income,
            cashflow_expenses,
            cashflow_year_range,
            top_expenses,
            ar,
        });
        Ok(())
    }

    fn draw(&mut self, frame: &mut Frame) {
        if let DashboardScreen::Browse(ref mut browser) = self.screen {
            browser.draw_frame(frame);
            return;
        }
        if let DashboardScreen::Import(ref import) = self.screen {
            import.draw(frame);
            return;
        }
        if let DashboardScreen::Review(ref reviewer) = self.screen {
            reviewer.draw(frame);
            return;
        }
        if let DashboardScreen::Accounts(ref manager) = self.screen {
            manager.draw(frame);
            return;
        }
        if let DashboardScreen::Categories(ref mut manager) = self.screen {
            manager.draw(frame);
            return;
        }
        if let DashboardScreen::Invoices(ref mut manager) = self.screen {
            manager.draw(frame);
            return;
        }
        if let DashboardScreen::Clients(ref mut manager) = self.screen {
            manager.draw(frame);
            return;
        }
        if let DashboardScreen::Rules(ref mut rules) = self.screen {
            rules.draw(frame);
            return;
        }
        if let DashboardScreen::Reconcile(ref reconcile) = self.screen {
            reconcile.draw(frame);
            return;
        }
        if let DashboardScreen::Load(ref load) = self.screen {
            load.draw(frame);
            return;
        }
        if let DashboardScreen::ReportView(ref mut view) = self.screen {
            view.draw(frame);
            if let Some(msg) = &self.status_message {
                let area = frame.area();
                if area.height > 0 {
                    let status_area = Rect {
                        x: area.x,
                        y: area.y + area.height - 1,
                        width: area.width,
                        height: 1,
                    };
                    frame.render_widget(
                        Paragraph::new(format!(" {msg}")).style(Style::default().fg(Color::Yellow)),
                        status_area,
                    );
                }
            }
            return;
        }
        if let DashboardScreen::ReportPicker { selection } = self.screen {
            let footer = if canonical_report_idx(self.profile, selection) != EXPORT_ALL_IDX {
                " Up/Down=navigate  Enter=select  Esc/q=back"
            } else if cfg!(feature = "pdf") {
                " Up/Down=navigate  Enter=export all as PDF  t=export all as text  Esc/q=back"
            } else {
                " Up/Down=navigate  Enter/t=export all as text  Esc/q=back"
            };
            let items = report_picker_items(self.profile);
            self.draw_picker(frame, "View Reports", items, selection, footer);
            return;
        }
        if let DashboardScreen::Undo(ref undo) = self.screen {
            undo.draw(frame);
            return;
        }
        if let DashboardScreen::Settings(ref mgr) = self.screen {
            mgr.draw(frame);
            return;
        }
        if let DashboardScreen::Snake(ref mut game) = self.screen {
            game.draw(frame);
            return;
        }
        self.draw_home(frame);
    }

    fn draw_home(&self, frame: &mut Frame) {
        let area = frame.area();
        let border_style = Style::default().fg(Color::DarkGray);

        let menu_rows = MENU_LEFT_COUNT as u16 + 1;
        let has_update = self.update_notification.is_some();
        let has_ar = self.home_data.as_ref().is_some_and(|d| d.ar.is_some());

        let [header_area, sep1, update_area, stats_area, sep2, charts_area, sep3, menu_area, hints_area] =
            Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(if has_update { 1 } else { 0 }),
                Constraint::Length(if has_ar { 6 } else { 5 }),
                Constraint::Length(1),
                Constraint::Fill(1),
                Constraint::Length(1),
                Constraint::Length(menu_rows),
                Constraint::Length(1),
            ])
            .areas(area);

        if let Some(msg) = &self.update_notification {
            frame.render_widget(
                Paragraph::new(format!(" {msg}")).style(Style::default().fg(Color::Yellow)),
                update_area,
            );
        }

        // Header
        frame.render_widget(
            Paragraph::new(format!(" {}", self.greeting)).style(HEADER_STYLE),
            header_area,
        );

        // Thick separator lines
        let sep_line = "━".repeat(area.width as usize);
        let sep_widget = Paragraph::new(sep_line.as_str()).style(border_style);
        frame.render_widget(sep_widget.clone(), sep1);
        frame.render_widget(sep_widget.clone(), sep2);
        frame.render_widget(sep_widget.clone(), sep3);

        if let Some(data) = &self.home_data {
            // Stats + Balances — same 50/50 split used for charts below
            let [left_area, right_area] =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .areas(stats_area);

            // YTD summary — 1-space indent to align with "N" in " Nigel:"
            let mut stats_lines = vec![
                Line::from(vec![
                    Span::raw(" YTD Income      "),
                    money_span(data.total_income),
                ]),
                Line::from(vec![
                    Span::raw(" YTD Expenses    "),
                    money_span(data.total_expenses),
                ]),
                Line::from(vec![Span::raw(" Net Profit      "), money_span(data.net)]),
                Line::from(format!(" Transactions    {}", number(data.txn_count))),
                Line::from(format!(" Flagged         {}", data.flagged_count)),
            ];

            if let Some(ar) = &data.ar {
                let oldest_style = if ar.oldest_bucket == "current" {
                    FOOTER_STYLE
                } else {
                    Style::default().fg(Color::Yellow)
                };
                stats_lines.push(Line::from(vec![
                    Span::raw(" A/R Outstanding "),
                    money_span(ar.outstanding),
                    Span::styled(format!("  ({})", ar.oldest_bucket), oldest_style),
                ]));
            }
            frame.render_widget(Paragraph::new(stats_lines), left_area);

            // Account balances
            let mut balance_lines = vec![Line::from(Span::styled(
                " Account Balances",
                Style::default().add_modifier(Modifier::BOLD),
            ))];
            for (name, bal) in &data.balances {
                balance_lines.push(Line::from(vec![
                    Span::raw(format!(" {:<20}", name)),
                    money_span(*bal),
                ]));
            }
            frame.render_widget(Paragraph::new(balance_lines), right_area);

            // Charts — same 50/50 split so right column aligns with Account Balances
            let [chart_left, chart_right] =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .areas(charts_area);

            // Monthly Cash Flow bar chart with y-axis labels
            if !data.cashflow_labels.is_empty() {
                let income_style = Style::default().fg(crate::tui::GREEN);
                let expense_style = Style::default().fg(Color::Red);

                // Split: title row, gap, then chart
                let [chart_title_area, _chart_gap, chart_body] = Layout::vertical([
                    Constraint::Length(1),
                    Constraint::Length(1),
                    Constraint::Fill(1),
                ])
                .areas(chart_left);

                let chart_title = if data.cashflow_year_range.is_empty() {
                    " Monthly Cash Flow".to_string()
                } else {
                    format!(" Monthly Cash Flow {}", data.cashflow_year_range)
                };
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        chart_title,
                        Style::default().add_modifier(Modifier::BOLD),
                    )),
                    chart_title_area,
                );

                // Pick round y-axis tick values based on max data value
                let max_val = data
                    .cashflow_income
                    .iter()
                    .chain(data.cashflow_expenses.iter())
                    .copied()
                    .max()
                    .unwrap_or(1) as f64;

                // Round ticks: pick nice round numbers for the axis
                let (top_tick, mid_tick) = y_axis_ticks(max_val);
                let top_label = format_k(top_tick);
                let mid_label = format_k(mid_tick);
                let y_label_width = top_label.len().max(mid_label.len()) as u16 + 1;

                let [y_axis_area, bar_area] =
                    Layout::horizontal([Constraint::Length(y_label_width), Constraint::Fill(1)])
                        .areas(chart_body);

                // Y-axis labels: top tick near top, mid tick at middle
                let inner_height = bar_area.height.saturating_sub(1); // month labels
                let mid_row = inner_height / 2;
                let mut y_lines: Vec<Line> = Vec::new();
                for row in 0..inner_height {
                    if row == 0 {
                        y_lines.push(Line::from(Span::styled(
                            format!("{:>width$}", top_label, width = y_label_width as usize),
                            FOOTER_STYLE,
                        )));
                    } else if row == mid_row {
                        y_lines.push(Line::from(Span::styled(
                            format!("{:>width$}", mid_label, width = y_label_width as usize),
                            FOOTER_STYLE,
                        )));
                    } else {
                        y_lines.push(Line::from(""));
                    }
                }
                frame.render_widget(Paragraph::new(y_lines), y_axis_area);

                let groups: Vec<BarGroup> = data
                    .cashflow_labels
                    .iter()
                    .enumerate()
                    .map(|(i, label)| {
                        let inc = data.cashflow_income.get(i).copied().unwrap_or(0);
                        let exp = data.cashflow_expenses.get(i).copied().unwrap_or(0);
                        let bars = vec![
                            Bar::default().value(inc).style(income_style),
                            Bar::default().value(exp).style(expense_style),
                        ];
                        BarGroup::default()
                            .label(Line::from(label.as_str()))
                            .bars(&bars)
                    })
                    .collect();

                let mut chart = BarChart::default().bar_width(2).bar_gap(0).group_gap(1);
                for group in &groups {
                    chart = chart.data(group.clone());
                }
                frame.render_widget(chart, bar_area);
            }

            // Top Expenses — simple text table (no bars)
            if !data.top_expenses.is_empty() {
                let name_width = data
                    .top_expenses
                    .iter()
                    .map(|(n, _)| n.len())
                    .max()
                    .unwrap_or(10);

                let mut lines = vec![Line::from(Span::styled(
                    " Top Expenses (3 months)",
                    Style::default().add_modifier(Modifier::BOLD),
                ))];
                for (name, val) in &data.top_expenses {
                    lines.push(Line::from(vec![
                        Span::raw(format!(" {:<width$}  ", name, width = name_width)),
                        money_span(-val), // negative to show as expense (red)
                    ]));
                }
                frame.render_widget(Paragraph::new(lines), chart_right);
            }
        }

        // Command menu — 2 columns
        let flagged_count = self
            .home_data
            .as_ref()
            .map(|d| d.flagged_count)
            .unwrap_or(0);

        let [menu_title_area, menu_cols_area] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(menu_area);

        frame.render_widget(
            Paragraph::new(Span::styled(
                " What would you like to do?",
                Style::default().add_modifier(Modifier::BOLD),
            )),
            menu_title_area,
        );

        let [menu_left, menu_right] =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .areas(menu_cols_area);

        let left_lines: Vec<Line> = (0..MENU_LEFT_COUNT)
            .map(|i| self.menu_item_line(i, flagged_count))
            .collect();
        frame.render_widget(Paragraph::new(left_lines), menu_left);

        let right_lines: Vec<Line> = (MENU_LEFT_COUNT..MENU_ITEMS.len())
            .map(|i| self.menu_item_line(i, flagged_count))
            .collect();
        frame.render_widget(Paragraph::new(right_lines), menu_right);

        // Hints / status message
        if let Some(msg) = &self.status_message {
            frame.render_widget(
                Paragraph::new(format!(" {msg}")).style(Style::default().fg(Color::Yellow)),
                hints_area,
            );
        } else {
            frame.render_widget(
                Paragraph::new(" Up/Down=navigate  Enter=select  F5=refresh  q=quit")
                    .style(FOOTER_STYLE),
                hints_area,
            );
        }
    }

    fn draw_picker(
        &self,
        frame: &mut Frame,
        title: &str,
        items: &[&str],
        selection: usize,
        footer: &str,
    ) {
        let area = frame.area();
        let border_style = Style::default().fg(Color::DarkGray);

        let [header_area, sep, content_area, hints_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(area);

        frame.render_widget(
            Paragraph::new(format!(" {}", self.greeting)).style(HEADER_STYLE),
            header_area,
        );

        let sep_line = "━".repeat(area.width as usize);
        frame.render_widget(Paragraph::new(sep_line.as_str()).style(border_style), sep);

        let mut lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                format!(" {title}"),
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
        ];
        for (i, item) in items.iter().enumerate() {
            let marker = if i == selection { ">" } else { " " };
            let style = if i == selection {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            lines.push(Line::from(Span::styled(format!(" {marker} {item}"), style)));
        }
        frame.render_widget(Paragraph::new(lines), content_area);

        frame.render_widget(Paragraph::new(footer).style(FOOTER_STYLE), hints_area);
    }

    fn menu_item_line(&self, i: usize, flagged_count: usize) -> Line<'static> {
        let marker = if i == self.menu_selection { ">" } else { " " };
        let (item, _) = MENU_ITEMS[i];
        let label = if i == 2 {
            format!(" {marker} {item} ({flagged_count})")
        } else {
            format!(" {marker} {item}")
        };
        let style = if i == self.menu_selection {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        Line::from(Span::styled(label, style))
    }

    fn activate_menu_item(&mut self, idx: usize, conn: &rusqlite::Connection) {
        match idx {
            0 => self.screen = self.enter_browse(conn),
            1 => match ImportScreen::new(conn, &self.greeting) {
                Ok(screen) => self.screen = DashboardScreen::Import(screen),
                Err(e) => self.status_message = Some(format!("Error: {e}")),
            },
            2 => self.screen = self.enter_review(conn),
            3 => match ReconcileScreen::new(conn, &self.greeting) {
                Ok(screen) => self.screen = DashboardScreen::Reconcile(screen),
                Err(e) => self.status_message = Some(format!("Error: {e}")),
            },
            4 => self.screen = DashboardScreen::Accounts(AccountManager::new(conn, &self.greeting)),
            5 => {
                self.screen =
                    DashboardScreen::Categories(CategoryManager::new(conn, &self.greeting))
            }
            6 => self.screen = DashboardScreen::Rules(RulesManager::new(conn, &self.greeting)),
            7 => match UndoScreen::new(conn, &self.greeting) {
                Ok(screen) => self.screen = DashboardScreen::Undo(screen),
                Err(e) => self.status_message = Some(format!("Error: {e}")),
            },
            8 => {
                let offsets = nigel_core::settings::load_settings().reminder_offsets;
                let reminders =
                    nigel_core::invoicing::reminders::reminder_policy(conn, offsets.as_deref())
                        .unwrap_or_else(|_| {
                            nigel_core::invoicing::reminders::ReminderPolicy::with_cadence(
                                false,
                                nigel_core::invoicing::cadence::Cadence::default(),
                            )
                        });
                self.screen = DashboardScreen::Invoices(
                    InvoiceManager::new(conn, &self.greeting).with_reminder_policy(reminders),
                )
            }
            9 => self.screen = DashboardScreen::Clients(ClientManager::new(conn, &self.greeting)),
            10 => self.screen = DashboardScreen::ReportPicker { selection: 0 },
            11 => self.screen = DashboardScreen::Load(LoadScreen::new(&self.greeting)),
            12 => match SettingsManager::new(conn, &self.greeting) {
                Ok(mgr) => self.screen = DashboardScreen::Settings(mgr),
                Err(e) => self.status_message = Some(format!("Error: {e}")),
            },
            13 => self.screen = DashboardScreen::Snake(SnakeGame::new()),
            _ => {}
        }
    }

    fn handle_home_key(&mut self, code: KeyCode, conn: &rusqlite::Connection) -> bool {
        self.status_message = None;
        match code {
            KeyCode::Up => {
                self.menu_selection = self.menu_selection.saturating_sub(1);
            }
            KeyCode::Down => {
                self.menu_selection = (self.menu_selection + 1).min(MENU_ITEMS.len() - 1);
            }
            KeyCode::Char('q') => return true,
            KeyCode::Enter => self.activate_menu_item(self.menu_selection, conn),
            KeyCode::Char(ch) => {
                if let Some(idx) = MENU_ITEMS.iter().position(|(_, key)| *key == ch) {
                    self.activate_menu_item(idx, conn);
                }
            }
            _ => {}
        }
        false
    }

    /// Open the register browser on the full, unfiltered register. The browser
    /// is not a `ReportView`, so no report index is current while it is up.
    fn enter_browse(&mut self, conn: &rusqlite::Connection) -> DashboardScreen {
        self.current_report_idx = None;
        match reports::get_register(conn, None, None, None, None, &Default::default()) {
            Ok(data) => {
                // The dashboard's status line is never drawn while the browser
                // is up, so a category-load warning has to ride the browser's
                // own status line to be seen.
                let (categories, warning) = match get_categories(conn) {
                    Ok(c) => (c, None),
                    Err(e) => (
                        vec![],
                        Some(format!("Warning: could not load categories: {e}")),
                    ),
                };
                self.status_message = None;
                let mut browser = RegisterBrowser::new(
                    data.rows,
                    data.total,
                    "all transactions".to_string(),
                    categories,
                );
                browser.scroll_to_today();
                browser.set_export_hints(true);
                if let Some(warning) = warning {
                    browser.set_status(warning);
                }
                DashboardScreen::Browse(browser)
            }
            Err(e) => {
                self.status_message = Some(format!("Could not load register: {e}"));
                DashboardScreen::Home
            }
        }
    }

    fn enter_review(&mut self, conn: &rusqlite::Connection) -> DashboardScreen {
        let flagged = match get_flagged_transactions(conn) {
            Ok(f) => f,
            Err(e) => {
                self.status_message = Some(format!("Could not load flagged transactions: {e}"));
                return DashboardScreen::Home;
            }
        };
        if flagged.is_empty() {
            self.status_message = Some("No flagged transactions to review.".to_string());
            return DashboardScreen::Home;
        }
        let categories = match get_categories(conn) {
            Ok(c) => c,
            Err(e) => {
                self.status_message = Some(format!("Could not load categories: {e}"));
                return DashboardScreen::Home;
            }
        };
        self.status_message = None;
        DashboardScreen::Review(TransactionReviewer::new(flagged, categories))
    }

    fn enter_report_view(&mut self, idx: usize, conn: &rusqlite::Connection) -> DashboardScreen {
        self.enter_report_view_with_date(idx, conn, None, None)
    }

    fn enter_report_view_with_date(
        &mut self,
        idx: usize,
        conn: &rusqlite::Connection,
        year: Option<i32>,
        month: Option<String>,
    ) -> DashboardScreen {
        // The register delegates to the interactive browser
        if idx == REGISTER_IDX {
            return self.enter_browse(conn);
        }
        self.current_report_idx = None;
        let year = year.or_else(|| Some(chrono::Local::now().year()));
        let result = match idx {
            0 => super::report::view::build_pnl(month.clone(), year, None, None),
            1 => super::report::view::build_expenses(month.clone(), year),
            2 => super::report::view::build_tax(year),
            3 => super::report::view::build_cashflow(month.clone(), year),
            5 => super::report::view::build_flagged(),
            6 => super::report::view::build_balance(),
            7 => super::report::view::build_k1(year),
            8 => super::report::view::build_aging(),
            _ => return DashboardScreen::Home,
        };
        match result {
            Ok(mut view) => {
                view.set_export_hints(true);
                self.status_message = None;
                self.current_report_idx = Some(idx);
                DashboardScreen::ReportView(view)
            }
            Err(e) => {
                self.status_message = Some(format!("Error: {e}"));
                DashboardScreen::Home
            }
        }
    }
}

/// Pick nice round y-axis tick values (top and mid) given a max data value.
fn y_axis_ticks(max_val: f64) -> (f64, f64) {
    // Round steps: 1k, 2.5k, 5k, 10k, 25k, 50k, 100k, 250k, ...
    let steps = [
        1000.0, 2500.0, 5000.0, 10000.0, 25000.0, 50000.0, 100000.0, 250000.0, 500000.0, 1000000.0,
        2500000.0, 5000000.0, 10000000.0,
    ];
    let top = steps
        .iter()
        .copied()
        .find(|&s| s >= max_val)
        .unwrap_or(max_val);
    let mid = top / 2.0;
    (top, mid)
}

/// Format a dollar amount as compact "$Xk" or "$X.Xk" for thousands, "$XM" for millions.
fn format_k(val: f64) -> String {
    if val >= 1_000_000.0 {
        let m = val / 1_000_000.0;
        if m == m.floor() {
            format!("${}M", m as u64)
        } else {
            format!("${:.1}M", m)
        }
    } else if val >= 1000.0 {
        let k = val / 1000.0;
        if k == k.floor() {
            format!("${}k", k as u64)
        } else {
            format!("${:.1}k", k)
        }
    } else {
        format!("${}", val as u64)
    }
}

/// An export requested from inside the report viewer.
#[derive(Debug, Clone, Copy)]
enum ExportAction {
    #[cfg(feature = "pdf")]
    Pdf,
    Text,
}

/// Map a key press to the export it triggers, or `None` if the key is not an
/// export key and should be handled normally.
fn viewer_export_action(code: KeyCode) -> Option<ExportAction> {
    match code {
        #[cfg(feature = "pdf")]
        KeyCode::Char('e') => Some(ExportAction::Pdf),
        KeyCode::Char('t') => Some(ExportAction::Text),
        _ => None,
    }
}

/// Map a key press to the export it triggers inside the register browser, or
/// `None` if the key should be handled by the browser instead. The browser
/// binds `e` to inline category editing, so PDF export answers to `x` here.
fn browser_export_action(code: KeyCode) -> Option<ExportAction> {
    match code {
        #[cfg(feature = "pdf")]
        KeyCode::Char('x') => Some(ExportAction::Pdf),
        KeyCode::Char('t') => Some(ExportAction::Text),
        _ => None,
    }
}

/// The year an export should cover. The register is browsable and exportable
/// over an open date range; every other report needs a year and falls back to
/// the current one.
fn effective_year(idx: usize, year: Option<i32>) -> Option<i32> {
    if idx == REGISTER_IDX {
        year
    } else {
        year.or_else(|| Some(chrono::Local::now().year()))
    }
}

fn do_export(idx: usize, year: Option<i32>, month: Option<String>) -> Result<String> {
    #[cfg(not(feature = "pdf"))]
    {
        let _ = (idx, year, month);
        return Err(nigel_core::error::NigelError::Other(
            "PDF export requires the 'pdf' feature".into(),
        ));
    }
    #[cfg(feature = "pdf")]
    {
        let year = effective_year(idx, year);
        let path = match idx {
            0 => super::export::pnl(month.clone(), year, None, None, None)?,
            1 => super::export::expenses(month.clone(), year, None)?,
            2 => super::export::tax(year, None)?,
            3 => super::export::cashflow(month.clone(), year, None)?,
            4 => super::export::register(
                month.clone(),
                year,
                None,
                None,
                &Default::default(),
                "register",
                None,
            )?,
            5 => super::export::flagged(None)?,
            6 => super::export::balance(None)?,
            7 => super::export::k1(year, None)?,
            8 => super::export::aging(None)?,
            // `export::all` reads the profile itself and skips K-1 for
            // personal books.
            n if n == REPORT_SLUGS.len() => return super::export::all(year, None),
            _ => return Ok(String::new()),
        };
        Ok(format!("Exported {path}"))
    }
}

fn do_text_export(
    idx: usize,
    year: Option<i32>,
    month: Option<String>,
    profile: nigel_core::db::Profile,
) -> Result<String> {
    let year = effective_year(idx, year);

    if idx == REPORT_SLUGS.len() {
        // "All Reports" text export
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let dir = nigel_core::settings::try_data_dir()?.join("exports");
        std::fs::create_dir_all(&dir)?;
        let mut count = 0;
        let mut reports: Vec<(&str, Result<String>)> = vec![
            ("pnl", super::report::text::pnl(None, year, None, None)),
            ("expenses", super::report::text::expenses(None, year)),
            ("tax", super::report::text::tax(year)),
            ("cashflow", super::report::text::cashflow(None, year)),
            (
                "register",
                super::report::text::register(None, year, None, None, &Default::default()),
            ),
            ("flagged", super::report::text::flagged()),
            ("balance", super::report::text::balance()),
            ("aging", super::report::text::aging(&crate::cli::today())),
        ];
        if profile == nigel_core::db::Profile::Business {
            reports.push(("k1-prep", super::report::text::k1(year)));
        }
        let mut failed = Vec::new();
        for (name, result) in reports {
            match result {
                Ok(content) => {
                    let path = dir.join(format!("{name}-{date}.txt"));
                    std::fs::write(&path, content)?;
                    count += 1;
                }
                Err(_) => failed.push(name),
            }
        }
        let msg = format!("Exported {count} text reports to {}", dir.display());
        if failed.is_empty() {
            return Ok(msg);
        }
        return Ok(format!("{msg} (skipped: {})", failed.join(", ")));
    }

    let name = REPORT_SLUGS.get(idx).unwrap_or(&"report");
    let content = match idx {
        0 => super::report::text::pnl(month, year, None, None)?,
        1 => super::report::text::expenses(month, year)?,
        2 => super::report::text::tax(year)?,
        3 => super::report::text::cashflow(month, year)?,
        4 => super::report::text::register(month, year, None, None, &Default::default())?,
        5 => super::report::text::flagged()?,
        6 => super::report::text::balance()?,
        7 => super::report::text::k1(year)?,
        8 => super::report::text::aging(&crate::cli::today())?,
        _ => return Ok(String::new()),
    };

    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let dir = nigel_core::settings::try_data_dir()?.join("exports");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{name}-{date}.txt"));
    std::fs::write(&path, &content)?;
    Ok(format!("Exported {}", path.display()))
}

// ---------------------------------------------------------------------------
// Main entry point
// ---------------------------------------------------------------------------

/// The books `prepare_books` created, and what the onboarding asked for next.
struct PreparedBooks {
    db_path: std::path::PathBuf,
    post_setup_action: Option<super::onboarding::PostSetupAction>,
    /// What the plan asked for, to compare against what the database was
    /// actually seeded with.
    profile: nigel_core::db::Profile,
}

/// Turn a launch into books on disk, or `None` when there are none to make.
///
/// `onboarded` is `None` on a first run whose onboarding was skipped, and that
/// case creates nothing at all. `setup::run` writes settings.json, and an
/// absent settings.json is exactly what makes the next launch offer the
/// onboarding again — so creating books here would quietly turn a skip into a
/// decision the user never made. A returning launch passes `None` too, but it
/// is not a skip: those books already exist and still have to be opened.
fn prepare_books(
    is_first_run: bool,
    onboarded: Option<super::onboarding::OnboardingResult>,
) -> Result<Option<PreparedBooks>> {
    if is_first_run && onboarded.is_none() {
        return Ok(None);
    }

    let stored = try_load_settings()?;
    let mut plan = nigel_core::setup::SetupPlan {
        user_name: stored.user_name.clone(),
        company_name: String::new(),
        profile: nigel_core::db::Profile::default(),
        password: None,
        data_dir: std::path::PathBuf::from(&stored.data_dir),
    };
    let mut post_setup_action = None;
    if let Some(result) = onboarded {
        plan.user_name = result.user_name;
        plan.company_name = result.company_name;
        plan.profile = result.profile;
        plan.password = result.password.map(zeroize::Zeroizing::new);
        post_setup_action = Some(result.action);
    }

    let db_path = nigel_core::setup::run(&plan)?;
    Ok(Some(PreparedBooks {
        db_path,
        post_setup_action,
        profile: plan.profile,
    }))
}

pub fn run() -> Result<()> {
    // Every screen from here on owns the terminal, so a settings.json that
    // breaks mid-session is reported through `try_data_dir`'s error on a
    // status line, never printed into the alternate screen.
    nigel_core::settings::silence_unreadable_warning();

    // Returning users: show splash screen before dashboard
    let is_first_run = !settings_file_exists();
    if !is_first_run {
        let settings = try_load_settings()?;
        let db_path = std::path::PathBuf::from(&settings.data_dir).join("nigel.db");
        let needs_password = db_path.exists() && nigel_core::db::is_encrypted(&db_path)?;
        if needs_password {
            super::splash::run_with_password(&db_path)?;
        } else {
            super::splash::run()?;
        }
    }

    // First-run: show onboarding, then ensure data dir + DB exist
    let onboarded = if is_first_run {
        super::onboarding::run()?
    } else {
        None
    };
    let Some(prepared) = prepare_books(is_first_run, onboarded)? else {
        return Ok(());
    };
    let post_setup_action = prepared.post_setup_action;

    let conn = nigel_core::db::get_connection(&prepared.db_path)?;

    // The chosen profile only takes effect on a fresh database. If onboarding
    // ran against books that already exist (settings.json was deleted, or a
    // prior run was skipped after the database was created), say so — the
    // same courtesy `nigel init --profile` extends — instead of leaving the
    // user believing they switched charts.
    let mut profile_notice = None;
    if post_setup_action.is_some() {
        let seeded = nigel_core::db::get_profile(&conn);
        if seeded != prepared.profile {
            profile_notice = Some(format!(
                "These books already keep {} records; the {} choice was ignored.",
                seeded.as_str(),
                prepared.profile.as_str()
            ));
        }
    }

    // Migrate legacy company_name from settings.json → DB metadata
    if nigel_core::db::get_metadata(&conn, "company_name").is_none() {
        if let Some(company) = nigel_core::settings::migrate_company_name() {
            nigel_core::db::set_metadata(&conn, "company_name", &company)?;
        }
    }

    drop(conn);

    let settings = try_load_settings()?;

    // Handle post-setup action from onboarding
    if let Some(action) = post_setup_action {
        match action {
            super::onboarding::PostSetupAction::Demo => {
                super::demo::setup_demo()?;
            }
            super::onboarding::PostSetupAction::Import => {
                // User chose "Load existing" during onboarding — prompt for path
                print!(
                    "Current data directory: {}\nPath to data directory: ",
                    try_data_dir()?.display()
                );
                std::io::Write::flush(&mut std::io::stdout())?;
                let mut input = String::new();
                std::io::stdin().read_line(&mut input)?;
                let path = input.trim();
                if !path.is_empty() {
                    super::load::run(path)?;
                }
            }
            super::onboarding::PostSetupAction::StartFresh => {
                // Nothing extra — DB is already initialized above
            }
        }
    }

    let user_name = if settings.user_name.is_empty() {
        None
    } else {
        Some(settings.user_name.clone())
    };

    // Non-blocking update check for dashboard
    let update_notification = super::update::check_and_notify();

    loop {
        let conn = get_connection(&try_data_dir()?.join("nigel.db"))?;
        let mut dashboard = Dashboard::new(user_name.clone(), update_notification.clone());
        dashboard.load_data(&conn)?;
        if let Some(notice) = profile_notice.take() {
            dashboard.status_message = Some(notice);
        }

        let mut terminal = ratatui::init();

        let exit: std::result::Result<bool, nigel_core::error::NigelError> = loop {
            if let Err(e) = terminal.draw(|frame| dashboard.draw(frame)) {
                break Err(e.into());
            }

            if let DashboardScreen::Snake(ref mut game) = dashboard.screen {
                let timeout = game.tick_rate();
                match crossterm::event::poll(timeout) {
                    Ok(true) => {
                        // Key is available, fall through to event::read() below
                    }
                    Ok(false) => {
                        // No input within timeout — advance game tick
                        game.do_tick();
                        continue;
                    }
                    Err(e) => break Err(e.into()),
                }
            }

            match event::read() {
                Err(e) => break Err(e.into()),
                Ok(Event::Key(key)) => {
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c')
                    {
                        break Ok(true);
                    }

                    let mut return_home = false;
                    let mut pending_invoice_work = false;
                    let mut pending_reload: Option<(usize, Option<i32>, Option<String>)> = None;
                    let mut pending_viewer_export: Option<(
                        ExportAction,
                        usize,
                        Option<i32>,
                        Option<String>,
                    )> = None;
                    let should_quit = match &mut dashboard.screen {
                        DashboardScreen::Home => {
                            if key.code == KeyCode::F(5) {
                                let _ = dashboard.load_data(&conn);
                                false
                            } else {
                                dashboard.handle_home_key(key.code, &conn)
                            }
                        }
                        DashboardScreen::Import(ref mut import) => {
                            match import.handle_key(key.code, &conn) {
                                ImportAction::Close => {
                                    return_home = true;
                                }
                                ImportAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Browse(browser) => {
                            let export = if browser.export_hints_enabled()
                                && !browser.is_capturing_input()
                            {
                                browser_export_action(key.code)
                            } else {
                                None
                            };
                            match export {
                                // The dashboard's browser shows the whole register,
                                // so the export takes an open date range too.
                                Some(action) => {
                                    pending_viewer_export =
                                        Some((action, REGISTER_IDX, None, None));
                                }
                                None => match browser.handle_key_event(key.code) {
                                    BrowseAction::Close => {
                                        return_home = true;
                                    }
                                    BrowseAction::Continue => {}
                                    BrowseAction::CommitEdit => {
                                        if let Err(e) = browser.commit_edit(&conn) {
                                            browser.set_status(format!("Edit failed: {e}"));
                                        }
                                    }
                                    BrowseAction::ToggleFlag => {
                                        if let Err(e) = browser.toggle_flag(&conn) {
                                            browser.set_status(format!("Flag toggle failed: {e}"));
                                        }
                                    }
                                },
                            }
                            false
                        }
                        DashboardScreen::Review(reviewer) => {
                            match reviewer.handle_key(key.code) {
                                HandleResult::Continue => {}
                                HandleResult::CommitAndAdvance => {
                                    if let Err(e) = reviewer.commit_review(&conn) {
                                        break Err(e);
                                    }
                                    if reviewer.is_done() {
                                        return_home = true;
                                    }
                                }
                                HandleResult::UndoPrevious => {
                                    if let Err(e) = reviewer.undo_previous(&conn) {
                                        break Err(e);
                                    }
                                }
                                HandleResult::Done => {
                                    return_home = true;
                                }
                            }
                            false
                        }
                        DashboardScreen::Accounts(ref mut manager) => {
                            match manager.handle_key(key.code, &conn) {
                                AccountAction::Close => {
                                    return_home = true;
                                }
                                AccountAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Categories(ref mut manager) => {
                            match manager.handle_key(key.code, &conn) {
                                CategoryAction::Close => {
                                    return_home = true;
                                }
                                CategoryAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Invoices(ref mut manager) => {
                            match manager.handle_key(key.code, &conn) {
                                InvoiceAction::Close => {
                                    return_home = true;
                                }
                                InvoiceAction::Continue => {}
                                InvoiceAction::Perform => pending_invoice_work = true,
                            }
                            false
                        }
                        DashboardScreen::Clients(ref mut manager) => {
                            match manager.handle_key(key.code, &conn) {
                                ClientAction::Close => {
                                    return_home = true;
                                }
                                ClientAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Rules(ref mut rules) => {
                            match rules.handle_key(key.code, &conn) {
                                RulesAction::Close => {
                                    return_home = true;
                                }
                                RulesAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Reconcile(ref mut reconcile) => {
                            match reconcile.handle_key(key.code, &conn) {
                                ReconcileAction::Close => {
                                    return_home = true;
                                }
                                ReconcileAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Load(ref mut load) => {
                            match load.handle_key(key.code) {
                                LoadAction::Close => {
                                    return_home = true;
                                }
                                LoadAction::Reload => {
                                    dashboard.needs_reload = true;
                                }
                                LoadAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Undo(ref mut undo) => {
                            match undo.handle_key(key.code, &conn) {
                                UndoAction::Close => {
                                    return_home = true;
                                }
                                UndoAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::ReportView(ref mut view) => {
                            // The status line paints over the footer hints, so
                            // an "Exported …" message lasts exactly one
                            // keypress — the browser's own status behaves the
                            // same way.
                            dashboard.status_message = None;
                            match (viewer_export_action(key.code), dashboard.current_report_idx) {
                                (Some(action), Some(idx)) => {
                                    // Stash the export; handled below after borrow ends
                                    let (year, month) = view.date_params();
                                    pending_viewer_export = Some((action, idx, year, month));
                                }
                                (Some(_), None) => {
                                    // Unreachable while every ReportView entry
                                    // point sets current_report_idx, but an
                                    // advertised key must never silently do
                                    // nothing.
                                    dashboard.status_message =
                                        Some("Nothing to export".to_string());
                                }
                                _ => match view.handle_key(key.code) {
                                    ReportViewAction::Close => {
                                        return_home = true;
                                    }
                                    ReportViewAction::Continue => {}
                                    ReportViewAction::Reload => {
                                        // Stash reload info; handled below after borrow ends
                                        if let Some(idx) = dashboard.current_report_idx {
                                            let (year, month) = view.date_params();
                                            pending_reload = Some((idx, year, month));
                                        }
                                    }
                                },
                            }
                            false
                        }
                        DashboardScreen::ReportPicker { selection } => {
                            let max_idx = report_picker_items(dashboard.profile).len() - 1;
                            let canonical = canonical_report_idx(dashboard.profile, *selection);
                            match key.code {
                                KeyCode::Up => *selection = selection.saturating_sub(1),
                                KeyCode::Down => *selection = (*selection + 1).min(max_idx),
                                KeyCode::Esc | KeyCode::Char('q') => return_home = true,
                                KeyCode::Enter if canonical == EXPORT_ALL_IDX => {
                                    #[cfg(feature = "pdf")]
                                    {
                                        dashboard.pending_export = Some(EXPORT_ALL_IDX);
                                    }
                                    #[cfg(not(feature = "pdf"))]
                                    {
                                        dashboard.pending_text_export = Some(EXPORT_ALL_IDX);
                                    }
                                }
                                KeyCode::Enter => {
                                    dashboard.pending_report_view = Some(canonical);
                                }
                                KeyCode::Char('t') if canonical == EXPORT_ALL_IDX => {
                                    dashboard.pending_text_export = Some(EXPORT_ALL_IDX);
                                }
                                _ => {}
                            }
                            false
                        }
                        DashboardScreen::Settings(ref mut mgr) => {
                            match mgr.handle_key(key.code, &conn) {
                                SettingsAction::Close => {
                                    return_home = true;
                                }
                                SettingsAction::Continue => {}
                            }
                            false
                        }
                        DashboardScreen::Snake(ref mut game) => {
                            match game.handle_key(key.code) {
                                SnakeAction::Quit => {
                                    return_home = true;
                                }
                                SnakeAction::Continue => {}
                            }
                            false
                        }
                    };

                    // The loop is draw -> blocking read -> handle_key, so work
                    // done inside handle_key lands after the last paint. One
                    // more draw first means the frozen frame is the one that
                    // says it is frozen.
                    if pending_invoice_work {
                        let _ = terminal.draw(|frame| dashboard.draw(frame));
                        if let DashboardScreen::Invoices(ref mut manager) = dashboard.screen {
                            manager.perform_pending(&conn);
                        }
                    }

                    if let Some((idx, year, month)) = pending_reload {
                        dashboard.screen =
                            dashboard.enter_report_view_with_date(idx, &conn, year, month);
                    }

                    if let Some((action, idx, year, month)) = pending_viewer_export {
                        // The export runs on this thread; paint the frozen
                        // frame first so it is the one that says it is frozen
                        // — the invoicing screens' own pattern.
                        match dashboard.screen {
                            DashboardScreen::Browse(ref mut browser) => {
                                browser.set_status("Exporting…".to_string())
                            }
                            _ => dashboard.status_message = Some("Exporting…".to_string()),
                        }
                        let _ = terminal.draw(|frame| dashboard.draw(frame));
                        let result = match action {
                            #[cfg(feature = "pdf")]
                            ExportAction::Pdf => do_export(idx, year, month),
                            ExportAction::Text => {
                                do_text_export(idx, year, month, dashboard.profile)
                            }
                        };
                        let msg = match result {
                            Ok(msg) => msg,
                            Err(e) => format!("Export failed: {e}"),
                        };
                        // The browser draws its own status line; every other screen
                        // reports through the dashboard's.
                        match dashboard.screen {
                            DashboardScreen::Browse(ref mut browser) => browser.set_status(msg),
                            _ => dashboard.status_message = Some(msg),
                        }
                        // PDF export writes a confirmation line to stdout, which lands
                        // on top of the report. Repaint the whole screen to erase it.
                        let _ = terminal.clear();
                    }

                    if return_home {
                        dashboard.screen = DashboardScreen::Home;
                        dashboard.current_report_idx = None;
                        let _ = dashboard.load_data(&conn);
                    }

                    if let Some(idx) = dashboard.pending_report_view.take() {
                        dashboard.screen = dashboard.enter_report_view(idx, &conn);
                    }

                    if let Some(idx) = dashboard.pending_export.take() {
                        // Export All renders every report before answering;
                        // paint the frozen frame first.
                        dashboard.status_message = Some("Exporting…".to_string());
                        let _ = terminal.draw(|frame| dashboard.draw(frame));
                        dashboard.status_message = Some(match do_export(idx, None, None) {
                            Ok(msg) => msg,
                            Err(e) => format!("Export failed: {e}"),
                        });
                        dashboard.screen = DashboardScreen::Home;
                        // PDF export writes a confirmation line to stdout, which lands
                        // on top of the TUI. Repaint the whole screen to erase it.
                        let _ = terminal.clear();
                    }

                    if let Some(idx) = dashboard.pending_text_export.take() {
                        dashboard.status_message = Some("Exporting…".to_string());
                        let _ = terminal.draw(|frame| dashboard.draw(frame));
                        dashboard.status_message =
                            Some(match do_text_export(idx, None, None, dashboard.profile) {
                                Ok(msg) => msg,
                                Err(e) => format!("Export failed: {e}"),
                            });
                        dashboard.screen = DashboardScreen::Home;
                    }

                    if dashboard.needs_reload {
                        break Ok(false); // reload
                    }

                    if should_quit {
                        break Ok(true); // quit
                    }
                }
                _ => {}
            }
        };

        drop(terminal);
        ratatui::restore();

        match exit {
            Err(e) => return Err(e),
            Ok(true) => {
                let _ = super::goodbye::run();
                return Ok(());
            }
            Ok(false) => continue, // reload (data directory changed)
        }
    }
}

#[cfg(test)]
mod viewer_export_tests {
    use super::*;
    use crossterm::event::KeyCode;

    #[test]
    fn export_keys_map_to_actions() {
        #[cfg(feature = "pdf")]
        assert!(matches!(
            viewer_export_action(KeyCode::Char('e')),
            Some(ExportAction::Pdf)
        ));
        #[cfg(not(feature = "pdf"))]
        assert!(viewer_export_action(KeyCode::Char('e')).is_none());
        assert!(matches!(
            viewer_export_action(KeyCode::Char('t')),
            Some(ExportAction::Text)
        ));
        assert!(viewer_export_action(KeyCode::Char('m')).is_none());
        assert!(viewer_export_action(KeyCode::Esc).is_none());
    }

    #[test]
    fn browser_export_keys_avoid_browser_bindings() {
        #[cfg(feature = "pdf")]
        assert!(matches!(
            browser_export_action(KeyCode::Char('x')),
            Some(ExportAction::Pdf)
        ));
        #[cfg(not(feature = "pdf"))]
        assert!(browser_export_action(KeyCode::Char('x')).is_none());
        assert!(matches!(
            browser_export_action(KeyCode::Char('t')),
            Some(ExportAction::Text)
        ));
        // Keys the browser owns must reach it untouched.
        for code in [
            KeyCode::Char('e'),
            KeyCode::Char('f'),
            KeyCode::Char('g'),
            KeyCode::Char('d'),
            KeyCode::Char('i'),
            KeyCode::Char('n'),
            KeyCode::Char('N'),
            KeyCode::Char('/'),
            KeyCode::Char('q'),
            KeyCode::Enter,
            KeyCode::Esc,
        ] {
            assert!(
                browser_export_action(code).is_none(),
                "{code:?} must stay with the browser"
            );
        }
    }

    #[test]
    fn register_exports_keep_an_open_date_range() {
        assert_eq!(effective_year(REGISTER_IDX, None), None);
        assert_eq!(effective_year(REGISTER_IDX, Some(2020)), Some(2020));
    }

    #[test]
    fn other_reports_default_to_the_current_year() {
        let this_year = chrono::Local::now().year();
        assert_eq!(effective_year(0, None), Some(this_year));
        assert_eq!(effective_year(EXPORT_ALL_IDX, None), Some(this_year));
        assert_eq!(effective_year(0, Some(2020)), Some(2020));
    }

    #[test]
    fn picker_last_entry_is_export_all() {
        assert_eq!(REPORT_TYPES.last(), Some(&"Export All Reports"));
        assert_eq!(PERSONAL_REPORT_TYPES.last(), Some(&"Export All Reports"));
        assert_eq!(REPORT_TYPES[REGISTER_IDX], "Transaction Register");
        // The export helpers' index contract: one past the slugs == all reports.
        assert_eq!(EXPORT_ALL_IDX, REPORT_SLUGS.len());
        // The personal picker's own last row still lands on the canonical
        // export-all index once translated.
        assert_eq!(
            canonical_report_idx(
                nigel_core::db::Profile::Personal,
                PERSONAL_REPORT_TYPES.len() - 1
            ),
            EXPORT_ALL_IDX
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nigel_core::db::Profile;
    use nigel_core::invoicing::invoices::{AgingBucket, AgingInvoice, AgingReport};

    #[test]
    fn business_picker_shows_every_report() {
        assert_eq!(report_picker_items(Profile::Business), REPORT_TYPES);
    }

    #[test]
    fn personal_picker_drops_only_the_k1_row() {
        let items = report_picker_items(Profile::Personal);
        assert!(!items.contains(&"K-1 Prep (1120-S)"));
        assert_eq!(items, [&REPORT_TYPES[..7], &REPORT_TYPES[8..]].concat());
    }

    /// `canonical_report_idx` hard-codes 7 as the row the personal list drops.
    #[test]
    fn k1_sits_at_canonical_row_seven() {
        assert_eq!(REPORT_TYPES[7], "K-1 Prep (1120-S)");
        assert_eq!(REPORT_SLUGS[7], "k1-prep");
    }

    #[test]
    fn personal_selections_translate_to_canonical_indices() {
        // The personal pickers drop K-1 (canonical 7), so selections at or
        // past that row are one short of canonical; dispatching row 7
        // uncorrected would open the K-1 worksheet instead of A/R aging.
        for selection in 0..7 {
            assert_eq!(
                canonical_report_idx(Profile::Personal, selection),
                selection
            );
        }
        assert_eq!(canonical_report_idx(Profile::Personal, 7), 8); // A/R Aging
        assert_eq!(canonical_report_idx(Profile::Personal, 8), 9); // Export All Reports
        for selection in 0..REPORT_TYPES.len() {
            assert_eq!(
                canonical_report_idx(Profile::Business, selection),
                selection
            );
        }
    }

    fn aging(buckets: &[(&'static str, f64)]) -> AgingReport {
        let buckets: Vec<AgingBucket> = buckets
            .iter()
            .map(|(label, total)| AgingBucket {
                label,
                count: if *total > 0.0 { 1 } else { 0 },
                total: *total,
            })
            .collect();
        let outstanding = buckets.iter().map(|b| b.total).sum();
        AgingReport {
            as_of: "2026-08-04".into(),
            buckets,
            invoices: Vec::<AgingInvoice>::new(),
            outstanding,
        }
    }

    #[test]
    fn ar_summary_is_none_when_nothing_outstanding() {
        assert!(ar_summary(&aging(&[("current", 0.0), ("90+", 0.0)])).is_none());
        assert!(ar_summary(&aging(&[("current", 0.004)])).is_none());
    }

    #[test]
    fn ar_summary_picks_oldest_non_empty_bucket() {
        let summary = ar_summary(&aging(&[
            ("current", 4200.0),
            ("1-30", 0.0),
            ("31-60", 0.0),
            ("61-90", 3200.0),
            ("90+", 0.0),
        ]))
        .unwrap();
        assert_eq!(summary.oldest_bucket, "61-90");

        let summary = ar_summary(&aging(&[("current", 4200.0), ("90+", 0.0)])).unwrap();
        assert_eq!(summary.oldest_bucket, "current");
    }

    #[test]
    fn ar_summary_reports_total() {
        let summary = ar_summary(&aging(&[("current", 4200.0), ("61-90", 3200.0)])).unwrap();
        assert_eq!(summary.outstanding, 7400.0);
    }

    fn home_with(ar: Option<ArSummary>) -> Dashboard {
        home_with_income(ar, 184_200.0)
    }

    fn home_with_income(ar: Option<ArSummary>, total_income: f64) -> Dashboard {
        let mut dash = Dashboard::new(Some("Sam".into()), None);
        dash.home_data = Some(HomeData {
            total_income,
            total_expenses: -121_455.0,
            net: 62_745.0,
            txn_count: 1_284,
            flagged_count: 3,
            balances: vec![("BofA Checking".into(), 42_118.02)],
            cashflow_labels: Vec::new(),
            cashflow_income: Vec::new(),
            cashflow_expenses: Vec::new(),
            cashflow_year_range: String::new(),
            top_expenses: Vec::new(),
            ar,
        });
        dash
    }

    fn rendered(dash: &Dashboard) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| dash.draw_home(frame)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(80)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The stats row as rendered, trailing blanks trimmed.
    fn stats_row(screen: &str, label: &str) -> String {
        screen
            .lines()
            .find(|line| line.contains(label))
            .unwrap_or_else(|| panic!("no row for {label} in:\n{screen}"))
            .trim_end()
            .to_string()
    }

    #[test]
    fn home_shows_the_ar_line_only_when_money_is_owed() {
        let owed = rendered(&home_with(Some(ArSummary {
            outstanding: 8_900.0,
            oldest_bucket: "61-90",
        })));
        // The label field is padded, so the amount never abuts the wording.
        assert!(owed.contains("A/R Outstanding "), "{owed}");
        assert!(owed.contains("$8,900.00"), "{owed}");
        assert!(owed.contains("(61-90)"), "{owed}");

        let clear = rendered(&home_with(None));
        assert!(!clear.contains("A/R"), "{clear}");
    }

    #[test]
    fn stats_amounts_share_one_column() {
        let screen = rendered(&home_with(Some(ArSummary {
            outstanding: 8_900.0,
            oldest_bucket: "61-90",
        })));
        for label in [
            "YTD Income",
            "YTD Expenses",
            "Net Profit",
            "A/R Outstanding",
        ] {
            let row = stats_row(&screen, label);
            assert_eq!(
                row.find('$'),
                Some(17),
                "amount column moved on the {label} row: {row:?}"
            );
        }
    }

    #[test]
    fn the_ar_line_fits_the_left_half_at_eighty_columns() {
        // Widest case: a six-figure balance and the longest bucket label.
        let screen = rendered(&home_with_income(
            Some(ArSummary {
                outstanding: 999_999.99,
                oldest_bucket: "current",
            }),
            999_999.99,
        ));
        let row = stats_row(&screen, "A/R Outstanding");
        assert!(
            row.chars().count() <= 40,
            "row is {} cols, over the 40-col left half: {row:?}",
            row.chars().count()
        );
        assert!(row.contains("$999,999.99"), "amount truncated: {row:?}");
        assert!(row.contains("(current)"), "hint truncated: {row:?}");
    }

    #[test]
    fn menu_shortcuts_are_unique_and_leave_quit_alone() {
        let mut seen = std::collections::HashSet::new();
        for (label, key) in MENU_ITEMS {
            assert!(seen.insert(*key), "{key} is bound twice ({label})");
            assert_ne!(*key, 'q', "q quits the dashboard ({label})");
        }
    }

    #[test]
    fn menu_labels_advertise_their_own_shortcut() {
        for (label, key) in MENU_ITEMS {
            assert!(
                label.starts_with(&format!("[{key}] ")),
                "{label} does not announce {key}"
            );
        }
    }

    #[test]
    fn the_right_column_has_room_for_every_item() {
        // The menu block is MENU_LEFT_COUNT + 1 rows and the title takes one,
        // so the right column can only ever show MENU_LEFT_COUNT items.
        assert!(
            MENU_ITEMS.len() - MENU_LEFT_COUNT <= MENU_LEFT_COUNT,
            "{} items in the right column, room for {MENU_LEFT_COUNT}",
            MENU_ITEMS.len() - MENU_LEFT_COUNT
        );
    }

    #[test]
    fn the_flagged_count_is_still_on_the_review_row() {
        // menu_item_line's `if i == 2` special case is positional.
        assert_eq!(MENU_ITEMS[2].1, 'r');
        let dash = home_with(None);
        assert!(
            format!("{:?}", dash.menu_item_line(2, 7)).contains("(7)"),
            "the flagged count moved off Review"
        );
    }

    fn screen_name(screen: &DashboardScreen) -> &'static str {
        match screen {
            DashboardScreen::Home => "Home",
            DashboardScreen::Browse(_) => "Browse",
            DashboardScreen::Import(_) => "Import",
            DashboardScreen::Review(_) => "Review",
            DashboardScreen::Accounts(_) => "Accounts",
            DashboardScreen::Categories(_) => "Categories",
            DashboardScreen::Invoices(_) => "Invoices",
            DashboardScreen::Clients(_) => "Clients",
            DashboardScreen::Rules(_) => "Rules",
            DashboardScreen::Reconcile(_) => "Reconcile",
            DashboardScreen::Load(_) => "Load",
            DashboardScreen::ReportPicker { .. } => "ReportPicker",
            DashboardScreen::ReportView(_) => "ReportView",
            DashboardScreen::Undo(_) => "Undo",
            DashboardScreen::Settings(_) => "Settings",
            DashboardScreen::Snake(_) => "Snake",
        }
    }

    #[test]
    fn the_home_screen_renders_every_menu_item() {
        // The clipping this catches is silent: the right column simply stops
        // drawing the items it has no rows for.
        let screen = rendered(&home_with(None));
        for (label, _) in MENU_ITEMS {
            assert!(
                screen.contains(label),
                "{label} is not on screen:\n{screen}"
            );
        }
    }

    #[test]
    fn every_menu_index_has_an_activate_arm() {
        // activate_menu_item matches on bare integers, so inserting an item
        // renumbers every arm after it. `None` is a screen whose constructor
        // depends on data this database does not have — those arms still run,
        // and prove it by leaving a status message behind.
        let expected: [Option<&str>; 14] = [
            Some("Browse"),
            Some("Import"),
            None, // Review — nothing flagged in an empty book
            Some("Reconcile"),
            Some("Accounts"),
            Some("Categories"),
            Some("Rules"),
            Some("Undo"),
            Some("Invoices"),
            Some("Clients"),
            Some("ReportPicker"),
            Some("Load"),
            None, // Settings — reads the machine's own data directory
            Some("Snake"),
        ];
        assert_eq!(expected.len(), MENU_ITEMS.len());

        let dir = tempfile::tempdir().unwrap();
        let conn = nigel_core::db::get_connection(&dir.path().join("t.db")).unwrap();
        nigel_core::db::init_db(&conn).unwrap();
        nigel_core::migrations::run_migrations(&conn).unwrap();

        for (idx, want) in expected.iter().enumerate() {
            let mut dash = Dashboard::new(Some("Sam".into()), None);
            dash.activate_menu_item(idx, &conn);
            match want {
                Some(name) => assert_eq!(
                    screen_name(&dash.screen),
                    *name,
                    "menu item {idx} ({}) opened the wrong screen",
                    MENU_ITEMS[idx].0
                ),
                None => assert!(
                    !matches!(dash.screen, DashboardScreen::Home) || dash.status_message.is_some(),
                    "menu item {idx} ({}) has no arm",
                    MENU_ITEMS[idx].0
                ),
            }
        }
    }

    #[test]
    fn report_picker_indices_match_report_slugs() {
        // One row per slug, plus the Export All row past the end.
        assert_eq!(REPORT_TYPES.len(), REPORT_SLUGS.len() + 1);
        assert_eq!(REPORT_TYPES[8], "A/R Aging");
        assert_eq!(REPORT_SLUGS[8], "aging");
        assert_eq!(REPORT_TYPES[EXPORT_ALL_IDX], "Export All Reports");
    }

    #[test]
    fn report_slugs_are_the_report_kinds_own_slugs() {
        use nigel_core::reports::ReportKind::*;
        let kinds = [
            Pnl, Expenses, Tax, Cashflow, Register, Flagged, Balance, K1, Aging,
        ];
        assert_eq!(kinds.len(), REPORT_SLUGS.len());
        for (slug, kind) in REPORT_SLUGS.iter().zip(kinds) {
            assert_eq!(*slug, kind.as_str());
        }
    }

    /// An isolated data directory the view builders and export helpers (which
    /// open their own connections through `try_data_dir`) resolve to, instead
    /// of the developer's real books.
    fn temp_books() -> (
        nigel_core::settings::TempConfigDir,
        tempfile::TempDir,
        rusqlite::Connection,
    ) {
        let guard = nigel_core::settings::TempConfigDir::new();
        let data = tempfile::tempdir().unwrap();
        let mut settings = nigel_core::settings::load_settings();
        settings.data_dir = data.path().to_string_lossy().into_owned();
        nigel_core::settings::save_settings(&settings).unwrap();
        let conn = nigel_core::db::get_connection(&data.path().join("nigel.db")).unwrap();
        nigel_core::db::init_db(&conn).unwrap();
        nigel_core::migrations::run_migrations(&conn).unwrap();
        (guard, data, conn)
    }

    /// settings.json broken while the dashboard is open: an export says why
    /// rather than reading and writing under the default data directory.
    #[test]
    fn an_export_after_settings_json_breaks_names_the_file() {
        let (_guard, data, _conn) = temp_books();
        let settings = nigel_core::settings::config_dir().join("settings.json");
        std::fs::write(&settings, "{\"data_dir\": \"/books/acme\",,}\n").unwrap();

        for idx in [0, REPORT_SLUGS.len()] {
            let err = do_text_export(idx, Some(2026), None, nigel_core::db::Profile::Business)
                .expect_err("an unreadable settings.json is an error");
            assert!(
                err.to_string().contains("settings.json could not be read"),
                "{err}"
            );
        }
        assert!(!data.path().join("exports").exists());
    }

    /// The canonical idx → screen dispatch, end to end. `current_report_idx`
    /// is the idx a later `e`/`t` keypress exports, so a transposed arm here
    /// is a viewer export writing the wrong report.
    #[test]
    fn every_report_slug_opens_its_own_viewer() {
        let (_guard, _data, conn) = temp_books();
        for (idx, slug) in REPORT_SLUGS.iter().enumerate() {
            let mut dash = Dashboard::new(Some("Sam".into()), None);
            dash.screen = dash.enter_report_view_with_date(idx, &conn, None, None);
            if idx == REGISTER_IDX {
                match dash.screen {
                    DashboardScreen::Browse(ref browser) => {
                        assert!(browser.export_hints_enabled())
                    }
                    ref other => panic!(
                        "the register (idx {idx}) should open the browser, got {}",
                        screen_name(other)
                    ),
                }
                assert_eq!(dash.current_report_idx, None);
            } else {
                assert!(
                    matches!(dash.screen, DashboardScreen::ReportView(_)),
                    "idx {idx} ({slug}) did not open a viewer: {:?}",
                    dash.status_message
                );
                assert_eq!(dash.current_report_idx, Some(idx), "for {slug}");
            }
        }
    }

    /// The dashboard's Export All text path duplicates the CLI's profile
    /// gating rather than sharing it, so the CLI integration test cannot fail
    /// for this code path.
    #[test]
    fn export_all_text_writes_the_profile_matrix() {
        let (_guard, data, _conn) = temp_books();
        let exported = |dir: &std::path::Path| -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let exports = data.path().join("exports");

        do_text_export(
            EXPORT_ALL_IDX,
            None,
            None,
            nigel_core::db::Profile::Business,
        )
        .unwrap();
        let business = exported(&exports);
        assert_eq!(business.len(), 9, "{business:?}");
        assert!(business.iter().any(|n| n.starts_with("k1-prep")));
        assert!(business.iter().any(|n| n.starts_with("aging")));

        std::fs::remove_dir_all(&exports).unwrap();
        do_text_export(
            EXPORT_ALL_IDX,
            None,
            None,
            nigel_core::db::Profile::Personal,
        )
        .unwrap();
        let personal = exported(&exports);
        assert_eq!(personal.len(), 8, "{personal:?}");
        assert!(!personal.iter().any(|n| n.starts_with("k1-prep")));
        assert!(personal.iter().any(|n| n.starts_with("aging")));
    }
    /// A first run whose onboarding was skipped must leave the config
    /// untouched, so the next launch offers it again.
    #[test]
    fn skipping_the_onboarding_on_a_first_run_creates_nothing() {
        let _guard = nigel_core::settings::TempConfigDir::new();
        assert!(!nigel_core::settings::settings_file_exists());

        let prepared = prepare_books(true, None).expect("prepare");

        assert!(prepared.is_none(), "a skipped first run still made books");
        assert!(
            !nigel_core::settings::settings_file_exists(),
            "a skipped first run wrote settings.json, which makes the skip final"
        );
    }

    /// The same absent onboarding on a *returning* launch is not a skip — it
    /// is simply a launch that was never offered one — and must still open the
    /// books that already exist.
    #[test]
    fn a_returning_launch_still_prepares_its_books() {
        let (_guard, data, _conn) = temp_books();

        let prepared = prepare_books(false, None)
            .expect("prepare")
            .expect("no books");

        assert_eq!(prepared.db_path, data.path().join("nigel.db"));
        assert!(prepared.db_path.exists());
        assert!(prepared.post_setup_action.is_none());
    }
}
