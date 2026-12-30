//! 05-05: the calendar write-back saga (CAL-04/05/06, D-29/D-31/D-33).
//!
//! One outbox, one vocabulary (D-29): calendar kinds (`calendar_create` /
//! `calendar_update` / `calendar_delete`, free-TEXT column — no rebuild)
//! are claimed by the email drain exactly like email rows (claim commits
//! BEFORE any HTTP call, D-22) and executed here. The drain maps
//! [`SagaOutcome`] onto the SAME mark_done/mark_retry/mark_dead +
//! PD-31 backoff + sanitize_class last_error chokepoint as email — one
//! failure vocabulary for the whole outbox.
//!
//! Conditional-write discipline (D-31, inherited from the 05-02 writer
//! seam): create uses INM:* (a duplicate UID collides →
//! [`WriteOutcome::ConflictOnCreate`] → the update path, never a second
//! event); update/delete send the STORED etag verbatim in If-Match; a 412
//! triggers ONE re-read + ONE in-pass retry (budget = one, D-31) with the
//! fresh etag persisted immediately; a 404 on delete is idempotent
//! SUCCESS; a 404 on update re-creates.
//!
//! Pointer persistence (D-31/D-27): the stored etag is updated on EVERY
//! successful write AND on every 412 re-read that yields a fresh etag; a
//! successful create stores the new href+etag; a successful delete CLEARS
//! the pointer so a later reschedule/cancel of a stale row re-reads
//! instead of writing a dead href.
//!
//! TM-P5-06d (D-33): this module NEVER writes bookings.status — the only
//! bookings writes are the pointer columns (set/clear_calendar_pointer).
//! A failed calendar write leaves the booking confirmed and resolves the
//! row through the outbox like any email failure.
//!
//! TM-P5-01d / PD-42: `password_bytes` is bound to a LOCAL and passed once
//! into [`CalWriteCtx`] (whose Debug redacts it); every class string here
//! is static sanitized text — no server bodies, no PII, no credentials.
//! Log lines carry row id + booking id + kind + attempt only.

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

use crate::calendar::writer::{CalWriteCtx, CalendarWriter, ReadOutcome, WriteOutcome};
use crate::config::RuntimeConfig;
use crate::db::models::{self, BookingRow};
use crate::db::outbox::OutboxRow;
use crate::ics::build_writeback_vevent;

/// The saga's resolution vocabulary — the drain maps it onto the shared
/// outbox primitives: `Done` → mark_done, `Retry(class)` → the PD-31
/// backoff path (mark_retry, dead at MAX_ATTEMPTS), `Dead(class)` →
/// immediate mark_dead (terminal, no retry value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SagaOutcome {
    Done,
    Retry(String),
    Dead(String),
}

/// Static sanitized classes (PD-42: never server bodies, never PII).
const CLASS_DISABLED: &str = "calendar write-back disabled";
const CLASS_STORE: &str = "calendar store error";
const CLASS_NO_CONNECTION: &str = "calendar connection unavailable";
const CLASS_EVENT_LOAD: &str = "calendar event load failed";
const CLASS_BOOKING_GONE: &str = "booking gone";
const CLASS_BOOKING_CANCELLED: &str = "booking cancelled";
const CLASS_UNKNOWN_KIND: &str = "unknown calendar kind";
const CLASS_COLLECTION_GONE: &str = "calendar collection not found";
const CLASS_REREAD_FAILED: &str = "calendar re-read failed";
const CLASS_UPDATE_FAILED: &str = "calendar update failed";
const CLASS_DELETE_FAILED: &str = "calendar delete failed";

