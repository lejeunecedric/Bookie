//! D-11 / SEC-04 acceptance tests: config→DB caldav seeding, opaque
//! password_bytes, DB file 0600 perms (TM-P2-04), busy_cache uniqueness
//! (TM-P2-03), and exclusion matching (D-12).
//!
//! All fixture values are neutral placeholders — never real credentials.

mod common;

use bookie::config::{CaldavSection, FileConfig, resolve};
use bookie::db::{Store, models};
use bookie::secrets::SecretString;

fn fixture_connection(url: &str, secret: &str) -> CaldavSection {
    CaldavSection {
        url: url.into(),
        username: "fixture-user".into(),
        password: SecretString::new(secret.into()),
        allow_private: false,
        exclude_calendars: vec![],
    }
}

#[tokio::test]
async fn seed_upserts_idempotent() {
    let store = Store::connect_memory().await.unwrap();
    let cal = fixture_connection("https://caldav.example.com/dav/", "fixture-secret");
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&cal))
        .await
        .unwrap();
    // Re-running the seeder must not duplicate the row.
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&cal))
        .await
        .unwrap();
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(
        count, 1,
        "seeder must be idempotent on (base_url, username)"
    );

    // A rotated secret updates the existing row in place.
    let rotated = CaldavSection {
        password: SecretString::new("rotated-fixture".into()),
        ..fixture_connection("https://caldav.example.com/dav/", "fixture-secret")
    };
    models::seed_caldav_connections(store.pool(), &[rotated])
        .await
        .unwrap();
    let (bytes,): (Vec<u8>,) = sqlx::query_as("SELECT password_bytes FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .unwrap();
    // SEC-04 / V2-07: at rest the blob is encrypted, never plaintext —
    // different from the clear secret, in the current MAGIC-prefixed
    // format, and decrypting under the provisioned key returns it.
    assert_ne!(bytes, b"rotated-fixture");
    assert!(
        bookie::crypto::is_encrypted_blob(&bytes),
        "stored blob must carry the current encrypted format (MAGIC prefix)"
    );
    let decrypted = bookie::crypto::decrypt_stored(&bytes)
        .expect("provisioned key must decrypt the seeded blob");
    assert_eq!(decrypted, b"rotated-fixture");
}

#[tokio::test]
async fn password_bytes_roundtrip_is_opaque() {
    let store = Store::connect_memory().await.unwrap();
    let secret = "fixture-not-a-real-secret";
    let cal = fixture_connection("https://caldav.example.com/dav/", secret);
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&cal))
        .await
        .unwrap();
    let (bytes,): (Vec<u8>,) = sqlx::query_as("SELECT password_bytes FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .unwrap();
    // SEC-04 / V2-07: stored bytes are an encrypted blob — different from
    // the plaintext, in the current MAGIC-prefixed format, and decrypting
    // under the provisioned key returns the original secret.
    assert_ne!(bytes, secret.as_bytes());
    assert!(
        bookie::crypto::is_encrypted_blob(&bytes),
        "stored blob must carry the current encrypted format (MAGIC prefix)"
    );
    let decrypted = bookie::crypto::decrypt_stored(&bytes)
        .expect("provisioned key must decrypt the seeded blob");
    assert_eq!(decrypted, secret.as_bytes());
    // The plaintext never rides Debug of the section that carries it.
    let dbg = format!("{:?}", cal);
    assert!(!dbg.contains(secret), "Debug leaked the caldav password");
    assert!(dbg.contains("***"), "Debug must redact SecretString");
    assert_eq!(format!("{}", cal.password), "***");
}

