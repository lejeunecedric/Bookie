# Manual Verification Checklist

Use this checklist against a test instance to verify CalDAV interoperability
and the host dashboard. Use a disposable database and test credentials.

Verified end-to-end against a local **Radicale 3.9.3** on 2026-12-16 (the
Radicale section below reflects that run). The cloud-provider sections
(Nextcloud, Fastmail, iCloud, Infomaniak) require real accounts and are run
by a human with those accounts; the Google section is a documentation check
only — there is no live test, because Bookie ships no Google code path in v1
(CAL-07: Google is bridge-only).

Conventions used below:

- `bookie` = the binary you built (`cargo build --release` → `target/release/bookie`).
- Config file = a copy of `config.example.toml` you edited (never commit real
  credentials; use placeholder values in anything you share).
- All CalDAV endpoints and credential shapes are documented in
  [docs/PROVIDERS.md](PROVIDERS.md) — consult it before each section.

---

## 0. Prerequisites (any provider section)

1. Build: `cargo build --release`.
2. Copy `config.example.toml` to a working file (e.g. `bookie.toml`).
3. Set `[host]` slug + timezone, at least one `[[event_types]]` entry, and
   `[availability]` weekly rules (the shape in the example file).
4. Set an admin password hash: `bookie hash-password` and paste the result
   into `[admin] password_hash`.
5. Start: `bookie serve --config bookie.toml`.
6. Open `http://127.0.0.1:3000/h/<host-slug>/<event-slug>` (replace the
   slugs with yours).

Sanity check: the day strip renders and at least one future day shows slot
buttons (your calendar is free in those windows).

### Dashboard smoke check

1. Sign in at `/admin/login` using the browser-facing URL. The dashboard
   should load at `/admin` without redirecting back to login.
2. Open Event types, Availability, Calendars, Email templates, Bookings and
   Troubleshooter. The current section should be marked in navigation.
3. Narrow the browser to phone width. Open and close **Menu** with a click
   or with Enter while focused, then follow a link to another section.
4. Log out and revisit `/admin`; confirm it redirects to `/admin/login`.

---

## 1. Radicale (dev-only local interop target)

Radicale is the reference local target: **dev-only, `pip install radicale`,
never a runtime dep** — it must never appear in `Cargo.toml` (the
`docs_contract` test enforces this).

### 1.1 Install and start

```sh
pip install radicale          # 3.9.x verified 2026-12-16
mkdir -p ~/radicale-data
radicale --config <(printf '[server]\nhosts = 127.0.0.1:5232\n[auth]\ntype = htpasswd\nhtpasswd_filename = ./radusers\nhtpasswd_encryption = plain\n[storage]\nfilesystem_folder = ~/radicale-data\n') &
printf 'alice:your-local-password\n' > radusers   # local throwaway creds — NOT a real secret
```

(Encryption `plain` is acceptable for a localhost throwaway; use bcrypt/`htpasswd -B`
for anything reachable beyond localhost.)

### 1.2 Put a test calendar in place

Create a collection `alice/work.ics` (via any CalDAV client, or:

```sh
curl -u alice:your-local-password -X PUT http://127.0.0.1:5232/alice/work.ics/ \
  -H "Content-Type: text/calendar" --data-binary @work.ics
```

) containing at least:

- one single VEVENT on a weekday inside your availability window
  (e.g. tomorrow 10:00–11:00 Europe/Paris), and
- one recurring VEVENT (`RRULE:FREQ=WEEKLY;COUNT=4`, e.g. Fridays
  14:00–15:00) to exercise RRULE expansion.

### 1.3 Point Bookie at it and run `bookie caldav-test`

In your config:

```toml
[[caldav]]
url = "http://127.0.0.1:5232/"
username = "alice"
password = "your-local-password"
allow_private = true   # loopback is SSRF-blocked by default; this is the escape hatch
```

Run `bookie caldav-test --config bookie.toml`. Expected (observed 2026-12-16):

```text
step 0/normalize: ok — configured URL normalized and SSRF-vetted
step 1/well-known: ok — well-known 404 — using configured URL as DAV endpoint (escape hatch)
step 2/principal: ok — current-user-principal -> http://127.0.0.1:5232/alice/
step 3/calendar-home: ok — calendar-home-set -> http://127.0.0.1:5232/alice/
step 4/calendars: ok — 1 VEVENT calendar(s): http://127.0.0.1:5232/alice/work.ics/ (skipped 1 non-VEVENT/non-calendar collection(s))
step 5/report-set: ok — supported reports: expand-property, ... calendar-query, free-busy-query
```

