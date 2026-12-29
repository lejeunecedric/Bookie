//! Authenticated host CalDAV connection management (06-02 Task 2, D-57).
//!
//! The dashboard stores connections in the existing `calendar_connections`
//! table. Credentials are write-only: queries used for rendering deliberately
//! omit `password_bytes`, and no discovery is performed by these routes.
//! Passwords are encrypted at rest (SEC-04) via `crate::crypto` before every
//! write; without a provisioned key the write is refused (fail closed),
//! never stored plaintext.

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
use crate::i18n::AdminCopy;

use super::auth::{AdminSession, authenticate, constant_time_eq};

#[derive(Template)]
#[template(path = "admin/calendars.html")]
struct CalendarsView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    connections: Vec<CalendarConnectionView>,
    error: Option<String>,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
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
    render(&state, &session, None, StatusCode::OK).await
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

/// Encrypt a CalDAV password for storage at rest (SEC-04 / V2-07). Fail
/// closed: no provisioned key, or an unreadable/malformed key file, refuses
/// the write — the plaintext never reaches the DB/WAL and there is no
/// fallback. The key is loaded per write from `BOOKIE_CALDAV_KEY_FILE` or
/// the systemd credential directory (see `crate::crypto`); neither the error
/// log nor the returned status carries key material or the plaintext.
fn encrypt_password(password: &str) -> Result<Vec<u8>, StatusCode> {
    encrypt_password_with_key(password, crate::crypto::load_caldav_key())
}

/// Injected-key variant of [`encrypt_password`]: the key-load outcome is
/// passed in explicitly so tests can exercise every branch without mutating
/// process-global environment variables. Production behavior and logs are
/// identical to the wrapper.
fn encrypt_password_with_key(
    password: &str,
    key: Result<Option<crate::crypto::CaldavKey>, crate::crypto::KeyLoadError>,
) -> Result<Vec<u8>, StatusCode> {
    match key {
        Ok(Some(key)) => Ok(crate::crypto::encrypt(&key, password.as_bytes())),
        Ok(None) => {
            tracing::error!(
                "caldav password write refused: no encryption key provisioned \
                 (set BOOKIE_CALDAV_KEY_FILE or a systemd bookie-caldav-key credential)"
            );
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
        Err(error) => {
            // KeyLoadError's Display names the path, never key material.
            tracing::error!(error = %error, "caldav password write refused: key load failed");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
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
        session,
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
    let t = session.locale.admin_copy();
    if !valid_required_fields(&form).await {
        return invalid_form(&state, &session, t.calendars_error_invalid_form).await;
    }

    let password_blob = match encrypt_password(&form.password) {
        Ok(blob) => blob,
        Err(status) => return status.into_response(),
    };
    let inserted = sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
         VALUES (?, ?, ?, 1, ?)",
    )
    .bind(form.base_url.trim())
    .bind(form.username.trim())
    .bind(password_blob)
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
    let t = session.locale.admin_copy();
    let private = allow_private(form.allow_private.as_deref());
    if form.username.trim().is_empty() || !valid_calendar_url(&form.base_url, private).await {
        return invalid_form(&state, &session, t.calendars_error_invalid_form).await;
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
                return invalid_form(&state, &session, t.calendars_error_invalid_form).await;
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
        let password_blob = match encrypt_password(&form.password) {
            Ok(blob) => blob,
            Err(status) => return status.into_response(),
        };
        sqlx::query(
            "UPDATE calendar_connections SET base_url = ?, username = ?, password_bytes = ?, allow_private = ? WHERE id = ?",
        )
        .bind(form.base_url.trim())
        .bind(form.username.trim())
        .bind(password_blob)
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
    session: &AdminSession,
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
            csrf_token: session.csrf_token.clone(),
            nav_active: "calendars",
            connections,
            error,
            t: session.locale.admin_copy(),
        }),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{CaldavKey, KeyLoadError};

    #[test]
    fn password_write_refused_when_no_key_provisioned() {
        assert_eq!(
            encrypt_password_with_key("fixture-secret", Ok(None)),
            Err(StatusCode::INTERNAL_SERVER_ERROR),
            "no key provisioned ⇒ fail closed, never a plaintext write"
        );
    }

    #[test]
    fn password_write_refused_when_key_load_fails() {
        // A present-but-malformed key file is a loud KeyLoadError; the
        // write is refused either way. The path named here is a fixture,
        // not a real secret location.
        let error = KeyLoadError::InvalidFormat {
            path: "/run/credentials/bookie-caldav-key".to_string(),
        };
        assert_eq!(
            encrypt_password_with_key("fixture-secret", Err(error)),
            Err(StatusCode::INTERNAL_SERVER_ERROR),
            "unreadable/malformed key file ⇒ fail closed, never a plaintext write"
        );
    }

    #[test]
    fn password_write_produces_decryptable_ciphertext_blob() {
        let key = CaldavKey::from_bytes([0xAB; 32]);
        let blob = encrypt_password_with_key("fixture-secret", Ok(Some(key.clone())))
            .expect("provisioned key ⇒ write allowed");

        assert!(
            crate::crypto::is_encrypted_blob(&blob),
            "stored blob must carry the MAGIC prefix"
        );
        assert!(
            !blob
                .windows(b"fixture-secret".len())
                .any(|w| w == b"fixture-secret"),
            "plaintext must not appear anywhere in the stored blob"
        );
        assert_eq!(
            crate::crypto::decrypt(&key, &blob).unwrap(),
            b"fixture-secret",
            "blob must round-trip under the provisioned key"
        );
    }
}
