-- 0009_calendar_writeback.sql — Phase 5 write-back saga (plan 05-01).
-- LAST Phase-5 migration (PD-46) — no later plan adds one; the
-- migration-count guard test moves 8→9 here. Purely additive: plain
-- ALTER TABLE ADD COLUMN + one new table (0005 idiom, NO rebuild —
-- no constraint on an existing table is widened here).

-- D-27: the CalDAV event pointer. NULL = never written or pointer
-- retired (pre-write state is legitimate, so NO constraint on it).
-- Written by 05-02's create-update path, cleared by 05-05/05-06.
ALTER TABLE bookings ADD COLUMN calendar_href TEXT;

-- D-31 / TM-P5-04: the server's ETag value, stored BYTE-FOR-BYTE —
-- never trimmed, re-quoted, or W/-normalized at the storage layer;
-- comparison discipline lives in the writer (05-02). NULL until the
-- first successful write or 412 re-read.
ALTER TABLE bookings ADD COLUMN calendar_etag TEXT;

-- D-28: per-calendar write-back opt-in. Seeded from the [calendar]
-- write_to config section at boot (05-03): a calendar matching 0 or
-- more than 1 configured entry stays 0 for the whole boot
-- (fail-safe default — no accidental writes to unknown calendars).
ALTER TABLE calendars ADD COLUMN write_back INTEGER NOT NULL DEFAULT 0;

-- D-32: detection-only reconciliation store (NO Phase-5 consumer —
-- auto-delete of calendar events is Phase 6+ with dashboard
-- confirmation). NULL booking_id marks an orphan (event exists, no
-- booking); non-NULL marks a ghost (live confirmed booking, no
-- event). ON DELETE CASCADE on booking_id inherits the D-27
-- rationale: pointer rows die with the booking, issues die with
-- their anchor.
CREATE TABLE IF NOT EXISTS calendar_reconcile_issues (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    booking_id  INTEGER REFERENCES bookings(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('orphan', 'ghost')),
    uid         TEXT NOT NULL,
    detail      TEXT,
    created_at  TEXT NOT NULL
);

-- Upsert key for the hourly reconciliation pass (05-07): one issue
-- per (booking-or-orphan, kind, uid). NULL booking_id (orphan)
-- collapses to 0 in the index expression so orphans dedupe too.
CREATE UNIQUE INDEX IF NOT EXISTS ux_reconcile_issue
    ON calendar_reconcile_issues (COALESCE(booking_id, 0), kind, uid);
