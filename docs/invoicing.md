# Invoicing

Nigel bills clients end to end: draft an invoice, publish it as a static page and
PDF on Cloudflare R2, email it through Mailgun with a Stripe payment link, and
reconcile payments back into the books.

Invoicing is accounts-receivable only. Invoices and payments live in their own
tables (`clients`, `invoices`, `invoice_line_items`, `invoice_payments`) and never
touch the transaction register — record the bank deposit as a transaction the way
you would any other income.

Sending requires a build with the `pdf` feature (the default). Without it,
`nigel invoice send` stops at the render step — nothing is published or emailed,
because there is no PDF to upload or attach. `nigel invoice preview` is the
exception: without the feature it writes the HTML and says why there is no PDF,
rather than stopping.

## From the dashboard

Everything below is a terminal command, but the day-to-day half of it is on the
dashboard as well. Run `nigel` and press:

- `k` — **Clients.** The list, `a` to add one, `e` to edit the selected one.
  There is no delete: a client with invoices must not disappear from under them.
- `n` — **Invoices.** The list (number, status, client, total, balance, due) with
  `Enter` to open one and `a` — or `n`, if that is the mnemonic that comes to
  hand — to draft a new one. The actions live on the open
  invoice, not the list: `s` sends it, `p` records a payment against it, `v`
  voids it, and `d` deletes it when it is still an unsent draft — each with a
  confirmation, and each refused in the same words the CLI would use. `d` is
  advertised in the footer only for an invoice that can take it. The open
  invoice also lists its [payment reminders](#payment-reminders) — what has
  been sent and what is still to come — and `r` switches them off or on for
  that invoice.

The draft form takes a client, an issue date, an optional due date (prefilled
Net 30), a currency, and as many line items as you need — `Ins` (or `F2`) adds a
row below the one you are on, `Del` (or `F3`) removes it, `Enter` creates the
draft and `Esc` throws it away. It creates **drafts only**. Sending is a
separate, confirmed action on the invoice itself, so writing an invoice and
mailing it to a client are never one keystroke apart. A refusal appears under
the field it is about, in the words `nigel invoice new` would have used.

The list shows an invoice's status as of today, exactly as `nigel invoice list`
does: an invoice that crossed its due date since it was last written reads
`overdue` without waiting for a payment or a publish to touch it. The stored
status is the record of what happened to the invoice; nothing is written by
looking at it.

Sending from the dashboard blocks the terminal for the few seconds the three
network hops take. The screen says so while it waits, and keys pressed during
the wait are discarded rather than dismissing the result.

## Configuration

Secrets and endpoints resolve from the environment first, then from
`~/.config/nigel/settings.json`.

| settings.json key | Environment variable | Required for | Default |
|---|---|---|---|
| `stripe_secret_key` | `NIGEL_STRIPE_SECRET_KEY` | `send`, `sync` | — |
| `mailgun_api_key` | `NIGEL_MAILGUN_API_KEY` | `send` | — |
| `mailgun_domain` | `NIGEL_MAILGUN_DOMAIN` | `send` | — |
| `from_email` | `NIGEL_FROM_EMAIL` | `send` | — |
| `from_name` | `NIGEL_FROM_NAME` | — | the business name |
| `reply_to_email` | `NIGEL_REPLY_TO_EMAIL` | — | no Reply-To header |
| `contact_email` | `NIGEL_CONTACT_EMAIL` | — | `from_email` |
| `r2_account_id` | `NIGEL_R2_ACCOUNT_ID` | `send` | — |
| `r2_access_key` | `NIGEL_R2_ACCESS_KEY` | `send` | — |
| `r2_secret_key` | `NIGEL_R2_SECRET_KEY` | `send` | — |
| `r2_bucket` | `NIGEL_R2_BUCKET` | `send` | — |
| `public_base_url` | `NIGEL_PUBLIC_BASE_URL` | `send` | — |
| `notify_email` | `NIGEL_NOTIFY_EMAIL` | [operator notices](#operator-notices) | unset: no notices |

A missing value is reported by name, e.g.
`missing invoicing config: r2_bucket (set it in settings.json or the matching NIGEL_ env var)`.

`public_base_url` is checked at send time as well as required. An address
without an `http://` or `https://` scheme, or with no host after it (`https://:8787/i`,
`https://user@/i`), is refused by name before any Stripe link is created,
anything is uploaded or any email goes out — `billing.example.com` is the common
mistake and reads as a relative address in a client's inbox. A **scheme-relative**
address, `//billing.example.com/i`, is refused for the same reason and is the one
worth calling out on upgrade: it resolves in a browser that already has a
scheme, and a link in an email has no page to inherit one from. Put `https:` in
front of it.

Leading and trailing whitespace is trimmed before the address is used, so a
stray space or newline never reaches a published link; a value that is nothing
but whitespace counts as unset, so a blank `NIGEL_*` variable falls back to
`settings.json` rather than hiding it. A control character anywhere in the value —
a NUL, an escape, a C1 control, a line or paragraph separator — is refused by
name (`public_base_url may not contain control characters`), and that refusal
never quotes the value, in a terminal or over HTTP. The same trim and the same
refusal apply to `documents_base_url` and `document_response_url`.

The refusal quotes the offending value in a terminal, where it is being read by
whoever just typed the command; over HTTP it names the key and the defect only,
because no API response carries a configured setting's value. A `publicUrl` on
`GET /api/invoices/{number}` is likewise `null` when the base URL cannot produce
a working link — an absent address beats a broken one. An address whose path does not end in `/i` still
sends, with a notice: Nigel writes every object under the `i/` prefix, so a base
URL pointing at the bucket root produces links that 404. The same notice appears
as `invoicing.publicBaseUrlWarning` on `GET /api/status`.

Environment variables keep credentials out of the settings file. If you do store
them in `settings.json`, note that Nigel writes that file with owner-only
permissions on Unix, and always whole: a new file is written beside it and
renamed over it, so the file is never left truncated or half written. A
symlinked `settings.json` stays a symlink; the save replaces its target. Use Stripe test keys (`sk_test_…`) while trying things out.

```json
{
  "data_dir": "/home/you/Documents/nigel",
  "stripe_secret_key": "sk_test_...",
  "mailgun_api_key": "...",
  "mailgun_domain": "mg.example.com",
  "from_email": "billing@mg.example.com",
  "from_name": "Acme LLC",
  "reply_to_email": "sam@example.com",
  "contact_email": "accounts@example.com",
  "r2_account_id": "...",
  "r2_access_key": "...",
  "r2_secret_key": "...",
  "r2_bucket": "billing",
  "public_base_url": "https://billing.example.com/i"
}
```

### The letterhead

Who the invoice is *from* is not a secret and not an endpoint, so it lives in the
books rather than in `settings.json` — five `metadata` keys in the database,
edited from either front end:

| Metadata key | What it is |
|---|---|
| `company_name` | Your business name. The From block's first line, the PDF's wordmark and document title, and the name `/api/status` reports |
| `company_address` | Your address, one line per line |
| `company_phone` | Your phone. Printed as `ph. 619.555.0123` |
| `company_logo` | A PNG or JPEG as a `data:` URI |
| `payment_instructions` | Your own text about how to pay — see below |

```bash
nigel                          # dashboard -> p (Settings)
nigel serve                    # web UI -> Settings
```

The TUI's fields are single-line, so the address and the payment instructions
take `\n` as a two-character escape and store real newlines; reopening a field
shows the escape again. The web UI gives both a textarea and needs no escape.
The logo field takes a **path to an image file** in the terminal and a file
picker in the browser; either way the bytes are read, checked and stored as a
`data:` URI, so the image is part of the books and moves with them.

A logo must be a **PNG or a JPEG** and at most **128 KiB**. Nothing else is
accepted: a stored logo is base64-inflated by a third into every preview page,
SVG cannot be embedded in the PDF at all, and a file whose extension disagrees
with its bytes is refused rather than mislabelled into somebody's inbox. A
refusal names the problem and leaves the stored value alone.

**The logo is published beside the page.** `invoice send` uploads the image as
its own object next to the invoice, and the published page points at it with an
absolute URL — one cached object serves every invoice, rather than each
published page carrying the bytes inline.

The stored value stays the `data:` URI. `company_logo` is the one source of
truth and `parse_logo` the one validation path; the publisher derives the bytes
from it. What is published is **one object per distinct image**, named after its
own content — `i/logo-1a2b3c4d.png` under your `public_base_url` — not a copy per
invoice, because it is your own mark, it carries no client data, and a mail
client fetches it once and caches it across every invoice you send. It is
uploaded only when the bytes or the address differ from what is already up
there; a content hash and that URL are recorded in the `published_logo` metadata
key, so a send that changes nothing uploads nothing.

**Published logo objects are never overwritten and never deleted.** Because the
name is the content, changing your logo writes a *new* object and leaves the old
one exactly where it is — so an invoice you sent last year still shows the mark
it was sent with. A document cannot change after it has been delivered, and a
page whose logo silently became your new brand would be a change to a document
somebody has already filed. The cost is that old logo objects accumulate in the
bucket, one per rebrand and at most 128 KiB each; they are load-bearing for the
pages that point at them, so Nigel does not clean them up. Delete one only if you
are certain no delivered invoice references it.

Changing the logo in Settings takes effect on the *next* document published;
**clearing** it clears the record too, so documents published afterwards carry no
mark, while the objects behind already-delivered pages stay put.

**A logo that cannot be published never fails a send.** If the upload is
refused, that page falls back to carrying the image inline exactly as a preview
does — still a self-contained document, just one Gmail will strip — and the
send reports a warning beside the address the invoice went to. The invoice is
published, emailed and marked sent either way.

`invoice preview` keeps the `data:` URI, deliberately: preview makes no network
call and needs no invoicing configuration, and a preview that pointed at a
hosted object would render as a broken image on a machine that has never sent
anything. It is the third difference between a previewed and a published page,
beside the Pay placeholder on an unsent draft and the absent PDF in a build
without the `pdf` feature.

A voided invoice's replacement page keeps the letterhead, pointing at the object
your last send published — the notice is still your page, and an invoice that was
wearing a letterhead a moment ago should not lose it on the way to saying it is
cancelled. It shows no image at all on an installation that never published one,
or when the recorded address is not under your current `public_base_url` (you
moved buckets), so the notice can never carry a broken link.

`payment_instructions` is your text, printed under the foot rule on **both**
documents, one line per line, with a `Payment` heading. Set it to your bank
details, or to "Checks payable to …", or leave it unset — an installation that
takes no bank transfers prints nothing at all, no heading and no block. Nigel
never writes a sentence about how to pay you.

Leaving it unset is a decision, so it is one you make rather than one you
discover. `nigel invoice preview` and `nigel invoice send` print a single line on
stderr when a document would go out with no way to pay on it:

```
notice: no payment_instructions are set, so neither document says how to pay — set them in Settings, or leave them unset deliberately
```

Nothing is blocked and nothing is invented; say what you want in Settings, or
carry on. The notice is silent once instructions are set, and silent for a custom
`templates/invoice.html` — that page is yours, it may say whatever it likes about
paying, and Nigel cannot read it.

**Upgrading.** Earlier versions hardcoded a bank-transfer paragraph on the stock
page. If your books have already sent invoices and you have a `contact_email` or
`from_email` configured, the upgrade writes that sentence into
`payment_instructions` for you, so nothing your clients were reading disappears.
It is ordinary text from that moment on: edit it, or clear it. Books that have
never sent an invoice, and books where the key is already set, are left alone.

## Clients

```bash
nigel client add "Acme Co" --email ap@acme.test --address "1 Main St, Portland OR"
nigel client list
```

`--email` is optional at creation, but an invoice cannot be sent to a client
without one. `nigel client list` prints the client IDs that `invoice new` takes.

### Who receives an invoice

A client holds a **list** of contacts, each an email address with an optional
name and title. Exactly one of them is the **billing contact**: that address is
the invoice's `To`, the one `nigel client list` shows, and the one the published
page prints. Every other contact is copied — `Cc` on the same message.

```bash
nigel client edit 1 --contact "ap@acme.test:Ada Payne:AP Manager" \
                    --contact "dana@acme.test:Dana Chen:Design Lead"
nigel client show 1
```

`--contact "email[:name[:title]]"` is repeatable and **replaces the whole
list** — the same whole-list shape `invoice new --item "desc:qty:unit"` has,
split the same way, so a title containing a colon keeps its remainder. The
first one given is the billing recipient.

`--email` and `--contact` cannot be used together: one sets a single field and
the other replaces the collection, so applying both would make the order they
were applied in visible. `--email` on its own still means what it always did —
set the billing address, leave the other contacts alone.

An address is not shape-checked, on any surface: `nigel client add --email`
never has, and a form that refused what the CLI accepts would make the two
disagree about what a client is. What *is* refused is a blank address, the same
address twice on one client (case-insensitively — a cc that is also the `To` is
a duplicate delivery, not a second recipient), two billing contacts, and a line
break in any field, because these strings become mail headers.

A refusal writes nothing at all. Adding a client and its contacts is one
transaction, and so is editing one: a contact list that is turned down leaves
no client row behind and no half-applied rename.

The one exception is `nigel invoice import`, which takes what the source
database has: an address carrying a character a mail header may not is copied
verbatim, counted, and reported at the end of the run, exactly as an
unparseable date is. Refusing it would abort a whole migration over a value
nobody can correct until it has been imported. A send to that client refuses
later, by name.

**Everyone on the list receives the same document and can pay it.** One render,
one message: the identical text body and the identical PDF go to the `To` and
every `Cc`, `Pay now` link included, and the published page at
`public_base_url/i/{token}/` is the same page for all of them. That is
deliberate — a second, button-less render for the cc list would create an
artifact that is not what was published, and it would achieve nothing, because
the token URL is forwardable by design. If only one person should be able to
pay, give the client only one contact.

The published page names the **billing contact only**. It is a static object on
a public URL, and printing an organisation's whole contact list onto it would
publish internal addresses to anyone the link reaches.

A name is required and must be unique: an empty one and a name another client
already has are both refused, on `client add` and on a `client edit` that
renames. Renaming a client to the name it already has is not a collision.

That rule lives in the data layer (`add_client`/`update_client`), not in the
schema: `clients.name` carries no `UNIQUE` index, matching `accounts.name` and
`categories.name`. Two requests racing each other in the web UI can therefore
both pass the check and both insert; the result is two clients with one name,
which nothing resolves by name and which you can fix by renaming one on the
clients screen. The InvoiceShelf import deliberately does not apply the rule at
all — it copies your old customer list as it stands.

### Inspecting and editing a client

```bash
nigel client show 1
nigel client edit 1 --email billing@acme.test
nigel client edit 1 --name "Acme Corporation" --address "500 Market St"
```

`client show` prints the client's details, every invoice it has ever had (newest
number first) and the balance still open against it — void and fully paid
invoices contribute nothing.

`client edit` takes `--name`, `--email`, `--address`, `--notes` and
`--contact`; the flags you leave off are left alone, and passing none at all is
an error rather than a silent no-op. A blank `--name` is refused, since the column is required. `--notes` is
internal and never appears on an invoice.

Edits take effect on the **next** send. Published pages are static snapshots on
R2, so a corrected address reaches the client when the invoice is next sent —
including a re-send of the same invoice, which overwrites the same URL. Emails
already delivered keep the old details.

### Deleting a client

```bash
nigel client delete 1
nigel client delete 1 --yes        # skip the confirmation
```

Refused while **any** invoice bills the client, of any status:

```
Cannot delete: client has 8 invoices
Run `nigel client show 1` to see them.
```

Void and fully paid invoices count too. Each one names the client on a page
that has already been sent, and an invoice whose client row is gone is a state
nothing in Nigel is allowed to create. For a client you have finished with but
have billed, archive is the operation you want.

Delete asks first. Without a terminal and without `--yes` it refuses rather
than guessing, exactly as `invoice void` does.

### Archiving a client

```bash
nigel client archive 7             # Archived client 7: Globex
nigel client unarchive 7           # Restored client 7: Globex
nigel client list                  # active clients only
nigel client list --all            # with the archived ones, and the date
```

Archiving is **not** deletion. It writes one timestamp on the client row and
touches nothing else: every invoice, payment and history row stays exactly
where it was, and no figure anywhere changes. An archived client keeps
appearing wherever its invoices do — the invoice list, the A/R aging report,
every total.

What archiving does is take the client out of the working list. It is hidden
from `nigel client list`, from the dashboard's Clients screen (`A` shows them
again) and from `GET /api/clients`, and a **new invoice for an archived client
is refused**:

```
client 'Globex' is archived — unarchive it before invoicing
```

Unarchiving is one command and makes the client invoiceable again. There is no
confirmation on either, because both are reversible in a keystroke.

## Creating an invoice

```bash
nigel invoice new --client 1 --issue 2026-08-04 --due 2026-09-03 \
  --item "Consulting:10:150" \
  --item "Hosting:1:45"
```

- `--item "desc:qty:unit"` is repeatable; at least one is required. The line total
  is `qty × unit`, and the invoice total is the sum of the lines. Descriptions
  cannot contain a colon.
- `--due` is optional. An invoice with no due date never goes overdue — no date
  was promised — though the aging report still ages it from its issue date, so
  it appears in a bucket without ever being called late.
