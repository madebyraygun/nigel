use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension};

use crate::db::{set_metadata, AccountClass, Profile};
use crate::error::Result;
use crate::invoicing::invoices::{refresh_status, validate_date};

struct Migration {
    version: u32,
    description: &'static str,
    up: fn(&Connection) -> Result<()>,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "baseline — establish schema version tracking",
        up: |_conn| Ok(()),
    },
    Migration {
        version: 2,
        description: "add csv_profiles table for generic CSV column mappings",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE csv_profiles (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE,
                    date_col INTEGER NOT NULL,
                    desc_col INTEGER NOT NULL,
                    amount_col INTEGER NOT NULL,
                    date_format TEXT NOT NULL DEFAULT '%m/%d/%Y',
                    created_at TEXT DEFAULT (datetime('now'))
                )",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 3,
        description: "backfill 1120-S form_line for stock chart-of-accounts categories",
        up: |conn| {
            conn.execute_batch(
                "UPDATE categories SET form_line = '1120S-1a'
                     WHERE form_line IS NULL AND tax_line = 'Gross receipts'
                       AND name IN ('Client Services', 'Hosting & Maintenance', 'Reimbursements');
                 UPDATE categories SET form_line = '1120S-5'
                     WHERE form_line IS NULL AND tax_line = 'Other income'
                       AND name = 'Other Income';
                 UPDATE categories SET form_line = '1120S-2'
                     WHERE form_line IS NULL
                       AND tax_line = 'Schedule C Part III / 1120-S Line 2'
                       AND name = 'Cost of Goods Sold';
                 UPDATE categories SET form_line = 'excluded'
                     WHERE form_line IS NULL AND tax_line = 'Not deductible'
                       AND name = 'Transfer';",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 4,
        description: "add invoicing tables (clients, invoices, line items, payments)",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS clients (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    email TEXT,
                    billing_address TEXT,
                    notes TEXT,
                    created_at TEXT DEFAULT (datetime('now'))
                );
                CREATE TABLE IF NOT EXISTS invoices (
                    id INTEGER PRIMARY KEY,
                    number INTEGER NOT NULL UNIQUE,
                    client_id INTEGER NOT NULL,
                    issue_date TEXT NOT NULL,
                    due_date TEXT,
                    status TEXT NOT NULL DEFAULT 'draft',
                    currency TEXT NOT NULL DEFAULT 'USD',
                    subtotal REAL NOT NULL DEFAULT 0,
                    tax REAL NOT NULL DEFAULT 0,
                    total REAL NOT NULL DEFAULT 0,
                    notes TEXT,
                    terms TEXT,
                    token TEXT NOT NULL UNIQUE,
                    stripe_payment_link_id TEXT,
                    stripe_payment_link_url TEXT,
                    published_at TEXT,
                    created_at TEXT DEFAULT (datetime('now')),
                    FOREIGN KEY (client_id) REFERENCES clients(id)
                );
                CREATE TABLE IF NOT EXISTS invoice_line_items (
                    id INTEGER PRIMARY KEY,
                    invoice_id INTEGER NOT NULL,
                    description TEXT NOT NULL,
                    quantity REAL NOT NULL DEFAULT 1,
                    unit_amount REAL NOT NULL DEFAULT 0,
                    line_total REAL NOT NULL DEFAULT 0,
                    position INTEGER NOT NULL DEFAULT 0,
                    FOREIGN KEY (invoice_id) REFERENCES invoices(id)
                );
                CREATE TABLE IF NOT EXISTS invoice_payments (
                    id INTEGER PRIMARY KEY,
                    invoice_id INTEGER NOT NULL,
                    amount REAL NOT NULL,
                    paid_date TEXT NOT NULL,
                    method TEXT NOT NULL CHECK (method IN ('stripe','ach','direct_deposit','other')),
                    stripe_checkout_session_id TEXT UNIQUE,
                    recorded_at TEXT DEFAULT (datetime('now')),
                    FOREIGN KEY (invoice_id) REFERENCES invoices(id)
                );",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 5,
        description: "add voided_at to invoices so void is a derived status like sent",
        up: |conn| {
            // SQLite has no ADD COLUMN IF NOT EXISTS; the probe is what makes a
            // replay of this migration as harmless as v4's IF NOT EXISTS tables.
            let has_column: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('invoices') WHERE name = 'voided_at'",
                [],
                |r| r.get(0),
            )?;
            if !has_column {
                conn.execute_batch("ALTER TABLE invoices ADD COLUMN voided_at TEXT")?;
            }
            conn.execute_batch(
                "UPDATE invoices SET voided_at = COALESCE(published_at, issue_date)
                     WHERE status = 'void' AND voided_at IS NULL",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 6,
        description: "normalize stored invoice dates to zero-padded YYYY-MM-DD",
        up: |conn| {
            // A stored date is padded through `validate_date` itself, so the
            // migration and the writers cannot disagree about what a date is; a
            // value that rule rejects is left untouched rather than guessed at.
            let mut touched = BTreeSet::new();
            for column in ["issue_date", "due_date", "published_at", "voided_at"] {
                touched.extend(normalize_date_column(conn, "invoices", column)?);
            }
            for payment_id in normalize_date_column(conn, "invoice_payments", "paid_date")? {
                let invoice_id: Option<i64> = conn
                    .query_row(
                        "SELECT invoice_id FROM invoice_payments WHERE id = ?1",
                        [payment_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                touched.extend(invoice_id);
            }
            re_derive_status(conn, &touched)
        },
    },
    Migration {
        version: 7,
        description: "add archived_at to clients so a finished client can leave the list",
        up: |conn| {
            // v5's probe, for v5's reason: SQLite has no ADD COLUMN IF NOT
            // EXISTS, and a replay must be harmless.
            let has_column: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('clients') WHERE name = 'archived_at'",
                [],
                |r| r.get(0),
            )?;
            if !has_column {
                conn.execute_batch("ALTER TABLE clients ADD COLUMN archived_at TEXT")?;
            }
            // No backfill: every existing client is active, which NULL says.
            Ok(())
        },
    },
    Migration {
        version: 8,
        description: "move client emails into client_contacts, one row per address",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS client_contacts (
                    id INTEGER PRIMARY KEY,
                    client_id INTEGER NOT NULL,
                    name TEXT,
                    email TEXT NOT NULL,
                    title TEXT,
                    is_billing INTEGER NOT NULL DEFAULT 0,
                    position INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT DEFAULT (datetime('now')),
                    FOREIGN KEY (client_id) REFERENCES clients(id) ON DELETE CASCADE
                );
                 -- At most one billing contact per client, enforced by the
                 -- database rather than by remembering to check.
                 CREATE UNIQUE INDEX IF NOT EXISTS idx_client_contacts_billing
                     ON client_contacts(client_id) WHERE is_billing = 1;
                 -- One address per client, case-insensitively: a cc that is
                 -- also the To is a duplicate delivery, not a second recipient.
                 CREATE UNIQUE INDEX IF NOT EXISTS idx_client_contacts_email
                     ON client_contacts(client_id, lower(email));",
            )?;

            // v5's probe again, and here it also makes the backfill replayable:
            // once the column is gone there is nothing left to read.
            let has_email: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('clients') WHERE name = 'email'",
                [],
                |r| r.get(0),
            )?;
            if has_email {
                conn.execute_batch(
                    "INSERT INTO client_contacts (client_id, email, is_billing, position)
                     SELECT id, TRIM(email), 1, 0
                       FROM clients
                      WHERE email IS NOT NULL AND TRIM(email) <> '';
                     ALTER TABLE clients DROP COLUMN email;",
                )?;
            }
            Ok(())
        },
    },
    Migration {
        version: 9,
        description: "seed payment_instructions from the paragraph the stock page used to print",
        up: |conn| seed_payment_instructions(conn, contact_address()),
    },
    Migration {
        version: 10,
        description: "classify accounts and categories as asset/liability/equity/revenue/expense",
        up: classify_accounts_and_categories,
    },
    Migration {
        version: 11,
        description: "record what an import dropped: imports.malformed_count and import_rejects",
        up: |conn| {
            // v5's probe, for v5's reason: SQLite has no ADD COLUMN IF NOT
            // EXISTS, and a replay must be harmless.
            let has_column: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('imports') WHERE name = 'malformed_count'",
                [],
                |r| r.get(0),
            )?;
            if !has_column {
                // NOT NULL DEFAULT 0 fills every existing row: an import from
                // before the count existed dropped nothing anyone recorded.
                conn.execute_batch(
                    "ALTER TABLE imports ADD COLUMN malformed_count INTEGER NOT NULL DEFAULT 0",
                )?;
            }
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS import_rejects (
                    id INTEGER PRIMARY KEY,
                    import_id INTEGER NOT NULL,
                    row_number INTEGER NOT NULL,
                    content TEXT NOT NULL,
                    reason TEXT NOT NULL,
                    FOREIGN KEY (import_id) REFERENCES imports(id) ON DELETE CASCADE
                 );
                 CREATE INDEX IF NOT EXISTS idx_import_rejects_import
                     ON import_rejects(import_id);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 12,
        description: "add recurring invoice schedules, their items and their run history",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS invoice_schedules (
                    id INTEGER PRIMARY KEY,
                    client_id INTEGER NOT NULL,
                    cadence TEXT NOT NULL CHECK (cadence IN ('monthly','quarterly','yearly')),
                    anchor_day INTEGER NOT NULL CHECK (anchor_day BETWEEN 1 AND 31),
                    next_period TEXT NOT NULL,
                    net_days INTEGER,
                    currency TEXT NOT NULL DEFAULT 'USD',
                    notes TEXT,
                    terms TEXT,
                    autosend INTEGER NOT NULL DEFAULT 0,
                    paused INTEGER NOT NULL DEFAULT 0,
                    ended_at TEXT,
                    created_at TEXT DEFAULT (datetime('now')),
                    FOREIGN KEY (client_id) REFERENCES clients(id)
                );
                 CREATE TABLE IF NOT EXISTS invoice_schedule_items (
                    id INTEGER PRIMARY KEY,
                    schedule_id INTEGER NOT NULL,
                    description TEXT NOT NULL,
                    quantity REAL NOT NULL DEFAULT 1,
                    unit_amount REAL NOT NULL DEFAULT 0,
                    position INTEGER NOT NULL DEFAULT 0,
                    FOREIGN KEY (schedule_id) REFERENCES invoice_schedules(id) ON DELETE CASCADE
                );
                 CREATE TABLE IF NOT EXISTS invoice_schedule_runs (
                    id INTEGER PRIMARY KEY,
                    schedule_id INTEGER NOT NULL,
                    period TEXT NOT NULL,
                    invoice_id INTEGER NOT NULL,
                    generated_at TEXT NOT NULL,
                    FOREIGN KEY (schedule_id) REFERENCES invoice_schedules(id),
                    FOREIGN KEY (invoice_id) REFERENCES invoices(id)
                );
                 -- Provenance and idempotency in one row: a rerun for a period
                 -- already generated finds this and writes nothing.
                 CREATE UNIQUE INDEX IF NOT EXISTS idx_invoice_schedule_runs_period
                     ON invoice_schedule_runs(schedule_id, period);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 13,
        description: "record when a schedule was paused, so the pause can be told from arrears",
        up: |conn| {
            // v5's probe, for v5's reason: SQLite has no ADD COLUMN IF NOT
            // EXISTS, and a replay must be harmless.
            let has_column: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('invoice_schedules')
                   WHERE name = 'paused_at'",
                [],
                |r| r.get(0),
            )?;
            if !has_column {
                conn.execute_batch("ALTER TABLE invoice_schedules ADD COLUMN paused_at TEXT")?;
            }
            // Left NULL on a schedule that is already paused. The date it was
            // paused on is not recoverable, and NULL is the conservative
            // reading: a pause of unknown extent forgives nothing, so an
            // upgrade cannot write off a cycle the operator meant to bill.
            Ok(())
        },
    },
    Migration {
        version: 14,
        description: "record the periods a pause forgave, so a resume cannot bill them",
        up: |conn| {
            // A skip row is a run row with no invoice behind it, which is what
            // lets one walk answer both questions: `invoice_schedule_runs`
            // already decides what a run may generate, so a forgiven period
            // becomes unbillable by carrying a row rather than by a second rule
            // kept in step with the first.
            //
            // `invoice_id` is NOT NULL as v12 wrote it and SQLite cannot drop a
            // NOT NULL in place, so the table is rebuilt. It is the child of
            // both its foreign keys and nothing references it, so the rebuild
            // holds with `foreign_keys=ON` — which it is, and which a migration
            // inside a SAVEPOINT could not turn off anyway.
            let already: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('invoice_schedule_runs')
                   WHERE name = 'skipped_reason'",
                [],
                |r| r.get(0),
            )?;
            if already {
                return Ok(());
            }
            conn.execute_batch(
                "CREATE TABLE invoice_schedule_runs_v14 (
                    id INTEGER PRIMARY KEY,
                    schedule_id INTEGER NOT NULL,
                    period TEXT NOT NULL,
                    invoice_id INTEGER,
                    generated_at TEXT NOT NULL,
                    skipped_reason TEXT,
                    -- A row is either an invoice or a skip, never both and
                    -- never neither: the invariant belongs to the database
                    -- rather than to remembering to check it at each writer.
                    CHECK ((invoice_id IS NULL) <> (skipped_reason IS NULL)),
                    FOREIGN KEY (schedule_id) REFERENCES invoice_schedules(id),
                    FOREIGN KEY (invoice_id) REFERENCES invoices(id)
                 );
                 INSERT INTO invoice_schedule_runs_v14
                     (id, schedule_id, period, invoice_id, generated_at, skipped_reason)
                 SELECT id, schedule_id, period, invoice_id, generated_at, NULL
                   FROM invoice_schedule_runs;
                 DROP TABLE invoice_schedule_runs;
                 ALTER TABLE invoice_schedule_runs_v14 RENAME TO invoice_schedule_runs;
                 -- Provenance and idempotency in one row: a rerun for a period
                 -- already generated *or* forgiven finds this and writes nothing.
                 CREATE UNIQUE INDEX idx_invoice_schedule_runs_period
                     ON invoice_schedule_runs(schedule_id, period);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 15,
        description:
            "documents: kinds, documents, versions, recipients, signatures and change requests",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS document_kinds (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
                    active INTEGER NOT NULL DEFAULT 1,
                    position INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE IF NOT EXISTS documents (
                    id INTEGER PRIMARY KEY,
                    client_id INTEGER NOT NULL,
                    kind_id INTEGER NOT NULL,
                    title TEXT NOT NULL,
                    token TEXT NOT NULL UNIQUE,
                    declined_at TEXT,
                    decline_note TEXT,
                    withdrawn_at TEXT,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    FOREIGN KEY (client_id) REFERENCES clients(id),
                    FOREIGN KEY (kind_id) REFERENCES document_kinds(id)
                 );
                 CREATE INDEX IF NOT EXISTS idx_documents_client ON documents(client_id);
                 CREATE TABLE IF NOT EXISTS document_versions (
                    id INTEGER PRIMARY KEY,
                    document_id INTEGER NOT NULL,
                    number INTEGER NOT NULL CHECK (number >= 1),
                    file_path TEXT NOT NULL,
                    checksum TEXT NOT NULL,
                    sent_at TEXT,
                    created_at TEXT NOT NULL,
                    UNIQUE (document_id, number),
                    FOREIGN KEY (document_id) REFERENCES documents(id)
                 );
                 CREATE TABLE IF NOT EXISTS document_recipients (
                    id INTEGER PRIMARY KEY,
                    version_id INTEGER NOT NULL,
                    role TEXT NOT NULL CHECK (role IN ('signer', 'collaborator')),
                    name TEXT NOT NULL,
                    email TEXT NOT NULL,
                    token TEXT NOT NULL UNIQUE,
                    position INTEGER NOT NULL DEFAULT 0,
                    FOREIGN KEY (version_id) REFERENCES document_versions(id)
                 );
                 CREATE TABLE IF NOT EXISTS document_signatures (
                    id INTEGER PRIMARY KEY,
                    version_id INTEGER NOT NULL,
                    recipient_id INTEGER,
                    role TEXT NOT NULL CHECK (role IN ('client', 'countersign')),
                    name TEXT NOT NULL,
                    email TEXT,
                    method TEXT NOT NULL CHECK (method IN ('online', 'manual')),
                    signed_at TEXT NOT NULL,
                    typed_name TEXT,
                    ip TEXT,
                    user_agent TEXT,
                    checksum TEXT NOT NULL,
                    CHECK ((method = 'online') = (recipient_id IS NOT NULL)),
                    FOREIGN KEY (version_id) REFERENCES document_versions(id),
                    FOREIGN KEY (recipient_id) REFERENCES document_recipients(id)
                 );
                 CREATE UNIQUE INDEX IF NOT EXISTS idx_document_signatures_online
                     ON document_signatures(version_id, recipient_id)
                     WHERE recipient_id IS NOT NULL;
                 CREATE TABLE IF NOT EXISTS document_change_requests (
                    id INTEGER PRIMARY KEY,
                    version_id INTEGER NOT NULL,
                    recipient_id INTEGER,
                    name TEXT NOT NULL,
                    email TEXT,
                    method TEXT NOT NULL CHECK (method IN ('online', 'manual')),
                    requested_at TEXT NOT NULL,
                    note TEXT NOT NULL,
                    ip TEXT,
                    user_agent TEXT,
                    checksum TEXT NOT NULL,
                    CHECK ((method = 'online') = (recipient_id IS NOT NULL)),
                    FOREIGN KEY (version_id) REFERENCES document_versions(id),
                    FOREIGN KEY (recipient_id) REFERENCES document_recipients(id)
                 );
                 CREATE UNIQUE INDEX IF NOT EXISTS idx_document_change_requests_online
                     ON document_change_requests(version_id, recipient_id)
                     WHERE recipient_id IS NOT NULL;",
            )?;
            // Seeded once per database, never again: a replay must not bring back a
            // kind the operator renamed or removed.
            if crate::db::get_metadata(conn, "document_kinds_seeded").is_none() {
                conn.execute_batch(
                    "INSERT OR IGNORE INTO document_kinds (name, position) VALUES
                         ('Proposal', 0), ('Estimate', 1), ('Agreement', 2);",
                )?;
                set_metadata(conn, "document_kinds_seeded", "1")?;
            }
            Ok(())
        },
    },
    Migration {
        version: 16,
        description: "documents: one signer per version",
        up: |conn| {
            if let Some(notice) = demote_extra_signers(conn)? {
                eprintln!("{notice}");
            }
            conn.execute_batch(
                "CREATE UNIQUE INDEX IF NOT EXISTS idx_document_recipients_one_signer
                     ON document_recipients(version_id) WHERE role = 'signer';",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 17,
        description: "users and sessions for signing in to a shared server",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS users (
                    id                    INTEGER PRIMARY KEY,
                    uid                   TEXT NOT NULL UNIQUE,
                    email                 TEXT NOT NULL UNIQUE COLLATE NOCASE,
                    display_name          TEXT NOT NULL,
                    password_hash         TEXT NOT NULL,
                    role                  TEXT NOT NULL
                                          CHECK (role IN ('admin', 'bookkeeper', 'read_only')),
                    totp_secret           BLOB,
                    totp_last_step        INTEGER,
                    must_change_password  INTEGER NOT NULL DEFAULT 0,
                    password_changed_at   TEXT NOT NULL,
                    disabled_at           TEXT,
                    created_at            TEXT NOT NULL,
                    updated_at            TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS sessions (
                    id            INTEGER PRIMARY KEY,
                    token_hash    BLOB NOT NULL UNIQUE,
                    user_id       INTEGER NOT NULL REFERENCES users(id),
                    kind          TEXT NOT NULL CHECK (kind IN ('cookie', 'bearer')),
                    created_at    TEXT NOT NULL,
                    last_seen_at  TEXT NOT NULL,
                    expires_at    TEXT NOT NULL,
                    user_agent    TEXT,
                    ip            TEXT
                 );
                 CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
                 CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions(expires_at);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 18,
        description: "transactions.external_id: a source's own id for exact duplicate detection",
        up: |conn| {
            // v5's probe, for v5's reason: SQLite has no ADD COLUMN IF NOT
            // EXISTS, and a replay must be harmless.
            let has_column: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('transactions') WHERE name = 'external_id'",
                [],
                |r| r.get(0),
            )?;
            if !has_column {
                conn.execute_batch("ALTER TABLE transactions ADD COLUMN external_id TEXT")?;
            }
            conn.execute_batch(
                "CREATE UNIQUE INDEX IF NOT EXISTS idx_transactions_external_id
                    ON transactions(account_id, external_id) WHERE external_id IS NOT NULL;",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 19,
        description: "SimpleFIN: linked accounts and the balances a bank reports",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS simplefin_accounts (
                     id INTEGER PRIMARY KEY,
                     sfin_key TEXT NOT NULL UNIQUE,
                     org_name TEXT NOT NULL,
                     name TEXT NOT NULL,
                     currency TEXT NOT NULL DEFAULT '',
                     account_id INTEGER UNIQUE REFERENCES accounts(id) ON DELETE SET NULL,
                     last_synced TEXT
                 );

                 CREATE TABLE IF NOT EXISTS account_balances (
                     id INTEGER PRIMARY KEY,
                     account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                     balance REAL NOT NULL,
                     as_of TEXT NOT NULL,
                     source TEXT NOT NULL,
                     recorded_at TEXT NOT NULL DEFAULT (datetime('now')),
                     UNIQUE (account_id, source, as_of)
                 );",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 20,
        description: "SimpleFIN: several feeds per account, one of them supplying the balance",
        up: |conn| {
            // SQLite cannot drop a UNIQUE constraint in place, so the table is
            // rebuilt. It is a child of `accounts` and nothing references it,
            // so the rebuild holds with `foreign_keys=ON`. Every existing
            // mapping was its account's only feed, so each keeps supplying the
            // balance.
            let already: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('simplefin_accounts')
                   WHERE name = 'supplies_balance'",
                [],
                |r| r.get(0),
            )?;
            if !already {
                conn.execute_batch(
                    "CREATE TABLE simplefin_accounts_v20 (
                         id INTEGER PRIMARY KEY,
                         sfin_key TEXT NOT NULL UNIQUE,
                         org_name TEXT NOT NULL,
                         name TEXT NOT NULL,
                         currency TEXT NOT NULL DEFAULT '',
                         account_id INTEGER REFERENCES accounts(id) ON DELETE SET NULL,
                         supplies_balance INTEGER NOT NULL DEFAULT 1,
                         last_synced TEXT
                     );
                     INSERT INTO simplefin_accounts_v20
                         (id, sfin_key, org_name, name, currency, account_id, supplies_balance, last_synced)
                     SELECT id, sfin_key, org_name, name, currency, account_id, 1, last_synced
                       FROM simplefin_accounts;
                     DROP TABLE simplefin_accounts;
                     ALTER TABLE simplefin_accounts_v20 RENAME TO simplefin_accounts;",
                )?;
            }
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_simplefin_accounts_account
                     ON simplefin_accounts(account_id);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 21,
        description: "documents: an optional title beside a signature's name",
        up: |conn| add_column_if_missing(conn, "document_signatures", "title", "TEXT"),
    },
    Migration {
        version: 22,
        description: "documents: the client name a version was sent on behalf of",
        up: |conn| {
            add_column_if_missing(conn, "document_versions", "client_name", "TEXT")?;
            // A sent version without a name takes its client's current one;
            // a named one is left alone, so a replay changes nothing.
            conn.execute_batch(
                "UPDATE document_versions
                    SET client_name = (SELECT c.name FROM documents d
                                         JOIN clients c ON c.id = d.client_id
                                        WHERE d.id = document_versions.document_id)
                  WHERE sent_at IS NOT NULL AND client_name IS NULL;",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 23,
        description: "documents: the checksums of an executed version's executed copies",
        up: |conn| {
            add_column_if_missing(conn, "document_versions", "executed_checksum", "TEXT")?;
            add_column_if_missing(
                conn,
                "document_versions",
                "executed_public_checksum",
                "TEXT",
            )
        },
    },
    Migration {
        version: 24,
        description: "invoices: the email greeting sent with the most recent send",
        up: |conn| add_column_if_missing(conn, "invoices", "email_greeting", "TEXT"),
    },
    Migration {
        version: 25,
        description: "documents: the email greeting a version was sent with",
        up: |conn| add_column_if_missing(conn, "document_versions", "email_greeting", "TEXT"),
    },
    Migration {
        version: 26,
        description: "operator notices: the queue of acceptance and payment emails",
        // Created empty: a row is queued only by the write that records the
        // event, so nothing recorded before this version is ever announced.
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS operator_notices (
                     id INTEGER PRIMARY KEY,
                     kind TEXT NOT NULL CHECK (kind IN ('document_accepted', 'invoice_payment')),
                     source_id INTEGER NOT NULL,
                     created_at TEXT NOT NULL DEFAULT (datetime('now')),
                     claimed_at TEXT,
                     outcome TEXT CHECK (outcome IN ('sent', 'skipped')),
                     decided_at TEXT,
                     attempts INTEGER NOT NULL DEFAULT 0,
                     last_error TEXT,
                     UNIQUE (kind, source_id)
                 );
                 CREATE INDEX IF NOT EXISTS idx_operator_notices_pending
                     ON operator_notices(outcome) WHERE outcome IS NULL;",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 27,
        description: "invoices: payment reminders — discharged offsets and the per-invoice switch",
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS invoice_reminders (
                     id          INTEGER PRIMARY KEY,
                     invoice_id  INTEGER NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
                     offset_days INTEGER NOT NULL,
                     decided_on  TEXT    NOT NULL,
                     outcome     TEXT    NOT NULL
                                 CHECK (outcome IN ('sending', 'sent', 'superseded')),
                     claimed_at  TEXT,
                     UNIQUE (invoice_id, offset_days)
                 );",
            )?;
            add_column_if_missing(
                conn,
                "invoices",
                "reminders_enabled",
                "INTEGER NOT NULL DEFAULT 1",
            )
        },
    },
    Migration {
        version: 28,
        description: "documents: the people a sent version copies, each with a read-only link",
        // Its own table rather than a role in `document_recipients`: every
        // row there is someone who may respond, and the manifest and sync
        // read it whole.
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS document_cc_recipients (
                     id INTEGER PRIMARY KEY,
                     version_id INTEGER NOT NULL REFERENCES document_versions(id),
                     name TEXT NOT NULL,
                     email TEXT NOT NULL,
                     token TEXT NOT NULL UNIQUE,
                     position INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE INDEX IF NOT EXISTS idx_document_cc_recipients_version
                     ON document_cc_recipients(version_id);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 29,
        description:
            "documents: each reminder emailed to a signer or collaborator of a sent version",
        // The name and address are kept as they were emailed, so the history
        // reads the same whatever later happens to the recipient rows.
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS document_reminders (
                     id INTEGER PRIMARY KEY,
                     version_id INTEGER NOT NULL REFERENCES document_versions(id),
                     role TEXT NOT NULL CHECK (role IN ('signer', 'collaborator')),
                     name TEXT NOT NULL,
                     email TEXT NOT NULL,
                     sent_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_document_reminders_version
                     ON document_reminders(version_id);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 30,
        description: "documents: a reminder may also go to someone copied",
        up: |conn| {
            // SQLite cannot change a CHECK in place, so the table is rebuilt.
            // Nothing references it, so the rebuild holds with
            // `foreign_keys=ON`; every existing row keeps its id and values.
            let table_sql: String = conn.query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'document_reminders'",
                [],
                |r| r.get(0),
            )?;
            if !table_sql.contains("'cc'") {
                conn.execute_batch(
                    "CREATE TABLE document_reminders_v30 (
                         id INTEGER PRIMARY KEY,
                         version_id INTEGER NOT NULL REFERENCES document_versions(id),
                         role TEXT NOT NULL CHECK (role IN ('signer', 'collaborator', 'cc')),
                         name TEXT NOT NULL,
                         email TEXT NOT NULL,
                         sent_at TEXT NOT NULL
                     );
                     INSERT INTO document_reminders_v30 (id, version_id, role, name, email, sent_at)
                     SELECT id, version_id, role, name, email, sent_at FROM document_reminders;
                     DROP TABLE document_reminders;
                     ALTER TABLE document_reminders_v30 RENAME TO document_reminders;",
                )?;
            }
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_document_reminders_version
                     ON document_reminders(version_id);",
            )?;
            Ok(())
        },
    },
    Migration {
        version: 31,
        description: "invoicing: who the last send of each invoice was emailed to",
        // Kept as they were emailed, so a void writes to the people who were
        // sent the invoice whatever later happens to the client's contacts.
        up: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS invoice_send_recipients (
                     id INTEGER PRIMARY KEY,
                     invoice_id INTEGER NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
                     role TEXT NOT NULL CHECK (role IN ('to', 'cc')),
                     name TEXT,
                     email TEXT NOT NULL,
                     position INTEGER NOT NULL,
                     sent_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_invoice_send_recipients_invoice
                     ON invoice_send_recipients(invoice_id);",
            )?;
            Ok(())
        },
    },
];

