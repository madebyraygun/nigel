# Native feel

The SPA in `web/` runs both in a browser tab and inside the Tauri desktop
shell (`docs/desktop.md`). A handful of browser behaviours that nobody
notices in a tab read as "this is a website in a box" inside a webview:
rubber-band scrolling past the end of a list, a blue selection painting
across toolbar chrome while dragging, a drag ghost trailing an icon, a link
cursor on a button, a red spell-check squiggle under an account code. None of
these cost anything to fix on the web, so the fixes are unconditional CSS and
attributes rather than a platform check.

These conventions were worked out first in the boxcraft project
(`docs/dev/native-feel-conventions.md` there); they are engine-level rather
than app-specific, so they transfer here unchanged.

## The placement rule

Platform conditionals belong in the shell and the app composition layer —
`crates/nigel-desktop` and `web/apps/app` — never inside `@nigel/ui`. No
component in `web/packages/ui/src/components` sniffs the user agent or
checks whether it is running under Tauri. Every rule below is plain CSS and
HTML attributes, true and harmless in a browser as well as in the shell.

## Document-level rules

`web/apps/app/index.html` carries these rules on `html, body`:

- `height: 100%`, and `overflow: hidden` on `html`: the document is exactly
  the window and is never a scroller. The shell fills it and the content
  area inside the shell is the one thing that scrolls — see "One scroller"
  under the shell. Print lifts both, so a report runs onto as many sheets as
  it needs.
- `overscroll-behavior: none` stops the document rubber-banding past its own
  ends. Scrolling stays inside the panel or list that owns it, which is what
  a native window does — a browser tab's own bounce is the tell this removes.
- `user-select: none` (with the `-webkit-` prefix for WebKitGTK and
  WKWebView) stops a drag across the window's chrome from painting a text
  selection, the way dragging a native toolbar never does.
- `img { -webkit-user-drag: none; }` stops an icon or a decorative image
  producing the browser's own drag ghost when someone drags across it by
  accident.

## Selection has to be given back

`user-select` is an inherited property, and inheritance crosses shadow
boundaries: turning it off on `html, body` turns it off everywhere in the
app, including data a person opens the app specifically to read and copy —
an amount, a transaction description, an account name, an invoice number.
Every place that shows content like that restores `user-select: text` on
itself, and every field a person types into does the same, so typing and
copying keep working exactly as before while chrome — labels, headers,
toolbars, buttons, nav — stays unselectable.

`wc-money` restores it once, on its own host, which covers every amount
anywhere in the app without every table or card that renders one having to
say so again. `@nigel/theme`'s `controlsCss` restores it for every native
`input`, `textarea`, `[contenteditable]` and `wa-input` in one place, because
that sheet is already adopted by every component that hosts a Web Awesome
primitive (`docs/architecture.md` and the component-first workflow in
`CLAUDE.md` say why). Everywhere else — a table's data cells, a definition
list's values, a rendered filename — the component that shows the content
restores its own selection.

## Cursor discipline

A native control shows the platform's arrow cursor; `cursor: pointer` is the
web's own affordance for a link that navigates, and showing it on a button
reads as a promise the control does not keep. Every `wc-*` component in
`web/packages/ui/src/components` uses `cursor: default` on its buttons,
options and disclosure controls. A genuine `<a>` needs no cursor rule at
all — the user agent already shows the pointer on anchors — so the only
components that carry a `cursor` declaration are the ones whose element is
not a link.

## Spellcheck on data fields

A red squiggle under an account code, a regex pattern or a currency code is
noise, not a correction, because none of those are prose. Fields that take
an amount, a date, an account or category name, an invoice number, a vendor
or a pattern carry `spellcheck="false"`. Fields where someone writes actual
sentences — a client's billing address, an invoice's notes and terms, a
memo — keep spellcheck on, because that is exactly the content a spelling
correction is for.

## Field text on a touch screen

