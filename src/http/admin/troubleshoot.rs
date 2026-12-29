//! Read-only availability troubleshooting for the authenticated host.
//!
//! This consumes the same `day_outcome` engine and rule/override/booking
//! reads as the public slot page. It never reimplements scheduling rules
//! and never issues a mutation.

use askama::Template;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use chrono_tz::Tz;
use serde::Deserialize;

use crate::availability::engine::{DayOutcome, OpenSlot, RuleReason, SlotSpec, day_outcome};
use crate::availability::rules::{DateOverride, WeeklyRule};
use crate::availability::tz::{day_boundaries_in_zone, local_to_utc};
use crate::calendar::{CalendarHealth, Interval};
use crate::db::models::{self, DATETIME_FMT, EventTypeRow};
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;

use super::auth::{AdminSession, authenticate};

#[derive(Template)]
#[template(path = "admin/troubleshoot.html")]
struct TroubleshootView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    event_id: String,
    date: String,
    time: String,
    error: Option<String>,
    reason_code: Option<String>,
    explanation: Option<String>,
    diagnostic: Option<String>,
    slots: Vec<SlotView>,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

struct SlotView {
    time: String,
}

#[derive(Debug, Deserialize)]
struct TroubleshootQuery {
    event: Option<String>,
    event_type: Option<String>,
    event_id: Option<String>,
    date: Option<String>,
    time: Option<String>,
}

struct Input {
    event_id: String,
    date: String,
    time: String,
}

