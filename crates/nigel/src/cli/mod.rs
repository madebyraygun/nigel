pub mod account_manager;
pub mod accounts;
pub mod backup;
pub mod browse;
pub mod categories;
pub mod categorize;
pub mod category_manager;
pub mod client;
pub mod client_manager;
pub mod dashboard;
pub mod demo;
pub mod document;
pub mod email;
pub mod export;
#[cfg(all(test, feature = "serve"))]
mod fixture_capture;
pub mod goodbye;
pub mod import;
pub mod import_manager;
pub mod imports;
pub mod init;
pub mod invoice;
pub mod invoice_manager;
pub mod invoice_remind;
pub mod invoice_schedule;
pub mod load;
pub mod load_manager;
pub mod notify;
pub mod onboarding;
pub mod password;
pub mod password_manager;
pub mod recategorize;
pub mod reconcile;
pub mod reconcile_manager;
pub mod report;
pub mod restore;
pub mod review;
pub mod rules;
pub mod rules_manager;
pub mod serve;
pub mod settings_manager;
pub mod snake;
pub mod splash;
pub mod status;
pub mod sync;
pub mod undo;
pub mod undo_manager;
pub mod update;
pub mod user;

pub use nigel_core::clock::today;

use clap::{Args, Parser, Subcommand};

use nigel_core::reports::ReportKind;

/// Ask before something irreversible, or refuse when nobody can be asked.
///
/// `invoice void` and `client delete` share this so the two destructive
/// commands behave identically on a pipe: without `--yes` and without a
/// terminal, the command fails rather than defaulting either way.
pub(crate) fn confirm_or_refuse(
    question: &str,
    refusal: &str,
    yes: bool,
) -> nigel_core::error::Result<bool> {
    use std::io::IsTerminal;

    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        return Err(nigel_core::error::NigelError::Other(refusal.to_string()));
    }
    print!("{question} ");
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().eq_ignore_ascii_case("y"))
}

pub(crate) use nigel_core::reports::parse_month_opt;

/// The greeting a sent email opened with, as `show` prints it, or nothing when
/// there was none.
pub(crate) fn format_sent_greeting(greeting: Option<&str>) -> String {
    match greeting {
        Some(text) => {
            let mut out = String::from("Email greeting:\n");
            for line in text.lines() {
                out.push_str(&format!("  {}\n", nigel_core::fmt::printable(line)));
            }
            out
        }
        None => String::new(),
    }
}

/// The greeting a send was asked for: `--no-message` is none, `--message` is
/// that text, and neither is `None`, which the send resolves to the saved
/// default.
pub fn greeting_arg(message: Option<&str>, no_message: bool) -> Option<String> {
    if no_message {
        return Some(String::new());
    }
    message.map(str::to_string)
}

/// What `document withdraw` and `invoice void` were asked to email.
#[derive(Default)]
pub struct CancelArgs {
    /// From [`greeting_arg`]: `None` opens with the plain greeting, an empty
    /// string with none.
    pub message: Option<String>,
    pub note: Option<String>,
    pub no_email: bool,
    /// `invoice void`: email a guessed list even with `--yes`.
    pub email_guessed: bool,
    /// `document withdraw`: go ahead when the online responses could not be
    /// checked.
    pub skip_response_check: bool,
}

/// The lines a cancellation's confirmation prints about its email: who it
/// goes to and how it opens, or why nobody.
pub fn format_cancel_recipients(
    who: &[nigel_core::invoicing::cancellation::Addressee],
    no_email: bool,
    nobody: &str,
    opening: &nigel_core::invoicing::cancellation::Opening,
    note: Option<&str>,
) -> String {
    if no_email {
        return "Nobody will be emailed (--no-email).".to_string();
    }
    if who.is_empty() {
        return format!("Nobody will be emailed: {nobody}.");
    }
    let mut out = String::from("It will email:");
    for person in who {
        out.push_str(&format!("\n  {} ({})", person.address(), person.role));
    }
    out.push_str(&format!("\nOpening: {}", opening.describe()));
    if let Some(note) = note {
        out.push_str(&format!("\nWith this note: {note}"));
    }
    out
}

