# Booking Flow Reference — Kairntech + Infomaniak/kMeet

**Captured:** 2026-12-14 · **Method:** live analysis of a production booking page (frontend fully public, backend closed)
**Status:** prior-art reference — feeds Phase 2 (CalDAV provider matrix), Phase 3 (self-service semantics), and backlog 999.1 (kMeet preset)

## 1. The app

`meeting.kairntech.com/vincent` — personal booking page of Vincent Nibart (Kairntech).

- **Frontend:** a single Alpine.js 3.14.9 component (`public.js`, 341 lines, no build step), hash routing `#/` → `#/t/<slug>` → `#/m/<token>`; i18n fr/en/de; dark/light theme; honeypot `website` field; `?ref=` partner tracking.
- **Backend:** Python/uvicorn (FastAPI-style `detail` errors), static files served from the same process. Not open source (nothing on github.com/kairntech).
- **Video:** Infomaniak kMeet links (`kmeet.infomaniak.com/kairntech-<hex>`).

## 2. Public API contract (probed live 2026-12-14)

| Endpoint | Semantics |
|---|---|
| `GET /api/public/info?page=<slug>` | host_name, lang, types[] (slug, title, title_en, duration, video, location) |
| `GET /api/public/slots?page=&type=` (or `?token=`) | `{slots: [ISO-8601 UTC, 30-min grid]}` — computed live from the calendar |
| `POST /api/public/bookings` | `{page, type, start, name, email, company, message, lang, timezone, ref, website}` → booking + token |
| `GET /api/public/bookings/<token>` | `{status: confirmed\|cancelled, changeable, type, …}` |
| `POST /api/public/bookings/<token>/move` | `{start}` → reschedule |
| `POST /api/public/bookings/<token>/cancel` | cancel |
| `POST /api/public/visits` | `{ref}` partner tracking |

HTTP semantics: **409** = slot just taken (client reloads slots), 422 invalid, 429 rate-limited, **503 "calendar temporarily unavailable"** → slots are live-computed and fail-closed on calendar outage.

## 3. Infomaniak integration — two paths

### 3a. Calendar: standard CalDAV (already covered by Bookie's constraint)

- kSuite exposes CalDAV/CardDAV at **`sync.infomaniak.com`**; credentials = Infomaniak username + **application passwords** generated at `config.infomaniak.com` (per-service).
- **Zero Infomaniak-specific code needed for Bookie** — the generic CalDAV client (Phase 2) handles it. Action: add Infomaniak to the provider interop matrix + manual test checklist (Phase 2 exit criterion).
- Source: infomaniak.com support FAQ, "kSuite (iOS): Manually synchronize contacts and calendars via CardDAV and CalDAV".

### 3b. Video: kMeet zero-API URL building → backlog 999.1

- Infomaniak developer docs (`POST /1/kmeet/rooms`): *"If you just want to create a room you don't need any API calls, you can build a conference URL by adding a unique identifier to your kMeet instance url (eg: kmeet.infomaniak.com/${MY_VERY_SECRET_CONFERENCE_ID})"*. Rooms materialize lazily on join.
- The Kairntech app's links (`kairntech-<16 hex>`) match this pattern → almost certainly built URLs, no API calls.
- **Fits D-09 exactly** ("no API-created meetings"): a `kmeet` preset would generate `https://{kmeet_host}/{prefix}-{slug}-{code}` with a configurable host, like `jitsi_host`. Already expressible today via `custom` templates; a preset makes it first-class for Infomaniak hosts. → **backlog 999.1**.
- The full REST API (`api.infomaniak.com/1/kmeet/rooms`, scope `kmeetworkspace:calendar`) also creates the calendar event with moderator settings — out of scope (proprietary API), noted for completeness.

## 4. Design details worth borrowing for Bookie

1. **Flat UTC slot list + client-side grouping** by visitor timezone (day keys computed in UTC to dodge DST bugs) — matches Bookie's time model; keep the slots API response dumb.
2. **409 → auto-reload slots** client-side (Bookie has SlotTaken→409; the page should reload the day strip on it).
3. **503 state distinguished** from "fully booked" — Bookie's Phase 2 already requires this distinction; Kairntech confirms it in production.
4. **Token self-service shape** (`GET /bookings/<token>`, `/move`, `/cancel`) mirrors Phase 3's token links; the `?token=` variant of the slots endpoint is a clean reschedule-availability pattern.
5. **Honeypot `website` field** for spam (zero CAPTCHA — consistent with the anti-features list).
6. Localized server errors (`detail: {fr, en}`) — Bookie is EN-first; skip.
7. `?ref=` partner tracking + `POST /visits` — analytics-lite, cookie-free; nice-to-have, not v1.

## 5. Phase mapping

- **Phase 2:** Infomaniak into the provider matrix + manual test checklist (3a); confirm fail-closed 503 semantics against a real kSuite account.
- **Phase 3:** token self-service API shape (§2 item 4); 409→reload UX (§4 item 2).
- **Backlog 999.1:** kMeet preset (3b).

## Sources

- Live probe 2026-12-14: `public.js` + `page.html` (public frontend), `/api/public/info`, `/api/public/slots`, HTTP headers (`server: uvicorn`).
- Infomaniak FAQ: kSuite CalDAV/CardDAV manual sync (sync.infomaniak.com, app passwords via config.infomaniak.com).
- Infomaniak developer portal: `POST /1/kmeet/rooms` — zero-API room URL building quote.