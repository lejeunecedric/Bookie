---
phase: 6
slug: host-dashboard-admin-auth
status: draft
shadcn_initialized: false
preset: none
created: 2026-12-18
---

# Phase 6 — UI Design Contract

> Visual and interaction contract for the host dashboard and admin authentication.
> Extends the existing Askama/HTMX/embedded CSS design system (Phase 1 UI-SPEC, D-06).
> No new dependencies: reuses `/static/css/app.css`, the server-emitted accent token block,
> and the vendored htmx. All new styles are additive CSS custom properties/classes in
> the same embedded stylesheet, kept under the existing 12 KB budget.

---

## Design System

| Property | Value |
|----------|-------|
| Tool | none — Askama SSR + vendored htmx + embedded CSS (unchanged from Phase 1) |
| Preset | not applicable |
| Component library | none — reuse `.card`, `.field`, `.btn`, `.notice`, `.stack-*`, `.meta` |
| Icon library | none — inline SVG only if strictly needed (same as Phase 1 confirmation checkmark) |
| Font | System font stack (unchanged, D-06) |

**New CSS additions (additive only):** `.dashboard-nav`, `.data-table`, `.table-empty`,
`.confirm-inline`, `.status-badge`. All reuse existing tokens (`--sp-*`, `--fs-*`,
`--r-*`, `--border`, `--surface`, `--surface-2`, `--text`, `--text-muted`, `--accent`,
`--danger`, `--focus-ring`). No new color, spacing, or type tokens.

---

## Navigation (locked)

Dashboard routes live under `/admin`. Unauthenticated full-page requests redirect to
`/admin/login` (303); unauthenticated fragment/API requests return 401 (D-53).

```
┌──────────────────────────────────────────────┐
│ Bookie Dashboard              [Log out]      │  ← top bar, .dashboard-nav
├──────────────────────────────────────────────┤
│  Event types    ← /admin/event-types         │
│  Availability   ← /admin/availability        │  ← nav links, active = accent
│  Bookings       ← /admin/bookings            │    underline or accent text
│  Calendars      ← /admin/calendars           │
│  Email templates← /admin/email-templates     │
│  Troubleshoot   ← /admin/troubleshoot        │
└──────────────────────────────────────────────┘
```

- Nav is a `<nav>` with real `<a>` links; current page link has `aria-current="page"`.
- Logout is a POST form (CSRF-protected) styled as a `.btn-soft` button, not a link.
- On mobile (<640px) the nav collapses to a horizontal scrollable row (same pattern as
  `.day-strip`), no hamburger menu — no JS required.

---

## Login Page

Single centered card on `--bg`, same visual language as public error pages.

```
┌──────────────────────────────────────────────┐
│  Bookie admin            (display, 28px)     │
│                                              │
│  Password    [__________________________]   │  ← .field + input[type=password]
│                                              │
│  [ Log in ]              ← primary .btn      │
│                                              │
│  ⚠ That password doesn't look right.        │  ← .error, role="alert", generic
│    Try again.                                │    (never reveals account existence)
└──────────────────────────────────────────────┘
```

- One field: `Password` (label `for`, `type="password"`, `required`, `autocomplete="current-password"`).
- Failed login re-renders the same card with a generic error: `That password doesn't look right. Try again.`
  — identical copy whether or not the account exists (D-53).
- 429 on login: reuses the existing `rate_limited.html` pattern — `Slow down a little` + retry seconds.
- No "forgot password", no registration link (D-51 — deferred).

---

## Forms & Tables

### Forms

All dashboard forms reuse the existing `.field` / `.btn` / `.error` / `.helper` patterns:

- Every input has a real `<label for>`; errors below the field in `.error` with
  `aria-describedby` + `.is-invalid` border (same as booking form).
- Primary actions are `.btn` (accent): `Save`, `Add`, `Test connection`.
- Cancel/back is a text link or `.btn-soft`, never accent-filled alongside a primary.
- Hidden CSRF token input on every POST form (D-54). Token never rendered anywhere else.
- Calendar password fields are `type="password"` with helper copy: `Leave blank to keep the current password.`
  Passwords are **never** rendered back into the form — value attribute is always empty (D-57).

### Tables

List views (event types, bookings, calendars, email templates) use a semantic `<table>`:

