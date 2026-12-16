-- 0007_booking_confirm_secret.sql — per-booking ownership proof (SEC-01).
--
-- The confirmation page and .ics route are reachable by sequential booking id
-- today (the visitor cookie is only a timezone, D-04). This migration adds the
-- ownership proof: a 128-bit unguessable secret issued at claim time, stored
-- ONLY as its sha256 hex hash (0003 token precedent — plaintext never stored).
--
-- The HTTP layer gates both routes behind `?s=<32-hex-chars>` matching the
-- stored hash. Missing, wrong, or NULL secret → the standard 404 page (no
-- existence oracle, no distinct "forbidden" state that would confirm existence).
--
-- NULL = legacy/pre-migration row, fails closed at the HTTP layer (404).
-- SQLite UNIQUE treats NULLs as distinct, so legacy rows coexist legally.

ALTER TABLE bookings ADD COLUMN confirm_secret_hash TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS ux_bookings_confirm_secret
    ON bookings (confirm_secret_hash);