//! Tokenized self-service: reschedule + cancel tokens (SEC-01, BOOK-04, BOOK-05).
//! Tokens are 128-bit (16 rand bytes → 32 hex), stored ONLY as sha256-hex in
//! `booking_tokens` (migration 0003). Single-use via atomic UPDATE + rows_affected.
//! Expiry: `expires_at` = booking `utc_start` (D-18).

use chrono::{DateTime, Utc};
use sqlx::sqlite::SqlitePool;
use sqlx::Connection;

use crate::db::Result as DbResult;
use crate::db::models::{self, DATETIME_FMT};

use rand::Rng;

/// Generate a 128-bit token (32 lowercase hex chars). PD-26: NOT `random_code(8)`.
pub fn new_token() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Issue a fresh reschedule+cancel token pair for a booking.
/// One BEGIN IMMEDIATE tx: tombstone unused tokens, INSERT fresh pair.
/// Returns (reschedule_plaintext, cancel_plaintext).
pub async fn issue_pair(
    pool: &SqlitePool,
    booking_id: i64,
    expires_at_utc: &str,
) -> DbResult<(String, String)> {
    let mut conn = pool.acquire().await?;
    let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;

    // Tombstone any existing unused tokens for this booking.
    models::tombstone_unused_for_booking(&mut *tx, booking_id).await?;

    // Issue fresh pair.
    let reschedule_token = new_token();
    let cancel_token = new_token();
    let reschedule_hash = models::sha256_hex(&reschedule_token);
    let cancel_hash = models::sha256_hex(&cancel_token);

    models::insert_token(
        &mut *tx,
        booking_id,
        "reschedule",
        &reschedule_hash,
        expires_at_utc,
    )
    .await?;
    models::insert_token(&mut *tx, booking_id, "cancel", &cancel_hash, expires_at_utc).await?;

    tx.commit().await?;
    Ok((reschedule_token, cancel_token))
}

/// Token rejection causes (D-19: distinct friendly pages, no generic invalid-link).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRejection {
    Expired,
    Used,
    WrongAction,
}

/// Token not found or belongs to a different booking → 404 (no existence oracle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenNotFound;

/// Result of a successful token verification + consumption.
#[derive(Debug, Clone)]
pub struct ConsumedToken {
    pub id: i64,
    pub booking_id: i64,
    pub kind: String,
}

/// Verify and consume a token. Returns Ok(ConsumedToken) on success,
/// Err(TokenRejection) for the three friendly states, or Err(TokenNotFound) for 404.
/// DbError is propagated separately (caller maps to 500).
pub async fn verify_and_consume(
    pool: &SqlitePool,
    token: &str,
    booking_id: i64,
    required_kind: &str,
    now: DateTime<Utc>,
) -> DbResult<Result<ConsumedToken, TokenRejectionOrNotFound>> {
    let token_hash = models::sha256_hex(token);
    let row = models::token_by_hash(pool, &token_hash).await?;

    let row = match row {
        Some(r) => r,
        None => return Ok(Err(TokenNotFound.into())),
    };

    // Cross-booking token → 404 (no existence oracle).
    if row.booking_id != booking_id {
        return Ok(Err(TokenNotFound.into()));
    }

    // Wrong action → WrongAction state.
    if row.kind != required_kind {
        return Ok(Err(TokenRejection::WrongAction.into()));
    }

    // Already used → Used state.
    if row.used_at.is_some() {
        return Ok(Err(TokenRejection::Used.into()));
    }

    // Expired → Expired state (D-18: expires_at <= now).
    let expires_at = &row.expires_at;
    let now_str = now.format(DATETIME_FMT).to_string();
    if expires_at.as_str() <= now_str.as_str() {
        return Ok(Err(TokenRejection::Expired.into()));
    }

    // Atomic consume: UPDATE ... WHERE used_at IS NULL.
    let now_str = now.format(DATETIME_FMT).to_string();
    let rows_affected = models::consume_token(pool, row.id, &now_str).await?;
    if rows_affected == 0 {
        // Race: another consumer got it first.
        return Ok(Err(TokenRejection::Used.into()));
    }

    Ok(Ok(ConsumedToken {
        id: row.id,
        booking_id: row.booking_id,
        kind: row.kind,
    }))
}

/// Error type for verify_and_consume: either a friendly rejection or NotFound.
#[derive(Debug)]
pub enum TokenRejectionOrNotFound {
    Rejection(TokenRejection),
    NotFound(TokenNotFound),
}

impl From<TokenRejection> for TokenRejectionOrNotFound {
    fn from(r: TokenRejection) -> Self {
        TokenRejectionOrNotFound::Rejection(r)
    }
}

impl From<TokenNotFound> for TokenRejectionOrNotFound {
    fn from(n: TokenNotFound) -> Self {
        TokenRejectionOrNotFound::NotFound(n)
    }
}
