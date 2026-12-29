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
    legacy: Vec<LegacyOverrideView>,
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
}

struct DayCheckView {
    index: usize,
    name: &'static str,
    checked: bool,
    /// AVAIL-09 (issue #2): each day carries its OWN hours, pre-filled from
    /// the existing rule, so saving never homogenizes heterogeneous hours.
    start: String,
    end: String,
}

struct BlockView {
    block_id: String,
    scope_label: String,
    start: String,
    end: String,
}

/// A pre-migration-0013 exception (no block_id): still honored by the engine
/// and now visible and deletable in the admin (AVAIL-10, issue #2).
struct LegacyOverrideView {
    id: i64,
    scope_label: String,
    date: String,
    kind: String,
    hours: Option<String>,
}

#[derive(Deserialize)]
struct WeeklySaveForm {
    csrf: String,
    scope: String,
    event_type_id: Option<i64>,
    // Distinct field names rather than repeated keys: axum::Form
    // (serde_urlencoded) does not deserialize Vec from repeated keys and the
    // project does not carry axum-extra — no new dependency for this lot.
    day_0: Option<String>,
    start_0: Option<String>,
    end_0: Option<String>,
    day_1: Option<String>,
    start_1: Option<String>,
    end_1: Option<String>,
    day_2: Option<String>,
    start_2: Option<String>,
    end_2: Option<String>,
    day_3: Option<String>,
    start_3: Option<String>,
    end_3: Option<String>,
    day_4: Option<String>,
    start_4: Option<String>,
    end_4: Option<String>,
    day_5: Option<String>,
    start_5: Option<String>,
    end_5: Option<String>,
    day_6: Option<String>,
    start_6: Option<String>,
    end_6: Option<String>,
}

impl WeeklySaveForm {
    fn day_field(&self, index: usize) -> &Option<String> {
        match index {
            0 => &self.day_0,
            1 => &self.day_1,
            2 => &self.day_2,
            3 => &self.day_3,
            4 => &self.day_4,
            5 => &self.day_5,
            _ => &self.day_6,
        }
    }

    fn start_field(&self, index: usize) -> &Option<String> {
        match index {
            0 => &self.start_0,
            1 => &self.start_1,
            2 => &self.start_2,
            3 => &self.start_3,
            4 => &self.start_4,
            5 => &self.start_5,
            _ => &self.start_6,
        }
    }

    fn end_field(&self, index: usize) -> &Option<String> {
        match index {
            0 => &self.end_0,
            1 => &self.end_1,
            2 => &self.end_2,
            3 => &self.end_3,
            4 => &self.end_4,
            5 => &self.end_5,
            _ => &self.end_6,
        }
    }

    /// Checked days with their own raw hours (AVAIL-09). Unchecked days are
    /// deleted by the save; an empty selection clears the scope's week.
    fn checked_days(&self) -> Vec<(i64, String, String)> {
        (0..7usize)
            .filter(|index| self.day_field(*index).is_some())
            .map(|index| {
                (
                    index as i64,
                    self.start_field(index).clone().unwrap_or_default(),
                    self.end_field(index).clone().unwrap_or_default(),
                )
            })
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
struct DeleteConfirmForm {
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
        .route(
            "/admin/availability/legacy/{id}/delete",
            post(delete_legacy),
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
    // REQ-A1 + AVAIL-09 (issue #2): the POST replaces the scope's week —
    // checked days are created or updated with THEIR OWN hours, unchecked
    // days are deleted. Each pair is validated independently so heterogeneous
    // existing hours are preserved instead of silently homogenized. An empty
    // selection clears the week and skips time validation.
    for (_, start, end) in &days {
        let (Some(start_min), Some(end_min)) = (parse_hhmm(start), parse_hhmm(end)) else {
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
    for (day, start, end) in days {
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
    Form(form): Form<DeleteConfirmForm>,
) -> Response {
    if !confirmed(&session, &form) {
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

/// AVAIL-10 (issue #2): delete a single pre-migration exception (no
/// block_id). The `block_id IS NULL` guard keeps block rows unreachable from
/// this route even if an id is guessed.
async fn delete_legacy(
    State(state): State<AppState>,
    session: AdminSession,
    Path(id): Path<i64>,
    Form(form): Form<DeleteConfirmForm>,
) -> Response {
    if !confirmed(&session, &form) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let deleted = sqlx::query("DELETE FROM date_overrides WHERE id = ? AND block_id IS NULL")
        .bind(id)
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

fn confirmed(session: &AdminSession, form: &DeleteConfirmForm) -> bool {
    authorized(session, &form.csrf)
        && form
            .confirm
            .as_deref()
            .is_some_and(|confirm| confirm.eq_ignore_ascii_case("yes"))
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
    let titles: std::collections::HashMap<i64, String> = event_types.iter().cloned().collect();
    let scope_label = |event_type_id: Option<i64>| -> String {
        match event_type_id {
            None => t.availability_scope_global.to_string(),
            Some(id) => titles
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("{} #{id}", t.availability_scope_event)),
        }
    };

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
                        start: rule.map(|row| row.start_hhmm.clone()).unwrap_or_default(),
                        end: rule.map(|row| row.end_hhmm.clone()).unwrap_or_default(),
                    }
                })
                .collect();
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
            }
        })
        .collect();

    let blocks = sqlx::query_as::<_, (String, Option<i64>, String, String)>(
        "SELECT block_id, event_type_id, MIN(date), MAX(date) \
         FROM date_overrides WHERE block_id IS NOT NULL \
         GROUP BY block_id, event_type_id ORDER BY MIN(date)",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|(block_id, event_type_id, start, end)| BlockView {
        scope_label: scope_label(event_type_id),
        block_id,
        start,
        end,
    })
    .collect();

    // AVAIL-10 (issue #2): pre-migration exceptions (no block_id) stay
    // visible and deletable; the engine keeps honoring them either way.
    let legacy = sqlx::query_as::<_, models::DateOverrideRow>(
        "SELECT id, event_type_id, date, kind, start_hhmm, end_hhmm \
         FROM date_overrides WHERE block_id IS NULL ORDER BY date, id",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .iter()
    .map(|row| LegacyOverrideView {
        id: row.id,
        scope_label: scope_label(row.event_type_id),
        date: row.date.clone(),
        kind: row.kind.clone(),
        hours: match (row.start_hhmm.as_deref(), row.end_hhmm.as_deref()) {
            (Some(start), Some(end)) => Some(format!("{start}–{end}")),
            _ => None,
        },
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
            legacy,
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
