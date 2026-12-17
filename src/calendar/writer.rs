//! The CalendarWriter write-back seam (05-02; CAL-05, PD-45, PD-47, D-31).
//!
//! A SEPARATE trait from the Phase-2 read seam ([`super::CalendarProvider`]):
//! one HTTP call per method, no DB writes, no booking knowledge — the saga
//! (05-05) owns orchestration and persistence. Conditional-request
//! discipline (TM-P5-04w): etags are captured from response `ETag` headers
//! as raw bytes and replayed in `If-Match` byte-for-byte — zero
//! transformation (no quote-stripping, no `W/` handling) anywhere in this
//! module (grep-provable).
//!
//! Credential discipline (TM-P5-01w, extends TM-P2-11): `password_bytes`
//! is exposed exactly once per request to build the Basic-auth header;
//! failure payloads are sanitized static class strings from the
//! [`super::ProviderError`] variant vocabulary — never server body text,
//! never headers, never URLs with userinfo.

use async_trait::async_trait;

use crate::calendar::ssrf;

/// Per-write credential + target context (PD-45): the caller (05-05's saga)
/// supplies this per write, loaded from `calendar_connections` exactly like
/// the read path. The writer holds no store — trivially wiremock-testable,
/// credential lifetime identical to Phase 2.
///
/// TM-P5-01w: manual [`Debug`](std::fmt::Debug) that REDACTS
/// `password_bytes`.
pub struct CalWriteCtx<'a> {
    pub username: &'a str,
    pub password_bytes: &'a [u8],
    pub base_url: &'a str,
    /// Loopback opt-in for wiremock fixtures / local servers (02-02 note):
    /// forwarded unchanged to the SSRF resolve-then-pin client.
    pub allow_private: bool,
}

impl std::fmt::Debug for CalWriteCtx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CalWriteCtx")
            .field("username", &self.username)
            .field("password_bytes", &"[redacted]")
            .field("base_url", &self.base_url)
            .field("allow_private", &self.allow_private)
            .finish()
    }
}

/// The D-31 outcome vocabulary the saga (05-05) branches on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome {
    /// 2xx. `etag` is the response `ETag` header captured VERBATIM (raw
    /// header bytes — zero transformation on this leg), or `None`
    /// when the server sent no ETag header. Delete resolves
    /// `Written { etag: None }`.
    Written { etag: Option<String> },
    /// 412 on update/delete — the stored pointer is stale; caller re-reads.
    PreconditionFailed,
    /// 404 — the resource is gone (on delete the saga treats this as
    /// idempotent success).
    NotFound,
    /// 405/412 on create — the UID already exists; caller switches to the
    /// update path.
    ConflictOnCreate,
    /// Transport/SSRF/unexpected-status failure. Payload is a SANITIZED
    /// STATIC class string (PD-42 discipline extends to writer errors):
    /// never server body text, never headers, never credentials.
    Failed(String),
}

/// The outcome of one [`CalendarWriter::read_etag`] probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOutcome {
    /// 2xx with an `ETag` header — captured VERBATIM (TM-P5-04w).
    Found { etag: String },
    /// 404 — the resource is gone.
    NotFound,
    /// Sanitized static class string (see [`WriteOutcome::Failed`]).
    Failed(String),
}

