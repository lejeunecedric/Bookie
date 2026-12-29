use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use rand::Rng;
use serde::Deserialize;

use crate::db::models;
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;

use super::auth::{AdminSession, authenticate, constant_time_eq};

#[derive(Template)]
#[template(path = "admin/availability.html")]
struct AvailabilityView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    error: Option<String>,
    weeks: Vec<WeekScopeView>,
    blocks: Vec<BlockView>,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

/// One pre-checked weekly form per scope (REQ-A1). The admin workspace is
/// no-JS (tests/admin_shell.rs contract), so a single form with a scope
/// selector would show a stale checked state as soon as the scope changes;
/// each scope therefore renders its own form.
struct WeekScopeView {
    heading: String,
    dom_id: String,
    scope: &'static str,
    event_type_id: Option<i64>,
    days: Vec<DayCheckView>,
    start: String,
    end: String,
}

struct DayCheckView {
    index: usize,
    name: &'static str,
    checked: bool,
    hours: Option<String>,
}

struct BlockView {
    block_id: String,
    scope_label: String,
    start: String,
    end: String,
}

#[derive(Deserialize)]
struct WeeklySaveForm {
    csrf: String,
    scope: String,
    event_type_id: Option<i64>,
    // Distinct field names rather than a repeated `days[]` key: axum::Form
    // (serde_urlencoded) does not deserialize Vec from repeated keys and the
    // project does not carry axum-extra — no new dependency for this lot.
    day_0: Option<String>,
    day_1: Option<String>,
    day_2: Option<String>,
    day_3: Option<String>,
    day_4: Option<String>,
    day_5: Option<String>,
    day_6: Option<String>,
    start: Option<String>,
    end: Option<String>,
}

impl WeeklySaveForm {
    fn checked_days(&self) -> Vec<i64> {
        [
            &self.day_0,
            &self.day_1,
            &self.day_2,
            &self.day_3,
            &self.day_4,
            &self.day_5,
            &self.day_6,
        ]
        .iter()
        .enumerate()
        .filter(|(_, field)| field.is_some())
        .map(|(index, _)| index as i64)
        .collect()
    }
}

#[derive(Deserialize)]
struct BlockForm {
    csrf: String,
    scope: String,
    event_type_id: Option<i64>,
    start_date: String,
    end_date: String,
}

