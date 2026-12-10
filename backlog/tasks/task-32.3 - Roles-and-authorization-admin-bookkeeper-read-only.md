---
id: TASK-32.3
title: 'Roles and authorization: admin, bookkeeper, read-only'
status: In Progress
assignee:
  - '@claude'
created_date: '2026-08-06 16:27'
updated_date: '2026-12-10 01:31'
labels:
  - multiuser
  - backend
milestone: m-3
dependencies:
  - TASK-32.2
parent_task_id: TASK-32
priority: medium
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Server-side authorization enforced per route, not just hidden in the UI. Read-only can view reports, the register, and lists but cannot mutate anything including import and review. Bookkeeper can do all bookkeeping operations. Admin additionally manages users, settings, database password operations, and boot unlock. Document the role matrix.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 The role matrix is documented and enforced server-side on every route
- [x] #2 Read-only users are rejected from all mutation endpoints including import, review, and categorize
- [x] #3 Only admins reach user management, settings mutation, password operations, and unlock
- [x] #4 Tests cover the matrix for each role
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Spec (docs/superpowers/specs/2026-10-23-multiuser-phase-1-design.md §8): letterhead (logo and payment instructions included) and countersigning are admin-only; shared mode refuses data-folder switching and books-password changes; ROUTE_ROLES denies any route missing from the table.

Design: docs/superpowers/specs/2026-10-23-multiuser-phase-1-design.md (approved, PR #74). Implementation sequence in §17.

Carried from PR 2's final review, for PR 3: refuse a second Origin header; one table-driven test that no route on the served router skips the guard; renew only accepted requests (move transport/Origin/must-change checks before renew_session); tests for must-change POST allowed / POST /status refused, Path=/ on renewal, empty Bearer, denial on POST for non-admins, logout keeps other sessions, bearer logout; a dropped login request leaves its Attempt charged (drop guard); sweep before create_session; cfg-gate preflight/preflight_with/unlock under serve and drop the stub; log the user id on a wrong-password login_refused; request_is_public via sole_host; a shared-mode data-folder switch to user-less or encrypted books (refuse it, §8.3).

Implemented on branch daltonrooney/roles. ROUTE_ROLES in server/authz.rs is the route inventory (deny by default, a route_layer inside routes::api_router, so both routers carry it); docs/api.md 'Roles' holds the matrix and a test keeps it equal to the table. Routes added after the design's §8.4 table: invoice and document email-preview and PUT invoices/{number}/reminders are bookkeeper; documents/{id}/executed.pdf and GET /api/sync are read-only; sync refresh, map and run are bookkeeper; POST /api/sync/setup (stores the bridge credential) is admin. Non-admins on a shared server get /api/status dataDir null and import/sync snapshots relative to the data folder. /api/users matches nigel user plus end-sessions and remove-two-step; acting on yourself is 409 self except ending your own sessions. No migration: users.role exists since v17 and existing users keep their roles. PR 2 carry-overs landed except the drop guard: an Attempt's charge is made at begin() and failed() only reports lockouts, so a dropped login already keeps its charge (a test pins it). The CLI and TUI are not role-gated (§1.1).
<!-- SECTION:NOTES:END -->
