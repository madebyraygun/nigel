use std::fmt;

use thiserror::Error;

/// Why a delete was refused. The variants are the vocabulary the API publishes
/// as `details.reason`, so the client can render its own wording instead of
/// parsing ours.
///
/// A reason that counts something carries the count, because the two are only
/// ever correct together: `NotDeletable` is about the row's own state and has
/// nothing to count, and a shared `count: 0` beside it would put a figure
/// nobody chose on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockReason {
    HasTransactions(i64),
    HasActiveRules(i64),
    HasInvoices(i64),
    HasDocuments(i64),
    /// The row is not the freshly-entered draft this delete is for: it has been
    /// published, paid or voided.
    NotDeletable,
    /// A recurring schedule generated this invoice, and the run row recording
    /// which period it billed points at it. The schedule's id, not a count.
    FromSchedule(i64),
}

/// A refused delete: what was being deleted and why.
///
/// `Display` is the message the CLI and the TUI have always printed; the parts
/// stay separately readable so the API can answer with a code and a count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeleteBlock {
    /// The noun in the message: "account", "category", "client" or "invoice".
    pub subject: &'static str,
    pub reason: BlockReason,
}

impl DeleteBlock {
    pub fn transactions(subject: &'static str, count: i64) -> Self {
        Self {
            subject,
            reason: BlockReason::HasTransactions(count),
        }
    }

    pub fn active_rules(subject: &'static str, count: i64) -> Self {
        Self {
            subject,
            reason: BlockReason::HasActiveRules(count),
        }
    }

    pub fn invoices(subject: &'static str, count: i64) -> Self {
        Self {
            subject,
            reason: BlockReason::HasInvoices(count),
        }
    }

    pub fn documents(subject: &'static str, count: i64) -> Self {
        Self {
            subject,
            reason: BlockReason::HasDocuments(count),
        }
    }

    pub fn not_deletable(subject: &'static str) -> Self {
        Self {
            subject,
            reason: BlockReason::NotDeletable,
        }
    }

    pub fn from_schedule(subject: &'static str, schedule_id: i64) -> Self {
        Self {
            subject,
            reason: BlockReason::FromSchedule(schedule_id),
        }
    }

    pub fn reason_code(&self) -> &'static str {
        match self.reason {
            BlockReason::HasTransactions(_) => "has_transactions",
            BlockReason::HasActiveRules(_) => "has_active_rules",
            BlockReason::HasInvoices(_) => "has_invoices",
            BlockReason::HasDocuments(_) => "has_documents",
            BlockReason::NotDeletable => "not_deletable",
            BlockReason::FromSchedule(_) => "from_schedule",
        }
    }

    /// How many blocking rows there are, for the reasons that count something.
    pub fn count(&self) -> Option<i64> {
        match self.reason {
            BlockReason::HasTransactions(n)
            | BlockReason::HasActiveRules(n)
            | BlockReason::HasInvoices(n)
            | BlockReason::HasDocuments(n) => Some(n),
            // A schedule id is an identifier, not a tally: putting it in
            // `count` would render as "has 3 …" wherever a count is printed.
            BlockReason::NotDeletable | BlockReason::FromSchedule(_) => None,
        }
    }
}

impl fmt::Display for DeleteBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let subject = self.subject;
        let plural = |count: i64| if count == 1 { "" } else { "s" };
        match self.reason {
            BlockReason::HasTransactions(count) => {
                write!(
                    f,
                    "Cannot delete: {subject} has {count} transaction{}",
                    plural(count)
                )
            }
            BlockReason::HasActiveRules(count) => {
                write!(
                    f,
                    "Cannot delete: {subject} has {count} active rule{}",
                    plural(count)
                )
            }
            BlockReason::HasInvoices(count) => {
                write!(
                    f,
                    "Cannot delete: {subject} has {count} invoice{}",
                    plural(count)
                )
            }
            BlockReason::HasDocuments(count) => {
                write!(
                    f,
                    "Cannot delete: {subject} has {count} document{}",
                    plural(count)
                )
            }
            BlockReason::NotDeletable => {
                write!(
                    f,
                    "Cannot delete: {subject} has been sent, paid or voided — only an unsent draft with no payments can be deleted"
                )
            }
            BlockReason::FromSchedule(schedule_id) => {
                write!(
                    f,
                    "Cannot delete: {subject} was generated by schedule {schedule_id}, which keeps it as the record of what that period billed — void it instead"
                )
            }
        }
    }
}

