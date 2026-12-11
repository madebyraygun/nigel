---
id: TASK-144.12
title: 'Notifications: a paid invoice found by a timer sync'
status: To Do
assignee: []
created_date: '2026-09-15 16:07'
updated_date: '2026-12-11 15:48'
labels:
  - swift
  - macos
milestone: m-3
dependencies:
  - TASK-144.4
documentation:
  - docs/superpowers/specs/2026-09-14-swift-shell-design.md
parent_task_id: TASK-144
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Phase 3. UNUserNotificationCenter, only for something that happens while the user is not looking: a sync finding a paid invoice when the shell runs POST /api/invoices/sync on a timer with the window closed and sync configured. Clicking opens the invoice's screen by hash. Permission is requested on first use, never at launch. There is no update-available notification: the App Store updates the store build.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 The timer sync runs only when sync is configured and the window is closed, and never overlaps a sync the page started
- [ ] #2 Notifications can be turned off in the app's settings; permission is asked on first use
- [ ] #3 A newly paid invoice produces one notification, and clicking it opens that invoice's screen
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Out of scope: an update-available notification. The store build has no update mechanism of its own (decision-9).
<!-- SECTION:NOTES:END -->
