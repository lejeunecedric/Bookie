//! 05-01 acceptance tests: the write-back schema substrate (D-27, D-28,
//! D-31/TM-P5-04) — bookings carry a NULLABLE CalDAV pointer (href +
//! etag) that round-trips BYTE-FOR-BYTE, and calendars rows default to
//! `write_back = 0` until the 05-03 seeder runs.
//!
//! Everything here drives the production seam: `Store::connect_memory`
//! runs the embedded migrations (including 0009), so these tests are
//! also the runtime proof that the 0009 re-embed is live.

mod common;

use bookie::db::{Store, models};
use common::*;

/// Seeded store + one fixture booking (direct SQL insert — the pointer
/// columns are irrelevant to the insert, they must default NULL).
async fn fixture() -> (Store, i64) {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let et = models::event_type_by_slug(store.pool(), "30min")
        .await
        .expect("query event type")
        .expect("30min event type seeded");
    let booking_id = sqlx::query_as::<_, (i64,)>(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, \
         utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'Europe/Paris', \
         '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'Pointer Fixture', \
         'fixture@example.com') RETURNING id",
    )
    .bind(et.id)
    .fetch_one(store.pool())
    .await
    .expect("fixture booking insert")
    .0;
    (store, booking_id)
}

/// D-27: a freshly booked booking carries NO CalDAV pointer — both
/// columns NULL (legitimate pre-write state, no CHECK). Proves the
/// 0009 columns exist and default to NULL.
#[tokio::test]
async fn pointer_roundtrip_is_null_by_default() {
    let (store, booking_id) = fixture().await;
    let (href, etag): (Option<String>, Option<String>) =
        sqlx::query_as::<_, (Option<String>, Option<String>)>(
            "SELECT calendar_href, calendar_etag FROM bookings WHERE id = ?",
        )
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .expect("pointer columns must exist (0009)");
    assert!(href.is_none(), "fresh booking must have NULL calendar_href");
    assert!(etag.is_none(), "fresh booking must have NULL calendar_etag");

    // set → get round-trips through the accessor layer.
    let href = "https://cal.example/ns/booking.ics";
    let etag = "\"v1-etag\"";
    models::set_calendar_pointer(store.pool(), booking_id, href, Some(etag))
        .await
        .expect("set pointer");
    let got = models::calendar_pointer(store.pool(), booking_id)
        .await
        .expect("get pointer")
        .expect("pointer must be Some after set");
    assert_eq!(got.0, href);
    assert_eq!(got.1.as_deref(), Some(etag));
}

/// TM-P5-04a / D-31: etags are stored and returned BYTE-FOR-BYTE — no
/// trim, no quote-strip, no W/ handling, no unicode normalization. An
/// etag with odd characters survives set→get unchanged; a second set
/// overwrites BOTH columns atomically (no half-updated pointer).
#[tokio::test]
async fn etag_roundtrip_is_verbatim() {
    let (store, booking_id) = fixture().await;
    let odd_href = "https://cal.example/ns/%C3%A9.ics";
    // Raw string: W/"odd \"value\" with spaces" — quotes, spaces,
    // backslashes, and a percent-encoded unicode href.
    let odd_etag = r#"W/"odd \"value\" with spaces""#;
    models::set_calendar_pointer(store.pool(), booking_id, odd_href, Some(odd_etag))
        .await
        .expect("set odd pointer");
    let got = models::calendar_pointer(store.pool(), booking_id)
        .await
        .expect("get pointer")
        .expect("pointer must be Some");
    assert_eq!(got.0, odd_href, "href must round-trip byte-for-byte");
    assert_eq!(
        got.1.as_deref(),
        Some(odd_etag),
        "etag must round-trip byte-for-byte"
    );

    // Second set overwrites both columns.
    let href2 = "https://cal.example/ns/v2.ics";
    let etag2 = "\"v2\"";
    models::set_calendar_pointer(store.pool(), booking_id, href2, Some(etag2))
        .await
        .expect("overwrite pointer");
    let got2 = models::calendar_pointer(store.pool(), booking_id)
        .await
        .expect("get pointer")
        .expect("pointer must be Some after overwrite");
    assert_eq!(got2.0, href2);
    assert_eq!(got2.1.as_deref(), Some(etag2));
}

/// The cancel-retry path (05-05/05-06) relies on clear resetting BOTH
/// columns to NULL — a leftover etag would defeat the next write.
#[tokio::test]
async fn clear_pointer_sets_both_null() {
    let (store, booking_id) = fixture().await;
    models::set_calendar_pointer(
        store.pool(),
        booking_id,
        "https://cal.example/ns/x.ics",
        Some("\"x\""),
    )
    .await
    .expect("set pointer");
    models::clear_calendar_pointer(store.pool(), booking_id)
        .await
        .expect("clear pointer");

    let (href, etag): (Option<String>, Option<String>) =
        sqlx::query_as::<_, (Option<String>, Option<String>)>(
            "SELECT calendar_href, calendar_etag FROM bookings WHERE id = ?",
        )
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .expect("query pointer columns");
    assert!(href.is_none(), "clear must NULL calendar_href");
    assert!(etag.is_none(), "clear must NULL calendar_etag");
    assert!(
        models::calendar_pointer(store.pool(), booking_id)
            .await
            .expect("get pointer")
            .is_none(),
        "calendar_pointer must be None after clear"
    );
}

/// D-28 fail-safe: every calendars row defaults to `write_back = 0`
/// until the 05-03 seeder runs — a calendar nobody opted in can never
/// be written to by accident.
#[tokio::test]
async fn write_back_defaults_to_zero() {
    let store = Store::connect_memory().await.expect("memory store");
    // One connection + two discovered calendars, straight SQL (the
    // production seeder for calendars is 05-03's, not this plan's).
    let conn_id = sqlx::query_as::<_, (i64,)>(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled) \
         VALUES ('https://caldav.example.com/dav/', 'fixture-user', x'00', 1) RETURNING id",
    )
    .fetch_one(store.pool())
    .await
    .expect("connection insert")
    .0;
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name) \
         VALUES (?1, 'https://caldav.example.com/dav/work/', 'Work'), \
                (?1, 'https://caldav.example.com/dav/personal/', 'Personal')",
    )
    .bind(conn_id)
    .execute(store.pool())
    .await
    .expect("calendars insert");

    let rows: Vec<(i64,)> = sqlx::query_as::<_, (i64,)>("SELECT write_back FROM calendars")
        .fetch_all(store.pool())
        .await
        .expect("query write_back");
    assert_eq!(rows.len(), 2, "both calendars seeded");
    for (wb,) in &rows {
        assert_eq!(*wb, 0, "D-28: write_back must default to 0");
    }
    // The accessor sees nothing to write back while all rows are 0.
    let enabled = models::write_back_calendars(store.pool())
        .await
        .expect("write_back_calendars");
    assert!(enabled.is_empty(), "no write-back calendars at default 0");
}
