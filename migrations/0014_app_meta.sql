-- 0014_app_meta.sql — D1 (issue #2 / phase 7.1): bootstrap flag for config seeding.
-- The admin owns availability data after the first boot; this flag lets boot
-- distinguish a fresh database (seed from config) from an existing installation
-- (never re-seed, never wipe admin changes).

CREATE TABLE IF NOT EXISTS app_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