struct Diagnosis {
    code: Option<&'static str>,
    explanation: String,
    diagnostic: Option<String>,
    slots: Vec<OpenSlot>,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/troubleshoot", get(troubleshoot))
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

async fn troubleshoot(
    State(state): State<AppState>,
    Query(query): Query<TroubleshootQuery>,
    session: AdminSession,
) -> Response {
    let raw_event = query
        .event
        .as_deref()
        .or(query.event_type.as_deref())
        .or(query.event_id.as_deref());
    if raw_event.is_none() && query.date.is_none() && query.time.is_none() {
        return render_form(&state, &session, StatusCode::OK, None);
    }
    let t = session.locale.admin_copy();
    let event_id = match raw_event.and_then(|raw| raw.parse::<i64>().ok()) {
        Some(id) => id,
        None => {
            return render_error(
                &state,
                &session,
                StatusCode::UNPROCESSABLE_ENTITY,
                t.troubleshoot_error_event,
            );
        }
    };
    let day = match query
        .date
        .as_deref()
        .and_then(|raw| NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok())
    {
        Some(day) => day,
        None => {
            return render_error(
                &state,
                &session,
                StatusCode::UNPROCESSABLE_ENTITY,
                t.troubleshoot_error_date,
            );
        }
    };
    let requested = match query.time.as_deref().filter(|raw| !raw.is_empty()) {
        Some(raw) => match parse_time(raw) {
            Some(time) => Some(time),
            None => {
                return render_error(
                    &state,
                    &session,
                    StatusCode::UNPROCESSABLE_ENTITY,
                    t.troubleshoot_error_time,
                );
            }
        },
        None => None,
    };
    let input = Input {
        event_id: event_id.to_string(),
        date: day.format("%Y-%m-%d").to_string(),
        time: requested
            .map(|time| time.format("%H:%M").to_string())
            .unwrap_or_default(),
    };

    let event = match models::event_type_by_id(state.store.pool(), event_id).await {
        Ok(Some(event)) if event.active == 1 => event,
        Ok(_) => {
            return render_error(
                &state,
                &session,
                StatusCode::NOT_FOUND,
                t.troubleshoot_error_not_found,
            );
        }
        Err(error) => return internal_error(error),
    };

    let host_zone = state.cfg.host.timezone;
    let (win_from, win_to) = day_boundaries_in_zone(day, &host_zone);
    let from = win_from.format(DATETIME_FMT).to_string();
    let to = win_to.format(DATETIME_FMT).to_string();
    let taken = match models::active_bookings_between(state.store.pool(), &from, &to).await {
        Ok(rows) => rows,
        Err(error) => return internal_error(error),
    };
    let mut busy: Vec<Interval> = taken.iter().filter_map(booking_interval).collect();

    // Read only persisted state. In particular, never call the injected
    // provider: a live provider may refresh busy_cache or connection status.
    let persisted = persisted_calendar_busy(&state, win_from, win_to).await;
    let (provider_busy, health) = match persisted {
        Ok(read) => read,
        Err(error) => return internal_error(error),
    };
    if let Some(CalendarHealth::Unreachable { .. }) = health {
        let diagnosis = unreachable_diagnosis(&state, t, health.as_ref(), None).await;
        return render_diagnosis(&state, &session, &input, diagnosis, StatusCode::OK);
    }
    busy.extend(provider_busy);

    let mut rule_rows = match models::weekly_rules_for_event(state.store.pool(), event.id).await {
        Ok(rows) => rows,
        Err(error) => return internal_error(error),
    };
    if rule_rows.is_empty() {
        rule_rows = match models::weekly_rules(state.store.pool()).await {
            Ok(rows) => rows,
            Err(error) => return internal_error(error),
        };
    }
    let rules: Vec<WeeklyRule> = rule_rows.iter().filter_map(|row| row.to_hours()).collect();
    let overrides = match models::date_overrides_for_event(state.store.pool(), event.id).await {
        Ok(overrides) => overrides,
        Err(error) => return internal_error(error),
    };
    let spec = spec_from_event(&event);
    let now = (state.clock)();
    let outcome = day_outcome(&spec, &rules, &overrides, &busy, day, &host_zone, now);
    let diagnosis = diagnose(
        t, outcome, &spec, &rules, &overrides, &busy, day, &host_zone, now, requested,
    );
    render_diagnosis(&state, &session, &input, diagnosis, StatusCode::OK)
}

async fn persisted_calendar_busy(
    state: &AppState,
    win_from: DateTime<Utc>,
    win_to: DateTime<Utc>,
) -> Result<(Vec<Interval>, Option<CalendarHealth>), crate::db::DbError> {
    use crate::calendar::cache;

    let range_start = cache::format_instant(win_from);
    let range_end = cache::format_instant(win_to);
    let calendars = sqlx::query_as::<_, (i64, i64)>(
        "SELECT c.id, c.connection_id FROM calendars c \
         JOIN calendar_connections cc ON cc.id = c.connection_id \
         WHERE cc.enabled = 1 AND c.check_busy = 1 ORDER BY c.id",
    )
    .fetch_all(state.store.pool())
    .await?;
    if calendars.is_empty() {
        let unseeded =
            models::count_enabled_connections_without_calendars(state.store.pool()).await?;
        if unseeded > 0 {
            return Ok((
                Vec::new(),
                Some(CalendarHealth::Unreachable {
                    detail: "discovery_incomplete".to_string(),
                }),
            ));
        }
        return Ok((Vec::new(), None));
    }

    let mut intervals = Vec::new();
    let mut failed = 0usize;
    for (calendar_id, connection_id) in calendars {
        // Do not use cached_busy here: its TTL extension and read-through
        // semantics do not belong in a read-only diagnostic handler. The
        // troubleshooter consumes only an already-fresh persisted row and
        // explicitly treats missing/expired/malformed rows as unavailable.
        let entries: Option<(String, String)> = sqlx::query_as(
            "SELECT fetched_at, intervals_json FROM busy_cache \
             WHERE calendar_id = ?1 AND range_start = ?2 AND range_end = ?3 \
               AND datetime(fetched_at, '+300 seconds') > datetime('now')",
        )
        .bind(calendar_id)
        .bind(&range_start)
        .bind(&range_end)
        .fetch_optional(state.store.pool())
        .await?;
        let Some((fetched_at, json)) = entries else {
            failed += 1;
            continue;
        };
        let Ok(fetched) = NaiveDateTime::parse_from_str(&fetched_at, "%Y-%m-%d %H:%M:%S") else {
            failed += 1;
            continue;
        };
        if fetched < Utc::now().naive_utc() - Duration::seconds(300) {
            failed += 1;
            continue;
        }
        let Ok(pairs) = serde_json::from_str::<Vec<Vec<String>>>(&json) else {
            failed += 1;
            continue;
        };
        let mut parsed = Vec::with_capacity(pairs.len());
        let mut valid = true;
        for pair in pairs {
            if pair.len() != 2 {
                valid = false;
                break;
            }
            let (Ok(start), Ok(end)) = (
                DateTime::parse_from_rfc3339(&pair[0]),
                DateTime::parse_from_rfc3339(&pair[1]),
            ) else {
                valid = false;
                break;
            };
            parsed.push(Interval::new(
                start.with_timezone(&Utc),
                end.with_timezone(&Utc),
            ));
        }
        if !valid {
            failed += 1;
            continue;
        }
        intervals.extend(parsed);
        let (last_error, consecutive_failures): (Option<String>, i64) = sqlx::query_as(
            "SELECT last_error, consecutive_failures FROM calendar_connections WHERE id = ?",
        )
        .bind(connection_id)
        .fetch_one(state.store.pool())
        .await?;
        if consecutive_failures > 0 || last_error.is_some() {
            failed += 1;
        }
    }
    let health = if failed > 0 {
        Some(CalendarHealth::Unreachable {
            detail: "unreachable".to_string(),
        })
    } else {
        None
    };
    Ok((intervals, health))
}

fn spec_from_event(event: &EventTypeRow) -> SlotSpec {
    SlotSpec {
        duration_min: event.duration_min as u32,
        slot_increment_min: event.slot_increment_min as u32,
        buffer_before_min: event.buffer_before_min as u32,
        buffer_after_min: event.buffer_after_min as u32,
        min_notice_min: event.min_notice_min as u32,
        booking_window_days: event.booking_window_days as u32,
    }
}

fn parse_time(raw: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(raw, "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(raw, "%H:%M:%S"))
        .ok()
}

fn parse_instant(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|value| value.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(raw, DATETIME_FMT)
                .ok()
                .map(|value| DateTime::from_naive_utc_and_offset(value, Utc))
        })
}

