//! Walking-skeleton acceptance suite — the phase's regression spine.
//! boot → config → migrate → real booking → read-back via the slot page.

mod common;

use common::*;

/// (a) All 9 v1 tables exist and the double-booking partial unique index is
/// present with its WHERE clause (TM-P1-01 proof).
#[tokio::test]
async fn migrations_create_all_tables() {
    let store = bookie::db::Store::connect_memory().await.unwrap();
    let pool = store.pool();

    // static probe strings only — no interpolation (bind-only rule applies to tests too)
    let probes = [
        "SELECT COUNT(*) FROM event_types",
        "SELECT COUNT(*) FROM availability_rules",
        "SELECT COUNT(*) FROM date_overrides",
        "SELECT COUNT(*) FROM bookings",
        "SELECT COUNT(*) FROM email_outbox",
        "SELECT COUNT(*) FROM booking_tokens",
        "SELECT COUNT(*) FROM calendar_connections",
        "SELECT COUNT(*) FROM calendars",
        "SELECT COUNT(*) FROM busy_cache",
    ];
    for probe in probes {
        let (n,): (i64,) = sqlx::query_as(probe).fetch_one(pool).await.unwrap();
        assert!(n >= 0, "table probe failed: {probe}");
    }

    // partial unique index proof
    let rows = sqlx::query("PRAGMA index_list('bookings')")
        .fetch_all(pool)
        .await
        .unwrap();
    let names: Vec<String> = rows
        .iter()
        .map(|r| sqlx::Row::try_get::<String, _>(r, "name").unwrap())
        .collect();
    assert!(
        names.iter().any(|n| n == "ux_bookings_slot"),
        "ux_bookings_slot missing from index_list: {names:?}"
    );
    let idx_sql: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'ux_bookings_slot'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(
        idx_sql.to_uppercase().contains("WHERE"),
        "ux_bookings_slot must be a PARTIAL index (WHERE status IN ...): {idx_sql}"
    );
    assert!(
        idx_sql.contains("pending") && idx_sql.contains("confirmed"),
        "partial index must filter active statuses: {idx_sql}"
    );
}

/// (b) WAL on a real file DB (SaussuNet acceptance excerpt port).
#[tokio::test]
async fn wal_on_live_db() {
    let dir = temp_dir("wal");
    let store = bookie::db::Store::connect(&dir.join("bookie.db"))
        .await
        .unwrap();
    let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(mode.to_lowercase(), "wal", "WAL on the live DB");
    drop(store);
    std::fs::remove_dir_all(&dir).ok();
}

/// (c) Full acceptance slice: boot_open on a temp dir with a real config.toml,
/// slot page shows slots, book → 303 → confirmation shows the attendee,
/// slot page re-read shows the booked slot gone.
#[tokio::test]
async fn end_to_end_booking() {
    let dir = temp_dir("e2e");
    let db_path = dir.join("bookie.db");
    let config_body = format!(
        "[server]\ndb_path = \"{}\"\n\n[host]\nslug = \"host\"\ndisplay_name = \"Test Host\"\ntimezone = \"Europe/Paris\"\n\n[[event_types]]\nslug = \"30min\"\ntitle = \"30 Minute Meeting\"\nduration_min = 30\nslot_increment_min = 15\nvideo = \"none\"\n\n[availability]\n{}\n",
        db_path.display(),
        ["monday", "tuesday", "wednesday", "thursday", "friday"]
            .iter()
            .map(|d| format!(
                "[[availability.weekly]]\nday = \"{d}\"\nstart = \"09:00\"\nend = \"17:00\"\n"
            ))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, &config_body).unwrap();

    // drive the exact production sequence (boot_open)
    let file_cfg = bookie::config::load_config(&config_path).unwrap();
    let cfg = bookie::config::resolve(file_cfg).unwrap();
    let (store, cfg) = bookie::boot_open(cfg).await.expect("boot_open");
    assert!(db_path.exists(), "boot created the SQLite DB file");
    let app = router_for(store, cfg);

    // slot page shows at least one slot (fixed clock: Mon 2026-12-07 09:00 Paris)
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, axum::http::StatusCode::OK, "slot page 200");
    assert!(body.contains("30 Minute Meeting"), "event title rendered");
    let slot = "2026-12-07T09:00:00";
    assert!(
        body.contains(slot),
        "slot page must offer the 09:00 slot; body was:\n{body}"
    );

    // book it
    let (status, _, location) = post_form(
        &app,
        "/h/host/30min/book",
        &format!("slot={slot}&name=Alice+Smith&email=alice%40example.com&notes=Hello+there"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::SEE_OTHER, "PRG redirect");
    let location = location.expect("303 has a Location header");

    // confirmation shows the attendee + the D-05 email-pending note
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, axum::http::StatusCode::OK, "confirmation 200");
    assert!(body.contains("Alice Smith"), "confirmation shows attendee");
    assert!(
        body.contains("A confirmation email will arrive"),
        "D-05 email-pending note present"
    );

    // read-back: the booked slot is gone from the slot page
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(
        !body.contains(slot),
        "booked slot must disappear from the slot page"
    );

    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// (d) Second POST to the same slot returns 409 and exactly one row exists.
#[tokio::test]
async fn double_book_returns_409() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let pool = store.pool();

    let form = "slot=2026-12-07T10%3A00%3A00&name=Alice&email=alice%40example.com&notes=";
    let (status, _, _) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(
        status,
        axum::http::StatusCode::SEE_OTHER,
        "first booking ok"
    );

    let (status, body, _) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(
        status,
        axum::http::StatusCode::CONFLICT,
        "second claim of the same slot must be 409"
    );
    assert!(
        body.contains("just booked by someone else"),
        "409 page carries the UI-SPEC copy"
    );

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM bookings")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(count, 1, "exactly one bookings row exists");
}

/// Unknown event slug → 404 page (slug validation + fallback).
#[tokio::test]
async fn unknown_event_returns_404() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/nope").await;
    assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
    assert!(body.contains("Page not found"), "UI-SPEC 404 copy");

    // invalid slug characters never reach the DB
    let (status, _) = get(&app, "/h/host/..%2F..").await;
    assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
}
