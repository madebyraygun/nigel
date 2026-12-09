---
id: TASK-139.1
title: 'Reminder engine, schema and `nigel invoice remind run`'
status: Done
assignee:
  - '@karim'
created_date: '2026-09-11 16:21'
updated_date: '2026-12-09 21:26'
labels:
  - invoicing
milestone: m-4
dependencies: []
parent_task_id: TASK-139
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The selection rules and the table behind them, plus the cron entry point. Design: `docs/superpowers/specs/2026-09-11-invoice-payment-reminders-design.md`.

`invoice_reminders` with UNIQUE(invoice_id, offset_days) carries the idempotency, the way schedule runs dedupe on (schedule, period). A row means an offset is discharged — outcome 'sent' or 'superseded' — whether or not an email left the building. `invoices` gains `reminders_enabled` for the per-invoice escape hatch; `Settings` gains `reminder_offsets` and a global `reminders_enabled` that defaults to off.

The run takes every in-scope invoice, computes due_date + offset for each configured offset, takes those now passed with no row, sends the largest and supersedes the rest. Two consequences of that rule are the ones that bite: a partially paid invoice keeps reminding on the remainder, and an offset added behind one already sent must be superseded rather than firing a gentle nudge after an escalation.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 invoice_reminders exists with UNIQUE(invoice_id, offset_days); a second run the same day writes nothing and sends nothing
- [x] #2 Three passed offsets send one email — the largest — and write superseded rows for the rest
- [x] #3 An offset earlier than the latest already sent for an invoice is superseded, never sent
- [x] #4 A partially paid invoice keeps reminding and quotes the remainder, not the original total
- [x] #5 Paid, void, no due date, the per-invoice switch and the global switch each stop it
- [x] #6 reminders_enabled defaults to off; a database upgraded from before the feature sends nothing
- [x] #7 A client with no billing address is reported, writes no row, and still sends once the address is fixed
- [x] #8 `nigel invoice remind run` never prompts, takes --today and --dry-run, and works on an encrypted database via NIGEL_DB_PASSWORD
- [x] #9 `nigel invoice remind on|off <number>` sets the per-invoice switch, and the global switch can be turned on from the CLI
- [x] #10 docs/invoicing.md and docs/commands.md cover the cadence, the cron setup and both switches
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Engine in crates/nigel-core/src/invoicing/reminders.rs, migration 27, settings keys reminders_enabled and reminder_offsets, CLI in crates/nigel/src/cli/invoice_remind.rs. The global switch is turned on with 'nigel invoice remind enable'. Beyond the spec, decided with the PM: an invoice with no Stripe payment link is listed as skipped and never mailed, because the InvoiceShelf import marks invoices sent without publishing a page; the link is a proxy for 'has a page', not a record of it. The email body here is a placeholder that TASK-139.2 replaces.

After review: the global switch is metadata.reminders_enabled in the database, not a settings key; settings keep reminder_offsets only. Rows gain the 'sending' outcome and claimed_at for the claim-before-send.
<!-- SECTION:NOTES:END -->