```html
<table class="data-table">
  <thead><tr><th scope="col">Name</th><th scope="col">Status</th><th scope="col">Actions</th></tr></thead>
  <tbody>…</tbody>
</table>
```

- `.data-table`: full width, `border-collapse: collapse`, `--border` row dividers,
  `th` in `--fs-small` uppercase muted, cells `--sp-sm` padding.
- On mobile (<640px): table becomes stacked cards via `display: block` on rows with
  `data-label` attributes on cells — or horizontal scroll if the table has >4 columns.
  No JS needed; pure CSS.
- Each row's action cell contains small text links or `.btn-soft` buttons: `Edit`, `Delete`,
  `Test`, `Cancel booking`.
- Status shown as `.status-badge`: text-only pill (`--surface-2` bg, `--text` color) —
  `Active`, `Disabled`, `Confirmed`, `Cancelled`, `Synced`, `Failed`. Color is never the
  only carrier of meaning; the word is always present.

---

## Empty & Error States

Empty states are neutral (`.notice` or muted text), never error-red. Each explains the next action (D-62).

| View | Empty heading | Empty body |
|------|--------------|------------|
| Event types | `No event types yet` | `Add your first event type so visitors can book with you.` + `Add event type` button |
| Bookings | `No bookings yet` | `Bookings will appear here once visitors book a slot.` |
| Calendars | `No calendars connected` | `Connect a CalDAV calendar to sync busy times and write back bookings.` + `Add calendar` button |
| Email templates | `No custom templates` | `Using the default templates. Customize them below if you need different wording.` |
| Availability rules | `No availability rules` | `Add a weekly rule or date override to control when visitors can book.` |

Error states state the problem and corrective path, never leak internals (D-62):

| Situation | Copy |
|-----------|------|
| Validation failure | Per-field `.error` below input: `Please enter a name.` / `Enter a valid CalDAV URL.` |
| Save failed | `.notice role="alert"`: `Couldn't save your changes. Check the fields and try again.` |
| Calendar unreachable on test | `.notice role="status"`: `Couldn't reach that calendar. Check the URL and credentials and try again.` |
| Template invalid | `.notice role="alert"`: `This template has invalid placeholders. The default template will be used until it's fixed.` |
| Session expired | Redirect to login with `Your session expired. Please log in again.` notice on the login card. |
| CSRF failure | `Your session expired or the form was out of date. Go back and try again.` — no token values in copy. |
| Booking not found | `We couldn't find that booking. It may have been deleted.` + back to bookings link. |

---

## Destructive Confirmation (locked)

Every destructive action (delete event type, delete calendar, delete template override,
cancel booking) requires an explicit confirmation form — no `window.confirm`, no JS dialog (D-54, D-62).

Pattern: the destructive action navigates to a confirmation page (or reveals an inline
confirmation panel) containing:

```
┌──────────────────────────────────────────────┐
│  Cancel this booking?              (heading) │
│                                              │
│  Tue 24 Nov, 14:00–14:30 with Alice          │  ← summary of what will be affected
│  Alice <alice@example.com>                   │
│                                              │
│  This will cancel the booking and notify     │
│  the attendee. This cannot be undone.        │
│                                              │
│  [ Yes, cancel booking ]  [ Keep booking ]   │  ← danger btn + soft btn
│  (POST form, CSRF token)  (back link)        │
└──────────────────────────────────────────────┘
```

- The confirm button uses `.btn` with `--danger` background override (`.btn-danger`),
  text `Yes, cancel booking` / `Yes, delete` — never just `Confirm` or `OK`.
- The cancel button is `.btn-soft` or a plain link: `Keep booking` / `Cancel`.
- Deleting a calendar does **not** rewrite historical booking calendar pointers (D-57) —
  confirmation copy says: `Past bookings will keep their original calendar reference.`
- Cancelling a booking reuses the existing cancellation service/outbox path (D-59) —
  the UI only triggers the POST; it never directly updates status.

---

## Responsive Behavior

