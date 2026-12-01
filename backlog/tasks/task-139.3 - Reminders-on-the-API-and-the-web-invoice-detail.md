---
id: TASK-139.3
title: Reminders on the API and the web invoice detail
status: Done
assignee:
  - '@karim'
created_date: '2026-09-11 16:21'
updated_date: '2026-12-01 22:25'
labels:
  - invoicing
  - web
milestone: m-4
dependencies: []
parent_task_id: TASK-139
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The surface recurring schedules never got. The invoice detail shows what has been sent and what is still pending, and offers the per-invoice switch.

Per the component-first workflow: the history and the toggle live in `@nigel/ui` as `wc-*` components with co-located previews and `describePreviewA11y`, read theme tokens, and adopt controlsCss wherever they render a `wa-*` primitive. Nothing bespoke lands in `web/apps/app/src/components/`.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 The invoice detail payload carries reminder state: offsets discharged, when, and which are still pending
- [x] #2 An endpoint sets the per-invoice reminders switch
- [x] #3 The web invoice detail shows reminder history and the switch
- [x] #4 The components live in @nigel/ui with previews covering every visible state, including an invoice with no reminders and one with the switch off
- [x] #5 describePreviewA11y passes with zero violations
- [x] #6 docs/api.md lists the endpoint and the added detail fields
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Detail payload gains a reminders block (both switches, history, pending, stopped) from reminders::reminder_state; PUT /api/invoices/{number}/reminders sets the per-invoice switch. Web: wc-invoice-reminders in @nigel/ui, composed over wc-switch-row, with ten preview states. The global switch is shown but not settable from the web; it is turned on from the CLI. The captured fixture invoice-1250.json was regenerated with capture_web_invoicing_fixtures.
<!-- SECTION:NOTES:END -->