/// PD-47: trailing-slash-aware join of the collection URL with the UID
/// resource name — the same join the writer's create uses, so the stored
/// href IS the resource URL the writer PUT to.
fn resource_url(base: &str, name: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// Execute one claimed calendar outbox row. The caller (drain) has
/// ALREADY claimed the row (status 'sending', attempts bumped) — this
/// function never touches the outbox table; it returns the resolution
/// the drain applies through the shared failure path.
///
/// `now` is injected like the drain's (tests drive a controlled instant);
/// it is logged, never stored here.
pub async fn execute_calendar_row(
    pool: &SqlitePool,
    writer: &dyn CalendarWriter,
    cfg: &RuntimeConfig,
    row: &OutboxRow,
    now: DateTime<Utc>,
    organizer: &str,
) -> SagaOutcome {
    // (1) The write-back target: exactly one calendar carries
    // write_back = 1 (05-03 selection). Empty ⇒ disabled, honestly.
    let targets = match models::write_back_calendars(pool).await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(row_id = row.id, error = %e, "write-back calendar load failed");
            return SagaOutcome::Retry(CLASS_STORE.to_string());
        }
    };
    let Some((calendar_id, calendar_url, _display_name)) = targets.into_iter().next() else {
        return SagaOutcome::Retry(CLASS_DISABLED.to_string());
    };

    // (2) The calendar's connection credentials — single exposure point:
    // password_bytes is bound to a LOCAL before any ctx is built and is
    // passed once into CalWriteCtx (TM-P5-01d).
    let creds: Option<(String, Option<Vec<u8>>, bool)> = match sqlx::query_as(
        "SELECT cc.username, cc.password_bytes, cc.allow_private \
         FROM calendars c JOIN calendar_connections cc ON cc.id = c.connection_id \
         WHERE c.id = ? AND cc.enabled = 1",
    )
    .bind(calendar_id)
    .fetch_optional(pool)
    .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(row_id = row.id, error = %e, "calendar connection load failed");
            return SagaOutcome::Retry(CLASS_STORE.to_string());
        }
    };
    let Some((username, password_bytes, allow_private)) = creds else {
        return SagaOutcome::Retry(CLASS_NO_CONNECTION.to_string());
    };
    // SEC-04: decrypt the stored blob before use. Fail closed — a missing
    // key, legacy plaintext, or tampered blob retries (never a plaintext
    // fallback).
    let password_bytes = match password_bytes {
        Some(blob) => match crate::crypto::decrypt_stored(&blob) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(row_id = row.id, error = %e, "calendar write-back: credential decryption failed (fail closed)");
                return SagaOutcome::Retry(CLASS_STORE.to_string());
            }
        },
        None => Vec::new(),
    };

    // (3) The booking — unscoped load (the drain holds only booking_id).
    // Cancel may commit after the outbox claim. Creates/updates must not
    // mutate an already-cancelled booking; deletes still clean up a remote
    // event written before cancellation.
    let booking = match models::booking_row_by_id(pool, row.booking_id).await {
        Ok(Some(b)) if b.status != "cancelled" || row.kind == "calendar_delete" => b,
        Ok(Some(_)) => return SagaOutcome::Dead(CLASS_BOOKING_CANCELLED.to_string()),
        Ok(None) => return SagaOutcome::Dead(CLASS_BOOKING_GONE.to_string()),
        Err(e) => {
            tracing::warn!(row_id = row.id, error = %e, "booking load failed");
            return SagaOutcome::Retry(CLASS_STORE.to_string());
        }
    };

    // (4) The event type supplies the VEVENT title.
    let event = match models::event_type_by_id(pool, booking.event_type_id).await {
        Ok(Some(e)) => e,
        Ok(None) => return SagaOutcome::Retry(CLASS_EVENT_LOAD.to_string()),
        Err(e) => {
            tracing::warn!(row_id = row.id, error = %e, "event type load failed");
            return SagaOutcome::Retry(CLASS_STORE.to_string());
        }
    };

    // (5) Build the VEVENT — organizer comes from the SAME frozen SMTP
    // snapshot as this drain pass (D12). Empty omits ORGANIZER with a warning.
    let body = build_writeback_vevent(&booking, &event.title, &cfg.host.display_name, organizer);
    let uid = format!("bookie-{}@bookie", booking.id);
    let create_href = resource_url(&calendar_url, &format!("{uid}.ics"));

    let ctx = CalWriteCtx {
        username: &username,
        password_bytes: &password_bytes,
        base_url: &calendar_url,
        allow_private,
    };

    let outcome = match row.kind.as_str() {
        "calendar_create" => {
            do_create(pool, writer, ctx, &booking, &uid, &create_href, &body).await
        }
        "calendar_update" => match (&booking.calendar_href, &booking.calendar_etag) {
            // No stored pointer or no non-empty etag ⇒ create. An empty
            // etag is invalid for If-Match and must never reach the writer.
            (None, _) | (_, None) => {
                do_create(pool, writer, ctx, &booking, &uid, &create_href, &body).await
            }
            (Some(href), Some(etag)) if !etag.is_empty() => {
                do_update(pool, writer, ctx, &booking, href, etag, &body).await
            }
            _ => do_create(pool, writer, ctx, &booking, &uid, &create_href, &body).await,
        },
        "calendar_delete" => match (&booking.calendar_href, &booking.calendar_etag) {
            // No href ⇒ nothing was ever written; Done without any writer
            // call. A known href without an etag is a valid unconditional
            // DELETE; only conditional delete requires a non-empty pair.
            (None, _) => SagaOutcome::Done,
            (Some(href), etag) => {
                do_delete(pool, writer, ctx, &booking, href, etag.as_deref()).await
            }
        },
        // The kind column is free TEXT (0003): an unknown calendar_* kind
        // is a terminal static class, never echoed (PD-42).
        _ => SagaOutcome::Dead(CLASS_UNKNOWN_KIND.to_string()),
    };
    // NoopWriter's permanent-skip class is normalized to the saga's
    // disabled vocabulary, so drain retries are visible and consistent
    // whether write-back was disabled at selection or at the writer seam.
    let outcome = match outcome {
        SagaOutcome::Retry(class) if class == "write-back disabled" => {
            SagaOutcome::Retry(CLASS_DISABLED.to_string())
        }
        other => other,
    };

    tracing::debug!(
        row_id = row.id,
        booking_id = row.booking_id,
        kind = %row.kind,
        attempt = row.attempts,
        now = %now,
        "calendar saga row resolved"
    );
    outcome
}

