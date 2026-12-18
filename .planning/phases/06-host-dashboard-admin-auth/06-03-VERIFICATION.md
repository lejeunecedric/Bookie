---
id: 06-03
phase: 06-host-dashboard-admin-auth
wave: 2
type: tdd
---

# 06-03 Verification: Authenticated Booking List & Cancellation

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
- 5 new tests in `tests/dashboard_bookings.rs`
- All existing tests remain green (walking_skeleton, public_booking, caldav, outbox, calendar_saga, etc.)

### 4. Real HTTP Flow Verification

#### Authenticated List Flow
- ✅ GET `/admin/bookings` without auth → 303 redirect to `/admin/login`
- ✅ GET `/admin/bookings` with auth → 200 OK, renders booking list
- ✅ List shows bookings with status, attendee, start time
- ✅ List shows calendar sync diagnostics (pending, failed, written, complete, unwritten, none)
- ✅ Empty state shows "No bookings yet"
- ✅ Cancel action links present for confirmed and pending bookings

#### Cancellation Flow
- ✅ GET `/admin/bookings/{id}/cancel` without auth → 303 redirect to `/admin/login`
- ✅ GET `/admin/bookings/{id}/cancel` with auth → 200 OK, renders confirmation form
- ✅ Confirmation form includes CSRF token
- ✅ Confirmation form shows booking details (ID, attendee, start time)
- ✅ POST `/admin/bookings/{id}/cancel` without CSRF → 400 Bad Request
- ✅ POST `/admin/bookings/{id}/cancel` with invalid CSRF → 403 Forbidden
- ✅ POST `/admin/bookings/{id}/cancel` with cross-session CSRF → 403 Forbidden
- ✅ POST `/admin/bookings/{id}/cancel` with valid CSRF → 303 redirect to `/admin/bookings`

#### SQLite State Verification
- ✅ Booking row preserved after cancellation (not deleted)
- ✅ Booking status updated to "cancelled" via service
- ✅ Outbox entries created for cancellation notification
- ✅ Outbox entries created for calendar_delete
- ✅ Previous outbox entries retired with "booking cancelled" error
- ✅ Cancelled bookings remain visible in list

### 5. Security Verification
- ✅ No CalDAV password in rendered HTML
- ✅ No SQL queries in rendered HTML
- ✅ No stack traces in rendered HTML
- ✅ No internal URLs in rendered HTML
- ✅ No HTTP/HTTPS URLs leaked in error messages

### 6. Code Review Checklist
- ✅ No direct SQL UPDATE on booking status from dashboard layer (D-59)
- ✅ Cancellation delegates to existing booking service
- ✅ Outbox/calendar saga triggered correctly
- ✅ All routes behind auth middleware (D-53)
- ✅ CSRF protection on all POST mutations (D-54)
- ✅ Fail-closed behavior on unauthenticated access (D-64)
- ✅ Explicit confirmation form for destructive actions (D-62)
- ✅ Sync diagnostics derived from persisted state (D-59)
- ✅ Historical rows remain inspectable (D-56)
- ✅ No new schema introduced (D-55)

## Test Results Summary

```
running 5 tests
test cancel_confirmation_requires_explicit_csrf_form_without_mutating ... ok
test authenticated_list_renders_status_and_pending_calendar_sync ... ok
test list_marks_failed_sync_without_leaking_internal_details ... ok
test cancel_preserves_booking_and_drives_outbox_calendar_saga ... ok
test cancel_rejects_missing_invalid_and_cross_session_csrf ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured
```

## Conclusion
All verification criteria met. Plan 06-03 is **VERIFIED COMPLETE**.
