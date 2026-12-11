---
id: TASK-33.5
title: Updates for the free Linux executable
status: To Do
assignee: []
created_date: '2026-08-06 16:29'
updated_date: '2026-12-11 15:42'
labels:
  - tauri
  - backend
milestone: m-4
dependencies:
  - TASK-33.2
references:
  - crates/nigel/src/cli/update.rs
parent_task_id: TASK-33
priority: low
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Updates for the one free Linux executable (`docs/product/foundation.md`, Builds). There is no licensed feed, license token or paid update entitlement: updates come from the public releases, with signature verification, to everyone.

- The Mac app is updated by the App Store and has no updater of its own (decision-9). Windows stays build-from-source. Linux is the only platform that needs an updater.
- The Linux executable's format and how it updates are still open. If it is the `nigel` binary, its existing self-update (`crates/nigel/src/cli/update.rs`) already is the updater and this task closes with no code. If it is the desktop app, the Tauri updater plugin reads the public release feed.
- The CLI's own release path is untouched.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 CLI self-update behavior is unchanged
- [ ] #2 The Linux executable checks, downloads and installs updates from the public release feed with signature verification, and presents no license token
- [ ] #3 If the Linux executable is the nigel binary, the task closes with a note that its existing self-update is the updater
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Out of scope: a license token, a paid or gated feed, and updaters for macOS and Windows.
<!-- SECTION:NOTES:END -->
