//! Email rendering (04-05): the per-kind `OutboundEmail` builder.
//!
//! One field map per send ([`EmailContext`]) feeds BOTH renderings (PD-33):
//! the embedded askama template (compile-time — STACK.md forbids adding a
//! runtime template engine) and a plain-text part built by `format!` over
//! the same fields. PD-35 lets an operator-pointed override dir shadow the
//! HTML body via hand-rolled `{{token}}` substitution; an override problem
//! warns and falls back to the embedded template — it NEVER fails the send.
//!
//! Module rule: never imports the HTTP framework — the library root
//! carries zero HTTP deps (same rule as booking/db). SQL stays out of
//! here too:
//! [`build_context`] takes pre-loaded rows and only calls the data layer's
//! [`tokens::issue_pair`] for the PD-38 fresh token pair (D-20 single
//! emission path — no parallel token mechanism).
//!
//! PII whitelist (TM-P4-14): the context carries ONLY what each kind needs
//! — attendee name/email, event title, host name, the formatted slot, and
//! the link/attachment material. Visitor notes and additional-attendee
//! emails are NEVER placed in the field map, so no template or text
//! builder can leak them. Render logs carry the booking id and kind only.

use askama::Template;
use chrono::NaiveDateTime;
use sqlx::SqlitePool;

use crate::booking::tokens;
use crate::config::RuntimeConfig;
use crate::db::models::{BookingRow, DATETIME_FMT, EventTypeRow};
use crate::email::transport::OutboundEmail;
use crate::ics::build_ics;

/// The five email kinds (D-21 outbox vocabulary). One `RenderKind` per
/// outbox `kind` string; the two reminder kinds share the reminder
/// template and differ only in the countdown framing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderKind {
    Confirmation,
    Reminder24h,
    Reminder1h,
    Cancellation,
    Reschedule,
}

impl RenderKind {
    /// The D-21 outbox `kind` column string for this variant.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirmation => "confirmation",
            Self::Reminder24h => "reminder_24h",
            Self::Reminder1h => "reminder_1h",
            Self::Cancellation => "cancellation",
            Self::Reschedule => "reschedule",
        }
    }

    /// Inverse of [`RenderKind::as_str`]; the single mapping seam for the
    /// 04-06 drain (row kind string → render kind). Unknown strings map to
    /// `None` — the drain treats that as a render-class failure, never a
    /// second vocabulary site.
    pub fn from_kind_str(kind: &str) -> Option<Self> {
        match kind {
            "confirmation" => Some(Self::Confirmation),
            "reminder_24h" => Some(Self::Reminder24h),
            "reminder_1h" => Some(Self::Reminder1h),
            "cancellation" => Some(Self::Cancellation),
            "reschedule" => Some(Self::Reschedule),
            _ => None,
        }
    }

    /// PD-38: kinds that carry fresh reschedule/cancel token links — and
    /// the same three kinds attach the .ics (a stale calendar for a
    /// cancelled/moved booking is worse than none).
    fn is_actionable(self) -> bool {
        matches!(
            self,
            Self::Confirmation | Self::Reminder24h | Self::Reminder1h
        )
    }

    /// The fixed override/embedded template file name (PD-35: only these
    /// four names are ever read — no user-controlled component reaches the
    /// path, so no traversal). Both reminder kinds share reminder.html.
    fn template_file(self) -> &'static str {
        match self {
            Self::Confirmation => "confirmation.html",
            Self::Reminder24h | Self::Reminder1h => "reminder.html",
            Self::Cancellation => "cancellation.html",
            Self::Reschedule => "reschedule.html",
        }
    }
}

/// Sanitized render failure classes. Display strings are static and carry
/// no field-map contents — no attendee email, no notes, no booking id
/// (TM-P4-14); the underlying error chains are dropped, not forwarded.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("email render: token issuance failed")]
    Tokens,
    #[error("email render: template failed")]
    Template,
}

