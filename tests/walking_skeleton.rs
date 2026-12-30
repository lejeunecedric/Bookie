//! Walking-skeleton acceptance suite — the phase's regression spine.
//! boot → config → migrate → real booking → read-back via the slot page.

mod common;

use axum::body::Body;
use axum::http::Request;
use axum::response::Response;
use bookie::calendar::NoopProvider;
use bookie::calendar::writer::NoopWriter;
use bookie::http::AppState;
use chrono::TimeZone;
use common::*;
use std::sync::Arc;
use tower::ServiceExt;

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
    let file_config = bookie::config::load_config(&config_path).unwrap();
    let legacy_smtp = file_config.smtp.clone();
    let cfg = bookie::config::resolve(file_config).unwrap();
    let (store, cfg, _smtp_manager) = bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("boot_open");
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

    // confirmation shows the attendee + the booking controls; the D-05
    // email-activation note is gone
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, axum::http::StatusCode::OK, "confirmation 200");
    assert!(body.contains("Alice Smith"), "confirmation shows attendee");
    assert!(
        !body.contains("A confirmation email will arrive"),
        "D-05 email-activation note must be absent"
    );
    for control in ["Add to calendar", "Reschedule", "Cancel"] {
        assert!(
            body.contains(control),
            "confirmation control {control:?} preserved"
        );
    }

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

// ---------------------------------------------------------------------------
// 01-02: visitor-timezone display + visitor-zone day boundaries (D-04, D-08)
// ---------------------------------------------------------------------------

/// GET with explicit headers (cookie assertions); returns the full response.
async fn get_full(app: &axum::Router, uri: &str, headers: &[(&str, String)]) -> Response {
    let mut builder = Request::builder().uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, v.clone());
    }
    let req = builder.body(Body::empty()).unwrap();
    app.clone().oneshot(req).await.unwrap()
}

/// TIME-01 + TIME-03: a visitor in America/New_York books a Europe/Paris
/// host. The page renders the slot label in New York time, but the stored
/// row keeps the HOST wall-clock promise unchanged with utc_* derived from
/// local_start + zone_id (never the reverse).
#[tokio::test]
async fn cross_zone_booking_stores_host_wall_clock() {
    let cfg = test_runtime_config(); // host Europe/Paris
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // fixed clock: Mon 2026-12-07 08:00 UTC = 09:00 Paris = 03:00 New York.
    let (status, body) = get(&app, "/h/host/30min?tz=America%2FNew_York").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(
        body.contains("Showing times in America/New_York"),
        "tz line must show the visitor zone; body:\n{body}"
    );
    assert!(
        body.contains(">03:00<"),
        "09:00 Paris slot must render as 03:00 New York"
    );
    // The submitted value stays the host wall-clock (form contract unchanged).
    assert!(
        body.contains("2026-12-07T09:00:00"),
        "hidden slot value is host-local"
    );

    // The cookie alone (no query) must drive the same rendering.
    let resp = get_full(
        &app,
        "/h/host/30min",
        &[("cookie", "bookie_tz=America/New_York".to_string())],
    )
    .await;
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    let body = String::from_utf8_lossy(&bytes).to_string();
    assert!(
        body.contains("Showing times in America/New_York"),
        "bookie_tz cookie drives the zone"
    );

    // Book the 09:00 Paris slot.
    let (status, _, location) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T09%3A00%3A00&name=NY+Visitor&email=ny%40example.com&notes=",
    )
    .await;
    assert_eq!(
        status,
        axum::http::StatusCode::SEE_OTHER,
        "cross-zone booking accepted"
    );
    assert!(location.is_some());

    let (local_start, zone_id, utc_start): (String, String, String) =
        sqlx::query_as("SELECT local_start, zone_id, utc_start FROM bookings")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(
        local_start, "2026-12-07T09:00:00",
        "host wall-clock promise stored unchanged (TIME-01)"
    );
    assert_eq!(zone_id, "Europe/Paris", "zone_id is the host zone");
    assert_eq!(
        utc_start, "2026-12-07T08:00:00",
        "utc_start derived from local_start + zone_id via tz.rs"
    );
}

