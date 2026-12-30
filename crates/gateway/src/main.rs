//! API gateway: the only public entry point.
//!   /api/v1/...  -> proxied to identity / search / booking (payment is never exposed)
//!   /            -> the static web UI
//! Adds request IDs and per-user / per-IP rate limiting (Valkey/Redis, fails open).
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use common::config::{env_or, env_parse};
use redis::aio::ConnectionManager;
use tower_http::services::{ServeDir, ServeFile};

struct AppState {
    http: reqwest::Client,
    identity: String,
    search: String,
    booking: String,
    redis: Option<ConnectionManager>,
    limit_per_min: u64,
    /// Load balancers in front of us that append to X-Forwarded-For (0 = clients connect directly).
    trusted_hops: usize,
}

type St = State<Arc<AppState>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::telemetry::init("gateway");
    let metrics = common::http::install_metrics();
    // Only needed to read the user id for rate limiting; services verify tokens themselves.
    common::auth::init(&common::config::env_required("JWT_SECRET")?)?;

    let redis = match redis::Client::open(env_or("REDIS_URL", "redis://127.0.0.1:6379")) {
        Ok(c) => c
            .get_connection_manager()
            .await
            .map_err(|e| tracing::warn!(error = %e, "rate limiting disabled: no redis"))
            .ok(),
        Err(_) => None,
    };
    let state = Arc::new(AppState {
        http: reqwest::Client::builder().timeout(Duration::from_secs(15)).pool_max_idle_per_host(256).build()?,
        identity: env_or("IDENTITY_URL", "http://127.0.0.1:8081"),
        search: env_or("SEARCH_URL", "http://127.0.0.1:8082"),
        booking: env_or("BOOKING_URL", "http://127.0.0.1:8083"),
        redis,
        limit_per_min: env_parse("RATE_LIMIT_PER_MIN", 600),
        trusted_hops: env_parse("TRUSTED_PROXY_HOPS", 0),
    });

    let web = env_or("WEB_DIR", "web");
    let app = Router::new()
        .route("/api/{*rest}", any(proxy))
        .route("/readyz", get(|| async { "ready" }))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(state)
        .fallback_service(ServeDir::new(&web).fallback(ServeFile::new(format!("{web}/index.html"))));
    let app = common::http::with_common_layers(app, metrics);
    let port: u16 = env_parse("PORT", 8080);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(common::http::shutdown_signal())
        .await?;
    Ok(())
}

/// Which service owns a path (after stripping `/api`). None = not exposed.
fn route_for<'a>(s: &'a AppState, path: &str) -> Option<&'a str> {
    let p = path.trim_start_matches('/');
    let starts = |prefix: &str| p == prefix || p.starts_with(&format!("{prefix}/"));
    if starts("v1/auth") || starts("v1/users") {
        Some(&s.identity)
    } else if starts("v1/airports") || starts("v1/flights") {
        Some(&s.search)
    } else if starts("v1/holds") || starts("v1/bookings") || starts("v1/me") {
        Some(&s.booking)
    } else {
        None
    }
}

/// Headers that describe one TCP hop and must not be forwarded (RFC 9110 section 7.6.1).
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
];

fn client_key(headers: &HeaderMap, peer: SocketAddr, trusted_hops: usize) -> String {
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    if let Some(claims) = token.and_then(|t| common::auth::verify(t).ok()) {
        return format!("u:{}", claims.sub);
    }
    // Clients can send any X-Forwarded-For they like; proxies append to it. So only the last
    // `trusted_hops` entries can be believed. Trusting the first one would let anyone dodge the
    // rate limit by inventing a new IP per request.
    let forwarded =
        headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(",");
    let ip = match trusted_hops {
        0 => None,
        n => forwarded.rsplit(',').nth(n - 1).map(str::trim).filter(|s| !s.is_empty()).map(String::from),
    }
    .unwrap_or_else(|| peer.ip().to_string());
    format!("ip:{ip}")
}

/// Fixed-window counter per client per minute: one INCR (+EXPIRE on the first hit).
async fn rate_limited(s: &AppState, key: &str) -> bool {
    if s.limit_per_min == 0 {
        return false;
    }
    let Some(mut conn) = s.redis.clone() else { return false };
    let window = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 60;
    let k = format!("rl:{key}:{window}");
    let res: redis::RedisResult<(u64,)> =
        redis::pipe().atomic().incr(&k, 1).expire(&k, 61).ignore().query_async(&mut conn).await;
    match res {
        Ok((n,)) => n > s.limit_per_min,
        Err(_) => false, // fail open: an outage of the limiter must not take the API down
    }
}

