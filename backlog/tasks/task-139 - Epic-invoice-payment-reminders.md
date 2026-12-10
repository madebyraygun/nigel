---
id: TASK-139
title: 'Epic: invoice payment reminders'
status: Done
assignee:
  - '@karim'
created_date: '2026-09-11 16:20'
updated_date: '2026-12-09 21:26'
labels:
  - epic
  - invoicing
milestone: m-4
dependencies: []
references:
  - docs/superpowers/specs/2026-09-11-invoice-payment-reminders-design.md
  - TASK-5 (closed without work)
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
An invoice that goes unpaid is chased by hand or not at all. TASK-5 'Invoicing: Automatic Reminders' carries a Done status but nothing was built — it was migrated from an archived GitHub issue with no acceptance criteria and marked done in a bulk sweep alongside five tasks that had shipped. There is no `remind` subcommand and no reminder code in the workspace.

The design is in `docs/superpowers/specs/2026-09-11-invoice-payment-reminders-design.md`. In short: the no-daemon pattern recurring schedules established — a cron-invoked command that does whatever is due, idempotent on a natural key, never prompting, working on an encrypted database via NIGEL_DB_PASSWORD. A global cadence of day offsets relative to the due date, a per-invoice off switch, and one table recording which offsets are discharged.

Reminders send unattended, which is where they part company with schedule runs. A generated invoice states new figures nobody has checked; a reminder states nothing new, quoting a balance the database already knows. So there is no queue, no release step and no review surface.

Recurring schedules shipped their engine and CLI with no web UI and the gap went unnoticed for months. The surfaces here are named children, not an implied follow-up.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Reminders are off until switched on, and an upgrade never turns them on by itself
- [x] #2 Every child below is closed before this epic is
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Direction (decision-12): reminders need only published-item data (recipient, amount, due date, paid status), so in 3.0 Nigel Cloud can send them with no device online. Do not make the reminder engine depend on reading books data at send time.

Shipped on the invoice-reminders branch as TASK-139.1 through 139.4. The global switch is reminders_enabled in settings.json, serde-default false, turned on with 'nigel invoice remind enable'. An invoice with no Stripe payment link is skipped, since the InvoiceShelf import marks invoices sent without publishing a page.

After review: the global switch moved from settings.json to metadata.reminders_enabled in the books, so loading other books never carries it over. remind enable previews the first run and asks (--yes for scripts). A live run syncs Stripe first and needs stripe_secret_key; each offset is claimed as 'sending' under BEGIN IMMEDIATE before it is emailed, so a reminder goes at most once. --today needs --dry-run, and offsets on or before published_at are passed over.
<!-- SECTION:NOTES:END -->
