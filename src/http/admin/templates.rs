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
use crate::email::render::{RenderKind, default_override_body, validate_override};
use crate::http::AppState;
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;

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
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

struct TemplateRowView {
    kind: String,
    label: String,
    body: String,
    default_body: String,
    custom: bool,
    invalid: bool,
    prefilled: bool,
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
        .route("/admin/templates/{kind}/use-default", get(use_default))
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

async fn list(State(state): State<AppState>, session: AdminSession) -> Response {
    render(&state, &session, None, StatusCode::OK, None).await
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

/// Quick lot 261225-7k2: pre-fill one kind's editor with the embedded
/// default so it can be reviewed and reused. GET only — nothing is
/// persisted; the existing save POST (CSRF-checked) remains the only write
/// path, so a stored customization is never overwritten implicitly.
async fn use_default(
    State(state): State<AppState>,
    session: AdminSession,
    Path(raw_kind): Path<String>,
) -> Response {
    let Some(kind) = RenderKind::from_kind_str(&raw_kind) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    render(&state, &session, None, StatusCode::OK, Some(kind)).await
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
            &session,
            Some(
                "This template has invalid placeholders. Check the allowed fields and try again."
                    .into(),
            ),
            StatusCode::UNPROCESSABLE_ENTITY,
            None,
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
    session: &AdminSession,
    error: Option<String>,
    status: StatusCode,
    prefill: Option<RenderKind>,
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
            // Quick lot 261225-7k2: an explicit use-default request swaps
            // the editor content for the embedded default. The stored row
            // (custom flag, delete zone) is left untouched — nothing is
            // written until the admin submits the save form.
            let prefilled = prefill == Some(kind);
            let body = if prefilled {
                default_override_body(kind).to_string()
            } else {
                body
            };
            TemplateRowView {
                kind: kind.as_str().to_string(),
                label: kind_label(kind).to_string(),
                body,
                default_body: default_override_body(kind).to_string(),
                custom,
                invalid,
                prefilled,
            }
        })
        .collect();
    (
        status,
        HtmlTemplate(TemplatesView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: session.csrf_token.clone(),
            nav_active: "templates",
            templates,
            warnings,
            error,
            t: session.locale.admin_copy(),
        }),
    )
        .into_response()
}
