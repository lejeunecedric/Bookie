//! Authenticated host CalDAV connection management (06-02 Task 2, D-57).
//!
//! The dashboard stores connections in the existing `calendar_connections`
//! table. Credentials are write-only: queries used for rendering deliberately
//! omit `password_bytes`, and no discovery is performed by these routes.

use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::calendar::ssrf::{self, SsrfBlock};
use crate::db::models;
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};

use super::auth::{AdminSession, authenticate, constant_time_eq};

#[derive(Template)]
#[template(path = "admin/calendars.html")]
struct CalendarsView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    connections: Vec<CalendarConnectionView>,
    error: Option<String>,
}

struct CalendarConnectionView {
    id: i64,
    base_url: String,
    username: String,
    enabled: i64,
    allow_private: i64,
}

#[derive(Deserialize)]
struct CalendarForm {
    csrf: String,
    base_url: String,
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    allow_private: Option<String>,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/calendars", get(list).post(create))
        .route("/admin/calendars/{id}/edit", post(edit))
        .route("/admin/calendars/{id}/delete", post(delete))
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

async fn list(State(state): State<AppState>, session: AdminSession) -> Response {
    render(&state, &session.csrf_token, None, StatusCode::OK).await
}

fn authorized(session: &AdminSession, csrf: &str) -> bool {
    constant_time_eq(
        models::sha256_hex(csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    )
}

fn allow_private(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1" | "on" | "true" | "yes"))
}

/// Validate the URL shape at the dashboard boundary, then delegate the
/// default-deny address check to the existing SSRF guard. Unresolvable hosts
/// remain acceptable just as they are at config resolution; request-time
/// discovery still fails closed.
fn calendar_url_host(raw: &str) -> Option<String> {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return None;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    ssrf::url_host(raw.trim()).map(str::to_owned)
}

async fn valid_calendar_url(raw: &str, private: bool) -> bool {
    let Some(host) = calendar_url_host(raw) else {
        return false;
    };
    match tokio::task::spawn_blocking(move || ssrf::resolve_and_check(&host, private)).await {
        Ok(Err(SsrfBlock::Blocked { .. })) | Err(_) => false,
        Ok(Ok(_)) | Ok(Err(SsrfBlock::Unresolvable { .. })) => true,
    }
}

async fn valid_required_fields(form: &CalendarForm) -> bool {
    !form.username.trim().is_empty()
        && !form.password.trim().is_empty()
        && valid_calendar_url(&form.base_url, allow_private(form.allow_private.as_deref())).await
}

async fn invalid_form(state: &AppState, session: &AdminSession, message: &str) -> Response {
    render(
        state,
        &session.csrf_token,
        Some(message.to_string()),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await
}

async fn create(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<CalendarForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !valid_required_fields(&form).await {
        return invalid_form(
            &state,
            &session,
            "Enter a valid CalDAV URL, username, and password. Private hosts require explicit permission.",
        )
        .await;
    }

    let inserted = sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
         VALUES (?, ?, ?, 1, ?)",
    )
    .bind(form.base_url.trim())
    .bind(form.username.trim())
    .bind(form.password.as_bytes())
    .bind(i64::from(allow_private(form.allow_private.as_deref())))
    .execute(state.store.pool())
    .await;
    match inserted {
        Ok(_) => Redirect::to("/admin/calendars").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "calendar connection creation failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[derive(Deserialize)]
struct CsrfForm {
    csrf: String,
    #[serde(default)]
    confirm: String,
}

async fn edit(
    State(state): State<AppState>,
    session: AdminSession,
    Path(id): Path<i64>,
    Form(form): Form<CalendarForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let private = allow_private(form.allow_private.as_deref());
    if form.username.trim().is_empty() || !valid_calendar_url(&form.base_url, private).await {
        return invalid_form(
            &state,
            &session,
            "Enter a valid CalDAV URL, username, and password. Private hosts require explicit permission.",
        )
        .await;
    }
    if form.password.trim().is_empty() {
        let existing = sqlx::query_as::<_, (Option<Vec<u8>>,)>(
            "SELECT password_bytes FROM calendar_connections WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(state.store.pool())
        .await;
        match existing {
            Ok(Some((_,))) => {}
            Ok(None) => {
                return invalid_form(
                    &state,
                    &session,
                    "Enter a valid CalDAV URL, username, and password. Private hosts require explicit permission.",
                )
                .await;
            }
            Err(error) => {
                tracing::error!(error = %error, "calendar connection password lookup failed");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    }

    let updated = if form.password.trim().is_empty() {
        sqlx::query(
            "UPDATE calendar_connections SET base_url = ?, username = ?, allow_private = ? WHERE id = ?",
        )
        .bind(form.base_url.trim())
        .bind(form.username.trim())
        .bind(i64::from(private))
        .bind(id)
        .execute(state.store.pool())
        .await
    } else {
        sqlx::query(
            "UPDATE calendar_connections SET base_url = ?, username = ?, password_bytes = ?, allow_private = ? WHERE id = ?",
        )
        .bind(form.base_url.trim())
        .bind(form.username.trim())
        .bind(form.password.as_bytes())
        .bind(i64::from(private))
        .bind(id)
        .execute(state.store.pool())
        .await
    };
    match updated {
        Ok(result) if result.rows_affected() == 1 => {
            Redirect::to("/admin/calendars").into_response()
        }
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "calendar connection update failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn delete(
    State(state): State<AppState>,
    session: AdminSession,
    Path(id): Path<i64>,
    Form(form): Form<CsrfForm>,
) -> Response {
    if !authorized(&session, &form.csrf) || !form.confirm.eq_ignore_ascii_case("yes") {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Deliberately only the connection and its discovered calendar rows are
    // removed. Bookings have no FK to either and retain their historical URLs.
    let deleted = sqlx::query("DELETE FROM calendar_connections WHERE id = ?")
        .bind(id)
        .execute(state.store.pool())
        .await;
    match deleted {
        Ok(result) if result.rows_affected() == 1 => {
            Redirect::to("/admin/calendars").into_response()
        }
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "calendar connection deletion failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn render(
    state: &AppState,
    csrf_token: &str,
    error: Option<String>,
    status: StatusCode,
) -> Response {
    let rows = sqlx::query_as::<_, (i64, String, String, i64, i64)>(
        "SELECT id, base_url, username, enabled, allow_private \
         FROM calendar_connections ORDER BY id",
    )
    .fetch_all(state.store.pool())
    .await
    .unwrap_or_default();
    let connections = rows
        .into_iter()
        .map(
            |(id, base_url, username, enabled, allow_private)| CalendarConnectionView {
                id,
                base_url,
                username,
                enabled,
                allow_private,
            },
        )
        .collect();
    (
        status,
        HtmlTemplate(CalendarsView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: csrf_token.to_string(),
            nav_active: "calendars",
            connections,
            error,
        }),
    )
        .into_response()
}
