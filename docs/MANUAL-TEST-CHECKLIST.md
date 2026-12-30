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
4. Set the required `[admin] username` and generate a password hash with
   `bookie hash-password`, then paste it into `[admin] password_hash`. The
   environment alternative is `BOOKIE__ADMIN__USERNAME`; an absent/blank
   username disables admin login fail-closed.
5. Start: `bookie serve --config bookie.toml`.
6. Open `http://127.0.0.1:3000/h/<host-slug>/<event-slug>` (replace the
   slugs with yours).

Sanity check: the day strip renders and at least one future day shows slot
buttons (your calendar is free in those windows).

### Dashboard smoke check

1. Sign in at `/admin/login` using the browser-facing URL with both the
   configured admin username and password. The dashboard should load at
   `/admin` without redirecting back to login.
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

## 8. SMTP admin, migration and staging (phase 08-06)

This section is independent of the CalDAV/CAL-07 sections above. No SMTP item
is pre-approved or pre-passed. Record `PASS`, `FAIL` or `NOT RUN`, plus the
build and actual observation; code inspection is not a staging result.
`NOT RUN` means no attempt or a voluntary skip; an attempted incomplete or
invalid live gate is `FAIL`, never `NOT RUN` or PASS.

### 8.1 Evidence and safety rules

- [ ] A **separate deployment approval** is recorded as
  `<APPROBATION_DEPLOIEMENT>` before any staging change or live send.
- [ ] Staging is `https://staging.cedric-lejeune.fr`, with a disposable DB,
  disposable outbox/calendar data and a rollback plan. This staging URL is
  intentionally documented and may appear in evidence; the nondisclosure rule
  concerns the **SMTP server host/identifiers**, not this staging URL.
- [ ] The user supplies `<SMTP_HOST>`, `<SMTP_PORT>`, `<FROM_CANONIQUE>`,
  `<USERNAME>` and `<PASSWORD>` only at verification time through an approved
  secure channel. These placeholders are never replaced in this file, tickets,
  screenshots, logs, copied commands or other artifacts.
- [ ] The SMTP key is dedicated to SMTP, contains exactly 32 raw bytes or 64
  hex characters, and is provisioned only at `/etc/bookie/bookie-smtp-key`;
  its value is never recorded.
- [ ] For a systemd credential, the source is `root:root` with mode `0600` and
  `LoadCredential=bookie-smtp-key:/etc/bookie/bookie-smtp-key` is enabled only
  after that source exists.
- [ ] For a direct `BOOKIE_SMTP_KEY_FILE=/etc/bookie/bookie-smtp-key`, the file
  is owned by the runtime identity with mode `0600`: `bookie:bookie` for the
  supplied unit, or `65534:65534` for scratch. Only that identity can read it;
  no group/other read bits or broader mode are allowed.
- [ ] No real cloud metadata endpoint is contacted. Network denial cases use
  automated tests or non-routed documentation addresses only.
- [ ] Evidence contains counts/statuses, not message bodies, recipients,
  passwords, ciphertext, key material or raw SMTP server responses.

### 8.2 Admin and migration checks on a disposable instance

#### GET, validation and write-only password

- [ ] Unauthenticated `GET /admin/smtp` requires login; authenticated GET
  returns 200. Invalid/missing CSRF on each POST is rejected.
- [ ] A new form shows port `587` and `allow_private` off. Host, port, FROM,
  username, `has_password`, `allow_private` and sanitized import/runtime
  statuses are visible; no password or ciphertext occurs in HTML.
- [ ] FROM accepts only a canonical addr-spec. A display name, angle-addr or
  comment form is rejected; username and password must be supplied together.
- [ ] After a verified save, an empty password field with a nonblank, trimmed
  username plus a successful `test-save` preserves the old secret. The same
  username + blank password is rejected when no old secret exists. A nonblank
  password requires a nonblank username and replaces the secret; the password
  remains absent from the redisplayed form and logs.
- [ ] An empty password with a blank username is refused when an old secret
  exists. `clear-auth` is the explicit removal path; blank/blank with no old
  secret remains a no-auth candidate.
- [ ] In a fresh 60-second limiter window, five valid-auth/CSRF test requests
  are accepted for processing and the sixth receives `429` plus `Retry-After`.
  Use an invalid port so these limiter checks perform no network send.
- [ ] Automated evidence, not a manual timing claim, covers the shared admin
  mutex, clear/test-save races and exact tested-transport activation.
- [ ] Observe a real restart loading the committed DB state after an admin
  mutation; record this only as committed-state restart recovery.
- [ ] A real post-commit/pre-swap panic remains `NOT RUN` without an approved
  fault-injection hook. Restart evidence must not be marked as coverage of
  that panic window.

#### Tolerant one-time legacy import

Run these cases with separate disposable DBs and non-secret fixtures:

- [ ] Absent/empty legacy configuration, or a table whose values are all
  null/blank strings, produces marked status `empty`, no settings row and no
  email.
