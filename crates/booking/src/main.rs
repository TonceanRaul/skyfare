//! Booking service: seat holds, bookings (a payment saga) and cancellations over sharded Postgres.
//!
//! Inventory, holds and bookings are sharded by flight_id (all writes of one booking hit one
//! shard, so they are plain ACID transactions). "My bookings" is a second index sharded by
//! user_id, kept up to date by the worker from events.
mod api;
mod payment;
mod tasks;

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use common::config::{env_list, env_or, env_parse, env_required};
use common::shard::{ShardMap, Shards};
use sqlx::AssertSqlSafe;

pub struct AppState {
    pub shards: Shards,
    pub payments: payment::Client,
    pub hold_ttl_secs: i64,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::telemetry::init("booking");
    let metrics = common::http::install_metrics();
    common::auth::init(&env_required("JWT_SECRET")?)?;

    let shards = connect_shards().await?;
    let payments =
        payment::Client::new(env_or("PAYMENT_URL", "http://127.0.0.1:8084"), env_required("INTERNAL_TOKEN")?);
    let state = Arc::new(AppState { shards, payments, hold_ttl_secs: env_parse("HOLD_TTL_SECS", 600) });

    // Background jobs run in every replica; FOR UPDATE SKIP LOCKED makes them cooperate safely.
    let nats = async_nats::connect(env_or("NATS_URL", "nats://127.0.0.1:4222")).await?;
    let js = async_nats::jetstream::new(nats);
    tasks::ensure_stream(&js).await?;
    tasks::spawn_all(state.clone(), js);

    let app = Router::new()
        .route("/v1/holds", post(api::create_hold))
        .route("/v1/bookings", post(api::create_booking))
        .route("/v1/bookings/{booking_id}", get(api::get_booking).delete(api::cancel_booking))
        .route("/v1/me/bookings", get(api::my_bookings))
        .route("/readyz", get(api::ready))
        .with_state(state);
    common::http::serve(common::http::with_common_layers(app, metrics), env_parse("PORT", 8083)).await
}

/// Connect to every physical shard, migrate it, and create its ID sequence.
/// The order of BOOKING_SHARD_URLS defines the physical index: only ever append to it.
async fn connect_shards() -> anyhow::Result<Shards> {
    let urls = env_list("BOOKING_SHARD_URLS")?;
    let map = match std::env::var("SHARD_MAP") {
        Ok(spec) if !spec.trim().is_empty() => ShardMap::parse(&spec, urls.len())?,
        _ => ShardMap::contiguous(urls.len()),
    };
    let max = env_parse("DB_MAX_CONNECTIONS", 20);
    let mut pools = Vec::with_capacity(urls.len());
    for (i, url) in urls.iter().enumerate() {
        let pool = common::db::connect(url, max).await?;
        sqlx::migrate!("../../db/booking").run(&pool).await?;
        // A number we generate, not user input, so asserting it safe is correct here.
        let ddl = format!("CREATE SEQUENCE IF NOT EXISTS global_id_seq START WITH {}", common::ids::sequence_start(i));
        sqlx::query(AssertSqlSafe(ddl)).execute(&pool).await?;
        tracing::info!(shard = i, host = %common::db::redact(url), vshards = map.vshards_on(i).len(), "shard ready");
        pools.push(pool);
    }
    Ok(Shards::new(pools, map))
}
