# Product foundation

What Nigel is, who it is for, what is free, what may be sold, and where the lines are. The
website and every commercial decision trace back to this document. Prices are not in this
file.

## What Nigel is

Nigel is local-first bookkeeping for freelancers and small consultancies: cash-basis,
single-entry, bank imports, rules-based categorization, invoicing and client documents, in
one binary, storing everything in one SQLite file the operator owns, encrypted if the
operator sets a password. A personal profile serves household books with the same machinery.

Raygun builds Nigel to keep its own books and would build it anyway. That is why it is free.

**The wedge against QuickBooks** is ownership: no subscription hostage-taking, no cloud
custody of your books, no per-seat upsell. Your books are a file on your disk.
**The wedge against open-source ledgers** is polish: a real web app and desktop app, a CLI
built to be scripted, invoices a client can pay online, documents a client can accept,
without giving up the file.

## Who it is for

- **The person who runs it themselves.** At home in a terminal. They install the binary, run
  `nigel serve`, bring their own accounts for delivery, and may host it for a partner or an
  office. They never pay, and nothing is held back from them.
- **The person who never opens a terminal.** They use the Mac app. They are the only likely
  subscriber to Nigel Cloud.

## The promise

Four commitments, permanent:

1. **The source is MIT, forever.** Anyone can build the full app from this repository, and
   the build they make is not feature-gated, time-limited or watermarked. Contributions are
   MIT under the repository's license, with nothing to sign. No other license is held in
   reserve.
2. **Everything that runs on your machine is free, forever.** Free is everything that runs
   on the operator's machine or the operator's own accounts, in every build on every
   platform. Only what runs on Nigel's servers may be charged for. There are no paid builds,
   no license keys and no "Pro" features: a feature that would sell well is still free if it
   runs on the operator's machine.
3. **The books are a local file, forever.** No Nigel feature may require cloud custody of
   the books. Hosted offerings are convenience around the file, never a migration of the
   file into our hands. Wherever a self-hosted route to the same result is possible, it
   stays free and documented.
4. **Never nagware.** An unconfigured or unpurchased capability does not nag, upsell inside
   workflows, or render broken controls. A control that cannot work does not render: the pay
   button precedent (live, inert or absent) is the pattern. Nigel Cloud may be mentioned in
   the Mac App Store app in three places only:
   - first-run setup, in one question about how to send invoices;
   - Settings, under Delivery;
   - the send screen, which states the current delivery mode as a fact and links to
     Settings, with no price and no button.

   An offer is a nag if it appears more than once without the operator going to look for it.
   Every other build mentions Nigel Cloud nowhere.

## What exists today

- **Built:** the source; the `nigel` binary on GitHub Releases, with the whole web app
  inside it; the desktop app from source for macOS, Windows and Linux; delivery through the
  operator's own accounts (`hosted`); shared books on the operator's own server.
- **Planned, with no dates:** PDF delivery through the operator's own mail client (`local`,
  epic 114); the Mac App Store app; a Linux executable; Nigel Cloud.

The Mac App Store app and Nigel Cloud are built when there is time. Nothing here promises
either.

## What is free and what is sold

| | Free: your machine and your accounts | Nigel Cloud: our servers |
|---|---|---|
| The app | Every build on every platform, with updates | Nothing |
| Invoices and documents | A PDF from your own mail client (`local`), or pages, a pay button and online acceptance through your own R2, Mailgun and Stripe (`hosted`) | Pages and mail sent for you (`nigel`) |
| Bank sync | Your own SimpleFIN account | Not offered |
| Sharing the books | Named users on your own `nigel serve` | End-to-end encrypted sync |
| Backup | `nigel backup` to your own disk | Zero-knowledge encrypted backup |

The `delivery` setting names the three modes. `hosted`, the bring-your-own-accounts path,
stays first-class: it is what keeps promise 2 true for invoicing.

| Mode | Who uses it | What their client gets |
|---|---|---|
| `hosted` | The person who runs Nigel themselves | Page, pay button, online acceptance |
| `local` | The Mac app user, out of the box | A PDF in their inbox |
| `nigel` | The Mac app user who subscribes | Page, pay button, online acceptance |

## Builds

- **The `nigel` binary** is the whole product, `nigel serve` and the web app included.
- **Mac:** a free download from the Mac App Store. The store is the only Mac channel.
- **Linux:** one free executable.
- **Windows:** build from source. A signed Windows build is made when a Nigel Cloud
  subscriber asks for one. Their subscription covers the signing certificate, and the build
  is then free to everyone.
- **From source:** the desktop app builds on all three platforms, and always will.

No price, signing key or store credential is committed to this repository, and every
service endpoint the app uses can be overridden in config. The Nigel Cloud service lives in
a private repository that depends on this one, never the reverse. The Mac App Store build is
packaged, signed and uploaded outside this repository (`backlog/decisions/decision-3`).