- [ ] In a partial nonempty configuration, blank username/password values count
  as absent; blank host/FROM values are missing required values; blank port or
  allow_private values are invalid. Only omitted/null port defaults to `587`
  and omitted/null allow_private to `false`; the all-null/blank-string table
  case is marked `empty` before these field rules.
- [ ] Partial, wrong-type and malformed nonempty configurations produce only
  sanitized `invalid` status, no success marker and no new plaintext; boot and
  calendar continue, email stays pending, and a later boot retries.
- [ ] A valid import writes one row with `delivery_verified=false` and status
  `imported_unverified`; it sends nothing. Restart does not duplicate it or
  overwrite later admin changes.
- [ ] Before admin verification, due email rows remain `pending` with unchanged
  attempts/retry timestamps while due calendar rows can progress.
- [ ] An existing admin row without a marker is preserved and marked
  `existing`; legacy values are not parsed and no legacy key is needed.
- [ ] Once the marker exists, even malformed legacy values are ignored. Invalid
  TOML syntax/core configuration is not claimed to be covered by this tolerant
  SMTP loader.

#### Missing/wrong key, rotation and recovery

- [ ] After `systemctl restart bookie` (or an ordinary process/container
  restart) with an existing ciphertext and a missing/wrong key, GET shows only
  a sanitized key error (GET itself does not decrypt); boot/calendar continue
  and email remains pending without claims/attempts. There is no application
  reload alternative.
- [ ] Blank-password preservation with a nonblank username fails closed with
  that wrong key. A nonblank replacement password followed by a successful
  real `test-save` recovers using the new key without decrypting the old
  secret.
- [ ] Restoring the former correct key and restarting also recovers the old
  ciphertext. Rotation is not recorded as automatic re-encryption.
- [ ] `clear-auth`, `clear` and a no-auth write work with no key. Already
  running/old snapshots are not assumed to lose credentials until replacement
  or restart.

#### Test-save failure and success

- [ ] Establish a working old account first. A failed candidate test shows a
  sanitized error, does not replace DB settings and leaves the old account
  active; a subsequent booking email still uses that old account.
- [ ] A successful candidate sends one real message from canonical FROM to the
  same FROM, then shows verified status. A subsequent outbox message uses the
  new account/snapshot.
- [ ] A DB failure after a successful candidate send is not reported as a
  distributed DB+RAM rollback: the old snapshot remains active and the test
  message may already have been accepted.

### 8.3 Approved staging run — `staging.cedric-lejeune.fr`

Perform these steps in order on the disposable staging instance. If approval
or a real observation is absent and no attempt was made, mark the affected item
`NOT RUN`; never infer it from another environment. An attempted incomplete or
invalid live gate follows the `FAIL` rule in §8.4 instead.

1. **Open the admin page.**
   - [ ] Sign in at `https://staging.cedric-lejeune.fr/admin/login` with both
     the configured admin username and password, then open `GET /admin/smtp`.
     Record only sanitized import/runtime statuses and non-secret field state.
     Confirm the password field is never populated.

2. **Observe a real legacy import as unverified.**
   - [ ] Immediately before this approved run, provide the user-supplied legacy
     values through the secure channel on the disposable staging boot. Do not
     write them into the checklist or a copied command.
   - [ ] After boot, GET shows `imported_unverified` / unverified and
     `delivery_verified=false`. No import test email arrives.
   - [ ] Record before/after counts for due email and calendar rows. After a
     scheduler/cron pass, email rows remain pending with unchanged attempts and
     retry times; calendar rows continue. Do not dead-letter email merely
     because legacy SMTP is unreachable.

3. **Run the real admin test-save, self-addressed to FROM.**
   - [ ] Enter `<SMTP_HOST>`, `<SMTP_PORT>` (587 unless the user supplies another
     port), `<FROM_CANONIQUE>`, `<USERNAME>` and a nonblank `<PASSWORD>` only in
     the browser at verification time. Enable `allow_private` only if the
     approved server explicitly requires one of the exact LAN ranges in
     `docs/DEPLOY.md` §8.5.
   - [ ] Submit **Tester et enregistrer**. Observe one real message from FROM to
     the same FROM in the approved test mailbox, then verified runtime status.
   - [ ] Confirm that no password/ciphertext/raw SMTP response appears in HTML,
     logs or captured evidence. Confirm a subsequent reservation email leaves
     through the outbox, not an inline booking request.
   - [ ] Remove legacy plaintext now under the approved host policy. If the
     secret may have been exposed, rotate it with the provider and repeat a
     successful nonblank `test-save` before continuing. Use only non-secret
     dummy legacy fixtures for the remaining anti-reimport checks.

4. **Prove failure does not replace the working account.**
   - [ ] Record the current non-secret settings. Submit a failing candidate;
     a safe network-policy case is host `192.0.2.1` (documentation range,
     always blocked), with no real server or credential.
   - [ ] Observe a sanitized failure and unchanged old settings. Generate a
     disposable booking and verify that its outbox email still uses the old
     active account. Do not describe a blocked candidate as a successful live
     delivery test.

