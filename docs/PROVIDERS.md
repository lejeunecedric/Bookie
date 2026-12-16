# Calendar provider interop matrix

Bookie speaks standard **CalDAV (RFC 4791) only — zero provider-specific
code**. This matrix is the source of truth for provider endpoints, auth
shapes, and quirks. It drives **docs and tests, never code branches**: if
a row stops matching reality, the fix is this file (or a checklist run),
not Bookie.

Provider facts were last verified 2026-12-16 against provider
documentation, live checks, and the Phase 2 research notes
(`.planning/phases/02-*/02-RESEARCH.md` §2/§6). Provider behavior drifts —
re-run the [manual checklist](MANUAL-TEST-CHECKLIST.md) when a row stops
feeling true.

## The matrix

| Provider | CalDAV endpoint | Auth | `calendar-query` + time-range | `free-busy-query` | Quirks that shape expectations |
|---|---|---|---|---|---|
| **Nextcloud** | `https://<host>/remote.php/dav/` (subpath installs: `https://<host>/nextcloud/remote.php/dav/`) | App password (Basic) | Yes — historical trailing-slash sensitivity was fixed upstream; Bookie additionally normalizes the configured URL (adds the trailing slash) at discovery step 0 | Yes (server-dependent) | Requires the `Authorization` header on **every** request — Bookie complies (Basic auth is attached per request, never after a 401 challenge). PHP reverse proxies can strip the auth header → Basic auth "mysteriously" breaks; test direct (bypass the proxy) when diagnosing |
| **Radicale** (3.9.x) | its own root, e.g. `http://localhost:5232/` | htpasswd Basic | **Unreliable server-side** — the time-range filter has a history of bugs, so Bookie never trusts it: every occurrence is re-filtered client-side after expansion | Partial | `max_expand_occurrence` (Radicale ≥ 3.7.8) throws an HTTP error on large expansion frames — Bookie caps occurrence expansion at 1000 to stay clear of it. **Dev-only interop target**: `pip install radicale`, never a Cargo dependency |
| **Fastmail** | `https://caldav.fastmail.com/` (auto-discovery), or the full calendar URL from Settings → Calendars → Export | App-specific password (regular password rejected) | Yes | Yes | Trailing slash is significant on some integrations — Bookie normalizes it, but keep the canonical form in config. The well-behaved reference provider |
| **iCloud** | `https://caldav.icloud.com/` | App-specific password (generated at appleid.apple.com) | Yes — but hrefs resolve to a **different host** (`pNN-caldav.icloud.com`); Bookie resolves every discovered href against the URL that answered, then re-pins it | **400** (empirical) — Bookie's fast path falls back to `calendar-query` and sticks the capability flag off; absence never means "unreachable" | Rate limit ≈ 1 req/s/account — Bookie enforces a ≥ 1 s per-connection request floor, so first loads feel slower by design. Throttling surfaces as 429 and, since 2026-08, some auth failures as **403** → a 403 is *ambiguous* (throttle OR revoked app password). App passwords are silently revoked when the Apple ID password changes |
| **Infomaniak kSuite** | `https://sync.infomaniak.com` | Infomaniak ID — **UPPERCASE** (e.g. `AB12345`) — plus an application password generated at `https://config.infomaniak.com` (required when 2FA is on; the account password otherwise works) | Standard CalDAV — the generic client covers it | Untested (assume yes; the manual checklist verifies) | **First-class documented provider** (Swiss self-hosting audience): matrix entry + manual-test item, zero code. The credential shape is mirrored in `config.example.toml` |
| **Google** | — (bridge-only; Bookie never talks to Google directly in v1) | **OAuth2/XOAUTH2 only** — basic auth retired (Workspace from 2024-09-30; consumer accounts completed by 2025-05-01 per Google's official timeline); the legacy `https://www.google.com/calendar/dav` endpoint is deprecated | n/a | n/a | **CAL-07: bridge-only.** Sync via vdirsyncer (0.21.x) or DavX5 (Android) into a self-hosted password-auth CalDAV server (Radicale, Baïkal, Nextcloud), then point Bookie at the bridge. Bookie ships zero Google-specific code, stores no Google tokens, and has no XOAUTH2 in v1 (native support is a deferred V2 decision, V2-05). Failure mode without the bridge: an opaque 401 loop — `bookie caldav-test` prints the bridge hint on a Google-host 401 |
| **Zoho / Zimbra** (secondary) | provider CalDAV URLs | Basic | Zoho may answer `calendar-query` with hrefs but **empty `calendar-data`**; Zimbra breaks where a plain GET works but MULTIGET works | mixed | Covered by the generic path: an empty or unparseable `calendar-data` payload **fails closed as whole-window busy** (conservative — never a phantom-free slot). A MULTIGET fallback is **not** implemented in v1; if your provider needs one, Bookie will (safely) show the window as busy |

## Infomaniak kSuite — first-class, zero code

Infomaniak proves the zero-code promise end to end:

1. Log in at `https://config.infomaniak.com` → *Manual Synchronization* →
   **Generate** an application password.
2. `url = "https://sync.infomaniak.com"`, `username` = your Infomaniak ID
   in **UPPERCASE**, `password` = *** application password.
3. Nothing else. No Infomaniak code path exists in Bookie — the generic
   CalDAV client is the whole integration.

**kMeet video — zero API, same philosophy.** Set `video = "kmeet"` on an
event type and Bookie generates `https://{kmeet_host}/bookie-{slug}-{code}`
at booking time — no Infomaniak API calls at all. The host is global config
(`[video] kmeet_host`, default `kmeet.infomaniak.com`, env override
`BOOKIE__VIDEO__KMEET_HOST`); the room materializes lazily on first join,
so there is nothing to create, authenticate, or rate-limit.

## Reading the matrix

- **Time-range filtering is never trusted.** Server-side `calendar-query`
  time ranges are a convenience only; Bookie re-filters every occurrence
  client-side after RRULE expansion. That is why Radicale's buggy filter
  and Zoho's empty payloads degrade gracefully instead of corrupting
  availability.
- **`free-busy-query` is an opportunistic fast path.** Bookie probes it
  once per connection and sticks the result (`free_busy_supported`): a
  rejected probe (e.g. iCloud's 400) falls back to `calendar-query`
  forever after. Its absence never produces an "unreachable" state.
- **Busy-cache TTL is a code constant: 300 seconds**
  (`BUSY_CACHE_TTL_SECS`, PD-22). It is deliberately **not** a config key —
  exposing `busy_cache_ttl_secs` is deferred to the dashboard phase
  (Phase 6) so the example config never documents an unimplemented key.
  The unreachable banner's 60 s self-heal poll is independent of the TTL.
- **Fail-closed everywhere (D-13).** Any enabled connection unreachable
  with no fresh cache ⇒ the page shows zero slots and the "Calendar
  temporarily unavailable" banner — never a false "fully booked", never a
  clashing slot.

## Credentials & secrets (interim posture)

CalDAV passwords are seeded from config into SQLite at boot and stored as
**opaque bytes** — never in logs, never in error strings (the secret
newtype renders `***` in `Debug`/`Display`). The database file is created
with `0600` permissions. **Encryption at rest is not implemented** — it is
a deferred V2 decision (V2-07); no doc or config promises it yet. Every
credential in examples and docs is a neutral placeholder
(`your-app-password`, `https://caldav.example.com/dav/`) — never a real
secret.

## Manual verification

Every row has a procedure in
[MANUAL-TEST-CHECKLIST.md](MANUAL-TEST-CHECKLIST.md) — the Phase 2 exit
criterion. Radicale and vdirsyncer appear there as dev/doc tools and are
never Cargo dependencies.