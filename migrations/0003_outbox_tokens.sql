-- 0003_outbox_tokens.sql — durable outbox + booking token tables.
-- WHY these exist on day one (roadmap mandate): the booking claim transaction
-- must never inline SMTP/CalDAV side effects (ARCHITECTURE Pattern 4);
-- consumers land in Phases 3–4 (reschedule/cancel tokens, confirmation email)
-- and claim rows with the same BEGIN IMMEDIATE idiom used for bookings.
--
-- Token precedent (MoriNet 0003_tokens): tokens are stored HASHED
-- (sha256 hex) — the plaintext only ever exists in the emailed link.

CREATE TABLE IF NOT EXISTS email_outbox (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    booking_id    INTEGER NOT NULL REFERENCES bookings(id) ON DELETE CASCADE,
    kind          TEXT NOT NULL, -- 'confirmation' | 'reminder' | ... (Phase 4 vocab)
    status        TEXT NOT NULL DEFAULT 'pending'
                      CHECK (status IN ('pending', 'done', 'dead')),
    attempts      INTEGER NOT NULL DEFAULT 0,
    next_retry_at TEXT NOT NULL DEFAULT (datetime('now')),
    last_error    TEXT,
    sent_at       TEXT
);

CREATE INDEX IF NOT EXISTS ix_outbox_due
    ON email_outbox (status, next_retry_at);

CREATE TABLE IF NOT EXISTS booking_tokens (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    booking_id  INTEGER NOT NULL REFERENCES bookings(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('reschedule', 'cancel')),
    token_hash  TEXT NOT NULL UNIQUE, -- sha256 hex; plaintext never stored
    expires_at  TEXT NOT NULL,
    used_at     TEXT
);