#[derive(Deserialize)]
struct BlockDeleteForm {
    csrf: String,
    confirm: Option<String>,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/availability", get(list))
        .route("/admin/availability/weekly/save", post(save_weekly))
        .route("/admin/availability/blocks", post(save_block))
        .route(
            "/admin/availability/blocks/{block_id}/delete",
            post(delete_block),
        )
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

async fn list(State(state): State<AppState>, session: AdminSession) -> Response {
    render(&state, &session, None, StatusCode::OK).await
}

async fn save_weekly(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<WeeklySaveForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    let days = form.checked_days();
    // REQ-A1: the POST replaces the scope's week — checked days are created
    // or updated with the common hours, unchecked days are deleted. Hours
    // are only required when at least one day is checked; an empty
    // selection clears the week.
    let mut hours: Option<(String, String)> = None;
    if !days.is_empty() {
        let (Some(start_min), Some(end_min)) = (
            form.start.as_deref().and_then(parse_hhmm),
            form.end.as_deref().and_then(parse_hhmm),
        ) else {
            return render(
                &state,
                &session,
                Some(t.availability_error_time_range.into()),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        };
        if start_min >= end_min {
            return render(
                &state,
                &session,
                Some(t.availability_error_start_before_end.into()),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        }
        hours = Some((
            form.start.clone().unwrap_or_default(),
            form.end.clone().unwrap_or_default(),
        ));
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
    if sqlx::query("DELETE FROM availability_rules WHERE event_type_id IS ?")
        .bind(event_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return db_error(sqlx::Error::Protocol("availability update failed".into()));
    }
    if let Some((start, end)) = hours {
        for day in days {
            if sqlx::query(
                "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(event_id)
            .bind(day)
            .bind(&start)
            .bind(&end)
            .execute(&mut *tx)
            .await
            .is_err()
            {
                return db_error(sqlx::Error::Protocol("availability insert failed".into()));
            }
        }
    }
    if tx.commit().await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Redirect::to("/admin/availability").into_response()
}

async fn save_block(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<BlockForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    let (Ok(start), Ok(end)) = (
        chrono::NaiveDate::parse_from_str(&form.start_date, "%Y-%m-%d"),
        chrono::NaiveDate::parse_from_str(&form.end_date, "%Y-%m-%d"),
    ) else {
        return render(
            &state,
            &session,
            Some(t.availability_error_date_override.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    };
    if end < start {
        return render(
            &state,
            &session,
            Some(t.availability_error_block_range.into()),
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
    // REQ-A3: one blocked row per covered day, all sharing a fresh block_id
    // so the whole range deletes as one unit and overlapping blocks survive.
    let block_id = new_block_id();
    let mut tx = match state.store.pool().begin().await {
        Ok(tx) => tx,
        Err(error) => return db_error(error),
    };
    let mut day = start;
    while day <= end {
        if sqlx::query(
            "INSERT INTO date_overrides (event_type_id, date, kind, block_id) \
             VALUES (?, ?, 'blocked', ?)",
        )
        .bind(event_id)
        .bind(day.format("%Y-%m-%d").to_string())
        .bind(&block_id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return db_error(sqlx::Error::Protocol("date block insert failed".into()));
        }
        let Some(next) = day.succ_opt() else {
            break;
        };
        day = next;
    }
    if tx.commit().await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Redirect::to("/admin/availability").into_response()
}

async fn delete_block(
    State(state): State<AppState>,
    session: AdminSession,
    Path(block_id): Path<String>,
    Form(form): Form<BlockDeleteForm>,
) -> Response {
    if !authorized(&session, &form.csrf)
        || !form
            .confirm
            .as_deref()
            .is_some_and(|confirm| confirm.eq_ignore_ascii_case("yes"))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let deleted = sqlx::query("DELETE FROM date_overrides WHERE block_id = ?")
        .bind(&block_id)
        .execute(state.store.pool())
        .await;
    match deleted {
        Ok(result) if result.rows_affected() > 0 => {
            Redirect::to("/admin/availability").into_response()
        }
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => db_error(error),
    }
}

/// 128-bit random block identifier (32 lowercase hex chars), same
/// construction as the booking tokens (src/booking/tokens.rs).
fn new_block_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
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
    let pool = state.store.pool();
    let t = session.locale.admin_copy();
    let rules = sqlx::query_as::<_, models::WeeklyRuleRow>(
        "SELECT id, event_type_id, day_of_week, start_hhmm, end_hhmm \
         FROM availability_rules ORDER BY event_type_id, day_of_week, start_hhmm",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let event_types =
        sqlx::query_as::<_, (i64, String)>("SELECT id, title FROM event_types ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap_or_default();

    let mut scopes: Vec<(Option<i64>, String, String)> = vec![(
        None,
        "global".to_string(),
        t.availability_scope_global.to_string(),
    )];
    scopes.extend(
        event_types
            .iter()
            .map(|(id, title)| (Some(*id), format!("event-{id}"), title.clone())),
    );
    let weeks = scopes
        .into_iter()
        .map(|(event_id, dom_id, heading)| {
            let scope_rules: Vec<&models::WeeklyRuleRow> = rules
                .iter()
                .filter(|row| row.event_type_id == event_id)
                .collect();
            let days = (0..7)
                .map(|index| {
                    let rule = scope_rules
                        .iter()
                        .find(|row| row.day_of_week == index as i64);
                    DayCheckView {
                        index: index as usize,
                        name: weekday_name(index as i64),
                        checked: rule.is_some(),
                        hours: rule.map(|row| format!("{}–{}", row.start_hhmm, row.end_hhmm)),
                    }
                })
                .collect();
            let (start, end) = scope_rules
                .first()
                .map(|row| (row.start_hhmm.clone(), row.end_hhmm.clone()))
                .unwrap_or_default();
            WeekScopeView {
                heading,
                dom_id,
                scope: if event_id.is_some() {
                    "event"
                } else {
                    "global"
                },
                event_type_id: event_id,
                days,
                start,
                end,
            }
        })
        .collect();

    let blocks = sqlx::query_as::<_, (String, Option<i64>, String, String, Option<String>)>(
        "SELECT d.block_id, d.event_type_id, MIN(d.date), MAX(d.date), e.title \
         FROM date_overrides d LEFT JOIN event_types e ON e.id = d.event_type_id \
         WHERE d.block_id IS NOT NULL \
         GROUP BY d.block_id ORDER BY MIN(d.date)",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|(block_id, event_type_id, start, end, title)| {
        let scope_label = match (event_type_id, title) {
            (None, _) => t.availability_scope_global.to_string(),
            (Some(_), Some(title)) => title,
            (Some(id), None) => format!("{} #{id}", t.availability_scope_event),
        };
        BlockView {
            block_id,
            scope_label,
            start,
            end,
        }
    })
    .collect();

    (
        status,
        HtmlTemplate(AvailabilityView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: session.csrf_token.clone(),
            nav_active: "availability",
            error,
            weeks,
            blocks,
            t,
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