iOS Safari zooms the page when someone focuses a field whose text is under
16px, and the app never reloads to undo it, so a zoom taken on the sign-in
form leaves the dashboard behind it wider than the phone. Under
`(pointer: coarse)` the theme sets `--nc-font-size-field-floor` to 16px
(0px under a mouse), and every text field reads
`max(<its size>, var(--nc-font-size-field-floor))`: `wa-input` through
`--wa-form-control-value-font-size`, `wa-textarea` and `wa-select`'s display
input through a part rule in `controlsCss`, and a native `input`, `textarea`
or `select` in its own rule. `field-font-floor.test.ts` in `apps/app` scans
the app, `@nigel/ui` and `@nigel/theme` for a rule that sets a field's font
and whose last font declaration does not read the floor. It knows a field by
element, by a class or id the same file puts on a native field, or by a Web
Awesome field's `input`, `textarea` or `display-input` part. It reads source,
so a native field with no font rule of its own is not seen. Zoom itself stays
on: the viewport tag never carries `maximum-scale` or `user-scalable=no`.

## The shell

The frame follows the app-refresh handoff (`docs/design/app-refresh/README.md`,
section 1) and is built from `@nigel/ui`: `wc-app-shell` draws the top bar
and the content area, `wc-nav-sidebar` is the sidebar slotted into it, and
`nigel-app` hands both what they show.

- **Floating sidebar.** An inset panel, 8px (`--nc-window-inset`) from the
  window's edges, 14px radius, `--nc-shadow-floating`, on
  `--nc-color-sidebar-bg`. 224px wide, folding to a 58px icon rail over
  180ms (`--nc-transition-sidebar`, zero under reduced motion). The
  hamburger and the `nigel` wordmark sit in its header; the nav is grouped
  (an unlabelled top group, then Statements, Billing and Setup, read from
  `navGroup` in the screen registry); Review carries the queue's count; and
  Settings is pinned in the footer. The active item is filled with
  `--nc-color-selected-bg` inside a 1px rainbow hairline: the fill painted to
  the padding box and `--nc-grad-brand-text` to the border box of a
  transparent border.
- **One scroller.** The document never scrolls. `wc-app-shell` is
  `100dvh` (with a `100vh` fallback), so it fills the visible window and the
  sidebar, top bar and status line stay put; only its `main.content` scrolls.
  That area is `position: relative`, which makes it the containing block for
  every absolutely positioned descendant — a visually hidden label, a table's
  screen-reader copy, a radio under its card. Otherwise their containing
  block is the window, the area's clip misses them, and one below the fold
  makes the document taller than the window: a second scrollbar, and a frame
  that wheel, focus and `scrollIntoView` slide up out of the window. It
  carries `overscroll-behavior: contain`, so a scroll that reaches either end
  stops there. Phones keep the same arrangement: the drawer, top bar and
  status line stay fixed and the content area scrolls, so a mobile browser's
  address bar stays expanded rather than collapsing with the page — the cost
  of keeping one scroller, and `100dvh` keeps the status line above that
  bar. The unlock and setup gates `nigel-app` draws outside the shell follow
  the same rule with their own `100dvh` scroller.
- **Folded state is per device.** The rail is remembered in `localStorage`
  under `nigel.sidebar-collapsed`, like the colour mode, and only on a wide
  viewport: at phone width collapsed means the drawer is shut, which is where
  it starts anyway. Below 48rem the sidebar is an off-canvas drawer with a
  backdrop and a hamburger in the top bar.
- **Page heading.** The shell draws the screen's `title` as the page `h1`
  under the top bar. A screen's registry entry can change that with
  `heading`: `'hidden'` keeps the `h1` for assistive technology only
  (`title-hidden` on `wc-app-shell`, visually hidden and out of flow), for a
  screen whose toolbar is its first line, such as the register; `'screen'`
  means the screen renders its own `h1` and the shell renders none, such as
  invoices, whose title row carries its actions and an invoice's status, and
  the managers (Clients, Accounts, Categories, Rules), whose
  `wc-manager-layout` draws the `h1` with the list's count and Add. The
  breadcrumb and the window title read `title` either way, and
  `shellHeading()` in `screens/registry.ts` is the one place the field is
  turned into what the shell draws.
