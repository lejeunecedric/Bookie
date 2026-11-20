# Feature Research

**Domain:** Self-hosted meeting scheduling (Calendly alternative, CalDAV-only, single host)
**Researched:** 2026-11-20
**Confidence:** HIGH (competitor feature sets from vendor docs, 2026 comparisons, and direct CalDAV interop reports)

## Feature Landscape

The 2026 market splits into two tiers: **SaaS scheduling platforms** (Calendly, SavvyCal, Zcal) whose growth is now all team/sales features — round-robin, routing forms, CRM sync, payments, AI notetakers — and **self-hosted schedulers** (Cal.diy, calrs, OpenCalendar, CloudMeet) where the booking core is essentially commoditized. Notable 2026 shift: **Cal.com went closed-source in April 2026**; its MIT community edition lives on as **Cal.diy** ("use at your own risk", no team/workflow features). This validates Bookie's niche: a trustworthy, low-maintenance, single-binary scheduler. The closest direct competitor is **calrs** (Rust, single binary + SQLite/WAL, CalDAV read/write-back, round-robin, OIDC) — Bookie must win on simplicity and CalDAV interop quality, not feature count.

### Table Stakes (Users Expect These)

Features users assume exist. Missing these = product feels incomplete.

| Feature | Why Expected | Complexity | Notes |
|---------|--------------|------------|-------|
| Public booking page with slot picker | The entire product concept; every competitor has it | MEDIUM | Month/week/day grid; must be fast and mobile-responsive; timezone auto-detect of visitor |
| Event types (multiple, per-event rules) | Calendly's core concept: duration, buffer, min notice, booking window, custom hours per type | MEDIUM | CloudMeet benchmark: per-event buffer / minimum-notice / booking-window / custom weekly hours |
| Availability engine (rules ∩ real calendar) | "Layer buffers, limits, conflict-checking on real calendar availability" is Calendly's #1 selling point vs plain calendar sharing | HIGH | Free/busy = weekly hours ∩ date overrides ∩ CalDAV busy blocks ∩ buffers ∩ min notice ∩ booking window ∩ daily limits |
| CalDAV busy/free reading | Users expect existing events to block slots; the whole reason Bookie is CalDAV-first | HIGH | Use `calendar-query` REPORT + client-side RRULE expansion, NOT `free-busy-query` (broken on iCloud — returns 400). Respect TRANSP, STATUS:CANCELLED, RECURRENCE-ID overrides |
| Write booked event to host calendar | Booking must appear on the real calendar (two-way feel) | MEDIUM | PUT with ETag/If-Match discipline; delete on cancel; update in place on reschedule |
| Double-booking prevention | A page that offers a clashing slot is broken; users judge instantly | HIGH | Transactional slot check at confirm time + fresh CalDAV re-check; **fail closed** — if the calendar can't be read, offer no slots rather than risky ones |
| Timezone correctness | Visitors and host span timezones; DST bugs destroy trust | HIGH | Store UTC, render in visitor tz, compute working hours on host wall clock (DST transitions: the spring-forward hour must yield no slots); parse VTIMEZONE blocks, don't skip them |
| Confirmation / cancellation emails | Universal expectation; must include .ics invite attachment for one-click calendar add | MEDIUM | Plain SMTP; customizable templates (CloudMeet benchmark) |
| Reschedule + cancel via tokenized links | Every competitor: self-service links in every email, no login for invitees | MEDIUM | Signed, booking-scoped tokens; reschedule = re-run availability check + update CalDAV event in place + notify both sides |
| Reminder emails | Calendly puts reminders behind a paywall — free reminders are a wedge; needed to cut no-shows | LOW | Scheduler loop scanning upcoming bookings; configurable lead times (e.g. 24h + 1h) |
| Host admin dashboard | Manage event types, availability, calendars, email templates, profile | MEDIUM | Single admin login (password from config per PROJECT.md) |
| Minimum notice + booking window | Default Calendly behavior: ≥4h notice, ≤60 days ahead — users expect to tune both | LOW | Per event type |
| Buffers before/after meetings | Standard anti-back-to-back control | LOW | Per event type; interacts with busy-block merging |
| Date overrides / out-of-office | Vacation blocking is the first thing every host tries | LOW | Date-range overrides on top of weekly hours |
| Booking form fields | Name, email, notes; custom questions per event type (Calendly, Cal.diy) | LOW | Validation + spam protection (see anti-features re: CAPTCHA) |
| Video link options | Jitsi/Meet/Teams/custom URL expected; Bookie uses configurable URLs, no API-created meetings | LOW | Per-event-type default + optional invitee choice |
| Health endpoint | Self-hosters (systemd, Docker, uptime monitors) expect `/healthz`; even OpenCalendar ships it | LOW | Trivial; also check SQLite writability |
| Booking management list | Host needs upcoming/past bookings, cancel/modify, and email resending | MEDIUM | Dashboard view over the bookings table |

