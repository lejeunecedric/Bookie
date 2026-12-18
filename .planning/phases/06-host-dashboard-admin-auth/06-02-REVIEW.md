---
id: 06-02
phase: 06-host-dashboard-admin-auth
status: complete
---

# Review 06-02

## Findings and resolution

1. **High — event overrides were not consumed by public availability.** Fixed by `date_overrides_for_event`, shared by public rendering and booking revalidation; public render and submission tests went RED then GREEN.
2. **High — weekly save deleted all scope rules.** Fixed to replace only the submitted day and preserve other days; UI now lists existing rules.
3. **Medium — custom override accepted reversed hours.** Fixed with `start < end` validation and no-write rejection tests.
4. **Medium — invalid scope could create global overrides.** Fixed with explicit `global`/`event` validation and existing event checks.
5. **Low — event-type slug/rules/video fields were incomplete.** Fixed with domain slug validation and CRUD for rule/video fields; absent fields retain stored values.
6. **Medium — file email override precedence was reversed.** Fixed to readable file, then valid SQLite override, then embedded default; regression test covers invalid SQLite overrides.
7. **Medium — synchronous DNS in async CalDAV handlers.** Fixed with `spawn_blocking` and owned host strings.
8. **Low — NULL CalDAV password edit and SQL error handling.** Fixed with explicit row lookup, NULL retention and 500 propagation.
9. **Low — redundant email-template aliases and missing tests.** Aliases removed; delete, precedence and placeholder coverage added.

## Residual accepted item

- Existing `password_bytes` storage remains plaintext bytes under the project's documented PD-4 interim approach. This predates phase 06 and was not changed; it is recorded as existing debt rather than silently introducing encryption in this CRUD phase.

No live Radicale claim is made; verification uses production-router HTTP tests and SQLite state.
