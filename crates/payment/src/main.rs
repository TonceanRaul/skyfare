//! Payment service: a simulated card processor (internal only, never exposed by the gateway).
//! Idempotent per booking: charging the same booking twice returns the first result.
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use common::config::{env_parse, env_required};
use common::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

struct AppState {
    db: PgPool,
    decline_rate: f64,
    max_latency_ms: u64,
}

type St = State<Arc<AppState>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::telemetry::init("payment");
    let metrics = common::http::install_metrics();
    let db = common::db::connect(&env_required("DATABASE_URL")?, env_parse("DB_MAX_CONNECTIONS", 20)).await?;
    sqlx::migrate!("../../db/payments").run(&db).await?;
    let token = env_required("INTERNAL_TOKEN")?;

    let state = Arc::new(AppState {
        db,
        decline_rate: env_parse("DECLINE_RATE", 0.02),
        max_latency_ms: env_parse("MAX_LATENCY_MS", 120),
    });
    let internal = Router::new()
        .route("/v1/payments", post(charge))
        .route("/v1/payments/by-booking/{booking_id}", get(by_booking))
        .route("/v1/payments/{payment_id}/refund", post(refund))
        .layer(middleware::from_fn(move |req, next| require_token(token.clone(), req, next)));
    let app = internal.route("/readyz", get(ready)).with_state(state);
    common::http::serve(common::http::with_common_layers(app, metrics), env_parse("PORT", 8084)).await
}

/// Service-to-service auth: callers must send the shared `x-internal-token`.
/// (Kubernetes NetworkPolicies additionally restrict who can reach this service at all.)
async fn require_token(token: String, req: Request, next: Next) -> Result<Response, StatusCode> {
    let ok =
        req.headers().get("x-internal-token").and_then(|v| v.to_str().ok()).is_some_and(|v| constant_eq(v, &token));
    if ok { Ok(next.run(req).await) } else { Err(StatusCode::UNAUTHORIZED) }
}

fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn ready(State(s): St) -> AppResult<&'static str> {
    sqlx::query("SELECT 1").execute(&s.db).await?;
    Ok("ready")
}

#[derive(Deserialize)]
struct ChargeReq {
    booking_id: i64,
    amount_cents: i64,
    #[serde(default = "eur")]
    currency: String,
    #[serde(default)]
    card_token: String,
}

fn eur() -> String {
    "EUR".into()
}

#[derive(Serialize, sqlx::FromRow)]
struct Payment {
    payment_id: String,
    booking_id: i64,
    amount_cents: i64,
    currency: String,
    status: String,
    decline_code: Option<String>,
}

fn new_payment_id() -> String {
    format!("pay_{:016x}{:08x}", rand::random::<u64>(), rand::random::<u32>())
}

async fn charge(State(s): St, Json(req): Json<ChargeReq>) -> AppResult<(StatusCode, Json<Payment>)> {
    if req.amount_cents <= 0 || req.currency.len() != 3 {
        return Err(AppError::BadRequest("invalid amount or currency".into()));
    }
    // Idempotency first: a retry after a timeout must not charge twice.
    if let Some(existing) = find(&s.db, req.booking_id).await? {
        if existing.amount_cents != req.amount_cents {
            return Err(AppError::Conflict("booking already charged with a different amount".into()));
        }
        return Ok((StatusCode::OK, Json(existing)));
    }

    // Simulated processor latency and declines.
    tokio::time::sleep(Duration::from_millis(rand::random_range(20..=s.max_latency_ms.max(21)))).await;
    // Test cards: tok_decline always fails, tok_approve always succeeds; the rest fail at DECLINE_RATE.
    let decline = if req.card_token == "tok_approve" {
        None
    } else if req.card_token == "tok_decline" {
        Some("card_declined")
    } else if rand::random::<f64>() < s.decline_rate {
        Some("insufficient_funds")
    } else {
        None
    };
    let status = if decline.is_some() { "declined" } else { "authorized" };

    // ON CONFLICT handles two concurrent first attempts: only one row wins, both callers see it.
    sqlx::query(
        "INSERT INTO payments (payment_id, booking_id, amount_cents, currency, status, decline_code)
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (booking_id) DO NOTHING",
    )
    .bind(new_payment_id())
    .bind(req.booking_id)
    .bind(req.amount_cents)
    .bind(req.currency.to_uppercase())
    .bind(status)
    .bind(decline)
    .execute(&s.db)
    .await?;
    metrics::counter!("payments_total", "status" => status).increment(1);
    let p = find(&s.db, req.booking_id).await?.ok_or_else(|| anyhow::anyhow!("payment vanished"))?;
    Ok((StatusCode::CREATED, Json(p)))
}

async fn find(db: &PgPool, booking_id: i64) -> AppResult<Option<Payment>> {
    Ok(sqlx::query_as::<_, Payment>(
        "SELECT payment_id, booking_id, amount_cents, currency, status, decline_code FROM payments WHERE booking_id = $1",
    )
    .bind(booking_id)
    .fetch_optional(db)
    .await?)
}

async fn by_booking(State(s): St, Path(booking_id): Path<i64>) -> AppResult<Json<Payment>> {
    find(&s.db, booking_id).await?.map(Json).ok_or_else(|| AppError::NotFound("payment".into()))
}

async fn refund(State(s): St, Path(payment_id): Path<String>) -> AppResult<Json<Payment>> {
    let p = sqlx::query_as::<_, Payment>(
        "UPDATE payments SET status = 'refunded', updated_at = now()
          WHERE payment_id = $1 AND status IN ('authorized', 'refunded')
      RETURNING payment_id, booking_id, amount_cents, currency, status, decline_code",
    )
    .bind(&payment_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::Unprocessable("payment not found or not refundable".into()))?;
    metrics::counter!("refunds_total").increment(1);
    Ok(Json(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_compare() {
        assert!(constant_eq("abc", "abc"));
        assert!(!constant_eq("abc", "abd"));
        assert!(!constant_eq("abc", "abcd"));
    }

    #[test]
    fn payment_ids_unique() {
        let ids: std::collections::HashSet<_> = (0..1000).map(|_| new_payment_id()).collect();
        assert_eq!(ids.len(), 1000);
        assert!(ids.iter().all(|i| i.starts_with("pay_") && i.len() == 28));
    }
}
