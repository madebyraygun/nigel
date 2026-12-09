---
id: TASK-32.8
title: 'SPA: login and user management screens'
status: In Progress
assignee:
  - '@karim'
created_date: '2026-08-06 16:28'
updated_date: '2026-12-09 21:41'
labels:
  - multiuser
  - frontend
milestone: m-3
dependencies:
  - TASK-32.3
parent_task_id: TASK-32
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Login screen (multiuser mode only), current-user context in the app shell (name, role badge, logout), role-aware navigation that hides what the server would reject anyway, and an admin users screen: create user, change role, deactivate, reset password.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Login and logout flows work end to end in multiuser mode; single-user mode shows no login
- [ ] #2 Admin users screen covers create, role change, deactivate, and password reset
- [ ] #3 Navigation and actions are gated by role, matching the server matrix
- [x] #4 Current user name and role are visible with a logout control
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
PR 1 (sign-in): api client login/logout/me/changeOwnPassword and the shared-mode 401 / password_change_required signals; state/session.ts principal; gates in order sign-in -> change password -> unlock -> setup -> app; wc-login-card (credentials, code, change-password steps; 429 countdown, 503 busy), wc-role-badge, wc-account-menu in the top bar with sign-out; session expiry returns to sign-in keeping the hash.
PR 2 (users): wc-user-list, wc-user-dialog, wc-temporary-password, Settings > Users and Your account, roles.ts with the role-table parity test once TASK-32.3 lands.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Spec (docs/superpowers/specs/2026-10-23-multiuser-phase-1-design.md §9): reset password shows a temporary password once; admins also get 'sign out everywhere' and 'remove two-step' for a user.

Design: docs/superpowers/specs/2026-10-23-multiuser-phase-1-design.md (approved, PR #74). Implementation sequence in §17.

PR 1 (sign-in) on daltonrooney/spa-login: shared-mode sign-in gate with two-step code, rate-limit and busy waits; must-change-password step; account menu with name, role and Sign out; an expired session returns to sign-in keeping the hash and the email. AC #2 and #3 are PR 2 (users screen, roles.ts); #3 waits on TASK-32.3 for the role table and its fixture.

PR #94 review fixes: a session that ends mid-use keeps the shell hidden and inert behind the sign-in gate (same user gets the open screen back, a different user reloads); role 403 on status is a no-access gate; the sign-in gate lifts only when me answers (cookie-refused message); waits count to a deadline; the password change honours 429/503 waits; sign-out reaches other tabs over BroadcastChannel; a failed me keeps the principal and shows a banner; the held password is kept only for the code or change-password step.

PR #94 second review: the sign-in gate in front of a kept shell is a top-layer modal (wc-modal-gate) above any open screen dialog, proved in Chromium, Firefox and WebKit with a Playwright script against an isolated demo server; a sign-in after the books were shown reloads unless the previous user is known and the same; sign-ins are broadcast to other tabs too; deliberate reloads release beforeunload guards; a failed me after sign-in says the account could not be loaded rather than blaming cookies.
<!-- SECTION:NOTES:END -->
