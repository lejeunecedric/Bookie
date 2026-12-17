---
one_liner: "Restored the BOOK-04 reschedule move flow: GET/POST token-gated reschedule routes, in-place move in ONE BEGIN IMMEDIATE through the extracted claim path, fresh token pair, video regeneration, and form_action parameterization — closing the shipped confirmation page's dead reschedule link (MAIL-02 prerequisite)."
requirements_completed:
  - MAIL-02
  - BOOK-04
---

# 04-02 SUMMARY — Reschedule Move Flow (BOOK-04 Catch-Up)

Wave 1, autonomous. Baseline 222 passed / 0 failed / 0 ignored at 8efa0cc; final gate
**240 passed / 0 failed / 0 ignored** (delta +18: 7 lib unit tests + 11 self_service e2e
tests). `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` clean at HEAD.
`tests/race_proof.rs` and `tests/walking_skeleton.rs` pass **unmodified** (git status
confirms they were never touched) — the revalidate_slot extraction is behavior-identical.

## What was built

**Task 1 — service + data layer (commit 82bf7c5):**

- `src/db/models.rs`: `overlap_exists_except` (the overlap re-check minus one booking row —
  `AND id != ?` when the exclusion is Some; the original `overlap_exists` delegates with
  None so the 03-01 race tests are untouched) and `move_booking_in_place` (UPDATE bookings
  SET local_start, local_end, utc_start, utc_end, video_url WHERE id and status in
  pending/confirmed — returns whether a row was updated; id, status, attendee, email and
  confirm_secret_hash untouched; no INSERT, no DELETE). UNIQUE violations map via
  `is_unique_violation` to SlotTaken — the partial unique index is the arbiter of the move.
- `src/booking/tokens.rs`: `classify_row` (the ONE shared PD-29 rulebook), `verify_token`
  (read-side peek — classifies without consuming; a picker reload never burns the token),
  `verify_and_consume_in_tx` (the POST-side atomic single-use arbiter on an open
  transaction), `issue_pair_in` (tombstone-then-insert pair issuance on an open
  transaction). `issue_pair` and `verify_and_consume` were refactored to delegate to these
  — one set of rules, no divergence between peek and consume.
- `src/booking/service.rs`: `revalidate_slot` — the PD-30 extraction of book()'s inline
  slot revalidation (overlap re-check + SlotSpec build + event-scoped-then-global rules +
  overrides + busy intervals + compute_slots membership check), reusable with an optional
  exclusion id. book() calls it with no exclusion — behavior identical (race_proof +
  walking_skeleton are the regression net, both green unmodified). `reschedule` — the move:
  ONE BEGIN IMMEDIATE around (1) token gate via verify_and_consume_in_tx, (2) booking load
  (missing → not-found, cancelled → Cancelled), (3) revalidate_slot with the booking's own
  row excluded from BOTH the overlap re-check and the busy set, (4) video regeneration via
  video_url_for (a None result keeps the move with an empty URL + warn log — the move never
  fails because video did), (5) move_booking_in_place (unique violation → SlotTaken;
  zero rows updated → a concurrent cancel won → Cancelled), (6) fresh token pair via
  issue_pair_in with the NEW utc_start as expiry. Returns the moved row + fresh plaintext
  pair. NO outbox seeding (04-07 wires notifications). New types: `RescheduledBooking`
  (row + reschedule_token + cancel_token) and `RescheduleError` (Token / Cancelled /
  Booking — BookingError itself gains no variants, per the 03-03 Task 2 spec).

**Task 2 — HTTP + templates + e2e (commit 379a09d, amended with fmt):**

- `src/http/mod.rs`: GET and POST registered on
  `/h/host_slug/event_slug/book/booking_id/reschedule` inside the rate-limited public
  router (TM-P1-02 wrap included).
- `src/http/public.rs`: `reschedule_page` (GET — read-side peek via verify_token; PD-29
  distinct rejection pages; cancelled source → the cancelled page with NO form; otherwise
  the picker), `reschedule_submit` (POST — form field `slot` via BookForm; success renders
  ConfirmationView INLINE 200 per PD-28 with the RESCHEDULED_BANNER and the fresh links;
  SlotTaken → 409 race copy on the picker re-render; InvalidSlot/OutsideWindow → 422
  generic copy; token states → PD-29 pages / 404; cancelled → cancelled page),
  `reschedule_picker` (the slot grid for the booking's day through the existing render_slot
  machinery, form action pointed at the full reschedule POST URL including the token,
  booking details pre-filled, hidden slot input carrying the CURRENT slot so a no-JS submit
  is a valid no-op move), `parse_reschedule_referer` + `attendees_csv` +
  `reschedule_rejected_response` helpers. The /form fragment now detects a reschedule
  context via the Referer header (htmx slot click on the picker carries the picker URL):
  verified with the read-side peek, it points the revealed form at the reschedule POST and
  pre-fills the booking's details; a forged or dead Referer falls through to the DEFAULT
  /book form with no PII. TM-P3-06 pinned in a section comment: reschedule handlers'
  tracing fields carry method/path/status only, never the token query.