/// A parse that produced no rows: which importer ran, how many rows it
/// refused, and the first few reasons it gave.
///
/// Carried rather than flattened into a string at the raise site, because the
/// API publishes the parts as `details` and the CLI prints the sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyImport {
    /// A built-in importer key, a saved profile name, or `generic`.
    pub format: String,
    pub malformed: usize,
    pub reasons: Vec<String>,
}

impl EmptyImport {
    /// How many reasons a message quotes. Enough to see a pattern, few enough
    /// that a statement of nothing but bad rows does not print itself.
    pub const REASON_LIMIT: usize = 3;
}

impl fmt::Display for EmptyImport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Nothing could be read from this file as `{}`: ",
            self.format
        )?;
        if self.malformed == 0 {
            write!(f, "no rows matched the format.")?;
        } else {
            let rows = if self.malformed == 1 {
                "row was"
            } else {
                "rows were"
            };
            write!(f, "{} {rows} malformed", self.malformed)?;
            if self.reasons.is_empty() {
                write!(f, ".")?;
            } else {
                write!(f, " ({}).", self.reasons.join("; "))?;
            }
        }
        write!(
            f,
            " Nothing was imported and the file was not recorded — correct the format or the column mapping and import it again."
        )
    }
}

#[derive(Error, Debug)]
pub enum NigelError {
    #[error("Database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("CSV error: {0}")]
    Csv(#[from] csv::Error),

    #[error("Not initialized. Run `nigel init` first to set up your data directory.")]
    NotInitialized,

    #[error("Account '{0}' not found. Run `nigel accounts list` to see available accounts, or `nigel accounts add` to create one.")]
    UnknownAccount(String),

    #[error("Unknown format: '{0}'. Run `nigel import --help` for supported formats.")]
    UnknownFormat(String),

    #[error("Couldn't detect the format of this file for account type '{0}'. Use `--format <key>` to specify. Run `nigel import --help` for supported formats.")]
    NoImporter(String),

    #[error("No transactions found for {account} in {month}.")]
    NoTransactions { account: String, month: String },

    #[error("Unknown category: {0}")]
    UnknownCategory(String),

    #[error("Document kind not found: {0}")]
    UnknownDocumentKind(String),

    #[error("Settings error: {0}")]
    Settings(String),

    /// settings.json exists but could not be read or parsed. Every writer
    /// refuses rather than replacing it with defaults, so the message says the
    /// file is untouched.
    #[error("{path} could not be read ({reason}). Nothing has been written to it; fix the file or move it aside, then try again.")]
    SettingsUnreadable { path: String, reason: String },

    /// A record that was addressed by id or name is not there.
    #[error("{0}")]
    NotFound(String),

    /// The caller's input is wrong: an empty name, an unknown type, a pattern
    /// that will not compile.
    #[error("{0}")]
    Invalid(String),

    /// A name that has to be unique is taken. `kind` is capitalized because it
    /// opens the sentence.
    #[error("{kind} name already exists: {name}")]
    DuplicateName { kind: &'static str, name: String },

    /// A delete refused by a guardrail.
    #[error("{0}")]
    Blocked(DeleteBlock),

    /// A parse that produced no rows. Refused rather than recorded, so the
    /// file's checksum stays free for the corrected import.
    #[error("{0}")]
    EmptyImport(EmptyImport),

    /// Any other state conflict, carrying the machine-readable reason the API
    /// publishes alongside the message.
    #[error("{message}")]
    Conflict { code: &'static str, message: String },

    /// An email greeting the send or the settings cannot take.
    #[error("{0}")]
    GreetingInvalid(Box<crate::invoicing::greeting::GreetingRefusal>),

    #[cfg(feature = "pdf")]
    #[error("PDF error: {0}")]
    Pdf(String),

    /// The mail service refused a message, or was never reached: whatever the
    /// reason, no email went. Distinct from [`NigelError::Other`] so a caller
    /// that must not send twice knows a retry is safe.
    #[error("{0}")]
    MailRefused(String),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, NigelError>;

#[cfg(test)]
mod tests {
    use super::*;

    /// These strings are printed by the CLI and the TUI. They are asserted here
    /// so a future edit to the structured form cannot quietly reword them.
    #[test]
    fn delete_blocks_read_exactly_as_they_always_have() {
        let cases = [
            (
                DeleteBlock::transactions("account", 1),
                "Cannot delete: account has 1 transaction",
            ),
            (
                DeleteBlock::transactions("account", 12),
                "Cannot delete: account has 12 transactions",
            ),
            (
                DeleteBlock::transactions("category", 1),
                "Cannot delete: category has 1 transaction",
            ),
            (
                DeleteBlock::active_rules("category", 1),
                "Cannot delete: category has 1 active rule",
            ),
            (
                DeleteBlock::active_rules("category", 3),
                "Cannot delete: category has 3 active rules",
            ),
            (
                DeleteBlock::invoices("client", 1),
                "Cannot delete: client has 1 invoice",
            ),
            (
                DeleteBlock::invoices("client", 3),
                "Cannot delete: client has 3 invoices",
            ),
            (
                DeleteBlock::documents("client", 1),
                "Cannot delete: client has 1 document",
            ),
            (
                DeleteBlock::documents("client", 2),
                "Cannot delete: client has 2 documents",
            ),
            (
                DeleteBlock::not_deletable("invoice"),
                "Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted",
            ),
            (
                DeleteBlock::from_schedule("invoice", 3),
                "Cannot delete: invoice was generated by schedule 3, which keeps it as the record of what that period billed — void it instead",
            ),
        ];
        for (block, expected) in cases {
            assert_eq!(block.to_string(), expected);
            assert_eq!(NigelError::Blocked(block).to_string(), expected);
        }
    }

    #[test]
    fn block_reasons_have_stable_wire_codes() {
        assert_eq!(
            DeleteBlock::transactions("account", 1).reason_code(),
            "has_transactions"
        );
        assert_eq!(
            DeleteBlock::active_rules("category", 1).reason_code(),
            "has_active_rules"
        );
        assert_eq!(
            DeleteBlock::invoices("client", 1).reason_code(),
            "has_invoices"
        );
        assert_eq!(
            DeleteBlock::documents("client", 1).reason_code(),
            "has_documents"
        );
        assert_eq!(
            DeleteBlock::not_deletable("invoice").reason_code(),
            "not_deletable"
        );
        assert_eq!(
            DeleteBlock::from_schedule("invoice", 3).reason_code(),
            "from_schedule"
        );
    }

    /// A refusal about the row's own state counts nothing, and must not put a
    /// zero on the wire beside a reason that never had a figure.
    #[test]
    fn only_the_counting_reasons_carry_a_count() {
        assert_eq!(DeleteBlock::transactions("account", 12).count(), Some(12));
        assert_eq!(DeleteBlock::active_rules("category", 3).count(), Some(3));
        assert_eq!(DeleteBlock::invoices("client", 1).count(), Some(1));
        assert_eq!(DeleteBlock::documents("client", 2).count(), Some(2));
        assert_eq!(DeleteBlock::not_deletable("invoice").count(), None);
        assert_eq!(DeleteBlock::from_schedule("invoice", 3).count(), None);
    }

    #[test]
    fn an_empty_import_says_the_format_the_count_and_the_first_reasons() {
        let empty = EmptyImport {
            format: "bofa_checking".into(),
            malformed: 3,
            reasons: vec![
                "date \"2026-03-02\" is not MM/DD/YYYY".into(),
                "date \"2026-03-09\" is not MM/DD/YYYY".into(),
                "amount \"n/a\" is not a number".into(),
            ],
        };

        assert_eq!(
            empty.to_string(),
            "Nothing could be read from this file as `bofa_checking`: 3 rows were malformed \
             (date \"2026-03-02\" is not MM/DD/YYYY; date \"2026-03-09\" is not MM/DD/YYYY; \
             amount \"n/a\" is not a number). Nothing was imported and the file was not \
             recorded — correct the format or the column mapping and import it again."
        );
        assert_eq!(
            NigelError::EmptyImport(empty.clone()).to_string(),
            empty.to_string()
        );
    }

    #[test]
    fn an_empty_import_with_nothing_malformed_says_so() {
        let empty = EmptyImport {
            format: "generic".into(),
            malformed: 0,
            reasons: Vec::new(),
        };

        assert_eq!(
            empty.to_string(),
            "Nothing could be read from this file as `generic`: no rows matched the format. \
             Nothing was imported and the file was not recorded — correct the format or the \
             column mapping and import it again."
        );
    }

    #[test]
    fn duplicate_name_opens_with_the_kind() {
        let err = NigelError::DuplicateName {
            kind: "Account",
            name: "BofA Checking".into(),
        };
        assert_eq!(
            err.to_string(),
            "Account name already exists: BofA Checking"
        );
    }
}
