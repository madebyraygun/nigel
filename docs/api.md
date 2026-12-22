# HTTP API

`nigel serve` exposes a JSON API and the web UI on the loopback interface. This
document is the endpoint inventory — every API change updates it in the same
commit.

## Running the server

```bash
nigel serve                 # binds 127.0.0.1:5731 and opens a browser
nigel serve --port 8080     # a different port
nigel serve --port 0        # an ephemeral port (the chosen port is printed)
nigel serve --no-open       # print the URL instead of launching a browser
```

In local mode the server prints a URL containing a one-time session token and
opens it unless `--no-open` was passed. In shared mode it prints no token (see
[Modes](#modes)). Ctrl-C shuts it down, draining in-flight requests.

An encrypted database unlocks before the server binds when
`NIGEL_DB_PASSWORD_FILE` (a path to a file holding the password, one trailing
newline stripped, at most 4 KiB) or `NIGEL_DB_PASSWORD` is set; setting both is
an error. A password that does not unlock the books, or a file that cannot be
read, stops `nigel serve` with the error. With neither variable set, or on
unencrypted books, startup is unchanged: encrypted books start locked and
unlock over loopback.

`nigel serve` writes these to stderr before it binds, each only when it applies:

- local mode with `server_public_url` set: the address is ignored until the
  books have a user;
- shared mode on unencrypted books: the sign-in layer protects the API, not the
  file on disk;
- shared mode with `server_public_url` and no `client_ip_header`: every request
  arrives from the proxy's address and shares one sign-in rate limit;
- shared mode with users whose two-step secrets this machine's `server.key`
  cannot open, listing their emails and the `nigel user reset-password
  <email> --clear-totp` recovery;
- `server.key` or its directory readable by other users.

Shared mode prints `Nigel is serving <company> to signed-in users at
<server_public_url> (and http://127.0.0.1:<port>).` with `server_public_url`
set, or `Nigel is serving <company> to signed-in users at
http://127.0.0.1:<port>.` without it, and no token link, so no credential
reaches a journal. Local mode prints the token link as it always has.

### Settings

| Key | Environment | Value |
|---|---|---|
| `server_public_url` | `NIGEL_SERVER_PUBLIC_URL` | One `https://` origin: host, an optional port, no path, query or credentials |
| `client_ip_header` | `NIGEL_CLIENT_IP_HEADER` | `CF-Connecting-IP` or `X-Forwarded-For` (any case), or unset |

The environment variable wins over `settings.json`. Values are trimmed, and a
blank value counts as unset. A value that does not parse stops `nigel serve` at startup with an error naming
it. `server_public_url` refuses every spelling of the loopback interface
(`localhost`, `*.localhost`, `127.0.0.1`, `127.1`, `2130706433`, `0x7f.1`, `[::1]`,
`::ffff:127.0.0.1`, `0.0.0.0`, `[::]`), because loopback is always accepted and
the `Secure` cookies and HSTS that follow this address must never reach it. The
default port 443 is never part of the address.

## Modes

The server is in one of two modes, derived from the books.

- **Local** — the books have no users, or are encrypted and still locked.
  Exactly what the server has always been: the token link, the `nigel_session`
  cookie it sets, loopback only.
- **Shared** — the books are open and have at least one user. Only signed-in
  users are admitted. `GET /auth?token=…` answers `401 unauthorized` with
  `details.mode = "shared"` and sets no cookie, and a non-loopback `Host` is
  accepted only when it is `server_public_url`.

The mode is read at startup, again after an unlock and after a data-directory
switch, and — while local — on a request to the public host or carrying the
token cookie, at most every 2 seconds. That is how a first `nigel user add` takes
effect without a restart. The mode never returns to local within a run, and
entering shared mode retires the token, so a stale reading can only ever be the
one that accepts less. A failure to read the books leaves the mode where it was
and is logged once.

## Security model

Localhost is not a trust boundary on its own, so the checks below apply in order.

1. **Bind.** The listener is on `127.0.0.1` only — never `0.0.0.0`. Anything
   reached from elsewhere arrives through a tunnel or proxy on the same machine.
2. **Host/Origin.** The `Host` header, and `Origin` when the request carries
   one, must name `localhost`, `127.0.0.1`, or `[::1]` on any port, in both
   modes. In shared mode the `server_public_url` host is also accepted, and its
   origin is compared whole: scheme, host and port. A request whose `Host` is
   the public host accepts only the public origin, never a loopback one.
   Anything else is `403 forbidden`. Matching is exact, so names like `127.0.0.1.example.com` that
   resolve to loopback are still rejected — this is what blocks DNS rebinding.
   Allowing any loopback port is what lets the vite dev server on `:5173` proxy
   through. A request is judged by its `Host` only when it carries exactly one
   `Host` header; two are refused. A proxy or tunnel must therefore forward the
   public name as `Host`: a forwarded `Host: 127.0.0.1` is answered as
   loopback.
3. **Session.** Every `/api` route except `POST /api/auth/login` needs one.
   - *Local:* a 32-byte token generated per server run. `GET /auth?token=<token>`
     compares it in constant time, sets the `nigel_session` cookie (`HttpOnly`,
     `SameSite=Strict`, `Path=/`), and redirects to `/`. Without the cookie the
     response is `401 unauthorized`.
   - *Shared:* `Authorization: Bearer <hex>` when that header is present (a
     malformed one is `401`, never a fall back to the cookie), otherwise the
     `nigel_session` cookie. The token is looked up by its SHA-256 and joined to
     a user who is not disabled; the user's role is read on every request, so a
     disable takes effect on the next one. A missing, unknown, expired or
     disabled session is `401 unauthorized` with `details.mode = "shared"`.

   Static assets carry no data and are served without a session.
4. **Role.** Every route has a minimum role, listed under [Roles](#roles). A
   signed-in user below it gets `403 forbidden` with `details: { "reason":
   "role", "required": "<role>" }`. The local owner — a local-mode token
   session, or the desktop shell — passes every listed route.

The token is never written to disk and never appears in a response body. The
database password is likewise runtime-only.

Two routers are built from the same routes. `build_router` is what `nigel serve`
runs: it puts every `/api` route behind the session layer, because anything on
the machine can reach a loopback port. `build_desktop_router` takes its trusted
origin as a parameter and carries no session layer at all — a desktop shell
serves it over a custom URI scheme registered inside its own process, which
nothing else on the machine can address. The absence is structural rather than
conditional: the layer is not attached, so there is no flag that could be set
wrongly. Every desktop request runs as the local owner, so `GET /api/auth/me`
answers `local` there whatever the books hold. Both routers carry the role
guard.

### Roles

| Role | Can |
|---|---|
| `admin` | Everything: users, the books password, the bank-sync connection, the data folder, app settings, the letterhead (name, address, phone, logo, payment instructions, the default email greetings and the email sign-off), countersigning documents, and everything a bookkeeper can do |
| `bookkeeper` | All bookkeeping: imports and bank sync, categorizing, review, reconciling, rules, accounts and categories, clients, invoices (sending, recording payments, the reminders switch) and reports and exports. Documents: file, edit, replace a draft's PDF, revise, send, record responses, sync, republish the signing record and withdraw. Not countersigning, which signs for the business |
| `read_only` | `GET` only: the dashboard, register, reports, exports, lists, bank-sync links, invoice and document detail and previews |

The order is `read_only < bookkeeper < admin`. The local owner passes every
check. The role is read from the user row on every request, so a role change
or a disable takes effect on the user's next request without a new sign-in.

- **Deny by default.** A request is judged by its method and the route
  template it matched. A route with no entry below is `403 forbidden` with
  `details.reason = "no_role_entry"`, for every caller, the local owner
  included; so is a method a listed path does not serve. `HEAD` is judged as
  `GET`. A path that matches no route reaches the `404` fallback, which needs
  only a session.
- **Read-only is `GET` only**, and `GET` never changes the books. The one
  `GET` above read-only is `GET /api/users`, which lists every user's email.
  The `POST`s any signed-in user may make are their own sign-out and the
  `/api/account/*` routes.
- **On a shared server**, `GET /api/status` answers `dataDir` and
  `dataDirDisplay` as `null` to anyone below admin, and `POST
  /api/imports/confirm` and `POST /api/sync/run` name their `snapshot`
  relative to the data folder (`snapshots/…`) rather than as a full path.
  An error answered to anyone below admin names a file under the data
  folder relative to it (`templates/invoice.html`) and one under the
  configuration folder relative to that (`settings.json`).

| Method | Route | Minimum role |
|---|---|---|
| POST | `/api/auth/login` | pre-auth |
| POST | `/api/auth/logout` | read-only |
| GET | `/api/auth/me` | read-only |
| POST | `/api/account/password` | read-only |
| POST | `/api/account/totp/setup` | read-only |
| POST | `/api/account/totp/confirm` | read-only |
| POST | `/api/account/totp/remove` | read-only |
| GET | `/api/ping` | read-only |
| GET | `/api/status` | read-only |
| POST | `/api/unlock` | admin |
| POST | `/api/setup` | admin |
| GET | `/api/users` | admin |
| POST | `/api/users` | admin |
| PATCH | `/api/users/{id}` | admin |
| POST | `/api/users/{id}/disable` | admin |
| POST | `/api/users/{id}/enable` | admin |
| POST | `/api/users/{id}/reset-password` | admin |
| DELETE | `/api/users/{id}/sessions` | admin |
| DELETE | `/api/users/{id}/totp` | admin |
| GET | `/api/settings/app` | read-only |
| PUT | `/api/settings/app` | admin |
| GET | `/api/settings/company` | read-only |
| PUT | `/api/settings/company` | admin |
| GET | `/api/settings/emails` | read-only |
| PUT | `/api/settings/emails/{key}` | admin |
| DELETE | `/api/settings/emails/{key}` | admin |
| POST | `/api/settings/emails/{key}/preview` | admin |
| POST | `/api/settings/emails/{key}/test` | admin |
| GET | `/api/settings/reminders` | read-only |
| PUT | `/api/settings/reminders/cadence` | admin |
| POST | `/api/settings/reminders/preview` | admin |
| GET | `/api/settings/reminders/first-run` | read-only |
| PUT | `/api/settings/reminders/enabled` | admin |
| POST | `/api/settings/data-dir` | admin |
| POST | `/api/settings/password/set` | admin |
| POST | `/api/settings/password/change` | admin |
| POST | `/api/settings/password/remove` | admin |
| GET | `/api/reports/pnl` | read-only |
| GET | `/api/reports/expenses` | read-only |
| GET | `/api/reports/tax` | read-only |
| GET | `/api/reports/cashflow` | read-only |
| GET | `/api/reports/balance` | read-only |
| GET | `/api/reports/flagged` | read-only |
| GET | `/api/reports/register` | read-only |
| GET | `/api/reports/k1` | read-only |
| GET | `/api/exports/pnl` | read-only |
| GET | `/api/exports/expenses` | read-only |
| GET | `/api/exports/tax` | read-only |
| GET | `/api/exports/cashflow` | read-only |
| GET | `/api/exports/balance` | read-only |
| GET | `/api/exports/flagged` | read-only |
| GET | `/api/exports/register` | read-only |
| GET | `/api/exports/k1` | read-only |
| GET | `/api/accounts` | read-only |
| POST | `/api/accounts` | bookkeeper |
| PATCH | `/api/accounts/{id}` | bookkeeper |
| DELETE | `/api/accounts/{id}` | bookkeeper |
| GET | `/api/categories` | read-only |
| POST | `/api/categories` | bookkeeper |
| PATCH | `/api/categories/{id}` | bookkeeper |
| DELETE | `/api/categories/{id}` | bookkeeper |
| GET | `/api/rules` | read-only |
| POST | `/api/rules` | bookkeeper |
| POST | `/api/rules/test` | bookkeeper |
| PATCH | `/api/rules/{id}` | bookkeeper |
| DELETE | `/api/rules/{id}` | bookkeeper |
| GET | `/api/imports` | read-only |
| GET | `/api/imports/formats` | read-only |
| GET | `/api/imports/{id}/rejects` | read-only |
| GET | `/api/csv-profiles` | read-only |
| POST | `/api/imports/upload` | bookkeeper |
| POST | `/api/imports/preview` | bookkeeper |
| POST | `/api/imports/confirm` | bookkeeper |
| DELETE | `/api/imports/{id}` | bookkeeper |
| GET | `/api/sync` | read-only |
| POST | `/api/sync/setup` | admin |
| POST | `/api/sync/accounts/refresh` | bookkeeper |
| PUT | `/api/sync/accounts/map` | bookkeeper |
| POST | `/api/sync/run` | bookkeeper |
| PATCH | `/api/transactions/{id}` | bookkeeper |
| POST | `/api/categorize` | bookkeeper |
| GET | `/api/review/queue` | read-only |
| GET | `/api/review/{id}` | read-only |
| POST | `/api/review/{id}/apply` | bookkeeper |
| POST | `/api/review/{id}/undo` | bookkeeper |
| POST | `/api/reconcile` | bookkeeper |
| GET | `/api/reconciliations` | read-only |
| GET | `/api/clients` | read-only |
| GET | `/api/clients/{id}` | read-only |
| POST | `/api/clients` | bookkeeper |
| PATCH | `/api/clients/{id}` | bookkeeper |
| DELETE | `/api/clients/{id}` | bookkeeper |
| POST | `/api/clients/{id}/archive` | bookkeeper |
| POST | `/api/clients/{id}/unarchive` | bookkeeper |
| GET | `/api/invoices` | read-only |
| GET | `/api/invoices/aging` | read-only |
| GET | `/api/invoices/next-number` | read-only |
| GET | `/api/invoices/{number}` | read-only |
| GET | `/api/invoices/{number}/preview` | read-only |
| GET | `/api/invoices/{number}/preview.pdf` | read-only |
| POST | `/api/invoices` | bookkeeper |
| PATCH | `/api/invoices/{number}` | bookkeeper |
| DELETE | `/api/invoices/{number}` | bookkeeper |
| POST | `/api/invoices/{number}/send` | bookkeeper |
| POST | `/api/invoices/{number}/email-preview` | bookkeeper |
| POST | `/api/invoices/{number}/duplicate` | bookkeeper |
| POST | `/api/invoices/{number}/void` | bookkeeper |
| GET | `/api/invoices/{number}/void-recipients` | read-only |
| POST | `/api/invoices/{number}/pay` | bookkeeper |
| PUT | `/api/invoices/{number}/reminders` | bookkeeper |
| POST | `/api/invoices/sync` | bookkeeper |
| GET | `/api/documents` | read-only |
| GET | `/api/documents/{id}` | read-only |
| GET | `/api/documents/{id}/preview` | read-only |
| GET | `/api/documents/{id}/preview.pdf` | read-only |
| GET | `/api/documents/{id}/signing-record.pdf` | read-only |
| GET | `/api/documents/{id}/executed.pdf` | read-only |
| GET | `/api/document-kinds` | read-only |
| POST | `/api/documents` | bookkeeper |
| PATCH | `/api/documents/{id}` | bookkeeper |
| POST | `/api/documents/sync` | bookkeeper |
| POST | `/api/documents/{id}/send` | bookkeeper |
| POST | `/api/documents/{id}/email-preview` | bookkeeper |
| POST | `/api/documents/{id}/accept` | bookkeeper |
| POST | `/api/documents/{id}/request-changes` | bookkeeper |
| POST | `/api/documents/{id}/decline` | bookkeeper |
| POST | `/api/documents/{id}/countersign` | admin |
| POST | `/api/documents/{id}/withdraw` | bookkeeper |
| GET | `/api/documents/{id}/withdraw-recipients` | read-only |
| POST | `/api/documents/{id}/revise` | bookkeeper |
| POST | `/api/documents/{id}/replace` | bookkeeper |
| POST | `/api/documents/{id}/signing-record` | bookkeeper |
| POST | `/api/document-kinds/{id}/reactivate` | bookkeeper |

### Shared-mode refusals

A shared server refuses the operations that would swap or re-key its books
under it, for every role, before reading the body:

| Route | In shared mode |
|---|---|
| `POST /api/settings/data-dir` | `409 conflict`, `details.reason = "shared_mode"`. Change the folder on the server with `nigel load`, then restart `nigel serve` |
| `POST /api/settings/password/{set,change,remove}` | `409 conflict`, `details.reason = "shared_mode"`. Use `nigel password` on the server, then update the credential `nigel serve` unlocks with |
| `POST /api/unlock` | Not reachable: a shared server is unlocked. Admin-only for the desktop and a local server |

So no shared-mode screen ever asks for or changes the books password.

### Sessions

A shared-mode session cookie is `nigel_session=<token>; HttpOnly;
SameSite=Strict; Path=/; Max-Age=<seconds>`, with `; Secure` when the request's
`Host` is `server_public_url`. Loopback is plain http and omits it.

- A session ends after 30 days without use and in any case 90 days after
  sign-in. A session row is created only by a completed sign-in.
- A request more than an hour after the session was last seen renews it: the
  idle window restarts, never past the 90-day limit, and a cookie session gets
  a fresh `Set-Cookie` with the same token and a `Max-Age` equal to the time
  remaining.
- A session answers only on the transport it was issued for. A cookie session
  presented as a bearer token, and a bearer session sent as a cookie, are both
  `401`.
- Expired sessions are deleted at startup and at each sign-in.
- While the user's `mustChangePassword` is set, the session may call only
  `GET /api/auth/me`, `GET /api/status`, `GET /api/ping`,
  `POST /api/account/password` and `POST /api/auth/logout`; everything else is
  `403 password_change_required`.
- Changing a password ends the user's other sessions and keeps the current one.

### CSRF

`SameSite=Strict` stops a cross-site page sending the cookie. Behind it, the
`Host` check above, and the `Origin` check when one is sent. In shared mode a
state-changing request (anything but `GET`, `HEAD` or `OPTIONS`) that
authenticates with the cookie and carries no `Origin` is `403 forbidden` with
`details.reason = "origin_required"`; a browser sign-in (`client` of `browser`)
without `Origin` is refused the same way. Bearer-token requests and `native`
sign-ins are exempt, since nothing sends a bearer header on a page's behalf.
No `GET` changes the books.

### Response headers

| Header | Where |
|---|---|
| `X-Content-Type-Options: nosniff` | every response |
| `X-Frame-Options: DENY` | every response (the invoice and document previews answer `SAMEORIGIN` for their own frame) |
| `Referrer-Policy: same-origin` | every response |
| `Cache-Control: no-store` | every `/api` response |
| `Strict-Transport-Security: max-age=31536000` | responses to the `server_public_url` host only; on loopback it would pin `localhost` to https |

### Rate limits

In memory and process-wide, so a restart clears them. An attempt is charged
when it is admitted, before any password is checked; the handler then settles
it. Parallel guesses therefore cannot all pass the check, and a locked bucket
answers without spending any Argon2 time.

| Bucket | Key | Limit | Lockout |
|---|---|---|---|
| Account | The normalized email, including emails that match no user | 5 failures | 15 minutes |
| Client IP | An IPv4 address or an IPv6 /64 (an IPv4-mapped address counts as IPv4) | 20 failures in a sliding 15 minutes | 15 minutes |

- A count with no failure for 15 minutes starts again from zero.
- A wrong password and a wrong code are failures. `totp_required`, a request
  the server could not judge (`500`), and a successful sign-in take the charge
  back; a sign-in also resets the account's count.
- Account routes that check a current password (`/api/account/*`) charge the
  same two buckets: a stolen session cannot be used to guess the password. On
  those routes only a correct code on `totp/remove` resets the account's
  count. Proving the password alone takes back that attempt's charge and leaves
  earlier failures standing, and a wrong code on `totp/remove` is charged.
  Confirming a setup (`totp/confirm`) is not limited: the secret it guesses
  against is the caller's own.
- Entries for emails that belong to a user are never evicted. Entries for
  other emails and for client IPs are capped at 10,000 each; when a table is
  full of running lockouts a new unknown email or new IP is admitted untracked
  rather than refused. A flood therefore cannot lock real users out, and the
  accepted cost is that during a large flood (tens of thousands of failures
  from thousands of /64s within 15 minutes) an attacker can tell real emails,
  which lock, from unknown ones, which no longer do. The server logs
  `limiter_full` (at most once a minute) when a table reaches that state.
- A locked sign-in is `429 too_many_attempts` with `details.retryAfterMs`
  (never more than one lockout). Its message, "Sign-in is temporarily
  unavailable. Try again later.", accuses no one. An account route locked the
  same way says "Too many wrong passwords. Try again later."

**`client_ip_header`.** The client IP is the TCP peer, unless the peer is
loopback and `client_ip_header` is set. Then it is `CF-Connecting-IP` as given,
or the rightmost entry of `X-Forwarded-For`, with any `:port` or `[v6]:port`
stripped. The header is read only from a loopback peer, so a remote client
cannot choose its bucket. A header that is configured but absent falls back to
the peer; one that is present but holds no address gets its own bucket (not the
proxy's) and logs `ip=invalid-forwarded`. With the header unset behind a proxy,
every client shares the proxy's bucket.

### Event lines

Sign-in events go to stderr, one line each, for the journal:

```
auth event=login_failed email="nobody@example.com" user=- ip=203.0.113.9 session=- reason=credentials by=-
```

Absent fields are `-`. On a line about an admin's action, `email` and `user`
name the user acted on, `session` is the admin's session, and `by` is the
admin's user id, or `local` for the local owner. The email is cut to 254 characters and quoted with
escapes, so a typed email cannot start a second line, and no line can hold a
password, code or token. `ip` is the full address for a resolved client, or
`invalid-forwarded`. `event` is one of:

| `event` | When | `reason` |
|---|---|---|
| `login_succeeded` | A session was issued | |
| `login_failed` | Wrong password or code | `credentials`, `code` |
| `login_refused` | A locked bucket refused the attempt; `email` is the normalized account key, not the raw input | |
| `lockout` | An attempt started a lockout | `account`, `ip` |
| `logout` | A session was ended | |
| `password_changed` | `POST /api/account/password` succeeded | |
| `totp_enabled` | Two-step was confirmed | |
| `totp_removed` | Two-step was removed | |
| `totp_unavailable` | The secret could not be opened with this machine's `server.key` | |
| `shared_mode_began` | The server entered shared mode | |
| `limiter_full` | A limiter table is full of lockouts | `account`, `ip` |
| `user_added` | `POST /api/users` | |
| `user_role_changed` | `PATCH /api/users/{id}` changed the role | |
| `user_renamed` | `PATCH /api/users/{id}` changed the name | |
| `user_disabled`, `user_enabled` | `POST /api/users/{id}/disable`, `/enable` | |
| `user_password_reset` | `POST /api/users/{id}/reset-password` | |
| `user_sessions_ended` | `DELETE /api/users/{id}/sessions` | |
| `user_totp_removed` | `DELETE /api/users/{id}/totp` | |

## Locked state

An encrypted database starts **locked**: the server has the file but not the
key. `GET /api/ping`, `GET /api/status`, `POST /api/unlock`,
`POST /api/auth/login`, `POST /api/auth/logout` and `GET /api/auth/me` answer in
that state (login answers `409 local_mode`, since locked books have no readable
users); every other `/api` path returns `423 locked` until the password arrives —
including unknown ones, which are locked before they are reported missing. Unlocking also runs any pending schema migrations, which
`nigel serve` cannot run at startup on a database it cannot open.

Unlock is process-wide, so one server run serves one database — the same
assumption every CLI subcommand makes. The password is held only in memory for
the lifetime of the process; it is never written to disk, logged, or echoed in
a response. (It does sit in the request buffer until that is dropped, exactly as
it does in the terminal prompt.)

An unencrypted database is never locked and needs no unlock call.

## Conventions

- All endpoints live under `/api` and speak JSON in both directions.
- Every API-visible field is `camelCase`.
- Date parameters mirror the CLI: `year` (integer), `month` (`YYYY-MM`), `from`
  and `to` (`YYYY-MM-DD`, which must be supplied as a pair), `account` (name).
- The web UI's TypeScript mirror of these structs lives in
  `web/apps/app/src/api/types.ts` — one interface per response struct, named
  after it. Anything added here is added there in the same commit.

### Error envelope

Errors always take this shape, with `details` present only when there is
structured context to give:

```json
{ "error": { "code": "not_found", "message": "No API endpoint at /api/nope" } }
```

| Code | Status | Meaning |
|------|--------|---------|
| `bad_request` | 400 | Malformed or contradictory parameters |
| `unauthorized` | 401 | Missing or invalid session; in shared mode `details.mode = "shared"` |
| `invalid_password` | 401 | Wrong database password; `details` carries the attempt budget |
| `invalid_credentials` | 401 | Login refused: the email, password, user status or code didn't match |
| `totp_required` | 401 | The password was correct; send it again with `code` |
| `password_change_required` | 403 | This session's user must change a temporary password first |
| `too_many_attempts` | 429 | Login rate limit; `details.retryAfterMs` says how long |
| `busy` | 503 | No password-verification slot came free within 2 seconds; retry after `details.retryAfterMs` |
| `forbidden` | 403 | Host/Origin check failed, a cookie write without `Origin` (`details.reason = "origin_required"`), the role check (`details.reason = "role"`, `details.required`), or a route with no role (`details.reason = "no_role_entry"`) |
| `not_found` | 404 | No such route or record |
| `conflict` | 409 | A guardrail blocked the change; `details` carries a reason code, including `local_mode`, `shared_mode`, `last_admin`, `self` and `duplicate_email` |
| `payload_too_large` | 413 | An upload exceeded the size limit |
| `locked` | 423 | The database is encrypted and not yet unlocked |
| `internal` | 500 | Unexpected server-side failure |
| `upstream_failed` | 502 | Stripe, R2, Mailgun or a SimpleFIN bridge refused or could not be reached; `details.service` names it |
| `feature_disabled` | 501 | The build lacks the required cargo feature |
| `greeting_invalid` | 422 | An email greeting or the sign-off is over the length limit (`details.maxChars` is the limit), names a placeholder its kind does not offer (`details.placeholder` is the first such name), or opens one with `${` and never closes it (`details.unclosed` is `true`); a settings write adds `details.field` |

## Endpoints

### `GET /auth?token=<token>`

Exchanges the startup token for a session cookie. Responds `302` with
`Location: /` and a `Set-Cookie` header on success, `401` otherwise — in shared
mode always `401` with `details.mode = "shared"`, and no cookie. This is the
only route outside `/api` that is part of the API surface.

### `GET /api/ping`

Liveness probe. Requires a session (any role); touches no data.

```json
{ "ok": true, "version": "1.0.1" }
```

### `GET /api/status`

Server and database state. Answers in every state, including locked and
uninitialized, so the SPA can decide which screen to show before it has data.

```json
{
  "initialized": true,
  "encrypted": true,
  "locked": false,
  "mode": "local",
  "companyName": "Bluepeak LLC",
  "profile": "business",
  "version": "1.0.1",
  "dataDir": "/home/you/Documents/nigel",
  "dataDirDisplay": "~/Documents/nigel",
  "pdfExport": true,
  "updateAvailable": "1.0.2",
  "invoicing": {
    "sendConfigured": false,
    "syncConfigured": true,
    "missing": ["r2_bucket", "public_base_url"]
  },
  "documents": {
    "sendConfigured": false,
    "syncConfigured": true,
    "responseForm": false,
    "missing": ["r2_bucket", "documents_base_url"]
  }
}
```

A `settings.json` that cannot be read or parsed is `500 internal` with
`details.reason` = `settings_unreadable` and a message naming the file and the
parse error, here and on every `/api/settings/*` route — never the answer of an
unconfigured install. Routes that write settings refuse the same way and leave
the file untouched.

`initialized` is whether there are books here — the database file exists **and**
has been written to. A zero-byte file, which is what a stray connection leaves
behind, reads as uninitialized, and a client that sees `false` shows the setup
gate rather than a dashboard over nothing. `encrypted` is whether it needs
a key, and `locked` whether this process still lacks that key. `companyName` is
`null` while locked or uninitialized — reading it requires the key — and
`dataDir` names the directory of the database the server actually opened;
`dataDirDisplay` is the same path with the home directory written as `~`, for
showing to a person, and is the full path when the directory is outside home.
On a shared server both are `null` for anyone below admin.
`mode` is `local` or `shared` (see [Modes](#modes)); a desktop shell always
reports `local`. `profile` is `business` or `personal` — which chart of accounts the database
was created with (`nigel init --profile`). The SPA hides the K-1 worksheet
from the report directory and relabels the name field for personal books;
while locked or uninitialized it reads `business`, since the profile lives in
the database. The K-1 report and export routes stay reachable either way,
exactly as `nigel report k1` does in a terminal.
`pdfExport` is whether this binary was built with the `pdf` feature; a client
uses it to decide whether to offer a PDF download at all (see
[Exporting reports](#exporting-reports)).

`updateAvailable` is the version of a newer release, or `null`. It is the check
`nigel` already runs at launch, under the same rules: the `update_check` setting
turns it off, and GitHub is asked at most once every 24 hours. It runs in a
background task started with the server rather than inside the handler, so it is
`null` on the first status calls of a run and fills in once GitHub answers — a
client that wants to catch it re-reads status rather than expecting it on the
first fetch. A platform with no release asset reports `null`, matching what
`nigel update` could actually install.

`invoicing` reports which of the nine invoicing keys are set, **by name only** —
the values never leave the process, and the names are already published in
[`invoicing.md`](invoicing.md). `sendConfigured` is all nine present;
`syncConfigured` is `stripe_secret_key` alone, which is all `invoice sync`
needs. `missing` lists the unset ones in that document's order. A client uses it
to disable Send and to say which keys are in the way.

`publicBaseUrlWarning` is absent from the example above because
`public_base_url` is unset there — an unset key is `missing`'s business. The
field appears only when the key **is** set and its path does not end in `/i`,
the prefix Nigel writes every object under; the two are mutually exclusive, so
it can never sit beside `public_base_url` in `missing`. It is a caution rather
than a refusal — an edge rewrite can map that prefix onto the
domain root — so a client renders it beside the Send action without blocking it.
Like every other field here it carries no configured value, only the sentence.

`documents` is the same report for the documents feature, again **by key name
only**. `sendConfigured` is every key a document send needs: the Mailgun and R2
keys it shares with invoicing, `r2_private_bucket`, and a documents base — the
`documents_base_url` key, or `public_base_url` with its trailing `/i` read as
`/d`. Stripe is not among them. `syncConfigured` is the four keys a response
sync reads: `r2_account_id`, `r2_access_key`, `r2_secret_key` and
`r2_private_bucket`. `responseForm` is whether `document_response_url` is set,
which decides if the page a signer receives carries a form or only the PDF.
`missing` lists the unset send keys in that order. A client uses it to disable
Send and Sync and to say which keys are in the way.

Both `invoicing` and `documents` are **absent while the database is locked**.
`/api/status` is one of the three ungated paths, and which integrations an
installation has configured is not something to tell a caller who has not
passed the gate.

### `POST /api/unlock`

Supplies the password for an encrypted database.

```json
{ "password": "…" }
```

On success the process adopts the key, runs any pending migrations, and answers
`200`:

```json
{ "locked": false }
```

Calling it again while already unlocked is a no-op `200`; it is not a password
checker. On an unencrypted database it is `400 bad_request`.

A wrong password is `401` with code `invalid_password`:

```json
{
  "error": {
    "code": "invalid_password",
    "message": "Wrong password.",
    "details": { "attemptsRemaining": 1, "retryAfterMs": 0 }
  }
}
```

`attemptsRemaining` counts down from 3 and then stays at 0 — there is no hard
lockout, because whoever is at the keyboard can always restart the server.
Instead, repeated failures get slower: the server holds the response back before
answering, and `retryAfterMs` reports how long it held *this* one. Since that
delay has already been served, the client may retry immediately.

| Consecutive failures | 1 | 2 | 3 | 4 | 5 | … | 8+ |
|---|---|---|---|---|---|---|---|
| Delay | 0 | 0 | 1s | 2s | 4s | ×2 | 30s |

A successful unlock resets the counter. It is not persisted, so restarting the
server clears it.

### `POST /api/setup`

Creates a set of books on a machine that has none. The web and desktop
equivalent of the terminal's onboarding: the same four answers, the same three
exits.

```json
{
  "userName": "Marta",
  "companyName": "Cedar Systems",
  "profile": "business",
  "password": "…",
  "action": "fresh"
}
```

`profile` is `business` or `personal` and picks the chart of accounts.
`password` is optional; when present the database is encrypted from its first
write, and the process stays unlocked afterwards. `action` is `fresh` — an
empty ledger — or `demo`, which additionally builds `<data_dir>/demo/` with its
own seeded database for a fictional consultancy and points the server at it.
Unknown fields are refused.

The answer is a full [`StatusResponse`](#get-apistatus) for the database that
now exists, so a client needs no second round trip before it renders.

Setup runs once. A call against books that already exist is `409` with
`details.reason` of `already_initialized` — the guard is the route's, not the
client's, so no client bug can write over somebody's ledger. An unknown
`profile`, or a password holding a control character, is `400`.

It is not exempt from the locked guard and needs no exemption: an
uninitialized database cannot be locked. In web mode the session guard applies
as it does to every other endpoint.

**Loading books that already exist is not this endpoint.** That is
[`POST /api/settings/data-dir`](#switching-data-directory), which already
validates, migrates and rebinds, and which relocks the server when the target
turns out to be encrypted.

### Signing in

Shared mode only. In local mode the three routes below answer as noted, and
every account route is `409 conflict` with `details.reason = "local_mode"`.
All three answer while the books are locked.

#### `POST /api/auth/login`

The one `/api` route that needs no session. Capped at 8 KiB (`413
payload_too_large`).

```json
{ "email": "pat@example.com", "password": "…", "code": "123456", "client": "browser" }
```

`code` is needed only when the user has two-step on. `client` is `browser` (the
default) or `native`, for an app that holds its own token. A browser sign-in
must carry an `Origin` header, or it is `403` with `details.reason =
"origin_required"`.

| Answer | When |
|---|---|
| `200`, `browser` | `{ "user": {…} }` and the `nigel_session` `Set-Cookie` (`Max-Age` 2,592,000, 30 days) |
| `200`, `native` | `{ "user": {…}, "token": "<hex>", "expiresAt": "…" }` and no cookie; the token is sent back as `Authorization: Bearer` |
| `401 totp_required` | The password was right and two-step is on, but `code` is missing. Not a failure: send all three fields again |
| `401 invalid_credentials` | A wrong email, password, code, or a disabled user, all with "That email and password don't match." A wrong code, which is only answered after the password was proven, says "That code didn't match. Check the time on your device." |
| `429 too_many_attempts` | A rate limit is running; `details.retryAfterMs` |
| `503 busy` | No password-verification slot came free within 2 seconds; retry after `details.retryAfterMs`. Not a failed attempt |
| `409 conflict` | `details.reason = "local_mode"` |
| `500 internal` | `details.reason = "totp_unavailable"`: this machine's `server.key` cannot open the user's secret. An admin clears it with `nigel user reset-password <email> --clear-totp` |

Every sign-in runs exactly one Argon2id verification, a warmed dummy hash for an
unknown address, so timing reveals nothing about which emails exist.
At most as many verifications run at once as the machine has cores, capped at
four. An admitted attempt that finds every slot taken waits up to 2 seconds for
one; if none comes free it is refused `503 busy` and is not charged against the
sign-in limits. The sign-in limits also bound how many attempts one client can
have waiting.

`user` is `{ id, email, displayName, role, totpEnabled, mustChangePassword }`.
It carries no hash or secret.

#### `POST /api/auth/logout`

Ends the current session and answers `200 { "loggedOut": true }`, with an
expiring `Set-Cookie` for a browser session. In local mode there is no session
and the answer is the same.

#### `GET /api/auth/me`

```json
{
  "mode": "shared",
  "user": {
    "id": 2, "email": "pat@example.com", "displayName": "Pat Example",
    "role": "bookkeeper", "totpEnabled": true, "mustChangePassword": false
  },
  "role": "bookkeeper"
}
```

In local mode, and on a desktop shell, `mode` is `local`, `user` is `null` and
`role` is `admin`. A client keys what it shows off `role`.

### Your account

The signed-in user's own password and two-step verification, open to every role
and to a user who must change a temporary password. Each body is capped at 8 KiB.
In local mode these are `409 local_mode`. A wrong current password or a wrong
code counts against the [rate limits](#rate-limits).

| Route | Body | Effect |
|---|---|---|
| `POST /api/account/password` | `currentPassword`, `newPassword` | Sets the new password, clears `mustChangePassword`, and ends the user's other sessions. `200 { "changed": true }` |
| `POST /api/account/totp/setup` | `currentPassword` | `200 { "setupId", "secret", "otpauthUri", "qrSvg" }`: the base32 secret, the `otpauth://` URI and a server-drawn SVG QR code. Nothing is stored yet |
| `POST /api/account/totp/confirm` | `setupId`, `code` | Checks the code against the pending secret, then seals and stores it. `200 { "totpEnabled": true }` |
| `POST /api/account/totp/remove` | `currentPassword`, `code` | Clears the secret. `200 { "totpEnabled": false }` |

A setup holds its secret in memory for 10 minutes, for the session that started
it; another session cannot confirm it, and starting again replaces it. The first
confirmation on a machine creates `server.key`, the key that seals every user's
secret.

`details.reason` on a refusal:

| Status | `reason` | When |
|---|---|---|
| 400 | `wrong_password` | The current password is wrong |
| 400 | `too_short`, `too_long`, `matches_identity`, `unchanged` | The new password breaks a rule |
| 400 | `wrong_code` | The code is wrong (confirm, remove) |
| 409 | `setup_expired` | The setup is unknown, expired, or another session's |
| 409 | `totp_enabled` | Two-step is already on (setup, confirm) |
| 409 | `totp_not_enabled` | Two-step is not on (remove) |
| 409 | `local_mode` | The server has no users |
| 500 | `totp_unavailable` | The server key is missing or unreadable |

A `429 too_many_attempts` on these routes reads "Too many wrong passwords. Try
again later." Like sign-in, a route that checks the current password answers
`503 busy` when no password-verification slot comes free within 2 seconds. The
`setup` response holds the secret, so the server clears its own copies as soon
as it can; the response body itself cannot be erased from memory by the server.

### Users

Admin-only. They work only on books that already have users; on books with
none every route is `409 local_mode`, because the first user is added on the
server with `nigel user add`. Bodies are capped at 8 KiB and unknown fields are
refused.

| Route | Body | Answer |
|---|---|---|
| `GET /api/users` | — | `[UserRow]`, oldest first |
| `POST /api/users` | `email`, `displayName`, `role` | `201 { "user": UserRow, "temporaryPassword" }` |
| `PATCH /api/users/{id}` | `role?`, `displayName?` | `{ "user": UserRow }` |
| `POST /api/users/{id}/disable` | — | `{ "user": UserRow }`; ends all their sessions |
| `POST /api/users/{id}/enable` | — | `{ "user": UserRow }` |
| `POST /api/users/{id}/reset-password` | — | `{ "temporaryPassword" }`; sets `mustChangePassword` and ends all their sessions |
| `DELETE /api/users/{id}/sessions` | — | `{ "ended": n }`: sign out everywhere |
| `DELETE /api/users/{id}/totp` | — | `{ "user": UserRow }`; removes their two-step verification |

```json
{
  "id": 2,
  "email": "sam@example.com",
  "displayName": "Sam Example",
  "role": "bookkeeper",
  "totpEnabled": false,
  "mustChangePassword": true,
  "disabled": false,
  "createdAt": "2026-12-09T17:00:00Z",
  "lastSeenAt": null,
  "activeSessions": 0
}
```

`role` is `admin`, `bookkeeper` or `read_only`. A new user and a reset user
sign in with the temporary password and must choose their own before anything
else. The temporary password appears in that one answer and in no log line.
Disabling a disabled user and enabling an enabled one succeed unchanged.

An admin cannot act on themselves here, except to end their own sessions:
changing their own role (the same role is a no-op), disabling themselves,
resetting their own password and removing their own two-step are `409 self`.
The last two would let a session alone replace a password or second factor
without the current one `/api/account/*` asks for. Ending their own sessions
ends the current one too; for a cookie session the answer clears the cookie.

`details.reason` on a refusal:

| Status | `reason` | When |
|---|---|---|
| 400 | `empty_patch` | `PATCH` with neither field |
| 404 | `user` | No user has that id |
| 409 | `duplicate_email` | Another user has that email |
| 409 | `last_admin` | The change would leave no enabled admin |
| 409 | `self` | The admin named themselves (above) |
| 409 | `local_mode` | The books have no users |

## Reading data

Every endpoint below answers `423 locked` until an encrypted database has been
unlocked. All are `GET`, and all are read-only. Most read the database;
`/api/imports/formats` reads a compiled-in list and is gated by policy rather
than need, for the same reason `settings/app` is.

Every `/api/reports/*` route answers with the `{ "granularity": …, "report": … }`
envelope described under [Report responses](#report-responses); the type in the
table is what `report` holds. The list routes below it answer with a bare array.

| Route | Parameters | Response |
|---|---|---|
| `/api/reports/pnl` | `year`, `month`, `from`+`to` | `ReportEnvelope<PnlReport>` |
| `/api/reports/expenses` | `year`, `month` | `ReportEnvelope<ExpenseBreakdown>` |
| `/api/reports/tax` | `year` | `ReportEnvelope<TaxSummary>` |
| `/api/reports/cashflow` | `year`, `month` | `ReportEnvelope<CashflowReport>` |
| `/api/reports/balance` | — | `ReportEnvelope<BalanceReport>` |
| `/api/reports/flagged` | — | `ReportEnvelope<FlaggedTransaction[]>` |
| `/api/reports/register` | `year`, `month`, `from`+`to`, `account` | `ReportEnvelope<RegisterReport>` |
| `/api/reports/k1` | `year` | `ReportEnvelope<K1PrepReport>` |
| `/api/accounts` | — | `Account[]` |
| `/api/categories` | — | `CategoryRow[]` |
| `/api/rules` | — | `RuleRow[]` |
| `/api/imports` | — | `ImportListItem[]` |
| `/api/imports/{id}/rejects` | — | `ImportReject[]` |
| `/api/imports/formats` | — | `ImporterFormat[]` |
| `/api/csv-profiles` | — | `CsvProfile[]` |
| `/api/clients` | `includeArchived` | `Client[]` |
| `/api/clients/{id}` | — | `ClientDetail` |
| `/api/invoices` | `status`, `clientId`, `asOf` | `InvoiceListRow[]` |
| `/api/invoices/{number}` | `asOf` | `InvoiceDetail` |
| `/api/invoices/aging` | `asOf` | `AgingReport` |
| `/api/invoices/next-number` | — | `{ number }` |

### Date parameters

The parameters a route accepts are exactly the flags its `nigel report`
subcommand accepts. Passing one a route does not support is `400`, rather than
being ignored: silently dropping `from`/`to` from an expense breakdown would
answer a question nobody asked.

- `year` — an integer, e.g. `2025`.
- `month` — `YYYY-MM`, zero-padded. Supplying `month` alone also fixes the year.
- `from` and `to` — `YYYY-MM-DD`, zero-padded, and **must be supplied as a
  pair**. One without the other is `400`.
- `account` — an account name, on `/api/reports/register` only. A name no
  account has is `404`; an account that simply has no matching transactions is a
  `200` with an empty `rows`.

When both `year` and `month` are given, `year` wins and `month` contributes only
its month number — `?year=2024&month=2025-03` means March 2024. This matches the
CLI.

Unlike the CLI, which ignores a date it cannot parse and quietly widens the
query, the API rejects it: `?month=2025-13`, `?month=2025-3`, and
`?from=2025-1-5` are all `400`.

### Report responses

Every report is wrapped with the date granularity it supports, so the SPA can
build its date controls from the response instead of a hardcoded table:

```json
{
  "granularity": "monthAndYear",
  "report": { "income": [], "expenses": [], "totalIncome": 0, "totalExpenses": 0, "net": 0 }
}
```

`granularity` is one of `monthAndYear` (P&L, expenses, cash flow, register),
`yearOnly` (tax, K-1), or `none` (balance, flagged). It tells the client which
of `year` and `month` that route will accept.

The balance report's accounts each carry `class` and `naturalBalance` beside
`balance`. `balance` is the register summed with the signs the transactions were
imported with, which is what `total` adds up; `naturalBalance` is the same
figure stated so that more of what the class is reads positive — a liability
with money owed reports positive.

`ytdNetIncome` is this calendar year's revenue and spending plus every
transaction that still has no category; equity moves and transfers stay out of
it. `uncategorizedTotal` and `uncategorizedCount` are the share of that figure
nobody has sorted yet and how many transactions it came from, for the same year
and the same transfer exclusion. They are `0` on a book with nothing waiting,
and every surface that prints the figure footnotes them when they are not.

The tax summary's line items each carry `class` as well, and it is what they
are ordered by: revenue first, then equity, then expense, then the two
balance-sheet classes a category should not be on at all. `categoryType` is
still the word the Type column prints; `class` is what the ordering and the
K-1's treatment follow.

### List responses

The nine list endpoints answer with a bare JSON array — no envelope, no
pagination.

- `/api/accounts` — every account, by name.
- `/api/categories` — the active chart of accounts; soft-deleted categories are
  omitted. Both carry `class` — `asset`, `liability`, `equity`, `revenue` or
  `expense`.
- `/api/rules` — active rules in the order the categorizer applies them:
  priority descending, ties by id. `vendor` is `null` when the rule sets none.
- `/api/imports` — import history, newest first, each with the number of
  transactions still attached and, in `malformedCount`, the number of rows that
  import dropped. An import whose transactions were undone still lists, at
  `transactionCount: 0`.
- `/api/imports/{id}/rejects` — the rows one import could not parse, in file
  order: `rowNumber`, the raw `content`, and the parser's `reason`. An id no
  import has is a `404`; an import that dropped nothing is an empty array.
- `/api/csv-profiles` — saved generic-CSV column mappings, by name:

```json
[
  {
    "name": "chase",
    "config": { "dateCol": 0, "descCol": 1, "amountCol": 3, "dateFormat": "%m/%d/%Y" }
  }
]
```

- `/api/clients` — every active invoicing client, by name. `email`,
  `billingAddress` and `notes` are `null` when unset, and `archivedAt` is
  `null` on every row this route answers by default. `?includeArchived=true`
  adds the archived clients, each carrying the date it was archived;
  `?includeArchived=false` is the default spelled out, and any other value is a
  `400`. The order is by name in both cases — an archived row does not sink to
  the bottom.
- `/api/invoices` — every invoice, number descending.

### Invoicing

`{number}` throughout is the **invoice number** — what the CLI takes, what a
person reads off the invoice, and what `#/invoices/1248` carries. Row ids
stay internal.

#### `GET /api/clients/{id}`

One client's own fields, flattened, plus its invoice history and open balance —
the same round trip `nigel client show` makes:

```json
{
  "id": 1, "name": "Acme Co", "email": "ap@acme.test",
  "billingAddress": "1 Main St, Portland OR", "notes": null,
  "archivedAt": null,
  "contacts": [
    { "id": 1, "clientId": 1, "email": "ap@acme.test", "name": "Ada Payne",
      "title": "AP Manager", "isBilling": true, "position": 0 }
  ],
  "invoices": [
    { "number": 1251, "status": "sent", "issueDate": "2026-03-06",
      "dueDate": "2026-04-06", "total": 1850.0, "paid": 0.0 }
  ],
  "outstanding": 3050.0
}
```

`outstanding` counts open invoices only — `sent`, `partial`, `overdue` — clamped
per invoice, so an overpayment on one cannot pay down another's balance. An
unknown id is `404` with `details.reason` = `client_not_found`.

#### `GET /api/invoices`

Number descending, each row carrying its client and paid-to-date so a list
screen needs no second request:

```json
[
  { "id": 5, "number": 1250, "status": "partial", "clientId": 1,
    "clientName": "Acme Co", "issueDate": "2026-02-20", "dueDate": "2026-03-20",
    "currency": "USD", "total": 3200.0, "paid": 2000.0, "balance": 1200.0 }
]
```

`clientName` is `string | null`: the join is a LEFT JOIN, so an invoice whose
client row is gone appears with a dash rather than vanishing from the list.

`status` accepts the six status words plus `open`, which is the
`sent,partial,overdue` set `sync` and the aging report already work in. Anything
else is `400` naming the legal set. `clientId` narrows to one client; an id no
client has is `404` `client_not_found`, not an empty array — filtering by
something that does not exist is a wrong question, the same reasoning
`/api/reports/register` applies to an unknown `account`.

`asOf` is the day the answer is about, `YYYY-MM-DD`, defaulting to the server's
today. An invoice past its due date with money owing reads `overdue` on that day
even when the stored status still says `sent` or `partial`, which is what keeps
this endpoint and `/api/invoices/aging` agreeing about the same invoice. The
overlay only ever widens, never narrows: asked about a past day, a status the
books already recorded is reported as stored, so an invoice a later event marked
`overdue` reads `overdue` on a day the report still buckets it as current. The
status filter selects on the same reading, so `?status=overdue` returns what the
rows are rendered as. Nothing is written by a read.

#### `GET /api/invoices/{number}`

The invoice's own fields flattened, plus everything a detail screen prints:

```json
{
  "id": 5, "number": 1250, "status": "partial", "currency": "USD",
  "subtotal": 3200.0, "tax": 0.0, "total": 3200.0,
  "issueDate": "2026-02-20", "dueDate": "2026-03-20",
  "notes": null, "terms": "Net 30",
  "stripePaymentLinkId": null, "stripePaymentLinkUrl": null,
  "publishedAt": "2026-02-20", "voidedAt": null,
  "client": { "id": 1, "name": "Acme Co", "email": "ap@acme.test" },
  "items": [], "payments": [],
  "paid": 2000.0, "balance": 1200.0,
  "publicUrl": "https://billing.example.com/i/aBc123.../index.html",
  "canEdit": false, "canSend": true, "canVoid": false, "canPay": true,
  "canDelete": false,
  "deleteBlocked": {
    "reason": "not_deletable",
    "message": "Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted"
  },
  "asOf": "2026-03-15",
  "emailGreeting": null,
  "reminders": {
    "enabled": true,
    "globalEnabled": true,
    "history": [
      { "offsetDays": -3, "decidedOn": "2026-03-17", "outcome": "sent" }
    ],
    "pending": [
      { "offsetDays": 7, "dueOn": "2026-03-27" },
      { "offsetDays": 14, "dueOn": "2026-04-03" },
      { "offsetDays": 21, "dueOn": "2026-04-10" },
      { "offsetDays": 28, "dueOn": "2026-04-17" }
    ],
    "then": "every week until paid",
    "stopped": null
  }
}
```

`emailGreeting` is the greeting the invoice's most recent send opened its email
with, stored as the template with its placeholders as written rather than the
filled text the client read, and `null` when that send carried none or the
invoice was never sent.

`reminders` is the invoice's payment-reminder state, read on `asOf`:

- **`enabled`** is the per-invoice switch, set with
  `PUT /api/invoices/:number/reminders`. **`globalEnabled`** is the switch for
  these books, set with `PUT /api/settings/reminders/enabled`.
- **`remindersWarning`** is present only when settings.json could not be read,
  so its deprecated `reminder_offsets` were not: `pending` is worked out on the
  books' own cadence, or the default, and the warning names the file. The detail still answers `200`: it is also the body of `pay` and
  `send`, which return it after their write has committed, so a broken settings
  file must not turn a recorded payment or a sent email into an error a client
  would retry.
- **`history`** is every offset of the cadence already discharged, earliest
  offset first: `offsetDays` relative to the due date (negative before it),
  `decidedOn` the run date that dealt with it, and `outcome` `sent`,
  `superseded` — a later reminder stood in for it and no email went out — or
  `sending`, a send whose outcome a run could not confirm, which is never sent
  again.
- **`pending`** is every offset that will still be sent if nothing about the
  invoice changes, with the day it falls on. A `dueOn` on or before `asOf`
  means the next `nigel invoice remind run` sends it. Of several offsets that
  have already passed only the one a run would send is listed, since the rest
  will be superseded by it. A repeating cadence lists its next three repeats,
  not every one.
- **`then`** is how the cadence goes on past the last of `pending` — `every
  week until paid` — and `null` when `pending` is all there is.
- **`stopped`** is why `pending` is empty when something is holding reminders
  back, and `null` otherwise. The first that applies of `void`, `draft`,
  `paid`, `no_due_date`, `no_payment_link`, `finished`, `invoice_off`,
  `global_off`. `finished` is an invoice whose former cadence had run its
  course when the books adopted their own (see
  [changing the cadence](invoicing.md#changing-the-cadence)), or, before
  they adopt, one adoption would mark; `enabled` then reads `false`, and
  turning it on keeps it chased. Before adoption, an invoice whose own switch
  is off reads `invoice_off`.
  `no_payment_link` is an invoice that was never sent from Nigel — an import —
  and so has no published page for a reminder to link to. With `stopped` null
  and `pending` empty, the cadence has run its course.

The invoice's `token` is **never** on the wire: it is the only access control on
a published invoice, and a response carrying one would put it into devtools
history and any future cache. What a client needs is the address, so the route
computes `publicUrl` from the token and `public_base_url` instead. It is `null`
— never an error — when the invoice was never published or `public_base_url` is
unset. The address names the `index.html` object rather than its directory: a
static host is not required to have an opinion about directories, and a plain R2
custom domain answers the directory form with a 404.

The five `can*` flags are the data layer's own guards, called rather than
re-derived: `canEdit` is `ensure_editable`, `canVoid` is `ensure_voidable`,
`canDelete` is `delete_blocker` answering nothing, and `canSend`/`canPay` are
`ensure_not_void` plus the email, total and balance checks. **A client must not
re-derive them from `status`** — an edit is blocked by recorded payments as well
as by status, and so is a delete, and a second copy of that rule is a second
copy of the guardrails. The flags disable a control; the `409` is what enforces
it.

`deleteBlocked` is why `canDelete` is false, and `null` when it is true: the
`reason` and `message` the `409` on `DELETE` would answer with, from the same
`delete_blocker` call. `reason` is `not_deletable` for an invoice that has been
sent, paid or voided, and `from_schedule` for a draft a recurring schedule
generated — a draft by every other test, which only void can cancel. A screen
uses it to say why Delete is off, and to point at Void when `canVoid` is true,
without making the request first.

`asOf` echoes the day the answer is about (below), so a client counting days to
the due date counts from the same day `status` was derived on rather than from
its own clock.

`asOf` is the day the answer is about, `YYYY-MM-DD`, defaulting to the server's
today. An invoice past its due date with money owing reads `overdue` on that day
even when the stored status still says `sent` or `partial`, which is what keeps
this endpoint and `/api/invoices/aging` agreeing about the same invoice. Nothing
is written by a read.

An unknown number is `404` with `details.reason` = `invoice_not_found`.

#### `GET /api/invoices/aging`

The A/R aging report: five buckets in fixed order, the open invoices behind
them sorted by days past due, and the outstanding total.

```json
{
  "asOf": "2026-03-15",
  "buckets": [{ "label": "current", "count": 2, "total": 3050.0 }],
  "invoices": [
    { "number": 1249, "client": "Globex", "dueDate": "2026-01-30",
      "daysPastDue": 44, "bucket": "31-60",
      "total": 960.0, "paid": 0.0, "balance": 960.0 }
  ],
  "outstanding": 4010.0
}
```

`asOf` is optional and defaults to the server's local today, which is what
`nigel invoice aging` uses. Where the CLI takes no date at all, the route does,
because a committed parity fixture cannot survive a bucket boundary being
crossed overnight. It is validated as strictly as every other date on this API:
zero-padded `YYYY-MM-DD`, and `2026-3-1` is a `400`.

This is the only aging route. `/api/reports` and `/api/exports` still carry
eight reports where the CLI has nine.

#### `GET /api/invoices/next-number`

`{ "number": 1253 }` — the number the next draft will take. It reads the counter
and **reserves nothing**, so a new-invoice form can show the number without
committing anyone to creating one.

#### Preview

| Route | Response |
|---|---|
| `GET /api/invoices/{number}/preview` | `text/html; charset=utf-8` |
| `GET /api/invoices/{number}/preview.pdf` | `application/pdf` |

Along with the report exports, these are the only responses on the API that are
not JSON — on success. Errors keep the envelope.

Both render through the same `render_invoice` seam `invoice send` publishes
through, so a preview cannot disagree with what a client receives, and neither
takes a gateway: no network call is possible from either route. Preview needs no
invoicing config at all; with `from_email` unset the direct-deposit contact line
renders the same visible placeholder the CLI prints a notice about.

The HTML response also carries `Content-Security-Policy: sandbox`, which covers
the case of the route being opened directly in a tab rather than framed. It is
the one response on this server that answers `X-Frame-Options: SAMEORIGIN`
instead of the blanket `DENY`: the SPA renders the preview in an
`<iframe sandbox>` with no `allow-same-origin`, and `DENY` blocks same-origin
framing too, so the frame would otherwise be blank. Everything else — including
`preview.pdf` and this route's own error responses — keeps `DENY`.
`X-Content-Type-Options: nosniff` is on every response this server sends.

The PDF response is a download named `invoice-{number}.pdf`. Without the `pdf`
feature it is `501 feature_disabled`, carrying the same sentence the CLI prints,
while the HTML route keeps working — the `/api/exports` treatment exactly. A
custom invoice template that does not validate is `400` naming the file, never a
silent fallback to the stock page.

### Documents

A document is a PDF filed for a client, sent to one signer and any
collaborators, answered online or recorded by hand, revised and countersigned.
Its **status** is derived from the rows on every read and is never stored:
`draft`, `sent`, `changes_requested`, `accepted`, `declined`, `executed` or
`withdrawn`. Document kinds are added, renamed and deactivated from the CLI
(`nigel document kinds`). `GET /api/document-kinds` is the read a filing form
needs, and with `includeInactive=true` also lists the deactivated kinds, which
`POST /api/document-kinds/{id}/reactivate` offers for new documents again.

| Route | Response |
|---|---|
| `GET /api/documents` | `DocumentListRow[]`, a bare array, newest change first |
| `GET /api/documents/{id}` | `DocumentDetail` |
| `GET /api/documents/{id}/preview` | `text/html; charset=utf-8` |
| `GET /api/documents/{id}/preview.pdf` | `application/pdf` |
| `GET /api/documents/{id}/signing-record.pdf` | `application/pdf` |
| `GET /api/documents/{id}/executed.pdf` | `application/pdf` |
| `GET /api/document-kinds` | `DocumentKind[]`, active kinds only; every kind with `includeInactive=true` (`true` or `false`, anything else is `400`) |

`GET /api/documents` takes `clientId`, `status` and `kind`, all optional and
combinable. A `clientId` that is not an integer, or a `status` that is not one
of the seven words, is `400` naming the valid ones; a `clientId` no client has
is `404` `client_not_found`.

```json
[
  { "id": 3, "title": "Website rebuild", "kind": "Proposal", "clientId": 1,
    "clientName": "Acme Co", "status": "sent", "latestVersion": 2,
    "sentAt": "2026-10-02", "updatedAt": "2026-10-02" }
]
```

`GET /api/documents/{id}` answers the document's own fields flattened, its
client's name, every version, and what may be done to it next:

```json
{
  "id": 3, "clientId": 1, "kindId": 1, "kind": "Proposal",
  "title": "Website rebuild", "status": "sent", "clientName": "Acme Co",
  "declinedAt": null, "declineNote": null, "withdrawnAt": null,
  "createdAt": "2026-10-01", "updatedAt": "2026-10-02",
  "versions": [
    { "id": 5, "documentId": 3, "number": 2, "checksum": "sha256:9c1f…",
      "sentAt": "2026-10-02", "createdAt": "2026-10-02",
      "executedChecksum": null, "executedPublicChecksum": null,
      "emailGreeting": "Thanks for the call. The SOW is attached.",
      "recipients": [
        { "id": 8, "versionId": 5, "role": "signer", "name": "Pat Example",
          "email": "pat@acme.test", "position": 0,
          "pageUrl": "https://docs.example.com/d/6b0e…/4ac2…/index.html" }
      ],
      "ccs": [
        { "id": 2, "versionId": 5, "role": "cc", "name": "Alex Example",
          "email": "alex@acme.test", "position": 0,
          "pageUrl": "https://docs.example.com/d/6b0e…/91d7…/index.html" }
      ],
      "signatures": [],
      "changeRequests": [],
      "reminders": [
        { "id": 1, "versionId": 5, "role": "signer", "name": "Pat Example",
          "email": "pat@acme.test", "sentAt": "2026-10-09" }
      ],
      "fileMissing": false }
  ],
  "canEdit": false, "canReplace": false, "canSend": false, "canRevise": true, "canAccept": true,
  "canRequestChanges": true, "canDecline": true, "canCountersign": false,
  "canWithdraw": true, "canRepublishSigningRecord": false
}
```

`reminders` lists each reminder `nigel document remind` emailed about the
version, oldest first: who it went to (`role` is `signer` or `collaborator`)
and the day it was sent.

A signature carries `role` (`client` or `countersign`), `method` (`online` or
`manual`), `name`, `title` (the role they signed in, or `null`), `signedAt`, the
`checksum` it was given on and, for an online one, `typedName`, `email`, `ip`
and `userAgent`. A change request carries
`name`, `note`, `requestedAt`, `method`, `checksum` and the same online
metadata. `checksum` always carries the `sha256:` prefix.

- **`executedChecksum`** and **`executedPublicChecksum`** are the checksums of
  an executed version's two executed copies — the signed PDF with the full or
  the redacted signing record appended. `executedChecksum` is set when the full
  copy is written to the data directory and `executedPublicChecksum` once the
  redacted copy is published; both are `null` otherwise, and both are cleared
  when no executed copy could be made. They are not the version's `checksum`,
  which stays the signed PDF's.
- **`emailGreeting`** is the greeting the version's emails opened with, stored
  as the template with its placeholders as written rather than any one
  recipient's filled text, and `null` when they carried none or the version is
  unsent.
- **`fileMissing`** is `true` on a version whose PDF is absent from the data
  directory, as after a restore from a backup that lacked the documents folder.
  Fetching such a version's PDF or sending it answers `409` `file_missing`.
- **No token is serialized.** Neither the document's token nor a recipient's
  appears as a field, and a version's stored file path does not either. Those
  tokens are the capability in a published address.
- **`pageUrl` embeds both tokens**, and is the one place they appear. It is
  computed for a recipient on a version that was **sent**, when a documents base
  is configured that would produce a working link, and is `null` otherwise — a
  draft's recipients do not exist, and an unsent version has no page. It is
  returned to the loopback SPA only; the detail is behind the session cookie
  like every other route.
- **The `can*` flags are the guards, called.** Each is `guards::can(status,
  action)`, the table the data layer enforces, so a flag cannot disagree with
  the `409` it predicts. `canReplace`, `canSend` and `canRevise` also require the client not
  to be archived, because the data-layer functions behind them refuse an
  archived client. A client must not re-derive any of them from `status`.

| Flag | From status |
|---|---|
| `canEdit`, `canReplace`, `canSend` | `draft` |
| `canRevise`, `canAccept`, `canDecline` | `sent`, `changes_requested` |
| `canRequestChanges` | `sent` |
| `canCountersign` | `accepted` |
| `canWithdraw` | `draft`, `sent`, `changes_requested` |
| `canRepublishSigningRecord` | `executed` |

A version newer than the last one sent reads as `draft`: after a revision the
change request still sits on the earlier version, and the document must be
sendable again.

The preview routes render the **latest** version. `preview` is the page a signer
would receive, built by the functions a send publishes through, with a stand-in
signer (the client's billing contact) and the PDF link pointed at `preview.pdf`;
`preview.pdf` is the filed PDF, `inline`, named after the title and version.
Neither takes a gateway, so no network call is possible and no configuration is
needed. The HTML response carries the same `Content-Security-Policy: sandbox`
and `X-Frame-Options: SAMEORIGIN` the invoice preview does, for the same reason;
`preview.pdf` keeps `DENY`. A PDF whose bytes no longer match the checksum
recorded at filing is `409` `file_changed`.

`signing-record.pdf` is an executed document's **full** signing record: the
one-page PDF naming the signed file's checksum and every signature on it,
including the IP address and browser of an online acceptance — the copy the
operator keeps and the signer is emailed. Collaborators and the published object
get a redacted copy without those two; see
[Documents](invoicing.md#the-signing-record). It is served from the copy kept in
the data directory, `inline`, named
`<Title>-v<n>-signing-record.pdf`; when there is no copy yet it is generated and
kept first. A document that is not executed is `409` `document_not_executed`,
and a build without the `pdf` feature is `501 feature_disabled`. It makes no
network call.

`executed.pdf` is the executed copy: the signed PDF with that full record
appended, named `<Title>-v<n>-executed.pdf` and served `inline` from the copy
kept in the data directory. When no copy is kept but a signing record is, it is
built in memory from the kept record and nothing is written. An encrypted or
unreadable signed PDF is `409` `executed_copy_unavailable`; see
[Documents](invoicing.md#the-executed-copy).

### Not-found reasons

A `404` carries `details.reason` wherever one route can be answering about more
than one thing, so a client is not left branching on the status alone:

| Reason | Raised by |
|---|---|
| `account_not_found` | An account name no account has |
| `category_not_found` | A category id that is gone or deactivated |
| `transaction_not_found` | A transaction id that is gone |
| `upload_not_found` | An `uploadId` that expired or never existed |
| `invoice_not_found` | An invoice number no invoice has |
| `client_not_found` | A client id no client has, including as a filter |
| `document_not_found` | A document id no document has |

## Changing data

Every endpoint in this section is part of a write flow, and every one is
refused with `423 locked` until an encrypted database is unlocked. Three are
`GET`s that a write flow reads first, and two of the `POST`s — `rules/test` and
`imports/preview` — are dry runs that write nothing.

| Route | Method | Body | Response |
|---|---|---|---|
| `/api/transactions/:id` | `PATCH` | `categoryId?`, `vendor?`, `flag?` | `RegisterRow` |
| `/api/categorize` | `POST` | — | `CategorizeResult` |
| `/api/review/queue` | `GET` | — | `FlaggedTxn[]` |
| `/api/review/:id` | `GET` | — | `RegisterRow` |
| `/api/review/:id/apply` | `POST` | `categoryId`, `vendor?`, `createRule?`, `rulePattern?` | `{ transactionId, ruleId }` |
| `/api/review/:id/undo` | `POST` | `ruleId?` | `RegisterRow` |
| `/api/accounts` | `POST` | `name`, `accountType`, `class?`, `institution?`, `lastFour?` | `Account` (`201`) |
| `/api/accounts/:id` | `PATCH` | `name?`, `class?` | `Account` |
| `/api/accounts/:id` | `DELETE` | — | `{ id, deleted }` |
| `/api/categories` | `POST` | `name`, `categoryType`, `class?`, `taxLine?`, `formLine?` | `CategoryRow` (`201`) |
| `/api/categories/:id` | `PATCH` | `name?`, `categoryType?`, `class?`, `taxLine?`, `formLine?` | `CategoryRow` |
| `/api/categories/:id` | `DELETE` | — | `{ id, deleted }` |
| `/api/rules` | `POST` | `pattern`, `categoryId`, `matchType?`, `vendor?`, `priority?` | `RuleRow` (`201`) |
| `/api/rules/:id` | `PATCH` | `pattern?`, `categoryId?`, `matchType?`, `vendor?`, `priority?` | `RuleRow` |
| `/api/rules/:id` | `DELETE` | — | `{ id, deleted }` |
| `/api/rules/test` | `POST` | `pattern`, `matchType?` | `RuleTestResult` |
| `/api/reconcile` | `POST` | `account`, `month`, `statementBalance` | `ReconcileResult` |
| `/api/reconciliations` | `GET` | `account` (query) | `ReconciliationRecord[]` |
| `/api/imports/:id` | `DELETE` | — | `{ id, deletedTransactions }` |
| `/api/clients` | `POST` | `name`, `email?`, `billingAddress?`, `notes?`, `contacts?` | `Client` (`201`) |
| `/api/clients/:id` | `PATCH` | `name?`, `email?`, `billingAddress?`, `notes?`, `contacts?` | `Client` |
| `/api/clients/:id` | `DELETE` | — | `{ id, deleted }` |
| `/api/clients/:id/archive` | `POST` | — | `Client` |
| `/api/clients/:id/unarchive` | `POST` | — | `Client` |
| `/api/invoices` | `POST` | `clientId`, `issueDate`, `dueDate?`, `currency?`, `items`, `notes?`, `terms?` | `InvoiceDetail` (`201`) |
| `/api/invoices/:number` | `PATCH` | `issueDate?`, `dueDate?`, `currency?`, `notes?`, `terms?`, `items?` | `InvoiceDetail` |
| `/api/invoices/:number` | `DELETE` | — | `{ id, deleted }` |
| `/api/invoices/:number/duplicate` | `POST` | — | `InvoiceDetail` (`201`) |
| `/api/invoices/:number/void` | `POST` | `email?`, `message?`, `note?`, `expected?` (or no body) | `VoidResult` |
| `/api/invoices/:number/void-recipients` | `GET` | — | `{ recipients, guessed, notice?, nobody?, opening, cautions, noteCaution? }` |
| `/api/invoices/:number/pay` | `POST` | `date`, `amount?`, `method?` | `PayResult` |
| `/api/invoices/:number/reminders` | `PUT` | `enabled` | `InvoiceDetail` |
| `/api/invoices/:number/send` | `POST` | `confirm` (must be `true`), `greeting?` | `SendResult` (with `configWarnings` and `warnings`) |
| `/api/invoices/:number/email-preview` | `POST` | `greeting?` | `EmailPreview` |
| `/api/invoices/sync` | `POST` | — | `SyncResult` |
| `/api/documents` | `POST` | multipart: `clientId`, `kind`, `title`, `file` | `DocumentDetail` (`201`) |
| `/api/documents/:id` | `PATCH` | `title?`, `kind?` | `DocumentDetail` |
| `/api/documents/:id/replace` | `POST` | multipart: `file` | `DocumentDetail` |
| `/api/documents/:id/revise` | `POST` | multipart: `file` | `DocumentActionResult` |
| `/api/documents/:id/send` | `POST` | `confirm` (must be `true`), `signer?`, `collaborators?`, `cc?`, `greeting?`, `checksum?` | `DocumentSendResult` |
| `/api/documents/:id/email-preview` | `POST` | `signer?`, `collaborators?`, `cc?`, `greeting?` | `EmailPreview` |
| `/api/documents/:id/accept` | `POST` | `name`, `title?`, `date?` | `DocumentActionResult` |
| `/api/documents/:id/request-changes` | `POST` | `name`, `note`, `date?` | `DocumentActionResult` |
| `/api/documents/:id/decline` | `POST` | `note?`, `date?` | `DocumentActionResult` |
| `/api/documents/:id/countersign` | `POST` | `name`, `title?`, `date?` | `DocumentActionResult` |
| `/api/documents/:id/withdraw` | `POST` | `email?`, `message?`, `note?`, `expected?`, `skipResponseCheck?` | `DocumentActionResult` with `emails` |
| `/api/documents/:id/withdraw-recipients` | `GET` | — | `{ recipients, nobody?, opening, noteCaution? }` |
| `/api/documents/:id/signing-record` | `POST` | `{}` | `DocumentActionResult` with `published` |
| `/api/document-kinds/:id/reactivate` | `POST` | — | `DocumentKind`; `409 already_active` for an active kind, `404 kind_not_found` for none |
| `/api/documents/sync` | `POST` | — | `DocumentSyncReport`, plus `noticeWarnings` when any |
| `/api/sync/setup` | `POST` | `token` | `SyncState` |
| `/api/sync/accounts/refresh` | `POST` | — | `SyncState` |
| `/api/sync/accounts/map` | `PUT` | `key`, `account` (`null` to stop syncing) | `SyncState` |
| `/api/sync/run` | `POST` | `dryRun?`, `since?` | `SyncRunResult` |

### Write conventions

- **Creating** answers `201` with the new row, which carries the id and any
  server-side defaults. **Editing** and **deleting** answer `200`; deletes carry
  a small JSON body rather than a bare `204` so every response decodes the same
  way.
- **`PATCH` is a true partial update.** A field you omit is left alone, so two
  screens editing different fields of the same row cannot blank each other's
  work. A `PATCH` with no recognized field is `400` — an empty edit is more
  likely a bug than an intention.
- **`null` clears a field**, where clearing makes sense: `vendor` on a
  transaction or a rule, `taxLine` and `formLine` on a category, `email`,
  `billingAddress` and `notes` on a client, `dueDate`, `notes` and `terms` on an
  invoice. `categoryId` is the exception — `null` there is `400`, because
  uncategorizing is what `/api/review/:id/undo` is for.
- Unknown fields in a body are ignored, except on `/api/imports/preview` and
  `/api/imports/confirm`, where an unrecognized key is a `400`: those two carry
  the column mapping, and a misspelled field there would silently import the
  wrong columns.
- Requesting a route with the wrong method is axum's bodyless `405`, the one
  response on the API that is not an error envelope.

### Transaction edits

`PATCH /api/transactions/:id` is what the register's edit dialog and flag button send. All
three fields are applied in one database transaction, so a rejected value — an
unknown `categoryId`, say — leaves the row exactly as it was.

```json
{ "categoryId": 12, "vendor": "Adobe", "flag": false }
```

`flag` is a state, not a toggle: sending `true` twice leaves the transaction
flagged once, which is what lets a client retry without wondering whether the
first attempt landed. The response is the full register row, ready to swap into
a table in place.

`POST /api/categorize` runs the rules engine over everything uncategorized, the
same pass an import ends with, and answers with what it did:

```json
{ "categorized": 12, "stillFlagged": 3 }
```

### Review

`GET /api/review/queue` is the work list — flagged transactions, oldest first.
`GET /api/review/:id` fetches one, for re-reviewing a specific transaction the
way `nigel review --id` does.

`apply` records a decision and optionally turns it into a rule:

```json
{ "categoryId": 12, "vendor": "Adobe", "createRule": true, "rulePattern": "ADOBE" }
```

```json
{ "transactionId": 42, "ruleId": 7 }
```

`ruleId` is `null` unless a rule was created. `createRule` without a
`rulePattern` is `400` rather than a silently rule-less success.

`undo` takes that `ruleId` back:

```json
{ "ruleId": 7 }
```

It re-flags the transaction, clears the category and vendor, and **deletes** the
rule outright — undo leaves no trace of the decision, which is what makes the
review screen's back button safe. The body is required, but `{}` is valid and
means "just restore the transaction". The response is the restored register row.

### Accounts, categories, and rules

Accounts are hard-deleted and categories are soft-deleted, exactly as in the CLI
and the TUI. `PATCH /api/accounts/:id` takes a name, a class, or both;
institution, last four and `accountType` are set at creation, which is all the
data layer offers. A patch with neither field is a `400`.

`class` is the accounting class — `asset`, `liability`, `equity`, `revenue`,
`expense` — and anything outside those five is a `400`. Omitting it on a create
derives it: an account from its `accountType` (`credit_card` and
`line_of_credit` are liabilities, everything else an asset) and a category from
its `categoryType` (`income` → `revenue`, `expense` → `expense`). A client that
has never heard of the field therefore keeps working unchanged.

Rules address their category by **id**; only the CLI resolves a category name.
`matchType` defaults to `contains` and `priority` to `0`, matching
`nigel rules add`. A `matchType` outside `contains`, `starts_with`, and `regex`
is `400`, as is a `regex` pattern that will not compile — the categorizer
answers "no match" to both, so a rule saved with either would be dead weight.

`POST /api/rules/test` is a dry run against the real transaction descriptions,
the same scan `nigel rules test` prints:

```json
{ "pattern": "ADOBE", "matchType": "contains" }
```

```json
{
  "total": 3,
  "matches": [{ "description": "ADOBE CREATIVE CLOUD", "count": 3 }]
}
```

Identical descriptions collapse into one entry with a count, busiest first.
Matching nothing is a `200` with `total: 0`, not an error.

### Reconcile and undo

`POST /api/reconcile` compares a statement balance against the calculated one
and **records the result**, including a mismatch — that record is how the
history knows which months have been checked. `GET /api/reconciliations`, with
an optional `?account=`, returns that history newest month first.

```json
{ "account": "BofA Checking", "month": "2025-02", "statementBalance": 4928.01 }
```

```json
{
  "isReconciled": true,
  "statementBalance": 4928.01,
  "calculatedBalance": 4928.01,
  "discrepancy": 0.0
}
```

`DELETE /api/imports/:id` rolls back one import — its transactions and its
record — the way `nigel undo` rolls back the most recent one. It answers with
`{ "id": 3, "deletedTransactions": 42 }`. An import that is already gone is
`404`, not a successful undo of nothing.

### Invoicing

`{number}` is the invoice number, as it is on the read routes.

#### Clients

```json
{ "name": "Initech", "email": "ap@initech.test", "billingAddress": "9 Cubicle Way" }
```

`POST /api/clients` answers `201` with the created `Client`. An empty or
whitespace-only `name` is `400`; a name another client already has is `409`
`duplicate_name` carrying the `name`. `PATCH` takes the same fields, all
optional, with `email`, `billingAddress` and `notes` clearable by `null`; an
all-absent body is `400`.

`contacts` is a whole-list replacement — exactly `items` on
`PATCH /api/invoices/{number}`. Absent leaves the list alone; an empty array
clears it, which is why it is a plain optional and not a nullable one. Each
entry is `{ email, name?, title?, isBilling? }` and positions come from the
array order.

`email` and `contacts` in one body is a `400` naming both: `email` sets the
billing address alone, `contacts` replaces the collection, and applying both
would make the order they were applied in visible. The check is on which
fields *arrived*, not what they carried — `{"email": null, "contacts": […]}` is
still both, because `null` clears the billing address. The CLI refuses the same
pair through clap's `conflicts_with`.

Both writes are one transaction over the client row and its addresses: a
refused contact list leaves no client behind on `POST`, and no half-applied
rename on `PATCH`.

The data layer's own checks arrive as `400`s: a blank address, the same address
twice on one client (case-insensitively), and more than one `isBilling`. A
list naming no billing recipient is not refused — the first row becomes one, so
a client with contacts and no billing address is not representable.

Only `GET /api/clients/{id}` carries `contacts`. The list stays bare `Client`
rows and one query; the edit dialog fetches the detail on a deliberate click.

`DELETE /api/clients/:id` is a hard delete, and is refused while the client has
**any** invoice — void and paid included, because those invoices still name the
client on a page that has already gone out — or any document, `409`
`has_documents` with the `count`, because a filed document's published pages
still name the client:

```json
{
  "error": {
    "code": "conflict",
    "message": "Cannot delete: client has 2 invoices",
    "details": { "reason": "has_invoices", "count": 2 }
  }
}
```

`nigel client delete <id>` and the TUI client manager's `d` refuse the same
thing in the same words: all three call `delete_blocker` and print what it says.

`POST /api/clients/:id/archive` and `…/unarchive` answer the refreshed
`Client`. Archive is a state transition with a timestamp the server writes, so
it is a verb of its own rather than a `PATCH` field — the same reasoning as
`POST /api/invoices/:number/void`. Neither touches an invoice, a payment or a
figure; what changes is that the client leaves the default list and a **new
invoice for it is refused**:

```json
{
  "error": {
    "code": "conflict",
    "message": "client 'Globex' is archived — unarchive it before invoicing",
    "details": { "reason": "client_archived" }
  }
}
```

An unknown id is `404` `client_not_found` on both.

#### Creating and editing an invoice

```json
{
  "clientId": 1,
  "issueDate": "2026-04-01",
  "dueDate": "2026-05-01",
  "currency": "USD",
  "items": [{ "description": "Consulting: April", "quantity": 10, "unitAmount": 150 }],
  "notes": "Thanks",
  "terms": "Net 30"
}
```

`currency` defaults to `USD`. The response is the whole `InvoiceDetail` at
`201`, carrying the number the counter handed out — a refused create reserves
nothing, since `create_invoice` advances the counter in the same transaction it
inserts the row.

The line-item rules apply to `POST` and to `PATCH` alike, and are the data
layer's own, so `nigel invoice new` refuses exactly the same items: at least one
item, a finite `quantity` and `unitAmount` on each, a finite line total and sum,
and a total above zero. All of them are `400`.

A non-finite figure is rejected for `payment_amount`'s reason — it would poison
every later `SUM` over the column. JSON cannot spell `NaN`, but it does not have
to: an overflowing literal deserializes to infinity, `1e308 × 1e308` is infinity
from two finite factors, and two opposite-sign overflows sum to `NaN`, which
serde would then render as `"total": null` against a field a client has typed as
a number. The check therefore runs **after** the arithmetic, on each line total
and on the sum, not only on the figures that went into them.

Descriptions may contain anything, including a colon: the CLI's `desc:qty:unit`
restriction is an artifact of parsing one argv string.

`PATCH /api/invoices/:number` is **draft-only**, and `items` is a whole-list
replacement rather than a per-row edit — present means "these are the line items
now", positions are re-derived, and `subtotal`/`total` are recomputed. An edit
that moves the total or the currency **clears a stale Stripe payment link**, so
the next send creates one at the right amount.

The draft-only rule is read from the current row inside the write's own
transaction, never from anything the client sent, and it is more than a status
comparison — see the conflict table below.

#### Deleting a draft

`DELETE /api/invoices/:number` removes a draft entered by mistake, with its line
items, in one transaction. It is the opposite of `void` in every way that
matters: no gateway, no publisher, no network call, and no row left behind.

Only a draft that was never published and carries no payments can be deleted.
Everything else is a `409` with `details.reason` = `not_deletable` and one
sentence — published, paid and void all refuse the same way, because they are
one rule: somebody outside this machine has seen the invoice. The block carries
no `count`; it is about the invoice's own state rather than about things
pointing at it. It does carry `status` and `canVoid` — `ensure_voidable` called,
not re-derived — so a client can say something true about what to do next:
suggesting void to an invoice with payments is a dead end, because void refuses
it as well.

```json
{
  "error": {
    "code": "conflict",
    "message": "Cannot delete: invoice has been sent, paid or voided — only an unsent draft with no payments can be deleted",
    "details": { "reason": "not_deletable" }
  }
}
```

An invoice a recurring schedule generated refuses with its own reason,
`details.reason` = `from_schedule`, and a message naming the schedule. The run
row recording which period it billed references the invoice, so the delete could
not succeed anyway; asking here is what keeps that a `409` with a sentence
instead of a `500`. Void is the way to cancel one.

`canDelete` on the detail is that same guard called, so a screen can disable the
control without owning a copy of the rule. An unknown number is `404` with
`details.reason` = `invoice_not_found`.

**The invoice number is not reused.** `next_invoice_number` is untouched, so
deleting the newest draft leaves a gap in the sequence and
`GET /api/invoices/next-number` answers what it answered before. A gap is normal
and auditable; reissuing a number that may already have been exported or quoted
is not.

#### Duplicating an invoice

`POST /api/invoices/:number/duplicate` takes no body and answers `201` with the
whole new `InvoiceDetail`, the way `POST /api/invoices` does — the browser
navigates straight to the copy.

The new draft copies the client, currency, notes, terms and line items, and
carries a new number and a new token. Nothing about the source's history comes
across: `publishedAt`, `voidedAt`, `stripePaymentLinkId`,
`stripePaymentLinkUrl` and `publicUrl` are all `null`, and `status` is `draft`.

The issue date is the server's today. When the source carries a due date the
copy preserves the source's issue-to-due offset in days; a source without one
yields a copy without one.

Any state duplicates — draft, sent, paid, void. The refusals are the ones
`POST /api/invoices` already gives: `404 invoice_not_found` for a number that is
not there, and `409 client_archived` when the source's client has been archived.

#### Voiding and paying

`POST /api/invoices/:number/void` writes `voidedAt` and lets the status derive
from it; `void` is terminal, so the returned detail has every `can*` flag false.
Its body is optional and says what to email; an empty body is the same as `{}`:

| Field | Meaning |
| --- | --- |
| `email` | `false` emails nobody. `true` emails whoever it reaches, a guessed list included. Absent emails them too, but refuses a guessed list (`409 void_audience_guessed`) and voids nothing |
| `message` | Replaces "Hi" and the recipient's first name; `""` sends no greeting |
| `note` | A line added to the email, at most 1,000 characters |
| `expected` | The addresses the confirmation showed, `[]` when it showed nobody. When given, a different list now is `409 cancel_recipients_changed`, naming it, and nothing is voided |

A note or greeting that would be refused is a `400`, before the invoice is
voided. Any other field is a `400`. Before voiding, an invoice with a payment
link is checked with Stripe for payments: one found is recorded and the void is
`409 has_payments`. When Stripe cannot be asked, the void goes ahead,
`teardownWarnings` says so, and the email does not say that nothing is owed.

It also **tears down what the invoice published** — deactivating the Stripe
payment link and replacing the published page with a voided notice — which makes
it a blocking request like `send`, bounded by the same per-call timeouts. The
teardown is best-effort and cannot change the answer: the invoice is void
whatever Stripe and R2 say. What a failure adds is data. `VoidResult` is the
detail flattened, exactly as before, plus two fields that are **absent** when
there is nothing to report:

| Field | Meaning |
| --- | --- |
| `paymentLinkUrl` | A Stripe payment link that is *still live* — deactivation was refused, or no `stripe_secret_key` is configured. Deactivate it by hand |
| `teardownWarnings` | The sentences `nigel invoice void` prints, verbatim, naming everything still live |

A void that could not reach Stripe is therefore a `200`, not a `502`: the
cancellation happened, and a failed request would both misdescribe it and
withhold the URL somebody has to open. Which half runs depends on what is
configured — see the matrix in `docs/invoicing.md`.

After the teardown, a sent invoice emails whoever it was sent to (see
[who void emails](invoicing.md#who-void-emails)), and `VoidResult` always
carries `emails`, the report a withdrawal carries too:

```json
{
  "emailed": [{ "role": "to", "name": "Pat Example", "email": "pat@acme.test" }],
  "notEmailed": [
    { "role": "cc", "name": null, "email": "ops@acme.test", "reason": "mailgun 500", "unconfirmed": false }
  ],
  "skipped": false,
  "notes": []
}
```

`skipped` is `true` when the body asked for no email. `notEmailed` names each
person whose email failed, and everyone when no mailer is configured; the void
stands either way. `unconfirmed` is `true` for a send that failed in a way that
may still have delivered it, such as a timeout: Mailgun's log says whether it
went. `notes` holds anything else about how the emails were
written, such as a saved template that could not be used.

`GET /api/invoices/:number/void-recipients` names who a void would email,
before it is confirmed: `recipients` (each `role`, `name`, `email`), empty for
an invoice that was never sent or not sent from Nigel, with `nobody` the
sentence to show instead, such as "Nobody will be emailed: it was never
sent." `guessed` is `true` when Nigel has no record of the invoice's latest
send, so the list is the client's contacts today; `notice` then carries the
sentence to show beside it. `opening` is how the email opens unless `message`
replaces it. `cautions` lists what to know before confirming, such as Stripe
that cannot be checked for a payment. `noteCaution` is set when a saved template
has no `${note}`, to show once a note is typed.

```json
{ "date": "2026-03-14", "amount": 500.0, "method": "ach" }
```

`amount` omitted records the **whole outstanding balance**, exactly as omitting
`--amount` does. `method` defaults to `direct_deposit` and is validated against
the `invoice_payments` CHECK set — `stripe`, `ach`, `direct_deposit`, `other` —
before the insert, so an unknown one is a `400` naming the set rather than a
constraint violation surfacing as a `500`. A zero, negative or non-finite
`amount` is `400`.

Both answer the refreshed invoice, as every invoice write does: the status is
derived by `refresh_status` on almost all of them, so a response echoing only
the field that was sent would be showing the old one. `pay` answers an
`InvoiceDetail`; `void` answers that same detail flattened inside a
`VoidResult`, so it reads as one everywhere an `InvoiceDetail` is expected.

Dates on these routes follow the API's own rule, not the CLI's: zero-padded
`YYYY-MM-DD`, so `2026-4-1` is a `400` here where `nigel invoice pay` accepts it.

#### Sending an invoice

`POST /api/invoices/:number/send` requires a body, and the body must say so:

```json
{ "confirm": true }
```

An empty object or `"confirm": false` is `400` `confirmation_required`, and
nothing happens. (A request with no body at all, or one that is not JSON, is
also `400` — that one from the body extractor, before this route is reached.) The screen's confirm dialog is a
convention the next screen can forget; the flag makes the dialog the only way to
reach the endpoint and an accidental `curl` a no-op. `pay` and `sync` do not
require it: one writes a row a person typed, and the other is idempotent.

**The request blocks until the send is done.** It creates the Stripe payment
link, renders the HTML and PDF, uploads both to R2, emails the client and marks
the invoice published, then answers. There is no job id and no polling endpoint:
the invoice row is already the job record — `publishedAt` and
`stripePaymentLinkUrl` are the durable state a job store would duplicate — and
two sources of truth for "did this go out" is how they drift.

A send makes **five** outbound calls: two to Stripe (the price, then the payment
link), two to R2 (the HTML, then the PDF), and one to Mailgun. Each is bounded
at 10s to connect and 30s in total, so a send that hangs everywhere it can is a
request of about **150 seconds** plus rendering — long, but bounded, where
before it was an open socket. There is no deadline over the orchestration as a
whole: the per-call timeouts and the step trace are the design, and a run cut
off part-way would leave a client unable to tell which steps had happened.

A completed send answers with the refreshed invoice and what each step did:

```json
{
  "invoice": { "number": 1252, "status": "sent", "...": "the whole InvoiceDetail" },
  "publicUrl": "https://billing.example.com/i/2f9c…/index.html",
  "paymentLinkUrl": "https://buy.stripe.com/…",
  "steps": [
    { "step": "load", "outcome": "ok" },
    { "step": "precheck", "outcome": "ok" },
    { "step": "payment_link", "outcome": "reused" },
    { "step": "render", "outcome": "ok" },
    { "step": "publish", "outcome": "ok" },
    { "step": "email", "outcome": "ok" },
    { "step": "record", "outcome": "ok" }
  ]
}
```

`payment_link` is `reused` on a resend: the link the client was already given is
priced in the amount they were quoted, so a second one is never created.

`configWarnings` carries configuration the send went ahead with but the operator
should look at — a From address off the Mailgun domain. `warnings` is the
separate field for what the send went ahead *despite*: today, a letterhead logo
that could not be published beside the page, which leaves that page carrying the
image inline rather than fetching it. Nothing is misconfigured in that case — an
upload did not work — and the invoice went out either way, so it is a 200 with a
sentence, never a failure. Both are always present, empty arrays and all.

A failure says where it stopped, and answers with the status that step's failure
calls for:

| Step | What it does | A failure is |
|---|---|---|
| `config` | Resolve the invoicing settings and build the three clients | `409 send_not_configured`, `details.missing` naming the unset keys; `409 invalid_public_base_url` when the key is set to something that cannot produce a working link — not an absolute http(s) address, or carrying a control character. Both name keys only — no response carries a configured value, so the 409 states the defect and the fix and never quotes the address |
| `load` | The invoice, its client and its line items | `404 invoice_not_found` / `client_not_found` |
| `precheck` | Not void; the client has an address; there is something to charge | `409 void` / `client_missing_email` / `invoice_not_payable` |
| `payment_link` | Create the Stripe link, unless one exists | `502 upstream_failed`, `service: "stripe"` |
| `render` | The HTML and the PDF | `501 feature_disabled` on a build without `pdf`, otherwise `500` |
| `publish` | Upload both to R2 | `502 upstream_failed`, `service: "r2"` |
| `email` | Send the mail with the PDF attached | `502 upstream_failed`, `service: "mailgun"` |
| `record` | Mark it published and re-derive the status | `500`, with `emailSent: true` |

```json
{ "error": {
  "code": "upstream_failed",
  "message": "r2 403: SignatureDoesNotMatch",
  "details": {
    "reason": "send_failed",
    "step": "publish",
    "service": "r2",
    "completed": ["load", "precheck", "payment_link", "render"],
    "emailSent": false,
    "invoiceStatus": "draft"
  } } }
```

The `message` is the upstream's own: `r2 403: SignatureDoesNotMatch` is the only
information anyone has about why R2 refused, and a sentence we invented instead
would be a worse bug report. `details` never carries a setting's value — only
key names, in `missing`.

`emailSent` is the field the wording turns on. Every failure before the email is
safe to retry; a failure at `record` after it is not, because the client already
has the invoice. **The server never retries by itself**, and a screen must not
either: a retry is a fresh confirmation.

A database failure inside a send is `500`, whichever step it lands on — a `502`
would send the operator to Cloudflare's status page for a problem on their own
disk.

The HTML preview route is also the send dialog's source: the browser fetches
it as text and frames it as `srcdoc`, rather than pointing an iframe at it,
because an iframe cannot report a failure — a broken custom template has to
arrive as the server's sentence rather than as this envelope rendered in a box.
That is why the route's error body has to stay legible.

#### The email greeting

Both send routes take an optional `greeting`, the opening paragraph of the
email — the first paragraph of an invoice email, and in place of the
`Hello {name},` line in each document email. It goes in the email body only, never on
the published page or in the PDF.

| `greeting` in the body | What the email carries |
|---|---|
| absent (or `null`) | the saved default — `invoiceEmailGreeting` or `documentEmailGreeting` in [the letterhead](#the-letterhead) |
| `""`, or only whitespace | no greeting |
| any other string | exactly that text, trimmed |

A greeting is plain text of at most 2,000 characters after trimming, and may
name the placeholders listed in [docs/invoicing.md](invoicing.md#the-email-greeting)
as `${name}`; each email fills them for its own recipient. A longer greeting is
`422 greeting_invalid` with `details.maxChars`, and one naming a placeholder its
kind does not offer is the same code with `details.placeholder` naming it, both
before any network call.
On a send that refusal carries `details.step` too — `precheck` for an invoice,
`load` for a document. The greeting that went out is recorded, as the template
with its placeholders as written, as the invoice's `emailGreeting` and the
version's `emailGreeting`.

#### Email preview

`POST /api/invoices/:number/email-preview` and `POST
/api/documents/:id/email-preview` answer the emails the matching send would
deliver, built by the subject and body functions the send itself uses, so a
preview cannot drift from what is sent. **They publish, charge and email
nothing**: no Stripe link is created, nothing is uploaded or frozen, no mail is
sent, and no invoicing or documents configuration is required.

The invoice body is `{ "greeting"?: string }`. The document body is
`{ "greeting"?: string, "signer"?: { "name", "email" }, "collaborators"?: [{ "name", "email" }], "cc"?: [{ "name", "email" }] }`
— the send's recipient shape, with the client's billing contact as the signer
when none is named. On both, an unknown field is `400`, and so it is on both
send routes: `POST /api/invoices/:number/send` takes `confirm` and `greeting`
and nothing else. `greeting` follows the send's rule above.

```json
{
  "emails": [
    { "role": "client",
      "to": "Acme Co <ap@acme.test>",
      "cc": ["ops@acme.test"],
      "subject": "Invoice #1252 from Initech",
      "body": "Thanks for a great month.\n\nInvoice #1252 from Initech\n\n…\n\nPay now: [link created when sent]\n\n…",
      "attachments": ["invoice.pdf"] }
  ],
  "linkPlaceholders": ["[link created when sent]"]
}
```

An invoice preview has one email, role `client`, copied (`cc`) to the client's
other contacts. A document preview has one email per recipient, the signer first
then each collaborator, then each CC, with roles `signer`, `collaborator` and
`cc` and an empty `cc` field; its attachment is the version's PDF name. A link that only exists once the
send has run — the invoice's published page, each recipient's personal page —
is the literal text `[link created when sent]` in the body. `linkPlaceholders`
lists every such string the bodies use, so a screen can mark them. The bodies
carry the greeting with its `${name}` placeholders already filled, exactly as
the send would.

A preview of something the send would refuse is refused with the send's error,
without `details.step`: a void invoice is `409 void`, an invoice whose client
has no address `409 client_missing_email` with `clientId` and `clientName`, an
invoice with nothing to charge `409 invoice_not_payable`; a document that is not
a draft, belongs to an archived client or has a missing PDF gets its send's
`409`, and an unusable recipient set its send's `409` or `400`. An unknown
invoice or document is `404`.

#### The reminders switch

`PUT /api/invoices/:number/reminders` with `{ "enabled": false }` takes one
invoice out of the payment-reminder cadence, and `true` puts it back. It
answers the whole refreshed `InvoiceDetail`, whose `reminders` block carries the
new state. The body names the state to settle on rather than toggling, so a
request sent twice lands where it was aimed. It is accepted for an invoice in
any status: the switch is a fact about the record, and `reminders.stopped` says
whether anything else is holding reminders back. Nothing is sent by this route
and no reminder already recorded is removed. Turning an invoice's reminders
on clears its `finished` mark — or, before the books adopt, keeps adoption
from marking it — and steps that fell before that day are passed over: it
gets the next step on its day.

A missing or non-boolean `enabled` is `400`; an unknown number is `404` with
`details.reason` = `invoice_not_found`.

#### Recording a payment

`POST /api/invoices/:number/pay` answers the refreshed invoice flattened, exactly
as it always did, plus `republishWarnings` when there are any:

```json
{ "number": 1250, "status": "partial", "paid": 2000.0, "balance": 1200.0,
  "republishWarnings": [
    "Warning: could not republish invoice #1250's page (r2 403: …). It still shows the old balance."
  ] }
```

**This route may make network calls.** A payment against a *published* invoice
re-renders the page and the PDF and puts them back, so a client following their
bookmark does not see a balance they have already settled. That is two uploads,
each bounded by the same 30s timeout every invoicing call carries, so a payment
on a bad day is about a minute rather than instant, and it holds the database
for that long. A payment against an unpublished invoice reaches nothing.

The republish is **best-effort**, the shape `void`'s teardown established: the
payment commits first, nothing afterwards can undo it, and a failure is a `200`
carrying a correct invoice plus a sentence naming what a person still has to do.
No unpublished invoice and no successful republish carries the field at all.

The payment queues an [operator notice](invoicing.md#operator-notices), which
the route then sends, along with up to two others still queued; anything beyond
that waits for the next command or timer run, so a mail outage cannot hold the
request through one timeout per notice. A notice that could not be sent stays
queued for the next run and comes back as a sentence in `noticeWarnings`,
absent when there is none. The same field rides on `POST /api/invoices/sync` and
`POST /api/documents/sync`; `POST /api/documents/:id/accept` puts the sentence in
its `warnings`.

#### Syncing payments

`POST /api/invoices/sync` takes no body. It pulls paid Stripe checkout sessions
for every open invoice that carries a payment link and records the ones it has
not seen, keyed by session id, so running it twice records nothing twice. It is
the same reconciliation the CLI runs at launch.

```json
{ "recorded": 1, "invoicesChecked": 3, "recordedInvoices": [1250], "failures": [
  { "number": 1249, "message": "stripe 404: no such payment link plink_…" }
] }
```

`recordedInvoices` names the invoices a payment actually landed against, in the
order the run found them. It is what the server republishes, and it is the only
way a client can say *which* invoices a sync moved rather than how many. Each of
those published pages is re-rendered and put back; anything that could not be
comes back in `republishWarnings`, a list of sentences, absent when there are
none.

Per-invoice failures are **data, not an error**: a deleted payment link 404s
forever, and one of those must not hide the payments the run did record. Only a
run where every invoice failed answers with an error — `502 upstream_failed`,
`service: "stripe"`. With no `stripe_secret_key` set it is `409`
`send_not_configured` naming that one key.

The whole run is bounded at **60 seconds**, checked before each invoice — one
invoice is bounded by the same 30s call timeout a send uses, so without a
deadline N open invoices would be N × 30s of a request holding the database
against an encrypt, a decrypt or a data-directory switch. Invoices the budget
did not reach come back in `failures` saying so, never silently dropped, so the
count still accounts for every invoice in `invoicesChecked` and calling it again
picks up where it stopped.

### Documents

Every route here is guarded by the status table the `can*` flags report (see
[Documents](#documents) under Reading data), checked in the data layer, so a
`curl` meets the same refusal the screen's disabled button predicts. A refused
action is `409` with the reason in [Conflict reasons](#conflict-reasons) and
changes nothing. An unknown document id is `404` `document_not_found`.

#### Filing, replacing and revising

`POST /api/documents`, `POST /api/documents/{id}/replace` and
`POST /api/documents/{id}/revise` take `multipart/form-data`. Filing needs the
text fields `clientId`, `kind` and `title` and a file field named `file`;
replacing and revising need the file alone. The file
goes through the same uploads spool a statement does — its name is reduced to
safe characters, it is parked owner-only on disk, read back, handed to the data
layer and removed whatever the outcome — with these differences:

- **PDF only.** The name must end in `.pdf` **and** the bytes must open with the
  `%PDF-` header. A file that only claims to be a PDF by its name is `400`.
- The limit is **25 MB**, `413` over it.
- There is no `uploadId`: a filing is one call, so nothing carries over.

Filing answers `201` with the `DocumentDetail` of a new draft with one version.
The PDF is stored under the data directory and its SHA-256 recorded as the
version's `checksum`. The same PDF filed twice for one client is `409`
`duplicate_document`, naming the document that has it, unless that document is
withdrawn or declined; an archived client is
`409` `client_archived`, and a `kind` that is not an active kind is `409`
`kind_inactive`. A `title` is 1 to 200 characters.

Replacing swaps the PDF of a `draft`'s latest version — a newly filed document
or an unsent revision — and answers its `DocumentDetail`. The version keeps its
number; its `checksum` becomes the new file's, and the client, kind and title
are untouched. It makes the same checks as filing: an archived client is `409`
`client_archived`, and a PDF already filed for the client on another live
document is `409` `duplicate_document`. It is refused with `409`
`unchanged_pdf` when the PDF is identical to the current file or an earlier
version, `409` `version_sent` naming the sent version and pointing to revise
when the latest version has been sent, `409` `send_in_progress` while a send
of the version is under way, and `409` `document_changed` when another replace
landed first. A refused replace leaves the old file and its checksum as they
were. The old file is not kept: an unsent version has no responses, signing
record or executed copy. A send that failed part-way may have published the old
PDF and pages and emailed some of its recipients; the next send publishes over
the PDF and the pages it sends.

A send that stopped part-way can leave recipients recorded on the version, and
every replace is then `send_in_progress` until the draft is sent.

Revising adds the next version as a draft, refused with `409`
`unchanged_revision` when the PDF is identical to an earlier version of the same
document. It answers a `DocumentActionResult`:

```json
{ "id": 3, "status": "draft", "…": "the whole DocumentDetail",
  "warnings": [] }
```

`DocumentActionResult` is the refreshed `DocumentDetail` flattened, plus
`warnings`, always present. When the document had a sent version, its published
pages are closed and rewritten to say a revision is coming. That follow-up is
**best-effort**: the new version stands whatever it does, and what could not be
published or closed comes back as a sentence in `warnings`. An installation with
no R2 configuration reaches nothing and answers an empty list or a warning that
the manifest is still open.

`PATCH /api/documents/{id}` retitles or rekinds a **draft**; an unrecognized
field is `400`. Here and on filing, a `kind` that names no kind at all is `404`
with reason `kind_not_found`.

#### Sending a document

`POST /api/documents/{id}/send` requires a body, and the body must say so:

```json
{
  "confirm": true,
  "signer": { "name": "Pat Example", "email": "pat@acme.test" },
  "collaborators": [ { "name": "Sam Example", "email": "sam@acme.test" } ],
  "cc": [ { "name": "Alex Example", "email": "alex@acme.test" } ]
}
```

`cc` names the people copied on the signing (see "CCs" in `docs/invoicing.md`).
Absent, the send copies the CCs of the document's last sent version, which is
what carries them over a revise; `[]` copies nobody. A CC follows the
collaborator's naming rule, and an address may appear once across the signer,
collaborators and CCs. More than 10 CCs is refused `400` before anything is
published. An absent `cc` leaves out a carried-over CC who is now the signer or a
collaborator, with a note in `warnings`, and a CC who could not be emailed is a
warning with their link: the send stands. Each CC gets a link in `links` with role `cc`, and the
detail lists them per version as `ccs`, each with its `pageUrl`; a CC is never in
`recipients`, which holds only the people who can respond.

`checksum` names the PDF the sender looked at, as the detail reports it. When
the draft now holds another PDF — it was replaced after the send dialog opened —
the send is `409` `pdf_changed` at `load` and nothing is published or mailed.
A replace that lands while the send runs, after it read the PDF, stops it the
same way at `freeze`, before anything goes out.

Without `"confirm": true` the answer is `400` `confirmation_required` and
nothing is read or written, the invoice send's rule for the same reason. With no
`signer`, the client's billing contact signs, and the request is refused `409`
`client_missing_email` when there is none, or `409` `signer_name_required` when
the contact has no name to type when accepting. **A document goes to exactly one
signer**; `409` `signer_count` is the data layer's refusal of any other count.
Every recipient needs a name and an address with a local part and a dotted
domain; a collaborator with no name is named by their address. A named signer
with an empty name is `409` `signer_name_required`, a malformed address or the
same address named twice is `400`, and either is refused at `freeze`, before
anything is published or mailed. Unknown body fields are `400`.

**The request blocks until the send is done**, for the reason an invoice send
does: the rows are the job record. It renders a page per recipient, records the
recipients, uploads the PDF and the pages, writes the response manifest to the
private bucket, emails each recipient their own link with the PDF attached, and
marks the version sent. Each outbound call is bounded at 10s to connect and 30s
in total, there is no deadline over the whole, and the server never retries.

A completed send answers:

```json
{
  "document": { "id": 3, "status": "sent", "…": "the whole DocumentDetail" },
  "steps": [
    { "step": "load", "outcome": "ok" },
    { "step": "render", "outcome": "ok" },
    { "step": "freeze", "outcome": "ok" },
    { "step": "publish", "outcome": "ok" },
    { "step": "manifest", "outcome": "ok" },
    { "step": "email", "outcome": "ok" },
    { "step": "record", "outcome": "ok" },
    { "step": "cc", "outcome": "ok" }
  ],
  "links": [
    { "role": "signer", "name": "Pat Example", "email": "pat@acme.test",
      "url": "https://docs.example.com/d/6b0e…/4ac2…/index.html" }
  ],
  "configWarnings": [],
  "warnings": []
}
```

`links` is each recipient's page **as it was emailed**. `configWarnings` carries
configuration the send went ahead with, such as a From address off the Mailgun
domain or a `documents_base_url` that does not end in `/d`. Both arrays are always present. A send that committed is never an
error: if reloading the document afterwards fails, `document` is `null` and
`warnings` says to refresh, so the links are not lost and nothing invites a
second send.

A failure says where it stopped. `config` is the caller's step, before anything
is built; `cc`, emailing the people copied, follows `record` and never fails
the send, since a CC who cannot be emailed is a warning. The other seven are the
steps above, in order. The step decides the
code, and a refusal the data layer already names keeps its own `409` reason and
gains the step:

| Step | A failure is |
|---|---|
| `config` | `409 send_not_configured`, `details.missing` naming the unset keys; `409 invalid_public_base_url` when the documents base is set to something that cannot produce a working link; `409 send_misconfigured` for a set but unusable value. Key names only — no response carries a configured value |
| `load` | `404 document_not_found`; `409` `document_wrong_state` / `document_terminal` / `client_archived` / `file_changed` / `client_missing_email` / `signer_name_required` |
| `render` | `500` |
| `freeze` | `409 signer_count` / `signer_name_required`; `400` for a malformed or repeated address; otherwise `500` |
| `publish` | `502 upstream_failed`, `service: "r2"` |
| `manifest` | `502 upstream_failed`, `service: "r2"` |
| `email` | `502 upstream_failed`, `service: "mailgun"` |
| `record` | `500` |

```json
{ "error": {
  "code": "upstream_failed",
  "message": "r2 403: SignatureDoesNotMatch",
  "details": {
    "reason": "send_failed",
    "step": "publish",
    "service": "r2",
    "completed": ["load", "render", "freeze"],
    "emailed": [],
    "documentStatus": "draft",
    "cleanupWarnings": []
  } } }
```

`message` is the upstream's own. `completed` lists the steps that finished,
`emailed` the addresses that already received their link, and `documentStatus`
the status the document is in now. A database failure is `500` on whichever step
it lands, and never `502`.

**A failed send rolls back to where it started.** Before the version is marked
sent, a failure removes the recipients it recorded and closes the manifest it
opened, so the version is unsent with no recipients and the document is a
draft that can be sent again. Links an email step had already delivered to
earlier recipients stay delivered — which is what `emailed` is for — but Nigel
refuses any response to them. What the rollback itself could not undo comes back
in `cleanupWarnings`, in sentences, always present.

#### Recording a response

`accept`, `request-changes`, `decline`, `countersign` and `withdraw` each answer
a `DocumentActionResult`. The first four record something that happened outside
the published page:

| Route | Body | Records |
|---|---|---|
| `accept` | `name`, `date?` | The client's acceptance of the latest sent version, a manual signature |
| `request-changes` | `name`, `note`, `date?` | A change request, `note` 1 to 4000 characters |
| `decline` | `note?`, `date?` | The client declining; the document is `declined` and terminal |
| `countersign` | `name`, `date?` | The company's countersignature on an accepted document; it becomes `executed`, and the signing record and the signed-copy email follow |
| `withdraw` | `email?`, `message?`, `note?`, `expected?`, `skipResponseCheck?` | The document withdrawn; every published page becomes a withdrawn notice, and everyone on the latest sent version is emailed |

`date` is `YYYY-MM-DD` or an RFC 3339 instant and defaults to today; one that
does not parse is `400`, checked before anything is recorded.

`withdraw` takes the same `email`, `message`, `note` and `expected` as void, and
answers the same `emails` report beside the document. It emails the signer and
each collaborator of the latest sent version, and each CC with their own link; a
document that was never sent emails nobody. The online responses of any
document with a sent version are synced first. One found accepted is refused as
`409 document_accepted`. When the responses cannot be checked, or one arrived
that could not be recorded, the withdrawal is `409 document_responses_unchecked`
unless `skipResponseCheck` is `true`, and then the email says the document will
be voided if they've already signed. A response the check recorded without stopping the
withdrawal, such as a change request, is listed in `warnings`. `GET
/api/documents/:id/withdraw-recipients` answers `recipients`, in that order,
with `nobody`, `opening` and `noteCaution` as for void, for the confirmation to
name. A manual response
is bound to the SHA-256 checksum of the latest sent version, as an online one
is.

An acceptance or countersignature, online or manual, is **a simple electronic
signature with an audit trail**: a typed name, a time and, online, consent, an
IP address and a user agent, bound to the checksum of the exact PDF — see
[Documents](invoicing.md#documents).

**These commit first and republish best-effort.** The response or withdrawal is
recorded, and only then are the published pages corrected — an accepted page, a
changes-requested page, a withdrawn notice — and the manifest closed where the
document can no longer take responses. Nothing afterwards can undo the record: a
failure is a `200` carrying a correct document plus a sentence in `warnings`
naming what a person still has to do. If reloading the document after the
commit fails, the `200` carries only `warnings`, one of which says to refresh. These routes **may make network calls**
and hold the database while they do, each bounded by the 30s call timeout.

`countersign` does more after the commit, in order: it generates the signing
record and the executed copy and publishes them beside the version's PDF,
republishes the pages with links to them, then emails every recipient of the
executed version the executed copy, or the signed PDF and the record as two
files when no executed copy could be made — see
[Documents](invoicing.md#documents). A record that could
not be published, R2 or Mailgun unset, partly set or refused, a message Mailgun
refused or one over its 25 MB limit is a sentence in `warnings`, one per
situation, ending with what to do; the document stays `executed`.

`POST /api/documents/{id}/signing-record` takes `{}` and regenerates an
executed document's signing record and executed copy: it rewrites the full
record and the full executed copy in the data directory, publishes the redacted
ones, and republishes the pages linking them. It emails nobody. It answers the
document, `warnings` and `published`, which is `true` only when the record and,
when one was made, the executed copy reached the public bucket; an R2 that is
unset or a failed upload of either is a `200` with `published: false` and the
reason in `warnings`. A document that is not
executed is `409` `document_not_executed`, a missing one `404`, and a build
without the `pdf` feature `501 feature_disabled`. It may make network calls, as
the routes above do.

#### Syncing responses

`POST /api/documents/sync` takes no body. It fetches the responses signers left
through the response form, from the private bucket, for every `sent` or
`changes_requested` document, oldest change first, and records each one once. A recipient
who has already answered is skipped.

```json
{ "documentsChecked": 2, "recorded": 1,
  "lines": [
    { "documentId": 3, "title": "Website rebuild",
      "recorded": ["Pat Example accepted version 2"], "refused": [],
      "warnings": [], "status": "accepted" }
  ],
  "failures": [
    { "documentId": 4, "message": "r2 403: …" }
  ] }
```

A response that does not answer exactly the latest sent version and its
checksum for exactly that recipient, that carries an unfit name or note, or
whose stored object is not a readable response at all, is **refused, not
recorded**, and says why in the line's `refused`; the document's other
recipients are still checked. An online response is recorded only while the document
is `sent`, so an acceptance pulled in the same run as a change request that was
received before it is refused. A document
whose status changed has its pages republished, with what could not be reaching
the line's `warnings`.

Per-document failures are data, not an error. Only a run where every document
it reached failed answers with an error: `500` when any of those failures was
local (a database error, say), otherwise `502 upstream_failed`,
`service: "r2"`. With any of the four keys unset it is `409`
`sync_not_configured`, `details.missing` naming them, `details.step` `config`.

The run is bounded at **60 seconds**, checked before each document. Documents
the budget did not reach come back in `failures` saying so, never dropped, so
`documentsChecked` plus those failures accounts for every open document and
calling it again picks up where it stopped.

## Running an import

Importing over HTTP takes three calls, because a browser has no file path to
hand over and no chance to look at a statement before committing it:

| Step | Route | What it does |
|---|---|---|
| 1 | `POST /api/imports/upload` | Parks the file on the server and names it |
| 2 | `POST /api/imports/preview` | Parses it and reports what would happen |
| 3 | `POST /api/imports/confirm` | Snapshots, imports, and categorizes |

Preview and confirm take the same request body, so the second is the first with
the decision made. Nothing carries over between calls except the `uploadId`.

### `POST /api/imports/upload`

A `multipart/form-data` body with one file field, conventionally named `file`
— the first field carrying a filename is the one that is read.

```json
{ "uploadId": "9f3c…", "filename": "april-2025.csv", "size": 8214 }
```

- The limit is **25 MB**; over it is `413 payload_too_large`.
- The file must be a `.csv`, `.xlsx`, or `.xls`; anything else is `400`. The
  extension is kept, because two importers dispatch on it.
- The stored filename is the one you sent, reduced to safe characters. It is
  what the `imports` record and the import history will show.
- Uploads are private to the account running the server (mode `600` in a `700`
  directory) and expire after **an hour**. A confirmed import deletes its
  upload immediately; a failed one keeps it, so the same `uploadId` can be
  retried.

### `POST /api/imports/preview`

```json
{
  "uploadId": "9f3c…",
  "account": "BofA Checking",
  "format": "bofa_checking",
  "mapping": null
}
```

`format` and `mapping` are both optional and **mutually exclusive** — sending
both is `400` rather than a guess about which one you meant:

- Neither: the format is detected from the account's type and the file itself,
  exactly as `nigel import` does with no `--format`.
- `format`: a built-in key from `GET /api/imports/formats`, or the name of a
  saved profile from `GET /api/csv-profiles`. An unknown name is `400`. A
  built-in key this binary was compiled without — `gusto_payroll` in a no-Gusto
  build — is `501 feature_disabled`.
- `mapping`: column positions for a CSV nothing built in can read, the same
  four values a saved profile holds.

```json
{
  "format": "bofa_checking",
  "duplicateFile": false,
  "imported": 42,
  "skipped": 3,
  "malformed": 1,
  "importId": null,
  "sample": [{ "date": "2025-04-01", "description": "ACME CORP", "amount": 3000.0 }]
}
```

`format` is what actually resolved: a built-in key, a profile name, or
`"generic"` for an inline `mapping`. `imported` and `skipped` are what *would*
happen — preview writes nothing at all, and `sample` is the first five rows.

### `POST /api/imports/confirm`

The preview body plus an optional `saveProfile`, which remembers the `mapping`
under that name for next time. It requires a `mapping` to save and refuses the
name of a built-in importer; both are `400`. The profile is written only after
the import succeeds. Because that write lands after the transaction commits, a
profile save that fails on an import that succeeded answers an error for an
import that is already in the books — retrying the same `uploadId` then reports
`duplicateFile: true`. Rare by construction: the name and the mapping are
validated up front, so only a raw SQL failure gets this far.

The sequence is the one the terminal UI has always used: a pre-import snapshot
into `<data-dir>/snapshots/`, then the import and auto-categorization together
in one transaction. A failure anywhere in that transaction rolls the database
back to its pre-import state — no `imports` row, no transactions, and the
file's checksum unspent — so the same `uploadId` can be sent again once the
cause is fixed.

```json
{
  "format": "bofa_checking",
  "duplicateFile": false,
  "imported": 42,
  "skipped": 3,
  "malformed": 1,
  "importId": 7,
  "sample": [],
  "categorized": 38,
  "stillFlagged": 6,
  "snapshot": "/home/you/Documents/nigel/snapshots/pre-import-20250401-120000.db"
}
```

On a shared server, a caller below admin gets `snapshot` relative to the data
folder (`snapshots/pre-import-….db`).

`importId` addresses the new batch — it is what `DELETE /api/imports/:id` undoes
and what the review screen filters by. `stillFlagged` counts the whole ledger,
not just this import.

### What is data and what is an error

Two outcomes look like failures and are not:

- **A file that was already imported** is `200` with `duplicateFile: true`, zero
  counts, and a null `format` and `importId` — the checksum is checked before
  anything else, so nothing was parsed or written. This is what the CLI prints
  as "This file has already been imported".
- **Rows that could not be parsed** are counted in `malformed` and recorded in
  `import_rejects`, readable at `GET /api/imports/{id}/rejects`. A statement
  with a bad row still imports its good ones.

Genuine failures:

| Case | Status |
|---|---|
| `uploadId` unknown or expired | `404`, `details.reason` = `upload_not_found` |
| Account does not exist | `404` |
| Format name unknown | `400` |
| Format needs a cargo feature this build lacks | `501` |
| No importer can read this file for that account type | `400` |
| The file will not parse at all | `400`, carrying the parser's message |
| A file that parses to no rows at all | `400`, `details.reason` = `empty_import`, with `format`, `malformed` and the first reasons |
| Upload over 25 MB | `413` |

### Conflict reasons

A `409` always carries `details.reason`, so a client can explain the block in
its own words instead of parsing ours:

| Reason | Also carries | Raised by |
|---|---|---|
| `has_transactions` | `count` | Deleting an account or category still in use |
| `has_active_rules` | `count` | Deleting a category an active rule assigns |
| `duplicate_name` | `name` | Creating or renaming to a name already taken |
| `already_inactive` | — | Editing or deleting an already soft-deleted rule |
| `no_transactions` | `account`, `month` | Reconciling a month with nothing in it |
| `already_encrypted` | — | Setting a password on an encrypted database |
| `not_encrypted` | — | Changing or removing the password on a plaintext one |
| `has_invoices` | `count` | Deleting a client that has invoices, any status |
| `has_documents` | `count` | Deleting a client that has documents, any status |
| `void` | — | Editing or paying a void invoice |
| `not_draft` | `status` | Editing an invoice that has been sent |
| `has_payments` | `total`, `paid`, and `warnings` when a void found the payment in Stripe and could not fully correct the client's page | Editing or voiding an invoice with payments |
| `already_void` | — | Voiding an invoice that is already void, including one voided by another request at the same moment |
| `void_audience_guessed` | — | Voiding, without `email` set, an invoice whose recipients Nigel could only guess |
| `cancel_recipients_changed` | — | A void or withdrawal whose recipients differ from the `expected` list the confirmation showed |
| `document_responses_unchecked` | `unrecorded`: the responses that arrived but could not be recorded, empty when none could be fetched | Withdrawing a sent document whose online responses could not be checked, or include one that could not be recorded, without `skipResponseCheck` |
| `payment_processing` | — | Voiding an invoice with a Stripe payment still processing, such as a bank transfer |
| `no_balance` | `total`, `paid` | Paying an invoice with nothing outstanding |
| `client_missing_email` | `step` | Sending an invoice or a document to a client with no address; for an invoice also `clientId`, `clientName` |
| `invoice_not_payable` | `step` | Sending an invoice with nothing to charge |
| `send_not_configured` | `missing`, `step` | Sending or syncing with settings unset |
| `sync_not_configured` | `missing`, `step` | Syncing document responses with an R2 key unset |
| `document_wrong_state` | `step` (on send) | A document action the status table does not allow from the current status |
| `document_terminal` | `step` (on send) | Any action on a `withdrawn`, `executed` or `declined` document |
| `document_accepted` | `step` (on send) | Any action but countersigning on an `accepted` document |
| `client_archived` | `step` (on send) | Filing, replacing, revising or sending a document for an archived client |
| `duplicate_document` | — | Filing, or replacing a draft's PDF with, a PDF already filed for that client on a document that is not withdrawn or declined |
| `file_changed` | `step` (on send) | A stored PDF whose bytes no longer match its recorded checksum |
| `document_not_executed` | — | Asking for, or republishing, the signing record of a document that is not executed |
| `kind_inactive` | — | Filing or changing a draft to a kind that is no longer in use |
| `already_active` | — | Reactivating a document kind that is already active |
| `unchanged_revision` | — | Revising with a PDF identical to an earlier version |
| `unchanged_pdf` | — | Replacing a draft's PDF with the file it already has or one identical to an earlier version |
| `send_in_progress` | — | Replacing a draft's PDF while a send of that version holds recipients: one under way, or one that stopped part-way |
| `recipients_changed` | `step` | Recording a send whose recipients another send of the same draft has since replaced |
| `document_changed` | — | Replacing a draft's PDF when another replace landed first |
| `pdf_changed` | `step` | Sending a draft whose PDF was replaced after the send loaded it, or whose PDF is not the `checksum` the send named |
| `signer_count` | `step` | Sending to anything but exactly one signer |
| `signer_name_required` | `step` | Sending to a signer with no name to type when accepting |
| `version_sent` | `step` (on send) | Freezing recipients on, or unfreezing, a version that is already sent or superseded; replacing the PDF of a document whose latest version is sent |
| `invalid_public_base_url` | `step` | Sending an invoice or a document when the public or documents base URL cannot produce a working link |
| `not_deletable` | — | Deleting an invoice that has been sent, paid or voided |
| `from_schedule` | — | Deleting an invoice a recurring schedule generated |

The invoice-state reasons are the data layer's own, raised by
`ensure_editable`, `ensure_voidable`, `ensure_not_void` and `payment_amount`, so
the CLI, the TUI and the API refuse the same things in the same words. **A
client must not re-derive them from `status`:** an edit is blocked by recorded
payments as well as by status, which is why a draft that has been part-paid
answers `has_payments` rather than anything about being a draft. The route adds
the figures beside them; the code and the sentence are the data layer's.

```json
{
  "error": {
    "code": "conflict",
    "message": "Cannot delete: account has 5 transactions",
    "details": { "reason": "has_transactions", "count": 5 }
  }
}
```

## Exporting reports

Every report downloads as a PDF or as plain text. These are the only endpoints
that answer with something other than JSON — on success. Errors keep the usual
envelope, so a client that decodes the body on a non-`200` is never surprised.

| Route | Report | Parameters |
|---|---|---|
| `/api/exports/pnl` | `pnl` | `format`, `year`, `month`, `from`+`to` |
| `/api/exports/expenses` | `expenses` | `format`, `year`, `month` |
| `/api/exports/tax` | `tax` | `format`, `year` |
| `/api/exports/cashflow` | `cashflow` | `format`, `year`, `month` |
| `/api/exports/balance` | `balance` | `format` |
| `/api/exports/flagged` | `flagged` | `format` |
| `/api/exports/register` | `register` | `format`, `year`, `month`, `from`+`to`, `account` |
| `/api/exports/k1` | `k1` | `format`, `year` |

The date and account parameters are the ones the matching `/api/reports` route
takes, validated by the same code and rejected with the same message — an
export of a report is the report, in a different wrapper.

`format` is the one parameter of their own, and it is **required**: either `pdf`
or `text`, lowercase. Omitting it is `400`, as is any other value. There is no
default, because guessing one would either hand a text file to something that
asked for a PDF or answer `501` to a caller who never mentioned PDFs.

### Response

```
200 OK
Content-Type: application/pdf                     (format=pdf)
Content-Type: text/plain; charset=utf-8           (format=text)
Content-Disposition: attachment; filename="pnl-2026-08-07.pdf"
```

The filename is the report's slug and today's date — the same name
`nigel report pnl --mode export` writes into `<data_dir>/exports/`, so a file
saved from the browser and one written by the CLI are named alike. The K-1
worksheet is `k1` in the URL and `k1-prep` in the filename, matching the CLI
there too. Nothing from the database appears in the header.

The text body is byte-for-byte what the CLI's `--format text` export writes:
the company name, a blank line, then the report. Terminal colouring is off for
the whole process while serving, so no escape sequences reach the file.

### Without the `pdf` feature

`format=text` is unaffected. `format=pdf` is `501 feature_disabled`, carrying
the same sentence the CLI prints:

```json
{
  "error": {
    "code": "feature_disabled",
    "message": "PDF export requires the 'pdf' feature — build with `cargo build --features pdf`"
  }
}
```

Since browsers download an anchor's target without inspecting it, a client
should read `pdfExport` from `GET /api/status` and not offer the link at all in
such a build — otherwise the saved `.pdf` file is that JSON.

### Not on the API

- **Bulk export.** `nigel report all` writes nine files into a directory
  (eight on personal books, which skip the K-1 worksheet); a browser downloads
  one file at a time. There is no `/api/exports/all`.
- **A/R aging as a report.** Aging is served at
  [`/api/invoices/aging`](#get-apiinvoicesaging), not in `/api/reports` or
  `/api/exports`: `ReportKind` has no variant for it, and giving it one would
  mean touching the report vocabulary eight endpoints and two front ends share.
  There is no aging download.
- **Writing files.** The CLI's `--output` and `--output-dir` choose a path on
  disk. The server only streams bytes back; where they land is the browser's
  business.
## Settings

What the TUI's settings screen covers, plus switching data directories. Every
route here is behind the locked guard, including the two that never touch the
database — see below.

| Route | Method | Body | Response |
|---|---|---|---|
| `/api/settings/app` | `GET` | — | `AppSettings` |
| `/api/settings/app` | `PUT` | `updateCheck` | `AppSettings` |
| `/api/settings/company` | `GET` | — | `Company` |
| `/api/settings/company` | `PUT` | `name`, `address`, `phone`, `logo`, `paymentInstructions`, `invoiceEmailGreeting?`, `documentEmailGreeting?` | `Company` |
| `/api/settings/emails` | `GET` | — | `{ emails: EmailTemplate[] }` |
| `/api/settings/emails/{key}` | `PUT` | `subject`, `body` | `EmailTemplate` |
| `/api/settings/emails/{key}` | `DELETE` | — | `EmailTemplate` |
| `/api/settings/emails/{key}/preview` | `POST` | `subject`, `body` | `EmailPreview` |
| `/api/settings/emails/{key}/test` | `POST` | `subject`, `body` | `{ sentTo, email }` |
| `/api/settings/reminders` | `GET` | `due?` (query) | `ReminderSettings` |
| `/api/settings/reminders/cadence` | `PUT` | `before?`, `after?`, `every?`, `stopAfterDays?` | `ReminderSettings` |
| `/api/settings/reminders/preview` | `POST` | `cadence`, `due?` | `CadencePreview` |
| `/api/settings/reminders/first-run` | `GET` | — | `FirstRun` |
| `/api/settings/reminders/enabled` | `PUT` | `enabled` | `ReminderSettings` |
| `/api/settings/data-dir` | `POST` | `path` | `StatusResponse` |
| `/api/settings/password/set` | `POST` | `newPassword` | `{ encrypted, locked }` |
| `/api/settings/password/change` | `POST` | `currentPassword`, `newPassword` | `{ encrypted, locked }` |
| `/api/settings/password/remove` | `POST` | `currentPassword` | `{ encrypted, locked }` |

### Application settings

`AppSettings` is the part of `settings.json` the web UI shows:

```json
{ "userName": "Sam", "updateCheck": true, "lastUpdateCheck": "2026-08-06T09:12:00Z" }
```

`updateCheck` is the only field a `PUT` may change. The user name is collected
during onboarding and the timestamp is the updater's bookkeeping; both are
display-only here, and sending them is ignored rather than refused. There is no
`dataDir` field: `/api/status` already reports the directory the server actually
opened, and one value with two sources is one value that will disagree with
itself.

### The letterhead

`GET`/`PUT /api/settings/company` read and write the five `metadata` keys both
client-facing documents draw their sender block from, the three email greetings
and the email sign-off:

```json
{
  "name": "Bluepeak LLC",
  "address": "P.O. Box 1234\nSpringfield, CA 90001",
  "phone": "619.555.0123",
  "logo": "data:image/png;base64,…",
  "paymentInstructions": "Bank transfer to Example Bank\nAccount 000123456",
  "invoiceEmailGreeting": "",
  "documentEmailGreeting": "",
  "reminderEmailGreeting": "Hi ${firstName},",
  "emailSignOff": "Thanks,\n${companyName}"
}
```

`invoiceEmailGreeting` and `documentEmailGreeting` are the greetings a send uses
when its request names none (see [the email greeting](#the-email-greeting)),
stored under the `invoice_email_greeting` and `document_email_greeting` keys and
empty by default. A `PUT` may omit either, which leaves it as stored; one that is
sent is trimmed, `""` clears it, and one over 2,000 characters or naming a
placeholder its kind does not offer — `${invoiceNumber}` in the document
greeting, say — is `422 greeting_invalid` with nothing written. The refusal's
`details.field` is `invoiceEmailGreeting` or `documentEmailGreeting`, and its
message names which greeting it was (`The document email greeting: Unknown
placeholder …`). A `GET` whose read of any key fails answers that error rather
than blank fields.

`reminderEmailGreeting` (key `reminder_email_greeting`) opens every payment
reminder, and `emailSignOff` (key `email_sign_off`) closes every invoice,
document and reminder email; see [the reminder email](invoicing.md#the-email)
and [the email sign-off](invoicing.md#the-email-sign-off). Both follow the same
`PUT` rules as the two send greetings, with `details.field`
`reminderEmailGreeting` or `emailSignOff`. The reminder greeting may also name
`${daysOverdue}` and `${dueStatus}`; the sign-off may name only
`${companyName}`.

One route rather than five: the fields are only ever correct together, and two
writers for one letterhead is how a name and an address end up disagreeing about
whether they were saved. The `PUT` takes all five, trims each, and writes them in
one transaction, so a refusal leaves nothing half-applied. An empty field clears
its key — clearing a value is what the TUI does with a blank field, and refusing
it here would make the browser the only place a typo cannot be undone. The
response is what was stored.

`logo` is a `data:` URI holding a PNG or a JPEG of at most 128 KiB, checked
**before** any write: a logo that cannot be embedded is a `400` naming the
problem, with the other four keys untouched. `/api/status` still reports
`companyName` on its own — the sidebar and the document title want a bare name.

### Email templates

Every email Nigel sends a client has a subject and body template; see
[email templates](invoicing.md#email-templates) for the emails, their
placeholders and how a template fills. `{key}` is one of `invoice`,
`reminder`, `document-signer`, `document-collaborator`, `document-cc`,
`cc-declined`, `cc-withdrawn`, `signed`, `document-reminder`,
`document-reminder-cc`, `document-withdrawn` and `invoice-voided`; any other
is a `404`.

`GET /api/settings/emails` lists all twelve in that order:

```json
{
  "key": "reminder",
  "label": "Payment reminder",
  "description": "Reminds a client of an unpaid invoice, before the due date or after it.",
  "edited": false,
  "subject": "Reminder: invoice ${invoiceNumber}",
  "body": "${greeting}\n\n${dueSummary}\n\n…",
  "defaultSubject": "Reminder: invoice ${invoiceNumber}",
  "defaultBody": "${greeting}\n\n${dueSummary}\n\n…",
  "placeholders": [
    { "name": "payLink", "description": "…", "required": true, "inSubject": true }
  ]
}
```

`subject` and `body` are what is in effect: the saved text, or the default.
`edited` is true when either differs from the default. A saved template that
no longer passes its checks is still listed, with its saved text and a
`problem` sentence saying what is wrong and what it holds back (for example,
that no payment reminder is sent until it is fixed or reset); the other emails
load as usual, and `PUT` and `DELETE` still work on it. `problem` is absent on
a template that can be used.

`PUT` saves both parts, each trimmed. A part equal to the default is not
stored, so saving the default text is the same as a reset. A refusal is
`422 greeting_invalid` with `details.field` `subject` or `body` and one of:
`placeholder` (an unknown name), `unclosed`, `maxChars` (the limit the part
went over: 200 for a subject, 10,000 for a body), `empty`, `lineBreak` (a
subject on more than one line), `controlCharacter` (a tab or other control
character in a subject) or `required` (the body lacks the link its email must
carry, such as `payLink`).
Nothing is written on a refusal. `DELETE` removes both parts and answers the
default.

`preview` checks the draft the same way and fills it from a fixture-style
sample record (client Cedar Systems, contact Pat Example, invoice 1001, the
document "Website rebuild proposal") with the letterhead's own business name,
greeting and sign-off. It answers the `EmailPreview` the send dialogs use, with
`[link created when sent]` where the link goes, and writes nothing. A part that
matches the default previews through the built-in renderer, exactly as the
email goes out. The payment reminder previews two emails, each with a `label`
naming its stage: `3 days before the due date`, then `3 days overdue`. Other
emails have one and no `label`.

`test` sends that sample, its subject prefixed `[Test] ` and its body opened by
a line saying it is a test, to the signed-in operator alone: a shared-mode
user's own address, or `notify_email` for the local owner. The body takes no
recipient field, and an unknown field is refused. No address to send to is
`409 no_operator_address`; Mailgun not set up is `409 mail_not_configured`. A
test carries no attachments, and a reminder test is the overdue stage.

### Reminders

The books' payment-reminder switch and cadence: the parity of
`nigel invoice remind enable|disable` and `nigel invoice remind cadence [set]`.
Both are stored in the books' `metadata`, so each books file has its own. Anyone
may read them; only an admin may change them.

`GET /api/settings/reminders` answers `ReminderSettings`:

```json
{
  "enabled": false,
  "cadence": { "before": [3], "after": [7], "every": 7, "stopAfterDays": null },
  "source": "default",
  "defaultCadence": { "before": [3], "after": [7], "every": 7, "stopAfterDays": null },
  "summary": "3 days before, 7 days after, then every week until paid",
  "sample": {
    "due": "2027-01-15",
    "dates": [
      { "offsetDays": -3, "date": "2027-01-12" },
      { "offsetDays": 7, "date": "2027-01-22" },
      { "offsetDays": 14, "date": "2027-01-29" },
      { "offsetDays": 21, "date": "2027-02-05" },
      { "offsetDays": 28, "date": "2027-02-12" }
    ],
    "then": "every week until paid"
  }
}
```

- **`cadence`** is the one in effect. `before` and `after` are days from the due
  date, smallest first; `every` repeats that many days apart after the last
  `after` day (or after the due date when `after` is empty), `null` for no
  repeat; `stopAfterDays` ends the repeats once an invoice is that many days
  overdue, `null` for until paid.
- **`source`** is where it came from: `books`, `settings` — settings.json's
  deprecated `reminder_offsets`, read until a cadence is saved in the books —
  or `default`.
- **`sample`** is the dates an invoice due on `due` would be reminded on: every
  listed step and the first three repeats, with `then` saying how the cadence
  goes on past them (`null` when it does not). `due` is the `?due=` query
  parameter, `YYYY-MM-DD`, or 30 days from today; a malformed one is `400`.
- **`warning`** is present only when settings.json could not be read, so its
  `reminder_offsets` were not, or when the cadence saved in the books cannot be
  read; `cadence` is then the one that would apply without it, and a save
  replaces it. The request still succeeds.

`PUT /api/settings/reminders/cadence` takes a whole cadence — a part left out is
empty — validates it, stores it, and answers `ReminderSettings`. Days `before`
are whole numbers from 1 to 365, days `after` from 0 (the due date) to 365, and
none may be listed twice on one side; `every` must be 1 to 365; `stopAfterDays`
needs `every`, must be 1 to 365 and no earlier than the first repeat (a repeat
falling on the stop day goes); and the cadence must hold at least one reminder.
A refusal is `400` with the reason as the message, and nothing is written; an
unknown field is `400` too. The save that adopts a cadence for these books
answers `finished`, `[{ number, clientName }]`, the open invoices it marked
finished; the field is absent otherwise. While settings.json cannot be read
and the books have not adopted, the save — and `PUT …/enabled` with `true` —
is `400`: adoption needs settings.json's `reminder_offsets`. For books that have sent reminders, a cadence that
differs from the one they last ran under takes effect at the next run: steps
that fell before that run's day for an open invoice are passed over, never
sent late. The first save is also when the books adopt a cadence of their own,
if no run or turning-on has done it already
(see [changing the cadence](invoicing.md#changing-the-cadence)).

`POST /api/settings/reminders/preview` takes `{ "cadence": …, "due"? }` and
answers `CadencePreview` — `{ summary, sample }`, as above — for a cadence being
edited. It is refused as a save would refuse it and stores nothing.

`GET /api/settings/reminders/first-run` answers what the next run would send
with reminders on, against the payments already recorded — the preview
`nigel invoice remind enable` shows before it asks, passing over what turning
them on would pass over. Nothing is synced, sent or recorded:

```json
{
  "enabled": false,
  "summary": "3 days before, 7 days after, then every week until paid",
  "reminders": [
    { "number": 1251, "clientName": "Acme Co", "dueDate": "2026-04-06", "balance": 1200.0,
      "currency": "USD", "offsetDays": 28 }
  ],
  "skipped": [
    { "number": 1249, "clientName": "Globex", "reason": "no payment link — …" }
  ],
  "finished": [
    { "number": 1240, "clientName": "Initech", "reason": "finished — …" }
  ]
}
```

A reminder that would not go carries `problem`, the reason — a client with no
email address. `finished` lists the open invoices turning reminders on would
mark finished (see `stopped` above).

`PUT /api/settings/reminders/enabled` with `{ "enabled": true }` turns reminders
on for these books, and `false` turns them off; it answers `ReminderSettings`.
The body names the state to settle on, so a repeat is a no-op. Turning them on
for books that have sent reminders before passes over what fell while they
were off. Turning them on
under a cadence with no reminders in it — settings.json's `reminder_offsets` set
to `[]` — is `400`. The SPA reads `first-run` and asks before it sends `true`.

### Switching data directory

`POST /api/settings/data-dir` is `nigel load` plus the three things a *running*
server has to do. It validates that the target holds a `nigel.db` (`400` if not,
with the same message the CLI prints), rewrites `settings.json`, and then:

- **rebinds this process** to the new database, so every later request reads it.
  Rewriting `settings.json` alone would leave the server serving the old books
  under the new directory's name.
- **clears the password**, so an encrypted target comes up locked rather than
  inheriting the previous database's key.
- **resets the failed-attempt budget**, which belongs to a database rather than
  to a process.
- **runs pending migrations** when the target is unencrypted, the same
  pre-flight `nigel serve` does at startup. An encrypted target is migrated by
  the unlock that follows.

The response is a full `StatusResponse` describing the database just moved to,
so a client that does not reload still knows where it stands. The SPA does
reload, which is the simplest way to make every screen re-derive from scratch.

### Password management

The three password routes wrap the same functions `nigel password` uses, and the
new password is trimmed exactly as the terminal prompt trims it — so a password
set from the browser can always be typed back in at the terminal.

- **set** requires a plaintext database; on an encrypted one it is `409`
  `already_encrypted`. On success the process adopts the new key, so the session
  continues without an unlock.
- **change** and **remove** require an encrypted one; on a plaintext database
  they are `409` `not_encrypted`. Both take the current password and verify it
  before touching the file.
- A wrong `currentPassword` is `401 invalid_password` with the same
  `attemptsRemaining` / `retryAfterMs` details `POST /api/unlock` returns, and it
  draws down the *same* budget. Guessing a password through the change endpoint
  costs exactly what guessing it through unlock costs, or the throttle would be
  decoration.
- An empty new password is `400`. Removing encryption is what `remove` is for.

Encrypting and decrypting rewrite the database file itself — a rename, and the
`-wal`/`-shm` sidecars deleted — so the server holds an exclusive lock across
them. In-flight reads finish first, and reads that arrive during the operation
wait rather than opening a file that is about to stop being the database.

### Why none of these is exempt from the locked guard

`settings/company` needs the key, so it could not work while locked in any case.
The other five could:

- `settings/app` reads only `settings.json`, but nothing on the unlock screen
  needs it. Exempting a route to serve a screen that does not exist is how a
  guard rots.
- `data-dir` would make "switch away from a database whose password I forgot" a
  browser action. It is still refused, matching the TUI, where the load screen
  lives behind the same gate. The recovery path is `nigel load` and a restart.
- `password/change` and `password/remove` carry the current password in the
  body, so they would function while locked — and would then be an unthrottled
  password oracle reachable without ever passing the unlock screen.

## Bank sync

The web side of `nigel sync`: connect a [SimpleFIN Bridge](importers.md#simplefin-bridge),
link its accounts to Nigel accounts, and pull their transactions. Every route is
behind the locked guard. Linking accounts, refreshing and running a sync need
a bookkeeper; connecting the bridge (`setup`), which stores a credential, needs
an admin; `GET /api/sync` is open to every role.

| Route | Method | Body | Response |
|---|---|---|---|
| `/api/sync` | `GET` | — | `SyncState` |
| `/api/sync/setup` | `POST` | `token` | `SyncState` |
| `/api/sync/accounts/refresh` | `POST` | — | `SyncState` |
| `/api/sync/accounts/map` | `PUT` | `key`, `account`, `suppliesBalance?` | `SyncState` |
| `/api/sync/run` | `POST` | `dryRun?`, `since?` | `SyncRunResult` |

The access URL a setup token is exchanged for is a credential. It is written to
`settings.json` and goes nowhere else: no response carries it, and no error
quotes it.

### `SyncState`

```json
{
  "configured": true,
  "accounts": [
    {
      "key": "harborvale.example/chk1",
      "orgName": "Harbor & Vale Bank",
      "name": "Checking",
      "currency": "USD",
      "account": "Operating",
      "lastSynced": "2026-11-08",
      "suppliesBalance": true
    }
  ],
  "warnings": []
}
```

`configured` says whether an access URL is stored. `accounts` is every account
the bridge has reported, from the database — `GET` makes no network call.
`account` is the Nigel account it feeds, or `null` when a sync skips it.
Several bridge accounts can feed one Nigel account; `suppliesBalance` is `true`
for the one whose balance a sync records as that account's bank-reported
balance, and `false` for a transactions-only feed or an unlinked one.
`warnings` are messages the bridge sent with this answer, stripped of control
characters; only `setup` and `refresh` talk to the bridge, so only they can
carry any.

### `POST /api/sync/setup`

`{ "token": "<base64 setup token>" }`. Claims the token, stores the access URL
(replacing any previous one), then reads the bridge's accounts and balances
without transactions. An empty token, one that is not a setup token, a claim URL
that is not HTTPS (loopback excepted), and a token the bridge refuses — already
claimed or unknown — are `400` with the reason. A bridge that cannot be reached
is `502 upstream_failed`, `service: "simplefin"`.

A token can be claimed once, so when the claim succeeds and the account read
after it does not, the connection is kept and the read's failure comes back as
a warning rather than an error.

### `POST /api/sync/accounts/refresh`

Reads the bridge's accounts and balances (no transactions) and records any it
has not seen, keeping every existing link. Not set up is `400`; revoked access
or a lapsed subscription is `400` saying which; an unreachable bridge is `502`.

### `PUT /api/sync/accounts/map`

`{ "key": "harborvale.example/chk1", "account": "Operating", "suppliesBalance": true }`
links a bridge account to a Nigel account; `"account": null` unlinks it.
`suppliesBalance` defaults to `true`; `false` links a transactions-only feed.
Linking to a different account or unlinking clears its last-sync day, so its next
sync starts as a first one; re-linking to the same account keeps it and only
updates `suppliesBalance`. An unknown `key` is `404`; an unknown `account` is
`404` with `details.reason = "account_not_found"`; asking a feed to supply the
balance of an account another feed already supplies is `400`, with a message
naming that feed, because a parent account's balance already includes its
children's. No network call.

### `POST /api/sync/run`

`{ "dryRun": true, "since": "2026-10-01" }`, both optional. `since` reads every
linked account from that day instead of where each left off. The sequence is
`nigel sync`'s: a counting pass that writes nothing; then, unless `dryRun`, a
pre-sync snapshot into `<data-dir>/snapshots/` only when something will be
imported, and the import, the reported balances and auto-categorization in one
transaction.

```json
{
  "accounts": [
    {
      "key": "harborvale.example/chk1",
      "label": "Harbor & Vale Bank — Checking",
      "account": "Operating",
      "start": "2026-11-01",
      "imported": 4,
      "skipped": 2,
      "malformed": 0,
      "importId": 12,
      "balance": { "balance": 1250.0, "asOf": "2026-11-08" }
    }
  ],
  "unmapped": ["Harbor & Vale Bank — Savings"],
  "warnings": [],
  "dryRun": false,
  "categorized": 3,
  "stillFlagged": 1,
  "snapshot": "/home/you/Documents/nigel/snapshots/pre-sync-20261109-120000.db"
}
```

`imported` and `skipped` are what a dry run *would* do. `importId` is the
`imports` row an account's new transactions landed in — what
`DELETE /api/imports/:id` undoes — and `null` for a dry run or an account with
nothing new. `balance` is what the bank reported, or `null`. `categorized` and
`stillFlagged` are `null` unless the sync imported something; `stillFlagged`
counts the whole ledger. `snapshot` is `null` when none was taken, and on a
shared server is relative to the data folder for a caller below admin.

Not set up is `400`; no linked account is `400` with
`details.reason = "nothing_linked"`; a `since` that is not `YYYY-MM-DD` is `400`.
Bridge failures answer as `refresh` does.

The bridge is called on the blocking pool *before* the database guard is taken,
so a slow bridge — it assembles the answer from the banks while the request
waits, up to two minutes — never holds off an encrypt, a decrypt or a
data-directory switch.

## Static assets

Everything that is not `/auth` or `/api` is served from the SPA bundle embedded
in the binary. Unknown paths return `index.html` so client-side routes survive a
reload, while unknown `/api` paths return a JSON `404` rather than the HTML
shell.
