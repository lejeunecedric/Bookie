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
pub mod db;
pub mod http;
pub mod ics;
pub mod secrets;
pub mod video;

use config::RuntimeConfig;
use db::Store;
use db::models;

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

    if let Err(e) = models::seed_event_types(store.pool(), &cfg.event_types).await {
        tracing::warn!(error = %e, "seeding event_types failed — continuing with existing rows");
    }
    if let Err(e) = models::seed_availability(store.pool(), &cfg.availability.weekly).await {
        tracing::warn!(error = %e, "seeding availability_rules failed — continuing");
    }
    if let Err(e) =
        models::seed_date_overrides(store.pool(), &cfg.availability.date_overrides).await
    {
        tracing::warn!(error = %e, "seeding date_overrides failed — continuing");
    }
    // D-11: config [[caldav]] → calendar_connections (idempotent upsert).
    // Warn-and-continue like the other seeders: a broken connection row
    // degrades CalDAV reads (02-02 fail-closes), it must not brick boot.
    if let Err(e) = models::seed_caldav_connections(store.pool(), &cfg.caldav).await {
        tracing::warn!(error = %e, "seeding calendar_connections failed — continuing");
    }

    Ok((store, cfg))
}
