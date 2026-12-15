//! 02-03 Task 1 acceptance: the TTL busy cache (research §4.2, PD-9/PD-10,
//! TM-P2-03 uniqueness, TM-P2-12 malformed-row rejection) plus the
//! credential-leak contract (TM-P2-11). Neutral fixture values only —
//! never real credentials.

use bookie::calendar::{Interval, ProviderError, cache};
use bookie::config::CaldavSection;
use bookie::db::{Store, models};
use bookie::secrets::SecretString;
use chrono::{DateTime, Utc};

fn instant(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .expect("fixture instant")
        .with_timezone(&Utc)
}

/// Seed one connection + one check_busy calendar; returns (conn_id, cal_id).
async fn seed_connection_and_calendar(store: &Store, secret: &str) -> (i64, i64) {
    let cal = CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "fixture-user".into(),
        password: SecretString::new(secret.into()),
        allow_private: false,
        exclude_calendars: vec![],
    };
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&cal))
        .await
        .expect("seed connection");
    let (conn_id,): (i64,) =
        sqlx::query_as("SELECT id FROM calendar_connections WHERE username = ?")
            .bind("fixture-user")
            .fetch_one(store.pool())
            .await
            .expect("connection id");
    models::seed_calendars_for_connection(
        store.pool(),
        conn_id,
        &[(
            "https://caldav.example.com/dav/work/".to_string(),
            Some("Work".to_string()),
        )],
        &[],
    )
    .await
    .expect("seed calendars");
    let (cal_id,): (i64,) = sqlx::query_as("SELECT id FROM calendars WHERE connection_id = ?")
        .bind(conn_id)
        .fetch_one(store.pool())
        .await
        .expect("calendar id");
    (conn_id, cal_id)
}

const RANGE_START: &str = "2026-12-06T23:00:00Z";
const RANGE_END: &str = "2026-12-20T23:00:00Z";

#[tokio::test]
async fn upsert_is_idempotent_on_conflict_key() {
    let store = Store::connect_memory().await.unwrap();
    let (_, cal_id) = seed_connection_and_calendar(&store, "fixture-secret").await;
    let first = vec![Interval::new(
        instant("2026-12-08T10:00:00Z"),
        instant("2026-12-08T10:30:00Z"),
    )];
    let second = vec![
        Interval::new(
            instant("2026-12-09T09:00:00Z"),
            instant("2026-12-09T09:30:00Z"),
        ),
        Interval::new(
            instant("2026-12-10T09:00:00Z"),
            instant("2026-12-10T10:00:00Z"),
        ),
    ];
    cache::upsert_busy(store.pool(), cal_id, RANGE_START, RANGE_END, &first)
        .await
        .unwrap();
    cache::upsert_busy(store.pool(), cal_id, RANGE_START, RANGE_END, &second)
        .await
        .unwrap();
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM busy_cache")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(
        count, 1,
        "the 0005 unique index must collapse re-upserts to one row"
    );
    let cached = cache::cached_busy(
        store.pool(),
        cal_id,
        RANGE_START,
        RANGE_END,
        cache::BUSY_CACHE_TTL_SECS,
    )
    .await
    .unwrap()
    .expect("fresh row");
    assert_eq!(cached, second, "the latest upsert wins");
    // A different range key is a DIFFERENT row (the unique index includes it).
    cache::upsert_busy(
        store.pool(),
        cal_id,
        RANGE_END,
        "2027-01-03T23:00:00Z",
        &first,
    )
    .await
    .unwrap();
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM busy_cache")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn cached_busy_respects_ttl() {
    let store = Store::connect_memory().await.unwrap();
    let (_, cal_id) = seed_connection_and_calendar(&store, "fixture-secret").await;
    // Expired row: 10 minutes old vs the 300 s TTL constant (PD-10).
    sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, fetched_at, intervals_json) \
         VALUES (?, ?, ?, datetime('now', '-600 seconds'), ?)",
    )
    .bind(cal_id)
    .bind(RANGE_START)
    .bind(RANGE_END)
    .bind(r#"[["2026-12-08T10:00:00Z","2026-12-08T10:30:00Z"]]"#)
    .execute(store.pool())
    .await
    .unwrap();
    assert!(
        cache::cached_busy(
            store.pool(),
            cal_id,
            RANGE_START,
            RANGE_END,
            cache::BUSY_CACHE_TTL_SECS
        )
        .await
        .unwrap()
        .is_none(),
        "a row older than the TTL is a miss (PD-9/PD-10)"
    );
    // Upsert refreshes the row to fresh → hit.
    let ivs = vec![Interval::new(
        instant("2026-12-08T10:00:00Z"),
        instant("2026-12-08T10:30:00Z"),
    )];
    cache::upsert_busy(store.pool(), cal_id, RANGE_START, RANGE_END, &ivs)
        .await
        .unwrap();
    assert_eq!(
        cache::cached_busy(
            store.pool(),
            cal_id,
            RANGE_START,
            RANGE_END,
            cache::BUSY_CACHE_TTL_SECS
        )
        .await
        .unwrap(),
        Some(ivs)
    );
}