- `templates/booking_panel.html`: action and hx-post now render the `form_action` variable.
- `templates/booking_panel.html` consumers: `BookingPanelView` and `SlotPageView` gained a
  `form_action` field; every existing render site passes the FULL current endpoint path
  `/h/host/event/book` — byte-identical to the previously hardcoded value (the checker's
  mandated detail: a bare `/book` default would 404 silently). `templates/slot.html` needed
  NO edit — askama include inherits the full template context (verified empirically).
- `templates/confirmation.html`: optional banner block (the existing `.notice` surface
  class — no new CSS; UI-SPEC: state conveyed by text, never color alone). `ConfirmationView`
  gained `banner: Option<String>` — Some only on the reschedule success render; the plain
  confirmation page stays byte-identical.
- `tests/self_service.rs`: 11 new e2e tests + a local `book_and_confirm` helper
  (tests/common/mod.rs untouched — off-limits this wave).

## Test names added (18)

Lib unit tests (7):
- models: `overlap_exists_except_excludes_self`, `move_booking_in_place_updates_slot_and_respects_status`
- service: `reschedule_moves_in_place_and_mints_fresh_pair`,
  `reschedule_loses_when_target_slot_is_taken`, `reschedule_rejects_used_token`,
  `reschedule_cancelled_source_has_no_move`, `revalidate_slot_matches_claim_path_semantics`

Self_service e2e (11):
- `reschedule_moves_booking_in_place` (happy path: same id, new slot, fresh pair with the
  new expiry, old slot re-bookable, old link replays to the Used state)
- `reschedule_double_post_shows_used_page` (PD-29: Used ≠ Expired ≠ Rejected)
- `reschedule_post_racing_fresh_booking_loses` (409 race copy; Alice unchanged, Bob intact)
- `reschedule_cancelled_source_shows_cancelled_page` (GET and POST; no form; no move)
- `reschedule_invalid_slot_rejected_no_move` (422 generic copy; booking unchanged)
- `reschedule_regenerates_video_url` (kmeet: fresh URL, same shape, rendered on success)
- `reschedule_wrong_action_and_expiry` (cancel token on the reschedule route → WrongAction
  page — completes Task 1's deferred half; expired token → Expired page)
- `confirmation_reschedule_link_resolves` (TM-P4-05: the shipped link GETs 200, not 404)
- `booking_form_action_is_full_book_path` (regression pin: action + hx-post equal the full
  /h/host/30min/book path — no pre-04-02 test parsed the action attribute)
- `reschedule_picker_form_action_is_full_reschedule_path` (regression pin: action + hx-post
  equal the full reschedule path including the token)
- `form_fragment_reschedule_referer_shows_reschedule_form` (positive + negative: valid
  Referer → reschedule form pre-filled; dead-token Referer → default /book form, no PII)

## RED/GREEN evidence

**Task 1 RED** (recorded pre-compaction, orchestrator-visible): `cargo test --lib` exited
101 with 17 compile errors against the not-yet-written functions — E0425 not-found for
`revalidate_slot` (4 call sites), `reschedule` (4), `overlap_exists_except`,
`move_booking_in_place`; E0433 not-found types for `RescheduleError` and
`TokenRejectionOrNotFound`.

**Task 1 GREEN iterations** (post-compaction): first cargo run after the service.rs
implementation produced 3 real error classes — E0277 twice (ok_or produced BookingError
where RescheduleError was expected — fixed by wrapping in RescheduleError::Booking), E0308
once (`is_unique_violation` receives the sqlx error, not the DbError — fixed by matching
the DbError::Sqlx variant), E0277 three times (RescheduledBooking lacked Debug for
expect_err — fixed with derive). Then 2 test failures: an assertion expected a lowercase
email while the helper formats the capitalized name (test fixed), and a PoolTimedOut from
the test holding a BEGIN IMMEDIATE transaction while a helper opened a second connection
(SQLite single-writer — the test now books before opening its transaction). Final: 68 lib
tests green; race_proof (2) + walking_skeleton (12) green unmodified.

**Task 2 RED**: `cargo test --test self_service` exited 101. First iteration: 7 E0308
errors (post_form returns a 3-tuple; the new tests destructured 2) — fixed. Second
iteration: 10 failed / 8 passed with failure mode "assertion left == right failed,
left: 404, right: 200" on every reschedule route GET — the routes did not exist (the
dead-link gap itself). The booking-form action pin passed on the hardcoded template by
design (it is a regression pin, not new behavior).

