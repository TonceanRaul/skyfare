//! Worker: consumes booking events from NATS JetStream and updates the read models.
//!   inventory_changed  -> seat counts in the flight catalog (what search shows)
//!   booking_confirmed  -> the user_id-sharded "my bookings" index + confirmation "email"
//!   booking_cancelled  -> "my bookings" status + refund
//! Every handler is idempotent, because JetStream delivers at least once.
use std::sync::Arc;
use std::time::Duration;

use async_nats::jetstream::{self, AckKind};
use axum::Router;
use axum::routing::get;
use chrono::NaiveDate;
use common::config::{env_list, env_or, env_parse, env_required};
use common::events::Event;
use common::shard::{ShardMap, Shards};
use futures::StreamExt;
use sqlx::PgPool;

struct Ctx {
    catalog: PgPool,
    shards: Shards,
    http: reqwest::Client,
    payment_url: String,
    internal_token: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::telemetry::init("worker");
    let metrics = common::http::install_metrics();

    let catalog = common::db::connect(&env_required("CATALOG_URL")?, 10).await?;
    sqlx::migrate!("../../db/catalog").run(&catalog).await?;
    let urls = env_list("BOOKING_SHARD_URLS")?;
    let map = match std::env::var("SHARD_MAP") {
        Ok(s) if !s.trim().is_empty() => ShardMap::parse(&s, urls.len())?,
        _ => ShardMap::contiguous(urls.len()),
    };
    let mut pools = Vec::new();
    for url in &urls {
        // The booking service owns (and migrates) the shard schema.
        pools.push(common::db::connect(url, 10).await?);
    }
    let ctx = Arc::new(Ctx {
        catalog,
        shards: Shards::new(pools, map),
        http: reqwest::Client::builder().timeout(Duration::from_secs(5)).build()?,
        payment_url: env_or("PAYMENT_URL", "http://127.0.0.1:8084"),
        internal_token: env_required("INTERNAL_TOKEN")?,
    });

    tokio::spawn(partition_maintenance(ctx.catalog.clone()));

    // Small HTTP server for probes and /metrics.
    let health = common::http::with_common_layers(Router::new().route("/readyz", get(|| async { "ready" })), metrics);
    tokio::spawn(common::http::serve(health, env_parse("PORT", 8085)));

    consume(ctx, &env_or("NATS_URL", "nats://127.0.0.1:4222"), env_parse("CONCURRENCY", 32)).await
}