/// TIME-03 / D-08: the 14-day day strip starts at TODAY IN THE VISITOR ZONE.
/// Clock near UTC midnight: Paris is already Mon 7 Dec 05:30 while New York
/// is still Sun 6 Dec 23:30 — the strips must differ accordingly.
#[tokio::test]
async fn visitor_day_boundaries() {
    fn late_clock() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(2026, 12, 7, 4, 30, 0).unwrap()
    }
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = bookie::http::build_router(AppState {
        store: Arc::new(store),
        cfg: Arc::new(cfg),
        calendar: Arc::new(NoopProvider),
        clock: late_clock,
        rate: Arc::new(bookie::http::middleware::RateState::default()),
        login_rate: Arc::new(bookie::http::middleware::RateState::default()),
        // 04-06 seam stubs: the skeleton never drains or sends — the
        // recording fake and a fresh gate just satisfy the AppState shape.
        smtp_manager: smtp_manager_for(Arc::new(FakeTransport::default())),
        smtp_admin: Arc::new(bookie::http::admin::smtp::SmtpAdminState::default()),
        calendar_writer: Arc::new(NoopWriter),
        drain_gate: Arc::new(bookie::email::drain::DrainGate::new()),
    });

    // Visitor in New York: today there is Sun 6 Dec — it must be day 0.
    let (status, body) = get(&app, "/h/host/30min?tz=America%2FNew_York").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(
        body.contains("Sun 6 Dec"),
        "day strip must start at today-in-New-York"
    );

    // Host-zone default: today in Paris is Mon 7 Dec — Sun 6 Dec is past.
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(
        body.contains("Mon 7 Dec"),
        "host window starts today-in-Paris"
    );
    assert!(
        !body.contains("Sun 6 Dec"),
        "host-zone window must not include the visitor-zone yesterday"
    );
}

/// D-04 / PATTERNS: `?tz=` sets the bookie_tz cookie — Max-Age one year,
/// SameSite=Lax, deliberately NOT HttpOnly (the inline Intl script in 01-03
/// must be able to set it).
#[tokio::test]
async fn tz_cookie_set_on_query() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let resp = get_full(&app, "/h/host/30min?tz=Asia%2FKolkata", &[]).await;
    let cookies: Vec<String> = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    let cookie = cookies
        .iter()
        .find(|c| c.starts_with("bookie_tz=Asia/Kolkata"))
        .unwrap_or_else(|| panic!("bookie_tz cookie missing from {cookies:?}"));
    assert!(
        cookie.contains("Max-Age=31536000"),
        "one-year Max-Age: {cookie}"
    );
    assert!(cookie.contains("SameSite=Lax"), "SameSite=Lax: {cookie}");
    assert!(
        !cookie.contains("HttpOnly"),
        "tz cookie is deliberately NOT HttpOnly (D-04): {cookie}"
    );

    // Unknown zones must NOT poison the cookie — falls back to host zone.
    let resp = get_full(&app, "/h/host/30min?tz=Mars%2FOlympus_Mons", &[]).await;
    let cookies: Vec<String> = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert!(
        !cookies.iter().any(|c| c.contains("Mars")),
        "invalid tz must not be stored: {cookies:?}"
    );
}

/// Task 2 (01-03): attendees persisted, confirmation in visitor zone with
/// host parenthetical, D-09 jitsi video link, TZID .ics with VTIMEZONE +
/// ATTENDEE lines + attachment filename, foreign booking id → 404 page.
#[tokio::test]
async fn confirmation_video_attendees_ics_and_foreign_404() {
    let mut fc = test_file_config();
    fc.event_types[0].video = "jitsi".into();
    let cfg = bookie::config::resolve(fc).expect("resolve");
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (status, _, location) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T09%3A00%3A00&name=Alice+Smith&email=alice%40example.com\
         &notes=Bring+slides&attendees=bob%40example.com%2Ccarol%40example.com",
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::SEE_OTHER, "PRG");
    let location = location.expect("Location header");
    // SEC-01: Location now carries ?s=<secret>; parse id from the path segment.
    let path = location.split('?').next().unwrap();
    let id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();

    // attendees_json persisted as a JSON array of both extra attendees
    let et = bookie::db::models::event_type_by_slug(store.pool(), "30min")
        .await
        .unwrap()
        .expect("event type");
    let row = bookie::db::models::booking_by_id(store.pool(), id, et.id)
        .await
        .unwrap()
        .expect("booking row");
    assert_eq!(
        row.attendees_json, r#"["bob@example.com","carol@example.com"]"#,
        "attendees persisted as JSON array"
    );

    // Confirmation in the visitor's zone (cookie) with host parenthetical,
    // the D-09 video link, and the D-05 note.
    let (status, body) = get_with_cookie(&app, &location, "bookie_tz=America/New_York").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(
        body.contains("03:00"),
        "09:00 Paris = 03:00 New York; body:\n{body}"
    );
    assert!(
        body.contains("America/New_York"),
        "visitor zone spelled out"
    );
    assert!(body.contains("host time"), "host-zone parenthetical");
    assert!(
        body.contains("meet.jit.si/bookie-30min-"),
        "jitsi video link; body:\n{body}"
    );
    assert!(
        !body.contains("A confirmation email will arrive"),
        "D-05 email-activation note must be absent"
    );
    for control in ["Add to calendar", "Reschedule", "Cancel"] {
        assert!(
            body.contains(control),
            "confirmation control {control:?} preserved"
        );
    }

    // Host-zone default: no host parenthetical when zones match.
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(body.contains("Europe/Paris"));
    assert!(!body.contains("host time"), "same zone → no parenthetical");

    // .ics route: attachment, TZID + VTIMEZONE, ATTENDEE lines, never Z.
    // SEC-01: the .ics route also requires ?s=; extract the secret from the
    // confirmation Location and append it to the .ics URL.
    let secret = location.split("?s=").nth(1).expect("secret in Location");
    let ics_url = format!(
        "{}/calendar.ics?s={}",
        location.split('?').next().unwrap(),
        secret
    );
    let (status, headers, ics) = get_with_headers(&app, &ics_url, &[]).await;
    assert_eq!(status, axum::http::StatusCode::OK, "ics 200");
    assert!(
        headers
            .get("content-type")
            .is_some_and(|v| v.to_str().unwrap().starts_with("text/calendar")),
        "text/calendar content-type"
    );
    let disp = headers
        .get("content-disposition")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    assert!(
        disp.contains("attachment") && disp.contains(&format!("bookie-30min-{id}.ics")),
        "attachment filename from validated slug + numeric id; got: {disp}"
    );
    assert!(ics.contains("BEGIN:VTIMEZONE"), "VTIMEZONE present:\n{ics}");
    assert!(ics.contains("TZID:Europe/Paris"));
    assert!(ics.contains("DTSTART;TZID=Europe/Paris"));
    for line in ics
        .lines()
        .filter(|l| l.starts_with("DTSTART") || l.starts_with("DTEND"))
    {
        assert!(!line.trim_end().ends_with('Z'), "Z-suffixed: {line}");
    }
    assert!(ics.contains("mailto:alice@example.com"), "primary attendee");
    assert!(ics.contains("mailto:bob@example.com"), "extra attendee bob");
    assert!(
        ics.contains("mailto:carol@example.com"),
        "extra attendee carol"
    );

    // Foreign / unknown booking id → UI-SPEC Page 3 copy.
    let (status, body) = get(&app, &format!("/h/host/30min/book/{}", id + 900)).await;
    assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
    assert!(body.contains("Page not found"), "404 heading");
    assert!(
        body.contains("We couldn&#39;t find that booking page."),
        "404 body copy"
    );
}

