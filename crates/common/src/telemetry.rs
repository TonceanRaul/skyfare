use tracing_subscriber::{EnvFilter, fmt, prelude::*};

/// JSON logs to stdout (what Kubernetes log collectors expect); `LOG_FORMAT=pretty` for local dev.
pub fn init(service: &'static str) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,tower_http=info,async_nats=warn"));
    let registry = tracing_subscriber::registry().with(filter);
    if std::env::var("LOG_FORMAT").as_deref() == Ok("pretty") {
        registry.with(fmt::layer().compact()).init();
    } else {
        registry.with(fmt::layer().json().flatten_event(true).with_current_span(false)).init();
    }
    tracing::info!(service, version = env!("CARGO_PKG_VERSION"), "starting");
}