/// The write-back seam (PD-45): one HTTP call per method, NEVER retries and
/// NEVER re-reads — outcome mapping is the whole contract. The
/// retry-once-on-412 logic lives in the 05-05 saga, where it can refresh
/// the stored pointer between attempts.
#[async_trait]
pub trait CalendarWriter: Send + Sync {
    /// `PUT {base_url}/{uid}.ics` (PD-47, trailing-slash-aware join — the
    /// resource name IS the UID, D-30) with `If-None-Match: *`.
    /// 412/405 ⇒ [`WriteOutcome::ConflictOnCreate`].
    async fn create(&self, ctx: CalWriteCtx<'_>, uid: &str, ics_body: &str) -> WriteOutcome;

    /// `PUT {href}` with `If-Match: <etag>` — the stored etag string is
    /// sent byte-for-byte (TM-P5-04w). 412 ⇒
    /// [`WriteOutcome::PreconditionFailed`].
    async fn update(
        &self,
        ctx: CalWriteCtx<'_>,
        href: &str,
        etag: &str,
        ics_body: &str,
    ) -> WriteOutcome;

    /// `DELETE {href}`; `If-Match` sent only when `etag` is `Some`
    /// (verbatim). 404 ⇒ [`WriteOutcome::NotFound`] — the saga's
    /// idempotent-success signal.
    async fn delete(&self, ctx: CalWriteCtx<'_>, href: &str, etag: Option<&str>) -> WriteOutcome;

    /// `GET {href}` — ETag probe for the saga's re-read path. Response body
    /// is discarded.
    async fn read_etag(&self, ctx: CalWriteCtx<'_>, href: &str) -> ReadOutcome;
}

/// Sanitized failure-class strings. These extend the
/// [`super::ProviderError`] variant vocabulary (`variant_name()` values) —
/// static text only (PD-42): never server body, never headers, never
/// credentials, never URLs.
const CLASS_AUTH: &str = "auth";
const CLASS_FORBIDDEN: &str = "forbidden";
const CLASS_RATE_LIMITED: &str = "rate_limited";
const CLASS_SERVER_ERROR: &str = "server_error";
const CLASS_UNEXPECTED_STATUS: &str = "unexpected_status";
const CLASS_BLOCKED: &str = "blocked";
const CLASS_NETWORK: &str = "network";
const CLASS_TIMEOUT: &str = "timeout";
const CLASS_UNPARSEABLE_URL: &str = "unparseable_url";
const CLASS_MISSING_ETAG: &str = "missing_etag";
/// NoopWriter's permanent-skip class (D-28 fail-safe substrate).
const CLASS_WRITEBACK_DISABLED: &str = "write-back disabled";

/// PD-47: trailing-slash-aware join of the collection URL with the UID
/// resource name (`{collection}/{uid}.ics`).
fn resource_url(base: &str, name: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// TM-P5-04w: capture the response `ETag` header VERBATIM — raw header
/// bytes as a `String`, zero transformation on this leg.
fn etag_of(resp: &reqwest::Response) -> Option<String> {
    resp.headers()
        .get("ETag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// Map an error status to its sanitized static class string.
fn failure_class(status: reqwest::StatusCode) -> &'static str {
    match status.as_u16() {
        401 => CLASS_AUTH,
        403 => CLASS_FORBIDDEN,
        429 => CLASS_RATE_LIMITED,
        s if (500..=599).contains(&s) => CLASS_SERVER_ERROR,
        _ => CLASS_UNEXPECTED_STATUS,
    }
}

/// Map a transport error WITHOUT embedding the reqwest error string (it can
/// carry the URL — TM-P2-11, same discipline as the read path).
fn transport_class(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        CLASS_TIMEOUT
    } else {
        CLASS_NETWORK
    }
}

/// The real writer: reqwest PUT/DELETE/GET through the 02-02
/// resolve-then-pin SSRF client (same construction and guard function as
/// the read path — not forked). Redirects are never followed
/// (`Policy::none()` inside `pinned_client`): PUT/DELETE/GET are
/// single-hop.
pub struct CaldavWriter;

impl CaldavWriter {
    /// Build + send one authenticated request. `conditional` is the
    /// pre-condition header (`("If-None-Match", "*")` on create,
    /// `("If-Match", <verbatim etag>)` on update/conditional delete);
    /// `ics_body` is forwarded as-is with the text/calendar content type.
    ///
    /// TM-P5-01w: `ctx.password_bytes` is exposed exactly ONCE, here, to
    /// build the Basic-auth header (caldav.rs single-exposure-point
    /// pattern); never logged, never cached, never in error strings.
    ///
    /// The `Err` payload is a sanitized static class string (PD-42).
    async fn send(
        &self,
        ctx: &CalWriteCtx<'_>,
        method: reqwest::Method,
        url: &str,
        conditional: Option<(&'static str, &str)>,
        ics_body: Option<&str>,
    ) -> Result<reqwest::Response, String> {
        let parsed = reqwest::Url::parse(url).map_err(|_| CLASS_UNPARSEABLE_URL.to_string())?;
        // Request-time resolve-then-pin (PD-6, 02-02): same guard function
        // as the read path; an unresolvable/blocked host fails closed.
        let client =
            ssrf::pinned_client(&parsed, ctx.allow_private).map_err(|block| match block {
                ssrf::SsrfBlock::Blocked { .. } => CLASS_BLOCKED.to_string(),
                ssrf::SsrfBlock::Unresolvable { .. } => CLASS_NETWORK.to_string(),
            })?;
        // TM-P5-01w: the single exposure point — password bytes →
        // Basic-auth header, nothing else.
        let password = String::from_utf8_lossy(ctx.password_bytes);
        let mut req = client.request(method, parsed);
        if let Some((name, value)) = conditional {
            req = req.header(name, value);
        }
        if let Some(body) = ics_body {
            req = req
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "text/calendar; charset=utf-8",
                )
                // Owned so the body never borrows the caller's buffer.
                .body(body.to_owned());
        }
        req.basic_auth(ctx.username, Some(password.as_ref()))
            .send()
            .await
            // Never log the error — it can carry the URL (TM-P2-11).
            .map_err(|e| transport_class(&e).to_string())
    }
}

#[async_trait]
impl CalendarWriter for CaldavWriter {
    async fn create(&self, ctx: CalWriteCtx<'_>, uid: &str, ics_body: &str) -> WriteOutcome {
        let url = resource_url(ctx.base_url, &format!("{uid}.ics"));
        let resp = match self
            .send(
                &ctx,
                reqwest::Method::PUT,
                &url,
                Some(("If-None-Match", "*")),
                Some(ics_body),
            )
            .await
        {
            Ok(r) => r,
            Err(class) => return WriteOutcome::Failed(class),
        };
        let status = resp.status();
        if status.is_success() {
            return WriteOutcome::Written {
                etag: etag_of(&resp),
            };
        }
        match status.as_u16() {
            405 | 412 => WriteOutcome::ConflictOnCreate,
            404 => WriteOutcome::NotFound,
            _ => WriteOutcome::Failed(failure_class(status).to_string()),
        }
    }

    async fn update(
        &self,
        ctx: CalWriteCtx<'_>,
        href: &str,
        etag: &str,
        ics_body: &str,
    ) -> WriteOutcome {
        // TM-P5-04w: `etag` is the stored string, sent byte-for-byte —
        // no normalization on this leg either.
        let resp = match self
            .send(
                &ctx,
                reqwest::Method::PUT,
                href,
                Some(("If-Match", etag)),
                Some(ics_body),
            )
            .await
        {
            Ok(r) => r,
            Err(class) => return WriteOutcome::Failed(class),
        };
        let status = resp.status();
        if status.is_success() {
            return WriteOutcome::Written {
                etag: etag_of(&resp),
            };
        }
        match status.as_u16() {
            412 => WriteOutcome::PreconditionFailed,
            404 => WriteOutcome::NotFound,
            _ => WriteOutcome::Failed(failure_class(status).to_string()),
        }
    }

    async fn delete(&self, ctx: CalWriteCtx<'_>, href: &str, etag: Option<&str>) -> WriteOutcome {
        // If-Match goes out only with a stored etag; verbatim either way.
        let resp = match self
            .send(
                &ctx,
                reqwest::Method::DELETE,
                href,
                etag.map(|e| ("If-Match", e)),
                None,
            )
            .await
        {
            Ok(r) => r,
            Err(class) => return WriteOutcome::Failed(class),
        };
        let status = resp.status();
        if status.is_success() {
            return WriteOutcome::Written { etag: None };
        }
        match status.as_u16() {
            412 => WriteOutcome::PreconditionFailed,
            404 => WriteOutcome::NotFound,
            _ => WriteOutcome::Failed(failure_class(status).to_string()),
        }
    }

    async fn read_etag(&self, ctx: CalWriteCtx<'_>, href: &str) -> ReadOutcome {
        let resp = match self
            .send(&ctx, reqwest::Method::GET, href, None, None)
            .await
        {
            Ok(r) => r,
            Err(class) => return ReadOutcome::Failed(class),
        };
        let status = resp.status();
        if status.is_success() {
            return match etag_of(&resp) {
                // TM-P5-04w: verbatim capture, zero transformation.
                Some(etag) => ReadOutcome::Found { etag },
                None => ReadOutcome::Failed(CLASS_MISSING_ETAG.to_string()),
            };
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return ReadOutcome::NotFound;
        }
        ReadOutcome::Failed(failure_class(status).to_string())
    }
}

/// Write-back inert for calendar-less installs (D-28 fail-safe substrate):
/// every method resolves to the permanent-skip class
/// `Failed("write-back disabled")`, so 05-05's saga can never panic on a
/// calendar-less boot. Mirrors [`super::NoopProvider`]'s role on the read
/// side.
pub struct NoopWriter;

#[async_trait]
impl CalendarWriter for NoopWriter {
    async fn create(&self, _ctx: CalWriteCtx<'_>, _uid: &str, _ics_body: &str) -> WriteOutcome {
        WriteOutcome::Failed(CLASS_WRITEBACK_DISABLED.to_string())
    }

    async fn update(
        &self,
        _ctx: CalWriteCtx<'_>,
        _href: &str,
        _etag: &str,
        _ics_body: &str,
    ) -> WriteOutcome {
        WriteOutcome::Failed(CLASS_WRITEBACK_DISABLED.to_string())
    }

    async fn delete(
        &self,
        _ctx: CalWriteCtx<'_>,
        _href: &str,
        _etag: Option<&str>,
    ) -> WriteOutcome {
        WriteOutcome::Failed(CLASS_WRITEBACK_DISABLED.to_string())
    }

    async fn read_etag(&self, _ctx: CalWriteCtx<'_>, _href: &str) -> ReadOutcome {
        ReadOutcome::Failed(CLASS_WRITEBACK_DISABLED.to_string())
    }
}