/// The create path (calendar_create, and the re-create leg of update).
/// ConflictOnCreate (INM:* collision) falls through to the update path
/// with the deterministic href — a duplicate UID can never produce a
/// second event (D-31).
async fn do_create(
    pool: &SqlitePool,
    writer: &dyn CalendarWriter,
    ctx: CalWriteCtx<'_>,
    booking: &BookingRow,
    uid: &str,
    create_href: &str,
    body: &str,
) -> SagaOutcome {
    let CalWriteCtx {
        username,
        password_bytes,
        base_url,
        allow_private,
    } = ctx;
    let rebuild = || CalWriteCtx {
        username,
        password_bytes,
        base_url,
        allow_private,
    };
    match writer.create(rebuild(), uid, body).await {
        WriteOutcome::Written { etag } => {
            if let Err(e) =
                models::set_calendar_pointer(pool, booking.id, create_href, etag.as_deref()).await
            {
                tracing::warn!(booking_id = booking.id, error = %e, "set_calendar_pointer failed");
                return SagaOutcome::Retry(CLASS_STORE.to_string());
            }
            SagaOutcome::Done
        }
        WriteOutcome::ConflictOnCreate => {
            // The UID already exists: re-read the current etag and take
            // the update path (D-31) — never a second event.
            match writer.read_etag(rebuild(), create_href).await {
                ReadOutcome::Found { etag } => {
                    if let Err(e) =
                        models::set_calendar_pointer(pool, booking.id, create_href, Some(&etag))
                            .await
                    {
                        tracing::warn!(booking_id = booking.id, error = %e, "set_calendar_pointer failed");
                        return SagaOutcome::Retry(CLASS_STORE.to_string());
                    }
                    Box::pin(do_update(
                        pool,
                        writer,
                        rebuild(),
                        booking,
                        create_href,
                        &etag,
                        body,
                    ))
                    .await
                }
                ReadOutcome::NotFound => SagaOutcome::Retry(CLASS_REREAD_FAILED.to_string()),
                ReadOutcome::Failed(class) => SagaOutcome::Retry(class),
            }
        }
        WriteOutcome::NotFound => SagaOutcome::Retry(CLASS_COLLECTION_GONE.to_string()),
        WriteOutcome::PreconditionFailed => SagaOutcome::Retry(CLASS_UPDATE_FAILED.to_string()),
        WriteOutcome::Failed(class) => SagaOutcome::Retry(class),
    }
}

