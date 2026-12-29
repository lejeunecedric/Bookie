use askama::Template;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::db::models;
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;

use super::auth::{AdminSession, authenticate, constant_time_eq};
use crate::config::parse_day_name;

#[derive(Template)]
#[template(path = "admin/availability.html")]
struct AvailabilityView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    error: Option<String>,
    rules: Vec<WeeklyRuleView>,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

struct WeeklyRuleView {
    scope: String,
    event_type_id: Option<i64>,
    day: String,
    start: String,
    end: String,
}

#[derive(Deserialize)]
struct WeeklyForm {
    csrf: String,
    scope: String,
    event_type_id: Option<i64>,
    day: String,
    start: String,
    end: String,
}

#[derive(Deserialize)]
struct OverrideForm {
    csrf: String,
    scope: String,
    event_type_id: Option<i64>,
    date: String,
    kind: String,
    start: Option<String>,
    end: Option<String>,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/availability", get(list))
        .route("/admin/availability/weekly", post(save_weekly))
        .route("/admin/availability/overrides", post(save_override))
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

async fn list(State(state): State<AppState>, session: AdminSession) -> Response {
    render(&state, &session, None, StatusCode::OK).await
}

async fn save_weekly(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<WeeklyForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    let Some(day) = parse_day_name(&form.day) else {
        return render(
            &state,
            &session,
            Some(t.availability_error_weekday.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    };
    let (Some(start), Some(end)) = (parse_hhmm(&form.start), parse_hhmm(&form.end)) else {
        return render(
            &state,
            &session,
            Some(t.availability_error_time_range.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    };
    if start >= end {
        return render(
            &state,
            &session,
            Some(t.availability_error_start_before_end.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let Some(event_id) = validated_scope(&state, &form.scope, form.event_type_id).await else {
        return render(
            &state,
            &session,
            Some(t.availability_error_scope.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    };
    let mut tx = match state.store.pool().begin().await {
        Ok(tx) => tx,
        Err(error) => return db_error(error),
    };
    if sqlx::query(
        "DELETE FROM availability_rules \
         WHERE event_type_id IS ? AND day_of_week = ?",
    )
    .bind(event_id)
    .bind(day as i64)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return db_error(sqlx::Error::Protocol("availability update failed".into()));
    }
    if sqlx::query("INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) VALUES (?, ?, ?, ?)")
        .bind(event_id).bind(day as i64).bind(&form.start).bind(&form.end)
        .execute(&mut *tx).await.is_err() {
        return db_error(sqlx::Error::Protocol("availability insert failed".into()));
    }
    if tx.commit().await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Redirect::to("/admin/availability").into_response()
}

async fn save_override(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<OverrideForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    if chrono::NaiveDate::parse_from_str(&form.date, "%Y-%m-%d").is_err()
        || !matches!(form.kind.as_str(), "blocked" | "custom")
    {
        return render(
            &state,
            &session,
            Some(t.availability_error_date_override.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    if form.kind == "custom" {
        let (Some(start), Some(end)) = (
            form.start.as_deref().and_then(parse_hhmm),
            form.end.as_deref().and_then(parse_hhmm),
        ) else {
            return render(
                &state,
                &session,
                Some(t.availability_error_custom_hours.into()),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        };
        if start >= end {
            return render(
                &state,
                &session,
                Some(t.availability_error_start_before_end.into()),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        }
    }
    let Some(event_id) = validated_scope(&state, &form.scope, form.event_type_id).await else {
        return render(
            &state,
            &session,
            Some(t.availability_error_scope.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    };
    let result = sqlx::query("INSERT INTO date_overrides (event_type_id, date, kind, start_hhmm, end_hhmm) VALUES (?, ?, ?, ?, ?)")
        .bind(event_id).bind(&form.date).bind(&form.kind).bind(form.start).bind(form.end)
        .execute(state.store.pool()).await;
    match result {
        Ok(_) => Redirect::to("/admin/availability").into_response(),
        Err(error) => db_error(error),
    }
}

fn authorized(session: &AdminSession, csrf: &str) -> bool {
    constant_time_eq(
        models::sha256_hex(csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    )
}

async fn validated_scope(
    state: &AppState,
    scope: &str,
    event_type_id: Option<i64>,
) -> Option<Option<i64>> {
    match scope {
        "global" => Some(None),
        "event" => {
            let id = event_type_id?;
            let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM event_types WHERE id = ?")
                .bind(id)
                .fetch_optional(state.store.pool())
                .await
                .ok()
                .flatten();
            if exists.is_some() {
                Some(Some(id))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_hhmm(value: &str) -> Option<u32> {
    let (hour, minute) = value.split_once(':')?;
    let hour: u32 = hour.parse().ok()?;
    let minute: u32 = minute.parse().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn db_error(error: sqlx::Error) -> Response {
    tracing::error!(error = %error, "availability mutation failed");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

async fn render(
    state: &AppState,
    session: &AdminSession,
    error: Option<String>,
    status: StatusCode,
) -> Response {
    let rules = sqlx::query_as::<_, models::WeeklyRuleRow>(
        "SELECT id, event_type_id, day_of_week, start_hhmm, end_hhmm \
         FROM availability_rules ORDER BY event_type_id, day_of_week, start_hhmm",
    )
    .fetch_all(state.store.pool())
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|row| WeeklyRuleView {
        scope: if row.event_type_id.is_some() {
            "event"
        } else {
            "global"
        }
        .to_string(),
        event_type_id: row.event_type_id,
        day: weekday_name(row.day_of_week).to_string(),
        start: row.start_hhmm,
        end: row.end_hhmm,
    })
    .collect();
    (
        status,
        HtmlTemplate(AvailabilityView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: session.csrf_token.clone(),
            nav_active: "availability",
            error,
            rules,
            t: session.locale.admin_copy(),
        }),
    )
        .into_response()
}

fn weekday_name(day: i64) -> &'static str {
    match day {
        0 => "monday",
        1 => "tuesday",
        2 => "wednesday",
        3 => "thursday",
        4 => "friday",
        5 => "saturday",
        6 => "sunday",
        _ => "unknown",
    }
}
