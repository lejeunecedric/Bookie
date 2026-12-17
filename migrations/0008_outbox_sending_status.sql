-- no-transaction
-- 0008_outbox_sending_status.sql — Phase 4 (plan 04-01): durable outbox
-- foundation for the email drain.
-- WHY a rebuild: the status CHECK must widen from ('pending','done','dead')
-- to ('pending','sending','done','dead') — D-22 claim-before-send needs a
-- 'sending' state so a crash mid-send can never double-send on restart.
-- SQLite cannot ALTER a CHECK constraint in place, and 0003 is already
-- applied and checksum-verified elsewhere, so this follows the documented
-- 12-step table rebuild (sqlite.org/lang_altertable.html §4), same idiom as
-- 0006_kmeet_video_mode.sql.
-- WHY `-- no-transaction`: PRAGMA foreign_keys is a no-op inside a
-- transaction and sqlx wraps default migrations in one; the rebuild needs FK
-- enforcement OFF during the swap, so this script opts out and manages its
-- own atomic BEGIN/COMMIT (a crash mid-script rolls the whole rebuild back).
-- The IF EXISTS / DROP guards make a re-run after a failed bookkeeping step
-- idempotent. All pre-existing rows survive: their statuses are a subset of
-- the new CHECK. The kind column needs NO vocabulary rebuild — it is free
-- TEXT since 0003 (D-21); the Phase-4 vocabulary is enforced by the partial
-- unique index below, not by a CHECK.

PRAGMA foreign_keys=OFF;

BEGIN;

DROP TABLE IF EXISTS email_outbox_new;

CREATE TABLE email_outbox_new (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    booking_id    INTEGER NOT NULL REFERENCES bookings(id) ON DELETE CASCADE,
    -- D-21 Phase-4 vocabulary: 'confirmation' | 'reminder_24h' |
    -- 'reminder_1h' | 'cancellation' | 'reschedule' (free TEXT by design).
    kind          TEXT NOT NULL,
    -- 04-01: 'sending' joins the vocabulary (D-22 claim-before-send).
    status        TEXT NOT NULL DEFAULT 'pending'
                      CHECK (status IN ('pending', 'sending', 'done', 'dead')),
    attempts      INTEGER NOT NULL DEFAULT 0,
    next_retry_at TEXT NOT NULL DEFAULT (datetime('now')),
    last_error    TEXT,
    sent_at       TEXT
);

INSERT INTO email_outbox_new (
    id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at
)
SELECT
    id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at
FROM email_outbox;

DROP TABLE email_outbox;

ALTER TABLE email_outbox_new RENAME TO email_outbox;

CREATE INDEX IF NOT EXISTS ix_outbox_due
    ON email_outbox (status, next_retry_at);

-- D-21 / TM-P4-01: one-shot kinds are unique per booking at the DATABASE
-- level — a duplicate seed is impossible (INSERT OR IGNORE no-ops).
-- cancellation/reschedule stay intentionally non-unique (repeatable per
-- booking), hence the partial index.
CREATE UNIQUE INDEX IF NOT EXISTS ux_outbox_one_shot
    ON email_outbox (booking_id, kind)
    WHERE kind IN ('confirmation', 'reminder_24h', 'reminder_1h');

COMMIT;

PRAGMA foreign_keys=ON;