| Breakpoint | Behavior |
|------------|----------|
| <640px (mobile) | Single column, `.container` padding `--sp-md`. Nav = horizontal scroll row. Tables stack or scroll horizontally. Forms full-width. Cards `--sp-md` padding. |
| ≥640px | Same single column (no sidebar — consistent with Phase 1). `.container` max-width widens to 800px for dashboard only (`.dashboard .container { max-width: 800px }`). Card padding `--sp-lg`. Tables full visible. |
| ≥1024px | Unchanged from 640px layout — no multi-column dashboard grid. Single column keeps the design consistent and lean. |

Dark mode: fully supported via existing `prefers-color-scheme: dark` token overrides —
all new classes use tokens only, no hardcoded colors.

---

## Accessibility Contract

- All interactive elements are real `<a>`/`<button>`/`<input>`/`<select>`/`<textarea>` — no div-clicks.
- `:focus-visible` ring (`--focus-ring`) on all interactive elements — inherited from existing CSS.
- Nav: `<nav aria-label="Dashboard">`; current page `aria-current="page"`.
- Tables: `<th scope="col">` on all headers; caption or `aria-label` describing the table.
- Forms: every input has `<label for>`; errors linked via `aria-describedby`; form-level
  errors use `role="alert"`; success messages use `role="status"`.
- Status badges: text always present, never color-only.
- Destructive confirmation: focus moves to the confirmation heading (`tabindex="-1"`) on page load.
- Login password field: `autocomplete="current-password"`; no `autofocus` (avoids mobile keyboard popup).
- Works with JS disabled: all forms are plain POST forms; htmx is optional enhancement only.
  Dashboard lists and forms work as full-page SSR without any htmx attributes.
- htmx enhancement (optional): inline edit/save can swap fragments with `aria-live="polite"`
  on the target region, same pattern as the public slots panel. Not required for core function.
- Touch targets ≥44×44px on mobile (buttons and links have `--sp-sm` vertical padding minimum).

---

## Copywriting Contract

Tone: concise, plain, host-facing, second person where addressing the host. English only (D-62).

| Element | Copy |
|---------|------|
| Dashboard title | `Dashboard` (page title: `Dashboard · Bookie`) |
| Nav labels | `Event types` · `Availability` · `Bookings` · `Calendars` · `Email templates` · `Troubleshoot` |
| Logout | `Log out` (POST button) |
| Login heading | `Bookie admin` |
| Login field | `Password` |
| Login CTA | `Log in` |
| Login error | `That password doesn't look right. Try again.` |
| Session expired notice | `Your session expired. Please log in again.` |
| Primary save | `Save` / `Save changes` |
| Primary add | `Add event type` / `Add calendar` / `Add rule` |
| Test connection | `Test connection` |
| Edit | `Edit` |
| Delete | `Delete` |
| Cancel booking action | `Cancel booking` |
| Destructive confirm | `Yes, cancel booking` / `Yes, delete` |
| Destructive cancel | `Keep booking` / `Cancel` |
| Empty state pattern | Heading + one sentence + next-action button/link |
| Calendar password helper | `Leave blank to keep the current password.` |
| CSRF field | Hidden input only — never visible copy |

---

## Registry Safety

| Registry | Blocks Used | Safety Gate |
|----------|-------------|-------------|
| shadcn official | none — not applicable | not required |
| third-party | none — htmx already vendored, no new assets | n/a |

No external components, no CDN, no webfonts, no JS framework (D-61).

---

## Out of Scope for this contract

- SSO, MFA, multiple users/tenants, password reset email (D-51, deferred).
- Recurring meetings, native Google/Microsoft calendar APIs, payments (deferred).
- A new public booking flow — public pages are unchanged (Phase 1 UI-SPEC remains authoritative).
- i18n, dark-mode toggle (system preference only), custom theming beyond the existing accent config.

---

## Checker Sign-Off

- [ ] Dimension 1 Copywriting: PASS
- [ ] Dimension 2 Visuals: PASS
- [ ] Dimension 3 Color: PASS
- [ ] Dimension 4 Typography: PASS
- [ ] Dimension 5 Spacing: PASS
- [ ] Dimension 6 Registry Safety: PASS

**Approval:** pending

---
*Created 2026-12-18 for Phase 6 from 06-CONTEXT.md (D-51 through D-65), extending the
Phase 1 UI design system (01-UI-SPEC.md). All new visual decisions are additive and reuse
existing CSS tokens. Researcher defaults are flagged inline; all are overridable.*
