//! Authenticated host event-type CRUD (06-02 Task 1, DASH-01).
//!
//! Every write lands on the existing `event_types` table read by the public
//! availability engine (D-55) — no parallel scheduling model. All routes sit
//! behind the `authenticate` middleware (session cookie) and every write
//! re-checks the per-session CSRF secret in constant time (D-64).

use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::config::valid_slug;
use crate::db::models::{self, EventTypeRow};
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;

use super::auth::{AdminSession, authenticate, constant_time_eq};

#[derive(Template)]
#[template(path = "admin/event_types.html")]
struct EventTypesView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    event_types: Vec<EventTypeRow>,
    error: Option<String>,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

#[derive(Deserialize)]
struct EventTypeForm {
    csrf: String,
    slug: String,
    title: String,
    #[serde(default)]
    description: String,
    duration_min: i64,
    slot_increment_min: i64,
    // Optional form values stay strings so an empty HTML input is distinguishable
    // from a malformed value and can be handled without exposing a parse error.
    #[serde(default)]
    buffer_before_min: Option<String>,
    #[serde(default)]
    buffer_after_min: Option<String>,
    #[serde(default)]
    min_notice_min: Option<String>,
    #[serde(default)]
    booking_window_days: Option<String>,
    #[serde(default)]
    video_mode: Option<String>,
    #[serde(default)]
    jitsi_host: Option<String>,
    #[serde(default)]
    video_url_template: Option<String>,
}

#[derive(Deserialize)]
struct CsrfForm {
    csrf: String,
}

struct EventTypeFields {
    buffer_before_min: i64,
    buffer_after_min: i64,
    min_notice_min: i64,
    booking_window_days: i64,
    video_mode: String,
    jitsi_host: Option<String>,
    video_url_template: Option<String>,
}

/// Internal validation-error code of the create/edit forms. Error kinds
/// are identified by this enum only — never by comparing translated
/// strings, which would be fragile across locales. Each code maps to one
/// per-locale `AdminCopy` field at render time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventTypeError {
    RequiredFields,
    RuleNumbers,
    RuleNegative,
    VideoMode,
    SlugTaken,
}

impl EventTypeError {
    /// Per-locale message for this code, from the session's copy table.
    fn message(self, t: &AdminCopy) -> &'static str {
        match self {
            Self::RequiredFields => t.event_types_error_required,
            Self::RuleNumbers => t.event_types_error_rule_numbers,
            Self::RuleNegative => t.event_types_error_rule_nonnegative,
            Self::VideoMode => t.event_types_error_video_mode,
            Self::SlugTaken => t.event_types_error_slug_taken,
        }
    }
}

fn optional_number(value: Option<&str>) -> Result<Option<i64>, EventTypeError> {
    match value {
        None => Ok(None),
        Some(value) => {
            let value = value.trim();
            if value.is_empty() {
                Ok(None)
            } else {
                value
                    .parse::<i64>()
                    .map(Some)
                    .map_err(|_| EventTypeError::RuleNumbers)
            }
        }
    }
}

