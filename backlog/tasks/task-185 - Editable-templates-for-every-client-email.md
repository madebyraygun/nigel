---
id: TASK-185
title: Editable templates for every client email
status: In Progress
assignee:
  - '@karim'
created_date: '2026-12-11 16:33'
updated_date: '2026-12-11 18:36'
labels:
  - invoicing
  - documents
  - web
dependencies: []
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Every email Nigel sends a client gets an editable subject and body template: invoice, payment reminder, document to signer / collaborator / CC, CC declined and withdrawn notices, and the signed copy. Plain text with ${placeholder}s under the greeting rules; only an edited email is stored (metadata), and one with nothing saved goes out in the built-in wording. Pay and signing page wording and the operator notices are out of scope. One reminder template covers heads-up and overdue through ${dueStatus}/${dueSummary}.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Unchanged templates send byte-for-byte what the built-in renderers sent, proven by tests
- [x] #2 Required placeholders enforced: payLink (invoice, reminder), signingLink (signer), reviewLink (collaborator), ccLink (CC copy)
- [x] #3 ${greeting} and ${signOff} insert the Letterhead greeting and sign-off; a missing name falls back as the greeting does
- [x] #4 Settings → Emails: Default/Edited list, editor with placeholder help, reset, live sample preview, a test sent only to the signed-in operator and marked as a test; linked with Letterhead; fields at 16px on touch screens
- [x] #5 docs/invoicing.md (templates and document emails), docs/api.md routes, CHANGELOG under Unreleased
- [x] #6 Unknown placeholders, an unclosed ${, a subject over 200 characters or a body over 10,000, a line break or control character in a subject are refused
- [x] #7 nigel email list/show/set/reset/preview/test; test goes only to notify_email, marked as a test
- [x] #8 A saved template that fails its check is listed with its problem as Needs attention, the rest still load, and it stays editable and resettable in the web app and the CLI
- [x] #9 An unattended run never stops silently: a reminder run still syncs and holds back what is due, a schedule drafts its autosends, and both email the operator what did not go out, why and where to fix it; the dashboard warns too
- [x] #10 A paragraph is dropped only when it is nothing but empty placeholders, perhaps after a short label; the operator's own words stay. A subject that fills to empty uses the built-in one and the send says so
- [x] #11 Read-only users see the templates read-only with no preview, save, reset or test; refused saves are tied to their field; focus moves between list and editor; the reminder preview shows both stages
<!-- AC:END -->
