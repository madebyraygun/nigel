---
id: TASK-150.4
title: Store build flavor
status: To Do
assignee: []
created_date: '2026-10-07 18:46'
updated_date: '2026-12-11 15:48'
labels:
  - appstore
  - rust
  - swift
  - web
milestone: m-3
dependencies:
  - TASK-144.2
parent_task_id: TASK-150
priority: high
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
A store cargo feature on nigel-core / nigel-ffi, and a matching Xcode configuration. It compiles out the self-update path (updater.rs, update_available in AppState and /api/status): Apple updates the store build, and guideline 2.4.5 forbids it an updater of its own. /api/status reports the distribution, `store` or `source`, so the SPA hides update UI without detecting its host. The free Linux executable gets a value of its own only if TASK-33.5 or TASK-33.6 makes it need one. Source builds are unchanged.

Nigel Cloud is sold in the store build by in-app purchase (decision-9, TASK-115.3), and the purchase code is compiled into the store flavor only. The flavor keeps a switch that compiles Cloud out entirely, so a store build ships without Cloud when Cloud is not ready.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 A test asserts the store feature contains no reachable update check or download
- [ ] #2 A build switch removes Cloud from the store flavor entirely
- [ ] #3 The store build shows no update UI
- [ ] #4 The Nigel Cloud purchase code is compiled into the store flavor only; source builds carry none
- [ ] #5 Source builds are unaffected in behavior
<!-- AC:END -->
