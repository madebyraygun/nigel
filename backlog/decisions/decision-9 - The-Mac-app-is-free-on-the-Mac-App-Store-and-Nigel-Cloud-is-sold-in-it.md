---
id: decision-9
title: 'The Mac app is free on the Mac App Store, and Nigel Cloud is sold in it'
date: '2026-10-07 18:43'
status: accepted
---
## Context

Nigel 2.0 is the Mac App Store release: a native Mac app beside the web app and the CLI.
`docs/product/foundation.md` makes everything that runs on the operator's machine free, in
every build, and allows a charge only for what runs on Nigel's servers.

The App Store rules decide most of the shape. Guideline 2.4.5 requires the App Sandbox and
forbids a store app from shipping its own update mechanism or requiring a license key.
Guideline 3.1.1 makes unlocking paid functionality inside the app an in-app purchase. Apple
is the updater for a store app, so a store build needs no update machinery of its own.

A paid-up-front app has no trial, and an app that may not mention a service sold elsewhere
leaves its user unable to find it. A free app with a subscription sold inside it has
neither problem.

## Decision

**The Mac app is a free download from the Mac App Store. Nigel Cloud is sold inside it, by
subscription.**

- **The store is the only Mac channel.** There is no direct Mac download and no updater of
  our own. A build from source stays possible, as on every platform.
- **The store build is the same app with three differences:** it runs in the App Sandbox
  from the first commit, it has no update mechanism of its own, and it asks for no license
  key. A `store` build flavor compiles those paths out; `/api/status` reports the
  distribution so the SPA hides update UI without detecting its host.
- **Entitlements stay minimal:** user-selected file access, app-scoped bookmarks, and
  `network.client`. No `network.server`: the server is headless `nigel serve`, and the Mac
  app is its client or runs local books. No temporary-exception entitlements.
- **Bundle ID `com.madebyraygun.nigel`.** It is permanent once the App Store Connect record
  exists. The intended store listing is "Nigel: Small business accounting, invoices, and
  contracts"; App Store names and subtitles are each limited to 30 characters, so the split
  between name and subtitle is chosen with the store record.
- **Nigel Cloud is an auto-renewing subscription, sold by in-app purchase.** At first the
  store build is the only place it is sold. A web checkout follows when someone asks for
  one and will pay.
- **A lapsed subscription turns off Nigel Cloud and nothing else.** The books keep working,
  delivery falls back to `local`, and the app says so once.
- **Nigel Cloud is mentioned in three places only:** first-run setup, Settings under
  Delivery, and the send screen, as `docs/product/foundation.md` promise 4 sets out.
- **2.0 ships without Nigel Cloud if Cloud is not ready.** Local delivery (epic 114) ships
  in 2.0 regardless: without it a store user cannot send an invoice at all.
- **Other platforms.** Linux gets one free executable. Windows stays build-from-source
  until a Nigel Cloud subscriber asks for a signed build; their subscription covers the
  certificate, and the build is then free to everyone.
- **Nothing else is sold.** There are no paid builds, license keys, merchant of record or
  gated update feed.

## Consequences

- **App Review sees an in-app subscription,** so the review kit covers the purchase flow,
  restoring a purchase and what a lapse does.
- **App Review is the only door on the Mac.** If a submission stalls, Mac users have the
  build from source.
- **When a web checkout exists,** a subscription bought on the web is also used in the
  store app. Guideline 3.1.3(b) governs that; read its current text then.
- TASK-115.2 shrinks to the trademark policy. The Sparkle updater (TASK-144.14) is not
  needed, and the paid-build updaters (TASK-33.5, TASK-33.6) reduce to whatever the Linux
  executable needs.
- TASK-115.3 gains the in-app purchase and the subscription check. How the app proves a
  subscription, by a nigel.works account or by Apple's receipt alone, is decided there.
- Bank sync in the sandbox needs its own spec: setup and re-linking with no terminal, sync
  with no timer, and where the SimpleFIN access URL is stored.
- The Swift shell spec carries an App Store section, and the store work is tracked in
  "Epic: Nigel on the Mac App Store". Under decision-3, packaging, signing and upload
  happen in the private pipeline; this repository carries the sandbox-safe code, the build
  flavor and the docs.
- In the sandbox the home directory resolves inside the app container, so the shell owns
  the books location: a security-scoped bookmark to the books folder, never a fallback to a
  new database.
