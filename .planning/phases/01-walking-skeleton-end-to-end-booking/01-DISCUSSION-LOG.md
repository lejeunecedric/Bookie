# Phase 1: Walking Skeleton — End-to-End Booking - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-11-20
**Phase:** 1-Walking Skeleton — End-to-End Booking
**Mode:** timed out, defaults applied (all clarify forms went unanswered; Claude-recommended defaults selected for every decision — user may override)
**Areas discussed:** Config & CLI shape, Booking page UX, Time policy, Video links
**User Selections:** (none — all forms timed out)

---

## Area selection

| Option | Description | Selected |
|--------|-------------|----------|
| All four | Discuss Config & CLI, Booking page UX, Time policy, Video links | ✓ (default) |
| Config & CLI shape | Subset selection | |
| Booking page UX | Subset selection | |
| Time policy + video links | Subset selection | |

---

## Config & CLI shape

| Option | Description | Selected |
|--------|-------------|----------|
| TOML sections + BOOKIE__ env + serve/hash-password subcommands | D-01/D-02 as written in CONTEXT.md | ✓ (default) |
| Single flat env-only config | No TOML, env vars only | |
| CLI flags for everything | No config file, flags per setting | |

**User's choice:** (timed out — default applied)
**Notes:** TOML + env override matches owner's MoriNet/SaussuNet deploy conventions.

---

## Booking page UX

| Option | Description | Selected |
|--------|-------------|----------|
| Day strip + grouped slot grid, SSR + htmx | D-03/D-04/D-05/D-06 as written | ✓ (default) |
| Month calendar picker | Full month grid like Calendly's wider view | |
| Plain list of next N slots | Simplest possible page | |

**User's choice:** (timed out — default applied)
**Notes:** Day strip keeps the page honest about which days have slots; month grid invites far-date queries that stress CalDAV caching in Phase 2.

---

## Time policy

| Option | Description | Selected |
|--------|-------------|----------|
| Exclude gap slots; first occurrence for ambiguous | D-07/D-08 as written | ✓ (default) |
| Shift gap slots forward to DST instant | Offer 2:30 when 2:15 doesn't exist | |
| Keep both fall-back occurrences | Two bookable slots at ambiguous local time | |

**User's choice:** (timed out — default applied)
**Notes:** Exclusion is the research-recommended policy (PITFALLS.md Pitfall 2); shifting surprises visitors.

---

## Video links

| Option | Description | Selected |
|--------|-------------|----------|
| jitsi preset + custom template + none | D-09 as written (Meet/Teams via custom templates) | ✓ (default) |
| Meet/Teams presets with random codes | Random meet.google.com codes (unclaimable/invalid risk) | |
| No link generation until Phase 5 | Link only via calendar event | |

**User's choice:** (timed out — default applied)
**Notes:** Random Meet codes are not reliably joinable without the API — presets would ship a broken promise.

---

## Claude's Discretion

- Rate limiter parameters and tower placement
- Workspace/module layout, CSS micro-architecture, test harness layout, migration numbering style

## Deferred Ideas

None — discussion stayed within phase scope.

---

## Correction — 2026-11-20 (plan-phase gate)

Defaults from the timed-out discuss forms were **locked as-is by the user** at the
plan-phase pre-planning gate ("Lock defaults as-is"). D-01..D-09 stand unchanged.
Research gate: user chose **skip research** — planning uses the project-level
research (STACK/ARCHITECTURE/PITFALLS/SUMMARY); `workflow.nyquist_validation` set
to false for this run accordingly (no RESEARCH.md → no VALIDATION.md).
