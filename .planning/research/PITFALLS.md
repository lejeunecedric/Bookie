# Pitfalls Research

**Domain:** Self-hosted meeting scheduler with CalDAV integration (Calendly alternative)
**Researched:** 2026-11-20
**Confidence:** HIGH (CalDAV interop, timezone/DST, double-booking, email deliverability — all backed by public bug reports, RFCs, and vendor docs); MEDIUM (phase mapping — no roadmap exists yet, phases below are proposed)

> **Phase naming assumption:** no ROADMAP.md exists yet. Phases referenced below are proposed groupings:
> **P1** time model & core domain · **P2** CalDAV client (discovery, read busy/free) · **P3** slot generation + booking engine (double-booking safety) · **P4** CalDAV write + booking saga · **P5** email (confirm/cancel/reminder) · **P6** dashboard/admin/security hardening · **P7** packaging/deployment (static binary, SQLite, container).

## Critical Pitfalls

### Pitfall 1: Storing bookings as fixed UTC instants (or bare offsets) instead of local-time + IANA zone

**What goes wrong:**
The booking is stored as `utc_start` (or worse, `09:00-05:00` with a hardcoded offset). When the host's region changes DST — or a region's rules change outright (Mexico City abolished DST in Oct 2022) — the event "moves" by an hour on the wall clock. Confirmation emails, the calendar write, and the dashboard disagree with each other by an hour. This is the single most-reported bug class in scheduling apps: Cal.com has recurring issues in this family (#23492 Booker sends +1h on Europe/Dublin; #1203 slots offset by hours on self-host; #13491 bookings land as UTC on Synology/Apple Calendar; #225 "Add to calendar" link reinterprets UTC as local).

**Why it happens:**
"Just store everything in UTC" is good advice for *instants* (created_at, token expiry) and terrible for *wall-clock promises*. A booking is a promise made on a place's wall clock: "9:00, Europe/Paris". Developers convert at the wrong layer, or the browser sends a JS `Date` (instant) when the server needed the local wall time + zone.

**How to avoid:**
- Store each booking as `local_start` (naive local datetime) + `zone_id` (IANA name) as the source of truth; keep `utc_start` as a *derived, recomputable* column for sorting/queries.
- Write the VEVENT with `DTSTART;TZID=<host zone>:<local time>` plus a correct VTIMEZONE block — never as a UTC `Z` time — so the event stays at the host's wall time even if tzdata changes (this is also what makes the event render correctly in the host's calendar client).
- Validate every incoming timezone string against the IANA tz database and reject unknown zones at the API boundary (Cal.com #10189: an unsupported zone like `America/Pacific` passed through and hard-crashed the bookings page later).
- Use `chrono` with the system tzdata **or** bundle `chrono-tz`; never hand-roll offsets.

**Warning signs:**
Any `+02:00`-style string persisted in the DB; tests that only run on dates far from DST transitions; a booking flow where the visitor's timezone and host timezone are never both explicit; "Add to calendar" .ics files that contain `Z`-suffixed DTSTART for a host-local appointment.

**Phase to address:**
P1 (time model). Lock it with a test suite that includes both DST transition dates and a cross-zone booking (visitor America/New_York → host Europe/Paris).

---

### Pitfall 2: DST transitions producing nonexistent / ambiguous local times

**What goes wrong:**
On spring-forward night, 02:30 local doesn't exist; on fall-back night, 01:30 local happens twice. If slot generation naively enumerates local times and converts each to UTC, the nonexistent slot either errors (crashing the availability page) or silently shifts; the ambiguous slot appears twice or resolves differently at display time vs. booking time — visitor sees 01:30, gets booked into the other 01:30.

**Why it happens:**
Time libraries pick a disambiguation silently and differently (Temporal "compatible" vs. reject vs. earlier/later). Developers never test across a transition because dev-time test dates rarely straddle one.

**How to avoid:**
- Decide and document a written policy: **reject nonexistent local times with a clear message** (safest for bookings — do not silently shift), and **pick the earlier offset deterministically for ambiguous times** (or exclude ambiguous slots from generation entirely — cleanest for a scheduler).
- Detect nonexistent times by round-trip: convert local→UTC→local; if the wall time differs, it's in the gap.
- Exclude gap/ambiguous slots at generation time so the visitor never sees them.
- Test explicitly: March/October US transitions, March/March EU transitions, a non-DST zone (Asia/Tokyo, America/Phoenix), and a half-hour-offset zone (Asia/Kolkata — Cal.com #1203 reporter was IST +5:30).

**Warning signs:**
Slot lists showing a 25- or 23-hour day; two slots with identical displayed labels on fall-back night; `unwrap()`/panic paths in conversion code; zero tests with dates near `2026-03-08` / `2026-10-25` (US) or `2026-03-29` / `2026-10-25` (EU).

**Phase to address:**
P1 (time model) for the policy + helpers; P3 (slot generation) to apply them.

---

### Pitfall 3: Busy time fetched for the UTC day instead of the host's local day

**What goes wrong:**
The availability query is built as "day D from midnight to midnight" but midnight is computed in UTC (or the server's zone) instead of the host's zone. The query window starts/ends on the *previous/next* calendar day in UTC, so busy events near the day edges are missed or double-counted — the booking page offers a slot that the submit-time conflict check (which uses a different window) then refuses. Cal.com shipped exactly this shape of bug: issue #30195 — the booking page queries a day range whose UTC start is the previous day, so a phantom busy block lands on D−1, the page offers the slot, and submit fails with "No available users found" (16 real booking failures in 30 days on one instance). CloudMeet hit and fixed this class ("busy times fetched for UTC day instead of host local day").

**Why it happens:**
"Start of day" is trivially `date + 00:00` in code, and the zone it lands in depends on the server's local clock — which differs between the dev's laptop, the CI box, and the UTC-configured VPS. The bug is invisible until host zone offset ≠ server zone offset.

**How to avoid:**
- Compute every query window as `host_zone.start_of_day(D)` → `host_zone.end_of_day(D)` converted to UTC instants for the REPORT `time-range`. Never use server-local or UTC midnight.
- Widen the query window by ±1 day (cheap) and filter client-side, so off-by-one window edges can't hide busy events.
- Use the *same* availability function for page display and submit-time conflict check — one code path, no divergence (Cal.com's bug was two paths disagreeing).
- Force server TZ to UTC in deployment docs, but never let code depend on it — always pass the zone explicitly.

**Warning signs:**
Availability looks correct on the dev machine but shifts by hours on a UTC VPS; "slot offered then rejected at submit" reports; any `Local::now()` / `new Date()` arithmetic that produces day boundaries without an explicit zone argument.

**Phase to address:**
P2 (CalDAV read) for the query window; P3 (booking engine) to share one availability function between display and submit.

---

### Pitfall 4: Assuming free-busy-query REPORT works — and assuming calendar-query always returns calendar-data

**What goes wrong:**
RFC 4791 requires `free-busy-query`, but real servers don't honor it: **Google's CalDAV explicitly does not implement it** (their dev docs: "All reports except free-busy-query are implemented"), and iCloud returns **400** to it (empirically confirmed 2026, cjarnesen/icloud-caldav-freebusy). Conversely, some servers answer `calendar-query` with URLs but **no `calendar-data`** (Zoho), requiring a follow-up `calendar-multiget`, while others (Zimbra) break plain `GET` on objects where multiget works. A client that picks one strategy fails on some provider.

**Why it happens:**
Developers build against one server (usually Nextcloud or Radicale at home), the RFC says MUST, and they never probe the matrix.

**How to avoid:**
- Primary strategy: `calendar-query` REPORT with VEVENT time-range filter requesting `getetag` + `calendar-data`; **compute busy time client-side** (this works on every server — the approach calsdk, omnical, and python-caldav converged on).
- Fallback chain: if the REPORT response has hrefs but empty `calendar-data` → `calendar-multiget`; if GET fails → multiget; keep the chain per-server with cached capability flags.
- Treat a failed busy fetch as **fail-closed**: show "calendar unavailable", never an empty calendar (a missing event is time that looks free — FreeBusyUnavailableError pattern).
- Probe `supported-report-set` in the initial PROPFIND and record per-calendar capabilities.
- Filter TRANSP client-side: only OPAQUE/absent events block; TRANSPARENT (out-of-office, all-day on some setups) must not.

**Warning signs:**
First iCloud or Google account connected shows everything free; 400/405/501 responses logged against REPORT; slots offered that collide with visible events.

**Phase to address:**
P2 (CalDAV client). Include a compatibility matrix test against Radicale + Nextcloud locally, and documented manual checks against iCloud/Fastmail/Google.

---

### Pitfall 5: Google CalDAV requires OAuth — the "CalDAV only avoids OAuth" decision has an exception

**What goes wrong:**
Google turned off basic-auth CalDAV for all accounts (Workspace: Sept 30 2024 / consumer "less secure apps" shutdown completed **March 14, 2025**). Password-based CalDAV against `caldav.googleapis.com` now requires **OAuth 2.0 / XOAUTH2** with the calendar scope — which means the self-hoster must create a Google Cloud project, configure the OAuth consent screen, and paste client_id/secret into Bookie's config, with refresh-token rotation handled by Bookie. Many self-hosted tools dropped Google CalDAV entirely for this reason (e.g. imap-mcp: "Google Calendar is not supported in v1 because Google requires OAuth 2.0 for CalDAV").

**Why it happens:**
"CalDAV covers everything with one code path" is true for the *protocol* but false for *auth*. Teams discover this when the first Google-using user tries to connect and file it as a bug.

**How to avoid:**
- Decide explicitly in P2: either (a) implement XOAUTH2 (extra config surface: client id/secret, redirect URI, refresh-token storage + renewal) or (b) document Google as supported only via a third-party bridge and state it in the README up front. Do not leave it implicit.
- If implementing: store refresh tokens encrypted (Pitfall 12), handle `invalid_grant` (user revoked / password changed) by surfacing "reconnect needed" in the dashboard, never silently retrying with a dead token.
- Whatever the choice, the connection UI must **test the credentials immediately** (PROPFIND the calendar-home) and show a provider-specific error, because Google's failure mode is an opaque 401 loop.

**Warning signs:**
Issue reports "works with Fastmail, 401 with Google"; auth code paths that only know HTTP Basic; no place in config for OAuth client credentials.

**Phase to address:**
P2 (CalDAV client) — the decision itself belongs in the roadmap's first planning step; it changes the data model (token storage) and the admin UI.

---

### Pitfall 6: Aggressive CalDAV polling — iCloud rate limits, 403/429 storms, and no backoff

**What goes wrong:**
iCloud enforces undocumented but real limits (empirically ~1 req/sec/account; documented client budgets ~60 reads / 20 writes per minute; Nylas reports iCloud throttling as 429 and, since 2026-08, some auth failures surfacing as **403 instead of 504**). A naive "refresh availability on every page view + poll every minute" design gets the host's app-specific password temporarily blocked or rate-capped, and every visitor sees "unavailable". Google similarly reports rate limits as 403 `rateLimitExceeded`, not just 429.

**Why it happens:**
Free/busy is treated like a local DB read; the network cost and provider tolerance are invisible until the provider starts answering 403s.

**How to avoid:**
- Cache busy-time per calendar with a short TTL (5–15 min) and serve page views from cache; refresh in background, never inline on the visitor hot path.
- On 429/403-with-rate-limit-reason/503: honor `Retry-After`, else exponential backoff **with jitter**; cap consecutive retries; per-calendar backoff state persisted so a restart doesn't re-ramp instantly.
- Add jitter to any scheduled refresh (hash calendar id into the window) to avoid thundering-herd on the provider.
- Never retry non-idempotent writes blindly; a retried PUT without If-Match can clobber (see Pitfall 7).
- Treat 403 as ambiguous for iCloud: could be revoked app password *or* throttle — after N backoffs, mark the connection "needs attention" in the dashboard instead of hammering.

**Warning signs:**
Provider 403/429 in logs correlated with page traffic; "worked yesterday, all calendars red today"; user reports of Apple ID app-password revocation (silently revoked when the Apple ID password changes).

**Phase to address:**
P2 (client behavior + cache) and P3 (availability caching in the booking path).

---

### Pitfall 7: ETag/If-Match mishandling — lost updates, permanent 412 loops, and silent overwrites

**What goes wrong:**
CalDAV updates must be conditional PUT with `If-Match: "<etag>"`. Real-world failure modes, all observed in the wild:
- ETag stored **without its quotes** → Radicale answers 412 forever and the item silently stops syncing (tududi #1778).
- Double-quoted/HTML-escaped ETags from some servers (SOGo) → 412 loops (davx5 #996).
- **Weak ETags** (GMX returns `W/"x"` on PUT) can never satisfy If-Match → every save fails (python-caldav #751).
- Server rewrites the object on store (scheduling side-effects) so the ETag changes under you → next write 412s (Stalwart/Thunderbird probe).
- Sending a *stale* If-Match that the server accepts (or skipping If-Match entirely) → **silent data loss** (outlookcaldavsynchronizer #442).

**Why it happens:**
ETags are treated as opaque strings and copy-pasted between headers without preserving exact quoting/strength, and 412 is treated as a fatal error instead of the "re-read, re-apply, retry" signal it means.

**How to avoid:**
- Store ETags verbatim (quotes and `W/` prefix included); normalize only when *comparing*.
- Create with `If-None-Match: *`; update with strong `If-Match` when the cached tag is strong; **omit If-Match (or re-GET first) when it's weak** — never send a weak tag in If-Match.
- On 412: GET the current object, decide (for Bookie's own events: compare UID + our fields; re-PUT based on fresh ETag; for foreign changes: give up and log). Never loop.
- Always GET the full object before mutating it; never PUT a from-scratch VEVENT over someone else's resource.
- Bookie only creates single events (no recurrence), which keeps this simple — keep it that way: our writes touch only UIDs we created.

**Warning signs:**
412s in logs that repeat for the same resource; "booking written but host edited it and our cancel silently failed"; calendar objects missing properties after our update.

**Phase to address:**
P4 (CalDAV write path). Add a fake-server test (wiremock-style) that returns weak ETags, quote-varied ETags, and 412s.

---

### Pitfall 8: Wrong recurrence expansion when reading busy time (even though Bookie never creates recurring events)

**What goes wrong:**
The host's calendar is full of *other people's* recurring events. To compute busy time you must expand RRULEs: seed the expansion from the event's **own DTSTART** (not the query range start), honor **EXDATE** (deleted occurrences) and **RECURRENCE-ID** overrides, and match EXDATE value forms against DTSTART (DATE vs DATE-TIME vs UTC — a mismatched form silently never matches). Cal.com's #30195 is the canonical failure: the iterator was seeded with the query range's start, so a Tuesday event produced a phantom busy block on the queried Monday — page offered the slot, submit refused it, 16 failures/30 days, invisible in the host's calendar.

**Why it happens:**
"Bookie doesn't do recurring meetings" is misread as "recurrence doesn't concern me". Reading is a separate problem from writing. Also: naive expansion libraries (ical.js parsing `...Z` with milliseconds as *floating* — the second half of #30195) corrupt times silently.

**How to avoid:**
- Use a maintained RRULE expansion path (e.g. `rrule`-equivalent crate or ical library with expand support), always anchored at the event's DTSTART with its TZID.
- Apply EXDATE with exact value-type matching (DATE vs DATE-TIME, floating vs UTC vs TZID); fail closed on unparseable recurrence rather than treating the time as free.
- Cap expansion (e.g. 400 occurrences / 366-day range like iCloud's own limits) to bound worst-case work.
- Test the exact #30195 shape: weekly Tuesday event, query a Monday range and a Tuesday range; EXDATE removing the queried occurrence; occurrence with a RECURRENCE-ID override moving it out of the slot.

**Warning signs:**
"Slot offered then rejected at submit" reports concentrated at one time-of-day (the phantom's signature); busy blocks on days the host swears are empty.

**Phase to address:**
P2 (busy-time computation). This is the highest-value test-fixture investment in the project.

---

### Pitfall 9: Double-booking race — check-then-act between "is it free?" and "insert booking"

**What goes wrong:**
Two visitors submit the same slot milliseconds apart. Both requests check availability (DB + CalDAV), both see free, both insert, both write to CalDAV. Two confirmations go out; the host has two people on one call. This is the classic lost-update race and it is *invisible in single-user testing* — it only appears under concurrent load (documented repeatedly: "worked fine in testing, broke under real traffic").

**Why it happens:**
Availability checking is naturally far from booking insertion (page render vs. form submit), so the check and the write end up in different requests with seconds of user think-time between them. Application-level checks alone cannot fix it: "a read from one process is stale as soon as another commits."

**How to avoid:**
- Make the DB the arbiter: a **unique constraint that encodes the invariant**. For Bookie (single host, fixed slot grid): `UNIQUE (slot_start_utc)` on `bookings` filtered to active status (partial unique index `WHERE status = 'confirmed'`), so the second insert fails atomically with a constraint violation → return "slot just taken, pick another".
- Do the final conflict check **inside the booking transaction** (re-check DB overlaps + minimum-notice + window rules at insert time), not only at page render.
- SQLite specifics: writes are serialized by the single-writer lock, which *helps* — but the check must be in the same transaction as the insert (`BEGIN IMMEDIATE` for read-check-write), otherwise two async handlers can both pass the check before either writes.
- Idempotency: give the booking form a one-time token/idempotency key so a double-click or retry doesn't create two bookings.
- Load-test it: fire 20 concurrent bookings at one slot, assert exactly one success (this is a cheap, decisive test).

**Warning signs:**
Booking code where the availability query and the INSERT are in different transactions/handlers; no unique index on anything time-related; no test with parallel requests.

**Phase to address:**
P3 (booking engine). The unique index belongs in the initial schema — retrofitting after data exists is migration pain.

---

### Pitfall 10: CalDAV write succeeds but DB insert fails (or vice versa) — no saga/compensation

**What goes wrong:**
Booking = (1) insert DB row, (2) PUT event to host's CalDAV calendar, (3) send confirmation email. Any step can fail independently: DB row exists but the calendar event doesn't (visitor gets confirmation, host never sees it); calendar event exists but DB insert failed (ghost event blocking a slot nobody booked, or a second booking double-books around it); email fails after both writes (nobody knows).

**Why it happens:**
Cross-system writes without a transaction boundary get treated as one happy path. Self-hosted reality makes this common: CalDAV server down, network blip, disk full mid-insert.

**How to avoid:**
- Order the steps so compensation is cheap: **insert DB row in `status='pending'` (inside the slot-uniqueness transaction) → PUT to CalDAV → mark `confirmed` on success**.
- CalDAV PUT fails → mark row `failed` (frees the slot via the partial index predicate) and tell the visitor "calendar unavailable, try again". Compensation for the rare "PUT succeeded but marking failed" case: a **reconciliation job** that lists our UIDs (UID prefix like `bookie-<uuid>`) in the target calendar and repairs state — deletes orphan events for failed/absent DB rows, re-marks confirmed rows whose event exists.
- Cancellation mirrors it: delete/DELETE CalDAV first, then mark cancelled (or mark cancelled with a pending-delete flag and let reconciliation finish it).
- Emails go through an outbox table (see Pitfall 14), never inline.
- Never retry a CalDAV create without `If-None-Match: *` — a retried blind PUT after a timeout can duplicate the event.

**Warning signs:**
Booking code with sequential `await`s and per-step `?` returns but no state machine; no `status` column on bookings; support-style reports "booked but not on calendar".

**Phase to address:**
P4 (CalDAV write + saga). The status column and outbox table should be created in P3's schema even if the saga lands in P4.

---

### Pitfall 11: CalDAV URL discovery and reverse-proxy traps

**What goes wrong:**
Users paste `https://cloud.example.com` and expect Bookie to find the calendar home. Discovery requires PROPFIND on `/.well-known/caldav` (RFC 6764) and following the 301 — which breaks constantly behind reverse proxies: redirects that drop the HTTPS scheme or port (Baïkal behind Tailscale Serve/nginx, Baïkal #1391), well-known routes returning 401 before the redirect (OpenCloud/Radicale), **trailing-slash sensitivity** (`/remote.php/dav` vs `/remote.php/dav/` — Nextcloud shipped a whole fix making it optional, PR #46079), and Nextcloud behind a subpath (`/nextcloud/remote.php/dav/`). Nextcloud also requires the `Authorization` header on *every* request (no 401-challenge retry, calcurse #96) and PHP setups that strip the Authorization header break Basic auth entirely.

**Why it happens:**
Every home server is a slightly different proxy topology; the "just paste your server URL" UX hides a discovery protocol with several failure points.

**How to avoid:**
- Implement discovery properly: try user URL → `/.well-known/caldav` (follow redirects, preserve scheme/port, send credentials on redirect only to same host), resolve `current-user-principal` → `calendar-home-set`. Resolve hrefs **against the URL that answered** — iCloud's calendar home lives on `pNN-caldav.icloud.com`, a different host than the discovery endpoint.
- Send `Authorization` proactively on every request (never rely on 401-challenge retry — Nextcloud and header-stripping proxies punish it).
- Normalize trailing slashes deliberately; offer a "advanced: paste full calendar-home URL" escape hatch in the admin UI.
- On connect, run the full chain (well-known → principal → home → PROPFIND Depth 1 calendars) and show exactly which step failed. Log the resolved URLs.
- Filter calendars by `resourcetype` = calendar and `supported-calendar-component-set` containing VEVENT (skip birthday/contact/reminder collections — a classic source of nonsense busy time).

**Warning signs:**
"Works with Fastmail, fails with my Nextcloud"; 401s on the first unauthenticated discovery request; events from a "Birthdays" calendar blocking slots.

**Phase to address:**
P2 (CalDAV client). Budget real time here — this is where most interop bugs surface first.

---

## Technical Debt Patterns

| Shortcut | Immediate Benefit | Long-term Cost | When Acceptable |
|----------|-------------------|----------------|-----------------|
| Store bookings as UTC instants only | Simpler schema, one datetime type | Every tzdata change / DST rule change silently moves events; Cal.com's issue backlog is this bug | Never — store local+zone, derive UTC |
| Use `free-busy-query` REPORT as the only busy path | One small XML request | Dead on Google and iCloud; rewrite later under user-visible failure | Never as sole path; fine as opportunistic fast-path |
| Skip EXDATE/RECURRENCE-ID in expansion | Expansion code is 10× smaller | Phantom busy blocks on days the event was cancelled; "offered then rejected" heisenbugs | Never for *reading* (Bookie still must read others' recurrences) |
| Check-then-insert without unique index | No schema ceremony | Double bookings under any concurrency; retrofit requires migration + dedup of dirty data | Never — the index is free |
| Send email inline in the request handler | No outbox table | Slow/failing SMTP blocks booking; restart mid-send = lost or duplicate email | Only for the confirmation email in a demo; outbox before v1 |
| Poll CalDAV on every page view | Always-fresh availability | iCloud rate-limit blocks, slow pages, 403 storms | Never on the visitor hot path; TTL cache instead |
| Trust server-local timezone for day boundaries | `Local::now()` is convenient | Works on dev box, breaks on UTC VPS (Pitfall 3) | Never — explicit zone everywhere |
| Plaintext CalDAV passwords in SQLite | No key management | Stolen DB = calendar takeover (password reuse risk) | Acceptable *only* with 0600 file perms documented + warning, if encryption deferred to P6 — but plan the column as opaque-bytes |
| No recurring events (RRULE) for *writes* | Massive complexity avoided | Deliberate scope choice, matches CloudMeet | Acceptable — documented out-of-scope |

## Integration Gotchas

| Integration | Common Mistake | Correct Approach |
|-------------|----------------|------------------|
| Google CalDAV | Password/app-password Basic auth | OAuth 2.0 (XOAUTH2-style bearer) with calendar scope; basic auth dead since 2024–2025; `free-busy-query` unsupported |
| iCloud CalDAV | Aggressive polling; treating 403 as "wrong password" | ~1 req/s empirical budget, 60 reads/20 writes per min documented client budget; 429 *and* 403 can mean throttle; app passwords silently revoked on Apple ID password change → surface "reconnect" |
| Nextcloud | Wrong DAV path (`/remote.php/dav` vs `/remote.php/dav/`, subpath installs); relying on 401-challenge auth | Full URL with trailing slash; app passwords (Settings → Security); send Authorization on every request; watch for proxies stripping the header |
| Radicale | Sending ETag without quotes in If-Match → permanent 412 | Preserve ETag verbatim including quotes |
| Fastmail | Treating `wellknown` URL as final endpoint | `https://caldav.fastmail.com/.well-known/caldav` discovery works; use app passwords |
| Any CalDAV server | Assuming REPORT returns `calendar-data` | Fallback to `calendar-multiget` when query returns hrefs without data (Zoho); Zimbra breaks plain GET where multiget works |
| SMTP (self-hosted VPS) | Sending directly on port 25 from a VPS IP | Most VPS providers block 25; even open ones have no PTR/reputation → spam. Use authenticated submission :587/:465 via the host's relay or a transactional provider; SPF+DKIM+DMARC mandatory |
| Video links (Jitsi/Meet/Teams) | Trying to create meetings via APIs | Out of scope by design — configurable URL templates only (matches PROJECT.md decision) |

## Performance Traps

| Trap | Symptoms | Prevention | When It Breaks |
|------|----------|------------|----------------|
| Naive slot enumeration: fetch full-month events + expand all recurrences per page view | Booking page takes 5–30 s; provider rate limits tripped | Cache busy intervals per calendar (TTL 5–15 min); query only visible window (±1 day); precompute slot grid from cached intervals | First iCloud host with a dense month; any page refresh storm |
| Expanding RRULEs without occurrence caps | One pathological daily-since-2015 event freezes a request | Cap expansion (400 occurrences / 366-day window); bound per-request expansion time | Old recurring events with no UNTIL (very common) |
| No index on bookings(start, status) | Availability check scans table per slot | Composite index; partial unique index doubles as the double-booking guard | Trivial at 10 rows, sloppy at 10k |
| Synchronous SMTP in request path | Booking submit hangs 10–30 s on slow/blocked SMTP | Outbox table + background sender; respond to visitor after DB+CalDAV commit | Any host whose SMTP blackholes (common on residential ISPs) |
| SQLite on network filesystem (NFS/SMB-mounted volume, some container setups) | Intermittent `SQLITE_BUSY`, then **silent corruption** | Document: DB on local disk; WAL requires same-host shared memory — "WAL does not work over a network filesystem" (sqlite.org/wal.html) | Docker volume on NFS server, k8s ReadWriteMany, Tailscale-mounted paths |
| Polling all calendars on one cron tick | Thundering herd against provider every N minutes | Jitter per-calendar refresh (hash id into window) | Multiple calendars on one provider account |

## Security Mistakes

| Mistake | Risk | Prevention |
|---------|------|------------|
| Low-entropy or enumerable reschedule/cancel tokens (`/cancel/1`, UUIDv1, short ids) | Anyone cancels or edits strangers' bookings; booking data (names, emails, notes) leaks | ≥128-bit random tokens (e.g. 32-hex from CSPRNG); tokens scoped per booking and per action; store hashes not raw tokens if paranoid; tokens expire (e.g. valid until meeting end) and are invalidated after use for cancel |
| Booking pages / token links expose more than needed | Attendee PII harvesting via guessed links | Token grants exactly one booking; no listing endpoints without auth; rate-limit public routes (booking page, slot query, booking submit, admin login) per IP |
| CalDAV credentials in plaintext DB/config with default perms | Stolen backup = calendar takeover | Config file 0600; document it; encrypt at rest with key from env/config (P6); never echo credentials in logs or error pages; app passwords only (never the master password) — say so in the UI |
| SSRF via user-supplied CalDAV base URL | Admin-configured, so lower risk — but a compromised admin session or (if a future feature lets visitors supply URLs) reaches `169.254.169.254`, `127.0.0.1`, LAN services | Validate at config time *and* connect time: resolve A/AAAA, reject loopback/RFC1918/link-local/metadata ranges **unless the admin explicitly allows private ranges** (self-hosters legitimately point at LAN Radicale — make it a config flag, default off); don't follow redirects blindly; connect to the checked IP |
| Admin session handling: session cookie without `Secure`/`HttpOnly`/`SameSite`, no login rate limit, password compared with `==` | Session theft over plain HTTP; brute force on the single admin login | Argon2id password hash; constant-time compare; lockout/backoff on failures; sessions with expiry + revocation on password change; document HTTPS-behind-proxy setup and trust `X-Forwarded-Proto` only from the local proxy |
| Trusting `X-Forwarded-For` for rate limiting behind no proxy | Rate limit bypass via spoofed header | Only trust XFF when a trusted-proxy is configured |
| Error pages reflecting CalDAV server responses | Credential fragments / internal URLs leaked | Sanitize upstream error bodies before rendering |

## UX Pitfalls

| Pitfall | User Impact | Better Approach |
|---------|-------------|-----------------|
| Booking page shows times without explicit zone labels | Visitor books "2:00" meaning their 2:00, host sees their 2:00 — the classic Calendly support ticket | Show host-zone times with a persistent "times shown in: <visitor zone> [change]" selector; every displayed time carries its zone context |
| Silent timezone auto-detection with no override | Wrong-zone bookings when VPN/travel confuses browser TZ | Detect, display prominently, allow manual override; store the chosen zone with the booking |
| "No available times" with no reason | Host gets zero bookings and no idea why (calendar fully busy? minimum notice too large? CalDAV fetch failed? window misconfigured?) | Distinguish states: "calendar unavailable" vs "fully booked" vs "no slots match rules" — fail-closed with a message (Calendly support data: most "down" reports are calendar-connection issues, not outages) |
| Buffer/minimum-notice rules interact invisibly | 15-min buffer + 2-h notice + 5-day window silently empties the calendar (documented Calendly support pattern: "no times available" from over-restrictive rules) | Dashboard preview: show next 7 days of computed slots with a hint of which rule is the binding constraint |
| Confirmation email time ≠ calendar app time | Trust destroyed on first cross-zone booking | Generate email times and VEVENT from the same stored local+zone values; include both zones in email when visitor ≠ host zone |
| CalDAV connect form accepts anything, fails later | User configures a broken URL, only discovers at first booking attempt | Validate the full discovery chain on save (Pitfall 11) with step-level errors |

## "Looks Done But Isn't" Checklist

- [ ] **Timezone model:** often missing DST gap/ambiguity policy — verify tests on 2026-03-29/2026-10-25 (EU) and 2026-03-08/2026-11-01 (US), plus Asia/Kolkata half-hour zone
- [ ] **Busy time:** often missing EXDATE/RECURRENCE-ID handling and host-local-day windows — verify with fixture: weekly Tuesday event + Monday query returns nothing + EXDATE'd occurrence doesn't block
- [ ] **Booking submit:** often missing atomic slot claim — verify with 20 parallel requests to one slot: exactly 1 success
- [ ] **CalDAV write:** often missing failure path (server 500 mid-booking) — verify booking marked failed, slot freed, no ghost event after reconciliation run
- [ ] **Cancellation/reschedule links:** often missing expiry + single-use — verify token dead after meeting end and after use
- [ ] **Reminders:** often missing idempotency across restart — verify: kill process mid-batch, restart, no duplicate sends
- [ ] **Email:** often missing multipart/alternative + correct From-domain alignment — verify with mail-tester.com score ≥ 8 and headers at Gmail/Outlook
- [ ] **Static binary:** often missing working DNS on target host — verify `getent hosts` equivalent works on a glibc-older VPS and a musl/alpine container (build for `x86_64-unknown-linux-musl`)
- [ ] **Container:** often missing tzdata in scratch/distroless images — verify `TZ=Europe/Paris` conversions work in the final image (bundle `chrono-tz` or copy `/usr/share/zoneinfo`)
- [ ] **Health endpoint:** often missing CalDAV-connection status — `/healthz` should distinguish process-up from calendar-reachable

## Recovery Strategies

| Pitfall | Recovery Cost | Recovery Steps |
|---------|---------------|----------------|
| Double-booked slot shipped to two visitors | MEDIUM | Detect via overlap query on (host, time); email both parties with template; add the missing unique index immediately; audit for other overlaps |
| Bookings stored with wrong zone/offset | HIGH | If local+zone was stored (per Pitfall 1), recompute UTC — cheap. If only UTC was stored, write a migration assuming server-zone, then manually verify recent bookings; notify affected hosts |
| CalDAV ghost events (PUT ok, DB failed) | LOW | Reconciliation job by UID prefix: DELETE orphans, re-confirm mismatches |
| iCloud/Google rate-limit block | LOW | Stop all polling (backoff flag), wait for window, resume with jittered TTL cache; app password may need regeneration |
| DB corruption from network filesystem | HIGH | Restore from backup (implement the backup job *now* — `sqlite3 .backup` to local disk + optional copy); move DB to local disk; add startup check that refuses known-bad mounts |
| Duplicate reminder storm after restart | LOW | Idempotency key per (booking, reminder-type); mark-sent-before-send; apologize template if already spammed |
| Leaked/weak cancel tokens | MEDIUM | Rotate token derivation (invalidate all pre-rotation tokens), reissue links via email; bump token generator to CSPRNG ≥128-bit |

## Pitfall-to-Phase Mapping

| Pitfall | Prevention Phase | Verification |
|---------|------------------|--------------|
| 1. UTC-instant storage / zone confusion | P1 | Schema has local_start + zone_id + derived utc; cross-zone booking test green |
| 2. DST nonexistent/ambiguous times | P1 (+P3 apply) | Transition-date test suite; gap/ambiguous slots absent from generated lists |
| 3. UTC-day busy windows | P2/P3 | Test: host in UTC+2, server in UTC, event at 08:00 local blocks correctly; one shared availability fn for display+submit |
| 4. REPORT/free-busy variance | P2 | Matrix test: Radicale + Nextcloud automated; iCloud/Fastmail/Google manual checklist documented |
| 5. Google OAuth requirement | P2 (decision), P6 (config UI) | Documented decision; if implemented: token refresh + revocation path tested |
| 6. Provider rate limits | P2/P3 | Simulated 429/403 with Retry-After honored; backoff survives restart |
| 7. ETag/If-Match | P4 | Wiremock tests: weak ETag, quoted ETag, 412 → re-read → retry once |
| 8. Recurrence expansion on read | P2 | #30195-shaped fixtures: DTSTART-anchored expansion, EXDATE value-form matching |
| 9. Double-booking race | P3 | Partial unique index in schema from day one; 20-way parallel booking test asserts 1 winner |
| 10. CalDAV/DB split-brain | P4 | Status state machine + reconciliation job; kill-at-each-step chaos test |
| 11. Discovery/proxy traps | P2 | Connect flow reports failing step; Nextcloud subpath + trailing-slash cases pass |
| Email deliverability | P5 | mail-tester ≥8/10; SPF/DKIM/DMARC documented in deploy guide; submission port :587 default |
| Reminder idempotency | P5 | Crash-mid-send test: restart → zero duplicates |
| Token entropy / link abuse | P6 | Tokens ≥128-bit, expiry + single-use enforced; rate limits on public routes tested |
| SSRF on CalDAV URLs | P6 | Private-range block by default with explicit opt-in flag; resolved-IP check test |
| musl/glibc DNS, tzdata, WAL-on-NFS | P7 | CI builds musl target; container smoke test does a Paris-zone conversion + DST date; startup refuses network-mounted DB (or docs warn loudly) |

## Sources

- Google Workspace: "Transition from less secure apps to OAuth" (support.google.com/a/answer/14114704) — CalDAV basic-auth shutdown timeline (Sept 2024 Workspace, March 14 2025 all accounts)
- Google CalDAV API Developer's Guide — "All reports except free-busy-query are implemented; doesn't support free-busy lookup"
- RFC 4791 (CalDAV), RFC 7809 (timezone refs), RFC 6638 (scheduling), RFC 6764 (well-known discovery); CalConnect CC-R-0602 timezone implementation-issues report; CalConnect interop test reports
- Nylas docs: iCloud CalDAV error codes (403 replacing 504, 2026-08 changelog); 429/Retry-After handling guidance; Truto iCloud rate-limit writeups (~1 req/s empirical, 60 reads/20 writes per min, no webhooks → polling)
- cjarnesen/icloud-caldav-freebusy (2026 empirical matrix: free-busy-query → 400 on iCloud; ETag/line-folding quirks; app-password revocation)
- python-caldav PR #751 (GMX weak ETags, ETag quote/strength handling); tududi #1778 (unquoted ETag → permanent 412 on Radicale); outlookcaldavsynchronizer #442 (stale If-Match data loss); davx5 #996 (SOGo ETag quoting)
- Cal.com/cal.diy issues: #30195 (recurrence anchored to query range → offered-then-rejected slots, 16 failures/30d), #23492 (Booker +1h DST), #1203 (self-hosted slot offsets), #13491 (UTC written to Synology/Apple), #225 (add-to-calendar zone cast), #10189 (unsupported zone crash)
- Mailspring CalDAV provider-quirks plans (time-range search compatibility; GET vs multiget fallback, Zimbra/Zoho)
- Double-booking literature: check-then-act lost-update analyses; unique-constraint/partial-index and SELECT-FOR-UPDATE patterns (insper transactions notes, sqlauthority, dev.to 2026 pieces); Cal.com Aug 2026 outage postmortem ("failed requests returned an error rather than an incorrect result")
- SQLite official docs: wal.html ("WAL does not work over a network filesystem"), howtocorrupt.html, useovernet.html (NFS locking)
- Rust static-linking: rust-lang #115723 (static glibc getaddrinfo UB), glibc NSS dlopen analyses, musl-vs-glibc cross-compilation guides
- OWASP SSRF Prevention Cheat Sheet; webhook SSRF writeups (check-at-registration + check-at-send, connect to checked IP, no redirects)
- Email deliverability: Google/Yahoo sender guidelines summaries (SPF+DKIM+DMARC, p=none rollout), self-hosted SMTP guides (port 25 blocked on VPS, PTR/rDNS, warmup, :587 submission)
- Reminder idempotency patterns (at-least-once queues, claim-before-send, business-key dedupe)
- CloudMeet (github.com/dennisklappe/CloudMeet) — feature reference; its FAQ and the UTC-day busy-time fix noted in PROJECT.md context

---
*Pitfalls research for: self-hosted CalDAV meeting scheduler (Bookie)*
*Researched: 2026-11-20*