#[cfg(unix)]
#[tokio::test]
async fn db_file_mode_is_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = common::temp_dir("caldav-seed-perms");
    let db = dir.join("bookie.db");
    let _store = Store::connect(&db).await.unwrap();
    let mode = std::fs::metadata(&db).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "DB file must be owner-only (SEC-04)");
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
#[tokio::test]
async fn wal_siblings_get_0600_best_effort() {
    use std::os::unix::fs::PermissionsExt;
    let dir = common::temp_dir("caldav-seed-wal");
    let db = dir.join("bookie.db");
    let store = Store::connect(&db).await.unwrap();
    // Force a write so the WAL siblings materialize.
    sqlx::query("INSERT INTO calendar_connections (base_url, username, enabled) VALUES (?, ?, 1)")
        .bind("https://caldav.example.com/dav/")
        .bind("fixture-user")
        .execute(store.pool())
        .await
        .unwrap();
    let mut seen = 0;
    for suffix in ["-wal", "-shm"] {
        let sib_path = format!("{}{}", db.display(), suffix);
        if let Ok(md) = std::fs::metadata(&sib_path) {
            seen += 1;
            assert_eq!(
                md.permissions().mode() & 0o777,
                0o600,
                "WAL sibling {suffix} must be 0600 (TM-P2-04)"
            );
        }
    }
    assert!(seen >= 1, "expected at least one WAL sibling after a write");
    drop(store);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn busy_cache_unique_index_enforced() {
    let store = Store::connect_memory().await.unwrap();
    sqlx::query("INSERT INTO calendar_connections (base_url, username, enabled) VALUES (?, ?, 1)")
        .bind("https://caldav.example.com/dav/")
        .bind("fixture-user")
        .execute(store.pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO calendars (connection_id, url, display_name) VALUES (1, ?, ?)")
        .bind("https://caldav.example.com/dav/fixture/cal1")
        .bind("Cal One")
        .execute(store.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, intervals_json) \
         VALUES (1, ?, ?, '[]')",
    )
    .bind("2026-12-07T00:00:00Z")
    .bind("2026-12-08T00:00:00Z")
    .execute(store.pool())
    .await
    .unwrap();
    // TM-P2-03: the 0005 unique index must reject a duplicate
    // (calendar_id, range_start, range_end).
    let dup = sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, intervals_json) \
         VALUES (1, ?, ?, '[]')",
    )
    .bind("2026-12-07T00:00:00Z")
    .bind("2026-12-08T00:00:00Z")
    .execute(store.pool())
    .await;
    let err = dup.expect_err("duplicate (calendar, range) must violate the unique index");
    assert!(
        models::is_unique_violation(&err),
        "expected a UNIQUE constraint violation, got {err}"
    );
}

#[test]
fn excluded_calendar_check_busy_zero() {
    // D-12: case-insensitive display_name equality OR URL substring.
    let excludes = vec![
        "Holidays".to_string(),
        "https://caldav.example.com/shared/".to_string(),
    ];
    assert!(models::excluded_by_list(
        "https://caldav.example.com/dav/holidays",
        "holidays",
        &excludes
    ));
    assert!(models::excluded_by_list(
        "https://caldav.example.com/dav/other",
        "HOLIDAYS",
        &excludes
    ));
    assert!(models::excluded_by_list(
        "https://caldav.example.com/SHARED/cal1.ics",
        "Work",
        &excludes
    ));
    assert!(!models::excluded_by_list(
        "https://caldav.example.com/dav/personal",
        "Personal",
        &excludes
    ));
    assert!(!models::excluded_by_list(
        "https://caldav.example.com/dav/personal",
        "Personal",
        &[]
    ));
}

#[tokio::test]
async fn debug_output_never_contains_password() {
    // Hermetic: IP-literal host + allow_private means resolve() needs no DNS.
    let secret = "fixture-runtime-dbg-secret";
    let fc = FileConfig {
        caldav: vec![CaldavSection {
            url: "https://127.0.0.1/dav/".into(),
            username: "fixture".into(),
            password: SecretString::new(secret.into()),
            allow_private: true,
            exclude_calendars: vec![],
        }],
        ..FileConfig::default()
    };
    let rt = resolve(fc).expect("allow_private config resolves");
    let dbg = format!("{rt:?}");
    assert!(
        !dbg.contains(secret),
        "RuntimeConfig Debug leaked caldav password"
    );

    let store = Store::connect_memory().await.unwrap();
    models::seed_caldav_connections(store.pool(), &rt.caldav)
        .await
        .unwrap();
    let (id, base_url, username, allow_private, consecutive_failures): (
        i64,
        String,
        String,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT id, base_url, username, allow_private, consecutive_failures \
         FROM calendar_connections",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(base_url, "https://127.0.0.1/dav/");
    assert_eq!(username, "fixture");
    assert_eq!(allow_private, 1, "allow_private must seed from config");
    assert_eq!(consecutive_failures, 0, "0005 column default");
    let row_dbg = format!("{id} {base_url} {username}");
    assert!(
        !row_dbg.contains(secret),
        "seeded-row Debug leaked password"
    );
}

#[tokio::test]
async fn migration_version_count_is_fifteen() {
    // 06-01 adds 0010 (admin sessions); 06-02 adds 0011 (email overrides);
    // quick task 261225-brand-logo adds 0012 (host branding);
    // quick task availability-day-checkboxes-and-date-blocks adds 0013
    // (date_overrides.block_id for « non disponible » ranges);
    // phase 7.1 (issue #2) adds 0014 (app_meta bootstrap flag, D1);
    // phase 8 task 08-02 adds 0015 (dashboard-owned SMTP singleton).
    let store = Store::connect_memory().await.unwrap();
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM _sqlx_migrations")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 15, "expected exactly 15 embedded migrations");
}

/// 02-03 (D-12): discovered calendars are seeded with `check_busy = 1`
/// default; the exclusion list drops the matching ones to 0. Re-running the
/// seed is idempotent on `(connection_id, url)` — no duplicate rows.
#[tokio::test]
async fn seed_calendars_for_connection_applies_d12_exclusions_idempotently() {
    let store = Store::connect_memory().await.unwrap();
    let cal = fixture_connection("https://caldav.example.com/dav/", "fixture-secret");
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&cal))
        .await
        .unwrap();
    let (conn_id,): (i64,) =
        sqlx::query_as("SELECT id FROM calendar_connections WHERE username = ?")
            .bind("fixture-user")
            .fetch_one(store.pool())
            .await
            .unwrap();
    let discovered = vec![
        (
            "https://caldav.example.com/dav/work/".to_string(),
            Some("Work".to_string()),
        ),
        (
            "https://caldav.example.com/dav/holidays/".to_string(),
            Some("Holidays".to_string()),
        ),
        (
            "https://caldav.example.com/dav/personal/".to_string(),
            Some("Personal notes".to_string()),
        ),
    ];
    // D-12: "Holidays" drops via case-insensitive display_name equality;
    // "personal" drops via URL substring; Work stays check_busy = 1.
    let excludes = vec!["Holidays".to_string(), "personal".to_string()];
    models::seed_calendars_for_connection(store.pool(), conn_id, &discovered, &excludes)
        .await
        .unwrap();
    // Re-run must be idempotent on (connection_id, url) — no duplicates.
    models::seed_calendars_for_connection(store.pool(), conn_id, &discovered, &excludes)
        .await
        .unwrap();
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT url, check_busy FROM calendars ORDER BY url")
            .fetch_all(store.pool())
            .await
            .unwrap();
    assert_eq!(rows.len(), 3, "re-seeding must not duplicate rows");
    assert_eq!(
        rows[0],
        ("https://caldav.example.com/dav/holidays/".to_string(), 0)
    );
    assert_eq!(
        rows[1],
        ("https://caldav.example.com/dav/personal/".to_string(), 0)
    );
    assert_eq!(
        rows[2],
        ("https://caldav.example.com/dav/work/".to_string(), 1)
    );
}