#[tokio::test]
async fn cached_busy_rejects_malformed_json() {
    let store = Store::connect_memory().await.unwrap();
    let (_, cal_id) = seed_connection_and_calendar(&store, "fixture-secret").await;
    let malformed = [
        "not json",
        "{}",
        r#"[["x","y"]]"#,
        r#"[["2026-12-08T10:00:00Z"]]"#,
        "[1,2]",
    ];
    for (i, bad) in malformed.iter().enumerate() {
        let range = format!("range-{i}");
        sqlx::query(
            "INSERT INTO busy_cache (calendar_id, range_start, range_end, fetched_at, intervals_json) \
             VALUES (?, ?, ?, datetime('now'), ?)",
        )
        .bind(cal_id)
        .bind(&range)
        .bind(RANGE_END)
        .bind(*bad)
        .execute(store.pool())
        .await
        .unwrap();
        assert!(
            cache::cached_busy(
                store.pool(),
                cal_id,
                &range,
                RANGE_END,
                cache::BUSY_CACHE_TTL_SECS
            )
            .await
            .unwrap()
            .is_none(),
            "malformed intervals_json must be a cache miss, never trusted (TM-P2-12): {bad}"
        );
    }
    // The valid empty calendar ("genuinely free") is a HIT with no intervals.
    sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, fetched_at, intervals_json) \
         VALUES (?, ?, ?, datetime('now'), '[]')",
    )
    .bind(cal_id)
    .bind("free")
    .bind(RANGE_END)
    .execute(store.pool())
    .await
    .unwrap();
    assert_eq!(
        cache::cached_busy(
            store.pool(),
            cal_id,
            "free",
            RANGE_END,
            cache::BUSY_CACHE_TTL_SECS
        )
        .await
        .unwrap(),
        Some(Vec::new())
    );
}

#[tokio::test]
async fn has_any_fresh_cache_per_connection() {
    let store = Store::connect_memory().await.unwrap();
    let (conn_a, cal_a) = seed_connection_and_calendar(&store, "fixture-secret-a").await;
    // A second, untouched connection.
    let cal_b_section = CaldavSection {
        url: "https://other.example.com/dav/".into(),
        username: "fixture-user-b".into(),
        password: SecretString::new("fixture-secret-b".into()),
        allow_private: false,
        exclude_calendars: vec![],
    };
    models::seed_caldav_connections(store.pool(), &[cal_b_section])
        .await
        .unwrap();
    let (conn_b,): (i64,) =
        sqlx::query_as("SELECT id FROM calendar_connections WHERE username = ?")
            .bind("fixture-user-b")
            .fetch_one(store.pool())
            .await
            .unwrap();
    models::seed_calendars_for_connection(
        store.pool(),
        conn_b,
        &[("https://other.example.com/dav/work/".to_string(), None)],
        &[],
    )
    .await
    .unwrap();

    let ivs = vec![Interval::new(
        instant("2026-12-08T10:00:00Z"),
        instant("2026-12-08T10:30:00Z"),
    )];
    cache::upsert_busy(store.pool(), cal_a, RANGE_START, RANGE_END, &ivs)
        .await
        .unwrap();
    assert!(
        cache::has_any_fresh_cache(store.pool(), conn_a, cache::BUSY_CACHE_TTL_SECS)
            .await
            .unwrap(),
        "connection A has a fresh row"
    );
    assert!(
        !cache::has_any_fresh_cache(store.pool(), conn_b, cache::BUSY_CACHE_TTL_SECS)
            .await
            .unwrap(),
        "freshness is per connection (the fail-closed decision input)"
    );
    // Expiring A's only row flips it.
    sqlx::query(
        "UPDATE busy_cache SET fetched_at = datetime('now', '-600 seconds') WHERE calendar_id = ?",
    )
    .bind(cal_a)
    .execute(store.pool())
    .await
    .unwrap();
    assert!(
        !cache::has_any_fresh_cache(store.pool(), conn_a, cache::BUSY_CACHE_TTL_SECS)
            .await
            .unwrap()
    );
}

/// TM-P2-11 leak contract: the cache stores only interval JSON, and
/// ProviderError Display/Debug never carry URLs, userinfo, or secrets.
#[tokio::test]
async fn cache_and_errors_never_leak_credentials() {
    let secret = "fixture-leak-probe-secret";
    let store = Store::connect_memory().await.unwrap();
    let (conn_id, cal_id) = seed_connection_and_calendar(&store, secret).await;
    let ivs = vec![Interval::new(
        instant("2026-12-08T10:00:00Z"),
        instant("2026-12-08T10:30:00Z"),
    )];
    cache::upsert_busy(store.pool(), cal_id, RANGE_START, RANGE_END, &ivs)
        .await
        .unwrap();
    let (dump,): (String,) = sqlx::query_as(
        "SELECT range_start || '|' || range_end || '|' || fetched_at || '|' || intervals_json \
         FROM busy_cache",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert!(
        !dump.contains(secret),
        "busy_cache must never store the password"
    );

    let errors = [
        ProviderError::Auth,
        ProviderError::NotFound,
        ProviderError::Forbidden,
        ProviderError::Timeout,
        ProviderError::Parse,
        ProviderError::RateLimited,
        ProviderError::Blocked("host resolves to a blocked range".into()),
        ProviderError::Network("connection failed".into()),
    ];
    for e in &errors {
        let shown = format!("{e} {e:?}");
        assert!(
            !shown.contains("://"),
            "ProviderError must not embed a URL: {shown}"
        );
        assert!(
            !shown.contains('@'),
            "ProviderError must not embed userinfo: {shown}"
        );
        assert!(!shown.contains(secret));
        // last_error persistence carries the bare variant name only.
        models::set_connection_status(store.pool(), conn_id, None, Some(e.variant_name()))
            .await
            .unwrap();
        let (last_error,): (String,) =
            sqlx::query_as("SELECT last_error FROM calendar_connections WHERE id = ?")
                .bind(conn_id)
                .fetch_one(store.pool())
                .await
                .unwrap();
        assert_eq!(last_error, e.variant_name());
        assert!(!last_error.contains(secret) && !last_error.contains("://"));
    }
}
