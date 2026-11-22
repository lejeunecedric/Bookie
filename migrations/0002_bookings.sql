-- 0002_bookings.sql — the booking table + the double-booking arbiter.
--
-- TIME-01 / D-07 storage rule: local_start (naive wall-clock TEXT) + zone_id
-- (IANA name) are the SOURCE OF TRUTH; utc_start/utc_end are DERIVED columns
-- written at insert time (recomputable via availability::tz::local_to_utc) —
-- never the reverse (PITFALLS 1: wall-clock promises survive tzdb changes).
--
-- ux_bookings_slot is the double-booking arbiter (TM-P1-01, PITFALLS 9): a
-- PARTIAL unique index over active statuses so cancelled bookings free their
-- slot while two live bookings for one (event_type, local_start) can never
-- coexist. The claim transaction treats a UNIQUE violation as the final word
-- → BookingError::SlotTaken → 409.

CREATE TABLE IF NOT EXISTS bookings (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    event_type_id   INTEGER NOT NULL REFERENCES event_types(id),
    local_start     TEXT NOT NULL, -- 'YYYY-MM-DDTHH:MM:SS' naive wall-clock (host zone)
    local_end       TEXT NOT NULL,
    zone_id         TEXT NOT NULL, -- IANA name, e.g. 'Europe/Paris'
    utc_start       TEXT NOT NULL, -- DERIVED from local_start + zone_id at insert
    utc_end         TEXT NOT NULL, -- DERIVED from local_end + zone_id at insert
    attendee_name   TEXT NOT NULL,
    attendee_email  TEXT NOT NULL,
    attendees_json  TEXT NOT NULL DEFAULT '[]', -- extra attendees (Phase 3 form)
    notes           TEXT NOT NULL DEFAULT '',
    video_url       TEXT, -- D-09: generated at booking time, stored on the row
    status          TEXT NOT NULL DEFAULT 'confirmed'
                        CHECK (status IN ('pending', 'confirmed', 'cancelled')),
    created_at      TEXT NOT NULL DEFAULT (datetime('now')),
    cancelled_at    TEXT
);

-- The double-booking arbiter (TM-P1-01). Partial: only active rows compete.
CREATE UNIQUE INDEX IF NOT EXISTS ux_bookings_slot
    ON bookings (event_type_id, local_start)
    WHERE status IN ('pending', 'confirmed');

-- Slot-page read path: active bookings inside a UTC window.
CREATE INDEX IF NOT EXISTS ix_bookings_utc_start
    ON bookings (utc_start);