- `--currency` defaults to `USD` and must be a 3-letter code; it is stored
  uppercase.
- `--notes` and `--terms` are free text, e.g.
  `--notes "Thanks for the work this quarter."` and
  `--terms "Net 30. Late payments accrue 1.5% monthly."`. Both render under
  their own headings on the invoice page and on the PDF, and are omitted
  entirely when unset.
- Numbers are assigned sequentially, starting at 1248, and are not reused.

New invoices are drafts. Nothing has been rendered, uploaded, or emailed yet.

```bash
nigel invoice list            # number, status, client, total, due date
nigel invoice show 1248       # line items, amount paid, balance, payment link
```

## Duplicating an invoice

```bash
nigel invoice duplicate 1248                      # issued today
nigel invoice duplicate 1248 --issue 2026-09-01   # issued on a given day
```

A duplicate is a fresh draft with a new number and a new token. It copies the
client, the currency, the notes, the terms and every line item. It copies
nothing about what happened to the source: no published date, no void date, no
Stripe payment link.

**The term travels, the dates do not.** A source with a due date fourteen days
after its issue date duplicates as a draft due fourteen days after *its* issue
date — a Net-14 invoice stays Net-14 in September. A source with no due date
yields a draft with none, which never goes overdue.

Any invoice duplicates, whatever state it is in — draft, sent, paid or void.
Duplication reads a shape, not a status, and last quarter's paid invoice is the
most useful thing to copy. The one refusal is an archived client: the new draft
goes through the same guard `nigel invoice new` does, and says so.

| Source | Duplicate |
| --- | --- |
| any state, active client | a fresh draft under the next number |
| archived client | refused — unarchive the client first |

The TUI's invoice detail offers `c=duplicate` and lands on the new draft. In the
browser, **Duplicate** sits in the invoice actions and navigates to the copy.

## Previewing

```bash
nigel invoice preview 1248
nigel invoice preview 1248 --output-dir ~/Desktop
```

Preview renders exactly what `send` would publish — the same HTML page, the same
PDF — to local files, and prints where they landed:

```
Wrote /home/you/Documents/nigel/previews/invoice-1248.html
Wrote /home/you/Documents/nigel/previews/invoice-1248.pdf
```

| | Path |
|---|---|
| Default | `<data_dir>/previews/invoice-<number>.html` and `.pdf` |
| `--output-dir DIR` | `DIR/invoice-<number>.html` and `.pdf` |

The filenames carry no date. An exported report is a period snapshot you keep
beside its neighbours; a preview is a scratch view of one invoice, so
re-previewing after an edit overwrites in place and a browser reload shows the
new render. The default directory is created 0700 and every file 0600, the same
handling `nigel report` gives an export; a directory you name yourself is not
re-permissioned.

The Pay button is the only thing that can differ from what a client receives:

| Invoice state | Preview renders |
|---|---|
| Has a Stripe payment link, not void | The real link, exactly as sent |
| No link yet, not void | An inert placeholder where the button will go |
| Void | Nothing — even if the invoice still carries a live link |

A void invoice previews rather than refusing, with
`notice: invoice #1248 is void — this preview is for reference only.` on stderr.
Looking at what you cancelled is legitimate; offering a working payment link for
it is not, which is why the button is dropped even when the Stripe URL is still
in the row.

Preview is the one invoicing command that works on a fresh install: it needs no
Stripe, R2, or Mailgun configuration and makes no network call. The stock page
prints no contact line at all, so an unconfigured install previews cleanly. A
custom template that uses `{{CONTACT}}` with neither `contact_email` nor
`from_email` set renders `(contact_email not configured)` and the command says so
on stderr — the page is still complete enough to check the figures and the
layout.

In a build without the `pdf` feature the HTML is written, no PDF is, and the exit
status is still 0:

```
Wrote /home/you/Documents/nigel/previews/invoice-1248.html
notice: PDF export requires the 'pdf' feature — build with `cargo build --features pdf`
```

A PDF left over from an earlier `pdf`-enabled run is left alone rather than
deleted — it may have been kept deliberately, and the notice already explains why
it was not refreshed.

## Editing a draft invoice

```bash
nigel invoice edit 1248 --due 2026-09-30
nigel invoice edit 1248 --item "Discovery:1:2000" --item "Build:40:150"
nigel invoice edit 1248 --currency EUR --terms "Net 15"
nigel invoice edit 1248 --clear-due
```

| Flag | Effect |
|---|---|
| `--issue <YYYY-MM-DD>` | New issue date |
| `--due <YYYY-MM-DD>` | New due date |
| `--clear-due` | Remove the due date, so the invoice never goes overdue |
| `--currency <CODE>` | New 3-letter currency code, stored uppercase |
| `--notes <s>` | Replace the notes |
| `--terms <s>` | Replace the terms |
| `--item "desc:qty:unit"` | **Replaces every line item**, repeatable |

`--item` is all or nothing: leave it off and the existing lines stand, supply it
and the whole set is rewritten and the subtotal and total recomputed. There is no
way to leave an invoice with no lines. Passing no flags at all is an error.

Editing is **draft only**. A published invoice answers
`Invoice #1248 has already been sent and cannot be edited. Void it and issue a new
one.`, and a void one answers `Invoice #1248 is void and cannot be edited.` An
invoice with any payment recorded against it is also refused, whatever its status
— the client has settled against those figures, and restating them under a
recorded payment would misdescribe what was paid. That is also why a currency
change after a payment is unreachable.

If the edit moves the total or the currency on an invoice that already carried a
Stripe payment link — which happens when a send failed after the link was created
— the link is cleared, and the next `send` makes a fresh one at the right amount.

## Voiding an invoice

```bash
nigel invoice void 1248
nigel invoice void 1248 --yes
```

Void cancels an invoice. On a terminal it names the invoice and asks
`Void it? [y/N]`; anything but `y` prints `Aborted.` and changes nothing. Without
a terminal, `--yes` is required — a script gets a refusal rather than a silently
cancelled invoice.

A voided invoice leaves the aging buckets and stops being polled for Stripe
payments, but stays in `invoice list` with status `void`, and its number is never
reused. Void is terminal: there is no unvoid, and a void invoice refuses send,
pay, and edit. An invoice with payments recorded against it cannot be voided —
cancel the money side by recording the offsetting movement in the transaction
register, which is where cash actually lives.

### What void takes down

A cancelled invoice with a live payment link is the one way voiding can cost you
money: a client who pays through it pays into an invoice `sync` no longer polls,
so the payment goes unrecorded. Void therefore tears down what the invoice put
out in the world, in this order and always **after** the cancellation is
committed:

1. **The Stripe payment link** is deactivated (`active=false`; Stripe has no
   delete for payment links). The URL keeps resolving and stops taking money.
2. **The published page** is replaced with a short "This invoice has been
   voided" notice. The PDF beside it is left alone and the address keeps
   working — the document the client was sent is still the document they were
   sent.

Neither of those can fail the void. The invoice is cancelled in your books
whatever Stripe and R2 answer; a failure prints a warning naming what is still
live, with the payment link's own URL so you can deactivate it by hand.

What runs depends on what is configured, and nothing is required — void is the
one invoicing command that works on an installation with no keys at all:

| The invoice has | Configured | What void does |
| --- | --- | --- |
| no payment link | anything | nothing, silently |
| a payment link | `stripe_secret_key` | deactivates it; a failure warns and prints the URL |
| a payment link | no Stripe key | warns and prints the URL — the link is live either way |
| nothing published | anything | nothing, silently |
| a published page | the four `r2_*` keys and `public_base_url` | replaces the page; a failure warns |
| a published page | R2 incomplete or unset | warns: the page stays live and still offers to take payment |

So voiding an ordinary draft says nothing beyond `Voided invoice #1248.`, and
every extra line you do see names something that is still out there. The same
sentences appear in the dashboard's invoice screen and on the void response in
the web UI.

## Deleting a draft entered by mistake

```bash
nigel invoice delete 1252
nigel invoice delete 1252 --yes    # skip the confirmation
```

Void is a statement — it writes `voided_at`, deactivates the payment link and
republishes the page as a voided notice, precisely so a URL a client filed still
resolves to something honest. A draft created by mistake — the wrong client, a
mis-keyed command run twice, a test row on real books — has published nothing
and told nobody, and deserves to leave without a tombstone. That is what delete
is for; it is the same distinction as `client delete` against `client archive`.

**Only a draft that was never sent and has no payments can be deleted.**
Everything else refuses, in one sentence:

```
Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted
Run `nigel invoice void 1252` to cancel it instead.
```

The line under the refusal names only something that would actually work. Void
is suggested when `nigel invoice void` would accept the invoice; an invoice with
payments refuses void too, so it is told what is true of it instead — `A payment
has been recorded against it, so it stays on the books.` — and an already-void
invoice is told nothing, because there is nothing left to do to it. The browser
branches the same way, on the `status` and `canVoid` the 409 carries.

| The invoice | Delete |
| --- | --- |
| a draft, never published, no payments | removes it and its line items |
| sent, partial, overdue or paid | refused — its URL and its emailed PDF are already in somebody's hands |
| void | refused — it is a record that something happened |
| a draft with any payment against it | refused — money arrived against those figures |
| a draft a schedule generated | refused — the run row is the record of what that period billed |

The guard lives in the data layer beside `ensure_editable` and `ensure_voidable`,
so a caller reaching `delete_invoice` directly cannot get past it, and the same
sentence is what the CLI prints, the dashboard puts on its status line and the
API answers as a `409` with `details.reason = "not_deletable"`.

