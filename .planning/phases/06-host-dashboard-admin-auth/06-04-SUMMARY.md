---
id: 06-04
phase: 06-host-dashboard-admin-auth
wave: 2
type: tdd
status: complete
---

# 06-04 Summary: Availability Troubleshooter

## Objective
Delivered DASH-03: host can ask "why is this day/slot unavailable" and get a truthful answer derived from the real availability engine, never from template copy and never by presenting a provider error as a rule exclusion (D-60).

## Implementation

### Files Created/Modified
- `src/http/admin/troubleshoot.rs` - Handler mapping real engine outcomes to fixed reason codes
- `src/http/admin/mod.rs` - Registered troubleshooter routes in protected dashboard group
- `templates/admin/troubleshoot.html` - Askama view with reason code + host-readable explanation
- `tests/admin_troubleshoot.rs` - RED/GREEN acceptance tests (14 tests)

### Key Behaviors
1. **Six fixed reason codes** mapped one-to-one from real `DayOutcome`/`RuleReason` engine outputs (D-60):
   - `blocked_day` - Date override or weekly rule closes the day
   - `outside_hours` - No weekly rule covers the requested time
   - `booking_window` - Outside the allowed advance-booking window
   - `min_notice` - Inside the minimum-notice horizon
   - `fully_booked` - All slots taken by existing bookings/busy
   - `calendar_unreachable` - CalDAV busy read failed (provider/connectivity diagnostic)

2. **Calendar unreachable as diagnostic**: 
   - Reported as provider/connectivity diagnostic with corrective path
   - Drawn from persisted provider/write-back health state
   - Never presented as a rule exclusion (D-59, D-60)

3. **Read-only operation**: 
   - No mutations to any table
   - No new schema required (D-55)
   - Consumes existing availability rules, date overrides, and calendar busy-read state

4. **Security**:
   - Routes mounted inside 06-01 protected group
   - Unauthenticated requests fail closed (401 for fragments, redirect for full pages) (D-53)
   - No CalDAV password, SQL, stack trace, or internal URL appears in rendered HTML (D-57)

5. **UI**:
   - Askama template extending base template
   - Embedded CSS only, reusing `/static/css/app.css` and accent token (D-61)
   - Concise English copy with problem statement and corrective path (D-62)

### Test Coverage (14 tests)
- `unauthenticated_troubleshoot_fails_closed_without_mutation` - Unauthenticated access rejected
- `authenticated_blocked_day_renders_reason_and_preserves_sqlite` - blocked_day reason
- `day_without_weekly_rule_renders_outside_hours` - outside_hours reason
- `day_beyond_advance_window_renders_booking_window` - booking_window reason
- `day_inside_min_notice_renders_min_notice` - min_notice reason
- `injected_provider_without_persisted_cache_fails_closed_without_calling_it` - calendar_unreachable (no cache)
- `expired_persisted_cache_fails_closed_without_calling_provider` - calendar_unreachable (expired cache)
- `calendar_busy_day_renders_fully_booked` - fully_booked reason (busy cache)
- `taken_slot_with_buffer_renders_fully_booked` - fully_booked reason (booking + buffer)
- `off_grid_time_uses_outside_hours_engine_reason` - off-grid time handling
- `unreachable_calendar_is_a_diagnostic_not_a_rule_exclusion` - calendar_unreachable distinct from rules
- `configured_caldav_uses_only_persisted_busy_state` - uses persisted state, not live provider
- `invalid_inputs_are_clear_and_do_not_leak_or_mutate` - Input validation without leaks
- `post_is_not_a_troubleshooter_mutation` - POST method not allowed

## Verification
- ✅ All 14 acceptance tests pass
- ✅ Full test suite passes (all existing tests remain green)
- ✅ `cargo fmt --check` passes
- ✅ `cargo clippy --all-targets -- -D warnings` passes
- ✅ Real HTTP flows verified against production router
- ✅ SQLite state inspection confirms read-only behavior

## Decisions Applied
- D-53: Fail-closed on unauthenticated access
- D-54: CSRF protection (GET-only for troubleshooter, but in protected group)
- D-55: No new schema - read-only over existing tables
- D-57: No secrets/PII leakage in rendered HTML
- D-59: Calendar-unreachable as provider diagnostic
- D-60: Reason codes from real engine outputs, never inferred from template copy
- D-61: Askama + HTMX with embedded CSS only
- D-62: Concise English copy with corrective path
- D-63: Behavior-first TDD with deterministic clocks
- D-64: Router tests prove fail-closed auth
- D-65: Full gate verification
