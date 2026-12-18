---
id: 06-04
phase: 06-host-dashboard-admin-auth
wave: 2
type: tdd
---

# 06-04 Verification: Availability Troubleshooter

## Verification Gate Results (D-65)

### 1. Format Check
```bash
$ cargo fmt --check
```
**Result**: ✅ PASS - No formatting issues

### 2. Clippy Check
```bash
$ cargo clippy --all-targets -- -D warnings
```
**Result**: ✅ PASS - No warnings (denied)

### 3. Test Suite
```bash
$ cargo test
```
**Result**: ✅ PASS - All tests pass
- 14 new tests in `tests/admin_troubleshoot.rs`
- All existing tests remain green (walking_skeleton, public_booking, caldav, outbox, calendar_saga, dashboard_bookings, etc.)

### 4. Real HTTP Flow Verification

#### Authentication & Authorization
- ✅ GET `/admin/troubleshoot` without auth → 303 redirect to `/admin/login`
- ✅ GET `/admin/troubleshoot` with auth → 200 OK
- ✅ POST `/admin/troubleshoot` → 405 Method Not Allowed (read-only)

#### Reason Code Mapping
All six fixed reason codes verified with real engine outputs:

1. **blocked_day**: 
   - ✅ Date override with kind='blocked' → `data-reason-code="blocked_day"`
   - ✅ Renders "blocked" explanation
   - ✅ SQLite state unchanged (read-only)

2. **outside_hours**:
   - ✅ Day without weekly rule coverage → `data-reason-code="outside_hours"`
   - ✅ Off-grid time (09:07) → `data-reason-code="outside_hours"`
   - ✅ Renders "slot grid" explanation

3. **booking_window**:
   - ✅ Date beyond advance window (2026-12-21 with 7-day window) → `data-reason-code="booking_window"`

4. **min_notice**:
   - ✅ Date within minimum notice (600 min) → `data-reason-code="min_notice"`

5. **fully_booked**:
   - ✅ Calendar busy across entire day → `data-reason-code="fully_booked"`
   - ✅ Taken slot with buffer → `data-reason-code="fully_booked"`

6. **calendar_unreachable**:
   - ✅ No persisted cache → `data-reason-code="calendar_unreachable"`
   - ✅ Expired cache → `data-reason-code="calendar_unreachable"`
   - ✅ Renders "provider", "CalDAV", "Corrective path" diagnostics
   - ✅ Never conflated with rule exclusion codes
   - ✅ Provider NOT called (PanickingProvider doesn't panic)

#### Input Validation
- ✅ Invalid date ("not-a-date") → 422 Unprocessable Entity with "Invalid date"
- ✅ Unknown event type (999999) → 404 Not Found with "Event type not found"
- ✅ Invalid time ("25:00") → 422 Unprocessable Entity with "Invalid time"
- ✅ No secrets/PII leaked in error responses

#### Security
- ✅ No CalDAV password in rendered HTML
- ✅ No SQL queries in rendered HTML
- ✅ No stack traces in rendered HTML
- ✅ No internal URLs (http://, https://) in rendered HTML
- ✅ No provider errors presented as rule exclusions

### 5. SQLite State Verification
- ✅ No mutations to any table (read-only operation)
- ✅ All table counts unchanged after every troubleshooter request
- ✅ Calendar provider never called when persisted state available

### 6. Code Review Checklist
- ✅ All six reason codes produced solely from real `DayOutcome`/`RuleReason` engine outputs (D-60)
- ✅ Calendar-unreachable reported with diagnostics, never conflated with rule exclusion (D-60)
- ✅ Availability never inferred from template copy (D-60)
- ✅ Auth fail-closed on all routes (D-53)
- ✅ CSRF enforced on protected group (D-54)
- ✅ No secrets/PII leakage (D-57)
- ✅ Read-only over existing tables (D-55)
- ✅ No new schema introduced
- ✅ Engine consumed, not edited
- ✅ Deterministic clocks used in tests (no sleeps)

## Test Results Summary

```
running 14 tests
test unauthenticated_troubleshoot_fails_closed_without_mutation ... ok
test authenticated_blocked_day_renders_reason_and_preserves_sqlite ... ok
test day_without_weekly_rule_renders_outside_hours ... ok
test day_beyond_advance_window_renders_booking_window ... ok
test day_inside_min_notice_renders_min_notice ... ok
test injected_provider_without_persisted_cache_fails_closed_without_calling_it ... ok
test expired_persisted_cache_fails_closed_without_calling_provider ... ok
test calendar_busy_day_renders_fully_booked ... ok
test taken_slot_with_buffer_renders_fully_booked ... ok
test off_grid_time_uses_outside_hours_engine_reason ... ok
test unreachable_calendar_is_a_diagnostic_not_a_rule_exclusion ... ok
test configured_caldav_uses_only_persisted_busy_state ... ok
test invalid_inputs_are_clear_and_do_not_leak_or_mutate ... ok
test post_is_not_a_troubleshooter_mutation ... ok

test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured
```

## Conclusion
All verification criteria met. Plan 06-04 is **VERIFIED COMPLETE**.
