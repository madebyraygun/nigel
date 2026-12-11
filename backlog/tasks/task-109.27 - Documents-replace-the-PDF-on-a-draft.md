---
id: TASK-109.27
title: 'Documents: replace the PDF on a draft'
status: In Progress
assignee:
  - '@karim'
created_date: '2026-12-10 22:44'
updated_date: '2026-12-11 19:37'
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
- [x] #7 The new file is written and synced under a unique name before the write lock; under it the old file is moved aside, the new one renamed into place and the checksum committed, and any failure puts the old file back. A crash's leftovers are named by the read error and put back or removed by the next replace; document sync never reads an unsent version
- [x] #8 A send that names the checksum the sender looked at is refused when the draft holds another PDF
- [x] #9 A send's rollback removes only the recipients it froze, and its record is refused (recipients_changed) when another send of the draft has replaced them; tests cover a send losing at freeze to another send after a replace
- [x] #10 A send records only the PDF it published and emailed: a replace is refused while recipients or CCs are frozen on the version, and a send's freeze and record refuse (pdf_changed) when the checksum is no longer the one it loaded; a test covers each interleaving
- [x] #11 A failed send's rollback puts back the recipients of an earlier send its freeze took over when nothing else is frozen, so a replace stays refused while that send may run; tests cover a takeover then failure under a running send, and a three-send chain where the rollback leaves a later send's rows
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Core: documents::replace — guards (latest version unsent; refuse naming the sent version), ensure_pdf, same-client duplicate check excluding itself, unchanged check; write and sync the staged file under a unique name; then one BEGIN IMMEDIATE transaction that re-reads the version, refuses while recipients or CCs are frozen, updates the checksum with NOT EXISTS guards, recovers what a crashed replace left, moves the old file aside, renames the new into place and commits, putting the old file back on any failure. 2. Send: freeze_recipients and mark_sent take the checksum the send loaded and refuse pdf_changed; the trace records the tokens a successful freeze wrote, unfreeze deletes only those, and mark_sent refuses recipients_changed unless they are still the frozen set; SendContext.expected_checksum refuses at load. 3. CLI: document replace <id> --file. 4. API: POST /documents/{id}/replace via read_form/through_spool + upload_limit; send takes checksum?. 5. SPA: Replace PDF in draft actions; the send posts the checksum on screen; error sentences for pdf_changed, recipients_changed, send_in_progress and a replace's version_sent. 6. Tests for each send/replace interleaving, a send losing to another send, concurrent replaces, every failure and crash branch. 7. Docs + CHANGELOG.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #104 (madebyraygun/nigel), branch daltonrooney/replace-draft-pdf, awaiting review. documents::replace does the work; Action::Replace joins the guard table (draft only) and the detail gains canReplace. 409 reasons: unchanged_pdf, send_in_progress (recipients frozen on the version: a send under way or one that stopped part-way), document_changed (another replace landed first), pdf_changed (a send whose PDF was replaced after it loaded it, or that named another checksum), recipients_changed (another send of the draft replaced this send's recipients). version_sent is reused for a replace once the latest version is sent. The replace's transaction is the lock between a send and a replace: the server has no per-document lock. A send that stopped part-way blocks every replace until the draft is sent; a safe way to clear one (a frozen_at timestamp so a running send cannot be abandoned, plus a GUI) is a separate follow-up. documents/race_tests.rs runs a replace or a second send from inside a send's publisher on another connection, before and after the freeze, and threaded with barriers for a send that loses at freeze after a replace. A send that failed part-way can have published the old PDF and pages and emailed some recipients; the next send publishes over them, and docs say so. No migration. Placed fields: none exist in Nigel, so nothing to keep or flag; whoever builds field placement must decide what a replace does to fields on the old file.

freeze_recipients_displacing keeps the rows a freeze took over (record::Displaced) in the send's trace; unfreeze_restoring deletes the send's own tokens and, in the same immediate transaction, puts those rows back when nothing else is frozen. A send's rows are removed only by that send. Two plain concurrent sends overwriting each other's manifest predates this PR and is on the stuck-send follow-up (T-6X8N9E). A read error names a moved-aside or staged file only when its bytes hash to the recorded checksum; the replace syncs the directory after the rename-in, before the commit, and recovery also puts back a staged file holding the recorded checksum.

A freeze reads its frozen rows inside its transaction, and a send takes its own tokens from the set it froze, never from a read after the commit; a test-only AFTER_FREEZE_COMMIT hook covers the gap. Taken-over rows are put back under new ids, keyed by token.
<!-- SECTION:NOTES:END -->
