---
id: TASK-109.27
title: 'Documents: replace the PDF on a draft'
status: In Progress
assignee:
  - '@karim'
created_date: '2026-12-10 22:44'
updated_date: '2026-12-11 17:15'
labels: []
dependencies: []
parent_task_id: TASK-109
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Swap the PDF of a draft document for a new file, keeping its client, kind and title, instead of withdrawing the draft and filing again. A draft is the latest version while unsent, which includes an unsent revision after document revise. Once that version is sent, the document changes through document revise.

Nigel has no placed signature or form fields today: a document is a stored PDF, a response page and an appended signing record. Recipients (signer, collaborators, CCs) are named at send and frozen then, so a draft holds none. Whoever builds field placement must decide what a replace does to fields placed on the old file, e.g. keep those whose page and box still fit the new page count and page size and flag the rest for review.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 nigel document replace <id> --file <pdf> swaps the PDF of the latest unsent version, keeping client, kind and title
- [x] #2 POST /api/documents/{id}/replace takes the same multipart upload, size limit and PDF checks as revise
- [x] #3 The web app's draft view offers Replace PDF with the same rules
- [x] #4 A replace on a document whose latest version is sent is refused, naming the sent version and pointing to document revise
- [x] #5 A bad PDF, a duplicate for the same client, or the unchanged file is refused with the draft's file and checksum unchanged
- [x] #6 docs/commands.md, docs/api.md, docs/invoicing.md and the CHANGELOG describe it
- [x] #7 The new file is staged under a unique name, the old one moved aside and the new one renamed into place inside the database transaction; any failure puts the old file and checksum back; the next replace removes staging files a crash left; document sync never reads an unsent version
- [x] #8 A replace and a send of the same draft never cross: the replace is refused while recipients or CCs are frozen on the version, and a send's freeze and record refuse (pdf_changed) when the checksum is no longer the one it loaded; a test covers each interleaving
- [x] #9 A send that stopped part-way can be cleared with --abandon-send / abandonSend; a send that names the checksum the sender looked at is refused when the draft holds another PDF
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Core: documents::replace — guards (latest version unsent; refuse naming the sent version), ensure_pdf, same-client duplicate check excluding itself, unchanged check; then one BEGIN IMMEDIATE transaction that re-reads the version, refuses while recipients or CCs are frozen (unless abandon_send clears them), updates the checksum with NOT EXISTS guards, stages the file under a unique name, moves the old aside, renames the new into place, and commits, putting the old file back on any failure. 2. Send: freeze_recipients and mark_sent take the checksum the send loaded and refuse pdf_changed in their own immediate transaction; SendContext.expected_checksum refuses at load when the sender looked at another PDF. 3. CLI: document replace <id> --file [--abandon-send]. 4. API: POST /documents/{id}/replace (file, abandonSend?) via read_form/through_spool + upload_limit; send takes checksum?. 5. SPA: Replace PDF in draft actions; the send posts the checksum on screen; error sentences for pdf_changed, send_in_progress and a replace's version_sent. 6. Tests for each send/replace interleaving, concurrent replaces, every failure branch. 7. Docs + CHANGELOG.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #104 (madebyraygun/nigel), branch daltonrooney/replace-draft-pdf, awaiting review. documents::replace does the work; Action::Replace joins the guard table (draft only) and the detail gains canReplace. 409 reasons: unchanged_pdf, send_in_progress (recipients frozen on the version, a running send or one that stopped part-way), document_changed (another replace landed first), pdf_changed (a send whose PDF was replaced after it loaded it, or that named another checksum). version_sent is reused for a replace once the latest version is sent. The replace's transaction is the lock between a send and a replace: the server has no per-document lock. documents/race_tests.rs runs a replace from inside a send's publisher on a second connection, before and after the freeze, and with abandon_send while the send runs. A send that failed part-way can have published the old PDF and pages and emailed some recipients; the next send publishes over them, and docs say so. No migration. Placed fields: none exist in Nigel, so nothing to keep or flag; whoever builds field placement must decide what a replace does to fields on the old file.
<!-- SECTION:NOTES:END -->
