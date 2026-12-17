//! Tokenized self-service: reschedule + cancel tokens (SEC-01, BOOK-04, BOOK-05).
//! Tokens are 128-bit (16 rand bytes → 32 hex), stored ONLY as sha256-hex in
//! `booking_tokens` (migration 0003). Single-use via atomic UPDATE + rows_affected.
//! Expiry: `expires_at` = booking `utc_start` (D-18).

use chrono::{DateTime, Utc};
use sqlx::Connection;
use sqlx::sqlite::SqliteConnection;
use sqlx::sqlite::SqlitePool;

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
    let pair = issue_pair_in(&mut tx, booking_id, expires_at_utc).await?;
    tx.commit().await?;
    Ok(pair)
}

/// Issue a fresh pair inside an ALREADY-OPEN transaction (04-02: the
/// reschedule move mints its pair in the move's own tx — one issuance path,
/// PD-27/D-17). Same tombstone+insert logic as [`issue_pair`], no tx of its
/// own (a nested BEGIN IMMEDIATE on a second connection would deadlock
/// against the move's write lock).
pub async fn issue_pair_in(
    conn: &mut SqliteConnection,
    booking_id: i64,
    expires_at_utc: &str,
) -> DbResult<(String, String)> {
    // Tombstone any existing unused tokens for this booking.
    models::tombstone_unused_for_booking(&mut *conn, booking_id).await?;

    // Issue fresh pair.
    let reschedule_token = new_token();
    let cancel_token = new_token();
    let reschedule_hash = models::sha256_hex(&reschedule_token);
    let cancel_hash = models::sha256_hex(&cancel_token);

    models::insert_token(
        &mut *conn,
        booking_id,
        "reschedule",
        &reschedule_hash,
        expires_at_utc,
    )
    .await?;
    models::insert_token(
        &mut *conn,
        booking_id,
        "cancel",
        &cancel_hash,
        expires_at_utc,
    )
    .await?;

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

/// PD-29 classify on a fetched row — the ONE rulebook shared by
/// [`verify_token`], [`verify_and_consume`] and [`verify_and_consume_in_tx`]
/// (04-02: the reschedule GET peek and POST arbiter can never diverge).
/// Returns the row when the token is valid, unused and unexpired — WITHOUT
/// consuming (consumption is the caller's).
fn classify_row(
    row: models::TokenRow,
    booking_id: i64,
    required_kind: &str,
    now: DateTime<Utc>,
) -> Result<models::TokenRow, TokenRejectionOrNotFound> {
    // Cross-booking token → 404 (no existence oracle).
    if row.booking_id != booking_id {
        return Err(TokenNotFound.into());
    }

    // Wrong action → WrongAction state.
    if row.kind != required_kind {
        return Err(TokenRejection::WrongAction.into());
    }

    // Already used → Used state.
    if row.used_at.is_some() {
        return Err(TokenRejection::Used.into());
    }

    // Expired → Expired state (D-18: expires_at <= now).
    let now_str = now.format(DATETIME_FMT).to_string();
    if row.expires_at.as_str() <= now_str.as_str() {
        return Err(TokenRejection::Expired.into());
    }

    Ok(row)
}

/// Read-side peek (04-02 GET reschedule picker, 03-03 Task 2 spec): the SAME
/// classify rules as [`verify_and_consume`] but WITHOUT consuming — a picker
/// reload never burns the token; consumption happens on POST only.
pub async fn verify_token(
    pool: &SqlitePool,
    token: &str,
    booking_id: i64,
    required_kind: &str,
    now: DateTime<Utc>,
) -> DbResult<Result<(), TokenRejectionOrNotFound>> {
    let token_hash = models::sha256_hex(token);
    let row = models::token_by_hash(pool, &token_hash).await?;

    let row = match row {
        Some(r) => r,
        None => return Ok(Err(TokenNotFound.into())),
    };

    match classify_row(row, booking_id, required_kind, now) {
        Ok(_valid) => Ok(Ok(())),
        Err(e) => Ok(Err(e)),
    }
}

/// Token gate on an already-open transaction executor (04-02 TM-P4-04): the
/// reschedule move runs verify_and_consume INSIDE its ONE BEGIN IMMEDIATE —
/// the atomic single-use arbiter and the move share one write lock, so a
/// rejected or failed move rolls the consumption back (retryable). Same
/// classify rules as [`verify_and_consume`].
pub async fn verify_and_consume_in_tx(
    conn: &mut SqliteConnection,
    token: &str,
    booking_id: i64,
    required_kind: &str,
    now: DateTime<Utc>,
) -> DbResult<Result<ConsumedToken, TokenRejectionOrNotFound>> {
    let token_hash = models::sha256_hex(token);
    let row = models::token_by_hash(&mut *conn, &token_hash).await?;

    let row = match row {
        Some(r) => r,
        None => return Ok(Err(TokenNotFound.into())),
    };
    let row = match classify_row(row, booking_id, required_kind, now) {
        Ok(r) => r,
        Err(e) => return Ok(Err(e)),
    };

    // Atomic consume: UPDATE ... WHERE used_at IS NULL.
    let now_str = now.format(DATETIME_FMT).to_string();
    let rows_affected = models::consume_token(&mut *conn, row.id, &now_str).await?;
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

    let row = match classify_row(row, booking_id, required_kind, now) {
        Ok(r) => r,
        Err(e) => return Ok(Err(e)),
    };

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
