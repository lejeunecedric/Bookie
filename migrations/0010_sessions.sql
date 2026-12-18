-- 0010_sessions.sql — host admin sessions and per-session CSRF state.
-- Plaintext session and CSRF tokens are never persisted; only SHA-256 hex hashes.

CREATE TABLE IF NOT EXISTS sessions (
    token_hash  TEXT PRIMARY KEY,
    csrf_hash   TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    expires_at  TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS ix_sessions_expires_at
    ON sessions (expires_at);