## The Mac App Store build

- **Free, sandboxed, and updated by the store.** It has no update mechanism of its own and
  asks for no license key (guideline 2.4.5).
- **Nigel Cloud is sold in it,** as an auto-renewing subscription by in-app purchase. At
  first this is the only place Cloud is sold. A web checkout follows when someone asks for
  one and will pay.
- **A lapsed subscription turns off Nigel Cloud and nothing else.** The books keep working,
  delivery falls back to `local`, and the app says so once.
- **2.0, the Mac App Store release, ships without Nigel Cloud if Cloud is not ready.** It
  needs `local` delivery to send an invoice at all.

## Nigel Cloud

Cloud is convenience hosting, never data custody. Each part ships when its client half in
this repository and its service half in the private repository are both real. In order:

1. **Hosted invoice delivery.** Invoice pages published to nigel.works and mail sent from a
   per-tenant subdomain with correct SPF and DKIM, replacing the R2, Mailgun and DNS setup
   with a subscription. Payments stay the operator's own Stripe.
2. **Hosted documents and acceptance.** Document pages and the accept endpoint served by
   nigel.works. When we host the acceptance record, Nigel is a third-party witness to
   assent, with the same no-legal-claim scope.
3. **Encrypted backup and sync.** Zero-knowledge snapshot backup and device-to-device sync
   of the database: ciphertext only, and the key never leaves the operator. Conflicts are
   surfaced, not silently merged.
4. **Shared books from anywhere.** End-to-end encrypted sync: the books live on their
   members' devices and travel through a relay as ciphertext, and sharing wraps the books'
   key to each member. The relay is one the operator can run themselves.

**Nigel never has access to an operator's books** (decision-12). No Nigel service holds a
key to the books or a readable copy of them, in storage, in memory or in transit. Nigel
Cloud may hold **published items**, which are what the operator has chosen to send to a
third party: a sent or scheduled invoice and its page, PDF, payment link and status, or a
document out for signature. It acts on those alone: it delivers scheduled invoices on time,
marks an invoice page paid when Stripe reports a payment, sends reminders, and seals
incoming events for the operator's devices to record.

Multi-tenant hosted live books, with Nigel holding keys, are not on any roadmap.

## Sharing the books

An operator gives a bookkeeper or accountant access by adding a named user to their own
`nigel serve`. Each person has their own sign-in and one of three roles: admin, bookkeeper
or read-only. An audit trail completes it (epic 32). This is free, and the operator hosts
it.

An operator who does not run a server cannot share their books until end-to-end encrypted
sync exists. Nigel still never reads the books.

## Others may host or rebuild Nigel

MIT lets anyone build, redistribute, host and sell Nigel, and that is accepted on purpose. A
host that keeps its customers' books is offering something Nigel itself never will.

The one thing asked is the name. The trademark policy is `TRADEMARK.md` at the repository
root: a package that builds an unmodified release may keep the name. A host or a modified
build may say that it runs Nigel or is built from it, and does not call itself Nigel or
Nigel Cloud or use the icon. No trademark registration is filed. One is
filed when the first of three things happens: Nigel Cloud takes money, the Mac app goes on
the store, or a look-alike appears.

## Support

Today support is the documentation and GitHub issues. From the Mac App Store release:

- **Everyone** gets the documentation, an FAQ and one support email address, answered best
  effort with no promised time.
- **Nigel Cloud subscribers** get a stated response time for Cloud itself: delivery, pages,
  mail and billing.
- **Nobody** gets bookkeeping or tax advice. Nigel is not an accountant.

GitHub issues stay the public tracker for bugs and requests.

## If Nigel Cloud never pays

Nigel remains a free tool Raygun uses for its own books, maintained at the pace of Raygun's
needs. That is the accepted worst case. It is never a reason to charge for the app, add paid
features or sell builds.

Nigel has no telemetry to measure with, so whether Cloud is working is judged from Apple's
figures and the Cloud service's own: downloads, Cloud trials started per 100 downloads,
trials that convert, subscribers still paying at month three, and support emails per week.

## Non-goals

- No feature-gated or crippled build, ever. No paid builds, license keys or "Pro" features.
- No access to an operator's books: no custody of keys or readable books on our
  infrastructure, ever (decision-12).
- No in-app purchase other than the Nigel Cloud subscription in the Mac App Store build.
- No in-app payment processing. Payments remain the operator's Stripe relationship.
- No resold bank feed. Bank sync is the operator's own SimpleFIN account.
- No e-signature product claims. Hosted acceptance is recorded assent, witnessed.
- No dates promised for the Mac App Store app or Nigel Cloud.
