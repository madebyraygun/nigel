---
id: TASK-184
title: 'Web: the dashboard fits a phone after sign-in'
status: Done
assignee:
  - '@karim'
created_date: '2026-12-11 15:08'
updated_date: '2026-12-11 15:33'
labels:
  - web
  - mobile
dependencies: []
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
On an iPhone the dashboard opened wider than the screen straight after sign-in: heading cut at the left, review button at the right, text oversized, no menu button in view. iOS Safari zooms the page when a field under 16px is focused, and the SPA does not reload after sign-in, so the zoom taken on the sign-in form carried over.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Pinch-zoom stays available: the viewport tag carries no maximum-scale or user-scalable=no
- [x] #2 The main screens show no horizontal page overflow at 390px in WebKit with fixture data
- [x] #3 Every text field in the app and @nigel/ui, the client dialog's address and wa-select's display input included, sets at least 16px on a touch screen (pointer: coarse); desktop sizes unchanged
- [x] #4 field-font-floor.test.ts fails when a rule in the app, @nigel/ui or @nigel/theme sets a text field's font and its last font declaration does not read the floor; it finds fields by element, by a class or id the same file puts on a native field, and by a WA field's input, textarea or display-input part, ignores comments and checks every selector in a list. A native field with no font rule of its own is not caught
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Cause: wa-input values set at --wa-form-control-value-font-size = 14px (sign-in fields), below iOS Safari's 16px focus-zoom threshold. At normal zoom the dashboard already fit 390px (scrollWidth == innerWidth); the nav is the deliberate drawer behind the menu button below 48rem. Fix: --nc-font-size-field-floor (16px under pointer: coarse) read by the WA value token, wc-register-toolbar's override, wa-textarea and wa-select's display input via controlsCss, and the native fields in wc-client-form, wc-command-palette, wc-invoice-form, wc-review-form and the reports select. Checked at 390px in WebKit: dashboard, register, review, reports, import, reconcile, clients, invoices, documents, accounts, categories, rules, settings incl. Letterhead.
<!-- SECTION:NOTES:END -->