/// The per-send field map — ONE source of truth for both renderings
/// (PD-33) and for PD-35 override token substitution. Whitelist rule
/// (TM-P4-14): notes and additional-attendee emails never enter here.
#[derive(Debug, Clone)]
pub struct EmailContext {
    pub booking_id: i64,
    pub attendee_name: String,
    pub attendee_email: String,
    pub event_title: String,
    pub host_name: String,
    /// Human slot line in the booking's own zone, e.g.
    /// "Mon 7 Dec 2026, 09:00–09:30 (Europe/Paris)".
    pub when: String,
    pub base_url: String,
    pub host_slug: String,
    pub event_slug: String,
    /// PD-38: fresh token URLs — actionable kinds only; notices are
    /// link-free (the booking is cancelled/moved — nothing left to
    /// manage; the visitor's newest email carries the live pair).
    pub reschedule_url: Option<String>,
    pub cancel_url: Option<String>,
    /// Countdown framing for the reminder kinds ("24 hours" / "1 hour").
    pub countdown: Option<String>,
    /// Reschedule kind: previous slot line, when known. The booking row
    /// carries only the post-move (new) times, so 04-05 leaves this None;
    /// the template and text builder degrade gracefully.
    pub old_when: Option<String>,
    /// Reschedule kind: the new (current) slot line.
    pub new_when: Option<String>,
    /// Attachment payload — confirmation + reminders only (build_ics
    /// reuse; the .ics keeps the shipped D-14 content rules, notes and
    /// all, and is deliberately outside the body whitelist).
    pub ics: Option<Vec<u8>>,
    /// Dashboard/SQLite HTML override, loaded once while building the context.
    /// File-based PD-35 overrides remain independent and retain precedence.
    pub sqlite_override: Option<String>,
}

/// Build the field map for one send. Takes pre-loaded rows (the module
/// rule keeps SQL out of the email layer) and issues the PD-38 fresh token
/// pair through the data layer's single emission path for actionable
/// kinds. Token expiry convention matches the shipped call sites: the
/// pair dies with the meeting start.
pub async fn build_context(
    pool: &SqlitePool,
    booking: &BookingRow,
    event: &EventTypeRow,
    cfg: &RuntimeConfig,
    kind: RenderKind,
) -> Result<EmailContext, RenderError> {
    let when = format_when(booking);

    let (reschedule_url, cancel_url) = if kind.is_actionable() {
        let (reschedule_token, cancel_token) =
            tokens::issue_pair(pool, booking.id, &booking.utc_start)
                .await
                .map_err(|_| {
                    tracing::warn!(
                        booking_id = booking.id,
                        kind = kind.as_str(),
                        "email render: token issuance failed"
                    );
                    RenderError::Tokens
                })?;
        let base = cfg.server.base_url.trim_end_matches('/');
        (
            Some(format!(
                "{base}/h/{}/{}/book/{}/reschedule?t={reschedule_token}",
                cfg.host.slug, event.slug, booking.id
            )),
            Some(format!(
                "{base}/h/{}/{}/book/{}/cancel?t={cancel_token}",
                cfg.host.slug, event.slug, booking.id
            )),
        )
    } else {
        (None, None)
    };

    let countdown = match kind {
        RenderKind::Reminder24h => Some("24 hours".to_string()),
        RenderKind::Reminder1h => Some("1 hour".to_string()),
        _ => None,
    };

    // Reschedule: the row already holds the post-move times, so the new
    // slot is `when`; the old slot is not recoverable from the row alone
    // (the 04-02 move updates in place) and stays None until a later plan
    // supplies it. Cancellation: `when` IS the cancelled slot.
    let (old_when, new_when) = match kind {
        RenderKind::Reschedule => (None, Some(when.clone())),
        _ => (None, None),
    };

    let ics = kind
        .is_actionable()
        .then(|| build_ics(booking, &event.title, &cfg.host.display_name).into_bytes());

    tracing::debug!(
        booking_id = booking.id,
        kind = kind.as_str(),
        "email context built"
    );

    let sqlite_override: Option<String> = match sqlx::query_scalar(
        "SELECT body FROM email_templates WHERE kind = ?",
    )
    .bind(kind.as_str())
    .fetch_optional(pool)
    .await
    {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(error = %error, kind = kind.as_str(), "email template override load failed — trying file or embedded template");
            None
        }
    };

    Ok(EmailContext {
        booking_id: booking.id,
        attendee_name: booking.attendee_name.clone(),
        attendee_email: booking.attendee_email.clone(),
        event_title: event.title.clone(),
        host_name: cfg.host.display_name.clone(),
        when,
        base_url: cfg.server.base_url.clone(),
        host_slug: cfg.host.slug.clone(),
        event_slug: event.slug.clone(),
        reschedule_url,
        cancel_url,
        countdown,
        old_when,
        new_when,
        ics,
        sqlite_override,
    })
}