fn optional_text(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Parse and validate all fields before a write. On edit, absent (or blank)
/// numeric/video-mode fields retain the stored value; omitted text fields do
/// the same, while an explicitly blank text field clears it.
fn event_type_fields(
    form: &EventTypeForm,
    existing: Option<&EventTypeRow>,
) -> Result<EventTypeFields, EventTypeError> {
    let buffer_before_min = optional_number(form.buffer_before_min.as_deref())?
        .unwrap_or_else(|| existing.map_or(0, |row| row.buffer_before_min));
    let buffer_after_min = optional_number(form.buffer_after_min.as_deref())?
        .unwrap_or_else(|| existing.map_or(0, |row| row.buffer_after_min));
    let min_notice_min = optional_number(form.min_notice_min.as_deref())?
        .unwrap_or_else(|| existing.map_or(0, |row| row.min_notice_min));
    let booking_window_days = optional_number(form.booking_window_days.as_deref())?
        .unwrap_or_else(|| existing.map_or(0, |row| row.booking_window_days));
    if [
        buffer_before_min,
        buffer_after_min,
        min_notice_min,
        booking_window_days,
    ]
    .into_iter()
    .any(|value| value < 0)
    {
        return Err(EventTypeError::RuleNegative);
    }

    let video_mode = match form.video_mode.as_deref() {
        Some(value) if !value.trim().is_empty() => value.trim().to_string(),
        _ => existing
            .map(|row| row.video_mode.clone())
            .unwrap_or_else(|| "none".to_string()),
    };
    // Same vocabulary as src/config.rs event-type validation.
    if !matches!(video_mode.as_str(), "jitsi" | "custom" | "kmeet" | "none") {
        return Err(EventTypeError::VideoMode);
    }

    let text_field = |value: &Option<String>, current: &Option<String>| match value {
        Some(value) => optional_text(value),
        None => current.clone(),
    };
    let jitsi_host = existing.and_then(|row| row.jitsi_host.clone());
    let video_url_template = existing.and_then(|row| row.video_url_template.clone());
    Ok(EventTypeFields {
        buffer_before_min,
        buffer_after_min,
        min_notice_min,
        booking_window_days,
        video_mode,
        jitsi_host: text_field(&form.jitsi_host, &jitsi_host),
        video_url_template: text_field(&form.video_url_template, &video_url_template),
    })
}

/// Event-type routes, all behind the session-cookie `authenticate` layer.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/event_types", get(list).post(create))
        .route("/admin/event_types/{id}/edit", post(edit))
        .route("/admin/event_types/{id}/deactivate", post(deactivate))
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

async fn list(State(state): State<AppState>, session: AdminSession) -> Response {
    render(&state, &session, None, StatusCode::OK).await
}

fn valid_required_fields(form: &EventTypeForm) -> bool {
    valid_slug(form.slug.trim())
        && !form.title.trim().is_empty()
        && form.duration_min > 0
        && form.slot_increment_min > 0
}

async fn invalid_form(state: &AppState, session: &AdminSession, error: EventTypeError) -> Response {
    render(
        state,
        session,
        Some(error.message(session.locale.admin_copy()).to_string()),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await
}

async fn create(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<EventTypeForm>,
) -> Response {
    if !constant_time_eq(
        models::sha256_hex(&form.csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !valid_required_fields(&form) {
        return invalid_form(&state, &session, EventTypeError::RequiredFields).await;
    }
    let fields = match event_type_fields(&form, None) {
        Ok(fields) => fields,
        Err(error) => return invalid_form(&state, &session, error).await,
    };
    let slug = form.slug.trim();
    let existing: Option<(i64,)> = match sqlx::query_as("SELECT id FROM event_types WHERE slug = ?")
        .bind(slug)
        .fetch_optional(state.store.pool())
        .await
    {
        Ok(existing) => existing,
        Err(error) => {
            tracing::error!(error = %error, "event type lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    if existing.is_some() {
        return invalid_form(&state, &session, EventTypeError::SlugTaken).await;
    }
    let inserted = sqlx::query(
        "INSERT INTO event_types (slug, title, description, duration_min, slot_increment_min, \
         buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, video_mode, \
         jitsi_host, video_url_template) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(slug)
    .bind(form.title.trim())
    .bind(form.description.trim())
    .bind(form.duration_min)
    .bind(form.slot_increment_min)
    .bind(fields.buffer_before_min)
    .bind(fields.buffer_after_min)
    .bind(fields.min_notice_min)
    .bind(fields.booking_window_days)
    .bind(fields.video_mode)
    .bind(fields.jitsi_host)
    .bind(fields.video_url_template)
    .execute(state.store.pool())
    .await;
    if let Err(error) = inserted {
        // Never expose SQL errors to the host (D-62).
        tracing::error!(error = %error, "event type creation failed");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Redirect::to("/admin/event_types").into_response()
}

async fn edit(
    State(state): State<AppState>,
    session: AdminSession,
    Path(id): Path<i64>,
    Form(form): Form<EventTypeForm>,
) -> Response {
    if !constant_time_eq(
        models::sha256_hex(&form.csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !valid_required_fields(&form) {
        return invalid_form(&state, &session, EventTypeError::RequiredFields).await;
    }
    let existing = match sqlx::query_as::<_, EventTypeRow>(
        "SELECT id, slug, title, description, duration_min, slot_increment_min, \
         buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template, active FROM event_types WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(state.store.pool())
    .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "event type lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let fields = match event_type_fields(&form, Some(&existing)) {
        Ok(fields) => fields,
        Err(error) => return invalid_form(&state, &session, error).await,
    };
    let slug = form.slug.trim();
    let duplicate: Option<(i64,)> =
        match sqlx::query_as("SELECT id FROM event_types WHERE slug = ? AND id != ?")
            .bind(slug)
            .bind(id)
            .fetch_optional(state.store.pool())
            .await
        {
            Ok(duplicate) => duplicate,
            Err(error) => {
                tracing::error!(error = %error, "event type lookup failed");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        };
    if duplicate.is_some() {
        return invalid_form(&state, &session, EventTypeError::SlugTaken).await;
    }
    let updated = sqlx::query(
        "UPDATE event_types SET slug = ?, title = ?, description = ?, duration_min = ?, \
         slot_increment_min = ?, buffer_before_min = ?, buffer_after_min = ?, \
         min_notice_min = ?, booking_window_days = ?, video_mode = ?, jitsi_host = ?, \
         video_url_template = ? WHERE id = ?",
    )
    .bind(slug)
    .bind(form.title.trim())
    .bind(form.description.trim())
    .bind(form.duration_min)
    .bind(form.slot_increment_min)
    .bind(fields.buffer_before_min)
    .bind(fields.buffer_after_min)
    .bind(fields.min_notice_min)
    .bind(fields.booking_window_days)
    .bind(fields.video_mode)
    .bind(fields.jitsi_host)
    .bind(fields.video_url_template)
    .bind(id)
    .execute(state.store.pool())
    .await;
    match updated {
        Ok(result) if result.rows_affected() == 1 => {
            Redirect::to("/admin/event_types").into_response()
        }
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "event type update failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn deactivate(
    State(state): State<AppState>,
    session: AdminSession,
    Path(id): Path<i64>,
    Form(form): Form<CsrfForm>,
) -> Response {
    if !constant_time_eq(
        models::sha256_hex(&form.csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let updated = sqlx::query("UPDATE event_types SET active = 0 WHERE id = ?")
        .bind(id)
        .execute(state.store.pool())
        .await;
    match updated {
        Ok(result) if result.rows_affected() == 1 => {
            Redirect::to("/admin/event_types").into_response()
        }
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "event type deactivation failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn render(
    state: &AppState,
    session: &AdminSession,
    error: Option<String>,
    status: StatusCode,
) -> Response {
    let event_types = sqlx::query_as::<_, EventTypeRow>(
        "SELECT id, slug, title, description, duration_min, slot_increment_min, \
         buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template, active \
         FROM event_types ORDER BY id",
    )
    .fetch_all(state.store.pool())
    .await
    .unwrap_or_default();
    (
        status,
        HtmlTemplate(EventTypesView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: session.csrf_token.clone(),
            nav_active: "event_types",
            event_types,
            error,
            t: session.locale.admin_copy(),
        }),
    )
        .into_response()
}
