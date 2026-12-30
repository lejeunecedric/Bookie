# Requirements: Bookie

**Defined:** 2026-11-20
**Core Value:** A visitor can book a real slot that respects the host's actual calendar (via CalDAV) and availability rules, and the event appears on the host's calendar — deployed by copying one binary to any machine.

> Note: AUTH/structure gates D2–D3 below were applied as orchestrator-recommended defaults after a clarify timeout (2026-11-20); user may override.

> Convention issues GitHub ↔ GSD (2026-12-29) : chaque issue est intégrée ici avec un ou plusieurs identifiants REQ référençant `issue #N`, puis dans `ROADMAP.md` (phase — décimale pour une insertion urgente — ou lot quick) ; le `CONTEXT.md` de la phase reprend le corps de l'issue et les décisions ouvertes ; les PR ferment l'issue avec `Closes #N`.

## v1 Requirements

### Auth & Admin (AUTH)

- [x] **AUTH-01**: Host can log into the dashboard with the admin password from config (argon2 hash)
- [x] **AUTH-02**: Sessions are secure — hardened cookie flags, login rate limiting, logout invalidates session

### Event Types & Availability (AVAIL)

- [x] **AVAIL-01**: Host can create multiple event types (slug, title, duration, description, video link: Jitsi / Google Meet / Microsoft Teams / custom URL)
- [x] **AVAIL-02**: Host can set per-event-type rules: buffer before/after, minimum notice, booking window, custom weekly hours
- [x] **AVAIL-03**: Host can set global weekly availability and timezone
- [x] **AVAIL-04**: Host can set date overrides (blocked days or special hours)
- [x] **AVAIL-05**: Host can enable the first-class kmeet video preset per event type: a zero-API room URL (https://{kmeet_host}/bookie-{slug}-{code}, 8-char alphanumeric code) is generated at booking time with a global configurable host (default kmeet.infomaniak.com); no API calls — rooms materialize lazily on join
- [x] **AVAIL-06** (issue #2) : Les règles hebdomadaires et les blocages créés ou modifiés dans l'administration survivent aux redémarrages selon une politique de propriété des données validée (admin vs fichier de configuration) — aucune suppression silencieuse par les seeders au démarrage, y compris pour les lignes existantes dont l'origine est inconnue (migration documentée). **Décision D1 (2026-12-29) : l'administration prime sur la configuration.**
- [x] **AVAIL-07** (issue #2) : Un blocage global empêche l'affichage **et** la réservation de créneaux, y compris en présence d'une exception personnalisée par événement, selon des règles de priorité validées pour toutes les combinaisons d'exceptions globales et par événement (blocages et horaires personnalisés). **Décision D3 (2026-12-29) : `blocked` prime sur `custom` (tout scope), puis à kind égal l'exception d'événement prime sur la globale.**
- [x] **AVAIL-08** (issue #2) : « Hériter des horaires globaux » et « aucun créneau disponible » sont deux états distincts, vérifiés à l'affichage **et** à la soumission d'une réservation ; pour les événements existants sans règle propre, conserver l'héritage est une proposition à valider, pas une décision acquise. **Décision D2 (2026-12-29) : l'héritage des horaires globaux est conservé pour un événement sans règle propre.**
- [x] **AVAIL-09** (issue #2) : Enregistrer une semaine existante ne modifie pas silencieusement des horaires hétérogènes selon le jour et ne supprime pas de plages multiples.
- [x] **AVAIL-10** (issue #2) : Les exceptions antérieures à la migration 0013 (sans `block_id`) restent visibles et gérables dans l'administration, sans perte de données ; les horaires personnalisés (`kind = custom`) restent pris en charge.

### Booking (BOOK)

- [x] **BOOK-01**: Visitor can open `/h/{host-slug}/{event-slug}` and see open slots, with visitor timezone auto-detected and a visible manual override
- [x] **BOOK-02**: Visitor can book a slot providing name, email, notes, and optional extra attendees
- [x] **BOOK-03** (completed 2026-12-17): Two visitors can never hold the same slot — DB partial unique index inside the claim transaction is the arbiter (proven by a 20-way parallel booking test asserting exactly one winner)
- [x] **BOOK-04**: Visitor can reschedule a booking via a tokenized link from the confirmation email
- [x] **BOOK-05** (completed 2026-12-17): Booking can be cancelled via tokenized link (visitor) or dashboard (host)
- [x] **BOOK-06**: "No slots" presentation distinguishes calendar-unreachable vs fully-booked vs rules-exclude

### CalDAV (CAL)

- [x] **CAL-01**: Host can connect a CalDAV account (base URL + username + password/token) with a test button reporting step-level errors (discovery → principal → calendar-home → calendar)
- [x] **CAL-02**: Busy time is read via `calendar-query` REPORT with client-side RRULE expansion (anchored at event DTSTART, honoring EXDATE/RECURRENCE-ID/TRANSP); `free-busy-query` only as opportunistic fast-path
- [x] **CAL-03**: Busy data is cached with TTL and staleness refresh; behavior is fail-closed — an unreachable calendar yields no bookable slots, never stale-open ones
- [x] **CAL-04**: A confirmed booking writes a VEVENT into the host's chosen calendar (TZID-qualified times, organizer, attendees, video link, description)
- [x] **CAL-05**: Reschedule and cancel update or delete the CalDAV event using stored href/etag with verbatim ETag handling (`If-None-Match: *` on create, `If-Match` on update, 412 → re-read-retry)
- [x] **CAL-06**: A failed calendar write keeps the booking confirmed, retries via the durable outbox with backoff, and surfaces a visible dashboard warning; a reconciliation job finds orphan events by `bookie-` UID prefix
- [x] **CAL-07** (révisé 2026-12-29) : Bookie reste CalDAV-only, sans API native Google/Microsoft en v1. Les utilisateurs Google/Microsoft qui veulent l'expérience Bookie complète passent par un bridge CalDAV géré par l'utilisateur ; le README le présente dans « Calendar connection » avant Quick start et renvoie au guide fournisseurs. Le guide conserve le détail Google bridge-only (vdirsyncer/DavX5, pas de XOAUTH2 natif) ; XOAUTH2 natif reste différé en V2-05.

### Time Correctness (TIME)

- [x] **TIME-01**: Bookings are stored as local wall-clock + IANA zone_id (UTC derived, never the reverse)
- [x] **TIME-02**: DST gap/ambiguous local times are excluded from slot generation per written policy, locked by tests covering EU/US transitions and a half-hour-offset zone (Asia/Kolkata)
- [x] **TIME-03**: Slots are computed in the host timezone and displayed in the visitor's timezone

### Email (MAIL)

- [x] **MAIL-01**: Confirmation email with .ics attachment is sent to the visitor
- [x] **MAIL-02**: Cancellation and reschedule notifications are sent to the affected parties
- [x] **MAIL-03**: Reminder emails (24 h and 1 h before) are sent idempotently — no double-send after process restart
- [x] **MAIL-04** (phase 4) : SMTP était configuré via TOML/env (:587 authenticated submission, rustls) ; chaque type d’e-mail pouvait être activé/désactivé et son template personnalisé. **Phase 8 / D1** : seule la configuration du compte SMTP est supersédée par l’import unique puis le dashboard ; les flags et templates restent en scope.
- [x] **MAIL-05**: All booking-related outbound side effects (email, calendar writes, reminders) go through a durable SQLite outbox with status/attempts/next_retry_at — never inline in a request. **Exception phase 8 / D2 décidée le 2026-12-29** : seul le test SMTP manuel du dashboard peut être synchrone, avec timeout et rate limit ; les e-mails de réservation restent toujours dans l’outbox.
- [ ] **MAIL-06**: Host configures the SMTP sending account (host, port, sender email, username, password) exclusively through the admin dashboard; a test-send button validates delivery. **D1–D5 (2026-12-29)** : import TOML/env unique automatique sans fallback runtime ; password chiffré/write-only avec clé SMTP dédiée, jamais réaffiché ni journalisé ; username, host, port et FROM visibles ; test admin synchrone selon l’exception D2 ; relais privés/LAN sur `allow_private` opt-in avec protection SSRF/DNS rebinding. **2026-12-30 : implémentation/gate verts (685 passed / 0 failed), déploiement staging, import legacy réel et test admin avec réception utilisateur PASS sur instance séparée ; clé/credential et scans sans plaintext observés. Verdict `human_needed` car cleanup/restart de persistance, validations publiques et panic post-commit réel restent ouverts.** Preuves : `.planning/phases/08-smtp-configuration-page-in-admin/VERIFICATION.md`.
- [ ] **MAIL-07**: Booking confirmation emails provide add-to-calendar links for Google Calendar and Microsoft Outlook with the booking details, while retaining the existing .ics option.

### Confirmation UI (CONF)

- [ ] **CONF-01**: Apply an impeccable.style design pass to the public booking confirmation page, preserving its functionality, accessibility, responsive behavior and translations.

### Public Booking UI (PUBUI)

- [ ] **PUBUI-01**: Apply an impeccable.style pass to the public booking page; align the language selector with the booking card's right edge and avoid repetitive host and duration information while preserving important details and functionality.

### Template Messages (TMPL)

- [ ] **TMPL-01**: Render template messages as Markdown with safe HTML output, preserving existing content and template variables; identify the applicable message surfaces during planning.

### Dashboard (DASH)

- [x] **DASH-01**: Host can CRUD event types, availability rules + overrides, calendar connections, and email templates
- [x] **DASH-02**: Host can browse bookings with statuses and calendar-sync warnings
- [x] **DASH-03**: Availability troubleshooter explains "why is this slot/day unavailable" via engine reason codes
- [ ] **DASH-04**: Remove the self-hosted scheduling tagline from the admin footer, retaining the Bookie admin label and applying the change consistently to supported languages.

### Deploy & Ops (DEPLOY)

- [x] **DEPLOY-01**: Ships as a single static binary (x86_64 + aarch64 musl) with embedded SQLite (WAL) that self-migrates at startup — build script + webpki-roots TLS wiring shipped; musl cross-build NOT verified (no musl-gcc in Phase 7 environment)
- [x] **DEPLOY-02**: `FROM scratch` container image with bundled tzdata — Dockerfile shipped; docker build NOT verified (no docker in Phase 7 environment)
- [x] **DEPLOY-03**: `/healthz` distinguishes process-up from calendar-reachable and DB-writable — fully implemented, 9 tests pass
- [x] **DEPLOY-04**: TOML + env config; systemd unit and deploy/backup docs (incl. "DB on local disk — WAL breaks on NFS" warning) — shipped
- [x] **DEPLOY-05**: Reminders/outbox drain run on an in-process scheduler tick; optional external cron via `POST /api/cron/run` gated by a **required** CRON_SECRET

### Security (SEC)

- [x] **SEC-01** (completed 2026-12-17): Reschedule/cancel tokens are ≥128-bit, scoped, expiring, single-use
- [x] **SEC-02**: SSRF guard on admin-supplied CalDAV URLs — private ranges blocked by default with an explicit opt-in flag for LAN calendars
- [x] **SEC-03**: Public booking routes are rate-limited
- [ ] **SEC-04**: CalDAV/SMTP secrets are stored in opaque byte columns, file perms 0600, never logged. **Phase 2 : complete. Phase 8 (2026-12-30)** : preuves automatisées et staging verts ; clé réelle 32 octets observée `root:root 0600` avec credential systemd, scans DB/WAL/SHM/journal/HTML sans password legacy en clair après import et test réel. Capture exhaustive des logs et validations publiques restantes : `human_needed`.

## v2 Requirements (Deferred)

- **V2-01**: OIDC SSO for the dashboard
- **V2-02**: ICS read-only feed of host availability
- **V2-03**: Webhooks + read-only REST API for bookings
- **V2-04**: Multiple calendars per host (per-event-type calendar selection)
- **V2-05**: Google XOAUTH2 native support (revisit CAL-07 bridge decision)
- **V2-06**: i18n — PARTIALLY SHIPPED in v0.2.0 (commit 1b41664): public + admin UI copy in FR/EN/DE/ES; remaining: email templates and some validations/diagnostics (limits documented in `.planning/quick/header-language-selector/VERIFICATION.md`)
- **V2-07**: Encrypted-at-rest credential storage (interim: opaque columns + 0600)

## Out of Scope

- **Recurring meetings (RRULE series)** — CloudMeet's deliberate choice; every booking is a single meeting; largest complexity sink in the domain. Reading *others'* recurrences for busy time is in scope (CAL-02); creating them is not.
- **Native Google Calendar / Microsoft Graph APIs** — CalDAV (+ bridge for Google) covers providers with one code path
- **Payments / paid bookings** — not v1
- **Team scheduling / round-robin** — single host per instance
- **Multi-tenancy / hosted SaaS** — self-hosted software only
- **Mobile apps** — responsive web only
- **SMS reminders, booking polls, AI features** — anti-features per research

## Notes

- **Structure:** Vertical MVP — phases deliver end-to-end user slices; the walking skeleton lands early (binary boots → config → SQLite migrations → a real booking end-to-end, calendar-blind if needed), then CalDAV read, write-back, email, dashboard deepen it. *(default applied after timeout — override possible)*
- **Double-booking arbiter:** partial unique index on `(event_type_id, start_utc) WHERE status IN ('pending','confirmed')`, claimed under `BEGIN IMMEDIATE`.
- **Fail-closed rule** is a product promise, not an implementation detail: a page offering a clashing slot is broken on sight.

## Post-v1.0 quick tasks (shipped on main after Phase 7)

Statuses established 2026-12-29 by direct code inspection and git history of `main@cb49dbe`; the Rust test suite was NOT re-run during that docs-only cleanup.

| Requirement / lot | Description | Status | Evidence |
|-------------------|-------------|--------|----------|
| REQ-HL-01..04 | Language selector in the public header (vertical accessible menu, position opposite the logo, preserves lang/date/tz/token params) | Complete | `quick/header-language-selector/{PLAN,VERIFICATION,SUMMARY}.md`; `templates/slot.html`, `templates/lang_switch.html`, `tests/header_language.rs` (4 tests); shipped v0.2.0 + centering fixes 582c8a4/1574d43 |
| Lot 261225-7k2 | Embedded default email templates visible/reusable in /admin/templates | Complete | `src/email/defaults/`, `default_override_body` (src/email/render.rs:558), `use-default` route (src/http/admin/templates.rs:64), `tests/admin_templates_defaults.rs`; commit 1b41664 |
| REQ-B1 | Error pages' back link functional (no more dead `href="/"`) | Complete | `templates/error_404.html` link-free, `token_rejected.html` via `back_url` (src/http/public.rs:1268); commit 1b41664 |
| REQ-B2 | /slots fragment refreshes selected day chip and clears booking form (htmx OOB) | Complete | `templates/slots_panel.html` (OOB block marked « REQ-B2 »), test `slots_fragment_oob_updates_day_strip_and_clears_booking_panel` (tests/ui_contract.rs:317); commit 1b41664 |
| Lot i18n/branding/auth | i18n FR/EN/DE/ES, logo branding, username auth, booking UI fixes | Complete | commit 1b41664, tag v0.2.0 |
| Lot caldav-secret-protection / ics | Secret rotation/protection (calendar.ics links, CalDAV key file) | Shipped v0.2.1, open points | commits fd5eae6/91724e2, tag v0.2.1; open points in `quick/caldav-secret-protection/VERIFICATION.md` (security review, CI/CD) |
| Lots 261229-* | Footer links to GitHub + centered language selector; removal of confirmation email activation notice | Complete | commits 582c8a4/1574d43/cb49dbe; lot SUMMARYs |
| REQ-A1..A3 | Admin availability redesign: per-day checkboxes + « non disponible » date-range blocks (migration 0013 `block_id`) | Merged via PR#1 (5853b53, 2026-12-29), validated on staging; hardened by Phase 7.1 (PR#5) | `.planning/quick/availability-day-checkboxes-and-date-blocks/{PLAN,SUMMARY}.md`; routes `/admin/availability/weekly/save`, `/admin/availability/blocks`, `/admin/availability/blocks/{id}/delete` |

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| AUTH-01 | Phase 6 | Complete |
| AUTH-02 | Phase 6 | Complete |
| AVAIL-01 | Phase 1 | Complete |
| AVAIL-02 | Phase 2 | Complete |
| AVAIL-03 | Phase 1 | Complete |
| AVAIL-04 | Phase 2 | Complete |
| AVAIL-05 | Phase 999.1 | Complete |
| AVAIL-06 | Phase 7.1 | Complete |
| AVAIL-07 | Phase 7.1 | Complete |
| AVAIL-08 | Phase 7.1 | Complete |
| AVAIL-09 | Phase 7.1 | Complete |
| AVAIL-10 | Phase 7.1 | Complete |
| BOOK-01 | Phase 1 | Complete |
| BOOK-02 | Phase 1 | Complete |
| BOOK-03 | Phase 3 | Complete |
| BOOK-04 | Phase 4 | Complete |
| BOOK-05 | Phase 3 | Complete |
| BOOK-06 | Phase 2 | Complete |
| CAL-01 | Phase 2 | Complete |
| CAL-02 | Phase 2 | Complete |
| CAL-03 | Phase 2 | Complete |
| CAL-04 | Phase 5 | Complete |
| CAL-05 | Phase 5 | Complete |
| CAL-06 | Phase 5 | Complete |
| CAL-07 | Phase 2 | Complete |
| TIME-01 | Phase 1 | Complete |
| TIME-02 | Phase 1 | Complete |
| TIME-03 | Phase 1 | Complete |
| MAIL-01 | Phase 4 | Complete |
| MAIL-02 | Phase 4 | Complete |
| MAIL-03 | Phase 4 | Complete |
| MAIL-04 | Phase 4 | Complete |
| MAIL-05 | Phase 4 | Complete |
| MAIL-06 | Phase 8 | Human needed — real separate-instance import/test-send passed; persistence/public/panic open |
| MAIL-07 | Phase 9 | Planned |
| CONF-01 | Phase 10 | Planned |
| PUBUI-01 | Phase 11 | Planned |
| TMPL-01 | Phase 12 | Planned |
| DASH-01 | Phase 6 | Complete |
| DASH-02 | Phase 6 | Complete |
| DASH-03 | Phase 6 | Complete |
| DASH-04 | Phase 12 | Planned |
| DEPLOY-01 | Phase 7 | Complete* |
| DEPLOY-02 | Phase 7 | Complete* |
| DEPLOY-03 | Phase 7 | Complete |
| DEPLOY-04 | Phase 7 | Complete |
| DEPLOY-05 | Phase 4 | Complete |
| SEC-01 | Phase 3 | Complete |
| SEC-02 | Phase 2 | Complete |
| SEC-03 | Phase 1 | Complete |
| SEC-04 | Phase 2 + 8 | Complete (Phase 2); Human needed (Phase 8) — target key/scans passed, public/log coverage open |

---
*Requirements defined: 2026-11-20*
*Last updated: 2026-12-30 — Phase 8 automated gate green (685 passed / 0 failed), staging deployment and real separate-instance legacy import/admin test-send with user-confirmed receipt passed. Target key root 0600/credential and DB/WAL/SHM/journal/HTML secret scans passed. MAIL-06 remains human_needed for cleanup/restart persistence, public-instance checks and actual post-commit panic; see phase 8 SUMMARY/VERIFICATION and `../docs/STAGING-PHASE8-RUNBOOK.md`. Previous update 2026-12-29 — Phase 8 SMTP discussion: MAIL-04/05/06 aligned with decisions D1–D5 and CONTEXT.md completed; no implementation started. Previous update 2026-12-29 — CAL-07 revised after explicit user decision to keep the new README « Calendar connection » wording: CalDAV-only/no native Google/Microsoft APIs retained, README presentation contract and docs tests aligned; full gate green: fmt OK, clippy `-D warnings` OK, 598 passed / 0 failed. Previous update 2026-12-29 — Phase 7.1 complete (PR#5, Closes #2): AVAIL-06..10 done — D1 bootstrap-only config seeding (migration 0014 `app_meta`), D3 deterministic override merge (`blocked` > `custom`, then event > global), AVAIL-09 per-day hours, AVAIL-10 legacy exceptions; gate 597 passed / 1 pre-existing failure (`google_401_prints_bridge_hint`). Previous update 2026-12-29 — GSD tracking cleanup (lot 261229-gsd-tracking-cleanup, docs only): post-v1.0 section added (REQ-HL/REQ-B/REQ-A + shipped lots), V2-06 annotated (i18n partially shipped in v0.2.0). Previous update 2026-12-19 — Phase 7 complete: DEPLOY-03 (/healthz, 9 tests) + DEPLOY-04 (systemd/docs) fully verified; DEPLOY-01 musl build + DEPLOY-02 docker build NOT verified (no musl-gcc/docker in environment) — full gate 442/0/0*

\* DEPLOY-01/02 marked complete for artifact delivery (build script, Dockerfile, TLS wiring); the musl cross-build and docker build/run were not executed in the Phase 7 environment. See `.planning/phases/07-packaging-deploy-proof/07-VERIFICATION.md` for exact error output.