pub const LATEST_VERSION: u32 = MIGRATIONS[MIGRATIONS.len() - 1].version;

/// `ALTER TABLE … ADD COLUMN` once: SQLite has no `ADD COLUMN IF NOT EXISTS`,
/// so the probe is what makes a replayed migration a no-op.
fn add_column_if_missing(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    let present: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM pragma_table_info(?1) WHERE name = ?2",
        [table, column],
        |r| r.get(0),
    )?;
    if !present {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

/// A version holding more than one signer keeps the first in the frozen order
/// and records the rest as collaborators, so v16's index can be built. The
/// sentence saying how many changed, for the operator, or `None` when none did.
fn demote_extra_signers(conn: &Connection) -> Result<Option<String>> {
    let demoted = conn.execute(
        "UPDATE document_recipients SET role = 'collaborator'
          WHERE role = 'signer'
            AND id <> (SELECT s.id FROM document_recipients s
                        WHERE s.version_id = document_recipients.version_id
                          AND s.role = 'signer'
                        ORDER BY s.position, s.id LIMIT 1)",
        [],
    )?;
    Ok((demoted > 0).then(|| format!("v16: {demoted} extra signer(s) recorded as collaborators")))
}

/// The sentence the stock invoice page hardcoded before payment instructions
/// became the operator's own text, with the address `{{CONTACT}}` used to
/// interpolate written in.
///
/// The invoice number is gone from it: the old paragraph said "reference invoice
/// #1248" per document, and a setting is one value for every invoice. "the
/// invoice number" says the same thing to a person reading a bill.
fn legacy_payment_instructions(contact: &str) -> String {
    format!(
        "Direct deposit: to pay by bank transfer, reference the invoice number. \
         Contact {contact} for account details."
    )
}

/// The address the old page printed, from wherever this installation keeps it.
fn contact_address() -> Option<String> {
    let cfg = crate::settings::invoicing_config();
    cfg.contact_email
        .or(cfg.from_email)
        .map(|address| address.trim().to_string())
        .filter(|address| !address.is_empty())
}

/// Give an installation that has been invoicing the payment instructions its
/// documents used to carry.
///
/// Deleting the hardcoded paragraph from the stock page is a silent regression
/// for everyone who was relying on it: nothing seeds the new key, so both
/// documents would simply stop saying how to pay. This puts the old sentence
/// where the operator can now edit or delete it.
///
/// Three conditions, all of them about not inventing anything:
///
/// - **The key is unset.** A value already there is the operator's, including a
///   deliberately empty one, and a migration never overwrites one of those. This
///   is also what makes a replay a no-op.
/// - **There is a contact address.** The old sentence's only variable part was
///   `{{CONTACT}}`; with nothing to put there it printed a broken line, and
///   seeding that would be worse than seeding nothing.
/// - **This database has invoiced.** A brand-new database runs every migration
///   too, and a fresh install never printed the old paragraph — so it starts
///   with no payment instructions, which is the whole point of making them
///   configurable.
fn seed_payment_instructions(conn: &Connection, contact: Option<String>) -> Result<()> {
    if crate::db::get_metadata(conn, "payment_instructions").is_some() {
        return Ok(());
    }
    let Some(contact) = contact else {
        return Ok(());
    };
    let has_invoiced: bool =
        conn.query_row("SELECT COUNT(*) > 0 FROM invoices", [], |r| r.get(0))?;
    if !has_invoiced {
        return Ok(());
    }
    set_metadata(
        conn,
        "payment_instructions",
        &legacy_payment_instructions(&contact),
    )
}

/// The `CHECK` every class column carries, written once so the two tables and
/// the fresh-install schema cannot drift apart.
const CLASS_CHECK: &str = "CHECK (class IN ('asset', 'liability', 'equity', 'revenue', 'expense'))";

/// Add the column when it is not already there. SQLite has no
/// `ADD COLUMN IF NOT EXISTS`, and a fresh database created from `SCHEMA` runs
/// every migration too, so the probe is what makes the two paths agree.
fn add_class_column(conn: &Connection, table: &str, default: AccountClass) -> Result<()> {
    let has_column: bool = conn.query_row(
        &format!("SELECT COUNT(*) > 0 FROM pragma_table_info('{table}') WHERE name = 'class'"),
        [],
        |r| r.get(0),
    )?;
    if !has_column {
        conn.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN class TEXT NOT NULL DEFAULT '{}' {CLASS_CHECK}",
            default.as_str()
        ))?;
    }
    Ok(())
}