All six steps `ok`, exit code 0. Any `auth-failed`/`forbidden`/`blocked` step
means credentials or the SSRF guard need attention — fix before continuing.

### 1.4 Restart Bookie and verify busy exclusion

Restart `bookie serve` (boot seeds calendars from `[[caldav]]`), then open the
booking page for a day containing your test events:

- The slots overlapping the single event (e.g. 10:00–10:45 for a 10:00–11:00
  event with 30-min slots) must NOT be offered.
- The slots overlapping the recurring event's first occurrence (e.g.
  14:00–14:45) must NOT be offered, and the same must hold for its later
  weekly occurrences (check a second occurrence date).
- Slots before/after the events must be offered normally.

This exercises discovery → busy_read → TTL busy_cache → slot rendering against
a real server. (Verified 2026-12-16: Dec 17 10:00–10:45 and Dec 18
14:00–14:45 correctly excluded.)

### 1.5 Unreachable state (fail-closed, D-13)

1. Kill Radicale (`kill %1` or `pkill -f radicale` — careful not to match your
   shell).
2. Force staleness: either wait out the busy-cache TTL (300 s, a code
   constant — see docs/PROVIDERS.md) or restart Bookie with a fresh database
   file so no fresh cache exists.
3. Reload the booking page.

Expected: the panel shows the **"Calendar temporarily unavailable — no slots
can be shown right now. Please try again shortly."** banner, the day-strip
chips are disabled with a `title`/`aria-label` hint, and there are **zero
slots** rendered (fail-closed — never a false "fully booked", never bookable
slots). The banner div carries `role="status"` (not `role="alert"`) and an
htmx self-heal poll (`hx-trigger="every 60s"`).

### 1.6 Self-heal

Restart Radicale, then reload the page (or wait ≤ 60 s for the poll). Expected:
the banner disappears and real slots come back — the provider hit count stays
capped by the backoff/single-flight/request-floor rules (at most one provider
hit per page fetch during an outage).

---

## 2. Nextcloud

Prerequisites: a Nextcloud instance (or trial), an **app password**
(Settings → Security → Users → "Create new app password" — never your account
password).

1. CalDAV endpoint: `https://<your-host>/remote.php/dav/` (subpath installs:
   `/nextcloud/remote.php/dav/`). Trailing slash matters — keep it.
2. Config:

   ```toml
   [[caldav]]
   url = "https://cloud.example.com/remote.php/dav/"
   username = "your-nextcloud-user"
   password = "your-a…word"
   ```

3. `bookie caldav-test --config bookie.toml` → all steps `ok`.
4. Run checklist §1.4 (busy exclusion) and §1.5/§1.6 equivalents against a
   real event on the instance.
5. Note: Nextcloud sits behind PHP — if you see `auth-failed` despite correct
   credentials, check that your reverse proxy forwards the `Authorization`
   header (a known PHP-proxy quirk; see PROVIDERS.md).

---

## 3. Fastmail

Prerequisites: a Fastmail account with **CalDAV enabled** and an
**app-specific password** (Settings → Privacy → App passwords; your regular
password is rejected).

1. Endpoint: `https://caldav.fastmail.com/` — the **trailing slash is
   significant**; `https://caldav.fastmail.com` (no slash) mis-resolves.
2. Config as in §2 with `url = "https://caldav.fastmail.com/"`,
   `username = "you@fastmail.com"`, `password = "your-a…word"`.
3. `bookie caldav-test --config bookie.toml` → all steps `ok`. Fastmail is the
   well-behaved reference provider: expect a clean run.
4. Run §1.4 busy exclusion against a real event.

---

## 4. iCloud

Prerequisites: an Apple ID with **2FA enabled** and an **app-specific
password** (appleid.apple.com → Sign-In and Security → App-Specific
Passwords). Your regular Apple ID password will not work.

1. Endpoint: `https://caldav.icloud.com/`.
2. Config as in §2 with `username = "your-apple-id@example.com"`,
   `password = "your-a…word"` (app-specific, not account).