fn booking_interval(row: &models::BookingRow) -> Option<Interval> {
    Some(Interval::new(
        parse_instant(&row.utc_start)?,
        parse_instant(&row.utc_end)?,
    ))
}

fn rule_diagnosis(t: &'static AdminCopy, reason: RuleReason) -> Diagnosis {
    let (code, explanation) = match reason {
        RuleReason::BlockedDay => ("blocked_day", t.troubleshoot_reason_blocked_day),
        RuleReason::OutsideHours => ("outside_hours", t.troubleshoot_reason_outside_hours),
        RuleReason::BookingWindow => ("booking_window", t.troubleshoot_reason_booking_window),
        RuleReason::MinNotice => ("min_notice", t.troubleshoot_reason_min_notice),
    };
    Diagnosis {
        code: Some(code),
        explanation: explanation.to_string(),
        diagnostic: None,
        slots: Vec::new(),
    }
}

fn fully_booked_diagnosis(t: &'static AdminCopy, candidates: usize) -> Diagnosis {
    Diagnosis {
        code: Some("fully_booked"),
        explanation: format!(
            "{}{}{}",
            t.troubleshoot_fully_booked_prefix, candidates, t.troubleshoot_fully_booked_suffix
        ),
        diagnostic: None,
        slots: Vec::new(),
    }
}

fn available_diagnosis(t: &'static AdminCopy, slots: Vec<OpenSlot>) -> Diagnosis {
    Diagnosis {
        code: None,
        explanation: t.troubleshoot_available.to_string(),
        diagnostic: None,
        slots,
    }
}

fn day_diagnosis(t: &'static AdminCopy, outcome: DayOutcome) -> Diagnosis {
    match outcome {
        DayOutcome::Slots(slots) => available_diagnosis(t, slots),
        DayOutcome::FullyBooked { candidates } => fully_booked_diagnosis(t, candidates),
        DayOutcome::RulesExcluded { reason } => rule_diagnosis(t, reason),
    }
}

fn contains_requested(slots: &[OpenSlot], requested: NaiveTime) -> bool {
    slots
        .iter()
        .any(|slot| slot.local_start.time() == requested)
}