/// Give every existing account and category its accounting class.
///
/// The order is what makes it correct. The general rule runs first and lands
/// `Owner Draw / Distribution` on `expense` along with every other
/// `category_type = 'expense'` row; the by-name rule then moves it to `equity`.
/// Reversing the two would classify distributions as deductions, which is the
/// defect this migration exists to end. `Owner Contribution` is named there too
/// because a fresh install seeds it and then runs every migration, and the
/// general `income` rule would otherwise take its `equity` back off it.
///
/// `Owner Contribution` is seeded only where the business chart is, and only
/// when it is absent, so a replay and an installation that already added one
/// by hand both come out with exactly one.
fn classify_accounts_and_categories(conn: &Connection) -> Result<()> {
    add_class_column(conn, "accounts", AccountClass::Asset)?;
    add_class_column(conn, "categories", AccountClass::Expense)?;

    conn.execute_batch(
        "UPDATE accounts SET class = 'asset'
             WHERE account_type NOT IN ('credit_card', 'line_of_credit');
         UPDATE accounts SET class = 'liability'
             WHERE account_type IN ('credit_card', 'line_of_credit');
         UPDATE categories SET class = 'revenue' WHERE category_type = 'income';
         UPDATE categories SET class = 'expense' WHERE category_type = 'expense';
         UPDATE categories SET class = 'equity'
             WHERE name IN ('Owner Draw / Distribution', 'Owner Contribution');",
    )?;

    if crate::db::get_profile(conn) == Profile::Business {
        conn.execute(
            "INSERT INTO categories (name, category_type, tax_line, description, class)
             SELECT ?1, 'income', 'Not taxable',
                    'Money the owner puts into the business', 'equity'
             WHERE NOT EXISTS (SELECT 1 FROM categories WHERE name = ?1)",
            [crate::db::OWNER_CONTRIBUTION],
        )?;
    }
    Ok(())
}

