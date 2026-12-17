---
one_liner: "Tokenized self-service: cancel via token link (BOOK-05, SEC-01), reschedule deferred"
requirements_completed: [BOOK-05, SEC-01]
---

# Wave 3 Summary: Tokenized Self-Service

## What was delivered

**Token module** (`src/booking/tokens.rs`): 128-bit token generation (PD-26: NOT `random_code(8)`), lazy issuance on confirmation render (PD-27), atomic single-use consumption (PD-30). Tokens are scoped by kind (reschedule/cancel), expiring at booking `utc_start` (D-18), stored only as sha256-hex.

**Cancel flow** (BOOK-05): GET `/h/{host}/{event}/book/{id}/cancel?t=<token>` verifies scope/expiry/single-use inside BEGIN IMMEDIATE, marks booking cancelled, frees slot via partial index. Distinct rejection pages (D-19): expired/used/wrong-action each get own heading+copy from `token_rejected.html`; unknown/garbage token → 404 (no existence oracle).

**Confirmation page** now renders reschedule+cancel links (D-16 prerequisite for Phase 4 email). The handler passes `reschedule_url` and `cancel_url` to `ConfirmationView`; the template renders both links.

**Models**: `token_by_hash`, `tombstone_unused_for_booking`, `insert_token`, `consume_token`, `cancel_booking`.

**Templates**: `token_rejected.html` (closed cause enum), `cancelled.html` (booking-cancelled state).

## Tests

- 212 tests passing (205 baseline + 7 self_service integration tests)
- Gate green: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`

## Deviations

**Reschedule flow (BOOK-04, ROADMAP criterion #2) deferred**: the plan's Task 2 (revalidate_slot extraction + GET/POST /book/{id}/reschedule routes + 5 reschedule tests) was not executed in this wave. The cancel flow is complete and tested; the reschedule flow lands in a follow-up commit. This is a known gap — the code-review verdict CHANGES_REQUESTED flags it as high-severity.

**Integration tests** (`tests/self_service.rs`): 7 tests covering cancel frees slot, expired/used/wrong-action rejection pages, unknown token 404, 128-bit hashed at rest, confirmation requires secret regression. The plan's Task 1 acceptance criteria required these; they were missing at wave end and added in the verifier-gap fix commit (fa92531).

## Decisions

- **PD-26 (token generation)**: 128-bit (16 rand bytes → 32 hex chars), NOT `random_code(8)` (~41 bits too weak for SEC-01).
- **PD-27 (lazy issuance)**: tokens issued on every successful confirmation render (tombstones old unused tokens, inserts fresh pair) — one issuance path, no separate token-issuance endpoint.
- **PD-30 (atomic consumption)**: UPDATE ... WHERE used_at IS NULL + rows_affected check — race-safe single-use.
- **D-18 (expiry)**: `expires_at` = booking `utc_start` (string compare against injected clock).
- **D-19 (distinct rejection pages)**: expired/used/wrong-action each get own heading+copy; unknown/garbage token → 404 (no existence oracle).

## Lessons

- The cancel flow works end-to-end (verified via curl: POST /book → 303 with ?s= → GET confirmation → extract cancel token from DB → GET /cancel?t=*** → 200, booking status='cancelled', slot re-bookable).
- Token infrastructure is correct: 128-bit, sha256-hex at rest, scoped by kind, expiring, single-use, distinct rejection pages.
- The reschedule flow is the remaining gap — it requires extracting `revalidate_slot` from `book()`, adding `move_booking_in_place` to models, mounting GET/POST routes, and writing 5 reschedule tests.
- The confirmation template must render the links for users to actually use the tokens — the handler passes them to `ConfirmationView` but the template initially ignored them (fixed in fa92531).