/// The corrected fact (D-13, carried from 02-01; made true by the
/// Gap-1 fix): a non-resolving CalDAV host must NOT hard-fail boot.
/// `boot_open` warns and continues — the connection row is seeded,
/// discovery finds nothing (and now persists a `discovery_*` slug in
/// `last_error`), and the request path fails closed instead: an enabled
/// connection with zero calendars yields Unreachable ⇒ zero slots.
#[tokio::test]
async fn boot_with_unresolvable_caldav_warns_and_continues() {
    let dir = common::temp_dir("caldav-boot-unresolvable");
    let db = dir.join("bookie.db");
    let mut fc = common::test_file_config();
    fc.server.db_path = db.to_string_lossy().into_owned();
    fc.caldav = vec![fixture_connection(
        "https://caldav.example.com/dav/",
        "fixture-secret",
    )];
    let legacy_smtp = fc.smtp.clone();
    let cfg = resolve(fc).expect("config resolves (unresolvable caldav host only warns)");
    let (store, _cfg, _smtp_manager) = bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("boot must not fail on an unresolvable CalDAV host (D-13 corrected fact)");
    let (conns,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(conns, 1, "the connection row is seeded at boot");
    let (cals,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendars")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(
        cals, 0,
        "discovery cannot reach the host — no calendars seeded, boot continues"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 02-VERIFICATION Gap 1 (observability half): a boot whose CalDAV
/// discovery fails must record WHY — `last_error` gets a stable
/// `discovery_*` slug instead of staying NULL.
#[tokio::test]
async fn boot_discovery_failure_persists_last_error() {
    let dir = common::temp_dir("caldav-boot-last-error");
    let db = dir.join("bookie.db");
    let mut fc = common::test_file_config();
    fc.server.db_path = db.to_string_lossy().into_owned();
    fc.caldav = vec![fixture_connection(
        "https://caldav.example.com/dav/",
        "fixture-secret",
    )];
    let legacy_smtp = fc.smtp.clone();
    let cfg = resolve(fc).expect("config resolves (unresolvable caldav host only warns)");
    let (store, _cfg, _smtp_manager) = bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("boot must not fail on an unreachable CalDAV host");
    let (last_error,): (Option<String>,) =
        sqlx::query_as("SELECT last_error FROM calendar_connections")
            .fetch_one(store.pool())
            .await
            .unwrap();
    let last_error = last_error.expect("boot discovery failure must persist last_error (Gap 1)");
    assert!(
        last_error.starts_with("discovery_"),
        "last_error must carry the stable discovery_* slug, got {last_error:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}