/// 999.1-02 (AVAIL-05, ROADMAP criterion 1): `video = "kmeet"` yields a
/// zero-API room URL on a real booking — default host shape
/// `https://kmeet.infomaniak.com/bookie-{slug}-{8 alnum}` on the confirmation
/// page, and the configured `kmeet_host` respected when set (wiring proof:
/// RuntimeConfig.video.kmeet_host flows through service::book).
#[tokio::test]
async fn kmeet_booking_produces_room_url() {
    // Default host: kmeet_host unset → generation-time default applies.
    let mut fc = test_file_config();
    fc.event_types[0].video = "kmeet".into();
    let cfg = bookie::config::resolve(fc).expect("resolve");
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (status, _, location) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T09%3A00%3A00&name=Alice+Smith&email=alice%40example.com",
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::SEE_OTHER, "PRG");
    let location = location.expect("Location header");

    let (status, body) = get(&app, &location).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let prefix = "https://kmeet.infomaniak.com/bookie-30min-";
    let start = body
        .find(prefix)
        .unwrap_or_else(|| panic!("kmeet room url missing; body:\n{body}"));
    let rest = &body[start + prefix.len()..];
    let code: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    assert_eq!(
        code.len(),
        8,
        "room code must be exactly 8 alphanumeric chars: {code:?}"
    );

    // Configured host: RuntimeConfig.video.kmeet_host must reach the URL
    // (PD-2b wiring — server config, not caller input).
    let mut fc2 = test_file_config();
    fc2.event_types[0].video = "kmeet".into();
    fc2.video.kmeet_host = Some("kmeet.example.org".into());
    let cfg2 = bookie::config::resolve(fc2).expect("resolve");
    assert_eq!(cfg2.video.kmeet_host.as_deref(), Some("kmeet.example.org"));
    let store2 = memory_store_seeded(&cfg2).await;
    let app2 = router_for(store2, cfg2);
    let (status, _, location) = post_form(
        &app2,
        "/h/host/30min/book",
        "slot=2026-12-07T09%3A00%3A00&name=Bob+Jones&email=bob%40example.com",
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::SEE_OTHER, "PRG");
    let location = location.expect("Location header");
    let (status, body) = get(&app2, &location).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(
        body.contains("https://kmeet.example.org/bookie-30min-"),
        "configured kmeet host must be respected; body:\n{body}"
    );
}

// ---------------------------------------------------------------------------
// 01-04: consolidated phase acceptance — real binary boot, concurrency arbiter
// ---------------------------------------------------------------------------

