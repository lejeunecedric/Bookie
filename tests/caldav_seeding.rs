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
    assert_eq!(bytes, b"rotated-fixture");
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
    // Stored bytes equal the SecretString's bytes (opaque BLOB, PD-4 interim).
    assert_eq!(bytes, secret.as_bytes());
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
async fn migration_version_count_is_five() {
    // 02-01 adds 0005 and "no later Phase 2 plan adds a migration".
    let store = Store::connect_memory().await.unwrap();
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM _sqlx_migrations")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 5, "expected exactly 5 embedded migrations");
}
