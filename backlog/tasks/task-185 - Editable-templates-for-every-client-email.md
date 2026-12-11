---
id: TASK-185
title: Editable templates for every client email
status: In Progress
assignee:
  - '@karim'
created_date: '2026-12-11 16:33'
labels:
  - invoicing
  - documents
  - web
dependencies: []
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Every email Nigel sends a client gets an editable subject and body template: invoice, payment reminder, document to signer / collaborator / CC, CC declined and withdrawn notices, and the signed copy. Plain text with ${placeholder}s under the greeting rules; only an edited email is stored (metadata), so an untouched one sends exactly what it did. Pay and signing page wording and the operator notices are out of scope. One reminder template covers heads-up and overdue through ${dueStatus}/${dueSummary}.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Unchanged templates send byte-for-byte what the built-in renderers sent, proven by tests
- [ ] #2 Unknown placeholders, an unclosed ${, over 2000 characters and a line break in a subject are refused
- [ ] #3 Required placeholders enforced: payLink (invoice, reminder), signingLink (signer), reviewLink (collaborator), ccLink (CC copy)
- [ ] #4 ${greeting} and ${signOff} insert the Letterhead greeting and sign-off; a missing name falls back as the greeting does
- [ ] #5 Settings → Emails: Default/Edited list, editor with placeholder help, reset, live sample preview, a test sent only to the signed-in operator and marked as a test; linked with Letterhead; fields at 16px on touch screens
- [ ] #6 nigel email list/show/set/reset/preview
- [ ] #7 docs/invoicing.md (templates and document emails), docs/api.md routes, CHANGELOG under Unreleased
<!-- AC:END -->
