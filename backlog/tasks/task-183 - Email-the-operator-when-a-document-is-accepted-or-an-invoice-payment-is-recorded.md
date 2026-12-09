---
id: TASK-183
title: >-
  Email the operator when a document is accepted or an invoice payment is
  recorded
status: In Progress
assignee:
  - '@karim'
created_date: '2026-12-09 03:59'
updated_date: '2026-12-09 04:09'
labels:
  - invoicing
  - documents
dependencies: []
priority: high
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
An accepted document waits for countersignature and nothing tells anyone. Email the operator, through the existing Mailgun sender, when a client acceptance is recorded (online sync or by hand) and when a payment is recorded (by hand, Stripe sync, web or API). The recipient is a setting, unset by default; nothing is compiled in. Notices are queued in the same transaction as the event they describe and delivered after it, so a failed send never undoes the recording and is retried on the next run.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Each recording path queues exactly one notice and a re-sync queues none
- [x] #2 A failed send leaves the event recorded and is retried on the next run
- [x] #3 Events recorded before the upgrade produce no notice
- [x] #4 With notify_email unset nothing is sent and queued notices are discharged
- [x] #5 The payment notice says whether the invoice is paid in full or what balance remains
- [x] #6 The acceptance notice says it waits for countersignature and how to do it
- [x] #7 docs/invoicing.md, docs/commands.md and CHANGELOG.md describe the setting
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
Queue a row in a new operator_notices table (UNIQUE kind, source_id) inside the transaction that inserts a client signature or a payment; deliver pending rows after each recording surface (CLI sync/accept/pay, launch sync, HTTP pay/accept/sync) through the Mailgun mailer; discharge when notify_email is unset; claim rows before sending; retry failures next run.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Branch daltonrooney/notify-events. Setting: notify_email / NIGEL_NOTIFY_EMAIL, unset by default. Migration v26 creates the queue empty, so nothing recorded before it is announced. The TUI queues but leaves sending to the next command, which the 5-minute document sync timer covers. The HTTP answers carry noticeWarnings; the SPA does not render them yet. Invoices have no title field, so the payment notice names the invoice by number and client.
<!-- SECTION:NOTES:END -->