### Differentiators (Competitive Advantage)

Features that set the product apart. Not required, but valuable.

| Feature | Value Proposition | Complexity | Notes |
|---------|-------------------|------------|-------|
| Single static binary + SQLite deploy | "Copy one file, run anywhere" — beats Cal.diy (Docker+Postgres), OpenCalendar (Docker+Postgres), CloudMeet (Cloudflare-only). Pi-class friendly | MEDIUM | The deploy story IS the marketing. calrs is the only close peer here |
| CalDAV interop quality (iCloud/Fastmail/Nextcloud/Radicale/iCal-server matrix) | Most tools say "CalDAV" and break on iCloud. Documented per-provider behavior + a test matrix is real trust | HIGH | iCloud: ~1 req/s undocumented rate limit, no push (poll), free-busy-query broken, VTIMEZONE blocks back to 1883. Google CalDAV deprecation risk. Interop table = differentiator |
| Self-host privacy posture | No telemetry, no license keys, no phone-home — explicit contrast to SaaS and to Cal.diy's "use at your own risk" | LOW | Cal.diy's own docs warn against production use; Bookie can position as the production-grade minimal option |
| CalDAV sync cache + on-demand refresh | calrs pattern: cache events locally, refresh if stale (>5 min) on page load with RFC 4791 time-range filter — fast pages AND fresh availability, and survives CalDAV provider downtime | MEDIUM | SQLite cache table; avoids hammering iCloud on every page view (rate limits) |
| Availability troubleshooter | OpenCalendar/calrs both ship "why is this slot unavailable?" explanations — huge support-ticket-killer and debugging aid | MEDIUM | Each rejected slot carries a reason code (buffer, busy, min-notice, outside hours, outside window) |
| Email template editor with live preview | CloudMeet benchmark; self-hosters want their own branding without editing source | LOW | Variable interpolation (name, link, time in both timezones) |
| ICS feed (read-only) as a secondary calendar source | Covers providers where CalDAV write is flaky (iCloud app-password revocations); read-only busy from any public ICS URL | LOW | Cal.diy/OpenCalendar both support ICS feeds; cheap and broad |
| Single sign-on via OIDC (deferred) | Self-host homelab crowd runs Keycloak/Authentik; calrs already ships it | MEDIUM | Deferred per PROJECT.md — password from config for v1 |
| Webhooks / REST API for bookings | Automation-minded self-hosters (n8n is the ecosystem lingua franca) | MEDIUM | Signed webhooks with retry; calrs/OpenCalendar both have them |
| Per-provider interop docs + status FAQ | Truto-style provider matrix (auth, free/busy, RRULE support, rate limits) builds outsized credibility for a CalDAV-first tool | LOW | Content, not code — but only credible once tested |

### Anti-Features (Commonly Requested, Often Problematic)

Features that seem good but create problems.

