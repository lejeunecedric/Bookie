---
id: 06-02
phase: 06-host-dashboard-admin-auth
status: complete
one_liner: Authenticated dashboard CRUD covers event types, availability, CalDAV connections and email template overrides.
requirements_completed: [DASH-01]
---

# Summary 06-02

## Built

- Event-type create/edit/deactivate with existing slug/video/rules validation and SQLite persistence; deactivation preserves bookings and outbox history.
- Weekly availability and date overrides with per-day updates, scope validation and identical global/event override resolution in public rendering and booking revalidation.
- CalDAV connection CRUD with write-only credentials, retained password on edit, SSRF validation off the async worker and historical booking pointer preservation on delete.
- Migration `0011_email_templates.sql` and five email override kinds with allowlisted placeholders, PII exclusion, file/SQLite/embedded precedence and safe fallback.
- Shared admin HTTP test helpers and acceptance tests in `tests/dashboard_crud.rs` and `tests/email_render.rs`.

## Verification

- Commits: `d7edded` (event types and availability), `d197136` (CalDAV connections and email templates).
- Final full gate at `d197136`: **411 passed / 0 failed / 0 ignored**; fmt and Clippy passed.
- Focused suites during implementation: dashboard 27 passed, admin_auth 8 passed, email_render 9 passed.
- TDD evidence includes observed RED responses (404/422/wrong override precedence) before GREEN implementations; immediate-pass tests are labelled coverage locks in the executor report.

## Deviations

- `tests/caldav_seeding.rs` migration guard updated from 10 to 11 because migration `0011` intentionally adds `email_templates`.
- Existing `password_bytes` storage remains the project's PD-4 interim opaque-byte approach; no encryption migration was added in this phase.
- Local demo config remains untracked.
