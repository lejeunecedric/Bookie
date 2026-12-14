# Phase 2: Real Availability — UI Design Contract (delta)

**Gathered:** 2026-12-14
**Source:** user decision D-14 (2026-12-14) — "pour l'UI reprend celle du site
checké aujourd'hui" → the Kairntech booking site (meeting.kairntech.com,
analyzed live 2026-12-14) is the design reference.
**Grounding:** `.planning/research/BOOKING-FLOW-REFERENCE.md` §1/§2/§4 (live
probe + production-validated patterns).

## Relationship to the Phase 1 contract

`01-UI-SPEC.md` REMAINS the base contract (day strip, grouped slot grid,
timezone selector, confirmation page, .ics download, visual identity:
minimal/clean, system fonts, light/dark via prefers-color-scheme, single
accent color). This file adds the **Phase 2 deltas only**. Stack unchanged:
askama server-rendered + vendored htmx — no SPA, no JS build step, no visual
clone of the reference (Kairntech is closed-source; we borrow its
production-validated *state semantics*, not its markup).

## The three BOOK-06 no-slot states

When a day (or the whole page) has zero bookable slots, the visitor must be
able to tell WHY. Three distinct states, never conflated:

### 1. Calendar unreachable (fail-closed, D-13)
- **Trigger:** any enabled CalDAV connection unreachable AND its busy-cache
  TTL expired.
- **Presentation:** prominent banner at the top of the slot area —
  "Calendar temporarily unavailable — no slots can be shown right now.
  Please try again shortly." Slots are hidden entirely (zero bookable),
  never a false "fully booked" claim.
- **Tone:** informative, not alarming; no red/error styling — this is the
  host's infrastructure having a bad day, not the visitor's fault.
- **Recovery:** htmx re-fetch of the day strip on a poll interval
  (~60 s) so the page self-heals when the calendar returns; manual
  "Try again" affordance as well.
- **Reference:** Kairntech production distinguishes its 503
  "calendar temporarily unavailable" state from "fully booked"
  (BOOKING-FLOW-REFERENCE.md §4 item 3).

### 2. Fully booked
- **Trigger:** calendar reachable and healthy, but every candidate slot
  collides with existing busy time or confirmed bookings.
- **Presentation:** empty state in the slot grid — "Fully booked" +
  a nudge to check other days on the strip or another event type.
- **Tone:** neutral/factual; this is a success state for the host.

### 3. Rules-exclude
- **Trigger:** calendar healthy, but the day/slot range is excluded by
  rules — blocked-day override, outside custom weekly hours, minimum-notice
  window closed, booking window elapsed, or per-event hours leave no slots.
- **Presentation:** empty state — "No availability" + the operative reason
  when cheaply derivable from engine reason codes (e.g. "Booked out of
  advance window" for min-notice, "Day blocked" for overrides). DASH-03
  (Phase 6 troubleshooter) will deepen the reason-code surface; Phase 2
  ships the user-visible distinction only.
- **Tone:** neutral/factual.

## Day-strip semantics

- Days with zero slots stay visually disabled (Phase 1 behavior) but now
  carry a `title`/`aria-label` reason hint per state above where derivable.
- The strip must never render a day as bookable while any enabled calendar
  is in the unreachable state (fail-closed applies to the whole page).

## Accessibility & invariants

- Banner uses `role="status"` (self-healing info) — not `role="alert"`.
- State is conveyed by text, never color alone (light/dark safe).
- Invariant (locked by tests): in the unreachable state, the rendered slot
  count is exactly zero; a reachable-but-busy day never shows the
  unreachable banner.

## Explicitly NOT in Phase 2 UI scope

- Full visual overhaul of the Phase 1 page toward Kairntech's look
  (type-cards-first flow) — out of phase scope; revisit as a backlog item
  if desired.
- Token self-service pages / 409→auto-reload UX — Phase 3 (BOOK-06 states
  only here).
- Localized error copy — EN-first (BOOKING-FLOW-REFERENCE.md §4 item 6:
  skip localized detail objects).