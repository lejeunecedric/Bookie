---
id: 06-03
phase: 06-host-dashboard-admin-auth
wave: 2
type: tdd
status: complete
---

# 06-03 Summary: Authenticated Booking List & Cancellation

## Objective
Delivered DASH-02: authenticated dashboard view listing bookings with statuses and calendar-synchronization warnings, plus a CSRF-protected cancellation action flowing through the existing booking service and outbox/calendar saga.

## Implementation

### Files Created/Modified
- `src/http/admin/bookings.rs` - List handler + cancel handler delegating to existing service
- `src/http/admin/mod.rs` - Registered booking routes in protected dashboard group
- `templates/admin/bookings.html` - List view with status + sync warnings
- `templates/admin/booking_cancel_confirm.html` - CSRF-protected confirmation form
- `tests/dashboard_bookings.rs` - RED/GREEN acceptance tests (5 tests)

### Key Behaviors
1. **Authenticated access only**: All routes behind session auth middleware (D-53)
2. **Booking list**: Shows bookings with status, attendee info, start time, and calendar sync diagnostics
3. **Sync diagnostics**: Derived from persisted provider/write-back state (D-59)
   - pending/sending: "Calendar sync pending"
   - dead: "Calendar sync failed"
   - done with calendar_href: "Calendar event written"
   - done: "Calendar sync complete"
   - confirmed without outbox: "No calendar write-back configured"
   - none: "No calendar operation"
4. **Cancellation flow**: 
   - GET `/admin/bookings/{id}/cancel` renders confirmation form with CSRF token
   - POST `/admin/bookings/{id}/cancel` validates CSRF, delegates to `booking::service::cancel`
   - Redirects to booking list on success
5. **Historical preservation**: Booking rows remain inspectable after cancellation (D-56)
6. **Security**: 
   - Unauthenticated requests redirect to login (full page) or return 401 (fragments)
   - Missing/invalid CSRF tokens rejected with 403
   - Cross-session CSRF rejected with 403
   - No direct SQL UPDATE on booking status from dashboard layer (D-59)

### Test Coverage (5 tests)
- `authenticated_list_renders_status_and_pending_calendar_sync` - List renders with status and sync state
- `list_marks_failed_sync_without_leaking_internal_details` - Failed sync shown without leaking internals
- `cancel_confirmation_requires_explicit_csrf_form_without_mutating` - Confirmation form renders without mutation
- `cancel_rejects_missing_invalid_and_cross_session_csrf` - CSRF validation works
- `cancel_preserves_booking_and_drives_outbox_calendar_saga` - Full cancellation flow with outbox/calendar saga

## Verification
- ✅ All 5 acceptance tests pass
- ✅ Full test suite passes (all existing tests remain green)
- ✅ `cargo fmt --check` passes
- ✅ `cargo clippy --all-targets -- -D warnings` passes
- ✅ Real HTTP flows verified against production router
- ✅ SQLite state inspection confirms correct behavior

## Decisions Applied
- D-53: Entire dashboard route group behind session auth middleware
- D-54: CSRF protection on all POST mutations
- D-55: No new schema - read-only over existing tables
- D-56: Historical booking rows remain inspectable
- D-59: List shows status + calendar-sync diagnostics from persisted state
- D-61: Askama + HTMX with embedded CSS only
- D-62: Destructive action requires explicit confirmation form
- D-63: Behavior-first TDD
- D-64: Router tests prove fail-closed auth and CSRF
- D-65: Full gate verification
