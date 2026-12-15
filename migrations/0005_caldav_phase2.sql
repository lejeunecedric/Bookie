-- 0005_caldav_phase2.sql — Phase 2 CalDAV schema additions (plan 02-01).
-- WHY here: "no later Phase 2 plan adds a migration" — every column any
-- Phase 2 plan needs lands in this file. Consumers are noted per column.

-- TM-P2-03: busy_cache rows are keyed by (calendar, fetched range); the
-- 02-02 consumer upserts via INSERT ... ON CONFLICT DO UPDATE, which needs
-- this unique index as its conflict target and keeps the cache bounded.
CREATE UNIQUE INDEX IF NOT EXISTS idx_busy_cache_calendar_range
    ON busy_cache(calendar_id, range_start, range_end);

-- SEC-02: per-connection SSRF opt-in for LAN calendars. Seeded from the
-- [[caldav]] config section at boot (D-11); read by the request-time
-- resolve-then-pin check in 02-02. Default 0 = private ranges blocked.
ALTER TABLE calendar_connections ADD COLUMN allow_private INTEGER NOT NULL DEFAULT 0;

-- 02-04 (PD/Q9 persist decision): tri-state FREEBUSY probe result.
-- NULL = unprobed, 1 = server supports FREEBUSY, 0 = use VEVENT expansion.
ALTER TABLE calendar_connections ADD COLUMN free_busy_supported INTEGER;

-- 02-04 PD-14: exponential-backoff deadline, RFC3339 UTC; NULL = no backoff.
ALTER TABLE calendar_connections ADD COLUMN backoff_until TEXT;

-- Column owned by 02-01, consumed by 02-04 PD-14 (5-failure stop): the
-- consecutive-failure counter. Persisted so a restart neither re-ramps nor
-- resets the count.
ALTER TABLE calendar_connections ADD COLUMN consecutive_failures INTEGER NOT NULL DEFAULT 0;