/// Print who a cancellation emailed on stdout, and everyone it missed on
/// stderr.
pub fn print_cancel_emails(emails: &nigel_core::invoicing::cancellation::CancellationEmails) {
    for line in emails.lines() {
        if line.starts_with("Warning") {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    }
}

/// The CCs a document send was asked for: `--no-cc` copies nobody, `--cc`
/// copies those named, and neither is `None`, which carries over whoever the
/// last sent version copied.
pub fn cc_arg(cc: &[String], no_cc: bool) -> Option<&[String]> {
    match (no_cc, cc.is_empty()) {
        (true, _) => Some(&[]),
        (false, true) => None,
        (false, false) => Some(cc),
    }
}

#[derive(Parser)]
#[command(
    name = "nigel",
    about = "Cash-basis bookkeeping CLI for small consultancies and personal finances."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Set up Nigel: choose a data directory and initialize the database.
    Init {
        /// Path for Nigel data (default: ~/Documents/nigel)
        #[arg(long = "data-dir")]
        data_dir: Option<String>,
        /// Chart of accounts to seed a new database with: business (Schedule
        /// C / 1120-S mapping) or personal. Existing databases are unchanged.
        #[arg(long, default_value = "business")]
        profile: String,
    },
    /// Manage accounts.
    Accounts {
        #[command(subcommand)]
        command: AccountsCommands,
    },
    /// Manage the chart of accounts (categories).
    Categories {
        #[command(subcommand)]
        command: CategoriesCommands,
    },
    /// Manage clients.
    Client {
        #[command(subcommand)]
        command: ClientCommands,
    },
    /// File, send, and track documents for clients to accept.
    Document {
        #[command(subcommand)]
        command: DocumentCommands,
    },
    /// Create, publish, and track invoices.
    Invoice {
        #[command(subcommand)]
        command: InvoiceCommands,
    },
    /// Sync transactions and balances from a SimpleFIN bridge.
    #[command(args_conflicts_with_subcommands = true)]
    Sync {
        #[command(subcommand)]
        command: Option<SyncCommands>,
        /// First day to read (YYYY-MM-DD). Defaults to the day after each
        /// account's latest transaction, or a week before its last sync.
        #[arg(long)]
        since: Option<String>,
        /// Show what would be imported without writing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Inspect import history and the rows an import dropped.
    Imports {
        #[command(subcommand)]
        command: ImportsCommands,
    },
    /// Import a CSV/XLSX file and auto-categorize transactions.
    Import {
        /// Path to CSV or XLSX file to import
        file: String,
        /// Account name to import into
        #[arg(long)]
        account: String,
        /// Importer format key (e.g. bofa_checking, or a saved profile name)
        #[arg(long)]
        format: Option<String>,
        /// Preview import without writing to database
        #[arg(long)]
        dry_run: bool,
        /// Column index for date (0-based, used with generic CSV)
        #[arg(long)]
        date_col: Option<usize>,
        /// Column index for description (0-based, used with generic CSV)
        #[arg(long)]
        desc_col: Option<usize>,
        /// Column index for amount (0-based, used with generic CSV)
        #[arg(long)]
        amount_col: Option<usize>,
        /// Date format string (default: %m/%d/%Y, used with generic CSV)
        #[arg(long)]
        date_format: Option<String>,
        /// Save column mapping as a reusable profile name
        #[arg(long)]
        save_profile: Option<String>,
    },
    /// Re-run categorization rules on uncategorized transactions.
    Categorize,
    /// Change the category of existing transactions by ID or filters.
    Recategorize {
        #[command(flatten)]
        args: recategorize::RecategorizeArgs,
    },
    /// Manage categorization rules.
    Rules {
        #[command(subcommand)]
        command: RulesCommands,
    },
    /// Interactively review flagged transactions.
    Review {
        /// Review a specific transaction by ID.
        #[arg(long)]
        id: Option<i64>,
    },
    /// Generate, view, or export reports.
    Report {
        #[command(subcommand)]
        command: ReportCommands,
    },
    /// Load sample data (account, transactions, rules) to explore Nigel.
    Demo,
    /// Reconcile an account against a statement balance.
    Reconcile {
        /// Account name
        account: String,
        /// Month: YYYY-MM
        #[arg(long)]
        month: String,
        /// Statement ending balance
        #[arg(long)]
        balance: f64,
    },
    /// Switch to an existing Nigel data directory.
    Load {
        /// Path to data directory containing nigel.db
        path: String,
    },
    /// Back up the database.
    Backup {
        /// Output path (default: <data_dir>/backups/nigel-YYYYMMDD-HHMMSS.db)
        #[arg(long)]
        output: Option<String>,
    },
    /// Restore a database from a backup file.
    Restore {
        /// Path to the backup file to restore
        path: String,
    },
    /// Interactively browse data.
    Browse {
        #[command(subcommand)]
        command: BrowseCommands,
    },
    /// Serve the web UI and JSON API on localhost.
    Serve {
        /// Port to bind on 127.0.0.1 (0 picks an ephemeral port)
        #[arg(long, default_value_t = 5731)]
        port: u16,
        /// Don't open a browser window
        #[arg(long)]
        no_open: bool,
    },
    /// Show current database and summary statistics.
    Status,
    /// Manage database password (encrypt, change, or remove).
    Password {
        #[command(subcommand)]
        command: PasswordCommand,
    },
    /// The emails clients receive: list, show, set, reset and preview their templates.
    Email {
        #[command(subcommand)]
        command: EmailCommands,
    },
    /// Manage the people who sign in to a shared `nigel serve`.
    User {
        #[command(subcommand)]
        command: UserCommands,
    },
    /// Undo the last import (delete its transactions and import record).
    Undo,
    /// Check for and install updates from GitHub Releases.
    Update,
    /// Generate shell completions script.
    Completions {
        /// Shell: bash, zsh, fish, powershell
        shell: clap_complete::Shell,
    },
}

#[derive(Subcommand)]
pub enum SyncCommands {
    /// Claim a SimpleFIN setup token and store the access it grants.
    Setup {
        /// The setup token from the bridge. Read from standard input when
        /// omitted, which keeps it out of shell history.
        token: Option<String>,
    },
    /// List SimpleFIN accounts and the Nigel accounts they feed.
    Accounts {
        /// Map a SimpleFIN account (its key, from the list) to a Nigel account.
        #[arg(long, num_args = 2, value_names = ["KEY", "ACCOUNT"], conflicts_with = "unmap")]
        map: Option<Vec<String>>,
        /// With --map: import this feed's transactions but not its balance,
        /// for a feed whose account already takes its balance from another
        /// feed (a cardholder's card under the program's parent account).
        #[arg(long, requires = "map")]
        no_balance: bool,
        /// Stop syncing a SimpleFIN account.
        #[arg(long, value_name = "KEY")]
        unmap: Option<String>,
        /// Output format: table (default) or json. JSON reads the database
        /// only and does not contact the bridge.
        #[arg(long, conflicts_with_all = ["map", "unmap"])]
        format: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum ImportsCommands {
    /// List every import, newest first, with its row and dropped counts.
    List,
    /// Show the rows an import could not parse.
    Rejects {
        /// Import id, from `nigel imports list`.
        id: i64,
    },
}

#[derive(Subcommand)]
pub enum EmailCommands {
    /// List every email a client receives, marked Default or Edited.
    List,
    /// Show one email's subject, body and placeholders.
    Show {
        /// The email, e.g. invoice, reminder, document-signer (see `nigel email list`)
        email: String,
    },
    /// Change an email's subject or body. A part not given is left as it is.
    Set {
        email: String,
        /// The subject template, one line
        #[arg(long)]
        subject: Option<String>,
        /// The body template
        #[arg(long)]
        body: Option<String>,
        /// Read the body template from a file, or `-` for standard input
        #[arg(long)]
        body_file: Option<String>,
    },
    /// Go back to the built-in wording.
    Reset { email: String },
    /// Print the email filled from a sample record, as a client would read it.
    Preview { email: String },
    /// Email yourself the sample, marked as a test, at notify_email. Nobody
    /// else receives it.
    Test { email: String },
}

#[derive(Subcommand)]
pub enum UserCommands {
    /// Add a user with a temporary password. The first user must be --admin.
    #[command(group(clap::ArgGroup::new("grant").required(true).args(["admin", "role"])))]
    Add {
        /// Their email address, which they sign in with
        email: String,
        /// Their name, e.g. "Pat Example"
        #[arg(long)]
        name: String,
        /// Make them an admin (same as --role admin)
        #[arg(long)]
        admin: bool,
        /// Their role
        #[arg(long, value_enum)]
        role: Option<user::RoleArg>,
    },
    /// List users: email, name, role, status, two-step and last seen.
    List,
    /// Change a user's role. The last enabled admin cannot be demoted.
    Role {
        email: String,
        #[arg(value_enum)]
        role: user::RoleArg,
    },
    /// Disable a user and end their sessions. Users are never deleted.
    Disable { email: String },
    /// Enable a disabled user.
    Enable { email: String },
    /// Issue a new temporary password and end the user's sessions.
    ResetPassword {
        email: String,
        /// Also turn off their two-step verification (a lost device)
        #[arg(long)]
        clear_totp: bool,
    },
}

#[derive(Subcommand)]
pub enum PasswordCommand {
    /// Set a password on an unencrypted database.
    Set,
    /// Change the password on an encrypted database.
    Change,
    /// Remove the password (decrypt the database).
    Remove,
}

#[derive(Subcommand)]
pub enum AccountsCommands {
    /// Add a new account.
    Add {
        /// Account name, e.g. 'BofA Checking'
        name: String,
        /// Account type: checking, credit_card, line_of_credit, payroll
        #[arg(long = "type")]
        account_type: String,
        /// Accounting class: asset, liability, equity, revenue, expense
        #[arg(long)]
        class: Option<String>,
        /// Institution name
        #[arg(long)]
        institution: Option<String>,
        /// Last 4 digits of account number
        #[arg(long = "last-four")]
        last_four: Option<String>,
    },
    /// List all accounts.
    List,
    /// Rename an account by ID.
    Rename {
        /// Account ID
        id: i64,
        /// New name
        name: String,
    },
    /// Change an account's name or its accounting class.
    Edit {
        /// Account ID
        id: i64,
        /// New name
        #[arg(long)]
        name: Option<String>,
        /// Accounting class: asset, liability, equity, revenue, expense
        #[arg(long)]
        class: Option<String>,
    },
    /// Delete an account by ID (blocked if account has transactions).
    Delete {
        /// Account ID
        id: i64,
    },
}

#[derive(Subcommand)]
pub enum CategoriesCommands {
    /// List all categories.
    List,
    /// Add a new category.
    Add {
        /// Category name
        name: String,
        /// Category type: income or expense
        #[arg(long = "type")]
        category_type: String,
        /// Accounting class: asset, liability, equity, revenue, expense
        #[arg(long)]
        class: Option<String>,
        /// IRS tax line mapping
        #[arg(long)]
        tax_line: Option<String>,
        /// Form 1120-S line mapping
        #[arg(long = "form-line")]
        form_line: Option<String>,
    },
    /// Rename a category by ID.
    Rename {
        /// Category ID
        id: i64,
        /// New name
        name: String,
    },
    /// Update a category's fields by ID.
    Update {
        /// Category ID
        id: i64,
        /// Category name
        name: String,
        /// Category type: income or expense
        #[arg(long = "type")]
        category_type: String,
        /// Accounting class: asset, liability, equity, revenue, expense
        #[arg(long)]
        class: Option<String>,
        /// IRS tax line mapping
        #[arg(long)]
        tax_line: Option<String>,
        /// Form 1120-S line mapping
        #[arg(long = "form-line")]
        form_line: Option<String>,
    },
    /// Delete (deactivate) a category by ID.
    Delete {
        /// Category ID
        id: i64,
    },
}

#[derive(Subcommand)]
pub enum ClientCommands {
    /// Add a client.
    Add {
        /// Client name, e.g. 'Acme Co'
        name: String,
        /// Billing email (required before an invoice can be sent)
        #[arg(long)]
        email: Option<String>,
        /// Billing address
        #[arg(long)]
        address: Option<String>,
        /// Contact as "email[:name[:title]]", repeatable. The first is the
        /// billing recipient; the rest are copied on every invoice.
        #[arg(long = "contact", conflicts_with = "email")]
        contacts: Vec<String>,
    },
    /// Show one client: details plus invoice history and open balance.
    Show {
        /// Client ID (shown in `nigel client list`)
        id: i64,
    },
    /// Update a client. Changes take effect on the next `invoice send`.
    Edit {
        /// Client ID (shown in `nigel client list`)
        id: i64,
        /// New client name
        #[arg(long)]
        name: Option<String>,
        /// New billing email
        #[arg(long)]
        email: Option<String>,
        /// New billing address
        #[arg(long)]
        address: Option<String>,
        /// New internal notes (never shown to the client)
        #[arg(long)]
        notes: Option<String>,
        /// Contact as "email[:name[:title]]", repeatable. Replaces the whole
        /// list; the first is the billing recipient.
        #[arg(long = "contact", conflicts_with = "email")]
        contacts: Vec<String>,
    },
    /// Delete a client. Refused while any invoice bills them, of any status.
    Delete {
        /// Client ID (shown in `nigel client list`)
        id: i64,
        /// Skip the confirmation prompt
        #[arg(long)]
        yes: bool,
    },
    /// Archive a client: hide it from the list without deleting anything.
    Archive {
        /// Client ID (shown in `nigel client list`)
        id: i64,
    },
    /// Bring an archived client back to the working list.
    Unarchive {
        /// Client ID (shown in `nigel client list --all`)
        id: i64,
    },
    /// List all clients.
    List {
        /// Include archived clients
        #[arg(long)]
        all: bool,
    },
}

#[derive(Subcommand)]
pub enum InvoiceCommands {
    /// Create a draft invoice. Line items as "desc:qty:unit", repeatable.
    New {
        /// Client ID (shown in `nigel client list`)
        #[arg(long)]
        client: i64,
        /// Issue date: YYYY-MM-DD
        #[arg(long = "issue")]
        issue_date: String,
        /// Due date: YYYY-MM-DD
        #[arg(long = "due")]
        due_date: Option<String>,
        /// Currency code
        #[arg(long, default_value = "USD")]
        currency: String,
        /// Line item as "desc:qty:unit" (repeatable)
        #[arg(long = "item")]
        items: Vec<String>,
        /// Notes rendered on the invoice, under a "Notes" heading
        #[arg(long)]
        notes: Option<String>,
        /// Payment terms rendered on the invoice, under a "Terms" heading
        #[arg(long)]
        terms: Option<String>,
    },
    /// Copy an invoice into a fresh draft: same client, items, notes and terms,
    /// a new number, and the source's issue-to-due term.
    Duplicate {
        /// Invoice number to copy (shown in `nigel invoice list`)
        number: i64,
        /// Issue date for the new draft: YYYY-MM-DD (default: today)
        #[arg(long = "issue")]
        issue_date: Option<String>,
    },
    /// Edit a draft invoice. Published and void invoices refuse edits.
    Edit {
        /// Invoice number (shown in `nigel invoice list`)
        number: i64,
        /// New issue date: YYYY-MM-DD
        #[arg(long = "issue")]
        issue_date: Option<String>,
        /// New due date: YYYY-MM-DD
        #[arg(long = "due")]
        due_date: Option<String>,
        /// Remove the due date, so the invoice never goes overdue
        #[arg(long = "clear-due", conflicts_with = "due_date")]
        clear_due: bool,
        /// New currency code
        #[arg(long)]
        currency: Option<String>,
        /// Replace the notes rendered on the invoice
        #[arg(long)]
        notes: Option<String>,
        /// Replace the payment terms rendered on the invoice
        #[arg(long)]
        terms: Option<String>,
        /// Line item as "desc:qty:unit" (repeatable); replaces every existing line
        #[arg(long = "item")]
        items: Vec<String>,
    },
    /// Cancel an invoice. Terminal — a void invoice cannot be sent or paid. A
    /// sent invoice's recipients are emailed that nothing is owed on it.
    Void {
        /// Invoice number (shown in `nigel invoice list`)
        number: i64,
        /// Void without confirmation (required when stdin is not a TTY)
        #[arg(long)]
        yes: bool,
        /// Open the email with this greeting instead of "Hi" and their first name
        #[arg(long, value_name = "TEXT")]
        message: Option<String>,
        /// Send the email with no greeting
        #[arg(long = "no-message", conflicts_with = "message")]
        no_message: bool,
        /// Add this line to the email, e.g. "A corrected version will follow."
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        /// Email nobody
        #[arg(long = "no-email", conflicts_with_all = ["message", "no_message", "note"])]
        no_email: bool,
        /// With --yes, email the client's contacts today when Nigel has no
        /// record of who the invoice was sent to
        #[arg(long = "email-guessed", conflicts_with = "no_email")]
        email_guessed: bool,
    },
    /// Delete a draft entered by mistake. Refused once it has been sent, paid
    /// or voided; the number is not reused.
    Delete {
        /// Invoice number (shown in `nigel invoice list`)
        number: i64,
        /// Delete without confirmation (required when stdin is not a TTY)
        #[arg(long)]
        yes: bool,
    },
    /// List invoices.
    List {
        /// Output format: table (default) or json (with line items)
        #[arg(long)]
        format: Option<String>,
    },
    /// Show one invoice by number.
    Show {
        /// Invoice number (shown in `nigel invoice list`)
        number: i64,
    },
    /// Render an invoice to local files without sending it.
    Preview {
        /// Invoice number (shown in `nigel invoice list`)
        number: i64,
        /// Directory to write into (default: <data_dir>/previews)
        #[arg(long)]
        output_dir: Option<String>,
    },
    /// Render, publish to R2, and email an invoice.
    Send {
        /// Invoice number
        number: i64,
        /// Send without confirmation (required when stdin is not a TTY)
        #[arg(long)]
        yes: bool,
        /// Open the email with this greeting instead of the saved default
        #[arg(long, value_name = "TEXT")]
        message: Option<String>,
        /// Send the email with no greeting
        #[arg(long = "no-message", conflicts_with = "message")]
        no_message: bool,
    },
    /// Poll Stripe and record any new payments.
    Sync,
    /// Manually record a payment (direct deposit, etc.).
    Pay {
        /// Invoice number
        number: i64,
        /// Amount paid (default: the full outstanding balance)
        ///
        /// `allow_negative_numbers` so `--amount -5` reaches the app's own
        /// "greater than zero" refusal instead of dying as an unknown flag.
        #[arg(long, allow_negative_numbers = true)]
        amount: Option<f64>,
        /// Payment date: YYYY-MM-DD
        #[arg(long)]
        date: String,
        /// Payment method
        #[arg(long, default_value = "direct_deposit")]
        method: String,
    },
    /// A/R aging report.
    Aging,
    /// One-time import from an InvoiceShelf SQLite file.
    Import {
        /// Path to the InvoiceShelf SQLite database
        #[arg(long = "from-invoiceshelf")]
        db: String,
    },
    /// Manage the invoice page template.
    Template {
        #[command(subcommand)]
        command: InvoiceTemplateCommands,
    },
    /// Manage recurring invoice schedules.
    Schedule {
        #[command(subcommand)]
        command: InvoiceScheduleCommands,
    },
    /// Payment reminders for unpaid invoices.
    Remind {
        #[command(subcommand)]
        command: InvoiceRemindCommands,
    },
}

#[derive(Subcommand)]
pub enum InvoiceRemindCommands {
    /// Send every reminder currently due. Built for cron and launchd — it
    /// never prompts. Does nothing until reminders are enabled.
    Run {
        /// Preview as of this date instead of today: YYYY-MM-DD. Only with
        /// --dry-run: a live run always sends as of today
        #[arg(long, requires = "dry_run")]
        today: Option<String>,
        /// Print what would be sent, going by the payments already recorded;
        /// sync nothing, send nothing and record nothing. Works with
        /// reminders off, as a preview of the first run
        #[arg(long)]
        dry_run: bool,
        /// With --dry-run, print each email in full as it would go: headers,
        /// greeting, body and sign-off
        #[arg(long, requires = "dry_run")]
        show_email: bool,
        /// With --dry-run, run every day from --today (or today) through this
        /// date, YYYY-MM-DD, on a copy of the books, and list who would be
        /// emailed each day. Nothing is sent and the books are not changed
        #[arg(long, requires = "dry_run", conflicts_with = "show_email")]
        through: Option<String>,
    },
    /// Put one invoice back in the reminder cadence.
    On {
        /// Invoice number (shown in `nigel invoice list`)
        number: i64,
    },
    /// Take one invoice out of the reminder cadence.
    Off {
        /// Invoice number (shown in `nigel invoice list`)
        number: i64,
    },
    /// Turn reminders on for these books. Shows what the first run would
    /// send and asks first.
    Enable {
        /// Turn them on without asking, for a script
        #[arg(long)]
        yes: bool,
    },
    /// Turn reminders off for these books.
    Disable,
    /// Show the reminder cadence for these books and the dates a sample
    /// invoice would be reminded on.
    #[command(args_conflicts_with_subcommands = true)]
    Cadence {
        /// The sample invoice's due date: YYYY-MM-DD (default: 30 days from today)
        #[arg(long)]
        due: Option<String>,
        #[command(subcommand)]
        command: Option<InvoiceRemindCadenceCommands>,
    },
}

#[derive(Subcommand)]
pub enum InvoiceRemindCadenceCommands {
    /// Save the reminder cadence for these books. What is given is the whole
    /// cadence: a part left out is empty. Steps that already fell for an open
    /// invoice are passed over, never sent late.
    Set {
        /// Days before the due date to send a reminder, e.g. `--before 3` or
        /// `--before 7,3`
        #[arg(long, value_delimiter = ',')]
        before: Vec<i64>,
        /// Days after the due date to send a reminder, e.g. `--after 7`
        #[arg(long, value_delimiter = ',')]
        after: Vec<i64>,
        /// Then repeat this many days apart after the last --after day
        #[arg(long)]
        every: Option<i64>,
        /// Stop repeating once an invoice is this many days overdue (default:
        /// repeat until paid)
        #[arg(long, requires = "every")]
        stop_after: Option<i64>,
    },
}

#[derive(Subcommand)]
pub enum InvoiceTemplateCommands {
    /// Write the built-in invoice template out as a starting point.
    Export {
        /// Destination (default: <data_dir>/templates/invoice.html)
        #[arg(long)]
        output: Option<String>,
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
    },
    /// Show where Nigel looks for a custom invoice template.
    Path,
}

#[derive(Subcommand)]
pub enum DocumentCommands {
    /// List, add, rename or deactivate document kinds.
    Kinds {
        #[command(subcommand)]
        command: Option<DocumentKindsCommands>,
    },
    /// File a PDF as a new draft document.
    Add {
        /// Client id
        #[arg(long)]
        client: i64,
        /// Kind name, e.g. Proposal
        #[arg(long)]
        kind: String,
        #[arg(long)]
        title: String,
        /// Path to the PDF
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// List documents.
    List {
        #[arg(long)]
        client: Option<i64>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        kind: Option<String>,
    },
    /// Show one document: every version, its recipients and every response.
    Show { id: i64 },
    /// Render the recipient pages and the PDF to local files, with no network.
    Preview {
        id: i64,
        /// Directory to write into (default: <data dir>/previews)
        #[arg(long)]
        output_dir: Option<String>,
    },
    /// Publish a document and email the signer, any collaborators and any CCs their own links.
    Send {
        id: i64,
        /// "Name <email>" (default: the client's billing contact)
        #[arg(long)]
        signer: Option<String>,
        /// "Name <email>", repeatable
        #[arg(long = "collaborator")]
        collaborators: Vec<String>,
        /// "Name <email>" to copy on the signing with a read-only link, repeatable
        /// (default: whoever the last sent version copied)
        #[arg(long = "cc")]
        cc: Vec<String>,
        /// Copy nobody, not even the CCs of the last sent version
        #[arg(long = "no-cc", conflicts_with = "cc")]
        no_cc: bool,
        /// Send without confirmation (required when stdin is not a TTY)
        #[arg(long)]
        yes: bool,
        /// Open each email with this greeting instead of the saved default
        #[arg(long, value_name = "TEXT")]
        message: Option<String>,
        /// Send the emails with no greeting
        #[arg(long = "no-message", conflicts_with = "message")]
        no_message: bool,
    },
    /// Remind the signer and collaborators of a sent document, emailing each the link they were sent. Nothing is republished.
    Remind {
        id: i64,
        /// Send without confirmation (required when stdin is not a TTY)
        #[arg(long)]
        yes: bool,
        /// Open each email with this greeting instead of the saved default
        #[arg(long, value_name = "TEXT")]
        message: Option<String>,
        /// Send the emails with no greeting
        #[arg(long = "no-message", conflicts_with = "message")]
        no_message: bool,
    },
    /// Replace the PDF of a draft, keeping its client, kind and title. Once sent, use `revise`.
    Replace {
        id: i64,
        /// Path to the new PDF
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// Add a new version of the PDF as a draft: live pages show "being revised" until it is sent, then "superseded".
    Revise {
        id: i64,
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// Withdraw a document. Terminal — its pages are replaced with a withdrawn notice, and everyone on the latest sent version is emailed.
    Withdraw {
        id: i64,
        /// Withdraw without confirmation (required when stdin is not a TTY)
        #[arg(long)]
        yes: bool,
        /// Open the email with this greeting instead of "Hi" and their first name
        #[arg(long, value_name = "TEXT")]
        message: Option<String>,
        /// Send the email with no greeting
        #[arg(long = "no-message", conflicts_with = "message")]
        no_message: bool,
        /// Add this line to the email, e.g. "A corrected version will follow."
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        /// Email nobody
        #[arg(long = "no-email", conflicts_with_all = ["message", "no_message", "note"])]
        no_email: bool,
        /// Withdraw even when the online responses cannot be checked first;
        /// the emails then say the document will be voided if they have already signed
        #[arg(long = "skip-response-check")]
        skip_response_check: bool,
    },
    /// Record the client's acceptance received outside the response page.
    Accept {
        id: i64,
        #[arg(long)]
        name: String,
        /// The role they sign in, e.g. "Director of Operations"
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        date: Option<String>,
    },
    /// Record a change request received outside the response page.
    #[command(name = "request-changes")]
    RequestChanges {
        id: i64,
        #[arg(long)]
        name: String,
        #[arg(long)]
        note: String,
        #[arg(long)]
        date: Option<String>,
    },
    /// Record the client's decline received outside the response page.
    Decline {
        id: i64,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        date: Option<String>,
    },
    /// Pull online responses and record them. Run from cron beside `invoice schedule run`.
    Sync,
    /// Record your countersignature on an accepted document, then publish its
    /// signing record and email every recipient the signed copy.
    Countersign {
        id: i64,
        #[arg(long)]
        name: String,
        /// The role they sign in, e.g. "Director of Operations"
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        date: Option<String>,
    },
    /// Regenerate an executed document's signing record and republish it.
    SigningRecord { id: i64 },
}

#[derive(Subcommand)]
pub enum DocumentKindsCommands {
    /// List every kind, including inactive ones.
    List,
    /// Add a kind.
    Add { name: String },
    /// Rename a kind.
    Rename { id: i64, name: String },
    /// Stop offering a kind for new documents.
    Deactivate { id: i64 },
    /// Offer a deactivated kind for new documents again.
    Reactivate { id: i64 },
}

#[derive(Subcommand)]
pub enum InvoiceScheduleCommands {
    /// Create a schedule. Line items as "desc:qty:unit", repeatable, or seed
    /// them from an existing invoice with --from.
    Add {
        /// Client ID (shown in `nigel client list`)
        #[arg(long)]
        client: i64,
        /// Cadence: monthly, quarterly, or yearly
        #[arg(long)]
        cadence: String,
        /// First period's issue date: YYYY-MM-DD
        #[arg(long)]
        start: String,
        /// Day of the month to bill on, clamped in short months (default: the start date's day)
        #[arg(long = "anchor-day")]
        anchor_day: Option<u32>,
        /// Days from issue to due on each generated invoice
        #[arg(long = "net-days")]
        net_days: Option<i64>,
        /// Currency code (default: USD, or the source invoice's with --from)
        #[arg(long)]
        currency: Option<String>,
        /// Line item as "desc:qty:unit" (repeatable)
        #[arg(long = "item")]
        items: Vec<String>,
        /// Seed the items, currency, notes, terms and its issue-to-due term from this invoice number
        #[arg(long = "from", conflicts_with = "items")]
        from: Option<i64>,
        /// Notes rendered on every generated invoice
        #[arg(long)]
        notes: Option<String>,
        /// Payment terms rendered on every generated invoice
        #[arg(long)]
        terms: Option<String>,
        /// Send each generated invoice instead of leaving it a draft
        #[arg(long)]
        autosend: bool,
    },
    /// List schedules.
    List {
        /// Include paused and ended schedules
        #[arg(long)]
        all: bool,
    },
    /// Show one schedule, its items, and what it has generated.
    Show {
        /// Schedule ID (shown in `nigel invoice schedule list`)
        id: i64,
    },
    /// Edit a schedule. Changes apply to future invoices, never past ones.
    Edit {
        /// Schedule ID
        id: i64,
        /// New anchor day
        #[arg(long = "anchor-day")]
        anchor_day: Option<u32>,
        /// New net days
        #[arg(long = "net-days")]
        net_days: Option<i64>,
        /// Drop the net days, so generated invoices carry no due date
        #[arg(long = "clear-net-days", conflicts_with = "net_days")]
        clear_net_days: bool,
        /// New currency code
        #[arg(long)]
        currency: Option<String>,
        /// Replace the notes
        #[arg(long)]
        notes: Option<String>,
        /// Replace the payment terms
        #[arg(long)]
        terms: Option<String>,
        /// Line item as "desc:qty:unit" (repeatable); replaces every existing line
        #[arg(long = "item")]
        items: Vec<String>,
        /// Send each generated invoice from now on
        #[arg(long)]
        autosend: bool,
        /// Leave each generated invoice a draft from now on
        #[arg(long = "no-autosend", conflicts_with = "autosend")]
        no_autosend: bool,
    },
    /// Stop generating from a schedule without ending it.
    Pause {
        /// Schedule ID
        id: i64,
    },
    /// Start generating from a paused schedule again.
    Resume {
        /// Schedule ID
        id: i64,
    },
    /// End a schedule for good. Its history is kept.
    ///
    /// A schedule that still owes periods is refused until you say which you
    /// meant, since writing off the work and billing it are both consequential.
    End {
        /// Schedule ID
        id: i64,
        /// Generate the periods it still owes as drafts, then end
        #[arg(long)]
        bill: bool,
        /// End without billing the periods it still owes
        #[arg(long, conflicts_with = "bill")]
        forgive: bool,
    },
    /// Generate every invoice currently due. Built for cron and launchd — it
    /// never prompts.
    Run,
}

#[derive(Subcommand)]
pub enum RulesCommands {
    /// Add a categorization rule.
    Add {
        /// Pattern to match against transaction descriptions
        pattern: String,
        /// Category name to assign
        #[arg(long)]
        category: String,
        /// Normalized vendor name
        #[arg(long)]
        vendor: Option<String>,
        /// Match type: contains, starts_with, regex
        #[arg(long = "match-type", default_value = "contains")]
        match_type: String,
        /// Rule priority (higher wins)
        #[arg(long, default_value = "0")]
        priority: i64,
    },
    /// List all categorization rules.
    List,
    /// Update an existing rule.
    Update {
        /// Rule ID (shown in `nigel rules list`)
        id: i64,
        /// New pattern
        #[arg(long)]
        pattern: Option<String>,
        /// New category name
        #[arg(long)]
        category: Option<String>,
        /// New vendor name
        #[arg(long)]
        vendor: Option<String>,
        /// New match type: contains, starts_with, regex
        #[arg(long = "match-type")]
        match_type: Option<String>,
        /// New priority
        #[arg(long)]
        priority: Option<i64>,
    },
    /// Delete (deactivate) a rule by ID.
    Delete {
        /// Rule ID (shown in `nigel rules list`)
        id: i64,
    },
    /// Test a pattern against existing transactions without creating a rule.
    Test {
        /// Pattern to match against transaction descriptions
        pattern: String,
        /// Match type: contains, starts_with, regex
        #[arg(long = "match-type", default_value = "contains")]
        match_type: String,
    },
}

/// Shared output arguments for report subcommands.
#[derive(Args, Clone, Default)]
pub struct ReportOutputArgs {
    /// Mode: view (default, interactive) or export (write to file)
    #[arg(long)]
    pub mode: Option<String>,
    /// Export format: pdf (default), text, or json (register and balance only)
    #[arg(long)]
    pub format: Option<String>,
    /// Output file path (implies --mode export)
    #[arg(long)]
    pub output: Option<String>,
}

/// Shared non-date filters for the register surfaces (report and browse).
#[derive(Args, Clone, Default)]
pub struct RegisterFilterArgs {
    /// Filter by account name
    #[arg(long)]
    pub account: Option<String>,
    /// Filter by category name
    #[arg(long)]
    pub category: Option<String>,
    /// Show only transactions with no category
    #[arg(long, conflicts_with = "category")]
    pub uncategorized: bool,
}

impl RegisterFilterArgs {
    /// Validate the category name against the database, resolving it to an id;
    /// the account passes through unvalidated.
    pub fn resolve(
        &self,
        conn: &rusqlite::Connection,
    ) -> nigel_core::error::Result<nigel_core::reports::RegisterFilters> {
        nigel_core::reports::RegisterFilters::resolve(
            conn,
            self.account.clone(),
            self.category.clone(),
            self.uncategorized,
        )
    }

    /// Filename-safe fragments describing the selection, for default export paths.
    pub fn slug_parts(&self) -> Vec<String> {
        nigel_core::reports::register_slug_parts(
            self.account.as_deref(),
            self.category.as_deref(),
            self.uncategorized,
        )
    }
}

#[derive(Subcommand)]
pub enum ReportCommands {
    /// Profit & Loss report.
    Pnl {
        /// Month filter: YYYY-MM
        #[arg(long)]
        month: Option<String>,
        /// Year filter: YYYY
        #[arg(long)]
        year: Option<i32>,
        /// Start date: YYYY-MM-DD
        #[arg(long = "from")]
        from_date: Option<String>,
        /// End date: YYYY-MM-DD
        #[arg(long = "to")]
        to_date: Option<String>,
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// Expense breakdown report.
    Expenses {
        #[arg(long)]
        month: Option<String>,
        #[arg(long)]
        year: Option<i32>,
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// Tax summary organized by IRS line items.
    Tax {
        #[arg(long)]
        year: Option<i32>,
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// Cash flow report with monthly inflows/outflows.
    Cashflow {
        #[arg(long)]
        month: Option<String>,
        #[arg(long)]
        year: Option<i32>,
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// Transaction register — all transactions for a date period.
    Register {
        #[arg(long)]
        month: Option<String>,
        #[arg(long)]
        year: Option<i32>,
        #[arg(long = "from")]
        from_date: Option<String>,
        #[arg(long = "to")]
        to_date: Option<String>,
        #[command(flatten)]
        filters: RegisterFilterArgs,
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// Show all flagged/uncategorized transactions.
    Flagged {
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// Cash position snapshot.
    Balance {
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// A/R aging — outstanding invoices by age. Always as of today.
    Aging {
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// K-1 preparation worksheet (Form 1120-S).
    K1 {
        #[arg(long)]
        year: Option<i32>,
        #[command(flatten)]
        output: ReportOutputArgs,
    },
    /// Export all reports (export-only).
    /// Note: All uses top-level fields instead of ReportOutputArgs because it has
    /// output_dir (not output) and is always export mode (no --mode flag needed).
    All {
        #[arg(long)]
        year: Option<i32>,
        /// Output directory
        #[arg(long = "output-dir")]
        output_dir: Option<String>,
        /// Export format: pdf (default) or text
        #[arg(long)]
        format: Option<String>,
    },
}

impl ReportCommands {
    pub fn output_args(&self) -> ReportOutputArgs {
        match self {
            Self::Pnl { output, .. } => output.clone(),
            Self::Expenses { output, .. } => output.clone(),
            Self::Tax { output, .. } => output.clone(),
            Self::Cashflow { output, .. } => output.clone(),
            Self::Register { output, .. } => output.clone(),
            Self::Flagged { output, .. } => output.clone(),
            Self::Balance { output, .. } => output.clone(),
            Self::Aging { output, .. } => output.clone(),
            Self::K1 { output, .. } => output.clone(),
            Self::All { format, .. } => ReportOutputArgs {
                mode: Some("export".to_string()),
                format: format.clone(),
                output: None,
            },
        }
    }

    /// Base filename for a default export path: the report name followed by
    /// slugified fragments for any active filters.
    pub fn export_basename(&self) -> String {
        let mut name = self.report_name().to_string();
        if let Self::Register { filters, .. } = self {
            for part in filters.slug_parts() {
                name.push('-');
                name.push_str(&part);
            }
        }
        name
    }

    pub fn kind(&self) -> ReportKind {
        match self {
            Self::Pnl { .. } => ReportKind::Pnl,
            Self::Expenses { .. } => ReportKind::Expenses,
            Self::Tax { .. } => ReportKind::Tax,
            Self::Cashflow { .. } => ReportKind::Cashflow,
            Self::Register { .. } => ReportKind::Register,
            Self::Flagged { .. } => ReportKind::Flagged,
            Self::Balance { .. } => ReportKind::Balance,
            Self::Aging { .. } => ReportKind::Aging,
            Self::K1 { .. } => ReportKind::K1,
            Self::All { .. } => ReportKind::All,
        }
    }

    pub fn report_name(&self) -> &'static str {
        self.kind().as_str()
    }
}

#[derive(Subcommand)]
pub enum BrowseCommands {
    /// Interactive transaction register browser.
    Register {
        #[arg(long)]
        month: Option<String>,
        #[arg(long)]
        year: Option<i32>,
        #[arg(long = "from")]
        from_date: Option<String>,
        #[arg(long = "to")]
        to_date: Option<String>,
        #[command(flatten)]
        filters: RegisterFilterArgs,
    },
}

/// Whether a command may run the launch syncs (Stripe payments and document
/// responses) before it runs. `restore` overwrites the database a sync would
/// write to, `invoice sync`, `document sync` and a live `invoice remind run` do
/// the same work themselves, a reminder preview is defined to change nothing,
/// `serve` may have a locked database and should not block on a network poll,
/// and the previews (`document preview` included) and templates are defined to
/// make no network call at all.
pub fn launch_sync_allowed(command: &Commands) -> bool {
    !matches!(
        command,
        Commands::Init { .. }
            | Commands::Demo
            | Commands::Load { .. }
            | Commands::Update
            | Commands::Completions { .. }
            | Commands::Password { .. }
            | Commands::Restore { .. }
            | Commands::Serve { .. }
            | Commands::User { .. }
            | Commands::Invoice {
                command: InvoiceCommands::Sync
                    | InvoiceCommands::Preview { .. }
                    | InvoiceCommands::Template { .. }
                    | InvoiceCommands::Remind { .. }
            }
            | Commands::Document {
                command: DocumentCommands::Preview { .. } | DocumentCommands::Sync
            }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_flags_resolve_to_a_greeting_request() {
        assert_eq!(greeting_arg(None, false), None, "the saved default");
        assert_eq!(greeting_arg(None, true), Some(String::new()), "none");
        assert_eq!(
            greeting_arg(Some("Thanks, Acme."), false),
            Some("Thanks, Acme.".into())
        );
    }

    #[test]
    fn document_remind_takes_yes_and_message_and_refuses_both_messages() {
        let Some(Commands::Document {
            command:
                DocumentCommands::Remind {
                    id,
                    yes,
                    message,
                    no_message,
                },
        }) = Cli::try_parse_from([
            "nigel",
            "document",
            "remind",
            "6",
            "--yes",
            "--message",
            "Hi",
        ])
        .unwrap()
        .command
        else {
            panic!("expected document remind");
        };
        assert_eq!(
            (id, yes, message.as_deref(), no_message),
            (6, true, Some("Hi"), false)
        );
        assert!(Cli::try_parse_from([
            "nigel",
            "document",
            "remind",
            "6",
            "--message",
            "Hi",
            "--no-message"
        ])
        .is_err());
    }

    #[test]
    fn cc_and_no_cc_parse_and_map_to_the_cc_a_send_copies() {
        let Some(Commands::Document {
            command: DocumentCommands::Send { cc, no_cc, .. },
        }) = Cli::try_parse_from([
            "nigel",
            "document",
            "send",
            "1",
            "--cc",
            "Alex Example <alex@cedar.test>",
            "--cc",
            "lee@cedar.test",
        ])
        .unwrap()
        .command
        else {
            panic!("a document send");
        };
        assert_eq!(cc, ["Alex Example <alex@cedar.test>", "lee@cedar.test"]);
        assert_eq!(cc_arg(&cc, no_cc), Some(&cc[..]));

        let Some(Commands::Document {
            command: DocumentCommands::Send { cc, no_cc, .. },
        }) = Cli::try_parse_from(["nigel", "document", "send", "1", "--no-cc"])
            .unwrap()
            .command
        else {
            panic!("a document send");
        };
        assert_eq!(cc_arg(&cc, no_cc), Some(&[][..]));
        assert_eq!(cc_arg(&[], false), None, "neither carries the CCs over");
        assert!(Cli::try_parse_from([
            "nigel",
            "document",
            "send",
            "1",
            "--no-cc",
            "--cc",
            "lee@cedar.test"
        ])
        .is_err());
    }

    #[test]
    fn message_and_no_message_parse_and_conflict_on_both_sends() {
        for kind in ["invoice", "document"] {
            let parsed =
                Cli::try_parse_from(["nigel", kind, "send", "1", "--message", "Hi Globex"]);
            assert!(parsed.is_ok(), "{kind}");
            assert!(Cli::try_parse_from(["nigel", kind, "send", "1", "--no-message"]).is_ok());
            assert!(
                Cli::try_parse_from([
                    "nigel",
                    kind,
                    "send",
                    "1",
                    "--message",
                    "Hi",
                    "--no-message"
                ])
                .is_err(),
                "{kind}: the two conflict"
            );
        }
        let Some(Commands::Invoice {
            command:
                InvoiceCommands::Send {
                    message,
                    no_message,
                    ..
                },
        }) = Cli::try_parse_from([
            "nigel",
            "invoice",
            "send",
            "1248",
            "--message",
            "Hi Initech",
        ])
        .unwrap()
        .command
        else {
            panic!("an invoice send");
        };
        assert_eq!(message.as_deref(), Some("Hi Initech"));
        assert!(!no_message);
    }

    #[test]
    fn a_sent_greeting_prints_indented_under_its_label() {
        assert_eq!(
            format_sent_greeting(Some("Thanks, Acme.\nInvoice below.")),
            "Email greeting:\n  Thanks, Acme.\n  Invoice below.\n"
        );
        assert_eq!(format_sent_greeting(None), "");
        assert_eq!(
            format_sent_greeting(Some("Hi\x1b[2J Acme\u{202E}")),
            "Email greeting:\n  Hi [2J Acme \n"
        );
    }

    #[test]
    fn launch_sync_skips_document_sync_and_both_previews() {
        assert!(!launch_sync_allowed(&Commands::Document {
            command: DocumentCommands::Sync
        }));
        assert!(!launch_sync_allowed(&Commands::Document {
            command: DocumentCommands::Preview {
                id: 1,
                output_dir: None
            }
        }));
        assert!(!launch_sync_allowed(&Commands::Invoice {
            command: InvoiceCommands::Preview {
                number: 1,
                output_dir: None
            }
        }));
        assert!(launch_sync_allowed(&Commands::Document {
            command: DocumentCommands::Show { id: 1 }
        }));
    }

    #[test]
    fn reminder_commands_run_no_launch_sync() {
        for args in [
            vec!["nigel", "invoice", "remind", "run"],
            vec!["nigel", "invoice", "remind", "run", "--dry-run"],
            vec!["nigel", "invoice", "remind", "enable"],
            vec!["nigel", "invoice", "remind", "off", "1249"],
            vec!["nigel", "invoice", "remind", "disable"],
            vec!["nigel", "invoice", "remind", "cadence"],
            vec![
                "nigel",
                "invoice",
                "remind",
                "cadence",
                "--due",
                "2027-01-15",
            ],
            vec![
                "nigel", "invoice", "remind", "cadence", "set", "--after", "7",
            ],
        ] {
            let cli = Cli::try_parse_from(&args).unwrap();
            assert!(!launch_sync_allowed(&cli.command.unwrap()), "{args:?}");
        }
    }

    #[test]
    fn cadence_set_takes_lists_a_repeat_and_a_stop() {
        let cli = Cli::try_parse_from([
            "nigel",
            "invoice",
            "remind",
            "cadence",
            "set",
            "--before",
            "7,3",
            "--after",
            "1",
            "--after",
            "7",
            "--every",
            "7",
            "--stop-after",
            "90",
        ])
        .unwrap();
        let Some(Commands::Invoice {
            command:
                InvoiceCommands::Remind {
                    command:
                        InvoiceRemindCommands::Cadence {
                            command:
                                Some(InvoiceRemindCadenceCommands::Set {
                                    before,
                                    after,
                                    every,
                                    stop_after,
                                }),
                            ..
                        },
                },
        }) = cli.command
        else {
            panic!("not a cadence set");
        };
        assert_eq!(before, vec![7, 3]);
        assert_eq!(after, vec![1, 7]);
        assert_eq!(every, Some(7));
        assert_eq!(stop_after, Some(90));
        assert!(
            Cli::try_parse_from([
                "nigel",
                "invoice",
                "remind",
                "cadence",
                "set",
                "--after",
                "7",
                "--stop-after",
                "30"
            ])
            .is_err(),
            "a stop needs a repeat"
        );
    }

    #[test]
    fn previews_never_reach_the_network() {
        for args in [
            ["nigel", "invoice", "preview", "1"],
            ["nigel", "invoice", "template", "path"],
            ["nigel", "document", "preview", "1"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(!launch_sync_allowed(&cli.command.unwrap()), "{args:?}");
        }
        let cli = Cli::try_parse_from(["nigel", "document", "list"]).unwrap();
        assert!(launch_sync_allowed(&cli.command.unwrap()));
    }

    #[test]
    fn user_commands_never_reach_the_network() {
        let cli = Cli::try_parse_from(["nigel", "user", "list"]).unwrap();
        assert!(!launch_sync_allowed(&cli.command.unwrap()));
    }

    #[test]
    fn user_add_takes_exactly_one_of_admin_or_role() {
        let base = [
            "nigel",
            "user",
            "add",
            "pat@example.com",
            "--name",
            "Pat Example",
        ];
        assert!(Cli::try_parse_from(base).is_err(), "neither");
        let both = [&base[..], &["--admin", "--role", "bookkeeper"]].concat();
        assert!(Cli::try_parse_from(both).is_err(), "both");
        let admin = [&base[..], &["--admin"]].concat();
        assert!(Cli::try_parse_from(admin).is_ok());
        let role = [&base[..], &["--role", "read-only"]].concat();
        assert!(Cli::try_parse_from(role).is_ok());
        let bogus = [&base[..], &["--role", "owner"]].concat();
        assert!(Cli::try_parse_from(bogus).is_err());
    }
}