**Task 2 GREEN iterations**: 16/18 — the two failures were the form-fragment action
assertions: the computed default lacked the /book suffix, and the first fix introduced a
double-slash typo (debug dump of the rendered fragment showed
action="/h://host/30min/book" — dumped the body instead of speculating, found it in one
pass). Fixed all three default sites → 18/18. Clippy then demanded collapsing nested ifs
(3 collapsible_if) — rewritten as edition-2024 let-chains → clean. Final: self_service 18,
race_proof 2, walking_skeleton 12, full suite 240/0/0, fmt + clippy clean.

## Deviations

- `move_booking_in_place` also writes local_start/local_end (the plan's abbreviated
  signature listed utc_start/utc_end/video_url). TIME-01 makes local+zone the source of
  truth and the display path reads local_start — writing only the utc fields would leave
  the confirmation page showing the stale slot. Justified refinement, not a gap.
- `service::reschedule` takes 8 parameters (the 03-03 spec's 7 plus the event-type row —
  the handler resolves the event once and the move revalidates + regenerates video through
  it). Marked allow-clippy-too_many_arguments with a comment.
- The plan's Task 2 action text says "form field start"; the 03-03 spec (which the plan
  mandates following for the HTTP layer) and the shared template both use `slot` —
  followed the spec/template (BookForm.slot). A `start` field would have required forking
  the shared template, against the plan's own "shared template serves both" goal.
- Cancelled-source behavior: the 03-03 spec's service level says NotFound, the 04-02 plan
  says the cancelled page — the plan outranks; the service returns a Cancelled variant and
  the handler renders the cancelled page (200). The spec explicitly says "lock the chosen
  behavior in the test" — `reschedule_cancelled_source_shows_cancelled_page` locks it.
- No new DbError variant for the defensive corrupted-row branch in the picker helper
  (src/db/mod.rs is outside this plan's files) — reused DbError::Sqlx with
  sqlx::Error::RowNotFound, commented.
- The reschedule success page's ics link carries no secret query — it matches the shipped
  confirmation page's contract (its ics_url also lacks the secret while the calendar_ics
  handler requires one). Pre-existing inconsistency, out of scope for this plan.
- The reschedule POST ignores the form's name/email/attendee values (D-17: the move
  preserves the original attendee/email) — those fields are display-only on the reschedule
  form and are not re-validated on that path.
- htmx reschedule success swaps the full confirmation page into the booking panel
  (the shared template's hx-target). Functional but not pixel-clean; the template family
  has no confirmation fragment, and the plan's test list has no htmx-success case. Noted
  for the next executor.
- The picker page pre-fills the form (current slot + booking details) rather than rendering
  a bare grid — the plan requires "the booking's current time shown", and the pre-fill
  makes a no-JS submit a valid no-op move.

## Decisions

- Followed the 03-03 Task 2 spec literally where the plan defers to it: form field `slot`,
  Referer-based fragment context, inline ConfirmationView (PD-28), verify_token peek on
  GET / verify_and_consume on POST, tombstone-then-insert inside the move transaction.
- Cancelled source → cancelled page (plan over spec's service-level NotFound), locked by
  test on both GET and POST.
- Reused the existing `.notice` CSS class for the banner — no new CSS, UI-SPEC compliant
  (state by text, not color).
- form_action defaults computed at each render site (render_slot, form_fragment, book) —
  byte-identical to the previously hardcoded value; walking_skeleton's contains-based
  assertions pass unmodified.
- slot.html untouched: askama include inherits the full template context, so the panel
  embed picks up form_action from SlotPageView with no template change (verified by the
  passing picker regression pin).
- The move's own row is excluded from BOTH the overlap re-check and the busy set inside
  revalidate_slot — consistency required for a move to be valid onto its own current slot
  (the no-JS no-op path) and TM-P4-04-safe.
- Token peek and consume share `classify_row` — the GET picker can never show a state the
  POST would not honour.

## Lessons

- The inline lint tool's edition detection is broken (it reports edition 2015: false E0670
  echoes AND false "let chains are only allowed in Rust 2018+" errors). Cargo.toml says
  edition 2024; cargo is the source of truth — verified via `cargo clippy`.
- Holding a BEGIN IMMEDIATE transaction in a test while calling a helper that opens a
  second connection deadlocks into PoolTimedOut (SQLite single-writer). Book first, then
  open the test's transaction.
- When a rendered-attribute assertion fails, dump the rendered body before speculating —
  the /h:// typo was visible in one debug print.
- sqlx 0.9.1: pass a mutable borrow of the transaction to functions taking a concrete
  mutable SqliteConnection (deref coercion; clippy explicit_auto_deref enforces it), and
  an explicit mutable dereference for generic Executor parameters.

## Notes for next executor

Seams later plans build on (prose, no bracket tokens):

- Service entry point: `service::reschedule` in src/booking/service.rs takes the pool
  reference, the event-type row reference, the token string, the booking id, the local
  start naive datetime, now, the HOST timezone reference (the slot value is host wall-clock
  per the submit contract — same as `service::book` receives), and the optional kmeet host.
  It returns `Result` of `RescheduledBooking` (fields: row, reschedule_token,
  cancel_token) or `RescheduleError` (variants: Token carrying a TokenRejectionOrNotFound,
  Cancelled, Booking carrying a BookingError). The whole move is ONE BEGIN IMMEDIATE: the
  token gate, the overlap re-check, the in-place UPDATE, and the fresh pair share the write
  lock (TM-P4-04); a failed move rolls the consumption back, so rejections stay retryable.
- `revalidate_slot` (pub(crate), same file) is the shared claim-path validation: it takes
  a mutable connection reference, the event-type row, the local start, now, the zone
  reference, and an optional exclusion booking id. book() passes no exclusion; reschedule
  passes the moving booking's id. It covers the overlap re-check (via
  `models::overlap_exists_except`), the PD-19 rules lookup, overrides, busy intervals, and
  the compute_slots membership check — any future "is this slot valid" surface should call
  it, never re-implement.