An invoice a [recurring schedule](#recurring-schedules) generated refuses for
its own reason, `from_schedule`, naming the schedule in the sentence: the run
row recording which period it billed points at it, and that row is the
provenance `nigel invoice schedule show` prints. Void it instead.

The invoice and its line items go in one transaction. Payments are not cascaded:
the guard means a deletable invoice has none, and the delete re-asserts it. The
test is whether a payment row **exists**, not what the rows add up to — a row of
`0.00`, or two that cancel out, is still a payment somebody recorded, and a
summed test would call such an invoice deletable everywhere the button is drawn
and then refuse it at the write.

Delete asks first. On a terminal it names the invoice and asks
`Delete it? [y/N]`; anything but `y` prints `Aborted.` and changes nothing.
Without a terminal, `--yes` is required, exactly as `invoice void` and
`client delete` are.

### The number is not reused

`next_invoice_number` stays where it is. Deleting the newest draft leaves a gap
in the sequence, and that is the intended outcome:

```
$ nigel invoice delete 1252 --yes
Deleted invoice #1252.
Invoice numbers are not reused — the next draft will be #1253.
```

A gap in a numbering sequence is normal and auditable. Handing #1252 out again
is not: the number may already have been quoted in an email, exported to a
spreadsheet, or referenced in a ledger somewhere Nigel cannot see, and two
different invoices sharing one number is a problem that surfaces months later
with no way to tell which was meant.

## Sending

```bash
nigel invoice send 1248
nigel invoice send 1248 --message "Thanks for a great month."   # this send's greeting
nigel invoice send 1248 --no-message                            # no greeting
nigel invoice send 1248 --yes        # skip the confirmation (and the files)
```

**It asks first.** Before anything is created, uploaded or emailed, Nigel
renders the invoice through the same seam `send` publishes through, writes the
same two files `nigel invoice preview` writes, prints the email that will go
out, states who it is going to and for how much, and waits:

```
Invoice #1248 — Acme Co, $1,850.00 USD, issued 2026-08-04. To ap@acme.test.
Wrote /home/you/Documents/nigel/previews/invoice-1248.html
Wrote /home/you/Documents/nigel/previews/invoice-1248.pdf
------------------------------------------------------------
To: ap@acme.test
Subject: Invoice #1248 from Initech
Attachments: invoice.pdf

Thanks for a great month.

Invoice #1248 from Initech
…
Pay now: [link created when sent]
…
------------------------------------------------------------
[link created when sent] stands in for a link the send creates.
Sending creates a Stripe payment link, publishes the page and PDF to
billing.example.com, and emails ap@acme.test. This cannot be undone.
Send it? [y/N]
```

Anything but `y` prints `Aborted.` and exits 0 — `void`'s behaviour, and
`--yes` skips the prompt exactly as it does there. `--yes` also writes no
files: a scripted send has nobody to look at them, and leaving artifacts behind
on every run is litter. It still prints the email preview. The **render still
happens** either way, so a broken custom template is caught before any gateway
is called.

A non-TTY without `--yes` is refused — `Refusing to send invoice #1248 without
confirmation. Pass --yes.` — before the summary is printed and before anything
is written.

One command does the whole publish:

1. Creates a Stripe Payment Link for the invoice total, if the invoice does not
   already have one. Resending reuses the existing link, so a client who bookmarked
   it can still pay.
2. Renders the invoice to HTML and PDF — the same `render_invoice` seam
   `nigel invoice preview` writes locally, so a preview cannot disagree with
   what is published.
3. Uploads the letterhead logo to `i/logo-<hash>.png` if that exact image is not
   already up there, then both documents to `i/{token}/index.html` and
   `i/{token}/invoice.pdf`, where `token` is the invoice's random 16-character
   identifier. The logo goes up only after the render has succeeded, so a broken
   template costs nothing; a logo the upload refuses is a warning, never a failed
   send. The address Nigel hands out names the `index.html` object itself — see
   "Hosting" below.
4. Emails the client through Mailgun — a **plain-text body**, PDF attached,
   subject `Invoice #1248 from Acme LLC`, or plain `Invoice #1248` when no
   business name is set. The body opens with the [greeting](#the-email-greeting)
   when the send has one, then that same subject line, then carries the
   metadata rows, the line items and the money lines the page and the PDF draw
   — built from the same figures, so the three cannot disagree — a
   `Pay now:` line with the published page's URL, the notes, terms and payment
   instructions when they are set, and a closing sentence naming the PDF. There
   is no HTML part at all: mail clients render a full web page badly, and the
   page itself is one click away. The name comes from the same setting the
   dashboard's settings screen edits. The From carries a display name and, when
   one is configured, a Reply-To — see "Who the email is from" below.
5. Marks the invoice published, which moves it from `draft` to `sent` (or straight
   to `overdue` if its due date has already passed), and records the greeting
   the email carried.

If any step fails the invoice stays a draft and no email goes out, so a failed
send is safe to retry. The command prints the public URL on success:
`Sent invoice #1248: https://billing.example.com/i/aBc123.../index.html`.

The published page shows your letterhead, the invoice metadata, who it is for,
the line items, the money block, a Pay button linking to Stripe, and — under the
foot rule — the notes, the terms and whatever `payment_instructions` says. It
carries no contact line unless a custom template asks for one with
`{{CONTACT}}`.

### The email greeting

A greeting is your own opening paragraph for the email: plain text, at most
2,000 characters, trimmed. It is the first paragraph of an invoice email, above
the subject line. In a document email it replaces the `Hello {name},` line.
It goes in the email body only — never on the published page or in the PDF.

A greeting can name placeholders, written `${name}`, which each email fills in
for its own recipient:

| Placeholder | Invoice | Document | Filled with |
|---|---|---|---|
| `${firstName}` | yes | yes | the first word of the recipient's name; the client's name when the contact has none |
| `${fullName}` | yes | yes | the recipient's name; the client's name when the contact has none |
| `${clientName}` | yes | yes | the client's name |
| `${companyName}` | yes | yes | your company name |
| `${invoiceNumber}` | yes | | the invoice number |
| `${amountDue}` | yes | | the balance still owed, with its currency |
| `${dueDate}` | yes | | the due date, empty when there is none |
| `${documentTitle}` | | yes | the document's title |

A placeholder from the table with nothing to fill it — `${dueDate}` on an
invoice with no due date — becomes empty text. A greeting that names any other
placeholder, or opens one with `${` and never closes it (`Hi ${firstName,`),
is refused, both when it is saved as a default and when it is sent, so a typo
never reaches a client as literal text. The recorded greeting keeps
its placeholders as written. Payment reminders have a greeting of their own,
with two more placeholders — see [the reminder email](#the-email).

Each kind has a default, empty until you set one: **Invoice email greeting** and
**Document email greeting** in the web UI's Settings, stored as the
`invoice_email_greeting` and `document_email_greeting` metadata keys. Every send
starts from the default and can change it:

| How the send is asked | What the email carries |
|---|---|
| no greeting given | the saved default, or none when it is empty |
| `--message "…"` (or the dialog's text) | exactly that text, trimmed |
| `--no-message` (or an emptied dialog box) | no greeting |

`--message` and `--no-message` cannot be combined. A greeting over the limit is
refused before anything is created, uploaded or emailed. A scheduled run's
autosends and a send from the dashboard always carry the saved invoice default.
When that saved default is invalid, a scheduled run still drafts each invoice
it is due to generate but sends none of them, and its report names the greeting
in Settings as what to fix.

The greeting that was sent is recorded — on the invoice for its most recent
send, and on the document version — and `nigel invoice show` and
`nigel document show` print it.

**The preview.** Both sends print the email they will deliver before the
confirmation prompt: the recipients, the subject, the attachments and the whole
plain-text body, built by the same functions the send uses. A link that only
exists once the send has run — the invoice's published page, each document
recipient's personal page — is printed as `[link created when sent]`. The web
UI's send dialogs show the same preview from `POST
/api/invoices/{number}/email-preview` and `POST /api/documents/{id}/email-preview`,
which publish, charge and email nothing.

### The email sign-off

One sign-off closes every email a client receives from Nigel: the invoice
email, each document email (the request to review or sign, and the signed copy
that follows, and every email to a [CC](#ccs), including the ones saying it was
declined or withdrawn), and every payment reminder. It is **Email sign-off** in the web
UI's Settings → Letterhead, stored as the `email_sign_off` metadata key, with
the greeting's limits: plain text, at most 2,000 characters, trimmed. It goes
after the email's last line, with a blank line before it:

```
…
The invoice is also attached as a PDF.

Thanks,
Initech
```

It belongs to the books, not to a send: there is no per-send override. Empty,
the default, adds nothing, so every email reads exactly as it does without the
setting. Its only placeholder is `${companyName}`, since one sign-off closes
every email alike. Any other placeholder, or one opened with `${` and never
closed, is refused when it is saved; a saved value that fails that check
refuses an invoice or document send, and a reminder run, before anything goes
out. A signed-copy email, or a CC's email that a document was declined or
withdrawn, goes without it, since what it reports is already recorded, and a
warning says so once an email has gone. The send previews print the
sign-off too.

### Who the email is from

Four settings decide what a client sees at the top of the message, and they are
four different jobs:

| Setting | What it is |
|---|---|
| `from_email` | the address Mailgun sends from |
| `from_name` | the display name beside it; unset means the business name |
| `reply_to_email` | the `Reply-To`; unset means the message carries no such header |
| `contact_email` | what `{{CONTACT}}` prints, for a custom template that uses it |

```
From: Acme LLC <billing@mg.example.com>
Reply-To: sam@example.com
To: ap@acme.test
Subject: Invoice #1248 from Acme LLC
```

`from_email` should be on `mailgun_domain`. When it is not, the send reports a
warning and goes ahead: a Mailgun domain of `mg.example.com` sending for
`billing@example.com` is a common, deliverable setup, and only your Mailgun
account knows which senders it has verified. The warning appears on stderr from
the CLI, on the status line in the dashboard, and as `configWarnings` on the
send response. The reply-to is not checked at all — Mailgun constrains what a
message is sent *from*, not where a human replies to it.

`from_email` must be a **bare address**. Putting the display name in it —
`Acme LLC <billing@mg.example.com>`, which is how you would have had to do it
before `from_name` existed — is refused, because the name goes in `from_name`
now and composing both would produce a header Mailgun rejects.

A display name containing a comma or a quote is encoded for you
(`"Carter, Sam" <billing@mg.example.com>`); you never quote it yourself. A
control character in `from_email`, `from_name`, the business name or
`reply_to_email` is refused by naming where it came from, and the send stops
before any network call: a header carrying a newline can add recipients nobody
chose.

### From the web UI

`nigel serve` sends the same five steps through
`POST /api/invoices/{number}/send`, with two differences worth knowing.

**It asks first, and the asking is enforced.** The request body must carry
`{"confirm": true}`; without it the server answers `400` and sends nothing. A
confirm dialog on a screen is a convention the next screen can forget, so the
flag makes the dialog the only way to reach the endpoint.

**It shows the document.** The dialog frames the rendered invoice page above
the confirm button — the same bytes the send will publish, fetched through the
preview route, which constructs no gateway and creates no Stripe link. The PDF
is offered as a download beside it. A build that cannot render a PDF says so
and refuses the send up front, because the PDF is attached to the email; the
page still renders. A broken custom template arrives as a sentence naming the
path, not as an error envelope drawn inside the frame.

**It says which step failed.** Where the CLI prints one error, the response
names the step (`config`, `load`, `precheck`, `payment_link`, `render`,
`publish`, `email`, `record`), the service behind it, the steps that did
complete, and — the one that matters — whether the email had already gone out.
Everything before the email is safe to retry; a failure at `record` after it is
not, because the client already has the invoice. Nothing retries automatically.
A completed send answers with the same trace, so a screen can say what happened
rather than just "done".

Every outbound call is bounded (10s to connect, 30s in total, each), which
`nigel invoice send` benefits from too: before that, a connection that was
accepted and never answered hung the terminal. A send makes five of them — two
to Stripe, two to R2, one to Mailgun — so the slowest possible send is about
150 seconds rather than forever.

## Email templates

Every email a client receives from Nigel has a subject and a body you can
rewrite: Settings → Emails in the web UI, or `nigel email`. Each starts as
Nigel's own wording. Only an email you change is stored, as the
`email_template.<key>.subject` and `email_template.<key>.body` metadata keys;
an email with nothing saved goes out in the built-in wording.

| Email | Key | Sent when |
|---|---|---|
| Invoice | `invoice` | An invoice is sent, by hand or by a schedule |
| Payment reminder | `reminder` | A reminder run reaches an unpaid invoice, before or after its due date |
| Document to the signer | `document-signer` | A document is sent to its signer |
| Document to a collaborator | `document-collaborator` | A document is sent to a collaborator for review |
| Document to someone copied | `document-cc` | A document is sent, to each [CC](#ccs) |
| Declined, to someone copied | `cc-declined` | The signer declines |
| Withdrawn, to someone copied | `cc-withdrawn` | You withdraw a sent document |
| Signed copy | `signed` | The document is fully signed |

A payment reminder is one email for every stage. `${dueStatus}` reads "due in
3 days", "due today" or "2 days overdue", and `${dueSummary}` is the built-in
sentence for the stage the invoice is at, so one template covers a heads-up
before the due date and a nudge after it.

### Template placeholders

A template is plain text with `${name}` placeholders, under the same rules as
the greetings: an unknown placeholder, or a `${` never closed, is refused. A
subject is one line of at most 200 characters, with no tab or other control
character; a body holds at most 10,000. Every email takes these:

| Placeholder | Fills with |
|---|---|
| `${greeting}` | The greeting from Letterhead. An invoice or reminder with no greeting set gets nothing; a document to a signer or collaborator gets "Hello" and their name; a CC always gets "Hello" and their name |
| `${signOff}` | The email sign-off from Letterhead, or nothing |
| `${firstName}`, `${fullName}` | The recipient's name, or the client's name when the contact has none |
| `${clientName}` | The client's name |
| `${companyName}` | Your business name from Letterhead |

And each its own. **Bold** marks the one the body must include: the link the
email exists to deliver. A template without it is refused.

| Email | Its placeholders |
|---|---|
| Invoice | `${invoiceNumber}`, `${amountDue}`, `${dueDate}`, `${subject}`, `${invoiceDetails}`, `${lineItems}`, `${totals}`, `${notes}`, `${terms}`, `${paymentInstructions}`, **`${payLink}`** |
| Payment reminder | `${invoiceNumber}`, `${amountDue}`, `${dueDate}`, `${daysOverdue}`, `${dueStatus}`, `${dueSummary}`, **`${payLink}`** |
| Document to the signer | `${documentTitle}`, `${version}`, `${ccLine}`, **`${signingLink}`** |
| Document to a collaborator | `${documentTitle}`, `${version}`, `${ccLine}`, **`${reviewLink}`** |
| Document to someone copied | `${documentTitle}`, `${version}`, `${signerName}`, `${ccLine}`, **`${ccLink}`** |
| Declined / Withdrawn, to someone copied | `${documentTitle}`, `${version}`, `${ccLink}` |
| Signed copy | `${documentTitle}`, `${version}`, `${attached}`, `${signedBy}`, `${documentLink}` |

`${greeting}`, `${signOff}`, `${subject}` and the blocks that run to several
lines (`${invoiceDetails}`, `${lineItems}`, `${totals}`, `${notes}`, `${terms}`,
`${paymentInstructions}`, `${ccLine}`, `${signedBy}`) belong in the body only.
A paragraph is left out when every placeholder in it comes out empty and it
has no other words, except a label at its start: up to three words ending in
a colon (`:`), with no other colon, before every placeholder.
`Notes:\n${notes}` and `Payment terms: ${terms}` disappear from an invoice
with neither. Any other words keep the paragraph, with only the empty
placeholders taken out: `Late fees of 1.5% apply. ${notes}` keeps its
sentence, and so do `Late fees apply after 30 days:\n${terms}` (more than
three words) and `${greeting}\nHere is a summary:` (the words come after a
placeholder). A line made only of empty placeholders is left out of a
paragraph that stays. A subject that fills to
nothing is replaced by the built-in subject, and the send says so.
Attachments, such as the PDF, are added by Nigel, not the template.

The built-in payment reminder, as a template:

```
Subject: Reminder: invoice ${invoiceNumber}

${greeting}

${dueSummary}

Amount outstanding: ${amountDue}

Pay now: ${payLink}

If you've already paid, please ignore this.

${signOff}
```

### Previewing and testing

Settings → Emails lists every email as Default, Edited or Needs attention.
Editing one shows its placeholders and a preview, rebuilt as you type, filled
from a sample client (Cedar Systems) with your own letterhead; the payment
reminder previews both stages, three days before the due date and three days
overdue. **Send me a test** emails that sample to you alone — your
own address when signed in to a shared server, `notify_email` otherwise — with `[Test]` before the subject and a line saying no
client received it; with no address or no mail configured it is refused.
**Reset to default** deletes the saved wording. Only an admin can change the
emails; anyone else signed in sees them read-only.

A saved template is checked again when it is used. One that no longer passes
is listed as **Needs attention**, with why and what it holds back, and stays
open to edit or reset; the dashboard shows a warning until it is fixed. It
stops an invoice or document send before anything goes out. An unattended run
never stops silently: a reminder run still syncs Stripe and holds back each
reminder due, and a schedule leaves each invoice it would have sent as a draft.
Either run then emails you at `notify_email`, listing what did not go out, why,
and that the fix is in Settings → Emails, at most once a day for each email,
so an hourly timer or a rerun does not repeat it; every run still prints the
notice. The next reminder run sends the held reminders once the template is
fixed. A scheduled send that went ahead despite something, such as a subject
that gave way to the built-in one, prints it under its invoice. The emails that report something
already recorded (declined, withdrawn, signed) go in the built-in wording
instead, with a warning.

```bash
nigel email list                                  # Every email: Default, Edited, or Needs attention with why
nigel email show reminder                         # Its template and placeholders
nigel email set reminder --subject 'Invoice ${invoiceNumber} is ${dueStatus}'
nigel email set reminder --body-file reminder.txt # Or --body '…', or --body-file - for stdin
nigel email preview reminder                      # Filled from the sample client
nigel email test reminder                         # Email that sample, marked [Test], to notify_email alone
nigel email reset reminder                        # Back to the built-in wording
```

## In the browser

`nigel serve` covers the whole of the above. **Clients** in the sidebar is the
client manager: add, edit, delete (refused while any invoice bills them, of any
status), and a jump to each client's invoices. **Invoices** is the list: an
Outstanding card above it — the total owed, how many open invoices it is
across, and a bar split into the five aging buckets with their totals, the
same figures `nigel invoice aging` prints — then status chips with a count on
each, and the table. The chips are links, so a filtered list is an address you
can keep or bookmark. An invoice opens at `#/invoices/1254`.

Opening an invoice gives you its totals, its line items, its payment history,
the addresses it was published to, its payment reminders, and a collapsed preview of the page a client
opens — rendered by the same code `invoice send` publishes, so it is the real
document rather than an impression of it. The actions on that screen are the
CLI's: **Send…** (**Resend…** once published), **Record payment…**, **Edit**,
**Duplicate**, and **Delete…** for a draft or **Void…** for anything else. Each
is on only when the status allows it — Send for anything not paid or void,
Record payment once the invoice has gone out, Edit for a draft — *and* the
server's own guards agree, and a disabled one says why underneath. A draft a
recurring schedule generated cannot be deleted, because the schedule keeps it as
the record of what that period billed; its Delete… says so and Void… sits
beside it. Deleting a draft returns to the list with a toast, since there is no
longer an invoice to return to.

Sending asks first, and the confirmation names every consequence — the payment
link and its amount, the host the page will be published to, and the address
the email is going to — before anything happens. If a step fails, the dialog
stays open and shows where it stopped, in plain terms, with the gateway's own
message underneath it. A failure after the email went out offers no retry, and
says why: the client already has the invoice.

The **Reminders** panel shows what has gone out for that invoice and what is
still to come — each point in the cadence with its date, marked Sent, Passed
over, Unconfirmed, Scheduled or Next run — and a switch that takes the invoice out of the
cadence or puts it back, the same switch as `nigel invoice remind off|on`. The
line under the switch says what happens next, or why nothing will: the invoice
is paid, void, still a draft, has no due date, was never sent from Nigel, or
reminders are off for these books. A repeating cadence shows its next few
dates and a line such as "Then every week until paid". Reminders for the whole
of the books are turned on and off, and their cadence set, in **Settings →
Reminders**.

Drafting a new invoice is a full screen rather than a dialog, with repeatable
line items and a running subtotal. A/R aging lives under **Reports** as its
ninth entry, since it is a report to read rather than a thing to act on; the
strip on the invoice list links straight to it.

Two things the browser does not do, both because the CLI does not either: it
never guesses at an email address's shape, and it cannot un-void an invoice.

## Customizing the invoice page

The page a client opens is yours to change without rebuilding Nigel. Put a file
here and it renders instead of the built-in one:

```
<data_dir>/templates/invoice.html
```

No file there means the built-in page renders, exactly as it always has.

```bash
nigel invoice template export                      # write the built-in page out to edit
nigel invoice template export --output ~/mine.html # somewhere else
nigel invoice template export --force              # overwrite an existing template
nigel invoice template path                        # where Nigel looks, and what it found
```

`export` refuses to overwrite an existing file without `--force`, because the
file it would clobber is your own work. Neither command opens the database, so
both run on a machine that has never seen `nigel init`.

### The iteration loop

```bash
nigel invoice template export
$EDITOR ~/Documents/nigel/templates/invoice.html
nigel invoice preview 1248 && open ~/Documents/nigel/previews/invoice-1248.html
```

`preview` renders through the same code `send` publishes through, makes no
network call, and needs no Stripe, R2, or Mailgun configuration — so a template
can go through twenty revisions before anything is ever sent.

### Placeholders

A template is plain HTML with `{{KEY}}` placeholders. There are no conditionals,
loops, or includes: the fragment placeholders are already empty when they have
nothing to say.

| Placeholder | Kind | Value |
|---|---|---|
| `{{NUMBER}}` | text | Invoice number (**required**) |
| `{{CLIENT}}` | text | Client name (**required**) |
| `{{CLIENT_EMAIL}}` | text | The billing contact's address, empty when the client has none |
| `{{CLIENT_EMAIL_BLOCK}}` | fragment | `<br>ap@acme.test`, empty when the client has none |
| `{{CLIENT_ADDRESS}}` | text | Client billing address, empty when unset |
| `{{CLIENT_ADDRESS_BLOCK}}` | fragment | One `<br>`-prefixed line per typed line, empty when unset or blank |
| `{{COMPANY}}` | text | Your business name, empty when unset |
| `{{COMPANY_ADDRESS}}` | text | Your address as typed, newlines and all, empty when unset |
| `{{COMPANY_PHONE}}` | text | Your phone, empty when unset |
| `{{COMPANY_BLOCK}}` | fragment | The whole ruled From block — name, address lines, `ph.` line — empty when name, address and phone are all unset |
| `{{LOGO}}` | fragment | `<img class="logo" src="…">`, empty when no logo is configured or the stored one cannot be used. A published page's `src` is the hosted object's absolute URL; a preview's is the `data:` URI |
| `{{ISSUE}}` | text | Issue date |
| `{{DUE_DATE}}` | text | Due date, empty when there is none |
| `{{DUE}}` | fragment | `<br>Due: …`, empty when there is none |
| `{{META_ROWS}}` | fragment | The invoice metadata as `<tr><th>Label</th><td>value</td></tr>` rows — Invoice ID, Issue Date, and Due Date when there is one. Never empty: an invoice always has a number and an issue date |
| `{{ROWS}}` | fragment | The line-item `<tr>` rows (**required**) |
| `{{CURRENCY}}` | text | Currency code |
| `{{SUBTOTAL}}` | text | Subtotal, two decimals |
| `{{TAX}}` | text | Tax, two decimals |
| `{{TOTAL}}` | text | Total, two decimals (**required**, or `{{TOTALS}}`) |
| `{{TOTALS}}` | fragment | The whole money block as `<tr>` rows — see below. Never empty: it always carries the total |
| `{{NOTES}}` | fragment | Notes block, empty when unset |
| `{{TERMS}}` | fragment | Terms block, empty when unset |
| `{{TERMS_BLOCK}}` | fragment | Terms block, empty when unset **or** when the terms already rode beside the due date in `{{META_ROWS}}` |
| `{{PAYMENT_INSTRUCTIONS}}` | text | Your payment instructions as typed, empty when unset |
| `{{PAYMENT_BLOCK}}` | fragment | `<h3>Payment</h3>` and one line per typed line, empty when unset |
| `{{PAY_URL}}` | text | Stripe payment link, empty when there is none |
| `{{PAY}}` | fragment | The Pay button, empty when there is no link |
| `{{CONTACT}}` | text | Contact address (`contact_email`, or `from_email`) |

**Text** placeholders are HTML-escaped values you can put in element content or
inside a quoted attribute value. **Fragment**
placeholders are pre-built markup and are content-only — putting one in an
attribute produces broken HTML. The two kinds pair up: the fragment is the block
that vanishes when there is nothing to say, and the text key beside it is the
escaped value for an author who would rather place it themselves. `{{DUE_DATE}}`
/ `{{DUE}}`, `{{COMPANY}}` / `{{COMPANY_BLOCK}}`, `{{CLIENT_ADDRESS}}` /
`{{CLIENT_ADDRESS_BLOCK}}`, `{{CLIENT_EMAIL}}` / `{{CLIENT_EMAIL_BLOCK}}`,
`{{PAYMENT_INSTRUCTIONS}}` / `{{PAYMENT_BLOCK}}` and `{{PAY_URL}}` / `{{PAY}}`
are all that pairing.

The stock page uses `{{META_ROWS}}`, `{{TERMS_BLOCK}}` and `{{PAYMENT_BLOCK}}`.
`{{DUE}}`, `{{DUE_DATE}}`, `{{TERMS}}` and `{{CONTACT}}` are unchanged and remain
available: a template that carries them renders exactly what it always rendered —
`{{DUE}}` is still `<br>Due: 2026-09-05` with no terms folded into it, and
`{{TERMS}}` is still the block whenever terms are set. The newer keys are the
ones that keep the two documents saying the same thing, which is why the stock
page moved to them.

`{{TOTALS}}` is the money block: one `<tr><td colspan="3">Label</td><td>$250.00
</td></tr>` per line, the emphasised ones carrying `class="total"`. Which
lines exist is decided in one place for both documents — Subtotal and Tax only
when there is tax, Total always, Paid and Balance due once anything has been
paid, and Credit when someone has paid more than the invoice asked for — so the
page and the PDF cannot disagree about the same invoice. The stock page puts it
in a `<tfoot>` of the line-item table, which is what lines the amounts up under
the Amount column, and pads its first row by two body sizes so the block stands
off the last item row instead of reading as one more of them. The PDF stands its
own block off the same way.

A balance is never negative. An invoice settled to within half a cent is settled
— the same test `refresh_status` uses to call it `paid`, so a page can never
print a balance under a status that says otherwise — and anything paid beyond
the total is a **Credit** line rather than a minus sign on the amount owed.

`{{TOTAL}}` remains available and remains what a template must carry, except
that a template using `{{TOTALS}}` satisfies that requirement too: the block is
the total, plus whatever else is true.

Where a placeholder may go:

> Placeholders are safe in element content and inside quoted attribute values.
> Do not put one inside `<script>`, `<style>`, an unquoted attribute, or a
> position where the value becomes a URL scheme.

Every value is escaped on the way in, so a client named `Acme <script> Co` is
text on the page and never markup. The template itself is **not** sanitized —
your `<script>` and your web fonts are the feature, and anyone who can write the
file can already run programs as you.

### When a template is refused

A template that is there but broken is an error naming the path. Nigel does not
quietly mail the stock page instead: an invoice you did not approve reaching a
client is worse than a send you have to retry. On `send` the template is loaded
before the Stripe link is created, so a broken one costs nothing — no link, no
upload, no email.

| Condition | What you get |
|---|---|
| Cannot be read (permissions, a directory, invalid UTF-8) | `Cannot read invoice template <path>: …` |
| Empty or whitespace only | `Invoice template <path> is empty.` |
| Larger than 1 MiB | `Invoice template <path> is <n> bytes; the limit is 1 MiB.` |
| Missing `{{NUMBER}}`, `{{CLIENT}}`, `{{ROWS}}`, or both `{{TOTAL}}` and `{{TOTALS}}` | `… is missing required placeholder(s): {{TOTAL}}. …` |
| Uses a `{{KEY}}` that is not in the table above | `… uses unknown placeholder(s): {{TOTL}}. …` |

The four required placeholders are what an invoice is — which invoice, who owes,
for what, how much. An unknown one is always a typo, and refusing is how you find
out before `{{TOTL}}` appears on a page someone is reading.

That list does not grow. New placeholders are always optional, so a template you
exported from an older Nigel keeps loading and keeps rendering exactly what it
rendered before — it simply gains nothing until you edit it in.

Only `{{` + `SCREAMING_SNAKE` + `}}` counts as a placeholder, so a CSS rule, a JS
template literal, or a `{{ not a key }}` aside passes through as literal text.
Checking happens when the template is loaded, which is why `nigel invoice
template path` and `nigel invoice preview` both report the problem.

## Customizing the invoice PDF

The PDF has no template. It is drawn by code, from the same letterhead and the
same shared decisions the page draws from, and it carries the same blocks in the
same order:

```
[logo]                          From
                                | Bluepeak LLC
                                | P.O. Box 1234
                                | Springfield, CA 90001
                                | ph. 619.555.0123

Invoice ID   1248               Invoice For
Issue Date   2026-08-04         | Acme Co
Due Date     2026-09-05         | 123 Main St
             (Net 30)           | Springfield, IL 62704
                                | ap@acme.test


Description        Quantity  Unit Price     Amount
==================================================
Design                    2     $100.00    $200.00
--------------------------------------------------
Research                  4     $100.00    $400.00   <- shaded
--------------------------------------------------
                                       Total   $600.00

--------------------------------------------------
Notes
Terms
Payment
```

There is **no title line**. The letterhead is the masthead and the metadata band
carries the identifier, so `Invoice ID  1248` says it once rather than printing
a heading over a row that repeats it. The number is still the document's file
title — what a viewer puts in its window and what a browser suggests as a
filename — and still the page's `<title>`; it is simply not drawn twice on the
document itself.

Line-item rows are ruled and every other one is tinted, which is what lets a
reader follow one row across four columns. Both documents stripe the *same*
rows: which ones is `document::row_is_shaded`'s decision, taken once. The
striping and the row rules continue correctly onto a second page — the row that
does not fit starts the new page and paints its band, its cells and its rule
there.

Every block is drawn only when there is something in it. A client with a name
and nothing else gets no empty rows and no labels with nothing after them; an
installation with no letterhead gets no `From` heading, no rule and no bare
`ph.`; an invoice with no due date has no Due Date row. The address is drawn at
most six lines deep with `...` for the rest — this document has no page-break
logic under that block, and a client block running off the bottom margin is
never what anyone wanted. The page clamps identically, so the two still agree.

Nothing runs off the right edge. Address lines wrap inside their column; a
business name too wide for the space beside the From block is set smaller until
it fits, and cut with `...` only if shrinking it would take it below the body
size; a metadata value too long for its column — a due date carrying a whole
sentence of terms — is cut the same way. The page has no such limits, so a
letterhead that is comfortable there can still be tight here: the preview is
where you find that out.

Single-line terms ride beside the due date as `2026-09-05 (Net 30)` on both
documents. Terms that run to a paragraph stay their own block under the foot
rule instead, because a paragraph in parentheses after a date reads as neither.
Whichever way they fall, they appear once.

The three figure columns are sized to what the invoice being rendered actually
holds — the wider of the heading and the widest figure in the column, plus the
gutters that face a divider — and **Description takes every millimetre left
over**. A figure is a short string that never wraps, so width beyond what it
sets in is slack, and sizing every column for the longest form a figure might
take spent that slack out of the one column with prose in it: a description that
set in three lines on the page took five here. A dollar invoice gives
Description about 99 mm of the 178 mm measure; the same invoice in euros, whose
figures carry a `EUR ` prefix, gives it about 88 mm. Neither clips.

Below the line items the PDF prints the same money block the page does, from the
same rule: Subtotal and Tax only when there is tax, Total always, Paid and
Balance due once anything has been paid, and Credit on an overpayment. Its
figures end on the same edge the Amount column's do, which is the right text
margin, so the two columns of figures read as one. It stands three body sizes
clear of the table's last rule, and the page pads its first totals row by two,
so on neither document does the block read as another row.

Every figure on both documents reads one way: thousands separators, two
decimals, and the currency named the same in the item table as in the money
block. A dollar invoice prints `$6,600.00`; every other currency is prefixed
with its code, `EUR 6,600.00`. A code is unambiguous where a symbol is not — `$`
alone cannot say US, Canadian or Australian — and it survives the PDF's built-in
fonts intact, which not every currency symbol does. Nothing says the currency
twice: the Total row is labelled `Total`, not `Total (USD)`.

Every line of that block is set at one size on both documents, and **only the
bottom one is bold** — whichever line that is. On an unpaid invoice it is Total;
once something has been paid it is Balance due; on an overpayment it is Credit.
The bottom line is what the invoice actually leaves owing, and a column of
figures with one of them picked out reads as a bill, where two lines set large
with a small one between them reads as two headlines and a whisper.

The blocks under the foot rule — Notes, Terms, Payment — run to the **full
printable width**. They are prose, and prose set to the description column's
measure runs to three short lines where it should run to one.

`company_name` also becomes the PDF's document title (`Bluepeak LLC - Invoice
#1248`), which is what a viewer puts in its window and what a browser suggests as
a filename. Leave it unset and the document is headed by the invoice number
alone — nothing is invented and no placeholder appears.

Everything else about the PDF — typography, the measure, the order of the
blocks — is fixed, and the column widths are the renderer's own arithmetic
rather than a setting. Customize the HTML page instead; it is the artifact
clients open, and the PDF rides along as the attachment.

### The logo in the PDF

The PDF embeds the **real logo**, top left, fitted into a box that is a share of
this document's printable width — `document::LOGO_WIDTH_FRACTION` by
`LOGO_HEIGHT_FRACTION`, about 36 × 10 mm — with its aspect ratio kept. A wide
wordmark fills the width and a tall mark fills the height, and neither is
stretched. The page bounds its `<img>` by the same two fractions of its own
measure, so the mark reads at the same size on both. It ends level with the From
block beside it.

Two things made that affordable:

- **Cost, measured rather than estimated.** `printpdf`'s `embedded_images`
  feature pulls nine crates — `image`, `png`, `gif`, `jpeg-decoder`, `tiff`,
  `color_quant`, `fdeflate`, `bytemuck` and `bitflags` — because its `image`
  dependency hard-enables every format; PNG alone is not on offer. On identical
  source, with the same web assets embedded on both sides, turning the feature on
  cost **84,496 bytes** of release binary (26,075,256 → 26,159,752) — about
  83 KiB on a 25 MiB binary.
- **The soft-mask defect, made unreachable.** printpdf 0.7 sizes a transparent
  image's mask from the image's *width*, so a wide transparent wordmark — the
  shape a logo actually is — embeds wrong. Nothing here ever hands printpdf an
  RGBA image: any alpha is composited onto white first, in the one function that
  builds what printpdf receives, so the broken path is not reachable rather than
  merely avoided. White because a PDF page is white, and compositing onto the
  surface the image will sit on is the only choice that is not an invention about
  someone's brand.

**A logo problem never fails a render or a send.** A stored value that is not a
data URI, not a PNG or JPEG, over the size cap, undecodable, or zero-sized, and
an image the encoder will not take, all end the same way: the PDF draws the
business name as a text wordmark and the page renders no `<img>` at all. An
invoice is a document about money; a logo is decoration on it, and decoration
does not get to stop the money.

The PDF carries **no payment link and no URL of any kind**, deliberately. An
emailed attachment cannot be recalled or republished, so a live charge link
inside one would outlive the settlement it was created for — the same reasoning
that makes voiding an invoice deactivate its Stripe link, and nothing deactivates
a link when an invoice is paid. Printing the page's address instead was
considered and rejected: a tokenized URL as unclickable text is sixty characters
of noise beside the figure that matters, and the email already carries the link.
Paying online belongs to the published page, which is the artifact Nigel can
correct after the fact.

## Recording payments

Stripe payments are pulled in, not pushed by webhook:

```bash
nigel invoice sync
```

`sync` walks every open invoice (`sent`, `partial`, or `overdue`) that has a
payment link, asks Stripe for that link's completed checkout sessions, and records
any it has not seen. Payments are keyed by checkout session ID, so re-running it
records nothing twice. It prints `Recorded N new payment(s)`, and a notice per
invoice Stripe refused — a deleted payment link 404s forever, and one of those
must not stop the rest of the run.

A payment is dated the day the client paid it, read off the checkout session's
own timestamp and converted to the local calendar day the books are kept in — so
a payment made in late December and synced in January is recorded in December. A
session that arrives without a timestamp is dated the day the sync ran, which is
the only other day the run can honestly name. Either way the invoice's status is
derived against the day of the run, so a backdated payment never un-ages an
invoice.

`POST /api/invoices/sync` is the same run over HTTP. It answers with the count,
how many invoices were checked, `recordedInvoices` (the numbers a payment landed
against — what a browser needs to say *which* invoices moved), and those
per-invoice failures as data rather than as stderr a browser cannot read. Only a
run where *every* invoice failed is an error. Each invoice it moved has its
published page corrected, with `republishWarnings` carrying anything that could
not be.

Every payment recorded, by sync or by hand, can email you a notice — see
[Operator notices](#operator-notices).

Payments made outside Stripe are entered by hand:

```bash
nigel invoice pay 1248 --date 2026-08-20                        # the whole balance
nigel invoice pay 1248 --date 2026-08-20 --amount 500           # a partial payment
nigel invoice pay 1248 --date 2026-08-20 --method ach
```

`--amount` defaults to the outstanding balance and must be positive; overpayments
are allowed, since banks make them. `--method` is one of `stripe`, `ach`,
`direct_deposit` (the default), or `other`.

`--date` must be a real date in `YYYY-MM-DD`; anything else is refused rather
than recorded. A month or day you typed without its leading zero is accepted and
stored padded — `--date 2026-8-9` lands in the books as `2026-08-09`, which is
also what `--issue` and `--due` do on `invoice new` and `invoice edit`. Dates are
stored one way so they compare and sort as dates.

### The published page is corrected

A payment against a **published** invoice re-renders the page and the PDF and
puts them back where the client is looking, so following a bookmarked link shows
the balance that is actually outstanding — and, once the invoice is settled, no
Pay button at all. A payment against an unpublished invoice has no page to
correct and reaches nothing.

It is **best-effort**, exactly as void's teardown is. The payment is committed
first and nothing afterwards can undo it:

| What happened | What you get |
|---|---|
| Nothing published | nothing, silently |
| Republished | nothing — the page is right |
| No R2 keys configured | `Warning: invoice #1248 was paid but the R2 publisher is not configured, so its published page still shows the old balance.` |
| R2 refused | `Warning: could not republish invoice #1248's page (r2 403: …). It still shows the old balance.` |

Either way the payment is recorded. A build without the `pdf` feature replaces
the page only, leaving the attachment the client was actually sent — the same
rule void follows when it takes a page down.

`POST /api/invoices/{number}/pay` therefore **makes network calls** when the
invoice is published: two uploads, bounded like every other invoicing call, so
about a minute at worst. It answers the refreshed invoice as it always did, plus
`republishWarnings` when there are any.

### Sync on launch

Every subcommand that reads or writes the books runs a sync first, as long as a
Stripe secret key is configured. It is best-effort: it prints
`notice: recorded 2 new invoice payment(s)` when it finds something and
`notice: invoice sync skipped: <reason>` when Stripe or the network is unavailable,
and either way the command you typed runs normally. A payment it finds against a
published invoice corrects that page too, printing the same `notice:` warnings
when it cannot. `init`, `demo`, `load`,
`update`, `password`, `restore`, `completions`, `invoice sync` itself, and
`invoice preview` skip the hook — preview is defined to make no network call, and
the launch sync would make that false on a configured machine.

## Operator notices

Nigel can email you when something happens that you need to act on or want to
know about:

- **A client accepts a document.** It now waits for your countersignature, and
  the email says how: the `nigel document countersign <id>` command, and the
  document's page in the web UI when `server_public_url` is set.
- **A payment is recorded** against an invoice, whichever way it arrived:
  `nigel invoice pay`, the Stripe sync (`nigel invoice sync`, or the sync every
  command runs at launch), the dashboard, the web UI or the API. The email says
  how much, from which client, on what day and by what method, and whether the
  invoice is now paid in full or what balance is left.

Notices are **off until you set where they go**:

```json
{ "notify_email": "you@example.com" }
```

or `NIGEL_NOTIFY_EMAIL`. Nothing is compiled in, and an upgrade sends nothing
until the address is set. They go out through the same Mailgun account and from
the same address as invoices, so `mailgun_api_key`, `mailgun_domain` and
`from_email` must be set too. With an address and no Mailgun, every run says
which key is missing. If settings.json cannot be read, no run treats that as
notices switched off: each one stays queued and every run names the file until
it is fixed.

**One notice per event.** The write that records an acceptance or a payment
queues its notice in the same transaction, so the queue holds a notice exactly
when the event was newly recorded: a sync that re-reads an acceptance it already has, or
a Stripe session it has already seen, queues nothing. Countersignatures, change
requests and declines send nothing.

**Queued, then sent.** Every command that can record one of these events sends
what is queued once the event is recorded: `document sync`, `document accept`,
`invoice sync`, `invoice pay`, the sync at launch (so `invoice schedule run` and
`sync` too), and the web UI's pay, accept and sync. The dashboard queues and
leaves the sending to the next command. A send that fails never undoes the
event. It prints `notice: operator notice for invoice #1249 not sent, will
retry: …` (over HTTP, a sentence in `noticeWarnings` or the action's
`warnings`), stays queued, and goes out on the next run. Two runs at the same
moment cannot both send one. Delivery is at least once, not exactly once:
sending and recording that it was sent are two steps, so if Mailgun accepts an
email and the answer is lost, or the process dies in between, the next run
sends it again. A web request sends at most three notices and leaves the rest
to the next command or timer run.

**Nothing from before.** Only events recorded once this version is installed
are queued, so upgrading never sends a burst of emails about old acceptances
and payments. With no `notify_email` set, each run marks what it queued as
skipped, so setting the address later does not release a backlog either. The
demo books never send notices.

The emails carry your clients' names and amounts. They go only to the address
you set.

## Recurring schedules

Retainers and hosting are billed on a cycle. A schedule stores the shape once,
and one command generates whatever is due.

```bash
nigel invoice schedule add --client 1 --cadence monthly --start 2026-01-01 \
  --net-days 30 --item "Hosting & maintenance:1:450"

nigel invoice schedule add --client 1 --cadence quarterly --start 2026-01-01 \
  --from 1248          # seed the shape from an invoice: items, currency,
                       # notes, terms and its issue-to-due term

nigel invoice schedule list          # active schedules
nigel invoice schedule list --all    # including paused and ended
nigel invoice schedule show 1        # items, and every invoice it has generated
nigel invoice schedule run           # generate everything currently due
```

`--cadence` is `monthly`, `quarterly` or `yearly`. `--start` is the first
period's issue date, and `--anchor-day` is the day of the month the cycle is
anchored on — it defaults to the start date's day.

**The two are independent.** `--anchor-day 15` with `--start 2026-01-01` bills
January 1st and then the 15th of every month after it: the start date is where
the cycle begins, the anchor is where it lands from then on.

`--from` reads the same shape `nigel invoice duplicate` reads: the line items,
the currency, the notes, the terms, and **the source's issue-to-due term in
days**, which becomes the schedule's net days. Anything you type beside it wins
— `--from 1248 --currency EUR` bills in euros whatever the source was in.

### What a run does

`nigel invoice schedule run` walks each active schedule's periods from where it
left off through today. **Each missed cycle generates its own invoice, dated
that period's issue date rather than the day the run happened.** A machine that
was asleep through February and March produces a February invoice dated
February and a March invoice dated March, in that order — and the February one
is honestly already overdue, which is the true statement about a bill that
should have gone out six weeks ago.

Each generation is one transaction: the invoice, the row recording which
schedule and which period produced it, and the schedule's advance. Numbering is
sequential through `next_invoice_number` even when several schedules generate at
once, because the counter is read and written inside that same transaction.

**A run is idempotent.** The recorded schedule-and-period pair is unique, so a
second run for a period that has already been generated writes nothing. This is
provenance, not a guess from dates: `nigel invoice schedule show` prints the
pairing, and a rerun after a cron misfire costs nothing.

That same row is why a generated draft cannot be deleted: it is the record of
what the period billed. Void it instead, the way any invoice a client has seen
is cancelled.

**That cuts both ways, so a run never repairs a period it has already billed.**
Voiding a generated invoice does not make a later run reissue it, and an
autosend that failed is not retried on the next run — the row exists either
way, so the period is skipped. Both are recoverable by hand and neither is
silent: `nigel invoice duplicate` raises a replacement for the voided one, and
`nigel invoice send` sends the draft the failed run left behind and told you
about.

### Drafting and sending

**A run drafts by default.** Sending is per schedule and opt-in:

```bash
nigel invoice schedule add … --autosend
nigel invoice schedule edit 1 --autosend      # or --no-autosend
```

Unattended sending means a wrong figure can reach a client with nobody
watching, so it is a decision made once per schedule rather than a default.
An autosent invoice opens with the saved [invoice greeting](#the-email-greeting).

An autosend schedule sends through the same path `nigel invoice send` uses, and
only when all nine invoicing keys are configured. When it cannot send — the
configuration is incomplete, or the client has no email address — **the invoice
is still generated as a draft and the run says which one and why**:

```
Generated 2 invoice(s).
  #1253  Cedar Systems  $450.00  2026-08-01  sent
  #1254  Harbor & Vale  $900.00  2026-08-01  draft — not sent: client 'Harbor & Vale' has no email
```

The command exits non-zero when anything a schedule asked for did not happen, so
a scheduled job surfaces it instead of swallowing it. Nothing is ever
half-sent: a failed send leaves the invoice the draft it already was.

### Month end and short months

A monthly schedule anchored on the 31st bills the 28th in February, the 29th in
a leap February, the 30th in April — and the 31st again in May. The **anchor**
is what advances, never the clamped day it produced last time, so a short month
does not permanently move the billing date.

### Editing, pausing and ending

```bash
nigel invoice schedule edit 1 --item "Hosting & maintenance:1:495"
nigel invoice schedule edit 1 --net-days 14
nigel invoice schedule pause 1
nigel invoice schedule resume 1
nigel invoice schedule end 1
```

Line items are held at schedule level and re-read on every run, so **editing a
schedule changes future invoices and never past ones**. Editing never moves the
cycle: `next_period` stays where the last run left it.

Pausing stops generation without ending anything, and records the day it
stopped — that date is what separates the cycles a pause covers from arrears
that predate it. Ending writes a date and stops it for good. Neither deletes a row — the schedule, its items and every invoice
it produced stay readable through `nigel invoice schedule list --all` and
`nigel invoice schedule show`.

#### Ending a schedule that still owes periods

A schedule that has not run since January and is ended in mid-May has five
cycles behind it that were never invoiced. Ending is **refused** while that is
true:

```
$ nigel invoice schedule end 1
error: Schedule 1 has 5 unbilled periods on or before 2026-05-15: 2026-01-01,
2026-02-01, 2026-03-01, 2026-04-01, 2026-05-01. Bill them or forgive them —
ending cannot decide that for you.

  --bill     generate them as drafts, then end
  --forgive  end without billing them
```

Both answers are defensible — you stopped billing that client, or you worked
the months and never sent the invoices — and the difference is five invoices.
So neither is taken on your behalf:

```bash
nigel invoice schedule end 1 --bill      # generate what it owed, then end
nigel invoice schedule end 1 --forgive   # write the periods off, then end
```

`--bill` gives each missed cycle its own invoice, dated by its own period and
numbered in sequence, and **no invoice is issued for a period after the end
date**. Only the issue date is bounded: a Net 30 invoice for the last period
still falls due thirty days later, which is after the schedule ended.

It always drafts, even for an autosend schedule — ending is a deliberate act
with you present, so the invoices are left for you to review and send.

Each invoice is written on its own, so a walk that stops partway leaves real
invoices on the books. The schedule is then left **active rather than ended**,
because ending it would strand the periods the walk never reached with nothing
left to generate them. Fix whatever stopped it and run `end` again: the
invoices already created are kept and are not billed twice.

`--forgive` leaves `next_period` where it stands, recording the cycle the
schedule stopped on.

A schedule that is level with its cycle owes nothing, and `end` takes neither
flag.

**Ending is terminal.** A schedule that has already ended refuses a second
`end`, whatever flags it is given. Without that, forgiveness would not stick —
`--forgive` leaves `next_period` behind the end date, so a later `end --bill`
would walk the same gap again and invoice periods dated after the day the
schedule stopped.

**A pause forgives the cycles it covers.** Skipping them is the point of
pausing, so they are never owed. What a pause does *not* forgive is arrears
behind it: a schedule already months late when you paused it in March was late
for reasons the pause says nothing about, and those cycles stay owed. Ending a
paused schedule therefore offers exactly the arrears, and `--bill` there
invoices nothing from inside the pause.

A schedule paused before this was recorded has no pause date to work from, and
an unknown extent forgives nothing — ending it still asks about every cycle.

#### Resuming records what the pause forgave

Resuming writes the forgiven cycles down rather than leaving them to be
inferred. Each one becomes a **skip row** in the schedule's history: the same
row a generated period writes, with no invoice behind it and the pause date as
its reason. Since a run already generates nothing for a period it finds a row
for, a resumed schedule cannot bill the months it was paused through. A
schedule still paused has no rows yet; ending it stops counting what it owes at
the pause date, so it forgives the same cycles a resume would have.

The pause covers every cycle from the day it began up to, but not including,
the day it lifts: a cycle falling on the resume day is billed, so pausing and
resuming on the same day forgives nothing. Pausing a schedule that is already
paused keeps the original pause date, and an ended schedule cannot be resumed.

Arrears behind the pause get no rows and stay owed, which is what makes the
first run after a resume bill January and February on a schedule that was late
since January, paused in March and resumed in May:

```
$ nigel invoice schedule resume 1
Resumed schedule 1. The pause forgave 3 cycle(s): 2026-03-01, 2026-04-01, 2026-05-01.
The next run generates from 2026-01-01.
```

`nigel invoice schedule show` lists a forgiven cycle beside the billed ones — a
gap in the periods would read as a schedule that had lost track of them:

```
Period      | Invoice                     | Generated
2026-01-01  | #1248                       | 2026-05-15
2026-02-01  | #1249                       | 2026-05-15
2026-03-01  | skipped (paused 2026-03-01) | 2026-05-15
2026-04-01  | skipped (paused 2026-03-01) | 2026-05-15
2026-05-01  | skipped (paused 2026-03-01) | 2026-05-15
```

A pause with no date forgives nothing here too: resuming it writes no skip rows,
and the next run bills every cycle since. Billing a month the operator meant to
skip is the recoverable mistake; writing one off silently is not.

### Running it from cron or launchd

`nigel invoice schedule run` is built to run with nobody at the keyboard, so
**it never prompts**. On an encrypted database it takes the password from
`NIGEL_DB_PASSWORD` exactly as `nigel backup` does, and with no password
available it fails immediately with a sentence naming the variable rather than
waiting on a prompt no scheduled job can answer.

Like every other command that reads or writes the books, it runs the launch-time
Stripe sync first (see [Sync on launch](#sync-on-launch)), so on an installation
with a Stripe key configured the job makes network calls — and may correct a
published page — before it generates anything. It is best effort and cannot fail
the run: an unreachable Stripe prints `notice: invoice sync skipped: …` on
stderr and the generation happens anyway.

```bash
#!/bin/sh
# ~/bin/nigel-invoice-run.sh
set -eu
NIGEL_DB_PASSWORD="$(security find-generic-password -s nigel-db -w)" \
  nigel invoice schedule run
```

Put it in a wrapper script rather than directly in a launchd plist or a crontab
line, and read the password from a secret store rather than writing it into
either. Then schedule the wrapper:

```cron
# 07:00 on the first of every month
0 7 1 * * /Users/you/bin/nigel-invoice-run.sh >> /Users/you/Library/Logs/nigel-invoices.log 2>&1
```

The log and the exit status are the whole monitoring story: a run that could not
send says so on stderr and exits non-zero.

## Payment reminders

An invoice that goes unpaid can be chased automatically: one command, run daily
from cron or launchd, emails a short reminder for every open invoice that has
reached a point in the cadence.

**Reminders are off until you turn them on**, and upgrading Nigel never turns
them on. The command mails clients with nobody watching, so starting it is a
deliberate act:

```bash
nigel invoice remind run --dry-run     # what a run would send; syncs, sends and records nothing
nigel invoice remind run --dry-run --show-email  # the same, with each email printed in full
nigel invoice remind enable            # show the first run, ask, and turn reminders on for these books
nigel invoice remind disable           # and off again
nigel invoice remind cadence           # the cadence and the dates a sample invoice would be reminded on
nigel invoice remind cadence set --before 3 --after 7 --every 7   # change it
nigel invoice remind run               # send every reminder currently due
nigel invoice remind off 1248          # take one invoice out of the cadence
nigel invoice remind on 1248           # put it back
```

Switching reminders on puts every open invoice already on the books in scope,
including ones long overdue, and each of those gets one email on the first run.
So `remind enable` first lists what that run would send, with the count, and
asks before it turns anything on; `--yes` skips the question for a script, and
with no terminal and no `--yes` it refuses. `remind run --dry-run` shows the
same list whenever you like, with reminders on or off.

In the web app the switch and the cadence are in **Settings → Reminders**.
Turning reminders on there shows the same list and asks first. Only an admin
can change either; everyone else sees them read-only.

The switch belongs to the books, not the installation: it is stored in the
database, beside the per-invoice switches and the record of what was sent.
`nigel load` or the web app's data-directory switch never carries reminders on
to books that were not opted in.

### The cadence

Each books file has its own cadence, stored in the database beside the switch.
It has four parts, all counted in days from each invoice's due date:

| Part | Meaning | Default |
|---|---|---|
| Before | Days before the due date to send a reminder | 3 |
| After | Days after the due date to send a reminder | 7 |
| Repeat | Then keep reminding this many days apart, counted from the last "after" day (or from the due date when there is none) | every 7 days |
| Stop | Stop repeating once an invoice is this many days overdue; a repeat that falls on that day still goes | never: until paid |

With the default a client hears three days before the due date, a week after
it, and every week after that until the invoice is paid. Before and after may
each hold several days (`--before 7,3`, `--after 1,7,14`) or none. Days before
are whole numbers from 1 to 365, days after from 0 (the due date itself) to
365, and none may be listed twice; the repeat is 1 to 365 days; the stop needs
a repeat, is at most 365 days overdue, and must allow at least one repeat — no
earlier than the last "after" day plus one interval. A cadence with no repeat
sends nothing after its last "after" day.

```bash
nigel invoice remind cadence                         # the cadence, and dates for an invoice due 30 days out
nigel invoice remind cadence --due 2027-01-15        # dates for an invoice due then
nigel invoice remind cadence set --before 3 --after 7 --every 7
nigel invoice remind cadence set --before 7,3 --after 1,7 --every 14 --stop-after 60
nigel invoice remind cadence set --after 7,14,30     # no repeat: three reminders, then none
```

`cadence set` takes the whole cadence: a part left out is empty. Settings →
Reminders edits the same four parts, says the cadence in a sentence ("3 days
before, 7 days after, then every week until paid"), and lists the dates an
invoice due on a day you choose would be reminded on.

The invoice's own **Reminders** panel lists each step already dealt with and
the ones to come. A repeating cadence is shown as its next few steps and a
"Then every week until paid" line rather than an endless list.

There is one cadence per books file. The escape hatch is per invoice:
`remind off <number>` takes the invoice you are negotiating over out of the
cadence without turning the feature off, and `remind on <number>` puts it back,
picking up from whatever has not been dealt with yet.

#### Changing the cadence

**A cadence change never sends a reminder late.** Books that have sent
reminders keep a record of the cadence they last ran under. When the cadence in
effect differs from it — a cadence saved in Settings → Reminders or with
`cadence set`, `reminder_offsets` edited or removed in settings.json, or a
different default — the change takes effect on the day it is saved or, if it
was not saved, on the day of the first run under it. A step of the new cadence
that fell before that day is passed over for every open invoice, not sent.
Steps from that day on are sent as usual, and a run still sends at most one
reminder per invoice. So an invoice due on 9 December that had its 1-day
reminder on the 11th, and moves to the default, hears next on the 16th, its
7-day step.

Turning reminders back on works the same way: what fell while they were off is
passed over. Saving the same cadence again changes nothing. Books that have
never sent a reminder pass nothing over: turning reminders on catches each
overdue invoice up with one email.

**An invoice that finished a cadence that does not repeat stays finished.**
An open invoice that had the last step of a non-repeating cadence before a
repeating one took over is not restarted: its Reminders panel says it has had
every reminder of the cadence it started on, and the first-run list and
`remind run` list it as finished. An invoice part-way through continues on the
new cadence from its next step.

#### Seeing who will be emailed

`remind run --dry-run` shows what one run would send today, or on another day
with `--today`. To see a stretch of days, add `--through`:

```bash
nigel invoice remind run --dry-run --today 2026-12-12 --through 2026-12-25
```

Each day's run is simulated in order on a copy of the books, so a day sees
what the days before it would have sent, and the list says who would be
emailed on which day. It goes by the payments already recorded, sends nothing,
asks Stripe nothing and leaves the books unchanged. Books with reminders off
are simulated as if turned on on the first day.

#### settings.json `reminder_offsets`

`reminder_offsets` is **deprecated**. Until a cadence is saved in the books, a
value set there is the books' cadence — negative offsets as days before, the
rest as days after, `0` as the due date itself, and no repeat — and
`nigel invoice remind cadence` and Settings → Reminders say so. A
`reminder_offsets` of `[-3, 1, 7, 14, 30]` reads as unset: settings.json files
carry that value whether or not anyone chose it. Save a cadence in the books,
then remove the key.

### What a run does

`nigel invoice schedule run` walks each active schedule's periods from where it
left off through today. **Each missed cycle generates its own invoice, dated
that period's issue date rather than the day the run happened.** A machine that
was asleep through February and March produces a February invoice dated
February and a March invoice dated March, in that order — and the February one
is honestly already overdue, which is the true statement about a bill that
should have gone out six weeks ago.

Each generation is one transaction: the invoice, the row recording which
schedule and which period produced it, and the schedule's advance. Numbering is
sequential through `next_invoice_number` even when several schedules generate at
once, because the counter is read and written inside that same transaction.

**A run is idempotent.** The recorded schedule-and-period pair is unique, so a
second run for a period that has already been generated writes nothing. This is
provenance, not a guess from dates: `nigel invoice schedule show` prints the
pairing, and a rerun after a cron misfire costs nothing.

That same row is why a generated draft cannot be deleted: it is the record of
what the period billed. Void it instead, the way any invoice a client has seen
is cancelled.

**That cuts both ways, so a run never repairs a period it has already billed.**
Voiding a generated invoice does not make a later run reissue it, and an
autosend that failed is not retried on the next run — the row exists either
way, so the period is skipped. Both are recoverable by hand and neither is
silent: `nigel invoice duplicate` raises a replacement for the voided one, and
`nigel invoice send` sends the draft the failed run left behind and told you
about.

### Drafting and sending

**A run drafts by default.** Sending is per schedule and opt-in:

```bash
nigel invoice schedule add … --autosend
nigel invoice schedule edit 1 --autosend      # or --no-autosend
```

Unattended sending means a wrong figure can reach a client with nobody
watching, so it is a decision made once per schedule rather than a default.
An autosent invoice opens with the saved [invoice greeting](#the-email-greeting).

An autosend schedule sends through the same path `nigel invoice send` uses, and
only when all nine invoicing keys are configured. When it cannot send — the
configuration is incomplete, or the client has no email address — **the invoice
is still generated as a draft and the run says which one and why**:

```
Generated 2 invoice(s).
  #1253  Cedar Systems  $450.00  2026-08-01  sent
  #1254  Harbor & Vale  $900.00  2026-08-01  draft — not sent: client 'Harbor & Vale' has no email
```

The command exits non-zero when anything a schedule asked for did not happen, so
a scheduled job surfaces it instead of swallowing it. Nothing is ever
half-sent: a failed send leaves the invoice the draft it already was.

### Month end and short months

A monthly schedule anchored on the 31st bills the 28th in February, the 29th in
a leap February, the 30th in April — and the 31st again in May. The **anchor**
is what advances, never the clamped day it produced last time, so a short month
does not permanently move the billing date.

### Editing, pausing and ending

```bash
nigel invoice schedule edit 1 --item "Hosting & maintenance:1:495"
nigel invoice schedule edit 1 --net-days 14
nigel invoice schedule pause 1
nigel invoice schedule resume 1
nigel invoice schedule end 1
```

Line items are held at schedule level and re-read on every run, so **editing a
schedule changes future invoices and never past ones**. Editing never moves the
cycle: `next_period` stays where the last run left it.

Pausing stops generation without ending anything, and records the day it
stopped — that date is what separates the cycles a pause covers from arrears
that predate it. Ending writes a date and stops it for good. Neither deletes a row — the schedule, its items and every invoice
it produced stay readable through `nigel invoice schedule list --all` and
`nigel invoice schedule show`.

#### Ending a schedule that still owes periods

A schedule that has not run since January and is ended in mid-May has five
cycles behind it that were never invoiced. Ending is **refused** while that is
true:

```
$ nigel invoice schedule end 1
error: Schedule 1 has 5 unbilled periods on or before 2026-05-15: 2026-01-01,
2026-02-01, 2026-03-01, 2026-04-01, 2026-05-01. Bill them or forgive them —
ending cannot decide that for you.

  --bill     generate them as drafts, then end
  --forgive  end without billing them
```

Both answers are defensible — you stopped billing that client, or you worked
the months and never sent the invoices — and the difference is five invoices.
So neither is taken on your behalf:

```bash
nigel invoice schedule end 1 --bill      # generate what it owed, then end
nigel invoice schedule end 1 --forgive   # write the periods off, then end
```

`--bill` gives each missed cycle its own invoice, dated by its own period and
numbered in sequence, and **no invoice is issued for a period after the end
date**. Only the issue date is bounded: a Net 30 invoice for the last period
still falls due thirty days later, which is after the schedule ended.

It always drafts, even for an autosend schedule — ending is a deliberate act
with you present, so the invoices are left for you to review and send.

Each invoice is written on its own, so a walk that stops partway leaves real
invoices on the books. The schedule is then left **active rather than ended**,
because ending it would strand the periods the walk never reached with nothing
left to generate them. Fix whatever stopped it and run `end` again: the
invoices already created are kept and are not billed twice.

`--forgive` leaves `next_period` where it stands, recording the cycle the
schedule stopped on.

A schedule that is level with its cycle owes nothing, and `end` takes neither
flag.

**Ending is terminal.** A schedule that has already ended refuses a second
`end`, whatever flags it is given. Without that, forgiveness would not stick —
`--forgive` leaves `next_period` behind the end date, so a later `end --bill`
would walk the same gap again and invoice periods dated after the day the
schedule stopped.

**A pause forgives the cycles it covers.** Skipping them is the point of
pausing, so they are never owed. What a pause does *not* forgive is arrears
behind it: a schedule already months late when you paused it in March was late
for reasons the pause says nothing about, and those cycles stay owed. Ending a
paused schedule therefore offers exactly the arrears, and `--bill` there
invoices nothing from inside the pause.

A schedule paused before this was recorded has no pause date to work from, and
an unknown extent forgives nothing — ending it still asks about every cycle.

#### Resuming records what the pause forgave

Resuming writes the forgiven cycles down rather than leaving them to be
inferred. Each one becomes a **skip row** in the schedule's history: the same
row a generated period writes, with no invoice behind it and the pause date as
its reason. Since a run already generates nothing for a period it finds a row
for, a resumed schedule cannot bill the months it was paused through. A
schedule still paused has no rows yet; ending it stops counting what it owes at
the pause date, so it forgives the same cycles a resume would have.

The pause covers every cycle from the day it began up to, but not including,
the day it lifts: a cycle falling on the resume day is billed, so pausing and
resuming on the same day forgives nothing. Pausing a schedule that is already
paused keeps the original pause date, and an ended schedule cannot be resumed.

Arrears behind the pause get no rows and stay owed, which is what makes the
first run after a resume bill January and February on a schedule that was late
since January, paused in March and resumed in May:

```
$ nigel invoice schedule resume 1
Resumed schedule 1. The pause forgave 3 cycle(s): 2026-03-01, 2026-04-01, 2026-05-01.
The next run generates from 2026-01-01.
```

`nigel invoice schedule show` lists a forgiven cycle beside the billed ones — a
gap in the periods would read as a schedule that had lost track of them:

```
Period      | Invoice                     | Generated
2026-01-01  | #1248                       | 2026-05-15
2026-02-01  | #1249                       | 2026-05-15
2026-03-01  | skipped (paused 2026-03-01) | 2026-05-15
2026-04-01  | skipped (paused 2026-03-01) | 2026-05-15
2026-05-01  | skipped (paused 2026-03-01) | 2026-05-15
```

A pause with no date forgives nothing here too: resuming it writes no skip rows,
and the next run bills every cycle since. Billing a month the operator meant to
skip is the recoverable mistake; writing one off silently is not.

### Running it from cron or launchd

`nigel invoice schedule run` is built to run with nobody at the keyboard, so
**it never prompts**. On an encrypted database it takes the password from
`NIGEL_DB_PASSWORD` exactly as `nigel backup` does, and with no password
available it fails immediately with a sentence naming the variable rather than
waiting on a prompt no scheduled job can answer.

Like every other command that reads or writes the books, it runs the launch-time
Stripe sync first (see [Sync on launch](#sync-on-launch)), so on an installation
with a Stripe key configured the job makes network calls — and may correct a
published page — before it generates anything. It is best effort and cannot fail
the run: an unreachable Stripe prints `notice: invoice sync skipped: …` on
stderr and the generation happens anyway.

```bash
#!/bin/sh
# ~/bin/nigel-invoice-run.sh
set -eu
NIGEL_DB_PASSWORD="$(security find-generic-password -s nigel-db -w)" \
  nigel invoice schedule run
```

Put it in a wrapper script rather than directly in a launchd plist or a crontab
line, and read the password from a secret store rather than writing it into
either. Then schedule the wrapper:

```cron
# 07:00 on the first of every month
0 7 1 * * /Users/you/bin/nigel-invoice-run.sh >> /Users/you/Library/Logs/nigel-invoices.log 2>&1
```

The log and the exit status are the whole monitoring story: a run that could not
send says so on stderr and exits non-zero.

## Payment reminders

An invoice that goes unpaid can be chased automatically: one command, run daily
from cron or launchd, emails a short reminder for every open invoice that has
reached a point in the cadence.

**Reminders are off until you turn them on**, and upgrading Nigel never turns
them on. The command mails clients with nobody watching, so starting it is a
deliberate act:

```bash
nigel invoice remind run --dry-run     # what a run would send; syncs, sends and records nothing
nigel invoice remind run --dry-run --show-email  # the same, with each email printed in full
nigel invoice remind enable            # show the first run, ask, and turn reminders on for these books
nigel invoice remind disable           # and off again
nigel invoice remind cadence           # the cadence and the dates a sample invoice would be reminded on
nigel invoice remind cadence set --before 3 --after 7 --every 7   # change it
nigel invoice remind run               # send every reminder currently due
nigel invoice remind off 1248          # take one invoice out of the cadence
nigel invoice remind on 1248           # put it back
```

Switching reminders on puts every open invoice already on the books in scope,
including ones long overdue, and each of those gets one email on the first run.
So `remind enable` first lists what that run would send, with the count, and
asks before it turns anything on; `--yes` skips the question for a script, and
with no terminal and no `--yes` it refuses. `remind run --dry-run` shows the
same list whenever you like, with reminders on or off.

In the web app the switch and the cadence are in **Settings → Reminders**.
Turning reminders on there shows the same list and asks first. Only an admin
can change either; everyone else sees them read-only.

The switch belongs to the books, not the installation: it is stored in the
database, beside the per-invoice switches and the record of what was sent.
`nigel load` or the web app's data-directory switch never carries reminders on
to books that were not opted in.

### The cadence

Each books file has its own cadence, stored in the database beside the switch.
It has four parts, all counted in days from each invoice's due date:

| Part | Meaning | Default |
|---|---|---|
| Before | Days before the due date to send a reminder | 3 |
| After | Days after the due date to send a reminder | 7 |
| Repeat | Then keep reminding this many days apart, counted from the last "after" day (or from the due date when there is none) | every 7 days |
| Stop | Stop repeating once an invoice is this many days overdue; a repeat that falls on that day still goes | never: until paid |

With the default a client hears three days before the due date, a week after
it, and every week after that until the invoice is paid. Before and after may
each hold several days (`--before 7,3`, `--after 1,7,14`) or none. Days before
are whole numbers from 1 to 365, days after from 0 (the due date itself) to
365, and none may be listed twice; the repeat is 1 to 365 days; the stop needs
a repeat, is at most 365 days overdue, and must allow at least one repeat — no
earlier than the last "after" day plus one interval. A cadence with no repeat
sends nothing after its last "after" day.

```bash
nigel invoice remind cadence                         # the cadence, and dates for an invoice due 30 days out
nigel invoice remind cadence --due 2027-01-15        # dates for an invoice due then
nigel invoice remind cadence set --before 3 --after 7 --every 7
nigel invoice remind cadence set --before 7,3 --after 1,7 --every 14 --stop-after 60
nigel invoice remind cadence set --after 7,14,30     # no repeat: three reminders, then none
```

`cadence set` takes the whole cadence: a part left out is empty. Settings →
Reminders edits the same four parts, says the cadence in a sentence ("3 days
before, 7 days after, then every week until paid"), and lists the dates an
invoice due on a day you choose would be reminded on.

The invoice's own **Reminders** panel lists each step already dealt with and
the ones to come. A repeating cadence is shown as its next few steps and a
"Then every week until paid" line rather than an endless list.

There is one cadence per books file. The escape hatch is per invoice:
`remind off <number>` takes the invoice you are negotiating over out of the
cadence without turning the feature off, and `remind on <number>` puts it back,
picking up from whatever has not been dealt with yet.

#### Changing the cadence

**A cadence change never sends a reminder late.** A different cadence takes
effect on the day it is saved: a step of the new cadence that fell before that
day is passed over for every open invoice, not sent. Steps from that day on are
sent as usual, and a run still sends at most one reminder per invoice. So an
invoice that had its 1-day reminder under the old cadence today hears nothing
more until its 7-day one under the new.

Saving the same cadence again changes nothing. Books that sent reminders under
a cadence nobody saved — the former default, or `reminder_offsets` in
settings.json — pass over what fell before their first live run on this
version, which records that day. Books that have never sent a reminder are
not affected: turning reminders on still catches each overdue invoice up with
one email.

#### The former default and settings.json

The cadence used to be the `reminder_offsets` list in settings.json, with a
default of `[-3, 1, 7, 14, 30]`: 3 days before the due date, then 1, 7, 14 and 30
days after, and nothing more. The default is now 3 days before, 7 days after,
then weekly until paid.

`reminder_offsets` is **deprecated**. Until a cadence is saved in the books, a
value set there is still the books' cadence — negative offsets as days before,
the rest as days after, `0` as the due date itself, and no repeat — and
`nigel invoice remind cadence` and Settings → Reminders say so. A
`reminder_offsets` equal to the former default reads as unset, because every
save of settings.json wrote that value back whether anyone chose it or not.
Save a cadence in the books, then remove the key.

### What a run does

An invoice is in scope when all of these hold:

- money is owed on it — it is `sent`, `partial` or `overdue`
- it has a due date
- its own reminders switch is on
- the global switch is on

Paid in full, void, no due date, or either switch off: those stop it, and
nothing else does. A partially paid invoice keeps being chased, and the email
quotes what is still outstanding rather than the original total.

**An invoice with no payment link is skipped.** A reminder is a pointer to the
published page, and sending an invoice from Nigel is what publishes that page —
the same send creates the invoice's Stripe payment link. An invoice that has no
link got onto the books another way, in practice through
`nigel invoice import`, which marks an unpaid invoice as sent without publishing
anything. Reminding its client would mail a link that leads nowhere, so the run
lists it as `skipped: no payment link`, mails nobody, and does not count it as a
failure. Send the invoice from Nigel once and it joins the cadence. The payment
link is a stand-in here: nothing on the books records that a page was uploaded,
so an invoice whose link exists and whose page was later removed from the bucket
by hand is still reminded.

For each invoice in scope the run works out which offsets have passed and have
not been dealt with, **sends one email for the latest of them**, and marks the
earlier ones as passed over. A machine that was shut for three weeks therefore
sends one current message per invoice rather than three in a minute.

Offsets that fell on or before the day the invoice was sent are passed over too:
an invoice sent late, or backdated, is not chased the next morning for days that
went by before the client had it. An offset added to the cadence behind one
already sent — `3` dropped in after the `7` reminder went out — is marked passed
over and never sent: a gentle nudge does not follow an escalation.

**Each reminder is emailed at most once.** Before it sends, a run claims the
offset: it takes the database's write lock, reads the invoice's reminders again,
and records the offset as `sending`. A second run at the same moment — cron and
a manual run, or launchd catching up after a sleep — waits for the lock, sees
the claim and sends nothing. Once Mailgun accepts the email the row becomes
`sent`, so a second run on the same day sends nothing, and a rerun after a cron
misfire costs nothing.

What happens when something goes wrong depends on whether the email could have
gone:

- **Certainly not sent** — a client with no billing address, Mailgun refusing
  the message, a connection that was never made. Nothing is recorded, the run
  reports it and exits non-zero, and the reminder goes out on the first run
  after the cause is fixed. One unsendable invoice does not stop the others.
- **Sent, and recording that failed** — the database was busy, say. The line
  says `sent … but recording it failed`, the run exits non-zero, and the
  offset stays claimed, so no run sends it again.
- **Unknown** — Mailgun's answer never arrived. The line says `unconfirmed`,
  the run exits non-zero, and the offset stays claimed: a client might miss
  one reminder, but is never sent the same one twice. The Mailgun log says
  whether it went; the invoice's reminder history shows it as unconfirmed, and
  the cadence carries on with the next offset.

A run first checks Stripe for payments, so it never chases a client for a
balance they have already paid. It needs `stripe_secret_key` and refuses
without it. A sync that fails as a whole refuses the run and sends nothing; an
invoice whose own payments could not be checked is reported as not sent, and
the rest go. Payments the sync finds are recorded, their pages republished, and
any [operator notices](#operator-notices) delivered, as `invoice sync` would.
Beyond that a run only sends email: no payment link is created and no PDF is
attached. It needs the Mailgun keys, `public_base_url` and the Stripe key. With
reminders on and one of them missing, a run fails by naming it and records
nothing.

### The email

With no greeting and no sign-off saved, a reminder is four short lines of plain
text and nothing else:

```
Subject: Reminder: invoice 1249

Invoice 1249 was due 2026-08-14 — 28 days ago.

Amount outstanding: $2,400.00

Pay now: https://billing.example.com/i/ab12cd34/index.html

If you've already paid, please ignore this.
```

It goes to the same people the invoice went to: the billing contact, with the
client's other contacts copied. Before the due date the first line reads as a
heads-up instead — `Invoice 1249 is due 2026-08-14 — in 3 days.` — and on the
day itself, `is due today`. The distance is counted from the day of the run, so
a reminder sent late says how late the invoice really is.

The amount is the balance the published page and the PDF show, so a partly paid
invoice quotes what is left. There are no line items and no PDF attached: both
are one click away on the page, and repeating them makes a reminder read as a
second invoice. The wording is the same at every point in the cadence.

**The greeting and sign-off.** **Reminder email greeting** in Settings →
Letterhead (the `reminder_email_greeting` metadata key) opens every reminder,
and the shared [email sign-off](#the-email-sign-off) closes it. A reminder goes
unattended, so it always carries the saved values; empty, it reads as above.
The greeting takes the invoice greeting's placeholders and two more:

| Placeholder | Filled with |
|---|---|
| `${firstName}`, `${fullName}` | the billing contact's name; **the client's name when the contact has none**, so `Hi ${firstName},` never reads `Hi ,` |
| `${clientName}`, `${companyName}` | the client's name, your company name |
| `${invoiceNumber}`, `${amountDue}`, `${dueDate}` | as on the invoice email; `${amountDue}` is the balance the reminder quotes |
| `${dueStatus}` | where the invoice stands, as the body says it: `due in 3 days`, `due today`, `1 day overdue`, `2 days overdue` |
| `${daysOverdue}` | a bare number: the days since the due date, and `0` on the due date and on every reminder before it. It has no unit, so write `${dueStatus}` for words |

```
Subject: Reminder: invoice 1249

Hi Cedar Systems,

Invoice 1249 was due 2026-08-14 — 2 days ago.

Amount outstanding: $2,400.00

Pay now: https://billing.example.com/i/ab12cd34/index.html

If you've already paid, please ignore this.

Thanks,
Initech
```

A saved greeting or sign-off that fails its check — one written to the books
some other way — refuses the whole run before any email goes.

**Seeing the emails.** `remind run --dry-run --show-email` prints each email
the run would send in full after the list: recipients, subject and body, with
the greeting and sign-off filled. The link is the invoice's real page when
`public_base_url` is set, and `[the invoice's published page]` otherwise.
`--show-email` needs `--dry-run`.

### Running it from cron or launchd

`nigel invoice remind run` is built to run with nobody at the keyboard, so **it
never prompts**. On an encrypted database it takes the password from
`NIGEL_DB_PASSWORD` or `NIGEL_DB_PASSWORD_FILE`, as `nigel invoice schedule run`
does, and fails immediately when neither is set.

It is a separate job from `invoice schedule run`, on purpose: the two fail
independently, and reminders want to run daily where invoice generation may run
monthly.

```bash
#!/bin/sh
# ~/bin/nigel-remind-run.sh
set -eu
NIGEL_DB_PASSWORD="$(security find-generic-password -s nigel-db -w)" \
  nigel invoice remind run
```

```cron
# 08:00 every day
0 8 * * * /Users/you/bin/nigel-remind-run.sh >> /Users/you/Library/Logs/nigel-reminders.log 2>&1
```

A cron line installed before reminders are enabled is harmless: the run prints
`Reminders are off.` and exits clean. The reminder commands skip the
[launch-time sync](#sync-on-launch): a live run does its own Stripe sync, as
above, and a dry run syncs nothing at all. It previews against the payments
already recorded and says so.

`--dry-run --today YYYY-MM-DD` previews as of another date, answering "what
goes out next Monday?". `--today` is refused without `--dry-run`: a live run
always sends as of today, since the email states how many days overdue the
invoice is and the run records the day it sent.

## Trying it end to end in test mode

With Stripe test-mode keys and a scratch R2 bucket exported, the whole round trip
can be rehearsed against a throwaway data directory:

```bash
nigel client add "Test Client" --email you@example.com
nigel invoice new --client 1 --issue 2026-08-04 --item "Consulting:1:100"
nigel invoice send 1248        # publishes to R2, emails, creates the Stripe link
# pay via the emailed link with Stripe's test card 4242 4242 4242 4242, then:
nigel invoice sync             # records the payment and flips the invoice to paid
nigel invoice aging            # the settled invoice is out of the buckets
```

## Status

Status is derived from what has happened to the invoice, and is recalculated
whenever it is published or paid:

| Status | Meaning |
|---|---|
| `draft` | Created but never published |
| `sent` | Published, nothing paid |
| `partial` | Published, paid in part |
| `overdue` | Published, past its due date, with a balance |
| `paid` | Paid in full (settled to within half a cent) |
| `void` | Cancelled; cannot be sent, paid, or edited |

Status is **stored**, not computed when you read it. It is re-derived only by a
write to the invoice, and each write names the day it derives against: `invoice
send` uses the publish date, a payment uses the payment's own date (so entering
last month's cheque today does not advance anything else), and an edit or a void
uses the day the command runs. `invoice sync` re-derives only for an invoice it
records a new Stripe payment against.

An invoice that simply passes its due date with nothing else happening to it
therefore keeps the status it was last written with — nothing recomputes it in
the background, and reading the list does not recompute it either. **A/R aging is
the report to trust for how late something is**: it measures every open invoice
against today's date directly rather than reading the stored word.

## A/R aging

```bash
nigel invoice aging                    # print the table
nigel report aging                     # the same report, browsable
nigel report aging --mode export       # PDF into <data_dir>/exports/
```

Buckets the outstanding balance of every open invoice by how long it has been due
— `current`, `1-30`, `31-60`, `61-90`, `90+` days past due. Invoices with no due
date age from their issue date. Drafts, void invoices and anything settled in
full are left out. Both commands are always as of today; there is no as-of date
to pass. The JSON API's `GET /api/invoices/aging` does take an optional `asOf`,
which is the one place that differs — see [`api.md`](api.md).

Both commands print the same numbers — `invoice aging` prints the report's own
table:

```
Acme Consulting LLC

A/R Aging — as of 2026-08-07

Summary
+-------------------+----------+-----------+
| Bucket            | Invoices | Amount    |
+==========================================+
| current           | 1        | $1,500.00 |
|-------------------+----------+-----------|
| 1-30              | 1        | $1,500.00 |
|-------------------+----------+-----------|
| 31-60             | 0        | $0.00     |
|-------------------+----------+-----------|
| 61-90             | 0        | $0.00     |
|-------------------+----------+-----------|
| 90+               | 1        | $3,200.00 |
|-------------------+----------+-----------|
| Total Outstanding | 3        | $6,200.00 |
+-------------------+----------+-----------+

Open Invoices
+---------+---------+------------+------+-----------+
| Invoice | Client  | Due        | Days | Balance   |
+===================================================+
| #1250   | Initech | 2026-05-04 | 95   | $3,200.00 |
|---------+---------+------------+------+-----------|
| #1249   | Acme Co | 2026-07-20 | 18   | $1,500.00 |
|---------+---------+------------+------+-----------|
| #1248   | Acme Co | 2026-08-27 | —    | $1,500.00 |
+---------+---------+------------+------+-----------+
```

`nigel report aging` opens the interactive view on a terminal (scroll with
↑/↓, `q` closes) and falls back to this text when piped. The dashboard offers
it under both `v` (view a report) and `e` (export a report), and the home
screen shows the outstanding total whenever any invoice is open.

## Importing from InvoiceShelf

```bash
nigel invoice import --from-invoiceshelf ~/invoiceshelf/database.sqlite
```

Copies customers, invoices, line items, and payments out of an InvoiceShelf SQLite
database, converting its integer cents to Nigel's dollar amounts. Imported
invoices keep their original numbers and arrive already published — `paid` or
`sent`, following InvoiceShelf's paid status — with their payments recorded under
method `other`. The next number Nigel assigns continues above the highest number
imported. The command reports what it moved:
`Imported 12 clients, 87 invoices, 91 payments. Next invoice number: 1361`.

Run it once, against a fresh Nigel database — it does not reconcile against
invoices that already exist.

## Hosting: billing.example.com → R2

Published invoices are static files in an R2 bucket. Nigel uploads them with the
S3 API to `https://{r2_account_id}.r2.cloudflarestorage.com`, using the R2 access
key pair, and builds client-facing links from `public_base_url`.

The two sides meet at Cloudflare: expose the bucket at a hostname you control —
a custom domain on the bucket, or an equivalent route into it — so an object
stored at key `i/{token}/index.html` is served at, for example,
`https://billing.example.com/i/{token}/index.html`, and set `public_base_url` to
`https://billing.example.com/i`. Keep the `i/` prefix in `public_base_url` aligned
with that mapping — Nigel writes keys under `i/`, and the base URL only tells it
what public address that prefix answers on.

The letterhead logo is the one object outside a token directory: it lives at
`i/logo-<hash>.png` (or `.jpg`, following the image's type), so a published page
fetches it from `https://billing.example.com/i/logo-1a2b3c4d.png`. It is your own
mark and carries no client data, which is what makes one shared object the right
shape — nothing about it says which invoice, or whose, is being looked at. The
name is the content, so these objects are immutable: a rebrand adds one rather
than replacing one, and nothing Nigel does removes them.

Nigel names the file, not its directory: every link it prints, returns and
reports ends in `/index.html`. A plain R2 custom domain serves objects by key
and has no directory-index behaviour, so `…/{token}/` would 404 while the object
beside it resolves. The file form works on a bare custom domain, on S3 static
hosting, behind a Worker, and on a synced local copy, without asking anything of
the host.

If you would rather hand out the directory form, add an edge rewrite — a
Cloudflare transform rule or a Worker that appends `index.html` to a path ending
in `/`. That is an option, not a requirement: with the rewrite in place both
addresses resolve to the same object, and Nigel keeps linking to the file.

Tokens are random and unguessable, and nothing enumerates the bucket, so an
invoice is readable only by someone holding its link.

To bill from a different domain, point that hostname at your bucket and set
`public_base_url` (or `NIGEL_PUBLIC_BASE_URL`) to its `…/i` prefix.

## Documents

A document is a PDF filed for a client — a proposal, an estimate, an
agreement — and sent to one **signer** and any number of **collaborators**, each
with a link of their own. The signer can accept it or ask for changes on their
page; a collaborator can only ask for changes. You can revise it, record a
response that arrived by email, and countersign it once it is accepted. There is
no payment in a document, so **Stripe is not needed**.

A send can also **copy** (CC) any number of people. A CC follows the signing but
takes no part in it; see [CCs](#ccs).

An acceptance is a **simple electronic signature with an audit trail**: the
signer's typed name, their consent to sign electronically, the time, their IP
address and browser, bound to the SHA-256 checksum of the exact PDF they were
shown. The signer's page tells them their typed name is their signature on the
document. The form also asks for an optional **title**, the role the signer signs
in ("Director of Operations"); it is recorded beside the name and shown wherever
the signature is. Under the fields the form says **Signing on behalf of** the
client, and the stamped page, the signing record and the confirmation email name
the signer as acting on the client's behalf. The client's name is the one it
had when the version was sent, so renaming the client later changes no published
page or record. Nigel does not verify who typed the name — anyone holding the link
can — and it is not a qualified (eIDAS) signature, so a contract that needs
identity verification or a qualified signature belongs in a service that
provides it.

Each recipient page carries the [letterhead](#the-letterhead) logo above the
company name. A send points it at the logo invoices already published when that
object is the current image on the same host as the document pages, and
otherwise embeds the image in the page; a preview always embeds it. The page is
opened in a browser rather than shown as an email body, so the embedded image
renders. With no logo set the page shows the company name alone.

Below the PDF and its download link, an open page offers **Accept** and
**Request changes** buttons to the signer, and **Request changes** alone to a
collaborator. Each button opens its own form and closes the other; the
statement of what accepting records sits inside the Accept form, beside the
consent checkbox. Once a response is recorded the buttons and forms give way to
a confirmation. Without JavaScript the page shows no form and asks the reader to
reply to the email instead. Printed, the page keeps the letterhead, the details
and the document's status, and drops the embedded PDF and the controls.

A document's status is derived from what has been recorded and is one of
`draft`, `sent`, `changes_requested`, `accepted`, `declined`, `executed` or
`withdrawn`. `declined`, `executed` and `withdrawn` are terminal.

### Configuration

Documents share the Mailgun and R2 keys from [Configuration](#configuration)
and add three:

| settings.json key | Environment variable | Required for | Default |
|---|---|---|---|
| `r2_private_bucket` | `NIGEL_R2_PRIVATE_BUCKET` | `send`, `sync` | — |
| `documents_base_url` | `NIGEL_DOCUMENTS_BASE_URL` | `send` | `public_base_url` with its trailing `/i` read as `/d` |
| `document_response_url` | `NIGEL_DOCUMENT_RESPONSE_URL` | online responses | — |

- **Send** needs `mailgun_api_key`, `mailgun_domain`, `from_email`,
  `r2_account_id`, `r2_access_key`, `r2_secret_key`, `r2_bucket`,
  `r2_private_bucket` and a documents base. A missing key is named, and nothing
  is published or emailed.
- **Sync** needs only the private store: `r2_account_id`, `r2_access_key`,
  `r2_secret_key` and `r2_private_bucket`.
- **`documents_base_url`** is the address the bucket's `d/` prefix is served
  at. A send that runs on a base not ending in `/d` prints a warning (and the
  API returns it in `configWarnings`) but goes ahead, since a rewrite can map the
  prefix onto another path. It is checked like `public_base_url`: trimmed,
  refused by name if it carries a control character or is not an absolute
  http(s) address.
- **`document_response_url`** is optional, trimmed, and refused by name at send
  if it carries a control character. Without it a published page can be
  read and its PDF downloaded, but has no form. Send says so in its
  confirmation.

```json
{
  "r2_private_bucket": "documents-private",
  "documents_base_url": "https://docs.example.com/d",
  "document_response_url": "https://docs.example.com/d/respond"
}
```

The web UI disables **Send** and **Sync** until their keys are set, from the
`documents` report on `GET /api/status`, and names the missing keys.

### What is stored where

Everything a document publishes lives under the `d/` prefix, beside `i/` for
invoices. A document has one random token and each recipient has another; the
pair is the capability in a recipient's link.

| Object | Bucket | Written by |
|---|---|---|
| `d/{token}/v{n}/document.pdf` | public | Nigel, once per version, never changed |
| `d/{token}/v{n}/signing-record.pdf` | public | Nigel, when that version is countersigned, and again by `document signing-record`; the redacted record, without IP address or browser |
| `d/{token}/v{n}/executed.pdf` | public | Nigel, beside the record: the signed PDF with the redacted record appended |
| `d/{token}/{recipient-token}/index.html` | public | Nigel, on send and again whenever the document changes state |
| `d/{token}/manifest.json` | private | Nigel |
| `d/{token}/v{n}/{recipient-token}.json` | private | the Worker, once per recipient per version |
| `d/{token}/v{n}/closed` | private | the Worker, on the first response to that version, holding its action |

The links Nigel prints and emails name the file —
`https://docs.example.com/d/{token}/{recipient-token}/index.html` — for the
reason the invoice links do. The private bucket has **no public domain**: it is
read and written only with the R2 keys and by the Worker's binding.

Every version of every filed PDF also stays in the data directory under
`documents/<id>/v<n>.pdf`, and its checksum is verified on each read. An
executed version's full signing record is kept beside it as
`documents/<id>/v<n>-signing-record.pdf`, and its full executed copy as
`documents/<id>/v<n>-executed.pdf`.

The **manifest** tells the Worker whether a recipient may still respond:

```json
{
  "version": 2,
  "checksum": "sha256:9c1f…",
  "state": "open",
  "recipients": [
    { "token": "…", "role": "signer", "name": "Pat Example" },
    { "token": "…", "role": "collaborator", "name": "Sam Example" }
  ]
}
```

`state` is `open` while the latest sent version can be answered and `closed`
otherwise: after a response is recorded, a revision, a withdrawal, or a failed
send.

A **response** is what the Worker writes when a recipient answers:

```json
{
  "action": "accept",
  "version": 2,
  "checksum": "sha256:9c1f…",
  "recipientToken": "…",
  "typedName": "Pat Example",
  "title": "Director of Operations",
  "consent": true,
  "note": null,
  "receivedAt": "2026-10-05T17:04:11Z",
  "ip": "203.0.113.7",
  "userAgent": "…"
}
```

`action` is `accept` or `request_changes`; a change request has a `note` of 1 to
4000 characters of plain text and no `typedName` or `consent`. `title` is
optional: the page posts it only when the signer typed one, and the Worker
records it as at most 200 characters of plain text, trimmed, which Nigel checks
again on sync. The Worker
refuses a request when the document is unknown (404), the manifest is `closed`
or the recipient already answered that version (409), the version was already
accepted (409 `accepted`) or someone requested changes on it (409
`changes_requested`), the link is not a recipient's or a collaborator tries to
accept (403), the version or checksum is stale (409), the typed name is blank or
not plain text, the title is over 200 characters or not plain text, consent is missing or the note is unusable (422), or the
recipient is over 10 requests a minute (429). The typed name is recorded as
typed; it does not have to match the signer's name on file.

### Filing, previewing and sending

```bash
nigel document kinds                       # Proposal, Estimate, Agreement, …
nigel document add --client 1 --kind Proposal --title "Website rebuild" --file ~/proposal.pdf
nigel document replace 3 --file ~/proposal-fixed.pdf   # Swap the draft's PDF
nigel document preview 3                   # Writes the pages and PDF locally; no network, no configuration
nigel document send 3                      # Confirm, then publish and email
nigel document send 3 --message "Here is the SOW we discussed."
nigel document send 3 --no-message         # No greeting
```

`add` files the PDF as a draft and prints its checksum. `replace` swaps the PDF
of a draft for another, keeping its client, kind and title, and prints the new
checksum. A draft is the latest version while it is unsent: a newly filed
document, or a revision that has not been sent yet. The version keeps its
number, and the old file is not kept: an unsent version has no responses or
signed copy. If an earlier send of the draft failed part-way, it may already
have emailed the old PDF to someone; the next send gives everyone the new one.
The new PDF passes the same checks as one being filed: it must be a PDF, the
client must not be archived, and it must not already be filed for the client on
another live document; the file the draft already has, or one identical to an
earlier version, is refused too. Once the latest version is sent, `replace` is
refused, naming the sent version: change the document with `revise` instead. A
refused replace leaves the draft's PDF as it was. A new database starts with
three kinds — Proposal, Estimate and Agreement. `kinds` lists the document
kinds, including inactive ones; `kinds add`, `kinds rename <id> <name>`,
`kinds deactivate <id>` and `kinds reactivate <id>` manage them; deactivating an
inactive kind or reactivating an active one is refused. The web UI's Documents
screen lists the inactive kinds under the filing form, each with a
**Reactivate** button. `list` takes `--client`, `--status` and `--kind`, and
`show` prints every version, its recipients and every response.

`preview` writes `<data_dir>/previews/document-<id>/` (or `<output-dir>/document-<id>/`): one
page per recipient role, filled in with the client's billing contact as a
stand-in, and the PDF at `v<n>/document.pdf`. It is the page a recipient will
receive, rendered by the code `send` publishes with.

`send` defaults the signer to the client's billing contact; `--signer
"Name <email>"` names someone else, `--collaborator "Name <email>"` (repeat
it) adds collaborators, and `--cc "Name <email>"` (repeat it) copies someone.
With no `--cc`, the send copies whoever the last sent version copied, so a
revised document goes to the same CCs; `--no-cc` copies nobody. Each email opens with the saved document greeting;
`--message` replaces it for this send and `--no-message` leaves it out (see
[The email greeting](#the-email-greeting)). It checks the configuration first,
so a missing key is named before anything is asked, then prints each recipient's
email as it will go out — with `[link created when sent]` for the personal link
— and who gets what, and asks; `--yes` skips the question, still prints the
emails, and is required when stdin is not a terminal. A document can be sent
once, from `draft`, and not for an archived client.

### The document emails

Every email a document sends has an editable template: to the signer, to a
collaborator, to each CC when it is sent, declined or withdrawn, and the signed
copy to everyone. Each takes `${documentTitle}`, `${version}` and the greeting,
sign-off and name placeholders; the signer's must include `${signingLink}`, the
collaborator's `${reviewLink}`, and the CC's `${ccLink}`, since a document
email without its link cannot be answered. `${ccLine}` lists who is copied, or
is left out when nobody is. The document's PDF is attached by Nigel whatever
the template says. The full list, the rules and the built-in wording are in
[Email templates](#email-templates); the send preview shows each email as the
saved templates write it.

### CCs

A CC is someone copied on the signing: they see the document and where signing
stands, and hear when it ends, but cannot accept, decline, comment or request
changes. CCs are named at send, in the web app's send dialog, with `--cc`, or as
`cc` in the API, and are stored with the version beside its signer. A version
copies at most 10 people (`record::MAX_CCS`); more is refused before anything is
published. A send with none named copies the people the last sent version
copied, so a revised document carries them over; a carried-over CC who is now
the signer or a collaborator is left out of the copies, and the send says so.
The web app's send dialog starts with them listed, from the document itself, and
refuses to send if the client's contacts could not be loaded.

Each CC gets:

| When | Subject | What it carries |
|---|---|---|
| The version is sent, once the send is recorded | `Sent for signature: <title> for <company>` | That it went to the signer for signature, their read-only link and the PDF. The saved greeting is not used: it is written to the people asked to respond. A CC who cannot be emailed is a warning in the send's result, with their link; the send stands |
| It is executed | `Signed: <title> for <company>` | The confirmation every recipient gets, with the executed copy carrying the **redacted** signing record, as a collaborator's does |
| It is declined | `Declined: <title> for <company>` | That it will not be signed, and their link. The decline note is not quoted |
| It is withdrawn | `Withdrawn: <title> for <company>` | The same, saying it was withdrawn |

A change request sends a CC no email; their page shows it.

The **read-only page** has the same letterhead, PDF, downloads and status as the
signer's, names the signer, and has no form, no buttons and no script, so the
time of an online change request shows in UTC rather than the reader's zone.
While the version is open it says who was asked to sign. Once changes are
requested it says that they were and by whom, **without the request's text**:
`render::CC_SEES_CHANGE_REQUEST_TEXT` turns the quote on. Revise, supersede,
withdraw and execution rewrite a CC's page with everyone else's, worded for
someone who only follows along.

Every page and every sent email lists the CCs, the way an email shows its Cc
line. Pages list **names only**: a CC given no name shows as `CC <n>`, their
place in the list, so no CC's address is on a published page. Emails give each
CC's name and address. `render::CC_PAGES_SHOW_ADDRESSES` set to `true` puts the
addresses on the pages too. Each CC is
emailed separately; nobody is put on another person's message, because that
message carries a personal link.

A CC's **token** is their own, generated at send like a recipient's, and is the
only thing their page is published under. CCs live in their own table,
`document_cc_recipients`, never in `document_recipients`, so a CC's token is
never written to the response manifest and the Worker refuses any response
posted with it (`403`), and `sync` only fetches responses for the version's
recipients, so a response stored under a CC's token would never be read. The
CC's page names neither the signer's nor a collaborator's token.

A send runs these steps in order and reports the one that failed:

1. **load** the document and its latest version;
2. **render** each recipient's page;
3. **freeze** the recipients for this version;
4. **publish** the PDF and each page to the public bucket;
5. **manifest** — write the `open` manifest to the private bucket;
6. **email** the signer and each collaborator their own link with the PDF attached;
7. **record** the version as sent, with the greeting its emails carried;
8. **cc** — email each CC their read-only link.

CCs are emailed after the record step, so the send never depends on a CC's
mailbox: a CC email that fails is a warning, not a rollback, and a failure
before it means no CC was emailed.

A failure anywhere up to the record step **rolls back**: the recipients it froze
are removed, the manifest is written back as `closed`, and the version stays an
unsent draft that can be sent again. Anything the rollback could not undo is
printed. If emails had already gone out, the addresses are listed and their
links no longer take responses — tell those people to disregard the email.

### Revising, recording by hand and withdrawing

```bash
nigel document revise 3 --file ~/proposal-v2.pdf
nigel document accept 3 --name "Pat Example" --title "Director of Operations"
nigel document request-changes 3 --name "Pat Example" --note "Move the start date"
nigel document decline 3 --note "Going another way"
nigel document countersign 3 --name "Sam Example" --title "Managing Partner"
nigel document withdraw 3
```

`revise` adds the new PDF as the next version, a draft. Until it is sent, the
live pages show that the document is being revised, the manifest is `closed`,
and the earlier version cannot be answered. Sending it again issues links for
the new version and rewrites every page of each earlier version to say it has
been superseded by the new one, with no form — including the pages of anyone
the new version was not sent to. A page that could not be rewritten is a
warning on the send naming its version (`Warning: version 1: could not
republish Pat Example's page (…)`), never a failure. Every later republish
of the document's pages — a response recorded by hand or by sync, a
countersignature, `nigel document signing-record` — rewrites the earlier
versions as superseded again, which repairs it. It works from `sent` and
`changes_requested`.

`accept`, `request-changes` and `decline` record a response that arrived outside
the response page. Each takes `--date` (default: today; `YYYY-MM-DD` or an RFC 3339
timestamp), is recorded with the method `manual`, closes the manifest and
rewrites the recipients' pages to show the outcome. `accept` records the named
signer's assent against the version's checksum, with `--title` for the role they
signed in; `countersign` takes `--title` too. `decline` is terminal.

`countersign` records your own signature on an `accepted` document and makes it
`executed`. Then, in order:

1. **The signing record** is generated in its two variants (below): the full
   one is kept in the data directory and the redacted one is published beside
   the version's PDF. So is the **executed copy** of each, the signed PDF with
   that record appended (below).
2. **The pages** are republished showing both signatures, with a **Download the
   PDF** button and, once each file is published, **Download the executed
   copy** and **Download the signing record** buttons.
3. **A confirmation email** goes to every recipient of the executed version, one
   message each, with the subject `Signed: <title> for <company>` (just
   `Signed: <title>` when no business name is set), a short plain-text body
   naming who signed, with their page link, and the executed copy attached —
   the one with the full record for the signer, the redacted one for each
   collaborator and each CC. When no executed copy could be made, the signed PDF and the
   signing record are attached as two files instead. It needs `mailgun_api_key`, `mailgun_domain` and `from_email`, and
   nothing from R2 except for the page link, which is left out when R2 is not
   configured.

Each of the three is best-effort and never undoes the countersignature. What
did not happen is printed as a warning (in the web UI, a notice on the
document), one sentence per situation, each saying what it means and what to
do:

- R2 unset, partly set (naming the missing keys) or refused: the record was not
  published and is kept in the data directory.
- An upload or a page republish that failed: the sentence ends with how to
  republish (below).
- Mailgun unset, partly set (naming the missing keys among `mailgun_api_key`,
  `mailgun_domain` and `from_email`) or refused: no signed copy was emailed;
  send the two PDFs yourself.
- A message Mailgun refused: one warning per recipient with their name and
  address, then a summary such as `emailed the signed copy to 1 of 2
  recipients; not sent to Sam Example <sam@example.test>`.
- An email larger than Mailgun's 25 MB once its attachments are encoded is not
  sent at all.

#### The signing record

The signing record is a one-page PDF that sits **beside** the signed file. The
signed PDF itself never changes: every signature is bound to its SHA-256
checksum, and the record names that checksum so anyone can verify the copy they
hold. It shows the document's title, kind, client, version and checksum, then
the client's acceptance and your countersignature, each with the name, the
title when one was given (and for the acceptance, the client it was given on
behalf of), the typed name, the method (`online` or `manual`), the time, and for an online
acceptance the IP address and browser. Text a recipient supplied — the typed
name, the browser string — is printed as plain text with control characters
removed. It is downloaded as `<Title>-v<n>-signing-record.pdf`, e.g.
`Website-rebuild-v3-signing-record.pdf`.

The record comes in two variants, because the signer's IP address and browser
are personal data about the signer and the published copy can be fetched by
anyone holding a page link:

| Variant | Contents | Who gets it |
|---|---|---|
| Full | Everything above, including the IP address and browser of an online acceptance | You: the copy in the data directory, **Download signing record** in the web UI and `GET /api/documents/{id}/signing-record.pdf`. The signer: inside the executed copy attached to their confirmation email, or as its own attachment when no executed copy could be made |
| Redacted | The same, without IP address and browser, and a line saying the sender keeps them in the full record | The published `d/{token}/v{n}/signing-record.pdf` that every recipient page links. Each collaborator: inside the executed copy attached to their confirmation email, or as its own attachment when no executed copy could be made |

Both name the same checksum and the same signatures, so either verifies the
signed file.

#### The executed copy

The **executed copy** is the signed PDF with the signing record appended as its
last pages, in one file, as e-signature services hand back an executed document.
It is downloaded as `<Title>-v<n>-executed.pdf`.

The signed PDF stays exactly as it was sent. Appending pages changes a file's
bytes, so the executed copy is a **new file with its own checksum**, never a
replacement: the signatures stay bound to the signed PDF's checksum, which the
appended record names, and a reader verifies the original pages against that.
There are two, matching the record's variants: the full one is kept in the data
directory beside the record as `documents/<id>/v<n>-executed.pdf` (**Download
executed copy** in the web UI and `GET /api/documents/{id}/executed.pdf`) and
emailed to the signer; the redacted one is published as
`d/{token}/v{n}/executed.pdf` and emailed to collaborators.

A file cannot name its own checksum, so Nigel stores the executed copies' on the
version: `executedChecksum` for the full copy, set when it is written to the data
directory, and `executedPublicChecksum` for the redacted copy, set once it is
published. `nigel document show` prints them beside the version, and the API
carries them under those names.

When no executed copy can be made — the signed PDF is encrypted, unreadable or
cannot be merged, or the copy cannot be written — the countersignature stands,
the warning says why, any earlier executed copy and both checksums are cleared,
and the signed PDF and the record go out as two files. **Download executed copy**
and `GET /api/documents/{id}/executed.pdf` still build a copy from the kept
record when one can be made, without writing it.

The record and the executed copy need the `pdf` feature, which the release
builds have. A build without it skips both with a warning and emails the signed
PDF alone.

If the record could not be generated or published, regenerate it and publish it
again, from the terminal or with **Republish signing record** on the document in
the web UI:

```bash
nigel document signing-record 3
```

It rewrites the full signing record and the full executed copy in the data
directory and, when R2 is configured, uploads the redacted ones and republishes
the pages linking them. It emails nobody. It says `Published it as …` only when
every upload succeeded, says the record was written locally when R2 is not
configured, and exits non-zero when R2 is configured, even partly, and the
record or the executed copy was not published.

`withdraw` is terminal and works from `draft`, `sent` and `changes_requested`.
It replaces every published page with a withdrawn notice and closes the
manifest. It asks first; `--yes` skips the question.

The published pages and the manifest are updated on a best-effort basis after
the change is recorded. If R2 is unreachable the command still succeeds and prints
what could not be updated.

### Syncing responses

Online responses wait in the private bucket until Nigel pulls them:

```bash
nigel document sync
```

It checks every `sent` or `changes_requested` document, records each new
response with its checksum, IP address and browser, closes the manifest and
rewrites the pages. A response is recorded once however many times it is
pulled. A document whose responses cannot be fetched is reported and the run
moves on; the run fails only if every document it reached failed.

Like invoice sync, it also runs **at launch** before any command that reads or
writes the books, within a 10-second budget, printing
`notice: recorded 2 new document response(s)` when it finds something, a
`notice: document #4: ...` line for each response it refused and why, and a
`notice:` line instead of failing the command when it cannot reach the bucket.
A refused response stays in the bucket, so its notice repeats at each launch
while that version is still the one awaiting a response.
It is silent when the private store is not configured. `document preview` and
`document sync` skip the launch hook, and so does `nigel serve`; the web UI has
a **Sync** button.

To pick up responses while nobody is at the keyboard, run it from cron beside
`invoice schedule run`. It never prompts, and an encrypted database takes its
password from `NIGEL_DB_PASSWORD` as the invoice job does:

```cron
# every 15 minutes
*/15 * * * * /Users/you/bin/nigel-document-sync.sh >> /Users/you/Library/Logs/nigel-documents.log 2>&1
```

```bash
#!/bin/sh
# ~/bin/nigel-document-sync.sh
set -eu
NIGEL_DB_PASSWORD="$(security find-generic-password -s nigel-db -w)" \
  nigel document sync
```

### In the browser

**Documents** in the web UI lists documents with status and kind filters. Filing
a PDF uses the file picker (drag-and-drop works in a browser only, not in the
desktop app). The document screen shows every version, its recipients with their
page links, and every response; **Send…**, **Edit…**, **Replace PDF…**, **Revise…**, **Record acceptance…**,
**Record change request…**, **Record decline…**, **Countersign…**, **Withdraw…**
and **Sync** are enabled by the server's guards, and Send and Sync stay disabled
until their keys are configured. A preview shows the page the signer will
receive before anything is sent. An executed document offers **Download executed
copy**, **Download PDF** and **Download signing record**; a refusal to build the
executed copy shows as a notice on the document.

### Deploying the response Worker

Online responses need a Cloudflare Worker, `workers/document-response/`, that
accepts `POST /d/respond`. It binds the private bucket and nothing else, so it
can read a manifest and write a response but cannot touch a published page or
PDF. Deploy it once:

1. **Create the private bucket** in R2 with **no public domain and no custom
   domain**, and set it as `r2_private_bucket`.
2. **Edit `workers/document-response/wrangler.toml`**: set the `routes` pattern
   to `<your documents hostname>/d/respond` with its zone, set `bucket_name` to
   the private bucket, and give `ratelimits` a `namespace_id` no other rate
   limit in your Cloudflare account uses.
3. **Deploy it:**

   ```bash
   cd workers/document-response
   npm ci
   npx wrangler deploy
   ```

4. **Confirm the Worker is write-once against real R2** before pointing
   anything at it. The test suite runs against an in-memory bucket, which cannot
   show that R2 honours the conditional put (`onlyIf: { etagDoesNotMatch: "*" }`)
   the Worker relies on. Run `npx wrangler dev --remote` in the same directory,
   send a document to yourself, and post the same response twice with `curl`:
   the first answers `200` and the second `409` with `already_responded`. If the
   second also answers `200`, stop: a recipient could overwrite their answer.
5. **Then set `document_response_url`** to `https://<your documents
   hostname>/d/respond`. Documents sent before it was set keep pages without a
   form; revise and send them again to give them one.

Redeploy it (step 3) whenever you update Nigel, so the Worker records every
field the pages post, including a title typed online.

The hostname is the one that serves the public bucket, so the route sits beside
the bucket's own objects under `/d/`. Nothing about the Worker holds a secret:
the recipient's link is the credential.
