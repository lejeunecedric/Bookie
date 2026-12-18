//! 07-01 / DEPLOY-03: GET /healthz — the infrastructure health endpoint.
//!
//! Unauthenticated (probes carry no credentials, D-69) and mounted OUTSIDE
//! the SEC-03 rate limiter (load balancers and k8s must never be
//! rate-limited). Distinguishes three checks in the JSON payload (D-69/D-70):
//!
//! - `process`: always "up" when the endpoint responds.
//! - `db`: "writable" / "unreachable" — probed read-only via
//!   `BEGIN IMMEDIATE` / `ROLLBACK` (acquires and releases a write lock
//!   without mutating any row, D-71).
//! - `calendar`: "reachable" / "degraded" / "unreachable" /
//!   "not_configured" — calls the injected `CalendarProvider::busy_read`
//!   over a narrow window with a 5 s timeout (D-72).
//!
//! Status codes: 200 when DB is writable AND calendar is reachable,
//! degraded, or not_configured; 503 otherwise.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use crate::calendar::CalendarHealth;
use crate::http::AppState;

/// The calendar probe window: now → now+1h. Narrow enough to be cheap,
/// wide enough to exercise a real REPORT round-trip.
const CALENDAR_PROBE_WINDOW: Duration = Duration::hours(1);

/// Maximum time the calendar probe may take before reporting unreachable.
/// Infrastructure probes must return promptly — a hung CalDAV server must
/// not hang the load balancer's health check.
const CALENDAR_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// GET /healthz — report process, DB, and calendar health as JSON.
pub async fn healthz(State(state): State<AppState>) -> Response {
    let now = (state.clock)();

    let db = check_db(&state).await;
    let calendar = check_calendar(&state, now).await;

    let db_ok = db == "writable";
    let calendar_ok = matches!(
        calendar.as_str(),
        "reachable" | "degraded" | "not_configured"
    );
    let all_ok = db_ok && calendar_ok;

    let status_code = if all_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let overall = if !all_ok {
        "failing"
    } else if calendar == "degraded" {
        "degraded"
    } else {
        "ok"
    };

    (
        status_code,
        Json(json!({
            "status": overall,
            "checks": {
                "process": "up",
                "db": db,
                "calendar": calendar,
            }
        })),
    )
        .into_response()
}

/// DB writability probe — read-only (D-71).
///
/// `BEGIN IMMEDIATE` acquires a reserved write lock on the database;
/// `ROLLBACK` releases it. No row is inserted, updated, or deleted — the
/// probe proves the DB accepts write transactions (catching read-only
/// filesystems, permission errors, closed pools) without mutating data.
/// Both statements run on the SAME acquired connection so the lock is
/// held and released atomically from the pool's perspective.
async fn check_db(state: &AppState) -> String {
    let pool = state.store.pool();
    let mut conn = match pool.acquire().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "healthz: db pool acquire failed");
            return "unreachable".to_string();
        }
    };
    match sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await {
        Ok(_) => {
            if let Err(e) = sqlx::query("ROLLBACK").execute(&mut *conn).await {
                tracing::warn!(error = %e, "healthz: db rollback after probe failed");
            }
            "writable".to_string()
        }
        Err(e) => {
            tracing::warn!(error = %e, "healthz: db write probe failed");
            "unreachable".to_string()
        }
    }
}

/// Calendar reachability probe (D-72).
///
/// Calendar-less installs (`cfg.caldav` empty, `NoopProvider`) report
/// `not_configured` — an acceptable state, not a failure. Configured
/// installs call `busy_read` over a narrow window wrapped in a 5 s
/// timeout; the `CalendarHealth` verdict maps directly:
/// `Healthy` → reachable, `Partial` → degraded, `Unreachable`/`Err`/
/// timeout → unreachable.
async fn check_calendar(state: &AppState, now: DateTime<Utc>) -> String {
    if state.cfg.caldav.is_empty() {
        return "not_configured".to_string();
    }
    let from = now;
    let to = now + CALENDAR_PROBE_WINDOW;
    let result =
        tokio::time::timeout(CALENDAR_PROBE_TIMEOUT, state.calendar.busy_read(from, to)).await;
    match result {
        Ok(Ok(read)) => match read.health {
            CalendarHealth::Healthy => "reachable".to_string(),
            CalendarHealth::Partial { .. } => "degraded".to_string(),
            CalendarHealth::Unreachable { .. } => "unreachable".to_string(),
        },
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "healthz: calendar probe failed");
            "unreachable".to_string()
        }
        Err(_) => {
            tracing::warn!("healthz: calendar probe timed out");
            "unreachable".to_string()
        }
    }
}
