---
id: TASK-115.3
title: 'Nigel Cloud: hosted email and invoice delivery'
status: To Do
assignee: []
created_date: '2026-08-17 15:27'
updated_date: '2026-12-11 15:42'
labels:
  - product
  - invoicing
milestone: m-3
dependencies: []
parent_task_id: TASK-115
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The third delivery mode, invoicing first: `delivery = "nigel"` replaces the R2 + Mailgun + DNS onboarding wall with a Nigel Cloud subscription, sold in the Mac App Store app by in-app purchase.

**Client half (this repository):**
- A `NigelCloudPublisher` and `NigelCloudMailer` implementing the existing `AssetPublisher`/`Mailer` traits, calling the Cloud API with the subscriber's credential. The epic 114 rule holds: nothing above the traits knows the mode. The API base URL is overridable in config (no unoverridable endpoint compiled in).
- Invoice pages publish to the operator's tenant space and the printed URL is the nigel.works address; mail sends from `<tenant>.nigel.works` with reply-to the operator's configured address. The send trace, confirmation, and failure semantics are exactly hosted mode's; a send without an active subscription is a refusal that says so, parallel to the missing-keys refusal.
- Payments remain the operator's own Stripe: the pay button and `invoice sync` work in nigel mode exactly as in hosted mode.
- **In-app purchase (store build only):** Nigel Cloud is an auto-renewing subscription bought, restored and checked in the Mac App Store app. A lapse turns off Nigel Cloud and nothing else: delivery falls back to `local` and the app says so once. How the app proves a subscription to the service, by a nigel.works account or by Apple's receipt alone, is decided here.
- The store build mentions Cloud in three places only (first-run setup, Settings under Delivery, the send screen), as `docs/product/foundation.md` sets out. Every other build mentions it nowhere.

**Service half (private repository — specified here, built there):**
- Tenant provisioning keyed by the subscription; per-tenant subdomain with SPF/DKIM; publish and send endpoints mirroring what the traits need; rate limits and outbound-mail abuse controls; deletion of a tenant's published objects on subscription end, with an export window.
- The service holds published pages and sent mail — outbound artifacts the operator already chose to make public or send — and never books, keys or Stripe credentials.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 The pay button and invoice sync behave in nigel mode exactly as in hosted mode — the money path stays the operator's Stripe
- [ ] #2 The service contract (endpoints, auth, tenancy, abuse limits, end-of-subscription export) is specified in the docs even though the implementation lives in the private repository
- [ ] #3 With delivery = nigel and an active subscription, invoice send publishes to the tenant space and mails from the tenant subdomain through the existing traced send, fake-tested with no real network in this repository's tests
- [ ] #4 A send with no active subscription refuses with a sentence that says so; hosted and local modes are pinned unchanged
- [ ] #5 The store build sells, restores and checks the subscription by in-app purchase, and a lapse falls back to local delivery and is announced once
- [ ] #6 Builds other than the store build carry no purchase code and mention Nigel Cloud nowhere
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Off any dated path. Nigel Cloud is built when there is time; 2.0 ships without it if it is not ready, and local delivery (epic 114) carries the Mac app's sending (decision-9, decision-11). Nothing waits on this task.

At first the store build is the only place Cloud is sold. A web checkout follows when someone asks for one and will pay; guideline 3.1.3(b) governs using a web-bought subscription in the store app, so read its current text then.

Direction (decision-12): Nigel Cloud delivery receives a delivery package containing only the published item (page, PDF, payment link, recipient, due date, send time), never books data. Design the API so a package can carry a future send time, which 3.0 uses for scheduled delivery with no device online.
<!-- SECTION:NOTES:END -->
