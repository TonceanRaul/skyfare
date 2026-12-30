use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use common::auth::AuthUser;
use common::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::AppState;
use crate::payment::Outcome;

type St = State<Arc<AppState>>;

pub async fn ready(State(s): St) -> AppResult<&'static str> {
    for pool in &s.shards.pools {
        sqlx::query("SELECT 1").execute(pool).await?;
    }
    Ok("ready")
}

// ---------------------------------------------------------------------------------------------
// Holds
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct HoldReq {
    flight_id: i64,
    #[serde(default = "economy")]
    cabin: String,
    seats: i32,
}

fn economy() -> String {
    "economy".into()
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Hold {
    hold_id: i64,
    flight_id: i64,
    cabin: String,
    seats: i32,
    unit_price_cents: i32,
    total_cents: i64,
    expires_at: DateTime<Utc>,
    seats_left: i32,
}

/// Reserve seats for HOLD_TTL_SECS. One SQL statement does everything: the conditional decrement
/// (the row lock is held only for this statement, which matters when thousands of people try
/// to buy the same flight), the hold row, and the outbox event.
pub async fn create_hold(
    State(s): St,
    AuthUser(user_id): AuthUser,
    Json(req): Json<HoldReq>,
) -> AppResult<(StatusCode, Json<Hold>)> {
    if req.cabin != "economy" && req.cabin != "business" {
        return Err(AppError::BadRequest("cabin must be economy or business".into()));
    }
    if !(1..=9).contains(&req.seats) {
        return Err(AppError::BadRequest("seats must be 1-9".into()));
    }
    let (vshard, shard, pool) = s.shards.for_key(req.flight_id);
    let hold = sqlx::query_as::<_, Hold>(
        "WITH inv AS (
             UPDATE flight_inventory
                SET available = available - $3, version = version + 1
              WHERE flight_id = $1 AND cabin = $2 AND available >= $3
                AND departs_at > now() + interval '30 minutes'
          RETURNING flight_id, cabin, available, version, price_cents
         ), hold AS (
             INSERT INTO holds (hold_id, vshard, user_id, flight_id, cabin, seats, unit_price_cents, expires_at)
             SELECT ((nextval('global_id_seq') << 8) | $4::int), $4::int, $5, flight_id, cabin, $3, price_cents,
                    now() + make_interval(secs => $6)
               FROM inv
          RETURNING hold_id, flight_id, cabin, seats, unit_price_cents, expires_at
         ), ev AS (
             INSERT INTO outbox (subject, payload)
             SELECT 'booking.events.inventory_changed',
                    jsonb_build_object('type', 'inventory_changed', 'flight_id', flight_id, 'cabin', cabin,
                                       'available', available, 'version', version)
               FROM inv
         )
         SELECT hold.hold_id, hold.flight_id, hold.cabin, hold.seats, hold.unit_price_cents,
                hold.unit_price_cents::bigint * hold.seats AS total_cents, hold.expires_at, inv.available AS seats_left
           FROM hold, inv",
    )
    .bind(req.flight_id)
    .bind(&req.cabin)
    .bind(req.seats)
    .bind(vshard as i32)
    .bind(user_id)
    .bind(s.hold_ttl_secs as f64)
    .fetch_optional(pool)
    .await?;

    match hold {
        Some(h) => {
            metrics::counter!("holds_total", "result" => "created").increment(1);
            tracing::info!(hold_id = h.hold_id, flight_id = h.flight_id, seats = h.seats, shard, "hold created");
            Ok((StatusCode::CREATED, Json(h)))
        }
        None => {
            // Cold path: explain why.
            let row: Option<(i32, DateTime<Utc>)> = sqlx::query_as(
                "SELECT available, departs_at FROM flight_inventory WHERE flight_id = $1 AND cabin = $2",
            )
            .bind(req.flight_id)
            .bind(&req.cabin)
            .fetch_optional(pool)
            .await?;
            metrics::counter!("holds_total", "result" => "rejected").increment(1);
            match row {
                None => Err(AppError::NotFound("flight".into())),
                Some((_, departs)) if departs <= Utc::now() + chrono::Duration::minutes(30) => {
                    Err(AppError::Unprocessable("flight departs too soon to book".into()))
                }
                Some((available, _)) => Err(AppError::Conflict(format!("not enough seats: {available} left"))),
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Bookings
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize, Serialize)]
pub struct Passenger {
    full_name: String,
    #[serde(default)]
    date_of_birth: Option<chrono::NaiveDate>,
}

#[derive(Deserialize)]
pub struct BookingReq {
    hold_id: i64,
    passengers: Vec<Passenger>,
    /// Simulated card. "tok_decline" is always declined.
    #[serde(default)]
    card_token: String,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Booking {
    booking_id: i64,
    user_id: i64,
    flight_id: i64,
    cabin: String,
    seats: i32,
    total_cents: i64,
    status: String,
    payment_id: Option<String>,
    passengers: serde_json::Value,
    created_at: DateTime<Utc>,
}

async fn load_booking(pool: &PgPool, booking_id: i64, user_id: i64) -> AppResult<Option<Booking>> {
    Ok(sqlx::query_as::<_, Booking>(
        "SELECT booking_id, user_id, flight_id, cabin, seats, total_cents, status, payment_id, passengers, created_at
           FROM bookings WHERE booking_id = $1 AND user_id = $2",
    )
    .bind(booking_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?)
}

async fn by_idempotency_key(pool: &PgPool, user_id: i64, key: &str) -> AppResult<Option<Booking>> {
    Ok(sqlx::query_as::<_, Booking>(
        "SELECT booking_id, user_id, flight_id, cabin, seats, total_cents, status, payment_id, passengers, created_at
           FROM bookings WHERE user_id = $1 AND idempotency_key = $2",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await?)
}

fn status_code(b: &Booking) -> StatusCode {
    match b.status.as_str() {
        "confirmed" => StatusCode::CREATED,
        "payment_failed" => StatusCode::PAYMENT_REQUIRED,
        _ => StatusCode::ACCEPTED, // pending_payment: the reconciler will finish it
    }
}

/// The booking saga:
///   1. tx: lock the hold, create the booking as `pending_payment`, mark the hold converted
///   2. charge the card (outside any transaction: never hold locks during network calls)
///   3. tx: `confirmed` + BookingConfirmed event, or `payment_failed` + seats released
///
/// A crash between 1 and 3 leaves `pending_payment`; the reconciler (tasks.rs) resolves it.
pub async fn create_booking(
    State(s): St,
    AuthUser(user_id): AuthUser,
    headers: HeaderMap,
    Json(req): Json<BookingReq>,
) -> AppResult<(StatusCode, Json<Booking>)> {
    let key = headers.get("idempotency-key").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
    if key.is_empty() || key.len() > 64 {
        return Err(AppError::BadRequest("Idempotency-Key header (1-64 chars) is required".into()));
    }
    if req.passengers.is_empty()
        || req.passengers.iter().any(|p| p.full_name.trim().is_empty() || p.full_name.len() > 100)
    {
        return Err(AppError::BadRequest("every passenger needs a full_name (1-100 chars)".into()));
    }

    let (vshard, _, pool) = s.shards.for_id(req.hold_id);
    if let Some(b) = by_idempotency_key(pool, user_id, key).await? {
        return Ok((status_code(&b), Json(b))); // a retry: same answer as the first time
    }

    // Step 1
    let mut tx = pool.begin().await?;
    let hold: Option<(i32, i32, String, DateTime<Utc>, i64, String)> = sqlx::query_as(
        "SELECT seats, unit_price_cents, status, expires_at, flight_id, cabin FROM holds
          WHERE hold_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(req.hold_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (seats, unit_price, status, expires_at, flight_id, cabin) =
        hold.ok_or_else(|| AppError::NotFound("hold".into()))?;
    if status != "active" {
        // A concurrent request with the same key may have converted this hold while we waited for
        // the row lock (double click, client retry): give both callers the same booking.
        drop(tx);
        if let Some(b) = by_idempotency_key(pool, user_id, key).await? {
            return Ok((status_code(&b), Json(b)));
        }
        return Err(AppError::Conflict(format!("hold is {status}")));
    }
    if expires_at < Utc::now() {
        return Err(AppError::Conflict("hold expired".into()));
    }
    if req.passengers.len() != seats as usize {
        return Err(AppError::BadRequest(format!(
            "hold is for {seats} seat(s), got {} passenger(s)",
            req.passengers.len()
        )));
    }
    let total = unit_price as i64 * seats as i64;
    let booking_id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO bookings (booking_id, vshard, user_id, flight_id, cabin, seats, total_cents, status, hold_id, idempotency_key, passengers)
         VALUES (((nextval('global_id_seq') << 8) | $1::int), $1::int, $2, $3, $4, $5, $6, 'pending_payment', $7, $8, $9)
         ON CONFLICT (user_id, idempotency_key) DO NOTHING
         RETURNING booking_id",
    )
    .bind(vshard as i32)
    .bind(user_id)
    .bind(flight_id)
    .bind(&cabin)
    .bind(seats)
    .bind(total)
    .bind(req.hold_id)
    .bind(key)
    .bind(serde_json::to_value(&req.passengers).map_err(anyhow::Error::from)?)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(booking_id) = booking_id else {
        // A concurrent request with the same key won the race.
        drop(tx);
        let b = by_idempotency_key(pool, user_id, key)
            .await?
            .ok_or_else(|| anyhow::anyhow!("idempotent booking vanished"))?;
        return Ok((status_code(&b), Json(b)));
    };
    sqlx::query("UPDATE holds SET status = 'converted' WHERE hold_id = $1").bind(req.hold_id).execute(&mut *tx).await?;
    tx.commit().await?;

    // Steps 2 and 3
    match s.payments.charge(booking_id, total, &req.card_token).await {
        Outcome::Authorized(p) => {
            confirm(pool, booking_id, &p.payment_id).await?;
        }
        Outcome::Declined(p) => {
            fail(pool, booking_id, p.decline_code.as_deref().unwrap_or("declined")).await?;
        }
        Outcome::Unknown(e) => {
            tracing::warn!(booking_id, error = %e, "payment outcome unknown; reconciler will resolve")
        }
    }
    let b = load_booking(pool, booking_id, user_id).await?.ok_or_else(|| anyhow::anyhow!("booking vanished"))?;
    metrics::counter!("bookings_total", "status" => b.status.clone()).increment(1);
    Ok((status_code(&b), Json(b)))
}

/// pending_payment -> confirmed, plus the BookingConfirmed event, in one statement.
/// The `status = 'pending_payment'` guard makes it safe to call twice (request + reconciler).
pub async fn confirm(pool: &PgPool, booking_id: i64, payment_id: &str) -> AppResult<bool> {
    let n: i64 = sqlx::query_scalar(
        "WITH b AS (
             UPDATE bookings SET status = 'confirmed', payment_id = $2, updated_at = now()
              WHERE booking_id = $1 AND status = 'pending_payment'
          RETURNING booking_id, user_id, flight_id, cabin, seats, total_cents, created_at
         ), ev AS (
             INSERT INTO outbox (subject, payload)
             SELECT 'booking.events.booking_confirmed',
                    jsonb_build_object('type', 'booking_confirmed', 'booking_id', booking_id, 'user_id', user_id,
                                       'flight_id', flight_id, 'cabin', cabin, 'seats', seats,
                                       'total_cents', total_cents, 'created_at', created_at)
               FROM b
         )
         SELECT count(*) FROM b",
    )
    .bind(booking_id)
    .bind(payment_id)
    .fetch_one(pool)
    .await?;
    Ok(n == 1)
}

/// pending_payment -> payment_failed and give the seats back.
pub async fn fail(pool: &PgPool, booking_id: i64, reason: &str) -> AppResult<bool> {
    let n: i64 = sqlx::query_scalar(
        "WITH b AS (
             UPDATE bookings SET status = 'payment_failed', updated_at = now()
              WHERE booking_id = $1 AND status = 'pending_payment'
          RETURNING flight_id, cabin, seats
         ), inv AS (
             UPDATE flight_inventory i SET available = i.available + b.seats, version = i.version + 1
               FROM b WHERE i.flight_id = b.flight_id AND i.cabin = b.cabin
          RETURNING i.flight_id, i.cabin, i.available, i.version
         ), ev AS (
             INSERT INTO outbox (subject, payload)
             SELECT 'booking.events.inventory_changed',
                    jsonb_build_object('type', 'inventory_changed', 'flight_id', flight_id, 'cabin', cabin,
                                       'available', available, 'version', version)
               FROM inv
         )
         SELECT count(*) FROM b",
    )
    .bind(booking_id)
    .fetch_one(pool)
    .await?;
    if n == 1 {
        tracing::info!(booking_id, reason, "payment failed, seats released");
    }
    Ok(n == 1)
}

pub async fn get_booking(
    State(s): St,
    AuthUser(user_id): AuthUser,
    Path(booking_id): Path<i64>,
) -> AppResult<Json<Booking>> {
    let (_, _, pool) = s.shards.for_id(booking_id); // the ID says which shard it's on
    load_booking(pool, booking_id, user_id).await?.map(Json).ok_or_else(|| AppError::NotFound("booking".into()))
}

/// Cancel up to 2 hours before departure: seats go back on sale; the worker issues the refund.
pub async fn cancel_booking(
    State(s): St,
    AuthUser(user_id): AuthUser,
    Path(booking_id): Path<i64>,
) -> AppResult<Json<Booking>> {
    let (_, _, pool) = s.shards.for_id(booking_id);
    let n: i64 = sqlx::query_scalar(
        "WITH b AS (
             UPDATE bookings bk SET status = 'cancelled', updated_at = now()
               FROM flight_inventory fi
              WHERE bk.booking_id = $1 AND bk.user_id = $2 AND bk.status = 'confirmed'
                AND fi.flight_id = bk.flight_id AND fi.cabin = bk.cabin
                AND fi.departs_at > now() + interval '2 hours'
          RETURNING bk.booking_id, bk.user_id, bk.flight_id, bk.cabin, bk.seats, bk.payment_id
         ), inv AS (
             UPDATE flight_inventory i SET available = i.available + b.seats, version = i.version + 1
               FROM b WHERE i.flight_id = b.flight_id AND i.cabin = b.cabin
          RETURNING i.flight_id, i.cabin, i.available, i.version
         ), ev AS (
             INSERT INTO outbox (subject, payload)
             SELECT 'booking.events.booking_cancelled',
                    jsonb_build_object('type', 'booking_cancelled', 'booking_id', booking_id, 'user_id', user_id,
                                       'flight_id', flight_id, 'cabin', cabin, 'seats', seats, 'payment_id', payment_id)
               FROM b
             UNION ALL
             SELECT 'booking.events.inventory_changed',
                    jsonb_build_object('type', 'inventory_changed', 'flight_id', flight_id, 'cabin', cabin,
                                       'available', available, 'version', version)
               FROM inv
         )
         SELECT count(*) FROM b",
    )
    .bind(booking_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    let b = load_booking(pool, booking_id, user_id).await?.ok_or_else(|| AppError::NotFound("booking".into()))?;
    if n == 0 {
        return Err(AppError::Conflict(format!(
            "booking is {} and can't be cancelled (or departs within 2 hours)",
            b.status
        )));
    }
    metrics::counter!("cancellations_total").increment(1);
    Ok(Json(b))
}

// ---------------------------------------------------------------------------------------------
// My bookings: the user_id-sharded index
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct PageQuery {
    cursor: Option<String>,
    #[serde(default = "twenty")]
    limit: i64,
}

fn twenty() -> i64 {
    20
}

#[derive(Serialize, sqlx::FromRow)]
pub struct BookingSummary {
    booking_id: i64,
    flight_id: i64,
    cabin: String,
    seats: i32,
    total_cents: i64,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct Page {
    bookings: Vec<BookingSummary>,
    next_cursor: Option<String>,
}

fn decode_cursor(c: &str) -> AppResult<(DateTime<Utc>, i64)> {
    let bad = || AppError::BadRequest("invalid cursor".into());
    let (ms, id) = c.split_once('_').ok_or_else(bad)?;
    Ok((
        DateTime::from_timestamp_millis(ms.parse().map_err(|_| bad())?).ok_or_else(bad)?,
        id.parse().map_err(|_| bad())?,
    ))
}

pub async fn my_bookings(
    State(s): St,
    AuthUser(user_id): AuthUser,
    Query(q): Query<PageQuery>,
) -> AppResult<Json<Page>> {
    let limit = q.limit.clamp(1, 100);
    let (before_ts, before_id) = match &q.cursor {
        Some(c) => decode_cursor(c)?,
        // newest first; the starting point is "after everything"
        None => (DateTime::parse_from_rfc3339("9999-12-31T00:00:00Z").unwrap().to_utc(), i64::MAX),
    };
    let (_, _, pool) = s.shards.for_key(user_id); // sharded by user, not by flight
    let bookings = sqlx::query_as::<_, BookingSummary>(
        "SELECT booking_id, flight_id, cabin, seats, total_cents, status, created_at FROM user_bookings
          WHERE user_id = $1 AND (created_at, booking_id) < ($2, $3)
          ORDER BY created_at DESC, booking_id DESC LIMIT $4",
    )
    .bind(user_id)
    .bind(before_ts)
    .bind(before_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let next_cursor = (bookings.len() as i64 == limit)
        .then(|| bookings.last().map(|b| format!("{}_{}", b.created_at.timestamp_millis(), b.booking_id)))
        .flatten();
    Ok(Json(Page { bookings, next_cursor }))
}