/// Rewrite every value a date column holds that `validate_date` accepts to its
/// zero-padded form, answering the ids of the rows that moved.
///
/// `table` and `column` are compile-time literals from v6's own list, never user
/// input, so the `format!` is not an injection seam.
fn normalize_date_column(conn: &Connection, table: &str, column: &str) -> Result<Vec<i64>> {
    let mut select = conn.prepare(&format!(
        "SELECT id, {column} FROM {table} WHERE {column} IS NOT NULL"
    ))?;
    let rows = select
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(select);

    let mut update = conn.prepare(&format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"))?;
    let mut changed = Vec::new();
    for (id, value) in rows {
        let Ok(padded) = validate_date(&value, column) else {
            continue;
        };
        if padded != value {
            update.execute(rusqlite::params![padded, id])?;
            changed.push(id);
        }
    }
    Ok(changed)
}

/// Re-derive the status of every invoice whose stored dates moved.
///
/// Padding a due date changes what `is_overdue`'s string comparison answers, so
/// a status derived from the unpadded value no longer follows from the row it
/// sits in. Void invoices are skipped: their status comes from `voided_at`, and
/// nothing about a date rewrite may take an invoice out of that terminal state.
/// The wall clock is the reference day: migrations run inside a command, which is
/// the same context every other `refresh_status` caller derives from.
fn re_derive_status(conn: &Connection, invoice_ids: &BTreeSet<i64>) -> Result<()> {
    let mut live = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT voided_at IS NULL FROM invoices WHERE id = ?1")?;
        for id in invoice_ids {
            if stmt.query_row([id], |r| r.get::<_, bool>(0)).optional()? == Some(true) {
                live.push(*id);
            }
        }
    }
    let today = crate::clock::today();
    for id in live {
        refresh_status(conn, id, &today)?;
    }
    Ok(())
}

/// Returns the current schema version, or 0 if no version has been set.
/// Propagates actual DB errors instead of silently defaulting to 0.
pub fn get_schema_version(conn: &Connection) -> Result<u32> {
    match conn.query_row(
        "SELECT value FROM metadata WHERE key = 'schema_version'",
        [],
        |row| row.get::<_, String>(0),
    ) {
        Ok(v) => v
            .parse::<u32>()
            .map_err(|_| crate::error::NigelError::Other(format!("invalid schema_version: {v}"))),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(0),
        Err(e) => Err(e.into()),
    }
}

pub fn run_migrations(conn: &Connection) -> Result<()> {
    apply_migrations(conn, MIGRATIONS)
}

