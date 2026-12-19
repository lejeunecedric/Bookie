//! Authenticated host email-template overrides (06-02 Task 2, D-58).
//!
//! Only the five existing outbox kinds and the placeholder vocabulary in
//! `email::render` are accepted. Invalid stored rows are never rendered into
//! the admin page; they produce a fixed warning and the embedded default.

use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::db::models;
use crate::email::render::{RenderKind, validate_override};
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};

use super::auth::{AdminSession, authenticate, constant_time_eq};

#[derive(Template)]
#[template(path = "admin/templates.html")]
struct TemplatesView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    templates: Vec<TemplateRowView>,
    warnings: Vec<String>,
    error: Option<String>,
}

struct TemplateRowView {
    kind: String,
    label: String,
    body: String,
    custom: bool,
    invalid: bool,
}

#[derive(Deserialize)]
struct TemplateForm {
    csrf: String,
    body: String,
}

#[derive(Deserialize)]
struct CsrfForm {
    csrf: String,
    #[serde(default)]
    confirm: String,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/templates", get(list))
        .route("/admin/templates/{kind}/edit", post(edit))
        .route("/admin/templates/{kind}/delete", post(delete))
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

fn kind_label(kind: RenderKind) -> &'static str {
    match kind {
        RenderKind::Confirmation => "Confirmation",
        RenderKind::Reminder24h => "Reminder 24 hours",
        RenderKind::Reminder1h => "Reminder 1 hour",
        RenderKind::Cancellation => "Cancellation",
        RenderKind::Reschedule => "Reschedule",
    }
}

async fn edit(
    State(state): State<AppState>,
    session: AdminSession,
    Path(raw_kind): Path<String>,
    Form(form): Form<TemplateForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(kind) = RenderKind::from_kind_str(&raw_kind) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if form.body.trim().is_empty() || validate_override(&form.body).is_err() {
        return render(
            &state,
            &session.csrf_token,
            Some(
                "This template has invalid placeholders. Check the allowed fields and try again."
                    .into(),
            ),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let saved = sqlx::query(
        "INSERT INTO email_templates (kind, body, updated_at) VALUES (?, ?, datetime('now')) \
         ON CONFLICT(kind) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
    )
    .bind(kind.as_str())
    .bind(&form.body)
    .execute(state.store.pool())
    .await;
    match saved {
        Ok(_) => Redirect::to("/admin/templates").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "email template override save failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn delete(
    State(state): State<AppState>,
    session: AdminSession,
    Path(raw_kind): Path<String>,
    Form(form): Form<CsrfForm>,
) -> Response {
    if !authorized(&session, &form.csrf) || !form.confirm.eq_ignore_ascii_case("yes") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(kind) = RenderKind::from_kind_str(&raw_kind) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let deleted = sqlx::query("DELETE FROM email_templates WHERE kind = ?")
        .bind(kind.as_str())
        .execute(state.store.pool())
        .await;
    match deleted {
        Ok(result) if result.rows_affected() == 1 => {
            Redirect::to("/admin/templates").into_response()
        }
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "email template override deletion failed");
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
    let stored =
        match sqlx::query_as::<_, (String, String)>("SELECT kind, body FROM email_templates")
            .fetch_all(state.store.pool())
            .await
        {
            Ok(rows) => rows,
            Err(error) => {
                tracing::error!(error = %error, "email template override lookup failed");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        };
    let kinds = [
        (RenderKind::Confirmation, "Confirmation"),
        (RenderKind::Reminder24h, "Reminder 24 hours"),
        (RenderKind::Reminder1h, "Reminder 1 hour"),
        (RenderKind::Cancellation, "Cancellation"),
        (RenderKind::Reschedule, "Reschedule"),
    ];
    let mut warnings = Vec::new();
    let templates = kinds
        .into_iter()
        .map(|(kind, label)| {
            let stored_body = stored
                .iter()
                .find(|(stored_kind, _)| stored_kind == kind.as_str())
                .map(|(_, body)| body.clone());
            let (body, custom, invalid) = match stored_body {
                Some(raw) => match validate_override(&raw) {
                    Ok(()) => (raw, true, false),
                    Err(_) => {
                        warnings.push(format!(
                            "{label} template has invalid placeholders. The default template will be used until it's fixed."
                        ));
                        (String::new(), true, true)
                    }
                },
                None => (String::new(), false, false),
            };
            TemplateRowView {
                kind: kind.as_str().to_string(),
                label: kind_label(kind).to_string(),
                body,
                custom,
                invalid,
            }
        })
        .collect();
    (
        status,
        HtmlTemplate(TemplatesView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: csrf_token.to_string(),
            nav_active: "templates",
            templates,
            warnings,
            error,
        }),
    )
        .into_response()
}