5. **Check outbox quotas while the account is still verified.**
   - [ ] On a disposable backlog with at least 25 due rows in each category,
     observe a verified pass select at most 50 total with 25 calendar / 25
     email. Separately, with only one category backlogged, observe the other
     category's unused quota filled dynamically from the available backlog.
     Record `NOT RUN` if the required backlog was not created.

6. **Exercise `clear-auth`, restart, then `clear`, restart.**
   - [ ] Before each clear, record outbox row counts/statuses without message
     content. On a disposable marker test, have a non-secret dummy/malformed
     legacy section present so anti-reimport is actually exercised.
   - [ ] Submit `clear-auth` with confirmation. Verify username/password are
     gone; host, port, FROM and `allow_private` remain; runtime is no-auth and
     unverified. The action sends nothing and needs no key. New due email stays
     pending while calendar work continues with the preserved FROM.
   - [ ] Run `systemctl restart bookie` (or the approved ordinary
     process/container restart). Verify no legacy reimport, the same
     no-auth/unverified state, preserved marker and preserved outbox.
   - [ ] Submit `clear` with confirmation. Verify the singleton is deleted and
     runtime is `unconfigured`; the action sends nothing, needs no key and
     preserves marker/outbox. Calendar continues; without FROM, VEVENT omits
     `ORGANIZER` with a warning rather than dead-lettering for that cause alone.
   - [ ] Restart again with `systemctl restart bookie` (or the approved ordinary
     process/container restart) while the dummy legacy section is still
     present. Verify no row is reimported, runtime remains unconfigured and
     outbox rows remain. Remove the dummy legacy source afterwards.
   - [ ] Note that an already-started drain may finish on its old snapshot after
     a clear/test-save; do not claim instantaneous cut-over. After a suspected
     post-commit/pre-swap crash, use restart only to verify that the committed
     DB state is loaded; do not claim real panic coverage without a hook.

7. **Clean up secrets and preserve honest limitations.**
   - [ ] Confirm legacy plaintext was removed and any exposed secret rotated;
     handle old backups/checkpoints/WAL as potentially sensitive. New ciphertext
     does not sanitize those older artifacts.
   - [ ] Record that an ambiguous SMTP result can be followed by a duplicate on
     a later outbox retry, and that a detached DNS resolver may finish after the
     30-second deadline without any later pin/connect/send when DNS expired.

### 8.4 Env-gated live SMTP test (approved staging only)

This automated test is separate from dashboard runtime configuration. Use
**only** `BOOKIE_LIVE_SMTP=1`, `BOOKIE_LIVE_SMTP_HOST`,
`BOOKIE_LIVE_SMTP_PORT` (default 587 **only when absent**),
`BOOKIE_LIVE_SMTP_FROM`, `BOOKIE_LIVE_SMTP_USERNAME` and
`BOOKIE_LIVE_SMTP_PASSWORD`.

- [ ] With `BOOKIE_LIVE_SMTP` deliberately absent, record an honest skip as a
  voluntary `NOT RUN`, with no live send and no real credentials required.
- [ ] With gate `1`, any absent, empty or blank HOST, FROM, USERNAME or PASSWORD
  is a sanitized test failure: record `FAIL`, never PASS and not `NOT RUN`.
  A present PORT that is empty, invalid, outside `1..=65535` or `0` likewise
  records `FAIL`; only an absent PORT defaults to `587`. Failure output may
  name the variable but must not display its value.
- [ ] After separate approval and with a complete valid gate, run the command
  template in `docs/DEPLOY.md` §8.8 with user-supplied values only in the
  secure verification shell. The message is self-addressed to FROM; observe a
  real result, never a fabricated pass. Unset all six variables afterwards.
- [ ] Attach no rendered SMTP environment, password, raw SMTP response or SMTP
  server host/identifier to the artifacts. The intentionally documented URL
  `https://staging.cedric-lejeune.fr` is allowed; it is not the SMTP server
  identifier covered by this restriction.

---

## Sign-off

- [ ] §0 prerequisites pass
- [ ] §1 Radicale: caldav-test all-ok, busy exclusion, unreachable + zero
      slots, self-heal
- [ ] §2–§5 each run by a human with a real account (or explicitly waived
      with a reason recorded here)
- [ ] §6 documentation check passes
- [ ] §7 all three no-slot states observed and distinct
- [ ] §8 SMTP admin/migration checks have actual PASS/FAIL/NOT RUN evidence
- [ ] §8 staging ran only after separate approval; the real self-addressed
      test-save and clear/restart observations are recorded without secrets
- [ ] §8 live test used only the documented variables; gate-absent skip is
      NOT RUN and every incomplete/invalid gate=1 attempt is FAIL, never PASS
- [ ] `cargo test` green (includes the docs contract suite)