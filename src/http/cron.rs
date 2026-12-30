//! 04-06: POST /api/cron/run — the operator-facing drain trigger
//! (D-25 / PD-40). CRON_SECRET is the centerpiece: the configured secret
//! gates the route, the comparison is hand-rolled constant-time (no new
//! dep), and neither the secret nor the presented header value is ever
//! logged or echoed. Inside the rate-limiter wrap like every route
//! (TM-P1-02); the drain itself is the shared single-flight
//! [`DrainGate`](crate::email::drain::DrainGate) pass — concurrent
//! callers get `already_running` instead of stacked passes.

use axum::Json;
use axum::extract::State;
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::email::drain::DRAIN_LIMIT;
use crate::http::AppState;

/// POST /api/cron/run — run one bounded drain pass on demand.
///
/// Response matrix (PD-40):
/// - secret unset/empty → 503 `{"status":"disabled"}` (never a 404
///   ambiguity, never a silent 200 — checked BEFORE auth)
/// - missing/malformed/wrong bearer → bare 401, empty body (no timing
///   oracle, no detail)
/// - correct bearer, pass ran → 200 `{"status":"ok","drained":N}`
/// - correct bearer, pass in flight → 200 `{"status":"already_running"}`
pub async fn cron_run(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if state.cfg.cron.secret.is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "disabled" })),
        )
            .into_response();
    }
    let presented = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(bearer_token);
    let Some(presented) = presented else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !constant_time_eq(
        presented.as_bytes(),
        state.cfg.cron.secret.expose().as_bytes(),
    ) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Correct → ONE bounded pass under the shared gate. Freeze settings and
    // transport together once for this complete pass (Phase 8 D8/D9).
    let snapshot = state.smtp_manager.snapshot();
    match state
        .drain_gate
        .try_drain(
            state.store.pool(),
            &snapshot,
            &*state.calendar_writer,
            &state.cfg,
            (state.clock)(),
            DRAIN_LIMIT,
        )
        .await
    {
        Ok(None) => (StatusCode::OK, Json(json!({ "status": "already_running" }))).into_response(),
        Ok(Some(report)) => {
            tracing::info!(
                processed = report.processed,
                sent = report.sent,
                failed = report.failed,
                dead = report.dead,
                "cron drain pass complete"
            );
            (
                StatusCode::OK,
                Json(json!({ "status": "ok", "drained": report.processed })),
            )
                .into_response()
        }
        Err(e) => {
            // DB trouble during the pass: 500 with no detail; the rows
            // stay where they are and the next tick/call retries.
            tracing::warn!(error = %e, "cron drain pass failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// "Bearer <token>" → token. The scheme is case-insensitive (RFC 7235);
/// anything else (missing header, malformed value, empty token) → None,
/// which the caller maps to the bare 401.
fn bearer_token(value: &str) -> Option<&str> {
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    if token.is_empty() { None } else { Some(token) }
}

/// Hand-rolled constant-time slice compare (PD-40: no new dep, no
/// `subtle`). XOR-accumulate over the overlapping prefix and fold in a
/// length mismatch — no early return on byte inequality, so comparison
/// time never leaks the secret's content.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = if a.len() == b.len() { 0u8 } else { 1 };
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
