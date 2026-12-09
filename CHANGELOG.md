# Changelog

## [Unreleased]

### Added
- **Payment reminders** — `nigel invoice remind run`, run daily from cron or launchd, emails a short reminder for each open invoice that reaches a point in the cadence (`reminder_offsets`, by default 3 days before the due date and 1, 7, 14 and 30 days after). Off until `nigel invoice remind enable`, which shows what the first run would send and asks first; the switch is kept in the books, so loading other books does not carry it over. A live run checks Stripe for payments before it emails anyone and needs `stripe_secret_key`; each reminder is claimed before it is sent, so overlapping runs send it once, and one whose send could not be confirmed is never sent again. `--dry-run` previews against the payments already recorded and changes nothing. `nigel invoice remind off|on <number>` takes one invoice out of the cadence. See "Payment reminders" in `docs/invoicing.md`
- **Operator notices** — set `notify_email` (or `NIGEL_NOTIFY_EMAIL`) and Nigel emails you through your Mailgun account when a client accepts a document, saying it waits for your countersignature and how to give it, and when a payment is recorded by hand, by the Stripe sync, in the dashboard or over the web UI, saying whether the invoice is paid in full or what is left. One notice per event: a re-sync sends nothing. A send that fails never undoes the recording; it is reported and retried on the next run, so an email can occasionally arrive twice, and an unreadable settings.json holds notices rather than dropping them. Unset by default, and upgrading sends nothing about acceptances or payments recorded before it. See "Operator notices" in `docs/invoicing.md`
- **Sign-in for a shared server** — once the books have a user (`nigel user add`), `nigel serve` admits only signed-in users: `POST /api/auth/login` with email and password (and a six-digit code when two-step is on) returns an `HttpOnly`, `SameSite=Strict` session cookie, or a bearer token for a native client. Sessions end after 30 days unused and 90 days after sign-in, and renew as they are used. Five wrong passwords lock an account for 15 minutes, and twenty from one address lock that address. A user with a temporary password must choose their own before anything else, and can turn two-step verification on and off for themselves. Until roles arrive, only admins can reach the books. Books with no users work exactly as before. The web app's sign-in screen is not built yet; use the API (see "Signing in" in `docs/api.md`)
- **`server_public_url` and `client_ip_header`** — the one https address a shared server answers to besides loopback, set in settings.json or `NIGEL_SERVER_PUBLIC_URL`, and the header a proxy on the same machine passes the client's address in (`CF-Connecting-IP` or `X-Forwarded-For`, or `NIGEL_CLIENT_IP_HEADER`). The address is accepted only once the books have a user; before that `nigel serve` refuses it and says why. A value that is not one https origin stops the server at startup
- **`nigel serve` unlocks at startup** from `NIGEL_DB_PASSWORD_FILE` or `NIGEL_DB_PASSWORD`, so a server under systemd starts ready. Without either it starts locked as before
- **Users for a shared server** — `nigel user add/list/role/disable/enable/reset-password` keeps the people who will sign in to a shared `nigel serve`, by email, each with a role of admin, bookkeeper or read-only. `add` and `reset-password` print a temporary password once; the user chooses their own when they first sign in. Users are disabled, never deleted, and the last enabled admin cannot be disabled or demoted. Passwords are stored as Argon2id hashes, and two-step secrets are sealed with a per-machine `server.key` kept outside the data directory. Once a user exists, `nigel serve` admits only signed-in users (see "Modes" in `docs/api.md`). See "Users" in `docs/commands.md`
- **`NIGEL_DB_PASSWORD_FILE`** — every command that opens encrypted books can read the password from a file, such as a systemd credential, instead of from `NIGEL_DB_PASSWORD`. Setting both is an error
- **Documents: file, send and sign proposals, estimates and agreements** — `nigel document add` files a PDF for a client under an operator-defined kind (Proposal, Estimate and Agreement to start; `nigel document kinds` adds, renames, deactivates and reactivates them, and the web UI reactivates them too), and `nigel document send` emails exactly one signer and any collaborators each their own link to a page carrying the PDF, the letterhead logo and the version's SHA-256 checksum. The signer accepts by typing their name and consenting to sign electronically; anyone can request changes with a note, and the first response to a version — an acceptance or a change request — closes it for everyone. `revise` files the next version and marks the live pages as being revised, and sending it marks every page of the earlier versions as superseded, `withdraw` takes them down, and `countersign` executes an accepted document. An acceptance is a simple electronic signature with an audit trail — typed name, consent, time, IP address and browser, bound to the checksum of the exact PDF — and Nigel does not verify identity. Responses arrive asynchronously: an optional Cloudflare Worker (`workers/document-response/`) writes each one once to a private R2 bucket, and `nigel document sync` pulls them, records them and republishes the pages, unattended on an encrypted database via `NIGEL_DB_PASSWORD`. Without the Worker, responses that arrive by email are recorded with `accept` and `request-changes`. The web UI has a Documents screen covering the same flow, and `/api/documents` the same verbs. See "Documents" in `docs/invoicing.md`
- **Signing record and a signed-copy email** — countersigning a document now generates a one-page signing record PDF (title, kind, client, version, the signed file's SHA-256 checksum, then each signature with its method, time, and the IP address and browser of an online acceptance) and publishes it beside the signed PDF, which is never changed. The executed page gains **Download the signing record**, the web UI's document detail offers the same download, and `GET /api/documents/{id}/signing-record.pdf` serves it. Every recipient of the executed version is then emailed `Signed: <title> for <company>` with the signed PDF and the signing record attached. The signer's IP address and browser appear only in the full record, which you keep and the signer receives; collaborators and the published copy get the record without them. Each step is best-effort and reports a warning without undoing the countersignature; `nigel document signing-record <id>`, **Republish signing record** in the web UI and `POST /api/documents/{id}/signing-record` regenerate and republish the record. Mail now carries more than one attachment and refuses a message over Mailgun's 25 MB limit, measured as encoded, before sending

### Fixed
- **`server.key` survives a crash right after it is created** — the config directory is synced after the key is linked into place, a failure names the path, and `nigel serve` warns when the key or its directory can be read by other users
- **`NIGEL_DB_PASSWORD_FILE` refuses a file larger than 4 KiB** instead of reading it whole
- **A settings.json that does not parse is no longer replaced by the defaults** — one stray character in a hand edit used to cost every configured key on the next save, including the updater's automatic timestamp. Every save now refuses with a sentence naming the file and the parse error, and leaves the file untouched. Commands that open your books stop with the same sentence rather than guessing a data directory, `nigel serve` refuses to start, the desktop app shows the error in a dialog and quits, and the web UI shows the error instead of the setup screen. A file that breaks while the dashboard is open turns its next export, import or invoice send into an error on the status line rather than work against the default data directory
- **Deleting an account is all or nothing** — the account, its reconciliation history and its imports' link to it are removed in one transaction. A delete that fails partway, such as when an import lands in the account at the same moment over the web UI, now leaves the reconciliations and imports exactly as they were instead of losing the history and keeping the account
- **Closing the tab mid-request can no longer let an encrypt pull the database out from under it** — work a web request started on the database keeps the server's database lock until it finishes, even when the browser has gone away, so encrypting, decrypting or switching the data directory waits for it instead of rewriting the file while it is still open. A data-directory switch or first-run setup that is interrupted now finishes rather than stopping halfway
- **A wrong current password no longer stalls the web UI** — after several wrong attempts, the delay before the password screens answer no longer holds the database lock, so every other request goes on answering while it runs, instead of waiting up to 30 seconds
- **The database password is wiped from memory once it is no longer needed** — every copy the web UI's password screens and unlock make, and the one the running process keeps, is cleared when it is dropped or replaced instead of lingering in freed memory. The `nigel serve` session token can no longer be printed by debug output
- **URL settings refuse control characters and ignore surrounding whitespace** — `public_base_url`, `documents_base_url` and `document_response_url` are trimmed before they are composed into a link, and a value still carrying a control character (a trailing run of NUL bytes, for one) is refused by name — `public_base_url may not contain control characters` — before anything is published or emailed, in the terminal and over HTTP alike, without quoting the value
- **settings.json is written atomically** — every save writes a new owner-only file beside it and renames it over the old one, so the file is never left truncated or half written. A symlinked settings.json stays a symlink, and leftover temporary files from an interrupted save are removed. A blank `NIGEL_*` URL variable no longer hides the value in settings.json

### Changed
- **`nigel serve` sends `Referrer-Policy: same-origin` on everything and `Cache-Control: no-store` on every API answer**, so books data is never kept in a browser's disk cache
- **`nigel user add` says sign-in is now required** when it adds the first user
- **Document sends and syncs say more, and say it safely** — `nigel document send` names a missing setting before it asks you to confirm, and warns when `documents_base_url` does not end in `/d`. The launch sync prints a notice for each response it refused and why. `nigel document show` and every sync notice strip control characters, carriage returns and bidirectional formatting characters from text a recipient typed. One signer per version is now enforced by the database as well as by the send

## [1.1.0] - 2026-10-07

### Changed
- **Report exports moved into the report viewer** — `e` (PDF) and `t` (text) export exactly the period on screen, so any year or month you can navigate to can be exported, not just the current year
- **Single "View Reports" picker** — the standalone export report/format screens are gone; the picker's last entry, "Export All Reports", exports every report at once (Enter for PDF, `t` for text)
- **Register exports from the dashboard's browser** — picking "Transaction Register" opens the interactive browser, where `x` (PDF) and `t` (text) export the full register; the register exports over an open date range instead of being clipped to the current year. `nigel browse register` is unchanged and binds neither key
- **Plain-text invoice email** — the email a client receives is `text/plain`: the subject, invoice details, line items, totals, a `Pay now:` line with the published page's URL, notes, terms and payment instructions when set, and a closing sentence naming the attached PDF. The published page, the PDF and the preview are unchanged, and all three are built from the same loaded figures, so they cannot disagree
- **Register stays fast on a large book** — the register table renders only the rows in view (plus a small overscan) once it passes 120 rows, with `aria-rowcount`/`aria-rowindex` keeping row positions accurate for assistive technology. A long bank description is clipped with an ellipsis on one line instead of wrapping; the full text is on the cell's tooltip
- **Resuming a schedule forgives the cycles the pause covered** — `nigel invoice schedule resume` records each paused cycle as skipped, so the first run afterwards bills from the resume date instead of invoicing every month the pause was meant to skip. `schedule show` lists a forgiven cycle beside the billed ones. Cycles that were already owed before the pause are still owed
- **Ending a schedule says what happens to the periods it owed** — `nigel invoice schedule end` refuses while periods are unbilled and names them; `--bill` generates them as drafts and then ends, `--forgive` ends without billing them
- **Invoice status is current when you read it** — an open invoice past its due date with money owing reads `overdue` in `invoice list`, `invoice show` and `GET /api/invoices` on the day it becomes overdue, matching the aging report. `GET /api/invoices` and `GET /api/invoices/{number}` accept an optional `asOf` date

### Added
- **Personal books** — `nigel init --profile personal` seeds a household chart of accounts (groceries, rent, utilities, …) instead of the business one; the K-1 worksheet steps aside in the report pickers, `report all`, and the web report directory, while everything else works the same. Transfers between your own accounts (the `Transfer` category) no longer count as income or spending in the P&L, expense breakdown, or cash flow on either profile — the register, account balances, and tax summary still show them, because there the cash movement itself is the point. `GET /api/status` reports the profile so the browser and the terminal hide the same worksheet
- **Delete a draft invoice entered by mistake** — `nigel invoice delete 1252`, `d` on the dashboard's invoice detail, a Delete action in the browser, and `DELETE /api/invoices/{number}`. Void is for the invoice a client has seen; delete is for the one that should never have existed, and only a draft that was never published and carries no payments qualifies. Everything else — sent, partial, overdue, paid, and void, which is a record that something happened — refuses with one sentence on every surface. The invoice and its line items go in one transaction. **The invoice number is not reused**: deleting the newest draft leaves a gap, because reissuing a number that may already have been quoted or exported is worse than a gap in a sequence
- **Duplicate an invoice** — `nigel invoice duplicate 1248`, `c` on the dashboard's invoice detail, a Duplicate action in the browser, and `POST /api/invoices/{number}/duplicate`. The copy is a fresh draft under the next number with a new token, carrying the client, currency, notes, terms and every line item and nothing about what happened to the source — no published date, no void date, no payment link. **The term travels, the dates do not**: a Net-14 invoice duplicates as a draft due fourteen days after *its* own issue date, and a source with no due date yields one that never goes overdue. Any state duplicates — draft, sent, paid or void — because duplication reads a shape rather than a status, and last quarter's paid invoice is the most useful thing to copy. The one refusal is an archived client, through the same guard `nigel invoice new` goes through
- **Recurring invoice schedules** — `nigel invoice schedule add/list/show/edit/pause/resume/end/run` puts a retainer or a hosting fee on a monthly, quarterly or yearly cycle, seeded from line items or from an existing invoice with `--from`. `nigel invoice schedule run` generates everything currently due and **drafts by default**; sending is an opt-in per schedule (`--autosend`), because a wrong figure reaching a client with nobody watching is worse than a draft nobody sent. **Each missed cycle bills as its own invoice dated that period's issue date**, not the day the run happened, so a machine that was asleep through February and March produces a February invoice dated February and a March one dated March. **A rerun is idempotent by recorded provenance**: every generated invoice stores which schedule and which period produced it, and a period already billed is skipped, so a cron misfire costs nothing. Editing a schedule changes future invoices and never past ones; pausing and ending keep every row and everything they generated. Built for launchd and cron — the run **never prompts**, taking `NIGEL_DB_PASSWORD` on an encrypted database the way `nigel backup` does and failing immediately with a sentence naming the variable when there is none, and exiting non-zero when anything a schedule asked for did not happen
- **Void takes down what an invoice published** — cancelling an invoice now deactivates its Stripe payment link and replaces its published page with a "this invoice has been voided" notice, so a client cannot pay an invoice `invoice sync` has stopped polling. The PDF stays where it is and the address keeps resolving. Both steps run after the cancellation has committed and neither can undo it: if Stripe or R2 refuses, the invoice is still void and the command prints the payment link's URL so you can deactivate it by hand. Nothing is required — an installation with no invoicing keys voids exactly as it did before, and an ordinary draft void says nothing extra. The same behaviour and the same sentences appear in the dashboard's invoice screen and on `POST /api/invoices/:number/void`, which gains an optional `paymentLinkUrl` and `teardownWarnings`
- **Invoicing in the web UI** — `nigel serve` now covers the whole invoicing surface: a clients manager, an invoice list with an A/R aging strip, a full-view invoice editor with repeatable line items, a sandboxed preview of the client-facing page, payments, void, Stripe sync, and a send that names every consequence before it happens and reports which step failed if one does. A/R aging joins the reports screen as a ninth report, and every figure the browser prints is tested against the figures `nigel invoice list/show/aging` and `nigel client list` print
- **`NIGEL_DB_PASSWORD` for unattended use** — an encrypted database can be unlocked without a terminal, so `nigel backup` runs from launchd, cron, or CI. The variable is consulted whenever the database is encrypted and takes precedence over the prompt; an unusable value (wrong, empty, or not valid UTF-8) is a hard error rather than a fall back to a prompt no scheduled job could answer. Plaintext databases ignore it entirely. See "Automated backups" in the README for the recommended keychain-sourced invocation and its tradeoffs
- **`nigel recategorize`** — non-interactive bulk category reassignment by transaction IDs or filters (`--from-category`, `--uncategorized`, `--year`/`--month`/`--from`/`--to`, `--pattern` with `--match-type`, `--account`, `--min-amount`/`--max-amount`) with `--dry-run` preview and `--yes` confirmation for filter-based moves; clears review flags like an in-app review
- **Desktop app** — `crates/nigel-desktop` wraps the same web UI and JSON API in a Tauri 2 shell with no TCP port: requests travel over an in-process `nigel://` scheme, so nothing on the machine can connect to it. Exports save through a native dialog, and a Linux desktop opens an invoice PDF in the system viewer. The shell behaves like an application rather than a website: no rubber-banding, no stray text selection on chrome, arrow cursors on controls, and spellcheck off on amounts and names. See `docs/desktop.md`. The signed, auto-updating build is not published from this repository; build it from source with `npm run build` in `web/` and `cargo run` in `crates/nigel-desktop`
- **Desktop window lifecycle** — the window opens without a white flash and follows the app's light or dark palette while resizing. On macOS, closing the window hides it and the Dock icon brings it back with its state intact; Windows and Linux exit on close. Size and position are remembered between launches and clamped onto a connected display
- **Native imports in the desktop app** — a file dialog filtered to the formats the importers read (`csv`, `xlsx`, `xls`) and drag-and-drop anywhere on the window, both feeding the same preview and confirm steps as a browser upload
- **First-run setup in the desktop app and the browser** — a machine with no books boots into a guided flow that collects your name, business or household name, profile and an optional password, then offers the demo, a fresh start, or loading existing books. `nigel serve` no longer creates an absent database, and quitting the terminal onboarding on a first run now creates nothing, so setup is offered again next launch
- **Account classification** — every account and category carries one class: asset, liability, equity, revenue or expense. Credit cards and lines of credit default to liability, and the class is settable with `--class` on `accounts add/edit` and `categories add/update`, in the web forms and via the API. Reports classify from it, so owner distributions no longer count as deductions in the P&L and equity movements no longer inflate year-to-date net income. A renamed distributions category needs its class set to equity for the K-1 worksheet to find it
- **Rejected import rows are recorded** — every row an importer cannot parse is stored with its line number, content and reason. `nigel imports rejects <id>` lists them, import history shows a Dropped count (CLI, API and web), and `nigel status` and the dashboard mention imports that dropped rows
- **Collapsible sidebar** — the web UI's navigation collapses to an icon rail, and on a phone-width viewport becomes a drawer that Escape, the backdrop, or choosing a screen closes. Wide tables and charts scroll inside their own panels instead of widening the page
- **Web UI conveniences** — a date picker and net-terms presets on the invoice form, a cancel button for an import in progress, separate change-password and remove-password operations, register keyboard shortcuts with a legend popover, and Snake
- **Invoice letterhead and logo** — the invoice page and PDF share one house layout with a configurable From block (name, address, phone), an optional logo, and payment instructions. A send publishes the logo as its own object under a content-addressed name, so mail clients render it and a later rebrand never changes an invoice already delivered
- **MIT license** — the source is MIT-licensed, with a contributor license agreement check on pull requests

### Fixed
- **Stripe payments are dated the day the client paid** — `invoice sync` stamps `paid_date` with the payment's own date instead of the day the sync ran, so a December payment synced in January lands in December
- **`nigel invoice pay --amount -5` gives the real answer** — a negative amount reaches the validator's sentence instead of failing in argument parsing
- **A failed import leaves the books as they were** — import and categorization now run in one transaction across the CLI, the web confirm and the terminal dashboard, so a failure partway restores the exact prior state
- **A zero-row parse no longer locks the file out** — an import that parses no rows is refused with the format, the malformed count and the first reasons, and writes nothing, so the corrected file imports normally

## [1.0.1] - 2026-08-05

### Fixed
- **Missing K-1 worksheet income** — income categories in the stock chart of accounts carried no `form_line` mapping, which prevented them from showing up on the K1 report. Income categories without a `form_line` now count toward gross receipts automatically, flagged with an `(auto)` note
- **K-1 meals limit applied inconsistently** — the headline Total Deductions now uses the 50%-limited meals figure, matching the Other Deductions sub-table
- **Clippy `collapsible_match` failures blocking CI** — four match-arm `if`s collapsed into match guards

### Added
- **Needs-mapping section on the K-1 worksheet** — expense categories with activity but no recognized `form_line` are listed with their totals instead of being silently excluded; a reserved `excluded` value marks categories deliberately outside the return (e.g. transfers)
- **`form_line` vocabulary** — `1120S-1a` (gross receipts), `1120S-2` (cost of goods sold), `1120S-5` (other income), alongside the existing `1120S-N`, `K-N`, and new `excluded` values; a schema migration backfills the stock chart-of-accounts categories

### Changed
- **Schema migrations run before any data-bearing command** — existing databases pick up migrations during normal use instead of only on `init`/`demo`/`restore`. The first command after upgrading prints a one-line migration notice; encrypted databases prompt for the password as usual

## [1.0.0] - 2026-03-02

### Added
- **Interactive TUI dashboard** — running `nigel` with no arguments launches a full-screen dashboard with YTD P&L, account balances, monthly income/expense bar chart, and single-key command menu
- **First-run onboarding** — guided setup screen with animated logo, collects user name, business name, optional password, and offers demo/fresh/load options
- **Splash screen** — rainbow gradient ASCII logo with floating particle effects on launch
- **Goodbye screen** — reverse logo animation with "Goodbye!" text and particle effects on dashboard quit
- **Database encryption** — SQLCipher encryption with `nigel password set/change/remove` commands; password prompted at launch, never persisted to disk
- **Schema migration system** — sequential versioned migrations run automatically on startup with savepoint transactions
- **Import enhancements** — `--dry-run` preview mode, malformed row tracking, generic CSV format auto-detection
- **`nigel undo`** — rolls back the last import by removing its transactions and import record
- **`nigel restore`** — recovers a database from a backup file
- **Interactive register browser** — scrollable transaction list with inline category/vendor editing, flag toggling, and text search (`/` to search)
- **Unified report command** — `nigel report <type>` with `--mode view|export`, `--format pdf|text`, and `--output` flags; interactive ratatui views with date navigation (Left/Right arrows, `m` toggles month/year)
- **Settings screen** — manage application settings from the dashboard TUI
- **Editable chart of accounts** — `nigel categories add/rename/update/delete` with TUI management screen
- **Account management** — `nigel accounts add/rename/delete` with TUI screen; delete blocked if account has transactions
- **`nigel rules test`** — dry-run pattern matching against existing transactions
- **Shell completions** — `nigel completions bash|zsh|fish|powershell`
- **Back navigation in review** — Esc undoes previous categorization, Tab skips forward
- **`nigel review --id`** — re-review a specific transaction by ID
- **`nigel rules delete`** — soft-delete categorization rules
- **Business name header** in text file exports
- **Page title headers** on all TUI screens
- **Keyboard shortcuts** on dashboard menu items
- **Snake game** easter egg accessible from dashboard
- **Version display** — version number shown at the bottom center of splash and onboarding screens
- **GitHub Actions CI** workflow
- **Integration tests** for CLI dispatch paths

### Changed
- Export picker shows format selection step (PDF / Text) instead of defaulting to PDF
- Demo transactions generated dynamically (18 months from current date) instead of hardcoded dates
- Browse register shows all transactions by default (no implicit year filter)
- Review screen migrated to ratatui from raw crossterm
- BofA importers refactored to share parsing helpers

### Fixed
- Splash screen no longer dissolves out before transitioning to dashboard — logo stays solid after reveal
- BofA CSV parsing when cardholder names contain commas
- Scroll-to-today bounds in short terminals
- Report parameter panics on empty date filters
- DB reliability: `last_insert_rowid()` correctness and SQLite busy timeout
- Import: `import_id` now populated on transactions
- Importer safety: `parse_amount` returns `Option`, streaming credit card detection
- Report bugs: `fiscal_year_start`, cashflow balance, K-1 sign corrections
- `account_names()` no longer silently discards errors
- Demo data balanced for realistic income/expense ratios
- Hardened error handling, file permissions, and first-run messages
- Migration edge cases and password trim warnings
- Compiler warnings without default features
- Date filter error handling and result collection

## [0.1.1] - 2026-02-27

### Added
- **Transaction register report** — `nigel report register` and `nigel export register` show all transactions for a date period with category, vendor, and account details. Supports `--year`, `--month`, `--from`/`--to`, and `--account` filters. Included in `nigel export all`.

### Fixed
- PDF table layout: header separator lines no longer overlap first data row text
- PDF spacing: tighter header-to-line gap, better separation between data rows and totals

## [0.1.0] - 2026-02-25

Initial release.
