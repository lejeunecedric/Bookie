//! Email: the SMTP transport seam (04-03, MAIL-04).
//!
//! Rendering (04-05), seeding (04-04/04-07) and the durable-outbox drain
//! (04-06) build on `transport`; nothing here imports the HTTP layer — the
//! library root carries zero HTTP deps (module rule, same as booking/db).
//!
//! The seam is where credential handling stops (PD-34 / TM-P4-07):
//! `LettreTransport` owns the credentialed lettre builder; everything
//! above it sees only `OutboundEmail` and a sanitized `TransportError`.

pub mod drain;
pub mod manager;
pub mod render;
pub mod settings;
pub mod ssrf;
pub mod transport;