| Feature | Why Requested | Why Problematic | Alternative |
|---------|---------------|-----------------|-------------|
| Recurring meeting series (RRULE bookings) | Top request in every comparison; Cal.diy/Calendly have it | Already out of scope in PROJECT.md: occurrence tracking, exception overrides, per-occurrence reschedule/cancel, CalDAV RECURRENCE-ID handling is a complexity sink (CloudMeet deliberately omits) | Single bookings; host shares a standing link — invitee re-books each week |
| Team scheduling (round-robin / collective) | Calendly's Teams money-maker; asked by anyone comparing feature tables | Breaks single-host model at every layer: auth, data model, CalDAV credentials per member, credential handling | One host per instance; multiple instances if needed |
| Multi-tenancy / organizations | "Can I run it for my whole company?" | Doubles auth, isolation, and support surface; contradicts the simplicity pitch | Single admin instance; deploy one per person/team |
| Payments (Stripe/PayPal deposits) | Calendly charges for it; consultants ask | PCI-adjacent scope, webhook reconciliation, refund/reschedule interaction, currency edge cases — none serve core value | Host collects payment separately; booking link stays free |
| Native Google Calendar / Microsoft Graph APIs | "Google works better natively" | Per-provider OAuth app registration friction; two more sync engines to maintain; CalDAV covers Google/iCloud/Fastmail/Nextcloud/Radicale with one code path (PROJECT.md decision) | CalDAV for everything; ICS feed as read-only fallback |
| Routing forms / lead qualification | Calendly Standard+ flagship | Sales-team feature; requires form builder + conditional logic engine; zero fit with single-host personal scheduling | Per-event-type custom questions cover the useful 10% |
| SMS/WhatsApp reminders | Calendly/Zcal advertise them | Per-region carrier costs, opt-in compliance (TCPA/GDPR), provider accounts — kills "no external services" constraint | Email reminders only; configurable multiple reminders |
| Meeting polls (propose-times voting) | Zcal's signature; SavvyCal has it | Second booking paradigm (propose/vote/confirm) with its own state machine, roughly doubling the availability engine | Out of scope; revisit only with real demand |
| Calendar two-way sync (host edits propagate to bookings) | "If I move the meeting on my calendar, the booking should follow" | Conflict resolution hell, provider webhooks don't exist on CalDAV (poll-only), ambiguity about source of truth (coss.com documents exactly this mess) | Bookie stays record of booking; host cancels/reschedules through Bookie; external-conflict detection is best-effort |
| CRM / Zapier / 100-app integrations | Calendly's moat | Infinite maintenance; each integration is an OAuth + schema to babysit | Webhooks + REST API let users glue whatever they want |
| Native mobile apps | Calendly has iOS/Android | Booking pages are responsive web; apps add store review + push infra for nothing | Mobile-responsive pages, PWA meta tags at most |
| AI scheduling assistant / notetaker | 2026 buzzword; Calendly ships Callie/Notetaker | No fit with single-binary, no-external-services constraint; inference cost and privacy contradiction | None — privacy is the counter-position |
| CAPTCHA services (hCaptcha/reCAPTCHA) | Booking pages get spam | External service dependency; self-hosters hate Google calls. calrs ships self-hosted Cap instead | Rate limiting + honeypot field for v1; optional self-hosted CAPTCHA later |

## Feature Dependencies

```
[Public booking page]
    └──requires──> [Availability engine]
                        └──requires──> [CalDAV busy/free read + cache]
                        └──requires──> [Weekly hours + date overrides]
                        └──requires──> [Timezone correctness (DST-safe slot grid)]

[Booking confirmation (write to calendar)]
    └──requires──> [Double-booking prevention: transactional slot check + CalDAV re-check]
    └──requires──> [CalDAV write-back (PUT w/ ETag)]
    └──requires──> [SMTP email pipeline]

[Reschedule / cancel self-service]
    └──requires──> [Tokenized signed links]          (tokens must exist before emails can offer self-service)
    └──requires──> [Booking confirmation]            (there must be a CalDAV event to update/delete)

[Reminder emails]
    └──requires──> [In-process scheduler loop]       (same loop can drive cache refresh + stale-sync)
    └──requires──> [SMTP email pipeline]

[Admin dashboard]
    └──requires──> [Admin auth (config password + session)]
    └──enhances──> [Event types / availability config] (config must exist as data model first)

[Availability troubleshooter] ──enhances──> [Availability engine]
    (needs slot evaluation to return structured reasons, not just booleans — design in from day one)

[CalDAV sync cache] ──conflicts──> [always-fresh live query]
    (pick one model early: cached-with-staleness-policy vs live-per-pageview; mixing them causes stale-slot bugs)

[Email template editor] ──requires──> [SMTP email pipeline]

[Video link config] ──independent──  (pure string templating; no dependency)
```

### Dependency Notes

- **Availability engine requires CalDAV read + timezone correctness:** slots are (weekly hours ∩ overrides) minus (CalDAV busy ∪ buffers), computed on the host's wall clock. Getting DST transitions wrong (spring-forward hour, all-day events in unknown zones) corrupts everything downstream.
- **Double-booking prevention requires transactional check:** the slot shown is not the slot booked — minutes can pass between page load and confirm. The confirm handler must re-check inside a SQLite transaction AND re-fetch/consult fresh CalDAV data, then fail closed if the calendar is unreachable.
- **Reschedule requires tokenized links:** self-service reschedule/cancel is only possible because emails carry signed per-booking tokens; design the token scheme (HMAC, expiry, single-use vs reusable) before building email templates, since templates embed the links.
- **Reminders require the scheduler loop:** an in-process timer (tokio interval) scanning due reminders; this same loop is the natural home for CalDAV cache refresh and stale-sync, so build the loop once, early.
- **Troubleshooter shapes the engine:** if slot evaluation returns only `bool`, retrofitting "why not this slot?" is a rewrite. Make the engine return reason codes from the start (cheap now, expensive later).
- **Cache vs live conflicts:** live-per-pageview CalDAV queries hit iCloud's ~1 req/s limit and make page load latency provider-dependent. Choose the cache + staleness-refresh model (calrs pattern) and commit.

