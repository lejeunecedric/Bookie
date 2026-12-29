-- 0012_branding.sql — singleton host branding row: an optional raster logo
-- (BLOB + content type), a persistent banner position (left/right), and an
-- optional public site name (trimmed, at most 100 characters).
--
-- The logo is validated at the upload boundary (magic-byte sniffing,
-- 512 KiB max, PNG/JPEG/WebP only — SVG never accepted); the CHECK
-- constraints here are defense in depth so a hand-edited row can never
-- serve an unvalidated content type or a half-set logo pair. The site name
-- is trimmed and length-checked at the admin boundary; the CHECK here
-- backstops both (SQLite length() counts characters, like the handler).

CREATE TABLE IF NOT EXISTS branding (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    logo_blob         BLOB,
    logo_content_type TEXT CHECK (logo_content_type IS NULL OR logo_content_type IN (
        'image/png', 'image/jpeg', 'image/webp'
    )),
    logo_position     TEXT NOT NULL DEFAULT 'left' CHECK (logo_position IN ('left', 'right')),
    site_name         TEXT CHECK (site_name IS NULL OR (
        length(site_name) BETWEEN 1 AND 100 AND site_name = trim(site_name)
    )),
    updated_at        TEXT NOT NULL DEFAULT (datetime('now')),
    -- blob and content type are always set or cleared together
    CHECK ((logo_blob IS NULL) = (logo_content_type IS NULL))
);

INSERT OR IGNORE INTO branding (id) VALUES (1);
