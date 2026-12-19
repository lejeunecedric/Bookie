# Bookie admin UI polish (261219-29a)

Apply Impeccable's product register to all nine server-rendered admin views. Build an admin-only shell and CSS with cohesive navigation, clear hierarchy, usable responsive forms and tables, readable states, and a distinct login page. Leave public booking UI and authenticated behavior unchanged.

Authenticated pages must share a visible hamburger menu at mobile widths. Use a labeled keyboard-accessible disclosure that works without JavaScript, links to the dashboard and all six admin destinations, and marks the current page. Keep desktop navigation visible and do not show admin navigation on the login screen. Verify open/close at phone width and follow a link to another admin page.

Vibe implements and critiques the work. Verify full Rust gates and real desktop/mobile browser rendering; check admin links, asset embedding, forms and the public CSS boundary. Keep pre-existing dashboard changes intact. No commit, push or release in this task.

## Direction (Impeccable, Operate mode)

Editorial scheduling workspace: confident typography on the system stack (no
webfonts), strong alignment and spacing rhythm, careful low-noise surfaces
(hairline rules, flat panels, no shadows-as-decoration), the project accent
(`[server] accent_color`, D-06 inline block) used sparingly for active state,
primary actions and focus, full light/dark contrast, clean mobile layouts, no
generic dashboard decoration (no metric heroes, no card grids, no sparklines).
Reference: Impeccable SKILL.md + reference/craft-floor.md, polish.md,
critique.md, audit.md (read as design reference only; no scripts run).

## Implementation plan

1. **Tests first (RED)** — new `tests/admin_shell.rs`:
   - CSS isolation: admin pages load `/static/css/admin.css` and never
     `app.css`/htmx; public booking page loads `app.css` and never
     `admin.css`; `/static/css/admin.css` served as a third fixed route
     (TM-P1-04 exact-key contract), 404 for unknown keys.
   - Navigation/current page: every authenticated page renders the shell nav
     (desktop bar + mobile disclosure) linking dashboard + all six sections,
     with `aria-current="page"` on exactly its own section; login page renders
     the shell without authenticated nav or logout.
   - Authenticated behavior: unauthenticated admin GET redirects to
     `/admin/login`, which renders the admin shell; cancel-confirmation page
     marks Bookings current and keeps its form contract.
   - Extend `tests/ui_contract.rs` fixed-route test and `src/http/assets.rs`
     unit test for the third asset.
2. **Shell** — `templates/admin/base.html` (extends target for all nine admin
   views; public `templates/base.html` untouched): skip link, sticky masthead
   with authored-SVG brand mark, logout form (CSRF hidden input) when
   authenticated, desktop nav bar, mobile `<details>`/`<summary>` hamburger
   disclosure (native keyboard access, no JS), `nav_active` driven
   `aria-current="page"`, main landmark, footer. Shared link list in
   `templates/admin/nav_links.html` via `{% include %}` (no duplicated
   markup). Shell requires `accent_css`, `csrf_token`, `nav_active` on every
   admin view struct — added in the nine handlers (login gets empty
   `csrf_token` so nav/logout stay hidden).
3. **Stylesheet** — `static/css/admin.css`, embedded via the existing
   rust-embed `static/` snapshot, served at the new fixed route
   `/static/css/admin.css` (`src/http/assets.rs`, `src/http/mod.rs`). Every
   rule scoped under the `.admin` body class. Tokens `--adm-*` plus the D-06
   `--accent*` inline block; dark overrides via `prefers-color-scheme`.
4. **Nine views** — re-extend `admin/base.html`, keep every form
   name/action/method, CSRF hidden input, option value, test-important string
   (`Invalid password. Try again.`, `No bookings yet.`, `No calendars
   connected`, `Cancel booking`, `Open slots` conditional, `data-reason-code`,
   `value="monday"` etc.), no `|safe`, English copy, no fake metrics.
   - dashboard: editorial contents list (name + truthful description), no
     metric cards.
   - event_types/availability/calendars/templates: fieldset-grouped dense
     forms, responsive field grids, per-row rule forms, table containment
     (`.admin-table-wrap` overflow-x), danger zones for deletes.
   - bookings: status badges, sync-state colors, contained table, empty state.
   - troubleshoot: inline check form, reason-code panel, diagnostic status
     card, conditional slots list.
   - login: narrow centered panel, error alert, no nav.
   - booking_cancel_confirm: destructive-action panel with booking summary.
5. **Gates** — `cargo fmt --check`, `cargo clippy --all-targets -- -D
   warnings`, `cargo test` (full suite; report genuine counts).
6. **Browser verification** — throwaway config + temp DB on a distinct port
   (never `.bookie-z2mini-demo.toml`, never the running LAN demo, test-only
   password), real server output fetched with curl, rendered with headless
   Firefox at 1280px and 390px (menu closed and, via a test-only fixture copy
   with `open`, menu open), screenshots critiqued against craft-floor and
   fixed. No real credentials anywhere.
7. **Critique pass** — self-review against craft-floor Refuse list and
   polish.md triage; fix findings; report remaining gaps honestly.

## Constraints

- Do not revert the uncommitted dashboard navigation / troubleshoot fixes;
  the shell supersedes the dashboard's inline nav while keeping every link
  and the passing test.
- Do not touch credentials, `.bookie-z2mini-demo.toml`; no commit, push,
  publish, or LAN demo restart.
- Preserve route behavior, form contracts, CSRF, askama auto-escaping, HX
  hooks (public), and all public booking/email UI.
- No external fonts, CDNs, frameworks, or runtime dependencies.