- `models::move_booking_in_place` preserves booking_id (confirmation, cancel, reschedule
  links and the outbox FK stay valid across a move — 04-07 relies on this). Its UPDATE has
  a status guard (pending/confirmed only) and returns a bool; zero rows means a concurrent
  cancel won.
- Token API (src/booking/tokens.rs): `verify_token` is the read-side peek (GET picker,
  fragment Referer context); `verify_and_consume_in_tx` is the POST-side atomic arbiter;
  `issue_pair_in` tombstones then inserts on an open transaction; `classify_row` is the one
  PD-29 rulebook (Expired / Used / WrongAction) shared by every path. Never add a second
  classification site.
- HTTP seams (src/http/public.rs): `reschedule_page` (GET), `reschedule_submit` (POST),
  `reschedule_picker` (the picker view helper — returns the SlotPageView so callers apply
  their own status via `with_status`), `parse_reschedule_referer` (Referer → booking id +
  token; shape-checked only, token always peek-verified), `attendees_csv` (stored JSON
  array → the form's comma-separated contract), `reschedule_rejected_response` (the shared
  PD-29/404 response). `RESCHEDULED_BANNER` is the success banner constant.
- View structs: `BookingPanelView` and `SlotPageView` carry `form_action` (String — the
  FULL endpoint path; default is the /h/host/event/book path, the picker overrides it with
  the reschedule URL including the token). `ConfirmationView` carries `banner` (optional
  String — Some only on the reschedule success render). Any new render site of
  booking_panel.html MUST pass a full path — a bare `/book` 404s silently and only the two
  new regression pins catch it.
- The /form fragment's reschedule context flows from the Referer header + read-side peek;
  a dead or forged Referer degrades to the default /book form with empty fields (no PII
  without a valid token). If 04-04/04-06 add emailed reschedule links, they are the same
  confirmation-page URLs (D-20 single emission path) — the route, the peek, and the picker
  already serve them.
- 04-07 outbox wiring: seed notification rows in the `reschedule_submit` success arm (the
  plan keeps the service outbox-free). The moved booking's fresh pair is in
  `RescheduledBooking`; the booking_id is unchanged by the move, so outbox FKs stay valid.
- Routes live inside the rate-limited public router in `build_router` — keep them there
  (TM-P1-02).
- Test harness: `book_and_confirm` in tests/self_service.rs is the local setup helper for
  reschedule e2e tests (books through the real handler, follows the confirmation Location,
  returns booking id + body). tests/common/mod.rs was off-limits this wave.
- Gate at HEAD: 240 passed / 0 failed / 0 ignored; `cargo fmt --check` and
  `cargo clippy --all-targets -- -D warnings` clean. The migration-count guard in
  tests/caldav_seeding.rs still reads eight — no migration was added (correct for this
  plan).
