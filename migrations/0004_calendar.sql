-- 0004_calendar.sql — CalDAV connection + busy-cache tables.
-- WHY on day one: the schema is v1-complete per the roadmap; consumers land in
-- Phase 2 (CalDAV free/busy read). password_bytes is an OPAQUE BLOB column
-- (SEC-04 forward-compat: encrypted bytes written by the Phase 2 crypto layer,
-- never plaintext credentials at rest).

CREATE TABLE IF NOT EXISTS calendar_connections (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    base_url        TEXT NOT NULL,
    username        TEXT NOT NULL,
    password_bytes  BLOB, -- opaque encrypted bytes (SEC-04); never plaintext
    discovered_home TEXT, -- resolved calendar-home-set URL
    enabled         INTEGER NOT NULL DEFAULT 1,
    last_sync_at    TEXT,
    last_error      TEXT
);

CREATE TABLE IF NOT EXISTS calendars (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id  INTEGER NOT NULL REFERENCES calendar_connections(id) ON DELETE CASCADE,
    url            TEXT NOT NULL,
    display_name   TEXT NOT NULL DEFAULT '',
    check_busy     INTEGER NOT NULL DEFAULT 1
);

-- Short-TTL free/busy cache (ARCHITECTURE Pattern 3): keyed by calendar +
-- fetched range; intervals_json is the expanded busy interval list.
CREATE TABLE IF NOT EXISTS busy_cache (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    calendar_id    INTEGER NOT NULL REFERENCES calendars(id) ON DELETE CASCADE,
    range_start    TEXT NOT NULL,
    range_end      TEXT NOT NULL,
    fetched_at     TEXT NOT NULL DEFAULT (datetime('now')),
    intervals_json TEXT NOT NULL DEFAULT '[]'
);
