# Phase 3: Race-Proof Booking + Tokenized Self-Service - Context

**Gathered:** 2026-12-16
**Status:** Ready for planning

<domain>
## Phase Boundary

Phase 3 delivers two things, both building on the booking flow that already shipped in Phases 1–2:

1. **Proven race-free slot claim (BOOK-03).** The claim transaction already exists (`book()` in `src/booking/service.rs`: `BEGIN IMMEDIATE` + the partial unique index `ux_bookings_slot` as arbiter). Phase 3's job is to *prove* it holds under a 20-way concurrent booking test against a single slot — exactly one winner, with the DB index (not application checks) as the arbiter.

2. **Tokenized self-service reschedule + cancel (BOOK-04, BOOK-05, SEC-01).** Visitors reschedule or cancel their *own* booking through secure, single-use, scoped, expiring token links. The `booking_tokens` table (migration 0003) already exists: `token_hash` (sha256, UNIQUE — plaintext never stored), `expires_at`, `used_at`, `kind IN ('reschedule','cancel')`.

**In scope:** BOOK-03, BOOK-04, BOOK-05, SEC-01; reschedule/cancel token generation, validation, and the visitor-facing pages; the confirmation-page ownership-proof security constraint below.

**Out of scope:** confirmation/reminder *email delivery* (Phase 4 — Phase 3 surfaces the same tokenized links on the confirmation page instead); host-side cancel/reschedule in the dashboard (Phase 6); admin auth hardening beyond what self-service requires.
</domain>

<decisions>
## Implementation Decisions

### Token delivery (D-16)
- **D-16 (user locked 2026-12-16):** Reschedule/cancel token links are surfaced on the **existing confirmation page** (`/h/{host}/{event}/book/{id}`) in Phase 3. Phase 4 will email the *same* tokenized links. Phase 3 sends no email — the outbox/SMTP work stays in Phase 4.