/// Render one send: subject + HTML (embedded askama, PD-35 override may
/// shadow it) + the PD-33 text part + the attachment. The host Cc copy
/// (PD-41) is filled OUTSIDE this seam — in the drain's send path
/// (render_for_send, 04-07) — so this fn leaves it None.
pub fn render_email(
    kind: RenderKind,
    ctx: &EmailContext,
    cfg: &RuntimeConfig,
) -> Result<OutboundEmail, RenderError> {
    let subject = subject_for(kind, ctx);
    let embedded = render_embedded(kind, ctx)?;
    let html = match resolve_html(kind, ctx, cfg) {
        Some(raw) => substitute_tokens(&raw, ctx),
        None => {
            if let Some(raw) = ctx.sqlite_override.as_deref() {
                match validate_override(raw) {
                    Ok(()) => substitute_tokens(raw, ctx),
                    Err(_) => {
                        tracing::warn!(
                            booking_id = ctx.booking_id,
                            kind = kind.as_str(),
                            "email template override invalid — using embedded template"
                        );
                        embedded
                    }
                }
            } else {
                embedded
            }
        }
    };
    let text = text_for(kind, ctx);
    let attachment = ctx
        .ics
        .clone()
        .map(|bytes| ("booking.ics".to_string(), bytes));

    Ok(OutboundEmail {
        to: ctx.attendee_email.clone(),
        cc: None,
        subject,
        html,
        text,
        attachment,
    })
}

/// Subject lines per kind — the test-visible markers ("Your booking",
/// "Reminder", "Cancelled", "Rescheduled") plus the event title.
fn subject_for(kind: RenderKind, ctx: &EmailContext) -> String {
    let date = ctx.when.split(',').next().unwrap_or(&ctx.when);
    match kind {
        RenderKind::Confirmation => {
            format!("Your booking: {} on {date}", ctx.event_title)
        }
        RenderKind::Reminder24h | RenderKind::Reminder1h => {
            let countdown = ctx.countdown.as_deref().unwrap_or("soon");
            format!("Reminder: {} starts in {countdown}", ctx.event_title)
        }
        RenderKind::Cancellation => format!("Cancelled: {}", ctx.event_title),
        RenderKind::Reschedule => format!("Rescheduled: {}", ctx.event_title),
    }
}

/// PD-33: the plain-text alternative — always present, built over the
/// SAME field map as the HTML (one data source, two renderings; no
/// second template set). Notices stay link-free (PD-38).
fn text_for(kind: RenderKind, ctx: &EmailContext) -> String {
    let links = |ctx: &EmailContext| match (&ctx.reschedule_url, &ctx.cancel_url) {
        (Some(reschedule), Some(cancel)) => {
            format!("\nReschedule: {reschedule}\nCancel:     {cancel}\n")
        }
        _ => String::new(),
    };
    match kind {
        RenderKind::Confirmation => format!(
            "Hi {},\n\nYour booking is confirmed.\n\nEvent:  {}\nWhen:   {}\nHost:   {}\n\nA calendar invite (.ics) is attached to this email.{}",
            ctx.attendee_name,
            ctx.event_title,
            ctx.when,
            ctx.host_name,
            links(ctx),
        ),
        RenderKind::Reminder24h | RenderKind::Reminder1h => {
            let countdown = ctx.countdown.as_deref().unwrap_or("soon");
            format!(
                "Hi {},\n\nReminder: your {} starts in {countdown}.\n\nWhen: {}\nHost: {}\n\nA calendar invite (.ics) is attached to this email.{}",
                ctx.attendee_name,
                ctx.event_title,
                ctx.when,
                ctx.host_name,
                links(ctx),
            )
        }
        RenderKind::Cancellation => format!(
            "Hi {},\n\nYour booking for {} has been cancelled.\n\nIt was scheduled for: {}\nHost: {}\n\nNo further action is needed.",
            ctx.attendee_name, ctx.event_title, ctx.when, ctx.host_name,
        ),
        RenderKind::Reschedule => {
            let old = ctx
                .old_when
                .as_deref()
                .map(|old| format!("Old time: {old}\n"))
                .unwrap_or_default();
            let new = ctx.new_when.as_deref().unwrap_or(&ctx.when);
            format!(
                "Hi {},\n\nYour booking for {} has been rescheduled.\n\n{old}New time: {new}\nHost: {}\n\nIf the new time does not work for you, you can book a fresh slot on the host's booking page.",
                ctx.attendee_name, ctx.event_title, ctx.host_name,
            )
        }
    }
}

/// Slot line in the booking's own zone (the zone the visitor booked in —
/// the email has no browser context, so no visitor-tz conversion). Mirrors
/// the shipped confirmation-page format; degrades to the raw stored value
/// if the row's times ever fail to parse.
fn format_when(booking: &BookingRow) -> String {
    let parse = |value: &str| NaiveDateTime::parse_from_str(value, DATETIME_FMT);
    match (parse(&booking.local_start), parse(&booking.local_end)) {
        (Ok(start), Ok(end)) => format!(
            "{}, {}–{} ({})",
            start.format("%a %-d %b %Y"),
            start.format("%H:%M"),
            end.format("%H:%M"),
            booking.zone_id
        ),
        _ => format!("{} ({})", booking.local_start, booking.zone_id),
    }
}

