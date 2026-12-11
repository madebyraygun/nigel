---
id: TASK-150
title: 'Epic: Nigel on the Mac App Store'
status: To Do
assignee: []
created_date: '2026-10-07 18:45'
updated_date: '2026-12-11 15:42'
labels:
  - epic
  - appstore
  - macos
milestone: m-3
dependencies:
  - TASK-144
  - TASK-114
priority: high
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Ship the Swift shell (TASK-144) through the Mac App Store as a free download (decision-9). The store is the only Mac channel, and Nigel Cloud is sold inside the app by in-app purchase (TASK-115.3). The store build is the same app with three differences: it runs in the App Sandbox, it has no update mechanism of its own, and it asks for no license key. Packaging, signing and upload happen outside this repository (decision-3); this repository carries the sandbox-safe code, the build flavor, and the docs.

The app ships with or without Nigel Cloud. Local delivery (epic 114) is a prerequisite: without it a store user cannot send an invoice at all. There is no launch date; the store app is built when there is time (decision-11).

Bundle ID: com.madebyraygun.nigel. Intended store name: "Nigel: Small business accounting, invoices, and contracts" — App Store names and subtitles are each capped at 30 characters, so the split between name and subtitle is chosen with the store record.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 A TestFlight build of the store flavor installs and runs on a second Mac
- [ ] #2 The store build passes App Review and is live on the Mac App Store
<!-- AC:END -->
