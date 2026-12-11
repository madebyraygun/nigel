---
id: TASK-115
title: 'Epic: nigel.works — the site, the trademark policy and Nigel Cloud'
status: To Do
assignee: []
created_date: '2026-08-17 15:26'
updated_date: '2026-12-11 15:48'
labels:
  - epic
  - product
  - architecture
dependencies: []
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Nigel's public face and the one thing it sells. Nigel is free on every platform, always; Nigel Cloud, services that run on Nigel's servers, is the only thing sold. The strategy this epic implements is written in `docs/product/foundation.md`: what is free and what is sold, the three delivery modes, the builds, and the promises that bound all of it (MIT forever, no feature gates, no custody of books, Cloud never the only way).

- **The site describes one free product** (TASK-115.1). No pricing ladder, purchase flow or Cloud waitlist.
- **The name is the one thing reserved** (TASK-115.2, decision-2). The code is MIT without qualification, with no CLA and no license in reserve. Anyone may build, host and sell Nigel; `TRADEMARK.md` keeps the name and the icon for the builds and services they identify.
- **Nigel Cloud is a third delivery mode, not a new architecture** (TASK-115.3–115.5). `delivery = "hosted" | "local" | "nigel"`: the Cloud client half is one more `AssetPublisher`/`Mailer` pair behind the existing traits (the epic 114 seams). Nothing above the traits knows which mode is running, and the bring-your-own-accounts `hosted` mode stays first-class and free.
- **Cloud is a subscription, sold in the Mac App Store app by in-app purchase** (decision-9). At first that is the only place it is sold; a web checkout follows when someone asks for one and will pay. A lapse turns off Cloud and nothing else: the books keep working and delivery falls back to `local`.
- **The public repository carries the client halves only.** The Nigel Cloud service lives in a private repository that depends on this one, never the reverse. No price, signing key, store credential or service code is committed here; every service endpoint the client uses is overridable in config.

## Design decisions stated up front

- **No paid builds and no Pro features.** There are no license keys, no merchant of record and no gated update feed. A feature that runs on the operator's machine or their own accounts is free, however well it would sell.
- **Mail sends from a per-tenant subdomain** (`<tenant>.nigel.works`) with correct SPF/DKIM and reply-to the operator's own address — one tenant's reputation cannot poison another's, and no DNS work lands on the operator.
- **Payments stay the operator's own Stripe.** Nigel Cloud never sits in the money path; the pay button on a hosted invoice page points at the operator's Stripe link exactly as it does today.
- **Cloud is mentioned in three places in the store build only**: first-run setup, Settings under Delivery, and the send screen. The CLI, the web app and every other build mention it nowhere, and prices appear on no screen outside the purchase itself.

## Sequencing

None of this has a date (decision-11). The site and the trademark policy come first. Cloud is built when there is time, in the order of `docs/product/foundation.md`: hosted invoice delivery (115.3), hosted documents (115.4), encrypted backup and sync (115.5). The Mac app ships without Cloud if Cloud is not ready, on local delivery (epic 114).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Every subtask of this epic is Done
- [ ] #2 delivery = hosted and delivery = local behave exactly as before this epic; the nigel mode is additive behind the existing traits
- [ ] #3 No service code, signing key, store credential or price is committed to this repository, and ./scripts/check-no-real-data.sh passes on every commit in the push
- [ ] #4 IMPORTANT: Any PRs created from this epic must be created as DRAFTS until manually reviewed by the user
- [ ] #5 A build from this public repository stays fully functional with no feature gates and no nags; no price, key or unoverridable endpoint is compiled in, and only the store build carries purchase code
- [ ] #6 docs/product/foundation.md is the single source for positioning and what is sold, and the website, the trademark policy and the Cloud docs all trace back to it without contradicting it
<!-- AC:END -->
