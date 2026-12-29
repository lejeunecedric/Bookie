//! Bookie — self-hosted meeting scheduler library root.
//!
//! Module convention (from the SaussuNet "lib has zero HTTP deps" rule):
//! `availability/`, `booking/`, `db/`, `calendar/` never import axum; only
//! `http/` and the binary do.

use thiserror::Error;

pub mod availability;
pub mod booking;
pub mod calendar;
pub mod config;
pub mod crypto;
pub mod db;
pub mod email;
pub mod http;
pub mod i18n;
pub mod ics;
pub mod secrets;
pub mod tls;
pub mod video;

use config::RuntimeConfig;
use db::Store;
use db::models;
use db::outbox;

#[derive(Debug, Error)]
pub enum BootError {
    #[error(transparent)]
    Db(#[from] db::DbError),
}

/// The single production boot sequence — `serve` and the acceptance tests
/// drive this exact function (SaussuNet "tests drive the exact production
/// sequence" discipline): open the SQLite DB (WAL + self-migration), then
/// seed event_types / availability_rules / date_overrides from config.
///
/// Boot-fail vs boot-warn split (MoriNet): DB open + migration failures abort
/// (returned as Err); seed steps warn and continue.
pub async fn boot_open(cfg: RuntimeConfig) -> Result<(Store, RuntimeConfig), BootError> {
    let store = Store::connect(&cfg.server.db_path).await?;

    // 04-01 / TM-P4-02 (D-22): a crash mid-send leaves rows stuck in
    // 'sending'. Recover them to 'dead' BEFORE anything can drain, so a
    // restart can never double-send — the loss is visible (dead +
    // last_error + this log line), never silent. Warn-and-continue like
    // the seeders: a failed recovery must not brick boot.
    match outbox::recover_orphans(store.pool()).await {
        Ok(0) => {}
        Ok(n) => tracing::warn!(
            recovered = n,
            "outbox orphan recovery: rows stuck in 'sending' marked dead (previous run died mid-send)"
        ),
        Err(e) => tracing::warn!(error = %e, "outbox orphan recovery failed — continuing"),
    }

    // D1 (issue #2 / phase 7.1, decided 2026-12-29): config seeding of
    // availability data is BOOTSTRAP-ONLY — the admin owns this data after
    // the first boot and config never overwrites it. Existing installations
    // (data present but no flag yet) are marked as seeded WITHOUT running the
    // seeders, so upgrading never wipes admin changes. Fail-safe posture: a
    // flag read error or a data-detection error skips seeding (never wipes).
    // A failed flag write is self-healing: the next boot sees existing data
    // and skips seeding as well.
    let already_seeded = match models::meta_get(store.pool(), "config_seeded").await {
        Ok(value) => value.is_some(),
        Err(e) => {
            tracing::warn!(error = %e, "reading config_seeded flag failed — skipping config seed to protect admin data");
            true
        }
    };
    if !already_seeded {
        let has_data = models::availability_data_exists(store.pool())
            .await
            .unwrap_or(true);
        if !has_data {
            if let Err(e) = models::seed_event_types(store.pool(), &cfg.event_types).await {
                tracing::warn!(error = %e, "seeding event_types failed — continuing with existing rows");
            }
            if let Err(e) = models::seed_availability(store.pool(), &cfg.availability.weekly).await
            {
                tracing::warn!(error = %e, "seeding availability_rules failed — continuing");
            }
            if let Err(e) =
                models::seed_date_overrides(store.pool(), &cfg.availability.date_overrides).await
            {
                tracing::warn!(error = %e, "seeding date_overrides failed — continuing");
            }
        }
        if let Err(e) = models::meta_set(store.pool(), "config_seeded", "1").await {
            tracing::warn!(error = %e, "writing config_seeded flag failed — continuing");
        }
    }
    // D-11: config [[caldav]] → calendar_connections (idempotent upsert).
    // Warn-and-continue like the other seeders, except crypto errors:
    // a broken connection row degrades CalDAV reads (02-02 fail-closes),
    // but a Crypto failure means connection secrets cannot be
    // decrypted/encrypted — blocking, boot aborts.
    match models::seed_caldav_connections(store.pool(), &cfg.caldav).await {
        Ok(()) => {}
        Err(e @ db::DbError::Crypto(_)) => return Err(e.into()),
        Err(e) => {
            tracing::warn!(error = %e, "seeding calendar_connections failed — continuing")
        }
    }
    // D-11/D-12 (02-03): seed the discovered calendars per configured
    // connection — warn-and-continue like the seeders above: an
    // unreachable/broken provider must not brick boot; the request path
    // fails closed instead (D-13).
    seed_calendars_from_config(&store, &cfg).await;

    Ok((store, cfg))
}

/// 02-03 boot swap (D-10/D-11): a configured CalDAV connection gets the
/// real [`calendar::caldav::CaldavProvider`]; calendar-less installs keep
/// the Phase 1 [`calendar::NoopProvider`] byte-for-byte (green-state
/// guarantee — and a CaldavProvider over an empty busy-calendar set is
/// Healthy/empty at the provider level anyway).
#[must_use]
pub fn boot_provider(
    store: std::sync::Arc<Store>,
    cfg: std::sync::Arc<RuntimeConfig>,
) -> std::sync::Arc<dyn calendar::CalendarProvider> {
    if cfg.caldav.is_empty() {
        std::sync::Arc::new(calendar::NoopProvider)
    } else {
        std::sync::Arc::new(calendar::caldav::CaldavProvider::new(store, cfg))
    }
}

/// 02-03 (D-11/D-12): for each configured connection, run the 02-02
/// discovery chain once — only when the connection has no `calendars` rows
/// yet (idempotent across restarts) — and seed the discovered VEVENT
/// calendars; the exclusion list drops `check_busy` to 0. Every failure
/// path warns and continues (boot-fail vs boot-warn split).
async fn seed_calendars_from_config(store: &Store, cfg: &RuntimeConfig) {
    for cal in &cfg.caldav {
        if let Err(e) = seed_calendars_for_one(store, cal).await {
            tracing::warn!(error = %e, "calendars discovery seeding failed — continuing");
        }
    }
    // 05-03 (D-28): write-back selection runs AFTER the calendars rows
    // exist — warn-and-continue like every seeder above: a selection
    // failure must not brick boot, and the booking flow is NEVER blocked
    // by calendar config (D-28).
    if let Err(e) = select_write_back_target(store, cfg.calendar.write_to.as_deref()).await {
        tracing::warn!(error = %e, "write-back selection failed — continuing (write-back disabled)");
    }
}

/// 05-03 (D-28): boot write-back selection over the persisted `calendars`
/// rows. `write_to` is a SELECTOR ONLY (TM-P5-02s / SEC-02): it matches a
/// discovered calendar by URL substring or display_name equality
/// (case-insensitive, mirroring `excluded_by_list`) and never invents a
/// request target — the value stays out of every request path.
///
/// Exactly one match ⇒ `write_back = 1` on that row. ZERO or MORE-THAN-ONE
/// matches ⇒ write-back disabled for the WHOLE boot (every row 0 —
/// fail-safe, never a coin-flip pick; TM-P5-06s) with a counts-only warn
/// (TM-P5-07s / PD-42: no URLs, no display names in the log line).
///
/// The selection runs over ALL persisted rows (not just rows seeded this
/// boot) so restarts re-derive the flag from the current config; every
/// boot starts from a full reset so a stale flag from a previous boot —
/// or a removed `[calendar]` section — can never leak into this boot.
pub async fn select_write_back_target(store: &Store, write_to: Option<&str>) -> db::Result<()> {
    let pool = store.pool();
    // Fail-safe base: write-back starts disabled every boot.
    models::reset_write_back_all(pool).await?;
    let Some(needle) = write_to else {
        // No selector configured = the default state = disabled, silent.
        return Ok(());
    };
    let rows = models::all_calendars(pool).await?;
    for (id, url, display_name) in &rows {
        if models::write_back_match(url, display_name.as_deref(), needle) {
            models::set_write_back(pool, *id, true).await?;
        }
    }
    // Global exactly-one guard (D-28): the count is across ALL
    // connections, never per-connection. 0 or >1 matches ⇒ disable for
    // the whole boot. Counts-only warn — never URLs or display names.
    let count = models::write_back_count(pool).await?;
    if count != 1 {
        models::reset_write_back_all(pool).await?;
        tracing::warn!(
            matches = count,
            "write-back disabled: write_to matched {count} calendars (need exactly 1)"
        );
    }
    Ok(())
}

async fn seed_calendars_for_one(store: &Store, cal: &config::CaldavSection) -> db::Result<()> {
    let Some(conn_id) = models::connection_id_for(store.pool(), &cal.url, &cal.username).await?
    else {
        tracing::warn!(
            url = %cal.url,
            "no calendar_connections row for this CalDAV entry — skipping calendar seeding"
        );
        return Ok(());
    };
    if models::has_calendars_for_connection(store.pool(), conn_id).await? {
        return Ok(()); // already seeded — idempotent across restarts
    }
    let outcome = calendar::discovery::discover_structured(
        &cal.url,
        &cal.username,
        &cal.password,
        cal.allow_private,
    )
    .await;
    if let Some(bad) = outcome
        .steps
        .iter()
        .find(|s| !matches!(s.status, calendar::discovery::StepStatus::Ok))
    {
        tracing::warn!(
            step = bad.step,
            status = ?bad.status,
            detail = %bad.detail,
            "calendar discovery incomplete — no calendars seeded for this connection"
        );
        // 02-VERIFICATION Gap 1: persist WHY discovery failed so the
        // unseeded state is observable (last_error was left NULL before).
        // Stable slug only — never the detail string (TM-P2-11).
        let slug = format!("discovery_{}", bad.status.slug());
        if let Err(e) =
            models::set_connection_status(store.pool(), conn_id, None, Some(&slug)).await
        {
            tracing::warn!(error = %e, "set_connection_status(discovery error) failed");
        }
        return Ok(());
    }
    if outcome.calendars.is_empty() {
        // Discovery "succeeded" but yielded no calendars — the same
        // fail-closed unseeded state the provider guards against; record it.
        tracing::warn!("calendar discovery yielded no calendars — connection stays unseeded");
        if let Err(e) =
            models::set_connection_status(store.pool(), conn_id, None, Some("discovery_empty"))
                .await
        {
            tracing::warn!(error = %e, "set_connection_status(discovery empty) failed");
        }
        return Ok(());
    }
    models::seed_calendars_for_connection(
        store.pool(),
        conn_id,
        &outcome.calendars,
        &cal.exclude_calendars,
    )
    .await
}