/// Explain a requested time without generating a parallel slot grid. These
/// diagnostic probes call the same engine with selected inputs changed; the
/// resulting DayOutcome, not template copy, chooses the label.
#[allow(clippy::too_many_arguments)]
fn slot_diagnosis(
    t: &'static AdminCopy,
    spec: &SlotSpec,
    rules: &[WeeklyRule],
    overrides: &[DateOverride],
    _busy: &[Interval],
    day: NaiveDate,
    zone: &Tz,
    now: DateTime<Utc>,
    requested: NaiveTime,
) -> Diagnosis {
    let without_busy = day_outcome(spec, rules, overrides, &[], day, zone, now);
    if let DayOutcome::Slots(slots) = without_busy
        && contains_requested(&slots, requested)
    {
        return fully_booked_diagnosis(t, 1);
    }

    let without_notice = SlotSpec {
        min_notice_min: 0,
        booking_window_days: 0,
        ..*spec
    };
    let notice_probe = day_outcome(&without_notice, rules, overrides, &[], day, zone, now);
    if let DayOutcome::Slots(slots) = notice_probe
        && contains_requested(&slots, requested)
    {
        return rule_diagnosis(t, RuleReason::MinNotice);
    }

    // A past candidate is also a min-notice exclusion. Move the injected
    // clock just before that candidate and let the engine make the verdict.
    if let Some(utc) = local_to_utc(day.and_time(requested), zone) {
        let probe_now = if now > utc {
            utc - Duration::minutes(1)
        } else {
            now
        };
        let past_probe = day_outcome(&without_notice, rules, overrides, &[], day, zone, probe_now);
        if let DayOutcome::Slots(slots) = past_probe
            && contains_requested(&slots, requested)
        {
            return rule_diagnosis(t, RuleReason::MinNotice);
        }
    }
    rule_diagnosis(t, RuleReason::OutsideHours)
}

#[allow(clippy::too_many_arguments)]
fn diagnose(
    t: &'static AdminCopy,
    outcome: DayOutcome,
    spec: &SlotSpec,
    rules: &[WeeklyRule],
    overrides: &[DateOverride],
    busy: &[Interval],
    day: NaiveDate,
    zone: &Tz,
    now: DateTime<Utc>,
    requested: Option<NaiveTime>,
) -> Diagnosis {
    if let Some(requested) = requested
        && let DayOutcome::Slots(slots) = &outcome
    {
        if let Some(slot) = slots
            .iter()
            .find(|slot| slot.local_start.time() == requested)
        {
            return available_diagnosis(t, vec![*slot]);
        }
        return slot_diagnosis(t, spec, rules, overrides, busy, day, zone, now, requested);
    }
    day_diagnosis(t, outcome)
}

fn safe_class(raw: &str) -> &'static str {
    const CLASSES: &[&str] = &[
        "auth",
        "not_found",
        "forbidden",
        "timeout",
        "parse",
        "rate_limited",
        "blocked",
        "network",
        "discovery_incomplete",
        "unreachable",
        "database_unavailable",
        "render_error",
        "transport_error",
    ];
    CLASSES
        .iter()
        .copied()
        .find(|class| *class == raw)
        .unwrap_or("provider_error")
}

fn safe_status(raw: &str) -> &'static str {
    const STATUSES: &[&str] = &["pending", "done", "dead"];
    STATUSES
        .iter()
        .copied()
        .find(|status| *status == raw)
        .unwrap_or("unknown")
}

