---
id: TASK-33.6
title: Packaging and release for the free Linux executable
status: To Do
assignee: []
created_date: '2026-08-06 16:29'
updated_date: '2026-12-11 15:42'
labels:
  - tauri
  - ci
milestone: m-4
dependencies:
  - TASK-33.5
parent_task_id: TASK-33
priority: low
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Produce the one free Linux executable (`docs/product/foundation.md`, Builds), versioned in step with the CLI.

- **Linux:** the executable's format is chosen here. Decision-3 kept desktop builds out of this repository's CI because they were sold; nothing is sold now, so where the Linux executable is built (this repository's CI or the private pipeline) is decided here and recorded in decision-3.
- **macOS:** the Mac App Store build is the only Mac channel, packaged, signed and uploaded by the private pipeline (TASK-150.10). No direct Mac build is made.
- **Windows:** stays build-from-source. A signed Windows build is made when a Nigel Cloud subscriber asks for one; their subscription covers the certificate, and the build is then free to everyone. That is filed as its own task when it happens.

Building from source stays supported and documented on every platform — the source is MIT, and docs/desktop.md carries the instructions.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Desktop and CLI report the same version for a given release
- [ ] #2 README documents desktop installation per platform
- [ ] #3 Building the desktop app from a source checkout stays supported, and docs/desktop.md says how
- [ ] #4 A tagged release produces the free Linux executable, and where it is built is recorded in decision-3
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Out of scope: notarized direct Mac builds, Windows installers, and anything tied to a license or a paid feed.
<!-- SECTION:NOTES:END -->
