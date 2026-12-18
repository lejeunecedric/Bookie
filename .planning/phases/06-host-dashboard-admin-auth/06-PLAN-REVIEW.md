# Phase 06 Plan Review

**Scope:** Bounded review of `06-CONTEXT.md` and `06-01-PLAN.md` through `06-04-PLAN.md` only. No source code implemented, no commits, no pushes.
**Status:** PASS — corrections applied directly to plan files where unambiguous.

## Corrections applied

| # | File | Issue | Correction |
|---|------|-------|------------|
| 1 | 06-02-PLAN.md | Migration placeholder `00XX_email_templates.sql` (frontmatter + Task 2) | Set to `migrations/0011_email_templates.sql`, the valid next migration after 06-01's `0010_sessions.sql` |
| 2 | 06-02-PLAN.md, 06-03-PLAN.md | Module paths used `src/http/dashboard/*` (and `src/http/dashboard.rs` in 06-02), conflicting with 06-01/06-04's `src/http/admin/*`, all `/admin/*` routes, and all `templates/admin/*` views | Standardized on `src/http/admin/`: `dashboard.rs` → `admin/mod.rs`, `dashboard/*.rs` → `admin/*.rs` (frontmatter, task bodies, and 06-03's bounded-file table) |
| 3 | 06-04-PLAN.md | Claimed "Migration 0011 is not used by this plan; it remains available for a later plan" — wrong, 0011 is the email-templates migration | Restated: 0011 (`0011_email_templates.sql`) is assigned to plan 06-02; 06-04 adds no schema and claims no migration number |
| 4 | 06-02/06-03/06-04-PLAN.md | Malformed frontmatter: `key_links` nested under an empty `must_haves` (06-01's schema has them as separate top-level keys) | Fixed to `must_haves: []` plus top-level `key_links`, matching 06-01 |
| 5 | 06-02-PLAN.md | `key_links` omitted D-61/D-62 although the plan creates Askama templates and UI copy | Added D-61 and D-62 entries |

## Checks passed (no change needed)

- **Migration names:** 06-01 `0010_sessions.sql` valid; 06-02 now `0011_email_templates.sql`; 06-03 and 06-04 correctly require no migration.
- **Dependencies:** 06-02, 06-03, 06-04 all `depends_on: [06-01]`, wave 2 — consistent with the auth foundation being prerequisites for everything else.
- **Requirement coverage:** AUTH-01/AUTH-02 → 06-01; DASH-01 → 06-02; DASH-02 → 06-03; DASH-03 → 06-04. All five covered exactly once.
- **TDD RED/GREEN:** every implementation task in all four plans specifies acceptance test first, observed RED, minimal implementation, observed GREEN; 06-04 Task 2 is correctly marked verification-only. D-63 deterministic-transaction/no-sleeps constraint present.
- **Security D-51..D-65:** all fifteen decisions covered — D-51..D-54 in 06-01, D-55..D-58 in 06-02, D-59 in 06-03, D-60 in 06-04, D-61/D-62 in 06-02/06-03/06-04, D-63..D-65 in all four plans.
- **Bounded files_modified:** all four plans declare explicit file lists plus "no other files" statements; 06-03/06-04 additionally carry bounded-file tables.

## Open observations (not corrected — not unambiguous)

- 06-02, 06-03, and 06-04 all modify `src/http/admin/mod.rs` in the same wave 2; if wave plans execute in parallel, route-registration edits may conflict. Consider serializing these plans or merging registration into one plan.
- Test file naming is split: `tests/admin_*.rs` (06-01, 06-04) vs `tests/dashboard_*.rs` (06-02, 06-03). Left as-is; pick one convention before execution.
- `must_haves` truth statements are empty in 06-02..06-04 (06-01 has full truths). Set to `[]`; authoring truths is a content decision left to the planner.
- 06-01's cross-references to `06-RESEARCH.md` §1/§2 were not verified (outside the permitted read scope).

## Files changed

- `.planning/phases/06-host-dashboard-admin-auth/06-02-PLAN.md` (corrections 1, 2, 4, 5)
- `.planning/phases/06-host-dashboard-admin-auth/06-03-PLAN.md` (corrections 2, 4)
- `.planning/phases/06-host-dashboard-admin-auth/06-04-PLAN.md` (corrections 3, 4)
- `.planning/phases/06-host-dashboard-admin-auth/06-PLAN-REVIEW.md` (this report, new)

No source code, migrations, or tests were touched. No commits made.
