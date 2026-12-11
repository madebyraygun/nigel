---
id: TASK-109.26
title: 'Documents: CC someone on a signing'
status: In Progress
assignee:
  - '@karim'
created_date: '2026-12-10 22:45'
updated_date: '2026-12-10 23:03'
labels:
  - documents
dependencies: []
parent_task_id: TASK-109
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
A sent document can copy any number of people (name and address) who follow the signing but take no part in it. CCs are named at send (CLI --cc, the SPA send dialog, the API), stored with the sent version beside the signer in their own table, and carried over to the next send after a revise unless changed. Each CC gets a read-only page under its own token, which is never written to the response manifest, so the Worker and sync refuse it for every response; the page shows the document and where signing stands, with no form, and by default says that changes were requested without quoting the request (one constant flips that). CCs are emailed when the version is sent, when it is executed (the executed copy with the redacted signing record, as collaborators get), and when it is declined or withdrawn. The signer's page and email name who is copied. Multiple signers (109.12) stay out of scope.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 document send takes --cc (repeatable) and --no-cc; the API send and email preview take cc; the SPA send dialog adds, edits and removes CCs
- [x] #2 CCs are stored with the sent version and carried over to the next send after a revise unless the send names others
- [x] #3 Each CC gets a sent email with a read-only link, the signed-copy email with the redacted executed copy, and an email when the document is declined or withdrawn
- [x] #4 The CC page has no accept, decline or change-request control; it shows the status, and that changes were requested without the note by default, behind one constant
- [x] #5 A CC token is never in the response manifest, so it is refused by the Worker and by sync for every action; its page is superseded and withdrawn with the signer's; tests cover this
- [x] #6 The signer's page and email name who is CC'd
- [x] #7 Migration 28 adds the CC table and an older binary still opens migrated books
- [ ] #8 docs (invoicing, api, commands, design-constraints) and CHANGELOG describe it; fmt, clippy, tests, SPA build/tests and check-no-real-data pass
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
CCs are named at send (not on the draft: a draft stores no recipients). Stored per version in document_cc_recipients (migration 28), never in document_recipients, so the manifest, sync and record_online_response never see them. Carry-over: a send with no cc named copies the last sent version's CCs; the SPA prefills them. A CC gets the redacted executed copy, as collaborators do (109.25: the signer's IP and browser reach only the operator and the signer). The operator's email greeting is not used on a CC's email. CC_SEES_CHANGE_REQUEST_TEXT in documents/render.rs flips whether a CC page quotes a change request. The Worker is unchanged.
<!-- SECTION:NOTES:END -->
