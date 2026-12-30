//! Background jobs, one set per physical shard, running in every booking replica.
//! `FOR UPDATE SKIP LOCKED` lets several replicas share the work without blocking each other
//! or processing a row twice.
use std::sync::Arc;
use std::time::Duration;

use async_nats::jetstream::{self, Context};
use sqlx::PgPool;

use crate::AppState;
use crate::payment::Payment;

pub async fn ensure_stream(js: &Context) -> anyhow::Result<()> {
    js.get_or_create_stream(jetstream::stream::Config {
        name: common::events::STREAM.into(),
        subjects: vec![format!("{}.>", common::events::SUBJECT_PREFIX)],
        storage: jetstream::stream::StorageType::File,
        max_age: Duration::from_secs(7 * 24 * 3600),
        // Messages with the same Nats-Msg-Id within this window are dropped: this turns the
        // relay's at-least-once delivery into effectively-once.
        duplicate_window: Duration::from_secs(120),
        ..Default::default()
    })
    .await
    .map_err(|e| anyhow::anyhow!("create stream: {e}"))?;
    Ok(())
}

pub fn spawn_all(state: Arc<AppState>, js: Context) {
    for (shard, pool) in state.shards.pools.iter().enumerate() {
        tokio::spawn(outbox_relay(pool.clone(), shard, js.clone()));
        tokio::spawn(hold_sweeper(pool.clone(), shard));
        tokio::spawn(payment_reconciler(state.clone(), shard));
    }
}

/// Transactional outbox relay: publish pending events, then delete them, in one transaction.
/// If we crash after publishing but before committing, the events are published again;
/// JetStream's duplicate window (same Nats-Msg-Id) drops the copies.
async fn outbox_relay(pool: PgPool, shard: usize, js: Context) {
    loop {
        match relay_batch(&pool, shard, &js).await {
            Ok(n) if n >= 500 => continue, // backlog: keep draining
            Ok(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(e) => {
                tracing::warn!(shard, error = %e, "outbox relay failed");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn relay_batch(pool: &PgPool, shard: usize, js: &Context) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    let rows: Vec<(i64, String, serde_json::Value)> =
        sqlx::query_as("SELECT id, subject, payload FROM outbox ORDER BY id LIMIT 500 FOR UPDATE SKIP LOCKED")
            .fetch_all(&mut *tx)
            .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    // Send all, then wait for all acks: one network round trip per batch instead of per event.
    let mut acks = Vec::with_capacity(rows.len());
    for (id, subject, payload) in &rows {
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", format!("s{shard}-{id}").as_str());
        let ack = js
            .publish_with_headers(subject.clone(), headers, serde_json::to_vec(payload)?.into())
            .await
            .map_err(|e| anyhow::anyhow!("publish: {e}"))?;
        acks.push(ack);
    }
    for ack in acks {
        ack.await.map_err(|e| anyhow::anyhow!("ack: {e}"))?;
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    sqlx::query("DELETE FROM outbox WHERE id = ANY($1)").bind(&ids).execute(&mut *tx).await?;
    tx.commit().await?;
    metrics::counter!("outbox_published_total").increment(ids.len() as u64);
    Ok(ids.len())
}

/// Release seats of holds that expired without being booked. One statement: pick expired holds
/// (partial index holds_active_expiry), mark them, give the seats back, write events.
async fn hold_sweeper(pool: PgPool, shard: usize) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let res: Result<i64, _> = sqlx::query_scalar(
            "WITH expired AS (
                 SELECT hold_id FROM holds
                  WHERE status = 'active' AND expires_at < now()
                  ORDER BY expires_at LIMIT 1000
                  FOR UPDATE SKIP LOCKED
             ), upd AS (
                 UPDATE holds h SET status = 'expired' FROM expired e
                  WHERE h.hold_id = e.hold_id
              RETURNING h.flight_id, h.cabin, h.seats
             ), agg AS (
                 SELECT flight_id, cabin, sum(seats)::int AS seats FROM upd GROUP BY flight_id, cabin
             ), inv AS (
                 UPDATE flight_inventory i SET available = i.available + agg.seats, version = i.version + 1
                   FROM agg WHERE i.flight_id = agg.flight_id AND i.cabin = agg.cabin
              RETURNING i.flight_id, i.cabin, i.available, i.version
             ), ev AS (
                 INSERT INTO outbox (subject, payload)
                 SELECT 'booking.events.inventory_changed',
                        jsonb_build_object('type', 'inventory_changed', 'flight_id', flight_id, 'cabin', cabin,
                                           'available', available, 'version', version)
                   FROM inv
             )
             SELECT count(*) FROM upd",
        )
        .fetch_one(&pool)
        .await;
        match res {
            Ok(0) => {}
            Ok(n) => {
                metrics::counter!("holds_expired_total").increment(n as u64);
                tracing::info!(shard, expired = n, "released expired holds");
            }
            Err(e) => tracing::warn!(shard, error = %e, "hold sweeper failed"),
        }
    }
}

/// Bookings stuck in pending_payment (crash or timeout mid-saga): ask the payment service
/// what actually happened and finish the saga either way.
async fn payment_reconciler(state: Arc<AppState>, shard: usize) {
    let pool = state.shards.pools[shard].clone();
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let stale: Result<Vec<i64>, _> = sqlx::query_scalar(
            "SELECT booking_id FROM bookings
              WHERE status = 'pending_payment' AND updated_at < now() - interval '1 minute'
              ORDER BY updated_at LIMIT 100",
        )
        .fetch_all(&pool)
        .await;
        let Ok(stale) = stale else { continue };
        for booking_id in stale {
            let done = match state.payments.lookup(booking_id).await {
                Ok(Some(Payment { status, payment_id, .. })) if status == "authorized" => {
                    crate::api::confirm(&pool, booking_id, &payment_id).await.map(|_| "confirmed")
                }
                Ok(Some(_)) => crate::api::fail(&pool, booking_id, "declined").await.map(|_| "failed"),
                // The charge never reached the payment service (retries take < 20 s, we waited 60).
                Ok(None) => crate::api::fail(&pool, booking_id, "payment_never_received").await.map(|_| "failed"),
                Err(e) => {
                    tracing::warn!(booking_id, error = %e, "reconciler: payment service unavailable");
                    continue;
                }
            };
            match done {
                Ok(outcome) => {
                    metrics::counter!("bookings_reconciled_total", "outcome" => outcome).increment(1);
                    tracing::info!(booking_id, shard, outcome, "reconciled pending booking");
                }
                Err(e) => tracing::warn!(booking_id, error = %e, "reconcile failed"),
            }
        }
    }
}
