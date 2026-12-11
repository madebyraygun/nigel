---
id: decision-11
title: 'The plan: no dates, and local delivery before the Mac app'
date: '2026-10-23 17:17'
status: accepted
---
## Context

Raygun builds Nigel for its own books, and those come first. Nigel is free on every
platform, and Nigel Cloud is the one thing sold, inside the Mac App Store app
(`docs/product/foundation.md`, decision-9). Neither the store app nor Cloud is needed for
Nigel to do its job: if Cloud never pays, Nigel stays a free tool Raygun uses itself.

1.2.0 has shipped with shared mode: users and sessions (TASK-32.1), sign-in (32.2), roles
(32.3) and the sign-in screens (the first half of 32.8). The pace is set less by code than
by the operator's review time, time at a Mac for the Swift shell, and App Review.

Three constraints order what remains:

1. **Migrations land one at a time.** Work that adds one (integer money, write attribution,
   the books package) runs alone on the data layer. Integer money (TASK-59) and write
   attribution (32.4) both touch every write path, so they never run side by side.
2. **A server leaves loopback only behind per-user login and the deployment guide** (32.2
   and 32.9).
3. **A Mac App Store user has no terminal and no cloud accounts.** Without local delivery
   (epic 114) the Mac app cannot send an invoice at all.

## Decision

No release has a date, the Mac App Store release included. The order is the decision.

1. **Now: the users screen and role-aware menus.** The admin users screen and navigation
   and actions gated by role (the second half of TASK-32.8).
2. **Next: the free-first housekeeping.** The docs, decisions and backlog are brought into
   line with the free-first strategy: `docs/product/foundation.md`, `TRADEMARK.md`, the
   CLA's removal, decisions 2, 9 and 11, and the tasks they change (115.1–115.3, 33.5,
   33.6, 144.14, 150, 151).
3. **Then the rest of 2.0, in the order Raygun's own books need it,** within the
   constraints above: integer money (59); retiring the TUI dashboard (decision-8); the rest
   of multiuser (32.4–32.7, the deployment guide 32.9, server packaging 151); invoices,
   contracts and the web app refresh; storage and secrets (163, then 161, then 160); and
   bookkeeper access to a self-hosted server (164).
4. **When there is time: the Mac app, with local delivery first.**
   - **Local delivery (epic 114) is a prerequisite of the Mac app, not an extra.** It is
     the store user's default delivery, and epic 150 depends on it. It ships in or before
     the Mac app's first release, whether or not Nigel Cloud is ready.
   - **The Swift shell (epic 144) and the store work (epic 150)** follow. Remote mode
     (144.16) waits on 32.2 and 32.9. The release (153) follows the App Review kit and
     TestFlight (150.8–150.10).
5. **When there is time, and on no dated path: Nigel Cloud.** Cloud delivery and the
   in-app purchase (115.3), then hosted documents (115.4) and encrypted backup and sync
   (115.5). 2.0 ships without Cloud if Cloud is not ready. Cloud's role in bookkeeper
   sharing is 3.0 (decision-12).

## Consequences

- Work for Raygun's own books is never deferred for the Mac app or Nigel Cloud.
- Integer money still lands before the 2.0 release (decision-7), and its migration takes
  the next number when it lands.
- Shared mode records who is signed in but not yet who changed each row. That is
  acceptable for a household with two trusted users and not for a bookkeeper, so
  bookkeeper access (164) waits for the audit log (32.5) and the deployment guide (32.9).
- Until 32.9 lands, a server stays on loopback or a private network.
- There are no dates. The order is the decision.