/// ROADMAP criterion 1 (minus musl, Phase 7): spawn the REAL binary via
/// CARGO_BIN_EXE_bookie with a TOML config in a temp dir, poll until the
/// slot page answers, complete a booking over raw HTTP/1.1 (std::net),
/// read it back, then SIGTERM and assert a clean exit 0.
#[test]
fn full_boot_acceptance() {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let dir = temp_dir("boot");
    let db_path = dir.join("bookie.db");

    // Ephemeral port: bind :0, learn the port, release it for the child.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let config_body = format!(
        "[server]\nbind_addr = \"127.0.0.1:{port}\"\ndb_path = \"{}\"\n\n[host]\nslug = \"host\"\ndisplay_name = \"Test Host\"\ntimezone = \"Europe/Paris\"\n\n[[event_types]]\nslug = \"30min\"\ntitle = \"30 Minute Meeting\"\nduration_min = 30\nslot_increment_min = 15\nvideo = \"none\"\n\n[availability]\n{}\n",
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

    let mut child = Command::new(env!("CARGO_BIN_EXE_bookie"))
        .arg("serve")
        .arg("--config")
        .arg(&config_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn bookie binary");

    // poll until the listener answers (self-migration runs before bind)
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("server never came up on port {port}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    // minimal HTTP/1.1 over std::net (Connection: close → read_to_end is safe)
    let request = |method: &str, path: &str, body: &str| -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).unwrap();
        String::from_utf8_lossy(&buf).to_string()
    };
    let status_line = |resp: &str| -> u16 {
        resp.lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    };

    // Pick the first weekday strictly after today (host zone) so the day is
    // always inside the 14-day window and fully open regardless of wall time.
    use chrono::Datelike;
    let paris: chrono_tz::Tz = "Europe/Paris".parse().unwrap();
    let today = chrono::Utc::now().with_timezone(&paris).date_naive();
    let mut day = today.succ_opt().unwrap();
    while matches!(day.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun) {
        day = day.succ_opt().unwrap();
    }
    let day_str = day.format("%Y-%m-%d").to_string();

    // slot page for that day offers a slot
    let page = request("GET", &format!("/h/host/30min?day={day_str}"), "");
    assert_eq!(status_line(&page), 200, "slot page 200 via real HTTP");
    let idx = page
        .find(&format!("{day_str}T"))
        .unwrap_or_else(|| panic!("no slot offered for {day_str}; body:\n{page}"));
    let slot = &page[idx..idx + 19]; // YYYY-MM-DDTHH:MM:SS

    // book it (percent-encode the colons like a browser form would)
    let slot_enc = slot.replace(':', "%3A");
    let resp = request(
        "POST",
        "/h/host/30min/book",
        &format!("slot={slot_enc}&name=Boot+Tester&email=boot%40example.com&notes="),
    );
    assert_eq!(status_line(&resp), 303, "booking PRG over real HTTP");
    let location = resp
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k.eq_ignore_ascii_case("location")).then(|| v.trim().to_string())
        })
        .expect("303 Location header");

    // confirmation shows the attendee
    let conf = request("GET", &location, "");
    assert_eq!(status_line(&conf), 200, "confirmation 200");
    assert!(conf.contains("Boot Tester"), "confirmation shows attendee");

    // read-back: the booked slot is gone from the day page
    let page2 = request("GET", &format!("/h/host/30min?day={day_str}"), "");
    assert_eq!(status_line(&page2), 200);
    assert!(
        !page2.contains(slot),
        "booked slot {slot} must disappear after the real-binary booking"
    );

    // (WAL on a live file DB is proven separately by wal_on_live_db.)

    // SIGTERM → graceful drain → exit 0 (wired in 01-01)
    let term = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("send SIGTERM");
    assert!(term.success(), "kill -TERM issued");
    let status = child.wait().expect("wait for bookie");
    assert!(
        status.success(),
        "SIGTERM must exit 0 (graceful shutdown), got {status:?}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// TM-P1-01 arbiter proof: two simultaneous claims on ONE slot through the
/// router (limiter permissive) yield exactly one 303 and one 409, and the
/// partial unique index — not app logic — is the arbiter (count(*) = 1).
#[tokio::test]
async fn concurrent_claim_exactly_one_winner() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let form = "slot=2026-12-07T10%3A00%3A00&name=Racer&email=racer%40example.com&notes=";
    let (a, b) = tokio::join!(
        post_form(&app, "/h/host/30min/book", form),
        post_form(&app, "/h/host/30min/book", form),
    );
    let mut codes = [a.0.as_u16(), b.0.as_u16()];
    codes.sort_unstable();
    assert_eq!(
        codes,
        [303, 409],
        "exactly one winner (303) and one loser (409), got {codes:?}"
    );

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM bookings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1, "ux_bookings_slot admitted exactly one row");
}
