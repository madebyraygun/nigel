---
id: TASK-115.1
title: 'nigel.works: the public site'
status: To Do
assignee: []
created_date: '2026-08-17 15:27'
updated_date: '2026-12-11 15:44'
labels:
  - product
  - docs
milestone: m-3
dependencies: []
parent_task_id: TASK-115
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The public site at nigel.works, built on the existing `site/` machinery. It describes one free product in the present tense, traceable to `docs/product/foundation.md` and never contradicting it.

- The landing page says what Nigel is (local-first books, the file is yours), links the repository and the free downloads, and answers "Why is it free?" truthfully, as `docs/product/foundation.md` does.
- The Mac app gets one undated sentence until it is on the store, and an App Store link once it is.
- No purchase flow, no pricing section, and no Nigel Cloud waitlist or sign-up.
- The site stays static: no backend, no analytics beyond what the host provides, no cookies requiring a banner.
- Screenshots and examples use the demo database and the fictional cast only.
- The existing docs/FAQ site content (task 22 territory) folds in or links out: one site, one navigation.
- Support is the docs, the FAQ and one support email address, answered best effort.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 The site is static, carries no tracking requiring consent, and all screenshots use demo data with the fictional cast
- [ ] #2 FAQ and documentation pages are published (formerly TASK-22)
- [ ] #3 nigel.works describes Nigel as one free product, every claim on it traces to docs/product/foundation.md, and it carries no purchase flow, price or Nigel Cloud waitlist
- [ ] #4 A visitor can reach the repository and the downloads in one click each from the landing page
- [ ] #5 Before an App Store submission, the support and privacy policy URLs are live
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
A support page and a privacy policy are App Store requirements (the store asks for both URLs). They are needed before an App Store submission and not before; the site can launch without them.
<!-- SECTION:NOTES:END -->
