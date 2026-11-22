-- 0001_core_schema.sql — bookable event types + host availability (D-01 seed targets).
-- WHY: the config file is the source of truth in Phase 1 (seeded idempotently at
-- boot); these tables let the engine and (later) the dashboard read availability
-- from one place. event_type_id NULL on rules/overrides = global (host-wide).

CREATE TABLE IF NOT EXISTS event_types (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    slug                TEXT NOT NULL UNIQUE,
    title               TEXT NOT NULL,
    description         TEXT NOT NULL DEFAULT '',
    duration_min        INTEGER NOT NULL CHECK (duration_min > 0),
    slot_increment_min  INTEGER NOT NULL CHECK (slot_increment_min > 0),
    -- rule fields: stored from day one, enforced from Phase 2 (inert per D-01)
    buffer_before_min   INTEGER NOT NULL DEFAULT 0,
    buffer_after_min    INTEGER NOT NULL DEFAULT 0,
    min_notice_min      INTEGER NOT NULL DEFAULT 0,
    booking_window_days INTEGER NOT NULL DEFAULT 0,
    video_mode          TEXT NOT NULL DEFAULT 'none'
                            CHECK (video_mode IN ('jitsi', 'custom', 'none')),
    jitsi_host          TEXT,
    video_url_template  TEXT,
    active              INTEGER NOT NULL DEFAULT 1,
    created_at          TEXT NOT NULL DEFAULT (datetime('now'))
);

-- Weekly hours in the HOST zone. day_of_week: 0 = Monday .. 6 = Sunday
-- (chrono num_days_from_monday convention; documented so the engine and
-- seeders never disagree). start_hhmm/end_hhmm are "HH:MM" wall-clock.
CREATE TABLE IF NOT EXISTS availability_rules (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    event_type_id INTEGER REFERENCES event_types(id) ON DELETE CASCADE, -- NULL = global
    day_of_week   INTEGER NOT NULL CHECK (day_of_week BETWEEN 0 AND 6),
    start_hhmm    TEXT NOT NULL,
    end_hhmm      TEXT NOT NULL
);

-- Per-day exceptions: 'blocked' closes the day, 'custom' replaces the hours.
CREATE TABLE IF NOT EXISTS date_overrides (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    event_type_id INTEGER REFERENCES event_types(id) ON DELETE CASCADE, -- NULL = global
    date          TEXT NOT NULL, -- YYYY-MM-DD (host zone)
    kind          TEXT NOT NULL CHECK (kind IN ('blocked', 'custom')),
    start_hhmm    TEXT,          -- required when kind = 'custom'
    end_hhmm      TEXT
);
