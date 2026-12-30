//! Cache-aside over Valkey/Redis. If the cache is down the service keeps working (slower),
//! because a cache must never be a single point of failure.
use redis::AsyncCommands;
use redis::aio::ConnectionManager;
use serde::Serialize;
use serde::de::DeserializeOwned;

pub struct Cache {
    conn: Option<ConnectionManager>,
    ttl_secs: u64,
}

impl Cache {
    pub async fn connect(url: &str, ttl_secs: u64) -> Self {
        let conn = match redis::Client::open(url) {
            Ok(c) => match c.get_connection_manager().await {
                Ok(m) => Some(m),
                Err(e) => {
                    tracing::warn!(error = %e, "cache unavailable, continuing without it");
                    None
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "bad REDIS_URL, continuing without cache");
                None
            }
        };
        Self { conn, ttl_secs }
    }

    pub async fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let mut conn = self.conn.clone()?;
        match conn.get::<_, Option<String>>(key).await {
            Ok(Some(v)) => {
                metrics::counter!("cache_requests_total", "result" => "hit").increment(1);
                serde_json::from_str(&v).ok()
            }
            Ok(None) => {
                metrics::counter!("cache_requests_total", "result" => "miss").increment(1);
                None
            }
            Err(e) => {
                metrics::counter!("cache_requests_total", "result" => "error").increment(1);
                tracing::debug!(error = %e, "cache get failed");
                None
            }
        }
    }

    pub async fn set<T: Serialize>(&self, key: &str, value: &T) {
        let Some(mut conn) = self.conn.clone() else { return };
        if let Ok(v) = serde_json::to_string(value) {
            // Short TTL: seat counts change constantly; 30 s of staleness is fine for *search*
            // because the booking service checks real availability when you hold seats.
            let _: Result<(), _> = conn.set_ex(key, v, self.ttl_secs).await;
        }
    }
}