async fn consume(ctx: Arc<Ctx>, nats_url: &str, concurrency: usize) -> anyhow::Result<()> {
    let js = jetstream::new(async_nats::connect(nats_url).await?);
    // The booking service creates the stream; wait for it on a fresh install.
    let stream = loop {
        match js.get_stream(common::events::STREAM).await {
            Ok(s) => break s,
            Err(e) => {
                tracing::info!(error = %e, "waiting for stream");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    };
    // A durable pull consumer: all worker replicas share it, each message goes to one of them,
    // and the position survives restarts.
    let consumer = stream
        .get_or_create_consumer(
            "worker",
            jetstream::consumer::pull::Config {
                durable_name: Some("worker".into()),
                ack_policy: jetstream::consumer::AckPolicy::Explicit,
                ack_wait: Duration::from_secs(30),
                max_deliver: 20,
                max_ack_pending: 2000,
                ..Default::default()
            },
        )
        .await
        .map_err(|e| anyhow::anyhow!("consumer: {e}"))?;
    tracing::info!("consuming booking events");

    let messages = consumer.messages().await.map_err(|e| anyhow::anyhow!("messages: {e}"))?;
    let shutdown = common::http::shutdown_signal();
    let work = messages.for_each_concurrent(concurrency, |msg| {
        let ctx = ctx.clone();
        async move {
            let Ok(msg) = msg else { return };
            let started = std::time::Instant::now();
            let result = match serde_json::from_slice::<Event>(&msg.payload) {
                Ok(event) => handle(&ctx, &event).await.map(|_| event.kind()),
                Err(e) => {
                    // Poison message: retrying won't help. Terminate it (and alert, in real life).
                    tracing::error!(error = %e, subject = %msg.subject, "undecodable event");
                    let _ = msg.ack_with(AckKind::Term).await;
                    return;
                }
            };
            match result {
                Ok(kind) => {
                    let _ = msg.ack().await;
                    metrics::counter!("events_processed_total", "type" => kind).increment(1);
                    metrics::histogram!("event_handle_duration_seconds", "type" => kind)
                        .record(started.elapsed().as_secs_f64());
                }
                Err(e) => {
                    tracing::warn!(error = %e, subject = %msg.subject, "event failed, will retry");
                    metrics::counter!("events_failed_total").increment(1);
                    let _ = msg.ack_with(AckKind::Nak(Some(Duration::from_secs(2)))).await;
                }
            }
        }
    });
    tokio::select! {
        _ = work => {}
        _ = shutdown => tracing::info!("shutting down"),
    }
    Ok(())
}

fn departure_date_of(flight_id: i64) -> NaiveDate {
    NaiveDate::from_ymd_opt(2000, 1, 1).unwrap() + chrono::Duration::days(flight_id / 1_000_000)
}

async fn handle(ctx: &Ctx, event: &Event) -> anyhow::Result<()> {
    match event {
        Event::InventoryChanged { flight_id, cabin, available, version } => {
            // Apply only if newer than what we have: out-of-order or duplicate events are no-ops.
            let sql = if cabin == "business" {
                "UPDATE flights SET business_available = $3, business_version = $4
                  WHERE departure_date = $1 AND flight_id = $2 AND business_version < $4"
            } else {
                "UPDATE flights SET economy_available = $3, economy_version = $4
                  WHERE departure_date = $1 AND flight_id = $2 AND economy_version < $4"
            };
            sqlx::query(sql)
                .bind(departure_date_of(*flight_id))
                .bind(flight_id)
                .bind(available)
                .bind(version)
                .execute(&ctx.catalog)
                .await?;
        }
        Event::BookingConfirmed { booking_id, user_id, flight_id, cabin, seats, total_cents, created_at } => {
            let (vshard, _, pool) = ctx.shards.for_key(*user_id);
            sqlx::query(
                "INSERT INTO user_bookings (user_id, booking_id, vshard, flight_id, cabin, seats, total_cents, status, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, 'confirmed', $8)
                 ON CONFLICT (user_id, booking_id) DO NOTHING",
            )
            .bind(user_id)
            .bind(booking_id)
            .bind(vshard as i16)
            .bind(flight_id)
            .bind(cabin)
            .bind(seats)
            .bind(total_cents)
            .bind(created_at)
            .execute(pool)
            .await?;
            // A real system would call an email provider here (idempotently, keyed by booking_id).
            tracing::info!(booking_id, user_id, "confirmation email sent");
            metrics::counter!("notifications_sent_total", "kind" => "booking_confirmed").increment(1);
        }
        Event::BookingCancelled { booking_id, user_id, payment_id, .. } => {
            let (_, _, pool) = ctx.shards.for_key(*user_id);
            let n = sqlx::query("UPDATE user_bookings SET status = 'cancelled' WHERE user_id = $1 AND booking_id = $2")
                .bind(user_id)
                .bind(booking_id)
                .execute(pool)
                .await?
                .rows_affected();
            if n == 0 {
                // The confirmed event hasn't been processed yet; retry later so the order works out.
                anyhow::bail!("booking {booking_id} not in user index yet");
            }
            if let Some(pid) = payment_id {
                let r = ctx
                    .http
                    .post(format!("{}/v1/payments/{pid}/refund", ctx.payment_url.trim_end_matches('/')))
                    .header("x-internal-token", &ctx.internal_token)
                    .send()
                    .await?;
                anyhow::ensure!(r.status().is_success(), "refund failed: {}", r.status());
                metrics::counter!("refunds_requested_total").increment(1);
            }
            tracing::info!(booking_id, "cancellation processed");
        }
    }
    Ok(())
}

/// Keep monthly flight partitions 18 months ahead.
async fn partition_maintenance(catalog: PgPool) {
    loop {
        match sqlx::query_scalar::<_, i32>("SELECT ensure_flight_partitions(date_trunc('month', now())::date, 18)")
            .fetch_one(&catalog)
            .await
        {
            Ok(n) if n > 0 => tracing::info!(created = n, "created flight partitions"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "partition maintenance failed"),
        }
        tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    }
}