async fn proxy(State(s): St, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let path = parts.uri.path().trim_start_matches("/api").to_string();
    let Some(base) = route_for(&s, &path) else {
        return (StatusCode::NOT_FOUND, Json(serde_json::json!({"error": "not_found", "message": "no such API"})))
            .into_response();
    };
    if rate_limited(&s, &client_key(&parts.headers, peer, s.trusted_hops)).await {
        metrics::counter!("gateway_rate_limited_total").increment(1);
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "60")],
            Json(serde_json::json!({"error": "rate_limited"})),
        )
            .into_response();
    }
    let body: Bytes = match axum::body::to_bytes(body, 256 * 1024).await {
        Ok(b) => b,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    forward(&s, base, &path, parts.uri, parts.method, parts.headers, peer, body).await
}

#[allow(clippy::too_many_arguments)]
async fn forward(
    s: &AppState,
    base: &str,
    path: &str,
    uri: Uri,
    method: Method,
    headers: HeaderMap,
    peer: SocketAddr,
    body: Bytes,
) -> Response {
    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    let url = format!("{}{path}{query}", base.trim_end_matches('/'));

    let mut out = reqwest::header::HeaderMap::new();
    for (name, value) in headers.iter() {
        if !HOP_BY_HOP.contains(&name.as_str()) {
            out.append(name.clone(), value.clone());
        }
    }
    let request_id = headers
        .get("x-request-id")
        .cloned()
        .unwrap_or_else(|| HeaderValue::from_str(&format!("{:016x}", rand::random::<u64>())).unwrap());
    out.insert(HeaderName::from_static("x-request-id"), request_id.clone());
    let xff = match headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        Some(prev) => format!("{prev}, {}", peer.ip()),
        None => peer.ip().to_string(),
    };
    if let Ok(v) = HeaderValue::from_str(&xff) {
        out.insert(HeaderName::from_static("x-forwarded-for"), v);
    }

    match s.http.request(method, &url).headers(out).body(body).send().await {
        Ok(resp) => {
            let status = resp.status();
            let mut builder = Response::builder().status(status);
            for (name, value) in resp.headers() {
                if !HOP_BY_HOP.contains(&name.as_str()) && name != "content-length" {
                    builder = builder.header(name, value);
                }
            }
            builder = builder.header("x-request-id", request_id);
            let bytes = resp.bytes().await.unwrap_or_default();
            builder.body(axum::body::Body::from(bytes)).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Err(e) => {
            tracing::warn!(url = %url, error = %e, "upstream failed");
            let status = if e.is_timeout() { StatusCode::GATEWAY_TIMEOUT } else { StatusCode::BAD_GATEWAY };
            (status, Json(serde_json::json!({"error": "upstream_unavailable"}))).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        AppState {
            http: reqwest::Client::new(),
            identity: "I".into(),
            search: "S".into(),
            booking: "B".into(),
            redis: None,
            limit_per_min: 10,
            trusted_hops: 0,
        }
    }

    #[test]
    fn routing() {
        let s = state();
        assert_eq!(route_for(&s, "/v1/auth/login"), Some("I"));
        assert_eq!(route_for(&s, "/v1/flights/search"), Some("S"));
        assert_eq!(route_for(&s, "/v1/bookings/12"), Some("B"));
        assert_eq!(route_for(&s, "/v1/me/bookings"), Some("B"));
        assert_eq!(route_for(&s, "/v1/payments"), None, "payment must never be public");
        assert_eq!(route_for(&s, "/v1/flightsX"), None);
    }

    #[test]
    fn client_key_ignores_spoofed_forwarded_ip() {
        let peer: SocketAddr = "10.0.0.9:5000".parse().unwrap();
        let mut h = HeaderMap::new();
        // The client sent "1.2.3.4"; the load balancer appended the address it really saw.
        h.insert("x-forwarded-for", HeaderValue::from_static("1.2.3.4, 203.0.113.7"));
        assert_eq!(client_key(&h, peer, 1), "ip:203.0.113.7");
        assert_eq!(client_key(&h, peer, 0), "ip:10.0.0.9", "no proxy configured: header is untrusted");
        assert_eq!(client_key(&HeaderMap::new(), peer, 1), "ip:10.0.0.9");
    }
}
