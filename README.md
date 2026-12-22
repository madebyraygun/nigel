# Nigel

Nigel is local-first bookkeeping for freelancers and small consultancies: cash-basis,
single-entry, bank imports, rules-based categorization, invoicing and client documents,
in one binary that keeps everything in one SQLite file you own, encrypted if you choose. A
personal profile keeps household books with the same tools. Use it in the browser with
`nigel serve`, in the desktop app, or from the terminal.

![The Nigel dashboard](docs/screenshots/dashboard.png)

`nigel demo` fills a set of books with more than a year of sample transactions, three
clients and four invoices, so you can try everything without entering real data.

## Features

### Bookkeeping

- **Imports.** CSV and XLSX bank statements, with the format detected automatically.
  Bank of America and Gusto payroll are built in, any other CSV can be mapped by column
  and saved as a profile, and a preview shows what an import will do before it writes.
  See [docs/importers.md](docs/importers.md).
- **Bank sync.** Link a [SimpleFIN Bridge](https://www.simplefin.org/) and pull new
  transactions through the same path as a file import, matched by the bank's own
  transaction id so nothing imports twice.
- **Safe imports.** File checksums and transaction matching stop double imports, every
  import takes a snapshot of the database first, and the last import can be undone.
- **Rules.** Pattern rules (contains, starts with, regex) categorize transactions as they
  arrive. Test a pattern before you save it, and recategorize in bulk by filter.
- **Review.** Anything no rule matched is flagged. Step through the flagged transactions
  one at a time, pick a category, and make a rule from the decision.
- **The register.** Every transaction, filtered by account, category or period, with
  search and inline editing of category and vendor.
- **Reconcile.** Check an account's balance for a month against the bank statement.
- **Business or personal.** Business books get a Schedule C / Form 1120-S chart of
  accounts; personal books get a household chart with no tax mapping and no K-1
  worksheet. Choose in onboarding or with `nigel init --profile personal`.

![The register](docs/screenshots/register.png)

![Reviewing a flagged transaction](docs/screenshots/review.png)

### Reports

Profit and loss, expense breakdown, tax summary (Schedule C / 1120-S), cash flow, balance,
flagged transactions, the transaction register, K-1 prep and A/R aging. They export to
PDF or text, and from the CLI to JSON as well.

![Profit and loss](docs/screenshots/pnl-report.png)

### Invoicing

Draft invoices for your clients, publish each one as a web page and PDF, and email it with
a Stripe payment link. Payments come back from Stripe, or are recorded by hand. Put a
retainer on a recurring schedule, and send payment reminders on a cadence around the due
date. Reminders are off until you turn them on. Voiding a sent invoice checks Stripe for a
payment first, then emails whoever it went to that nothing is owed. Your letterhead appears on the page and
the PDF, and the letterhead settings hold your own email greetings and one sign-off for
every email a client receives. Settings → Emails rewrites the wording of each of those
emails, with a live preview and a test sent to you. Publishing uses your own Cloudflare R2 bucket, Mailgun domain and Stripe account.
See [docs/invoicing.md](docs/invoicing.md).

![Invoices](docs/screenshots/invoices.png)

### Documents and online acceptance

File a PDF for a client (a proposal, an estimate, an agreement) and send it to a signer
and any collaborators, each with a link of their own, and copy anyone who should follow
along on a read-only page. The signer can accept it or ask for changes on that page.
Before it goes out you can swap the draft's PDF for a corrected one; after, you can
remind everyone on it with the link they already have, revise it, record a response that
arrived by email, and countersign it, which publishes a signing record beside the signed PDF.
Withdrawing it checks for a response first, then emails everyone it was sent to. An acceptance is
a simple electronic signature with an audit trail, bound to a checksum of the exact PDF;
Nigel does not verify identity. No Stripe needed. See
[docs/invoicing.md](docs/invoicing.md#documents).

![A filed document](docs/screenshots/document.png)

### Notices

Set `notify_email` and Nigel emails you when a client accepts a document or a payment is
recorded. See [Operator notices](docs/invoicing.md#operator-notices).

### Sharing

`nigel serve` starts in local mode: loopback only, opened by a one-time link it prints or
opens for you. Add a user with `nigel user add` and the books switch to shared mode,
where each person signs in with their own email, password and optional two-step code, and
chooses their own password the first time. A shared server can be reached through a proxy
or tunnel at the address set in `server_public_url`. Each user has a role the server
checks on every request: read-only users can view the books, reports and exports;
bookkeepers can also import, categorize, reconcile, invoice and send documents; admins can
also manage users and settings. See the [role matrix](docs/api.md#roles),
[Modes](docs/api.md#modes) and [Users](docs/commands.md#users).

![Signing in](docs/screenshots/sign-in.png)

### Security and backups

- **Encryption.** An optional password encrypts the whole database with SQLCipher, from
  the first page written. **There is no recovery**: lose the password and the books are
  gone.
- **Backups.** `nigel backup` makes a consistent copy while Nigel is running, keeps
  encryption, and copies the filed document PDFs beside it. `nigel restore` puts both
  back. See [Backups](docs/commands.md#backups).
- **Your file.** The books are one SQLite file in your data folder. Nigel goes online only
  for what you set up (bank sync, Stripe, publishing and email) and the daily update
  check.

### The desktop app

The same app in a native window for macOS, Windows and Linux. It opens the same books the
CLI does, with no port and no sign-in link, and adds an application menu, native save
dialogs for exports and a button that shows the books folder in your file manager. See
[docs/desktop.md](docs/desktop.md).

## Install

**The desktop app.** The Mac app will be a free download from the Mac App Store. For now,
build the desktop app from source on any platform; the source is MIT, so it is the same
app:

```bash
cd web && npm ci && npm run build
cd ../crates/nigel-desktop && cargo run
```

**The CLI.** Download a pre-built `nigel` binary from
[GitHub Releases](https://github.com/madebyraygun/nigel/releases), or build it from source:

```bash
cd web && npm ci && npm run build    # the web app the binary embeds
cd .. && cargo install --path crates/nigel
```

`nigel update` installs the latest release in place.

**`nigel serve`.** The web app ships inside the `nigel` binary; there is nothing else to
install. A binary built without running `npm run build` first serves a page saying the web
app was not built.

## Quick start

### In the browser

```bash
nigel serve
```

`nigel serve` opens your browser at `127.0.0.1:5731`. On first run it asks four questions:
what the books are for, who they belong to, an optional password, and whether to start
with the demo, an empty ledger or books you already have. From there, the sidebar has
everything: import a statement, review what the rules didn't catch, browse the register,
run reports, and send invoices and documents. The desktop app opens on the same questions.

`nigel serve --no-open` prints the link instead of opening it, and `--port` picks another
port.

### In the terminal

```bash
nigel init                    # choose the data folder (or --profile personal)
nigel demo                    # optional: load the sample books
nigel                         # the interactive dashboard

nigel accounts add "BofA Checking" --type checking --institution "Bank of America"
nigel import statement.csv --account "BofA Checking"
nigel review                  # categorize what the rules didn't
nigel report pnl --year 2026
```

`nigel` on its own opens the terminal dashboard: the register, review, imports, reports,
clients and invoices, driven from the keyboard. The [walkthrough](docs/walkthrough.md) tours it with the demo books.

## The CLI

The CLI covers the books from the terminal and is built to be scripted. `nigel --help` is
always current, and [docs/commands.md](docs/commands.md) is the full reference, including the
dashboard's keys.

The jobs that run unattended never prompt, and read the database password from
`NIGEL_DB_PASSWORD` or `NIGEL_DB_PASSWORD_FILE`:

- `nigel backup`, see [Backups](docs/commands.md#backups)
- `nigel invoice schedule run`, see [Recurring schedules](docs/invoicing.md#running-it-from-cron-or-launchd)
- `nigel invoice remind run`, see [Payment reminders](docs/invoicing.md#payment-reminders)
- `nigel document sync`, see [Syncing responses](docs/invoicing.md#syncing-responses)

The repository includes [Claude skills](docs/skills.md) that write a new importer from a
sample file and suggest rules from a statement before you import it. New importers for
widely used formats are welcome; see [docs/importers.md](docs/importers.md).

## Configuration

Settings live in `~/.config/nigel/settings.json`. The data folder defaults to
`~/Documents/nigel/`; `nigel init --data-dir <path>` changes it, and `nigel load <path>`
switches between existing ones. `nigel status` shows the open books and a summary.

- `update_check: false` turns off the launch-time update check (once a day otherwise).
- Invoicing credentials (Stripe, Mailgun, Cloudflare R2) and the email envelope
  (`from_email`, `from_name`, `reply_to_email`, `contact_email`) live in `settings.json`
  or in matching `NIGEL_*` environment variables. See
  [Configuration](docs/invoicing.md#configuration).
- Documents add `r2_private_bucket`, `documents_base_url` and `document_response_url`.
  See [Documents › Configuration](docs/invoicing.md#configuration-1).
- `notify_email` (or `NIGEL_NOTIFY_EMAIL`) turns on operator notices.
- `server_public_url` is the one non-loopback address a shared `nigel serve` answers on.
  See [docs/api.md](docs/api.md) for the security model.

Per-book settings, such as the business name, the letterhead and the reminder switch and cadence, are
kept in the database, so they travel with the books.

## Feature flags

| Flag | Default | Description |
|------|---------|-------------|
| `gusto` | Yes | Gusto payroll XLSX importer and auto-categorization |
| `pdf` | Yes | PDF export via printpdf (built-in Helvetica, no font files needed) |
| `serve` | Yes | `nigel serve`: the web app and JSON API (axum and embedded assets) |

Build without Gusto, PDF and the web server:

```bash
cargo build --release --no-default-features
```

Features can be turned back on one at a time, for example
`--no-default-features --features serve`.

## Development

```bash
cargo build                                            # debug build
cargo test -- --test-threads=1                         # all tests, serially (the DB password is a process global)
cargo test --no-default-features -- --test-threads=1   # without gusto, pdf and serve
```

The web app lives in `web/` and needs Node 20.19 or newer (22 recommended):

```bash
cd web
npm ci
npm run build    # writes web/dist, which the binary embeds
npm test
```

`cargo build` works without Node and embeds a placeholder page. For the live dev loop
(Vite on :5173 in front of a running `nigel serve`), the component preview harness and
the theme and API conventions, see [web/README.md](web/README.md). The architecture is in
[docs/architecture.md](docs/architecture.md), and the rules the code keeps are in
[docs/design-constraints.md](docs/design-constraints.md).

## License

MIT. The name and icon are covered by the [trademark policy](TRADEMARK.md).