/// Sanitized diagnostics from persisted provider/write-back state. Raw
/// provider details, URLs, and credentials are deliberately not rendered.
/// The per-locale sentence fragments interleave the same sanitized class/
/// status values, IDs and counts as before — no detail is added or
/// removed, only the surrounding copy is translated. Pure punctuation
/// identical in every locale (trailing ".", the " (" … ")." around the
/// failure count) stays literal here.
async fn unreachable_diagnosis(
    state: &AppState,
    t: &'static AdminCopy,
    health: Option<&CalendarHealth>,
    error: Option<&str>,
) -> Diagnosis {
    let mut details = Vec::new();
    match health {
        Some(CalendarHealth::Unreachable { detail }) => {
            details.push(format!(
                "{}{}.",
                t.troubleshoot_provider_health_prefix,
                safe_class(detail)
            ));
        }
        Some(CalendarHealth::Partial { failed }) => {
            details.push(format!(
                "{}{}{}",
                t.troubleshoot_provider_health_prefix,
                failed,
                t.troubleshoot_provider_partial_suffix
            ));
        }
        Some(CalendarHealth::Healthy) | None => {}
    }
    if let Some(error) = error {
        details.push(format!(
            "{}{}.",
            t.troubleshoot_provider_error_prefix,
            safe_class(error)
        ));
    }

    let connections = sqlx::query_as::<_, (i64, Option<String>, i64)>(
        "SELECT id, last_error, consecutive_failures FROM calendar_connections \
         WHERE enabled = 1 AND (last_error IS NOT NULL OR consecutive_failures > 0) \
         ORDER BY id",
    )
    .fetch_all(state.store.pool())
    .await;
    match connections {
        Ok(rows) => {
            for (id, last_error, failures) in rows {
                if let Some(error) = last_error {
                    details.push(format!(
                        "{}{}{}{} ({}{}).",
                        t.troubleshoot_connection_prefix,
                        id,
                        t.troubleshoot_connection_error_infix,
                        safe_class(&error),
                        failures,
                        t.troubleshoot_connection_failures
                    ));
                } else {
                    details.push(format!(
                        "{}{}{}{}{}.",
                        t.troubleshoot_connection_prefix,
                        id,
                        t.troubleshoot_connection_plain_infix,
                        failures,
                        t.troubleshoot_connection_failures
                    ));
                }
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "troubleshooter provider diagnostic read failed");
        }
    }

    let write_back = sqlx::query_as::<_, (i64, String, Option<String>)>(
        "SELECT id, status, last_error FROM email_outbox \
         WHERE kind IN ('calendar_create', 'calendar_update', 'calendar_delete') \
           AND status IN ('pending', 'dead') \
         ORDER BY id DESC LIMIT 5",
    )
    .fetch_all(state.store.pool())
    .await;
    match write_back {
        Ok(rows) => {
            for (id, status, last_error) in rows {
                details.push(format!(
                    "{}{}{}{}.",
                    t.troubleshoot_writeback_prefix,
                    id,
                    t.troubleshoot_writeback_status_infix,
                    safe_status(&status)
                ));
                if let Some(error) = last_error {
                    details.push(format!(
                        "{}{}.",
                        t.troubleshoot_writeback_error_prefix,
                        safe_class(&error)
                    ));
                }
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "troubleshooter write-back diagnostic read failed");
        }
    }
    if details.is_empty() {
        details.push(t.troubleshoot_provider_no_detail.to_string());
    }
    Diagnosis {
        code: Some("calendar_unreachable"),
        explanation: t.troubleshoot_provider_explanation.to_string(),
        diagnostic: Some(format!(
            "{} {}",
            details.join(" "),
            t.troubleshoot_provider_corrective
        )),
        slots: Vec::new(),
    }
}

fn render_error(
    state: &AppState,
    session: &AdminSession,
    status: StatusCode,
    message: &str,
) -> Response {
    render_form(state, session, status, Some(message))
}

fn render_form(
    state: &AppState,
    session: &AdminSession,
    status: StatusCode,
    error: Option<&str>,
) -> Response {
    (
        status,
        HtmlTemplate(TroubleshootView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: session.csrf_token.clone(),
            nav_active: "troubleshoot",
            event_id: String::new(),
            date: String::new(),
            time: String::new(),
            error: error.map(str::to_string),
            reason_code: None,
            explanation: None,
            diagnostic: None,
            slots: Vec::new(),
            t: session.locale.admin_copy(),
        }),
    )
        .into_response()
}

fn render_diagnosis(
    state: &AppState,
    session: &AdminSession,
    input: &Input,
    diagnosis: Diagnosis,
    status: StatusCode,
) -> Response {
    let slots = diagnosis
        .slots
        .iter()
        .map(|slot| SlotView {
            time: slot.local_start.format("%H:%M").to_string(),
        })
        .collect();
    (
        status,
        HtmlTemplate(TroubleshootView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: session.csrf_token.clone(),
            nav_active: "troubleshoot",
            event_id: input.event_id.clone(),
            date: input.date.clone(),
            time: input.time.clone(),
            error: None,
            reason_code: diagnosis.code.map(str::to_string),
            explanation: Some(diagnosis.explanation),
            diagnostic: diagnosis.diagnostic,
            slots,
            t: session.locale.admin_copy(),
        }),
    )
        .into_response()
}

fn internal_error(error: impl std::fmt::Display) -> Response {
    tracing::error!(error = %error, "troubleshooter database read failed");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}
