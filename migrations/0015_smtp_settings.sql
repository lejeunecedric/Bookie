-- 0015_smtp_settings.sql — Phase 8 / MAIL-06 / SEC-04.
-- One dashboard-owned SMTP account. No row means unconfigured. Password
-- bytes are opaque dedicated-AAD ciphertext; no-auth rows have NULL for
-- both username and password_bytes.

CREATE TABLE IF NOT EXISTS smtp_settings (
    id                 INTEGER PRIMARY KEY CHECK (id = 1),
    host               TEXT NOT NULL CHECK (length(trim(host)) > 0),
    port               INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    sender             TEXT NOT NULL CHECK (length(trim(sender)) > 0),
    username           TEXT,
    password_bytes     BLOB,
    allow_private      INTEGER NOT NULL DEFAULT 0 CHECK (allow_private IN (0, 1)),
    delivery_verified  INTEGER NOT NULL DEFAULT 0 CHECK (delivery_verified IN (0, 1)),
    updated_at         TEXT NOT NULL DEFAULT (datetime('now')),
    CHECK (
        (username IS NULL AND password_bytes IS NULL)
        OR (
            username IS NOT NULL
            AND length(trim(username)) > 0
            AND password_bytes IS NOT NULL
        )
    )
);
