# Phase 3: Race-Proof Booking + Tokenized Self-Service - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-16
**Phase:** 3-Race-Proof Booking + Tokenized Self-Service
**Areas discussed:** token delivery, reschedule semantics, token expiry, rejected-token UX

---

## Token delivery (D-16)

| Option | Description | Selected |
|--------|-------------|----------|
| Confirmation page now, email in Phase 4 | Show reschedule/cancel links on the existing confirmation page; Phase 4 emails the same links | ✓ |
| Endpoints + pages only | Build token endpoints/pages; surface links in a later phase | |
| Minimal email in Phase 3 | Pull minimal email sending into Phase 3 just for these links | |

**User's choice:** Show the links on the confirmation page now; Phase 4 emails the same links.
**Notes:** Keeps self-service visitor-facing in Phase 3 without pulling Phase 4's outbox/SMTP work forward. Surfaces the confirmation-page ownership-proof constraint (see CONTEXT.md security constraint).

---

## Reschedule semantics (D-17)

| Option | Description | Selected |
|--------|-------------|----------|
| Move in place | Same booking id, new time, fresh tokens + regenerated video link | ✓ |
| Cancel + rebook | Cancel the old booking, create a new one (both rows kept) | |

**User's choice:** Move in place — same booking id, new time, fresh tokens + regenerated video link.
**Notes:** Preserves booking identity/audit; token rotation limits exposure; `video_url` regenerated for the new slot.

---

## Token expiry (D-18)

| Option | Description | Selected |
|--------|-------------|----------|
| Until event starts | Link dies once the meeting time passes | ✓ |
| Fixed window (e.g. 30 days) | Same window regardless of event time | |
| Configurable per host | Host sets the lifetime | |

**User's choice:** Until the event starts.
**Notes:** `expires_at` = meeting start (UTC). No per-host config in Phase 3.

---

## Rejected-token UX (D-19)

| Option | Description | Selected |
|--------|-------------|----------|
| Distinct friendly pages | Separate pages for expired / already used / wrong action | ✓ |
| Generic invalid page | One "this link is invalid" page | |

**User's choice:** Distinct friendly pages for each case.
**Notes:** Success criterion 4 requires "clear page state" per rejection cause.

---

## Claude's Discretion

- Token generation width/hashing/storage (must be ≥128-bit + sha256-at-rest).
- Rejected-token page copy/layout (within D-19).
- 20-way concurrency test structure.

## Deferred Ideas

- Email delivery of links (Phase 4); host-side cancel/reschedule (Phase 6); visitor "resend link" (likely Phase 4).

## Security finding (surfaced during scout, flagged to user)

The confirmation page is unauthenticated (sequential `booking_id`; `visitor` is a timezone cookie, D-04). D-16's links on that page make the tokens enumerable → Phase 3 must add ownership proof (an unguessable per-booking confirmation secret). Recorded as a MANDATORY constraint in CONTEXT.md; user informed before planning proceeds.

## Plan gates (2026-12-16) — form cancelled, defaults applied

Gate form (research? + UI-SPEC?) was cancelled; user replied "go" + "be extra concise" after seeing the recommendations:
- **Research: SKIPPED** (brownfield — claim transaction, booking_tokens, confirmation page already exist; precedent: only Phase 2 researched, for the new CalDAV protocol).
- **UI-SPEC: --skip-ui** (modest server-rendered pages on existing askama patterns; reschedule reuses the slot picker; security gate covers rejection-state safety).

Both were the recommended options; override anytime before execution.