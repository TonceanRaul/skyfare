use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

/// Connect with retries: in Docker Compose and Kubernetes the database often starts after the service.
pub async fn connect(url: &str, max_connections: u32) -> anyhow::Result<PgPool> {
    let mut last_err = None;
    for attempt in 1..=30 {
        match PgPoolOptions::new()
            .max_connections(max_connections)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(5))
            .idle_timeout(Duration::from_secs(300))
            .connect(url)
            .await
        {
            Ok(pool) => return Ok(pool),
            Err(e) => {
                tracing::warn!(attempt, host = %redact(url), error = %e, "database not ready, retrying");
                last_err = Some(e);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    Err(anyhow::anyhow!("could not connect to {}: {:?}", redact(url), last_err))
}

/// `postgres://user:secret@host/db` -> `host/db` for logs.
pub fn redact(url: &str) -> String {
    url.rsplit_once('@').map(|(_, rest)| rest.to_string()).unwrap_or_else(|| "<db>".into())
}
