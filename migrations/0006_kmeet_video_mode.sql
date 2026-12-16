-- no-transaction
-- 0006_kmeet_video_mode.sql — Phase 999.1 (plan 999.1-02): widen the
-- event_types.video_mode CHECK to admit 'kmeet' (D-15 fourth video mode).
-- WHY a rebuild and not an edit of 0001: 0001 is already applied on existing
-- DBs and sqlx verifies its checksum — editing it would brick every upgrade.
-- WHY `-- no-transaction`: SQLite makes `PRAGMA foreign_keys` a no-op inside
-- a transaction, and sqlx wraps default migrations in one; the documented
-- 12-step table rebuild (sqlite.org/lang_altertable.html §4) needs FK
-- enforcement OFF during the swap, so this script opts out and manages its
-- own BEGIN/COMMIT (atomic: a crash mid-script rolls the whole rebuild back).
-- The IF EXISTS guard makes a re-run after a failed bookkeeping insert
-- idempotent. Child tables (bookings, availability_rules, date_overrides)
-- keep `REFERENCES event_types(id)` — the rename leaves the name pointing at
-- the rebuilt table, so FK clauses and data resolve unchanged.

PRAGMA foreign_keys=OFF;

BEGIN;

DROP TABLE IF EXISTS event_types_new_kmeet;

CREATE TABLE event_types_new_kmeet (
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
    -- 999.1-02: 'kmeet' joins the locked D-09 vocabulary (zero-API preset).
    video_mode          TEXT NOT NULL DEFAULT 'none'
                            CHECK (video_mode IN ('jitsi', 'custom', 'none', 'kmeet')),
    jitsi_host          TEXT,
    video_url_template  TEXT,
    active              INTEGER NOT NULL DEFAULT 1,
    created_at          TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO event_types_new_kmeet (
    id, slug, title, description, duration_min, slot_increment_min,
    buffer_before_min, buffer_after_min, min_notice_min, booking_window_days,
    video_mode, jitsi_host, video_url_template, active, created_at
)
SELECT
    id, slug, title, description, duration_min, slot_increment_min,
    buffer_before_min, buffer_after_min, min_notice_min, booking_window_days,
    video_mode, jitsi_host, video_url_template, active, created_at
FROM event_types;

DROP TABLE event_types;

ALTER TABLE event_types_new_kmeet RENAME TO event_types;

COMMIT;

PRAGMA foreign_keys=ON;