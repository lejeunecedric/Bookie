use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Form, Router};
use serde::Deserialize;
use sqlx::FromRow;

use crate::db::models;
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;

use super::auth::{AdminSession, authenticate, constant_time_eq};

#[derive(Template)]
#[template(path = "admin/booking_cancel_confirm.html")]
struct CancelConfirmationView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    booking_id: i64,
    attendee_name: String,
    local_start: String,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

#[derive(Deserialize)]
struct CancelForm {
    csrf: String,
}

#[derive(Template)]
#[template(path = "admin/bookings.html")]
struct BookingsView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    bookings: Vec<BookingView>,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

struct BookingView {
    id: i64,
    attendee_name: String,
    local_start: String,
    status: String,
    sync: SyncView,
}

struct SyncView {
    state: &'static str,
    message: &'static str,
}

#[derive(FromRow)]
struct BookingSyncRow {
    id: i64,
    attendee_name: String,
    local_start: String,
    status: String,
    calendar_href: Option<String>,
    sync_status: Option<String>,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/bookings", get(list))
        .route(
            "/admin/bookings/{id}/cancel",
            get(confirm_cancel).post(cancel),
        )
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

async fn list(State(state): State<AppState>, session: AdminSession) -> Response {
    let rows = match sqlx::query_as::<_, BookingSyncRow>(
        "SELECT b.id, b.attendee_name, b.local_start, b.status, b.calendar_href, \
         o.status AS sync_status \
         FROM bookings b \
         LEFT JOIN email_outbox o ON o.id = ( \
             SELECT latest.id FROM email_outbox latest \
             WHERE latest.booking_id = b.id \
               AND latest.kind IN ('calendar_create', 'calendar_update', 'calendar_delete') \
             ORDER BY latest.id DESC LIMIT 1 \
         ) \
         ORDER BY b.local_start DESC, b.id DESC",
    )
    .fetch_all(state.store.pool())
    .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::error!(error = %error, "admin booking list query failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    let t = session.locale.admin_copy();
    let bookings = rows
        .into_iter()
        .map(|row| {
            let sync = sync_diagnostic(&row, t);
            BookingView {
                id: row.id,
                attendee_name: row.attendee_name,
                local_start: row.local_start,
                status: row.status,
                sync,
            }
        })
        .collect();

    HtmlTemplate(BookingsView {
        accent_css: accent_css(&state.cfg.server.accent_color),
        csrf_token: session.csrf_token,
        nav_active: "bookings",
        bookings,
        t,
    })
    .into_response()
}

async fn confirm_cancel(
    State(state): State<AppState>,
    session: AdminSession,
    Path(booking_id): Path<i64>,
) -> Response {
    let row = match sqlx::query_as::<_, (String, String)>(
        "SELECT attendee_name, local_start FROM bookings WHERE id = ?",
    )
    .bind(booking_id)
    .fetch_optional(state.store.pool())
    .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "admin booking confirmation lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    HtmlTemplate(CancelConfirmationView {
        accent_css: accent_css(&state.cfg.server.accent_color),
        csrf_token: session.csrf_token,
        nav_active: "bookings",
        booking_id,
        attendee_name: row.0,
        local_start: row.1,
        t: session.locale.admin_copy(),
    })
    .into_response()
}

async fn cancel(
    State(state): State<AppState>,
    session: AdminSession,
    Path(booking_id): Path<i64>,
    form: Result<Form<CancelForm>, axum::extract::rejection::FormRejection>,
) -> Response {
    let Ok(Form(form)) = form else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !constant_time_eq(
        models::sha256_hex(&form.csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }

    // The public tokenized cancellation uses the same shared service
    // primitive inside its own BEGIN IMMEDIATE; this admin wrapper owns the
    // pool acquisition, transaction, and single commit.
    let now = (state.clock)();
    let result = crate::booking::service::cancel(
        state.store.pool(),
        booking_id,
        now,
        state.cfg.email.cancellation.enabled,
    )
    .await;
    if let Err(error) = result {
        tracing::error!(error = %error, "admin booking cancellation failed");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Redirect::to("/admin/bookings").into_response()
}

fn sync_diagnostic(row: &BookingSyncRow, t: &AdminCopy) -> SyncView {
    match row.sync_status.as_deref() {
        Some("pending") | Some("sending") => SyncView {
            state: "pending",
            message: t.bookings_sync_pending,
        },
        Some("dead") => SyncView {
            state: "failed",
            message: t.bookings_sync_failed,
        },
        Some("done") if row.calendar_href.is_some() => SyncView {
            state: "written",
            message: t.bookings_sync_written,
        },
        Some(_) => SyncView {
            state: "done",
            message: t.bookings_sync_complete,
        },
        None if row.status == "confirmed" => SyncView {
            state: "unwritten",
            message: t.bookings_sync_unwritten,
        },
        None => SyncView {
            state: "none",
            message: t.bookings_sync_none,
        },
    }
}