## MVP Definition

### Launch With (v1)

Minimum viable product — what's needed to validate the concept.

- [ ] Public booking page (slot picker, tz auto-detect, mobile-responsive) — the product
- [ ] Event types with per-event duration, buffer, min notice, booking window, custom hours — CloudMeet parity, the config model everything else reads
- [ ] Global weekly availability + timezone + date overrides
- [ ] CalDAV busy/free read (calendar-query + expansion, TRANSP/STATUS handling) with local cache + stale refresh
- [ ] CalDAV write-back of booked events (create/cancel/update-in-place, ETag discipline)
- [ ] Double-booking prevention (transactional re-check + fail-closed on calendar unreadable)
- [ ] Booking form: name, email, notes, video-link choice (configurable URLs)
- [ ] Confirmation + cancellation emails over SMTP with .ics attachment, customizable templates
- [ ] Tokenized reschedule/cancel links (reschedule re-checks availability, updates CalDAV event)
- [ ] Reminder emails (scheduler loop, configurable lead times)
- [ ] Admin dashboard: event types, availability, calendars, emails, profile; single admin login
- [ ] Single static binary + SQLite; health endpoint; systemd + container deploy docs
- [ ] Availability troubleshooter reason codes (cheap if designed-in; strong differentiator)

### Add After Validation (v1.x)

- [ ] ICS read-only feed support — trigger: users on providers where CalDAV write is flaky (iCloud app-password revocations)
- [ ] Email template live preview + more variables — trigger: template editing friction reported
- [ ] Webhooks (booking created/cancelled/rescheduled, signed + retry) — trigger: n8n/automation requests
- [ ] Daily booking limits + clustered meetings — trigger: hosts over-booked
- [ ] Single-use / private (hashed-URL) links — trigger: sharing links beyond intended audience
- [ ] Self-hosted CAPTCHA option + spam hardening — trigger: spam bookings appear
- [ ] Per-provider interop status docs — trigger: first batch of "doesn't work with X" issues
- [ ] REST API (bookings CRUD) — trigger: webhook users want pull too

### Future Consideration (v2+)

- [ ] OIDC SSO — deferred by PROJECT.md decision; homelab demand is the trigger
- [ ] Recurring bookings — revisit only after v1 validation (PROJECT.md); largest complexity sink in the domain
- [ ] Multiple calendars per host with per-event-type read/write calendar selection — calrs has it; add when single-calendar model shows strain
- [ ] Calendar overlay for invitees (SavvyCal signature feature) — requires invitee-side calendar connection; big scope, real UX payoff
- [ ] Preferred/ranked availability — nice-to-have ranking on top of engine
- [ ] i18n booking pages — after engine stability; SavvyCal/Zcal ship 30+ languages
- [ ] Out-of-office auto-detection from calendar OOO events — convenience once cache layer is solid

## Feature Prioritization Matrix

| Feature | User Value | Implementation Cost | Priority |
|---------|------------|---------------------|----------|
| Booking page + slot picker | HIGH | MEDIUM | P1 |
| Availability engine (rules + tz) | HIGH | HIGH | P1 |
| CalDAV busy/free read + cache | HIGH | HIGH | P1 |
| CalDAV write-back | HIGH | MEDIUM | P1 |
| Double-booking prevention | HIGH | MEDIUM | P1 |
| Event types with per-event rules | HIGH | MEDIUM | P1 |
| Confirmation/cancel emails + .ics | HIGH | MEDIUM | P1 |
| Reschedule/cancel tokenized links | HIGH | MEDIUM | P1 |
| Reminders (scheduler loop) | MEDIUM | LOW | P1 |
| Admin dashboard + auth | HIGH | MEDIUM | P1 |
| Single binary + SQLite + health endpoint | HIGH | LOW | P1 |
| Video URL config | MEDIUM | LOW | P1 |
| Availability troubleshooter | MEDIUM | LOW (if designed-in) | P1 |
| Date overrides / OOO | MEDIUM | LOW | P1 |
| Email template editor | MEDIUM | LOW | P2 |
| ICS read-only feeds | MEDIUM | LOW | P2 |
| Webhooks + API | MEDIUM | MEDIUM | P2 |
| Daily limits / clustering | MEDIUM | LOW | P2 |
| Single-use private links | LOW | LOW | P2 |
| OIDC SSO | MEDIUM | MEDIUM | P3 |
| Multi-calendar per host | MEDIUM | MEDIUM | P3 |
| Recurring bookings | MEDIUM | HIGH | P3 |
| Invitee calendar overlay | MEDIUM | HIGH | P3 |
| Payments, teams, routing, SMS, polls | — (anti-features) | — | Won't do |