- **Top bar.** 50px, with the breadcrumb on the left — the book's monogram
  (`wc-monogram`: initials on a pastel from `--nc-color-pastel-1…7`, picked by
  hashing the data directory so a book keeps its colour), its name, then the
  screen, and `Invoices / #n` on an open invoice with Invoices a way back to
  the list — then the search pill and refresh. The book and the pill dispatch
  `nc-palette-open` (`{ scope: 'books' | 'all' }`), which bubbles out of
  the shell to the document; refresh remounts the screen and reloads the
  status and the Review count.
- **Palette.** `wc-command-palette` (section 2 of the handoff) searches the
  open book and every sidebar screen in one list. ⌘K or Ctrl+K toggles it
  unscoped from anywhere, a field included — ⌘K on Apple platforms and
  Ctrl+K elsewhere, the one chord the keycap advertises, so Ctrl+K in a Mac
  text field keeps its system meaning. A held key and an IME composition do
  not count, and the chord does nothing while another dialog is open. The
  search pill and the status line's `⌘K palette` hint open it unscoped;
  the breadcrumb book and the status line's book open it scoped to Books.
  Esc and the backdrop close it. Matching is a case-insensitive substring
  over a book's name, kind and path and a screen's title; ↑/↓ move through books then
  screens as one list, wrapping at the ends, and ↵ opens the row — a screen
  navigates, the open book just closes the palette. It is a modal dialog
  around a combobox and its listbox: focus stays in the input — the rows are
  reached through `aria-activedescendant`, and a press elsewhere in the panel
  does not take focus — so Tab is held there. On close focus goes back to
  the control that opened it, taken from the `nc-palette-open` event's
  origin rather than from what had focus, since a click in WebKit does not
  focus a button; when that control has gone with the screen it sat in, the
  shell takes focus instead, as it does after Snake. `nigel-app` makes the
  shell `inert` while it is up, feeds it the book from `/api/status` and the
  screens from the registry (`apps/app/src/palette.ts`), and closes it on a
  route change or when the books lock. The Books section lists only the open
  book, marked OPEN with its kind, folder and lock, until books can be
  switched.
- **Status line.** A second inset panel under the content (`wc-status-line`,
  34px, the sidebar's material, 12px radius, its bottom edge level with the
  sidebar's): the open book first (monogram and name;
  `nc-palette-open` scoped to books; absent until the book has a name), the
  data directory as selectable text (`dataDirDisplay`, home written as `~`,
  with the full `dataDir` in the tooltip), `encrypted` / `not encrypted`, then
  `▲ n to review` (`nc-navigate` to Review; absent at zero), `⌘K palette`
  (`Ctrl K` off Apple platforms; `nc-palette-open` for all) and the version.
  `nigel-app` hands the shell what it shows from `/api/status` (`dataDirDisplay`,
  `dataDir`, `encrypted`, `version`) and the Review count the sidebar already
  loads. The component omits the version when `distribution` is `"store"`, but
  `/api/status` does not report `distribution` yet: TASK-150.4 adds it, and
  until then the version always shows. As the line narrows the version goes
  first, then the palette hint (container queries), and the book name and lock
  label truncate with an ellipsis. Hosted mode draws no status line, and below
  48rem the component hides itself.
- **Window title.** `{Screen} · {Book}`, innermost level first on an open
  invoice (`#1254 · Invoices · Acme Consulting LLC`). `nigel-app` sets
  `document.title`; the Tauri window follows it (`docs/desktop.md`).
- **Scroll.** A screen change puts the content area back at the top, as a
  native window's new pane would be. The shell resets on a change of
  `scrollKey`, which the app derives from the breadcrumb, so a filter or a
  period change within a screen keeps the reader's place.
- **Hosted mode.** `shell=native` on the URL the page is opened with means
  it is inside the Swift shell, which draws its own sidebar. The host may put
  the flag in the query (`nigel://localhost/?shell=native#/dashboard`) or in
  the hash route's parameters (`nigel://localhost/#/settings?shell=native`,
  how it opens a screen directly); `isHostedShell` in
  `apps/app/src/shell-preferences.ts` accepts either, read once at boot, and
  `parseHash` strips the parameter so no screen sees it. `nigel-app` then
  renders no `wc-nav-sidebar` and sets `hide-sidebar` on the shell, which
  drops the sidebar slot and its toggle and keeps the breadcrumb top bar. The
  native shell draws its own palette, so a hosted page renders no
  `wc-command-palette` and binds no ⌘K; `nc-palette-open` from the
  breadcrumb and the pill still reaches the document for the host. The
  flag is read in the app; no `wc-*` component knows which host it is in.