/// The update path (calendar_update with a stored pointer, or the
/// create-conflict fall-through). A 412 triggers ONE re-read + ONE
/// in-pass retry with the fresh etag persisted immediately (budget = one,
/// D-31); a 404 means the event is GONE → re-create via the create path.
async fn do_update(
    pool: &SqlitePool,
    writer: &dyn CalendarWriter,
    ctx: CalWriteCtx<'_>,
    booking: &BookingRow,
    href: &str,
    etag: &str,
    body: &str,
) -> SagaOutcome {
    let CalWriteCtx {
        username,
        password_bytes,
        base_url,
        allow_private,
    } = ctx;
    let rebuild = || CalWriteCtx {
        username,
        password_bytes,
        base_url,
        allow_private,
    };
    match writer.update(rebuild(), href, etag, body).await {
        WriteOutcome::Written { etag: new } => {
            if let Err(e) =
                models::set_calendar_pointer(pool, booking.id, href, new.as_deref()).await
            {
                tracing::warn!(booking_id = booking.id, error = %e, "set_calendar_pointer failed");
                return SagaOutcome::Retry(CLASS_STORE.to_string());
            }
            SagaOutcome::Done
        }
        WriteOutcome::PreconditionFailed => {
            // Stale pointer: ONE re-read, persist the fresh etag
            // immediately (a crash between re-read and retry loses
            // nothing), then ONE retried update.
            match writer.read_etag(rebuild(), href).await {
                ReadOutcome::Found { etag: fresh } => {
                    if let Err(e) =
                        models::set_calendar_pointer(pool, booking.id, href, Some(&fresh)).await
                    {
                        tracing::warn!(booking_id = booking.id, error = %e, "set_calendar_pointer failed");
                        return SagaOutcome::Retry(CLASS_STORE.to_string());
                    }
                    match writer.update(rebuild(), href, &fresh, body).await {
                        WriteOutcome::Written { etag: new } => {
                            if let Err(e) =
                                models::set_calendar_pointer(pool, booking.id, href, new.as_deref())
                                    .await
                            {
                                tracing::warn!(booking_id = booking.id, error = %e, "set_calendar_pointer failed");
                                return SagaOutcome::Retry(CLASS_STORE.to_string());
                            }
                            SagaOutcome::Done
                        }
                        WriteOutcome::Failed(class) => SagaOutcome::Retry(class),
                        // A second 412/404 exhausts the in-pass budget.
                        _ => SagaOutcome::Retry(CLASS_UPDATE_FAILED.to_string()),
                    }
                }
                // Event GONE → re-create (D-31).
                ReadOutcome::NotFound => {
                    let uid = format!("bookie-{}@bookie", booking.id);
                    let create_href = resource_url(base_url, &format!("{uid}.ics"));
                    Box::pin(do_create(
                        pool,
                        writer,
                        rebuild(),
                        booking,
                        &uid,
                        &create_href,
                        body,
                    ))
                    .await
                }
                ReadOutcome::Failed(class) => SagaOutcome::Retry(class),
            }
        }
        // Event GONE → re-create (D-31).
        WriteOutcome::NotFound => {
            let uid = format!("bookie-{}@bookie", booking.id);
            let create_href = resource_url(base_url, &format!("{uid}.ics"));
            Box::pin(do_create(
                pool,
                writer,
                rebuild(),
                booking,
                &uid,
                &create_href,
                body,
            ))
            .await
        }
        WriteOutcome::Failed(class) => SagaOutcome::Retry(class),
        // The writer contract never returns ConflictOnCreate from update.
        WriteOutcome::ConflictOnCreate => SagaOutcome::Retry(CLASS_UPDATE_FAILED.to_string()),
    }
}

/// The delete path (calendar_delete with a stored pointer). 404 =
/// idempotent SUCCESS (D-31): the pointer is cleared either way. A 412
/// gets ONE re-read + ONE retried delete; a re-read 404 means already
/// gone = success.
async fn do_delete(
    pool: &SqlitePool,
    writer: &dyn CalendarWriter,
    ctx: CalWriteCtx<'_>,
    booking: &BookingRow,
    href: &str,
    etag: Option<&str>,
) -> SagaOutcome {
    let CalWriteCtx {
        username,
        password_bytes,
        base_url,
        allow_private,
    } = ctx;
    let rebuild = || CalWriteCtx {
        username,
        password_bytes,
        base_url,
        allow_private,
    };
    match writer
        .delete(rebuild(), href, etag.filter(|etag| !etag.is_empty()))
        .await
    {
        WriteOutcome::Written { .. } | WriteOutcome::NotFound => clear_pointer(pool, booking).await,
        WriteOutcome::PreconditionFailed => match writer.read_etag(rebuild(), href).await {
            ReadOutcome::Found { etag: fresh } => {
                if let Err(e) =
                    models::set_calendar_pointer(pool, booking.id, href, Some(&fresh)).await
                {
                    tracing::warn!(booking_id = booking.id, error = %e, "set_calendar_pointer failed");
                    return SagaOutcome::Retry(CLASS_STORE.to_string());
                }
                match writer.delete(rebuild(), href, Some(&fresh)).await {
                    WriteOutcome::Written { .. } | WriteOutcome::NotFound => {
                        clear_pointer(pool, booking).await
                    }
                    WriteOutcome::Failed(class) => SagaOutcome::Retry(class),
                    _ => SagaOutcome::Retry(CLASS_DELETE_FAILED.to_string()),
                }
            }
            // Already gone = idempotent success.
            ReadOutcome::NotFound => clear_pointer(pool, booking).await,
            ReadOutcome::Failed(class) => SagaOutcome::Retry(class),
        },
        WriteOutcome::Failed(class) => SagaOutcome::Retry(class),
        WriteOutcome::ConflictOnCreate => SagaOutcome::Retry(CLASS_DELETE_FAILED.to_string()),
    }
}

/// A successful delete CLEARS the pointer so a later
/// reschedule/cancel of a stale row re-reads instead of writing a dead
/// href (D-31/D-27).
async fn clear_pointer(pool: &SqlitePool, booking: &BookingRow) -> SagaOutcome {
    if let Err(e) = models::clear_calendar_pointer(pool, booking.id).await {
        tracing::warn!(booking_id = booking.id, error = %e, "clear_calendar_pointer failed");
        return SagaOutcome::Retry(CLASS_STORE.to_string());
    }
    SagaOutcome::Done
}
