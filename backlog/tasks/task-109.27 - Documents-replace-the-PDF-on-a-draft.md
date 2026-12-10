---
id: TASK-109.26
title: 'Documents: replace the PDF on a draft'
status: In Progress
assignee:
  - '@karim'
created_date: '2026-12-10 22:44'
updated_date: '2026-12-10 23:12'
labels: []
dependencies: []
parent_task_id: TASK-109
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Swap the PDF of a draft document for a new file, keeping its client, kind and title, instead of deleting the draft and filing again. A draft is the latest version while unsent, which includes an unsent revision after document revise. Once that version is sent, the document changes through document revise.

Nigel has no placed signature or form fields today: a document is a stored PDF, a response page and an appended signing record. Recipients (signer, collaborators, CCs) are named at send and frozen then, so a draft holds none. Whoever builds field placement must decide what a replace does to fields placed on the old file, e.g. keep those whose page and box still fit the new page count and page size and flag the rest for review.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 nigel document replace <id> --file <pdf> swaps the PDF of the latest unsent version, keeping client, kind and title
- [x] #2 POST /api/documents/{id}/replace takes the same multipart upload, size limit and PDF checks as revise
- [x] #3 The web app's draft view offers Replace PDF with the same rules
- [x] #4 A replace on a document whose latest version is sent is refused, naming the sent version and pointing to document revise
- [x] #5 A bad PDF, a duplicate for the same client, or the unchanged file is refused with the draft's file and checksum unchanged
- [x] #6 The new file is written to a temp path and renamed into place only after the checks and the database update succeed; document sync never reads an unsent version
- [x] #7 docs/commands.md, docs/api.md, docs/invoicing.md and the CHANGELOG describe it
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Core: documents::store::replace_draft_pdf — guard (latest version unsent; refuse naming the sent version), ensure_pdf, same-client duplicate check excluding itself, unchanged check, write temp file, update checksum in tx, rename into place, commit. 2. CLI: document replace <id> --file. 3. API: POST /documents/{id}/replace via read_form/through_spool + upload_limit. 4. SPA: Replace PDF in draft actions, api client, fake client, tests. 5. Docs + CHANGELOG.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Built on branch daltonrooney/replace-draft-pdf. documents::replace::replace_draft_pdf does the work; Action::Replace joins the guard table (draft only) and the detail gains canReplace. New 409 reasons: unchanged_pdf, send_in_progress (recipients frozen on the version mid-send), document_changed (checksum moved under the replace). version_sent is reused for a replace once the latest version is sent, naming it and pointing to document revise. Placed fields: none exist in Nigel, so nothing to keep or flag; whoever builds field placement must decide what a replace does to fields on the old file. Awaiting review; not pushed.
<!-- SECTION:NOTES:END -->
