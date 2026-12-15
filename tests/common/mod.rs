//! Shared test harness: memory Store + router builder for
//! `tower::ServiceExt::oneshot` router tests (SaussuNet precedent).
#![allow(dead_code)]

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{DateTime, TimeZone, Utc};
use tower::ServiceExt;

use bookie::calendar::NoopProvider;
use bookie::config::{
    AvailabilitySection, EventTypeDef, FileConfig, HostSection, RuntimeConfig, ServerSection,
    WeeklyHoursRaw, resolve,
};
use bookie::db::{Store, models};
use bookie::http::middleware::RateState;
use bookie::http::{AppState, build_router};

/// Fixed clock: Monday 2026-12-07 08:00 UTC = 09:00 Europe/Paris (CET).
/// Deterministic slot grids for every router test.
pub fn fixed_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 7, 8, 0, 0).unwrap()
}

/// Test config: host Europe/Paris, one 30-min event type, Mon-Fri 09:00-17:00.
pub fn test_file_config() -> FileConfig {
    let weekly = ["monday", "tuesday", "wednesday", "thursday", "friday"]
        .iter()
        .map(|day| WeeklyHoursRaw {
            day: (*day).to_string(),
            start: "09:00".into(),
            end: "17:00".into(),
        })
        .collect();
    FileConfig {
        server: ServerSection {
            // 01-04: the regression spine hammers routes through one router
            // per test; the shared test config is permissive so the limiter
            // (default 30/60s) never trips it. tests/rate_limit.rs lowers
            // these explicitly per test.
            rate_limit_rpm: 100_000,
            ..Default::default()
        },
        host: HostSection {
            slug: "host".into(),
            display_name: "Test Host".into(),
            timezone: "Europe/Paris".into(),
        },
        event_types: vec![EventTypeDef {
            slug: "30min".into(),
            title: "30 Minute Meeting".into(),
            description: "A quick call.".into(),
            duration_min: 30,
            slot_increment_min: 15,
            video: "none".into(),
            ..Default::default()
        }],
        availability: AvailabilitySection {
            weekly,
            date_overrides: Vec::new(),
        },
        ..Default::default()
    }
}

pub fn test_runtime_config() -> RuntimeConfig {
    resolve(test_file_config()).expect("test config resolves")
}

/// Memory store with the test config seeded (same seed fns production uses).
pub async fn memory_store_seeded(cfg: &RuntimeConfig) -> Store {
    let store = Store::connect_memory().await.expect("memory store");
    models::seed_event_types(store.pool(), &cfg.event_types)
        .await
        .expect("seed event types");
    models::seed_availability(store.pool(), &cfg.availability.weekly)
        .await
        .expect("seed availability");
    models::seed_date_overrides(store.pool(), &cfg.availability.date_overrides)
        .await
        .expect("seed overrides");
    store
}

pub fn router_for(store: Store, cfg: RuntimeConfig) -> Router {
    router_with_calendar(Arc::new(store), Arc::new(cfg), Arc::new(NoopProvider))
}

/// 02-03 seam: the same production router with an injected provider — the
/// CaldavProvider acceptance tests drive the real provider through it.
pub fn router_with_calendar(
    store: Arc<Store>,
    cfg: Arc<RuntimeConfig>,
    calendar: Arc<dyn bookie::calendar::CalendarProvider>,
) -> Router {
    let state = AppState {
        store,
        cfg,
        calendar,
        clock: fixed_now,
        rate: Arc::new(RateState::default()),
    };
    build_router(state)
}

pub async fn get(app: &Router, uri: &str) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// GET returning status + response headers + body (for content-type /
/// content-disposition assertions).
pub async fn get_with_headers(
    app: &Router,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, axum::http::HeaderMap, String) {
    let mut builder = Request::builder().uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let resp = builder.body(Body::empty()).unwrap();
    let resp = app.clone().oneshot(resp).await.unwrap();
    let status = resp.status();
    let hdrs = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (status, hdrs, String::from_utf8_lossy(&bytes).to_string())
}

/// GET carrying a Cookie header (visitor-zone cookie tests).
pub async fn get_with_cookie(app: &Router, uri: &str, cookie: &str) -> (StatusCode, String) {
    let (status, _h, body) = get_with_headers(app, uri, &[("cookie", cookie)]).await;
    (status, body)
}

pub async fn post_form(
    app: &Router,
    uri: &str,
    form: &str,
) -> (StatusCode, String, Option<String>) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(form.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let location = resp
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        String::from_utf8_lossy(&bytes).to_string(),
        location,
    )
}

pub fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("bookie-test-{}-{}-{}", tag, std::process::id(), {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            N.fetch_add(1, Ordering::SeqCst)
        }));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