// ── Embedded askama renderings (compile-time templates) ─────────────────
// Single-column, table-based, inline-styled, system font stack, NO
// external assets (TM-P4-14: clients block them and they are a tracking
// vector). Each struct reads ONLY its slice of the field map.

#[derive(Template)]
#[template(path = "email/confirmation.html")]
struct ConfirmationEmail {
    attendee_name: String,
    event_title: String,
    when: String,
    host_name: String,
    reschedule_url: Option<String>,
    cancel_url: Option<String>,
}

#[derive(Template)]
#[template(path = "email/reminder.html")]
struct ReminderEmail {
    attendee_name: String,
    event_title: String,
    countdown: Option<String>,
    when: String,
    host_name: String,
    reschedule_url: Option<String>,
    cancel_url: Option<String>,
}

#[derive(Template)]
#[template(path = "email/cancellation.html")]
struct CancellationEmail {
    attendee_name: String,
    event_title: String,
    when: String,
    host_name: String,
}

#[derive(Template)]
#[template(path = "email/reschedule.html")]
struct RescheduleEmail {
    attendee_name: String,
    event_title: String,
    old_when: Option<String>,
    new_when: String,
    host_name: String,
}

fn render_embedded(kind: RenderKind, ctx: &EmailContext) -> Result<String, RenderError> {
    let rendered = match kind {
        RenderKind::Confirmation => ConfirmationEmail {
            attendee_name: ctx.attendee_name.clone(),
            event_title: ctx.event_title.clone(),
            when: ctx.when.clone(),
            host_name: ctx.host_name.clone(),
            reschedule_url: ctx.reschedule_url.clone(),
            cancel_url: ctx.cancel_url.clone(),
        }
        .render(),
        RenderKind::Reminder24h | RenderKind::Reminder1h => ReminderEmail {
            attendee_name: ctx.attendee_name.clone(),
            event_title: ctx.event_title.clone(),
            countdown: ctx.countdown.clone(),
            when: ctx.when.clone(),
            host_name: ctx.host_name.clone(),
            reschedule_url: ctx.reschedule_url.clone(),
            cancel_url: ctx.cancel_url.clone(),
        }
        .render(),
        RenderKind::Cancellation => CancellationEmail {
            attendee_name: ctx.attendee_name.clone(),
            event_title: ctx.event_title.clone(),
            when: ctx.when.clone(),
            host_name: ctx.host_name.clone(),
        }
        .render(),
        RenderKind::Reschedule => RescheduleEmail {
            attendee_name: ctx.attendee_name.clone(),
            event_title: ctx.event_title.clone(),
            old_when: ctx.old_when.clone(),
            new_when: ctx.new_when.clone().unwrap_or_else(|| ctx.when.clone()),
            host_name: ctx.host_name.clone(),
        }
        .render(),
    };
    rendered.map_err(|_| {
        tracing::warn!(
            booking_id = ctx.booking_id,
            kind = kind.as_str(),
            "email render: embedded template failed"
        );
        RenderError::Template
    })
}

// ── PD-35: template-override dir resolution ─────────────────────────────
//
// `template_dir` is operator-configured (config file / env — the same
// trust level as the binary itself; TM-P4-15 records the boundary): only
// the four fixed kind filenames are ever read, override HTML is NOT
// sanitized beyond that boundary, and tokens substitute into a fixed
// field map — string replacement only, no code execution. Missing dir,
// missing file, or an unreadable file all warn (dir path + kind only —
// no contents logged) and fall back to a valid SQLite override, then the
// embedded template: the send NEVER fails because of an override problem.

fn resolve_html(kind: RenderKind, ctx: &EmailContext, cfg: &RuntimeConfig) -> Option<String> {
    let dir = cfg.email.template_dir.as_deref()?;
    let path = dir.join(kind.template_file());
    match std::fs::read_to_string(&path) {
        Ok(raw) => Some(raw),
        Err(_) => {
            tracing::warn!(
                booking_id = ctx.booking_id,
                kind = kind.as_str(),
                dir = %dir.display(),
                "email template override missing or unreadable — trying SQLite override"
            );
            None
        }
    }
}

