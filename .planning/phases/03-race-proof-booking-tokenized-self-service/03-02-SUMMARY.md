---
one_liner: "SEC-01 ownership proof: 128-bit confirmation secrets gate booking pages, enumeration closed"
requirements_completed: [SEC-01]
---

# Wave 2 Summary: Ownership Proof

## What was delivered

**Migration 0007** adds `confirm_secret_hash TEXT` column to `bookings` with a UNIQUE index. The plaintext secret is NEVER stored — only its sha256 hex hash. Pre-migration rows with NULL secret fail closed to 404.

**Secret issuance** in `book()`: generates a 128-bit secret (16 rand bytes → 32 hex chars) inside the claim transaction, stores only the sha256-hex hash, returns the plaintext once via `ClaimedBooking { row, confirm_secret }`.

**HTTP gate**: POST /book redirect now carries `?s=<secret>` (both plain 303 and htmx hx-redirect paths). The confirmation page AND `calendar.ics` route are reachable only with a secret matching the booking's stored hash — missing, wrong, or NULL secret renders the standard 404 page (no enumeration oracle).

**Call sites updated**: `tests/walking_skeleton.rs` parses the booking id out of the new Location (query-string aware), `tests/race_proof.rs` builds the new claim shape, `tests/caldav_seeding.rs` migration count updated 6→7.

## Tests

- 205 tests passing (203 baseline + 2 race_proof from 03-01)
- Gate green: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`

## Deviations

None. The plan's scope was executed as written.

## Decisions

- **PD-25 (ownership-proof shape)**: new nullable column on `bookings` (not a separate table) — the secret is strictly 1:1 with the booking row, no independent lifecycle, keeps the lookup a single indexed query.
- **PD-25b (secret carrier)**: query parameter `?s=<32-hex-chars>` on the post-booking redirect — keeps the existing route table untouched, lets 03-03's token routes own the path namespace.
- **PD-25c (verification mechanics)**: handler computes `hex(sha256(s))` in Rust (sha2 0.10 + hex 0.4, both already dependencies) and compares via SQL equality — timing side-channel accepted as residual (TM-P3-04).

## Lessons

- The secret travels in URLs (browser history, Referer) — accepted residual for email-link self-service (same posture as Phase 4 token links).
- Fail-closed NULLs for legacy rows is acceptable for a pre-production project and strictly safer than a legacy bypass that would keep the enumeration hole open.
- The confirmation page is unauthenticated today — `booking_id` is a sequential integer in the URL and the visitor cookie is only a timezone (D-04). This plan closes the PII enumeration hole (TM-P3-02) that 03-CONTEXT marks MANDATORY.