### Reschedule semantics (D-17)
- **D-17 (user locked 2026-12-16):** Rescheduling **moves the booking in place** — same booking id, new start time. It is *not* cancel-and-rebook. The consumed reschedule token is single-use; the booking's prior tokens are invalidated and a **fresh reschedule + cancel token pair** is issued for the new slot, and the booking row's `video_url` is **regenerated** for the new time. The old slot is released (becomes bookable) and the new slot is re-validated through the *same* claim path (`book()`'s overlap re-check + unique-index arbiter), per success criterion 2.

### Token expiry (D-18)
- **D-18 (user locked 2026-12-16):** Tokens are valid **until the event starts** — `expires_at` is the meeting's start time (UTC). A link is dead once the meeting time passes. No fixed day-count window, no per-host configurability in Phase 3.

### Rejected-token UX (D-19)
- **D-19 (user locked 2026-12-16):** An invalid token renders a **distinct friendly page per cause**: expired, already used, and wrong-action (e.g., a reschedule token presented to the cancel route). No generic "invalid link" page. Success criterion 4 requires "clear page state" for each.

### Security constraint surfaced during discussion (NOT a user decision — MANDATORY for researcher/planner)
The confirmation page is **not access-controlled**: `booking_id` is a sequential integer in the URL, and the `visitor` value is a *timezone* cookie (D-04, deliberately not HttpOnly) — there is no session, owner check, or auth (`src/http/public.rs:866`). As shipped, anyone who guesses a `booking_id` can view that booking's confirmation (attendee name, email, notes, video_url). With D-16 putting tokenized reschedule/cancel links on that page, **the tokens become enumerable by non-owners** — a caller could cancel or reschedule someone else's booking. **Phase 3 must add ownership proof for self-service** (e.g., an unguessable per-booking confirmation secret embedded in the post-booking redirect and in the Phase 4 email links, so the confirmation/reschedule/cancel pages are reachable only with the secret/token). This is a hard requirement implied by SEC-01 + D-16, and it also closes the pre-existing PII enumeration. Researcher/planner MUST resolve the access-control model and add a threat-model entry. **User confirmed 2026-12-16 (option A): ownership proof ships in this phase alongside the tokenized links — not deferred to Phase 4.**

### Claude's Discretion
- Token generation width, hashing, and storage mechanics (must satisfy ≥128-bit entropy + sha256-at-rest per the 0003 precedent).
- Exact page copy/layout for the rejected-token states (within D-19's distinct-states requirement).
- How the 20-way concurrency test is structured (tokio tasks; assertion that exactly one booking succeeds).
</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Requirements & roadmap
- `.planning/ROADMAP.md` — Phase 3 success criteria (1–4): 20-way concurrency → one winner; reschedule moves + re-validates through the claim path; cancel frees the slot; tokens ≥128-bit/scoped/expiring/single-use with clear rejection states.
- `.planning/REQUIREMENTS.md` — BOOK-03, BOOK-04, BOOK-05, SEC-01.

### Existing booking + token machinery (build on these — do not duplicate)
- `src/booking/service.rs` — `book()` claim transaction: `conn.begin_with("BEGIN IMMEDIATE")`, overlap re-check, slot re-validation via `compute_slots`, INSERT arbitrated by `ux_bookings_slot` (UNIQUE violation → `BookingError::SlotTaken`). Reschedule must reuse this claim path.
- `migrations/0002_bookings.sql` — `bookings` table (`status` pending/confirmed/cancelled, `cancelled_at`, `attendees_json`, `video_url`) + **partial** unique index `ux_bookings_slot ON bookings(event_type_id, local_start) WHERE status IN ('pending','confirmed')` — cancelled rows free the slot (criterion 3).
- `migrations/0003_outbox_tokens.sql` — `booking_tokens` (`booking_id`, `kind IN ('reschedule','cancel')`, `token_hash` sha256-hex UNIQUE, `expires_at`, `used_at`) + `email_outbox`. Token precedent (MoriNet 0003): store hashes; plaintext exists only in the emailed/surfaced link.
- `src/http/public.rs:866` (`confirmation`) and `:1189` (`confirmation_view`) — the confirmation page + its **unauthenticated, sequential-id** access model (the security-constraint site).

### Prior-phase decisions carried forward
- `.planning/phases/999.1-kmeet-video-preset-zero-api-room-urls/999.1-CONTEXT.md` — D-15 (video modes) and D-09 (video link generated at confirmation, stored on the booking row — relevant to D-17's video regeneration).
</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `book()` claim transaction (BEGIN IMMEDIATE + unique-index arbiter) — reschedule reuses it to move a booking and re-validate the new slot.
- `booking_tokens` table (0003) — hashed, expiring, single-use tokens already modelled.
- `video_url_for(...)` (pure, no I/O) — regenerate `video_url` on reschedule (D-17).
- `random_code(8)` (src/video.rs) — **CAUTION: ~41 bits (36^8). Insufficient for SEC-01's ≥128-bit tokens.** Phase 3 needs a wider generator (e.g., 16 random bytes → 32 hex chars, or an equivalent rand-0.10 draw); do NOT reuse `random_code(8)` for tokens.

### Established Patterns
- Claim = `BEGIN IMMEDIATE` + partial unique index as the final arbiter (TM-P1-01). Application overlap checks are an early-out, never the guarantee.
- Tokens stored as sha256 hashes; plaintext exists only in the link (0003 precedent).
- Fail-closed availability (Phase 2): reschedule re-validation must fail closed if the calendar is unreachable.

### Integration Points
- New reschedule/cancel handlers in `src/http/public.rs` (token-gated).
- Confirmation page renders the reschedule/cancel links (D-16) — and must gain the ownership-proof gate (security constraint).
- `booking_tokens` reads/writes; `bookings.status` → cancelled + `cancelled_at` on cancel.
</code_context>

<specifics>
## Specific Ideas

No specific design references — open to standard approaches, subject to the security constraint (ownership proof) and the ≥128-bit token requirement above.
</specifics>

<deferred>
## Deferred Ideas

- Email delivery of the tokenized links (confirmation/reminder emails) — **Phase 4**.
- Host-side cancel/reschedule from the dashboard — **Phase 6**.
- Visitor-initiated "resend / get a new link" — likely Phase 4 (with email); out of Phase 3 scope.
</deferred>

---

*Phase: 3-Race-Proof Booking + Tokenized Self-Service*
*Context gathered: 2026-12-16*