/// Validate the dashboard override vocabulary before it is persisted.
/// Only fields present in `EmailContext` are accepted; notes and attendee
/// collections are deliberately absent. The small scanner also rejects
/// unmatched/malformed moustaches instead of silently rendering them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid email template placeholder")]
pub struct InvalidTemplate;

pub fn validate_override(raw: &str) -> Result<(), InvalidTemplate> {
    const ALLOWED: &[&str] = &[
        "attendee_name",
        "attendee_email",
        "event_title",
        "host_name",
        "when",
        "base_url",
        "host_slug",
        "event_slug",
        "booking_id",
        "countdown",
        "reschedule_url",
        "cancel_url",
        "old_when",
        "new_when",
    ];
    let mut rest = raw;
    while let Some(start) = rest.find("{{") {
        let before = &rest[..start];
        if before.contains("}}") || before.contains("{%") || before.contains("%}") {
            return Err(InvalidTemplate);
        }
        let Some(end) = rest[start + 2..].find("}}") else {
            return Err(InvalidTemplate);
        };
        let token = &rest[start + 2..start + 2 + end];
        let token = token.trim();
        if token.is_empty() || !ALLOWED.contains(&token) || token.contains("{{") {
            return Err(InvalidTemplate);
        }
        rest = &rest[start + 2 + end + 2..];
    }
    if rest.contains("}}") || rest.contains("{%") || rest.contains("%}") {
        return Err(InvalidTemplate);
    }
    Ok(())
}

/// Quick lot 261225-7k2: the embedded default for each kind, expressed in
/// the dashboard override vocabulary (`{{token}}` only — no askama blocks),
/// so the admin page can show it and an operator can save it verbatim as an
/// override. These mirror `templates/email/*.html`; marker parity and
/// `validate_override` acceptance are guarded by
/// `tests/admin_templates_defaults.rs`. Known faithful simplifications
/// (the override vocabulary has no conditionals): the actionable kinds
/// always carry reschedule/cancel URLs when a context exists (token
/// issuance failure aborts the send), and reminder kinds always carry a
/// countdown, so those askama `{% if %}` blocks are unconditional here.
/// The reschedule `old_when` row is omitted because `build_context` always
/// leaves it None today — an unconditional row would render empty.
/// Render priority is UNCHANGED: file override > SQLite override >
/// embedded askama template; this function only feeds the admin page.
pub fn default_override_body(kind: RenderKind) -> &'static str {
    match kind {
        RenderKind::Confirmation => include_str!("defaults/confirmation.html"),
        RenderKind::Reminder24h | RenderKind::Reminder1h => include_str!("defaults/reminder.html"),
        RenderKind::Cancellation => include_str!("defaults/cancellation.html"),
        RenderKind::Reschedule => include_str!("defaults/reschedule.html"),
    }
}

/// The PD-35 token set, hand-rolled: every `{{token}}` below is replaced
/// with the HTML-escaped value of the same-named `EmailContext` field.
/// Option fields that are None substitute to the empty string; unknown
/// tokens are left untouched (the operator sees their own typo).
fn substitute_tokens(raw: &str, ctx: &EmailContext) -> String {
    let booking_id = ctx.booking_id.to_string();
    let token_value = |name: &str| -> Option<String> {
        match name {
            "attendee_name" => Some(ctx.attendee_name.clone()),
            "attendee_email" => Some(ctx.attendee_email.clone()),
            "event_title" => Some(ctx.event_title.clone()),
            "host_name" => Some(ctx.host_name.clone()),
            "when" => Some(ctx.when.clone()),
            "base_url" => Some(ctx.base_url.clone()),
            "host_slug" => Some(ctx.host_slug.clone()),
            "event_slug" => Some(ctx.event_slug.clone()),
            "booking_id" => Some(booking_id.clone()),
            "countdown" => ctx.countdown.clone(),
            "reschedule_url" => ctx.reschedule_url.clone(),
            "cancel_url" => ctx.cancel_url.clone(),
            "old_when" => ctx.old_when.clone(),
            "new_when" => ctx.new_when.clone(),
            _ => None,
        }
    };

    // Single pass: substituted values are never rescanned, so a value
    // containing token syntax cannot chain into a second substitution.
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        match rest[start..].find("}}") {
            Some(end) => {
                let token = rest[start + 2..start + end].trim();
                match token_value(token) {
                    Some(value) => out.push_str(&escape_html(&value)),
                    None => out.push_str(&rest[start..start + end + 2]),
                }
                rest = &rest[start + end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Minimal HTML escaper for override-substituted values — parity with
/// askama's autoescape on the embedded path. Ampersand first.
fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