**Priority key:**
- P1: Must have for launch
- P2: Should have, add when possible
- P3: Nice to have, future consideration

## Competitor Feature Analysis

| Feature | Calendly (SaaS 2026) | Cal.diy / calrs (self-hosted) | Our Approach |
|---------|----------------------|-------------------------------|--------------|
| Calendar integration | Google/Outlook/iCloud native APIs, up to 6 calendars | Cal.diy: Google/MS/CalDAV(Beta)/ICS; calrs: CalDAV + Google OAuth + MS Graph | CalDAV only, one code path, interop-hardened; ICS feed v1.x |
| Event types + rules | Buffers, min notice (4h default), 60-day window, daily limits, date ranges | Event types, buffers, min notice, horizons, overrides | CloudMeet-parity per-event rules (buffer/min-notice/window/custom hours) + global weekly hours |
| Team scheduling | Round-robin, collective, routing forms (Teams tier) | Cal.diy: team features stripped; calrs: round-robin + collective | None — single host is the product |
| Recurring meetings | Yes (paid tiers) | Cal.diy: yes; calrs: yes | No (v1) — deliberate, documented |
| Reminders/workflows | Email + SMS workflows (paid) | Cal.diy: workflows stripped; calrs: email + SMS via Twilio | Email reminders, multiple lead times, free forever |
| Reschedule/cancel | Self-service tokenized links | Both have it | Tokenized links, reschedule updates CalDAV event in place |
| Video | Zoom/Meet/Teams native (API-created links) | Cal Video/Zoom/Jitsi/custom | Configurable URL templates only — no API meetings |
| Payments | Stripe/PayPal (Standard+) | Cal.diy: Stripe/PayPal | None — anti-feature |
| Deploy | SaaS only | Cal.diy: Docker+Postgres ("use at your own risk"); calrs: single binary+SQLite | Single static binary + SQLite; Pi-class; the core pitch |
| Troubleshooter / debuggability | None | OpenCalendar + calrs ship "why unavailable" explainers | Reason-coded availability from day one |
| Auth | SSO/SAML enterprise | calrs: OIDC + Argon2 + AES-256-GCM credential encryption | Config password v1; OIDC later; encrypt CalDAV creds at rest |
| Embeds/API | Widget, API, 150+ integrations | Cal.diy: embeds + API v2; calrs: webhooks + CLI | Webhooks + API v1.x; embed button v2 consideration |

## Sources

- Calendly feature/pricing surveys: knock-ai.com Calendly Review 2026; softwarecompare.net/tool/calendly; zcal.co/blog/what-is-calendly (2026); techshark.io/tools/calendly; digi-tools.info Calendly overview (event-type defaults: 60-day window, 4h notice, buffers, limits)
- Cal.com / Cal.diy: cal.com blog "On-Premise Scheduling Software" (2026, incl. April 2026 closed-source announcement + CalDAV Beta status); cal.diy self-hosting docs feature matrix
- Zcal: koalendar.com zcal-vs-calendly (2026); tomba.io Calendly vs Zcal; findalternative.to compare
- SavvyCal: savvycal.com/features; appterly.com/tools/savvycal; gtmlabz.io/tools/savvycal (overlay); zeeg.me SavvyCal pricing 2026 (ranked availability, polls, limits)
- Self-hosted peers: github.com/olivierlambert/calrs (Rust single-binary CalDAV scheduler — closest competitor); github.com/kudretyilmazz/opencalendar (AGPL, Docker+Postgres, troubleshooter); github.com/dennisklappe/CloudMeet (feature reference per PROJECT.md)
- CalDAV interop: dev.to "Finding a free slot across Google, Outlook and iCloud" (calendar-query over free-busy-query, RRULE expansion, DST wall-clock slot grids, fail-closed); truto.one Apple Calendar support FAQ (iCloud ~1 req/s, partial free/busy, VTIMEZONE parsing); github.com/cjarnesen/icloud-caldav-freebusy (free-busy-query REPORT → HTTP 400 on iCloud, July 2026; TRANSP semantics; RECURRENCE-ID); coss.com scheduling calendars docs (external-conflict model, fail-closed policy, 400-day read horizon)
- PROJECT.md (Bookie scope, constraints, out-of-scope decisions)

---
*Feature research for: self-hosted CalDAV meeting scheduler (Bookie)*
*Researched: 2026-11-20*
