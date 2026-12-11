---
id: decision-2
title: 'Licensing: MIT, with no CLA and no license in reserve'
date: '2026-08-17 17:38'
status: accepted
---
## Context

Three postures were evaluated against the product strategy in `docs/product/foundation.md`:
a free app on every platform, with a hosted service as the only thing sold.

- **MIT.** Anyone may rebuild, redistribute, host and sell Nigel; only the name is
  reserved. In exchange: the strongest launch story and distribution channel for a product
  with no marketing budget, a verifiable trust story ("read the code") that *is* the
  positioning against cloud bookkeeping, and frictionless contribution, which matters most
  for the long tail of bank importers.
- **Fair Source (FSL-1.1-MIT).** Source stays public; commercial substitutes, hosted clones
  among them, are barred per version for two years. The gain is legal protection for a
  hosted service's income. The costs: the OSI label is lost, a CLA becomes mandatory from
  the first patch, FOSS-only distros are out, and every conversation about Nigel spends its
  time on licensing.
- **Fully proprietary.** Pricing power and exit optionality, at the cost of the audit
  story, the bus-factor answer and the only free distribution channel.

Raygun builds Nigel for its own books and would build it anyway. Income from Nigel Cloud is
welcome and not required, so no revenue needs a license to defend it.

## Decision

Nigel is MIT, without qualification.

1. **No contributor license agreement.** A contribution is licensed under the repository's
   license, as GitHub's terms provide for any repository that carries one. There is nothing
   to sign.
2. **No license in reserve.** Fair Source is rejected, not deferred. Others may build, host
   and sell Nigel, and that is accepted.
3. **The name is the one thing reserved.** `TRADEMARK.md` at the repository root says a
   package that builds an unmodified release may keep the name, and that a host or a
   modified build may state that it runs Nigel or is built from it, and does not call
   itself Nigel or Nigel Cloud or use the icon. No registration is filed for now. One is
   filed when the first of three things happens: Nigel Cloud takes money, the Mac app goes
   on the store, or a look-alike appears. National Instruments has a live US application
   for NIGEL for test and measurement software, so a filing starts with a trademark lawyer,
   not with a form.

## Consequences

- `docs/product/foundation.md` promise 1 ("The source is MIT, forever") stands with no
  qualification.
- `CONTRIBUTING.md` says in one sentence that contributions are MIT. The repository carries
  no CLA text, signature ledger or CLA workflow.
- Without a CLA there is no explicit patent grant from contributors and no single-owner
  title to the whole codebase. Both are accepted.
- Without a registration, the name rests on the policy, on first use and on goodwill. A
  takedown is slower until a registration exists.