fn apply_migrations(conn: &Connection, migrations: &[Migration]) -> Result<()> {
    let current = get_schema_version(conn)?;
    for migration in migrations {
        if migration.version > current {
            eprintln!(
                "Applying migration v{}: {}",
                migration.version, migration.description
            );
            let sp_name = format!("migration_v{}", migration.version);
            conn.execute_batch(&format!("SAVEPOINT {sp_name}"))?;
            match (|| -> Result<()> {
                (migration.up)(conn)?;
                set_metadata(conn, "schema_version", &migration.version.to_string())?;
                Ok(())
            })() {
                Ok(()) => conn.execute_batch(&format!("RELEASE {sp_name}"))?,
                Err(e) => {
                    conn.execute_batch(&format!("ROLLBACK TO {sp_name}; RELEASE {sp_name}"))?;
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{get_connection, init_db};

    fn test_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("test.db")).unwrap();
        init_db(&conn).unwrap();
        (dir, conn)
    }

    #[test]
    fn test_fresh_install_at_latest_version() {
        let (_dir, conn) = test_db();
        let version = get_schema_version(&conn).unwrap();
        assert_eq!(version, LATEST_VERSION);
    }

    #[test]
    fn migration_versions_are_contiguous_from_one() {
        // `apply_migrations` runs what is numbered above the database's stamp, so
        // a duplicate number is skipped and a gap swallows whatever later fills
        // it — both silently, and both are what two branches numbering their
        // migrations in parallel produce. Contiguity is the invariant that turns
        // either into a failing test instead of a database missing a migration.
        for (index, migration) in MIGRATIONS.iter().enumerate() {
            let expected = index as u32 + 1;
            assert_eq!(
                migration.version, expected,
                "migration {:?} is v{} at index {index}, where v{expected} belongs",
                migration.description, migration.version
            );
        }
    }

    #[test]
    fn test_v0_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("test.db")).unwrap();
        // Create schema without running migrations (simulates 0.1.x)
        conn.execute_batch(crate::db::SCHEMA).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), 0);

        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn test_idempotent_rerun() {
        let (_dir, conn) = test_db();
        let v1 = get_schema_version(&conn).unwrap();
        run_migrations(&conn).unwrap();
        let v2 = get_schema_version(&conn).unwrap();
        assert_eq!(v1, v2);
    }

    #[test]
    fn test_csv_profiles_table_exists_after_migration() {
        let (_dir, conn) = test_db();
        let exists: bool = conn
            .query_row(
                "SELECT count(*) > 0 FROM sqlite_master WHERE type='table' AND name='csv_profiles'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists, "csv_profiles table should exist after init_db");
    }

    #[test]
    fn test_failed_migration_rolls_back() {
        let (_dir, conn) = test_db();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);

        let bad_migrations = &[Migration {
            version: LATEST_VERSION + 1,
            description: "failing migration",
            up: |conn| {
                conn.execute_batch("CREATE TABLE _test_rollback (id INTEGER)")?;
                Err(crate::error::NigelError::Other(
                    "intentional failure".into(),
                ))
            },
        }];

        let result = apply_migrations(&conn, bad_migrations);
        assert!(result.is_err());
        // Version unchanged
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        // Table creation rolled back
        let table_exists: bool = conn
            .query_row(
                "SELECT count(*) > 0 FROM sqlite_master WHERE type='table' AND name='_test_rollback'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!table_exists);
    }

    #[test]
    fn v6_pads_stored_invoice_dates_and_leaves_unparseable_ones_alone() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (id, name) VALUES (1, 'Acme');
             INSERT INTO invoices (id, number, client_id, issue_date, due_date, published_at,
                                   voided_at, status, currency, total, token)
                 VALUES (1, 1248, 1, '2026-8-7', '2026-9-1', '2026-8-8', NULL, 'sent', 'USD', 100, 't1'),
                        (2, 1249, 1, '2026-08-07', NULL, NULL, '2026-8-9', 'void', 'USD', 100, 't2'),
                        (3, 1250, 1, 'March',     NULL, NULL, NULL,       'draft','USD', 100, 't3');
             INSERT INTO invoice_payments (invoice_id, amount, paid_date, method)
                 VALUES (1, 50, '2026-8-10', 'ach');
             UPDATE metadata SET value = '5' WHERE key = 'schema_version';",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let date = |sql: &str| {
            conn.query_row(sql, [], |r| r.get::<_, Option<String>>(0))
                .unwrap()
        };
        assert_eq!(
            date("SELECT issue_date   FROM invoices WHERE id = 1").as_deref(),
            Some("2026-08-07")
        );
        assert_eq!(
            date("SELECT due_date     FROM invoices WHERE id = 1").as_deref(),
            Some("2026-09-01")
        );
        assert_eq!(
            date("SELECT published_at FROM invoices WHERE id = 1").as_deref(),
            Some("2026-08-08")
        );
        assert_eq!(
            date("SELECT voided_at    FROM invoices WHERE id = 2").as_deref(),
            Some("2026-08-09")
        );
        assert_eq!(
            date("SELECT paid_date    FROM invoice_payments WHERE invoice_id = 1").as_deref(),
            Some("2026-08-10")
        );
        assert_eq!(
            date("SELECT issue_date FROM invoices WHERE id = 3").as_deref(),
            Some("March"),
            "a migration that rewrites what it cannot parse is guessing"
        );
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn clients_gain_an_archived_at_column() {
        let (_dir, conn) = test_db();
        run_migrations(&conn).unwrap();
        let has: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('clients') WHERE name = 'archived_at'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(has);
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn v6_is_idempotent_on_already_padded_dates() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (id, name) VALUES (1, 'Acme');
             INSERT INTO invoices (id, number, client_id, issue_date, status, currency, total, token)
                 VALUES (1, 1248, 1, '2026-08-07', 'draft', 'USD', 100, 't1');
             UPDATE metadata SET value = '5' WHERE key = 'schema_version';",
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        let issue: String = conn
            .query_row("SELECT issue_date FROM invoices WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(issue, "2026-08-07");
    }

    /// Padding a due date changes what `is_overdue`'s string comparison answers, so
    /// a status derived from the unpadded value is stale the moment v6 runs. v6
    /// re-derives it rather than leaving the row disagreeing with its own dates.
    #[test]
    fn v6_re_derives_a_status_the_unpadded_due_date_had_wrong() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (id, name) VALUES (1, 'Acme');
             INSERT INTO invoices (id, number, client_id, issue_date, due_date, published_at,
                                   status, currency, total, token)
                 VALUES (1, 1248, 1, '2020-01-05', '2020-1-5', '2020-01-05', 'sent', 'USD', 100, 't1');
             UPDATE metadata SET value = '5' WHERE key = 'schema_version';",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let row = |col: &str| -> String {
            conn.query_row(
                &format!("SELECT {col} FROM invoices WHERE id = 1"),
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(row("due_date"), "2020-01-05");
        assert_eq!(row("status"), "overdue");
    }

    /// A void invoice's status is derived from `voided_at`, not from its dates, and
    /// v6 must not walk it back to something else.
    #[test]
    fn v6_leaves_a_void_invoice_void() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (id, name) VALUES (1, 'Acme');
             INSERT INTO invoices (id, number, client_id, issue_date, due_date, published_at,
                                   voided_at, status, currency, total, token)
                 VALUES (1, 1248, 1, '2020-01-05', '2020-1-5', '2020-01-05', '2020-2-1',
                         'void', 'USD', 100, 't1');
             UPDATE metadata SET value = '5' WHERE key = 'schema_version';",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let status: String = conn
            .query_row("SELECT status FROM invoices WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "void");
    }

    /// A payment date that moves does not change what the invoice is owed, but the
    /// row still gets re-derived, so a status stale for any reason settles.
    #[test]
    fn v6_re_derives_from_a_changed_payment_date_too() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (id, name) VALUES (1, 'Acme');
             INSERT INTO invoices (id, number, client_id, issue_date, published_at,
                                   status, currency, total, token)
                 VALUES (1, 1248, 1, '2020-01-05', '2020-01-05', 'sent', 'USD', 100, 't1');
             INSERT INTO invoice_payments (invoice_id, amount, paid_date, method)
                 VALUES (1, 100, '2020-1-9', 'ach');
             UPDATE metadata SET value = '5' WHERE key = 'schema_version';",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let paid: String = conn
            .query_row("SELECT paid_date FROM invoice_payments", [], |r| r.get(0))
            .unwrap();
        assert_eq!(paid, "2020-01-09");
        let status: String = conn
            .query_row("SELECT status FROM invoices WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "paid");
    }

    #[test]
    fn every_existing_client_starts_active() {
        let (_dir, conn) = test_db();
        // Rewind to the schema as it stood before the archive column, so the
        // migration runs against a database that really predates it.
        conn.execute_batch(
            "ALTER TABLE clients DROP COLUMN archived_at;
             UPDATE metadata SET value = '6' WHERE key = 'schema_version';",
        )
        .unwrap();
        conn.execute("INSERT INTO clients (name) VALUES ('Acme Co')", [])
            .unwrap();

        run_migrations(&conn).unwrap();

        let archived: Option<String> = conn
            .query_row("SELECT archived_at FROM clients", [], |r| r.get(0))
            .unwrap();
        assert_eq!(archived, None);
    }

    /// `DROP COLUMN` needs SQLite 3.35+, and the migration must not be where we
    /// find out otherwise.
    #[test]
    fn the_bundled_sqlite_supports_drop_column() {
        let (_dir, conn) = test_db();
        let v: String = conn
            .query_row("SELECT sqlite_version()", [], |r| r.get(0))
            .unwrap();
        let parts: Vec<u32> = v.split('.').filter_map(|p| p.parse().ok()).collect();
        assert!(
            parts[0] > 3 || (parts[0] == 3 && parts[1] >= 35),
            "sqlite {v} cannot DROP COLUMN"
        );
    }

    /// A database as it stood before contacts: `clients.email` back, the
    /// contacts table gone, the version rewound.
    fn rewind_to_pre_contacts(conn: &Connection) {
        conn.execute_batch(
            "DROP TABLE IF EXISTS client_contacts;
             ALTER TABLE clients ADD COLUMN email TEXT;
             UPDATE metadata SET value = '7' WHERE key = 'schema_version';",
        )
        .unwrap();
    }

    #[test]
    fn a_single_email_becomes_one_billing_contact() {
        let (_dir, conn) = test_db();
        rewind_to_pre_contacts(&conn);
        conn.execute_batch(
            "INSERT INTO clients (name, email) VALUES ('Acme Co', '  ap@acme.test  ');
             INSERT INTO clients (name, email) VALUES ('Globex', NULL);",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let (email, billing, position): (String, i64, i64) = conn
            .query_row(
                "SELECT email, is_billing, position FROM client_contacts
                  WHERE client_id = (SELECT id FROM clients WHERE name = 'Acme Co')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            email, "ap@acme.test",
            "the address is trimmed, not re-entered"
        );
        assert_eq!(billing, 1);
        assert_eq!(position, 0);

        let globex: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM client_contacts
                  WHERE client_id = (SELECT id FROM clients WHERE name = 'Globex')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(globex, 0);
    }

    #[test]
    fn a_blank_email_does_not_become_a_contact() {
        let (_dir, conn) = test_db();
        rewind_to_pre_contacts(&conn);
        conn.execute(
            "INSERT INTO clients (name, email) VALUES ('Blank', '   ')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM client_contacts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "a whitespace address is not an address");
    }

    #[test]
    fn the_clients_table_no_longer_carries_an_email_column() {
        let (_dir, conn) = test_db();
        let has: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('clients') WHERE name = 'email'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!has, "a second source of truth for the billing address");
    }

    #[test]
    fn two_billing_contacts_for_one_client_are_refused_by_the_index() {
        let (_dir, conn) = test_db();
        conn.execute("INSERT INTO clients (name) VALUES ('Acme Co')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO client_contacts (client_id, email, is_billing) VALUES (1, 'a@x.test', 1)",
            [],
        )
        .unwrap();

        assert!(conn
            .execute(
                "INSERT INTO client_contacts (client_id, email, is_billing) \
                 VALUES (1, 'b@x.test', 1)",
                [],
            )
            .is_err());
    }

    #[test]
    fn the_same_address_twice_for_one_client_is_refused_case_insensitively() {
        let (_dir, conn) = test_db();
        conn.execute("INSERT INTO clients (name) VALUES ('Acme Co')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO client_contacts (client_id, email) VALUES (1, 'ap@acme.test')",
            [],
        )
        .unwrap();

        assert!(conn
            .execute(
                "INSERT INTO client_contacts (client_id, email) VALUES (1, 'AP@acme.test')",
                [],
            )
            .is_err());
    }

    #[test]
    fn deleting_a_client_takes_its_contacts_with_it() {
        let (_dir, conn) = test_db();
        conn.execute("INSERT INTO clients (name) VALUES ('Acme Co')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO client_contacts (client_id, email) VALUES (1, 'ap@acme.test')",
            [],
        )
        .unwrap();

        conn.execute("DELETE FROM clients WHERE id = 1", [])
            .unwrap();

        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM client_contacts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            left, 0,
            "the FK cascade is live — db.rs sets foreign_keys=ON"
        );
    }

    #[test]
    fn the_contacts_migration_is_replayable() {
        let (_dir, conn) = test_db();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn the_archive_migration_is_replayable() {
        let (_dir, conn) = test_db();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn v12_creates_the_three_schedule_tables_and_the_period_uniqueness() {
        let (_dir, conn) = test_db();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);

        for table in [
            "invoice_schedules",
            "invoice_schedule_items",
            "invoice_schedule_runs",
        ] {
            let exists: bool = conn
                .query_row(
                    "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(exists, "{table} is missing");
        }

        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Acme Co');
             INSERT INTO invoice_schedules
                 (client_id, cadence, anchor_day, next_period, currency)
             VALUES (1, 'monthly', 1, '2026-01-01', 'USD');
             INSERT INTO invoices (number, client_id, issue_date, token)
             VALUES (1248, 1, '2026-01-01', 'tok-a');
             INSERT INTO invoice_schedule_runs (schedule_id, period, invoice_id, generated_at)
             VALUES (1, '2026-01-01', 1, '2026-01-01');",
        )
        .unwrap();

        let second = conn.execute(
            "INSERT INTO invoice_schedule_runs (schedule_id, period, invoice_id, generated_at)
             VALUES (1, '2026-01-01', 1, '2026-02-01')",
            [],
        );
        assert!(
            second.is_err(),
            "a second row for the same period must be refused"
        );
    }

    #[test]
    fn v12_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "11").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn v13_adds_paused_at_and_leaves_an_existing_pause_undated() {
        let (_dir, conn) = test_db();
        // A schedule paused before v13 ran: the date it stopped on is gone, and
        // NULL is how the walk is told a pause of unknown extent forgives
        // nothing rather than writing off cycles the operator meant to bill.
        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Cedar Systems');
             INSERT INTO invoice_schedules
                 (client_id, cadence, anchor_day, next_period, currency, paused)
             VALUES (1, 'monthly', 1, '2026-01-01', 'USD', 1);",
        )
        .unwrap();
        conn.execute_batch("UPDATE invoice_schedules SET paused_at = NULL")
            .unwrap();

        set_metadata(&conn, "schema_version", "12").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);

        let paused_at: Option<String> = conn
            .query_row("SELECT paused_at FROM invoice_schedules", [], |r| r.get(0))
            .unwrap();
        assert_eq!(paused_at, None);
    }

    #[test]
    fn v14_keeps_the_runs_it_already_had_and_opens_the_table_to_skips() {
        let (_dir, conn) = test_db();
        // A run row as v12 wrote it: an invoice, and no way to say a period was
        // forgiven rather than billed.
        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Cedar Systems');
             INSERT INTO invoice_schedules
                 (client_id, cadence, anchor_day, next_period, currency)
             VALUES (1, 'monthly', 1, '2026-03-01', 'USD');
             INSERT INTO invoices (number, client_id, issue_date, token)
                 VALUES (1248, 1, '2026-01-01', 'tok-1248');
             INSERT INTO invoice_schedule_runs
                 (schedule_id, period, invoice_id, generated_at)
             VALUES (1, '2026-01-01', 1, '2026-01-01');",
        )
        .unwrap();

        set_metadata(&conn, "schema_version", "13").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);

        let (period, invoice_id, reason): (String, Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT period, invoice_id, skipped_reason FROM invoice_schedule_runs",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (period.as_str(), invoice_id, reason),
            ("2026-01-01", Some(1), None)
        );

        // The rebuilt table takes a skip, and the period is still unique.
        conn.execute_batch(
            "INSERT INTO invoice_schedule_runs
                 (schedule_id, period, invoice_id, generated_at, skipped_reason)
             VALUES (1, '2026-02-01', NULL, '2026-03-01', 'paused 2026-02-01');",
        )
        .unwrap();
        assert!(conn
            .execute_batch(
                "INSERT INTO invoice_schedule_runs
                     (schedule_id, period, invoice_id, generated_at, skipped_reason)
                 VALUES (1, '2026-02-01', NULL, '2026-03-01', 'paused 2026-02-01');",
            )
            .is_err());
    }

    #[test]
    fn v14_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "13").unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn v13_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "12").unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn a_database_from_before_the_column_migrates_to_zero_dropped_rows() {
        let (_dir, conn) = test_db();
        // `imports` as it was before it recorded what it dropped.
        conn.execute_batch(
            "ALTER TABLE imports DROP COLUMN malformed_count;
             DROP TABLE import_rejects;
             INSERT INTO accounts (name, account_type)
                 VALUES ('Cedar Systems Checking', 'checking');
             INSERT INTO imports (filename, account_id, record_count, checksum)
                 VALUES ('march.csv', 1, 12, 'a1b2c3');",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "10").unwrap();

        run_migrations(&conn).unwrap();

        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let malformed: i64 = conn
            .query_row(
                "SELECT malformed_count FROM imports WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            malformed, 0,
            "an old import reads as having dropped nothing"
        );
        let rejects: i64 = conn
            .query_row("SELECT count(*) FROM import_rejects", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rejects, 0);
    }

    #[test]
    fn deleting_an_import_takes_its_rejects_with_it() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO accounts (name, account_type) VALUES ('Cedar Systems Checking', 'checking');
             INSERT INTO imports (filename, account_id, record_count, checksum, malformed_count)
                 VALUES ('march.csv', 1, 4, 'a1b2c3', 2);
             INSERT INTO import_rejects (import_id, row_number, content, reason)
                 VALUES (1, 7, '2026-03-09,GLOBEX HOSTING,-88.00', 'date \"2026-03-09\" is not MM/DD/YYYY'),
                        (1, 9, '2026-03-11,INITECH LICENSE,n/a', 'amount \"n/a\" is not a number');",
        )
        .unwrap();

        conn.execute("DELETE FROM imports WHERE id = 1", [])
            .unwrap();

        let left: i64 = conn
            .query_row("SELECT count(*) FROM import_rejects", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0, "the cascade did not fire");
    }
    /// A pre-v10 database: the current schema with the class columns dropped
    /// back off, which is what an installation upgrading into this migration
    /// actually holds.
    fn db_without_classes() -> (tempfile::TempDir, Connection) {
        let (dir, conn) = test_db();
        conn.execute_batch(
            "ALTER TABLE accounts DROP COLUMN class;
             ALTER TABLE categories DROP COLUMN class;
             DELETE FROM categories WHERE name = 'Owner Contribution';",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "9").unwrap();
        (dir, conn)
    }

    fn class_of(conn: &Connection, table: &str, name: &str) -> String {
        conn.query_row(
            &format!("SELECT class FROM {table} WHERE name = ?1"),
            [name],
            |r| r.get(0),
        )
        .unwrap_or_else(|e| panic!("{table}.{name}: {e}"))
    }

    #[test]
    fn v10_backfills_every_account_and_category_on_the_task_mapping() {
        let (_dir, conn) = db_without_classes();
        conn.execute_batch(
            "INSERT INTO accounts (name, account_type) VALUES ('Harbor Checking', 'checking');
             INSERT INTO accounts (name, account_type) VALUES ('Harbor Card', 'credit_card');
             INSERT INTO accounts (name, account_type) VALUES ('Harbor LOC', 'line_of_credit');
             INSERT INTO accounts (name, account_type) VALUES ('Harbor Payroll', 'payroll');",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        assert_eq!(class_of(&conn, "accounts", "Harbor Checking"), "asset");
        assert_eq!(class_of(&conn, "accounts", "Harbor Payroll"), "asset");
        assert_eq!(class_of(&conn, "accounts", "Harbor Card"), "liability");
        assert_eq!(class_of(&conn, "accounts", "Harbor LOC"), "liability");

        assert_eq!(class_of(&conn, "categories", "Client Services"), "revenue");
        assert_eq!(class_of(&conn, "categories", "Office Expense"), "expense");
        assert_eq!(class_of(&conn, "categories", "Transfer"), "expense");

        let unclassified: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM accounts WHERE class IS NULL) \
                      + (SELECT COUNT(*) FROM categories WHERE class IS NULL)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unclassified, 0, "nothing needs re-categorizing by hand");
    }

    #[test]
    fn v10_lands_distributions_on_equity_after_the_general_rule() {
        let (_dir, conn) = db_without_classes();
        run_migrations(&conn).unwrap();
        // The seeded row is category_type = 'expense', so the general rule
        // reaches it first and the by-name rule has to run after it.
        assert_eq!(
            class_of(&conn, "categories", "Owner Draw / Distribution"),
            "equity"
        );
    }

    #[test]
    fn v10_seeds_owner_contribution_once_on_a_business_database() {
        let (_dir, conn) = db_without_classes();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();

        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM categories WHERE name = 'Owner Contribution'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1, "a replay adds no second copy");
        assert_eq!(
            class_of(&conn, "categories", "Owner Contribution"),
            "equity"
        );
        let ctype: String = conn
            .query_row(
                "SELECT category_type FROM categories WHERE name = 'Owner Contribution'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ctype, "income", "money coming into the business");
    }

    #[test]
    fn v10_seeds_no_owner_contribution_on_a_personal_database() {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("personal.db")).unwrap();
        crate::db::init_db_with_profile(&conn, crate::db::Profile::Personal).unwrap();
        conn.execute_batch(
            "ALTER TABLE accounts DROP COLUMN class;
             ALTER TABLE categories DROP COLUMN class;",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "9").unwrap();

        run_migrations(&conn).unwrap();

        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM categories WHERE name = 'Owner Contribution'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn a_fresh_install_and_a_migrated_one_have_the_same_class_columns() {
        let (_dir, fresh) = test_db();
        let (_dir2, migrated) = db_without_classes();
        run_migrations(&migrated).unwrap();

        for table in ["accounts", "categories"] {
            let column = |conn: &Connection| -> (String, i64, Option<String>) {
                conn.query_row(
                    &format!(
                        "SELECT type, \"notnull\", dflt_value \
                         FROM pragma_table_info('{table}') WHERE name = 'class'"
                    ),
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap_or_else(|e| panic!("{table}: {e}"))
            };
            assert_eq!(column(&fresh), column(&migrated), "{table}.class");
        }
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn kind_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM document_kinds ORDER BY position, id")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap()
    }

    const DOCUMENT_TABLES: [&str; 6] = [
        "document_kinds",
        "documents",
        "document_versions",
        "document_recipients",
        "document_signatures",
        "document_change_requests",
    ];

    #[test]
    fn v15_creates_the_document_tables_and_seeds_three_kinds() {
        let (_dir, conn) = test_db();
        for table in DOCUMENT_TABLES {
            assert!(table_exists(&conn, table), "{table}");
        }
        assert_eq!(kind_names(&conn), ["Proposal", "Estimate", "Agreement"]);
    }

    #[test]
    fn v15_never_reseeds_a_kind_the_operator_renamed_or_removed() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "UPDATE document_kinds SET name = 'Quote' WHERE name = 'Proposal';
             DELETE FROM document_kinds WHERE name = 'Estimate';",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "14").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(kind_names(&conn), ["Quote", "Agreement"]);
    }

    #[test]
    fn v15_migrates_an_existing_v14_database_and_leaves_invoices_alone() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Cedar Systems');
             INSERT INTO invoices (number, client_id, issue_date, token)
                 VALUES (1248, 1, '2026-01-01', 'tok-1248');
             DROP TABLE document_change_requests;
             DROP TABLE document_signatures;
             DROP TABLE document_recipients;
             DROP TABLE document_versions;
             DROP TABLE documents;
             DROP TABLE document_kinds;
             DELETE FROM metadata WHERE key = 'document_kinds_seeded';",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "14").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        for table in DOCUMENT_TABLES {
            assert!(table_exists(&conn, table), "{table}");
        }
        assert_eq!(kind_names(&conn), ["Proposal", "Estimate", "Agreement"]);
        let invoices: i64 = conn
            .query_row("SELECT COUNT(*) FROM invoices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(invoices, 1);
    }

    #[test]
    fn v15_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "14").unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        assert_eq!(kind_names(&conn).len(), 3);
    }

    #[test]
    fn v15_refuses_a_second_online_signature_for_one_recipient_and_version() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Juniper Labs');
             INSERT INTO documents (client_id, kind_id, title, token, created_at, updated_at)
                 VALUES (1, 1, 'Statement of work', 'a', '2026-10-01', '2026-10-01');
             INSERT INTO document_versions (document_id, number, file_path, checksum, sent_at, created_at)
                 VALUES (1, 1, 'documents/1/v1.pdf', 'sha256:00', '2026-10-01', '2026-10-01');
             INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'signer', 'Pat Example', 'pat@juniper.test', 'r', 0);
             INSERT INTO document_signatures
                 (version_id, recipient_id, role, name, method, signed_at, typed_name, checksum)
                 VALUES (1, 1, 'client', 'Pat Example', 'online', '2026-10-02', 'Pat Example', 'sha256:00');",
        )
        .unwrap();
        let again = conn.execute_batch(
            "INSERT INTO document_signatures
                 (version_id, recipient_id, role, name, method, signed_at, typed_name, checksum)
                 VALUES (1, 1, 'client', 'Pat Example', 'online', '2026-10-03', 'Pat Example', 'sha256:00');",
        );
        assert!(again.is_err());
        conn.execute_batch(
            "INSERT INTO document_signatures (version_id, role, name, method, signed_at, checksum)
                 VALUES (1, 'countersign', 'Sam Example', 'manual', '2026-10-04', 'sha256:00');",
        )
        .unwrap();
    }

    const ONE_SENT_VERSION: &str =
        "INSERT INTO clients (name) VALUES ('Juniper Labs');
         INSERT INTO documents (client_id, kind_id, title, token, created_at, updated_at)
             VALUES (1, 1, 'Statement of work', 'a', '2026-10-01', '2026-10-01');
         INSERT INTO document_versions (document_id, number, file_path, checksum, sent_at, created_at)
             VALUES (1, 1, 'documents/1/v1.pdf', 'sha256:00', '2026-10-01', '2026-10-01');";

    #[test]
    fn v16_refuses_a_second_signer_on_one_version() {
        let (_dir, conn) = test_db();
        conn.execute_batch(ONE_SENT_VERSION).unwrap();
        conn.execute_batch(
            "INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'signer', 'Pat Example', 'pat@juniper.test', 'r1', 0);
             INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'collaborator', 'Sam Example', 'sam@juniper.test', 'r2', 1);",
        )
        .unwrap();
        assert!(conn
            .execute_batch(
                "INSERT INTO document_recipients (version_id, role, name, email, token, position)
                     VALUES (1, 'signer', 'Lee Example', 'lee@juniper.test', 'r3', 2);",
            )
            .is_err());
    }

    #[test]
    fn v16_keeps_the_first_signer_of_a_version_that_already_had_two() {
        let (_dir, conn) = test_db();
        conn.execute_batch("DROP INDEX idx_document_recipients_one_signer;")
            .unwrap();
        conn.execute_batch(ONE_SENT_VERSION).unwrap();
        conn.execute_batch(
            "INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'signer', 'Lee Example', 'lee@juniper.test', 'r2', 1);
             INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'signer', 'Pat Example', 'pat@juniper.test', 'r1', 0);",
        )
        .unwrap();
        assert_eq!(
            demote_extra_signers(&conn).unwrap().as_deref(),
            Some("v16: 1 extra signer(s) recorded as collaborators")
        );
        assert_eq!(demote_extra_signers(&conn).unwrap(), None);
        set_metadata(&conn, "schema_version", "15").unwrap();
        run_migrations(&conn).unwrap();
        let roles: Vec<(String, String)> = conn
            .prepare("SELECT name, role FROM document_recipients ORDER BY position")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            roles,
            [
                ("Pat Example".to_string(), "signer".to_string()),
                ("Lee Example".to_string(), "collaborator".to_string()),
            ]
        );
    }

    #[test]
    fn v16_says_nothing_about_a_database_with_one_signer_per_version() {
        let (_dir, conn) = test_db();
        conn.execute_batch(ONE_SENT_VERSION).unwrap();
        conn.execute_batch(
            "INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'signer', 'Pat Example', 'pat@juniper.test', 'r1', 0);
             INSERT INTO document_recipients (version_id, role, name, email, token, position)
                 VALUES (1, 'collaborator', 'Sam Example', 'sam@juniper.test', 'r2', 1);",
        )
        .unwrap();
        assert_eq!(demote_extra_signers(&conn).unwrap(), None);
    }

    #[test]
    fn v17_creates_users_and_sessions_on_a_fresh_database() {
        let (_dir, conn) = test_db();
        assert!(table_exists(&conn, "users"));
        assert!(table_exists(&conn, "sessions"));
        let users: i64 = conn
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap();
        assert_eq!(users, 0, "a fresh database has no users, so it stays local");
    }

    #[test]
    fn v17_migrates_a_v16_database_and_is_replayable() {
        let (_dir, conn) = test_db();
        conn.execute_batch("DROP TABLE sessions; DROP TABLE users;")
            .unwrap();
        set_metadata(&conn, "schema_version", "16").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        assert!(table_exists(&conn, "users"));
        assert!(table_exists(&conn, "sessions"));
        set_metadata(&conn, "schema_version", "16").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn v17_refuses_an_unknown_role_and_a_second_spelling_of_an_email() {
        let (_dir, conn) = test_db();
        let insert = |uid: &str, email: &str, role: &str| {
            conn.execute(
                "INSERT INTO users (uid, email, display_name, password_hash, role,
                                    password_changed_at, created_at, updated_at)
                 VALUES (?1, ?2, 'Pat Example', 'x', ?3, 't', 't', 't')",
                rusqlite::params![uid, email, role],
            )
        };
        insert("a", "pat@example.com", "admin").unwrap();
        assert!(insert("b", "PAT@example.com", "admin").is_err());
        assert!(insert("c", "sam@example.com", "owner").is_err());
    }

    /// `simplefin_accounts` as v19 wrote it: one feed per account.
    fn simplefin_db_at_v19() -> (tempfile::TempDir, Connection) {
        let (dir, conn) = test_db();
        conn.execute_batch(
            "DROP TABLE simplefin_accounts;
             CREATE TABLE simplefin_accounts (
                 id INTEGER PRIMARY KEY,
                 sfin_key TEXT NOT NULL UNIQUE,
                 org_name TEXT NOT NULL,
                 name TEXT NOT NULL,
                 currency TEXT NOT NULL DEFAULT '',
                 account_id INTEGER UNIQUE REFERENCES accounts(id) ON DELETE SET NULL,
                 last_synced TEXT
             );
             INSERT INTO accounts (name, account_type) VALUES ('Harbor Card', 'credit_card');
             INSERT INTO simplefin_accounts (sfin_key, org_name, name, currency, account_id, last_synced)
                 VALUES ('bank.example:ACT-1', 'Example Bank', 'Card', 'USD', 1, '2026-03-01'),
                        ('bank.example:ACT-2', 'Example Bank', 'Savings', 'USD', NULL, NULL);",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "19").unwrap();
        (dir, conn)
    }

    #[test]
    fn v20_keeps_mappings_and_lets_a_second_feed_into_one_account() {
        let (_dir, conn) = simplefin_db_at_v19();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);

        let rows: Vec<(String, Option<i64>, bool, Option<String>)> = conn
            .prepare(
                "SELECT sfin_key, account_id, supplies_balance, last_synced
                   FROM simplefin_accounts ORDER BY sfin_key",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (
                    "bank.example:ACT-1".to_string(),
                    Some(1),
                    true,
                    Some("2026-03-01".to_string())
                ),
                ("bank.example:ACT-2".to_string(), None, true, None),
            ]
        );

        conn.execute(
            "UPDATE simplefin_accounts SET account_id = 1, supplies_balance = 0
              WHERE sfin_key = 'bank.example:ACT-2'",
            [],
        )
        .unwrap();
        let fed: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM simplefin_accounts WHERE account_id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fed, 2);

        // Deleting the account still releases its feeds.
        conn.execute("DELETE FROM accounts WHERE id = 1", [])
            .unwrap();
        let mapped: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM simplefin_accounts WHERE account_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mapped, 0);
    }

    #[test]
    fn v20_is_replayable() {
        let (_dir, conn) = simplefin_db_at_v19();
        run_migrations(&conn).unwrap();
        set_metadata(&conn, "schema_version", "19").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let feeds: i64 = conn
            .query_row("SELECT COUNT(*) FROM simplefin_accounts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(feeds, 2);
    }

    #[test]
    fn v21_gives_signatures_a_title_and_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "20").unwrap();
        run_migrations(&conn).unwrap();
        set_metadata(&conn, "schema_version", "20").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let has_title: bool = conn
            .query_row(
                "SELECT COUNT(*) = 1 FROM pragma_table_info('document_signatures') WHERE name = 'title'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(has_title);
    }

    #[test]
    fn v22_gives_versions_a_client_name_and_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "21").unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        let has: bool = conn
            .query_row(
                "SELECT COUNT(*) = 1 FROM pragma_table_info('document_versions') WHERE name = 'client_name'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(has);
    }

    #[test]
    fn v22_names_each_sent_version_after_its_client_and_leaves_drafts_unnamed() {
        let (_dir, conn) = test_db();
        let kind: i64 = conn
            .query_row("SELECT id FROM document_kinds LIMIT 1", [], |r| r.get(0))
            .unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO clients (id, name) VALUES (1, 'Cedar Systems');
             INSERT INTO documents (id, client_id, kind_id, title, token, created_at, updated_at)
                  VALUES (1, 1, {kind}, 'SOW', 'tok', '2026-10-01', '2026-10-01');
             INSERT INTO document_versions (document_id, number, file_path, checksum, sent_at, created_at, client_name)
                  VALUES (1, 1, 'v1.pdf', 'sha256:a', '2026-10-02', '2026-10-01', NULL),
                         (1, 2, 'v2.pdf', 'sha256:b', '2026-10-03', '2026-10-03', 'Cedar Holdings'),
                         (1, 3, 'v3.pdf', 'sha256:c', NULL, '2026-10-04', NULL);"
        ))
        .unwrap();
        set_metadata(&conn, "schema_version", "21").unwrap();
        run_migrations(&conn).unwrap();
        conn.execute("UPDATE clients SET name = 'Renamed' WHERE id = 1", [])
            .unwrap();
        set_metadata(&conn, "schema_version", "21").unwrap();
        run_migrations(&conn).unwrap();
        let names: Vec<Option<String>> = conn
            .prepare("SELECT client_name FROM document_versions ORDER BY number")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            names,
            [
                Some("Cedar Systems".into()),
                Some("Cedar Holdings".into()),
                None
            ]
        );
    }

    #[test]
    fn v23_gives_versions_executed_copy_checksums_and_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "22").unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        let columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('document_versions')
                  WHERE name IN ('executed_checksum', 'executed_public_checksum')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(columns, 2);
    }

    #[test]
    fn v24_and_v25_add_the_email_greeting_columns_and_are_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "23").unwrap();
        run_migrations(&conn).unwrap();
        set_metadata(&conn, "schema_version", "23").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        for table in ["invoices", "document_versions"] {
            let present: bool = conn
                .query_row(
                    "SELECT COUNT(*) = 1 FROM pragma_table_info(?1) WHERE name = 'email_greeting'",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(present, "{table}.email_greeting");
        }
    }

    #[test]
    fn v27_adds_the_reminder_table_and_the_invoice_switch_and_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "26").unwrap();
        run_migrations(&conn).unwrap();
        set_metadata(&conn, "schema_version", "26").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);

        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Juniper Labs');
             INSERT INTO invoices (number, client_id, issue_date, status, currency,
                                   subtotal, tax, total, token)
                 VALUES (1248, 1, '2026-08-04', 'draft', 'USD', 100, 0, 100, 'tok');
             INSERT INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
                 VALUES (1, 7, '2026-09-10', 'sent');",
        )
        .unwrap();
        // The per-invoice switch starts on: the global one is what holds an
        // upgraded install back.
        let on: bool = conn
            .query_row("SELECT reminders_enabled FROM invoices", [], |r| r.get(0))
            .unwrap();
        assert!(on);
        // The unique key is the idempotency: one row per invoice per offset.
        assert!(conn
            .execute_batch(
                "INSERT INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
                     VALUES (1, 7, '2026-09-11', 'superseded');",
            )
            .is_err());
        assert!(conn
            .execute_batch(
                "INSERT INTO invoice_reminders (invoice_id, offset_days, decided_on, outcome)
                     VALUES (1, 14, '2026-09-11', 'queued');",
            )
            .is_err());
    }

    #[test]
    fn a_database_at_v26_upgrades_to_v27_with_its_notices_intact() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "DROP TABLE invoice_reminders;
             ALTER TABLE invoices DROP COLUMN reminders_enabled;
             INSERT INTO operator_notices (kind, source_id) VALUES ('invoice_payment', 1);",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "26").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let queued: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM operator_notices WHERE outcome IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(queued, 1);
        let reminders: i64 = conn
            .query_row("SELECT COUNT(*) FROM invoice_reminders", [], |r| r.get(0))
            .unwrap();
        assert_eq!(reminders, 0);
    }

    #[test]
    fn v28_adds_the_cc_table_and_is_replayable() {
        let (_dir, conn) = test_db();
        conn.execute_batch("DROP TABLE document_cc_recipients;")
            .unwrap();
        set_metadata(&conn, "schema_version", "27").unwrap();
        run_migrations(&conn).unwrap();
        set_metadata(&conn, "schema_version", "27").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Cedar Systems');
             INSERT INTO document_kinds (name) VALUES ('Memo');
             INSERT INTO documents (client_id, kind_id, title, token, created_at, updated_at)
                 VALUES (1, 1, 'Website rebuild', 'doc', '2026-10-01', '2026-10-01');
             INSERT INTO document_versions (document_id, number, file_path, checksum, created_at)
                 VALUES (1, 1, 'documents/1/v1.pdf', 'sha256:x', '2026-10-01');
             INSERT INTO document_cc_recipients (version_id, name, email, token)
                 VALUES (1, 'Alex Example', 'alex@cedar.test', 'cc1');",
        )
        .unwrap();
        // A CC's token is unique, like a recipient's: it names a page.
        assert!(conn
            .execute_batch(
                "INSERT INTO document_cc_recipients (version_id, name, email, token)
                     VALUES (1, 'Lee Example', 'lee@cedar.test', 'cc1');",
            )
            .is_err());
    }

    /// The deploy checks open migrated books with the previous release. That
    /// binary knows migrations up to 27, so it applies nothing, and every
    /// statement it runs touches tables v28 left as they were.
    #[test]
    fn books_at_v28_still_open_with_the_migrations_a_v27_binary_ships() {
        let (_dir, conn) = test_db();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let v27 = &MIGRATIONS[..27];
        assert_eq!(v27.last().unwrap().version, 27);
        apply_migrations(&conn, v27).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let recipient_columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('document_recipients')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recipient_columns, 7, "document_recipients is unchanged");
        let role_check: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'document_recipients'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(role_check.contains("role IN ('signer', 'collaborator')"));
    }

    #[test]
    fn v29_adds_the_document_reminders_table_and_is_replayable() {
        let (_dir, conn) = test_db();
        conn.execute_batch("DROP TABLE document_reminders;")
            .unwrap();
        set_metadata(&conn, "schema_version", "28").unwrap();
        run_migrations(&conn).unwrap();
        set_metadata(&conn, "schema_version", "28").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        assert!(table_exists(&conn, "document_reminders"));
    }

    /// The books as a v29 binary left them: `document_reminders` refusing a
    /// CC, with one signer reminder in it against version 3.
    fn reminders_db_at_v29() -> (tempfile::TempDir, Connection) {
        use crate::documents::testing::{seed_client, seed_document};
        let (dir, conn) = test_db();
        let client = seed_client(&conn, "Cedar Systems");
        for title in ["One", "Two", "Three"] {
            seed_document(&conn, dir.path(), client, title);
        }
        conn.execute_batch(
            "DROP TABLE document_reminders;
             CREATE TABLE document_reminders (
                 id INTEGER PRIMARY KEY,
                 version_id INTEGER NOT NULL REFERENCES document_versions(id),
                 role TEXT NOT NULL CHECK (role IN ('signer', 'collaborator')),
                 name TEXT NOT NULL,
                 email TEXT NOT NULL,
                 sent_at TEXT NOT NULL
             );
             CREATE INDEX idx_document_reminders_version ON document_reminders(version_id);
             INSERT INTO document_reminders (id, version_id, role, name, email, sent_at)
             VALUES (7, 3, 'signer', 'Pat Example', 'pat@cedar.test', '2026-12-01');",
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "29").unwrap();
        (dir, conn)
    }

    #[test]
    fn v30_lets_a_reminder_go_to_a_cc_and_keeps_every_reminder() {
        let (_dir, conn) = reminders_db_at_v29();
        let refused = conn.execute(
            "INSERT INTO document_reminders (version_id, role, name, email, sent_at)
             VALUES (3, 'cc', 'Sam Example', 'sam@cedar.test', '2026-12-02')",
            [],
        );
        assert!(refused.is_err(), "the v29 table refuses a CC");

        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let kept: (i64, i64, String, String, String, String) = conn
            .query_row(
                "SELECT id, version_id, role, name, email, sent_at FROM document_reminders",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            kept,
            (
                7,
                3,
                "signer".into(),
                "Pat Example".into(),
                "pat@cedar.test".into(),
                "2026-12-01".into()
            )
        );
        conn.execute(
            "INSERT INTO document_reminders (version_id, role, name, email, sent_at)
             VALUES (3, 'cc', 'Sam Example', 'sam@cedar.test', '2026-12-02')",
            [],
        )
        .unwrap();
        let other = conn.execute(
            "INSERT INTO document_reminders (version_id, role, name, email, sent_at)
             VALUES (3, 'client', 'Sam Example', 'sam@cedar.test', '2026-12-02')",
            [],
        );
        assert!(other.is_err(), "the CHECK still holds for anything else");
        let index: bool = conn
            .query_row(
                "SELECT COUNT(*) = 1 FROM sqlite_master
                  WHERE type = 'index' AND name = 'idx_document_reminders_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(index);
    }

    #[test]
    fn v30_is_replayable() {
        let (_dir, conn) = reminders_db_at_v29();
        run_migrations(&conn).unwrap();
        set_metadata(&conn, "schema_version", "29").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM document_reminders", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    /// Books at v30 with one invoice sent and one sent then voided.
    fn invoices_db_at_v30() -> (tempfile::TempDir, Connection, [i64; 2]) {
        use crate::invoicing::clients::add_client;
        use crate::invoicing::invoices::{
            create_invoice, mark_published, set_payment_link, void_invoice, NewLineItem,
        };
        let (dir, conn) = test_db();
        let client = add_client(&conn, "Cedar Systems", Some("ap@cedar.test"), None, None).unwrap();
        let items = vec![NewLineItem {
            description: "Work".into(),
            quantity: 1.0,
            unit_amount: 100.0,
        }];
        let ids = [0, 1].map(|_| {
            let id = create_invoice(&conn, client, "2026-11-02", None, "USD", &items, None, None)
                .unwrap();
            set_payment_link(&conn, id, "plink", "https://buy.example/x").unwrap();
            mark_published(&conn, id, "2026-11-02").unwrap();
            id
        });
        void_invoice(&conn, ids[1], "2026-11-09").unwrap();
        conn.execute_batch("DROP TABLE invoice_send_recipients;")
            .unwrap();
        set_metadata(&conn, "schema_version", "30").unwrap();
        (dir, conn, ids)
    }

    fn invoice_state(conn: &Connection, id: i64) -> (String, Option<String>, Option<String>) {
        conn.query_row(
            "SELECT status, published_at, voided_at FROM invoices WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn v31_adds_the_send_recipients_table_and_leaves_sent_and_voided_invoices_alone() {
        let (_dir, conn, [sent, voided]) = invoices_db_at_v30();
        let before = [invoice_state(&conn, sent), invoice_state(&conn, voided)];
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        assert_eq!(
            [invoice_state(&conn, sent), invoice_state(&conn, voided)],
            before
        );
        assert_eq!(before[0].0, "sent");
        assert_eq!(before[1].0, "void");
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM invoice_send_recipients", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rows, 0, "nothing is guessed for invoices sent before");
        conn.execute(
            "INSERT INTO invoice_send_recipients (invoice_id, role, name, email, position, sent_at)
             VALUES (?1, 'to', NULL, 'ap@cedar.test', 0, '2026-12-01')",
            [sent],
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO invoice_send_recipients (invoice_id, role, name, email, position, sent_at)
                 VALUES (?1, 'bcc', NULL, 'x@cedar.test', 1, '2026-12-01')",
                [sent],
            )
            .is_err());
    }

    #[test]
    fn v31_is_replayable() {
        let (_dir, conn, [sent, _]) = invoices_db_at_v30();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO invoice_send_recipients (invoice_id, role, name, email, position, sent_at)
             VALUES (?1, 'to', 'Pat Example', 'ap@cedar.test', 0, '2026-12-01')",
            [sent],
        )
        .unwrap();
        set_metadata(&conn, "schema_version", "30").unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM invoice_send_recipients", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn v16_is_replayable() {
        let (_dir, conn) = test_db();
        set_metadata(&conn, "schema_version", "15").unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    #[test]
    fn v15_ties_online_to_a_recipient_and_manual_to_none() {
        let (_dir, conn) = test_db();
        conn.execute_batch(
            "INSERT INTO clients (name) VALUES ('Juniper Labs');
             INSERT INTO documents (client_id, kind_id, title, token, created_at, updated_at)
                 VALUES (1, 1, 'T', 'a', '2026-10-01', '2026-10-01');
             INSERT INTO document_versions (document_id, number, file_path, checksum, created_at)
                 VALUES (1, 1, 'documents/1/v1.pdf', 'sha256:00', '2026-10-01');",
        )
        .unwrap();
        assert!(conn
            .execute_batch(
                "INSERT INTO document_change_requests
                     (version_id, name, method, requested_at, note, checksum)
                     VALUES (1, 'Sam Example', 'online', '2026-10-02', 'x', 'sha256:00');",
            )
            .is_err());
    }
}

#[cfg(test)]
mod invoicing_migration_tests {
    use super::*;
    use crate::db::{get_connection, init_db};

    #[test]
    fn invoicing_tables_exist_after_migration() {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        run_migrations(&conn).unwrap();
        for table in [
            "clients",
            "invoices",
            "invoice_line_items",
            "invoice_payments",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing table {table}");
        }
    }

    #[test]
    fn invoices_carry_a_voided_at_column() {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        run_migrations(&conn).unwrap();

        let mut stmt = conn.prepare("PRAGMA table_info(invoices)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert!(cols.iter().any(|c| c == "voided_at"), "got: {cols:?}");
    }

    #[test]
    fn a_hand_set_void_status_is_backfilled_with_a_voided_at() {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        conn.execute_batch(crate::db::SCHEMA).unwrap();
        let up_to_v4 = &crate::migrations::MIGRATIONS[..4];
        crate::migrations::apply_migrations(&conn, up_to_v4).unwrap();

        conn.execute("INSERT INTO clients (name) VALUES ('Acme')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO invoices (number, client_id, issue_date, status, token)
             VALUES (1248, 1, '2026-08-04', 'void', 'tok')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let voided_at: Option<String> = conn
            .query_row(
                "SELECT voided_at FROM invoices WHERE number = 1248",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(voided_at.as_deref(), Some("2026-08-04"));
    }

    /// A database that has been invoicing under the old stock page, upgrading.
    fn invoiced_db_at_v8() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        conn.execute_batch(crate::db::SCHEMA).unwrap();
        let up_to_v8 = &MIGRATIONS[..8];
        apply_migrations(&conn, up_to_v8).unwrap();
        conn.execute("INSERT INTO clients (name) VALUES ('Acme')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO invoices (number, client_id, issue_date, status, token)
             VALUES (1248, 1, '2026-08-04', 'sent', 'tok')",
            [],
        )
        .unwrap();
        (dir, conn)
    }

    fn stored_instructions(conn: &Connection) -> Option<String> {
        crate::db::get_metadata(conn, "payment_instructions")
    }

    /// The regression this migration exists for: an operator upgrades, the
    /// stock page stops hardcoding a bank-transfer paragraph, and without this
    /// their next invoice would go out with no way to pay it by transfer and
    /// nothing to say so.
    #[test]
    fn v9_gives_an_upgraded_database_the_instructions_its_documents_carried() {
        let (_dir, conn) = invoiced_db_at_v8();
        seed_payment_instructions(&conn, Some("billing@example.com".into())).unwrap();

        let stored = stored_instructions(&conn).expect("seeded");
        assert!(stored.contains("bank transfer"), "got: {stored}");
        assert!(stored.contains("billing@example.com"), "got: {stored}");
        assert!(
            !stored.contains("1248") && !stored.contains("{{"),
            "one value for every invoice, with nothing left to expand: {stored}"
        );
    }

    #[test]
    fn v9_never_overwrites_instructions_the_operator_already_set() {
        let (_dir, conn) = invoiced_db_at_v8();
        set_metadata(&conn, "payment_instructions", "Cheques only, please").unwrap();
        seed_payment_instructions(&conn, Some("billing@example.com".into())).unwrap();
        assert_eq!(
            stored_instructions(&conn).as_deref(),
            Some("Cheques only, please")
        );
    }

    /// Deliberately cleared is a decision, and a replay must not undo it.
    #[test]
    fn v9_leaves_a_deliberately_empty_value_empty_and_is_idempotent() {
        let (_dir, conn) = invoiced_db_at_v8();
        set_metadata(&conn, "payment_instructions", "").unwrap();
        seed_payment_instructions(&conn, Some("billing@example.com".into())).unwrap();
        assert_eq!(stored_instructions(&conn).as_deref(), Some(""));

        let (_dir, conn) = invoiced_db_at_v8();
        seed_payment_instructions(&conn, Some("billing@example.com".into())).unwrap();
        let once = stored_instructions(&conn);
        seed_payment_instructions(&conn, Some("someone.else@example.com".into())).unwrap();
        assert_eq!(stored_instructions(&conn), once, "a replay changed it");
    }

    /// The old sentence's only variable part was the address. With nothing to
    /// put there it printed a broken line, and seeding that is worse than
    /// seeding nothing.
    #[test]
    fn v9_seeds_nothing_when_the_installation_has_no_contact_address() {
        let (_dir, conn) = invoiced_db_at_v8();
        seed_payment_instructions(&conn, None).unwrap();
        assert_eq!(stored_instructions(&conn), None);
    }

    /// A fresh `nigel init` runs every migration too. It never printed the old
    /// paragraph, so it starts with no payment instructions — which is what
    /// making them configurable was for.
    #[test]
    fn v9_seeds_nothing_on_a_database_that_has_never_invoiced() {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();
        seed_payment_instructions(&conn, Some("billing@example.com".into())).unwrap();
        assert_eq!(stored_instructions(&conn), None);
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }

    /// End to end through `run_migrations`, reading the address from the
    /// settings file the way the migration itself does.
    #[test]
    fn v9_reads_the_address_from_the_installations_own_settings() {
        let _config = crate::settings::TempConfigDir::new();
        let mut settings = crate::settings::load_settings();
        settings.from_email = Some("accounts@example.com".into());
        crate::settings::save_settings(&settings).unwrap();

        let (_dir, conn) = invoiced_db_at_v8();
        run_migrations(&conn).unwrap();

        let stored = stored_instructions(&conn).expect("seeded");
        assert!(stored.contains("accounts@example.com"), "got: {stored}");
        assert_eq!(get_schema_version(&conn).unwrap(), LATEST_VERSION);
    }
}

#[cfg(test)]
mod k1_backfill_tests {
    use crate::db::{get_connection, init_db};

    #[test]
    fn backfills_stock_categories_only_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let conn = get_connection(&dir.path().join("t.db")).unwrap();
        init_db(&conn).unwrap();

        // Simulate a pre-migration database: blank the seeded mappings,
        // add a custom category sharing a stock tax_line, and a category
        // with an existing explicit mapping.
        conn.execute("UPDATE categories SET form_line = NULL", [])
            .unwrap();
        conn.execute(
            "INSERT INTO categories (name, category_type, tax_line, form_line) \
             VALUES ('My Consulting', 'income', 'Gross receipts', NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE categories SET form_line = 'K-16d' WHERE name = 'Owner Draw / Distribution'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE metadata SET value = '2' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();

        super::run_migrations(&conn).unwrap();

        let fl = |name: &str| -> Option<String> {
            conn.query_row(
                "SELECT form_line FROM categories WHERE name = ?1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(fl("Client Services").as_deref(), Some("1120S-1a"));
        assert_eq!(fl("Hosting & Maintenance").as_deref(), Some("1120S-1a"));
        assert_eq!(fl("Reimbursements").as_deref(), Some("1120S-1a"));
        assert_eq!(fl("Other Income").as_deref(), Some("1120S-5"));
        assert_eq!(fl("Cost of Goods Sold").as_deref(), Some("1120S-2"));
        assert_eq!(fl("Transfer").as_deref(), Some("excluded"));
        assert_eq!(fl("Uncategorized"), None); // deliberately left unmapped
        assert_eq!(fl("My Consulting"), None); // custom name untouched
        assert_eq!(fl("Owner Draw / Distribution").as_deref(), Some("K-16d")); // not overwritten
    }
}
