-- 0011_email_templates.sql — optional per-kind HTML overrides.
-- Embedded Askama templates remain the defaults; this table stores only
-- dashboard-owned overrides, keyed by the existing outbox kind vocabulary.

CREATE TABLE IF NOT EXISTS email_templates (
    kind       TEXT PRIMARY KEY CHECK (kind IN (
        'confirmation', 'reminder_24h', 'reminder_1h', 'cancellation', 'reschedule'
    )),
    body       TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