3. `bookie caldav-test --config bookie.toml`:
   - Step 3 (`calendar-home`) may report a **cross-host href** — iCloud
     answers with URLs on `pNN-caldav.icloud.com` shards. Bookie resolves
     them against the answering URL; this is expected, not an error.
   - iCloud rate-limits at roughly 1 request/second/account. Bookie's
     built-in request floor (1 s per connection) handles this; if you see
     intermittent throttling, that is the provider, not a bug.
   - If iCloud returns **403** where you expected 504-style throttling, note
     it: since 2026-08 some iCloud auth failures surface as 403, which is
     ambiguous — record the exact step output.
4. App passwords are silently revoked when the Apple ID password changes —
   if `auth-failed` appears after an account change, regenerate.
5. Run §1.4 busy exclusion against a real event.

---

## 5. Infomaniak kSuite

Prerequisites: an Infomaniak kSuite account. Credentials are **not** your
account login:

1. Your username is your **Infomaniak ID in UPPERCASE** (e.g. `AB12345` —
   use your own ID, uppercase).
2. Your password is an **application password generated at
   `config.infomaniak.com`** (Devices → Synchronize → Manual Synchronization
   tab → Generate; required when 2FA is on).
3. Endpoint: `https://sync.infomaniak.com`.
4. Config as in §2 with the uppercase ID + application password.
5. `bookie caldav-test --config bookie.toml` → all steps `ok`.
6. Run §1.4 busy exclusion. Infomaniak's `free-busy-query` support is
   untested upstream — if busy exclusion fails while `calendar-query` works,
   record it (Bookie falls back to `calendar-query` automatically; a fallback
   that works is acceptable, a fallback that doesn't is a bug to report).

---

## 6. Google Calendar — documentation check only, no live test

CAL-07: **Google is bridge-only in v1.** Bookie ships zero Google-specific
code, stores no Google tokens, and has no XOAUTH2 in v1 — there is no Bookie
code path to exercise live, so this section is a **documentation check**, not
a live test.

Verify instead:

1. README's up-front section states the bridge requirement (vdirsyncer /
   DavX5 → a password-auth CalDAV server such as Radicale, Baïkal, or
   Nextcloud) **before** the Quick start.
2. `docs/PROVIDERS.md` marks Google bridge-only and describes the failure
   mode without the bridge (opaque 401 loop; basic auth retired).
3. Optional sanity (still no Google account needed): point a config at a
   Google host (e.g. `https://calendar.google.com/`) and run
   `bookie caldav-test` — on a 401 it must print the bridge hint naming
   vdirsyncer/DavX5. (If the host does not 401, skip — the hint is covered by
   an automated test.)
4. To actually use Google: sync it into your CalDAV bridge with vdirsyncer or
   DavX5, then run the Radicale/Nextcloud sections against the bridge.

---

## 7. The three BOOK-06 no-slot states (rendering contract)

Each state must be observable and must never be confused with another
(02-UI-SPEC; state is conveyed by text, never color alone):

1. **Calendar unreachable** (fail-closed, D-13): banner
   "Calendar temporarily unavailable — no slots can be shown right now.
   Please try again shortly." + **zero slots** + disabled day-strip chips
   with hint titles. Trigger: §1.5.
2. **Fully booked**: heading "Fully booked" + "Every slot on <day> is booked.
   Try another day on the strip, or a different event type." Trigger: narrow
   `[availability]` for one day to a single slot (e.g. 09:00–09:30), book it
   through the UI, reload that day.
3. **No availability** (rules-excluded): heading "No availability" +
   "<day>: <reason>" where reason is fixed copy from the closed mapping
   (e.g. "Day blocked", "Outside your available hours"). Trigger: add
   `[[availability.date_overrides]]` with `kind = "blocked"` for a future day
   (shape in config.example.toml), reload that day.

For all three: the unreachable banner's self-heal poll must not fire more
than once per 60 s window, and a reachable-but-busy day must never show the
unreachable banner.

---

## Sign-off

- [ ] §0 prerequisites pass
- [ ] §1 Radicale: caldav-test all-ok, busy exclusion, unreachable + zero
      slots, self-heal
- [ ] §2–§5 each run by a human with a real account (or explicitly waived
      with a reason recorded here)
- [ ] §6 documentation check passes
- [ ] §7 all three no-slot states observed and distinct
- [ ] `cargo test` green (includes the docs contract suite)