## Keyboard shortcuts

When the platform defines a shortcut for a command, Nigel uses that one and
never invents its own: on macOS Apple's Human Interface Guidelines and the
standard menu items (⌘, Settings, ⌘N New, ⌘O Open, ⌘F Find, ⌃⌘S Show/Hide
Sidebar, ⌘W, ⌘M, ⌘Q), on Windows and Linux the platform's equivalents. A chord
the platform reserves for something else, such as ⌘S for Save, is not reused
for a different command. Only a command with no platform convention gets a
Nigel-specific chord, such as ⌘1–⌘9 for screens and ⌘K for the palette.

## Focus

Two treatments, both in `controlsCss` so every root that hosts a control
draws them the same way:

- A **field** — a text `input`, `select`, `textarea`, and `wa-input`,
  `wa-select` and `wa-textarea` through the part that carries their border —
  turns its border `--wa-color-brand` and wears a 3px `--nc-color-ring` halo
  on any focus, pointer included, because a caret in a field is the thing
  being worked on. Checkboxes, radios, file pickers, range sliders and colour
  inputs are controls, not fields, and take the outline below. The field
  keeps a transparent 2px outline rather than none: forced-colors mode drops
  the halo and repaints that outline, and a `forced-colors: active` rule
  draws it in `Highlight`, so a high-contrast user still sees which field has
  the caret.
- Everything else uses `:focus-visible`: a 2px `--wa-color-focus` outline
  offset 2px, on keyboard focus only, so a click does not leave a ring
  behind. A button draws it on its own pill, and a switch on its knob; both
  repaint it in `Highlight` under forced colors.

## Buttons

There is one button, and it is `wa-button`. `controlsCss` draws it as the
handoff's pill (`docs/design/app-refresh/README.md`, "Radius"), so a screen
picks what a button *means* and never what it looks like:

| Markup | What it is |
|---|---|
| `variant="brand"` | The primary: a flat `--wa-color-brand` fill under `--wa-color-on-brand` text at weight 500, hovering to `--wa-color-brand-hover` |
| no variant, or `appearance="outlined"` | The secondary: an outline in `--nc-color-control-border` on the card ground, text at 400, hovering to `--nc-color-hover`. The outline meets WCAG 1.4.11's 3:1 against the canvas, a card and the sidebar in both modes (`contrast.test.ts`), since it is all that marks the button's extent |
| `variant="danger" appearance="outlined"` | A destructive trigger (Void…, Remove…): `--wa-color-danger` edge and text |
| `variant="danger"` | The destructive confirm inside a dialog: a filled `--wa-color-danger` |
| `appearance="plain"` | A row action drawn as bare text |
| a labelled icon alone, `<wa-button appearance="plain"><wc-icon-refresh label="Refresh"></wc-icon-refresh></wa-button>` | An icon button: a 32px circle with a 17px glyph in `--wa-color-muted`, filling with `--nc-color-hover` |

Every button is 32px tall with 13px type at the default `size="m"`;
`size="l"` is 38px (Setup's steps) and `size="s"` 28px (dense rows and
forms). Disabled is 40% with no hover change.

`wa-button` does not pass a host `aria-label` to the button inside it, so a
name longer than the visible label goes in the content, hidden with the
`sr-only` class `controlsCss` carries: `Retry<span class="sr-only">
Revenue</span>`. An icon button's name is its icon's `label`.

`button-ownership.test.ts` in each package (`packages/ui/preview/button-guard.ts`)
reads every `css` template, splits each selector list on its top-level
commas, and fails the build on any single selector that:

- names `wa-button` and sets `border-radius` (or a corner), `height`,
  `min-`/`max-height`, `block-size`, `background*`,
  `--wa-form-control-height`, `--wa-form-control-border-radius`,
  `--wa-form-control-padding-inline`, `--wa-border-radius-*`,
  `--wa-color-fill-*`/`-on-*`/`-border-*` or `--wa-color-brand*`;
- names a native `button` and sets a `background`, `background-color` or
  `background-image` reading `--wa-color-brand*` or `--nc-grad-brand*`,
  unless that same selector is a checked or pressed toggle
  (`[aria-checked`, `[aria-pressed`, `:checked`);
- reaches `::part(base)` or `::part(button)` on any host other than a known
  non-button primitive (`wa-input`, `wa-select`, `wa-textarea`, `wa-dialog`,
  `wa-drawer`, `wa-switch`, `wa-checkbox`, `wa-radio`, `wa-radio-group`,
  `wa-details`, `wa-tooltip`, `wa-popup`, `wa-callout`, `wa-card`, `wa-tag`,
  `wa-badge`, `wa-spinner`, `wa-progress-bar`, `wa-format-bytes`) and sets
  a radius, height, `background*`, border colour or `color`;
- names `wa-switch` or `[role=switch]` and sets `--width`, `--height`,
  `--thumb-size`, a width or height, any `border*` or `background*`.

In templates it fails on a `pill` or `solid` attribute on `wa-button`, and
on the deprecated `size="small"` or `size="large"`. Controls that are not
buttons keep their own design — nav items, chips, the search and review
pills, segmented toggles, cards, the sidebar hamburger (a square with 8px
corners).

## Lists

A list screen's filter or toolbar row sits `--nc-toolbar-gap` (16px) above
the table it filters, from one of two places: `wc-filtered-list` (its
`filters` slot over its default slot — Invoices, Documents) or
`wc-manager-layout`'s `toolbar` slot (Clients, Rules, and the other
managers). The register spaces its toolbar from its table with the same
token. Either way the row is one wrapping line of items centred on each
other, `--nc-filter-row-gap` apart: a `.label` span ("Status") before its
chips, a switch, or a `wa-select`, which `controlsCss` lays out with its
label inline to its left in the muted control type rather than stacked
above it. No screen sets its own margin between a filter row and a table.

A list never scrolls sideways at a phone's width. The register stacks each
row into two lines below 860px of card width. Every other list table —
`wc-manager-table` (Clients, Accounts, Categories, Rules, Documents' inactive
kinds), `wc-invoice-table` and `wc-document-table` — stacks each row into a
card below 720px through one shared sheet, `stackedTableCss` in
`packages/ui/src/components/stacked-table.ts`: the cell marked
`data-stack="title"` heads the card, each cell with a `data-label` is a line
with its column heading beside the value, `data-stack="last"` (a status pill,
the row's buttons) closes it and `data-stack="hide"` (a chevron) drops out.
Both layouts decide from the table's own width through a container query, so
a narrow window, the sidebar or a split view all count, and both keep the
table's roles on its elements so the cells are still announced as cells.

Every table heading — column and row headings alike, in the manager,
invoice, document, register, report, line-item and the other tables — is
set at `--nc-font-weight-table-heading` (700, Plex Mono's own bold face,
bundled beside 400, 500 and 600). `table-headings.test.ts` fails the build
on a `th` weight set any other way; `tfoot` and total bands keep their own.

## Switches

There is one switch, `wa-switch`, drawn by `controlsCss`: a 38×22 pill with
a 16px white knob. Off is a light track with a mid-grey
`--nc-color-control-border` edge, and the knob wears the same edge, so the
control is visible on any plane (3:1, pinned by `contrast.test.ts`). On fills
the track with `--wa-color-brand` and puts the icon set's check in the knob,
so on and off differ in shape as well as colour. The knob slides over 150ms
(`--nc-transition-switch`, instant under reduced motion), and disabled sits
at 40%. Under forced colors both edges are `ButtonText`, the on knob is a
solid `ButtonText` in place of the check, and focus outlines the knob in
`Highlight`. A component places a switch but never sizes, edges or fills it;
the same guard test covers it.
