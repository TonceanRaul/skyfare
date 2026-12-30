//! Search service: airport autocomplete, flight search, fare calendar, flight details.
//! Reads go to the catalog read replica; results are cached in Valkey/Redis (cache-aside).
mod cache;

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use common::config::{env_or, env_parse, env_required};
use common::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

struct AppState {
    db: PgPool,
    cache: cache::Cache,
}

type St = State<Arc<AppState>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::telemetry::init("search");
    let metrics = common::http::install_metrics();
    // Search only reads. Point CATALOG_READ_URL at a replica; it falls back to the primary.
    let url = std::env::var("CATALOG_READ_URL").or_else(|_| env_required("CATALOG_URL"))?;
    let db = common::db::connect(&url, env_parse("DB_MAX_CONNECTIONS", 30)).await?;
    let cache =
        cache::Cache::connect(&env_or("REDIS_URL", "redis://127.0.0.1:6379"), env_parse("CACHE_TTL_SECS", 30)).await;

    let state = Arc::new(AppState { db, cache });
    let app = Router::new()
        .route("/v1/airports", get(airports))
        .route("/v1/flights/search", get(search))
        .route("/v1/flights/calendar", get(calendar))
        .route("/v1/flights/{flight_id}", get(flight))
        .route("/readyz", get(ready))
        .with_state(state);
    common::http::serve(common::http::with_common_layers(app, metrics), env_parse("PORT", 8082)).await
}

async fn ready(State(s): St) -> AppResult<&'static str> {
    sqlx::query("SELECT 1").execute(&s.db).await?;
    Ok("ready")
}

// ---------------------------------------------------------------------------------------------
// Airports: prefix autocomplete
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct AirportQuery {
    q: String,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
struct Airport {
    iata: String,
    name: String,
    city: String,
    country: String,
}

/// The smallest string greater than every string starting with `prefix` ("lon" -> "loo").
fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        if let Some(next) = char::from_u32(last as u32 + 1) {
            chars.push(next);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

async fn airports(State(s): St, Query(q): Query<AirportQuery>) -> AppResult<Json<Vec<Airport>>> {
    let prefix = q.q.trim().to_lowercase();
    if prefix.is_empty() || prefix.len() > 40 {
        return Err(AppError::BadRequest("q must be 1-40 characters".into()));
    }
    let upper = prefix_upper_bound(&prefix).unwrap_or_else(|| "\u{10FFFF}".into());
    // `~>=~` / `~<~` are the operators of text_pattern_ops: a range scan on the
    // airports_city_prefix B-tree, with no LIKE-escaping problems for user input.
    let rows = sqlx::query_as::<_, Airport>(
        "(SELECT iata, name, city, country FROM airports WHERE iata = upper($1))
         UNION
         (SELECT iata, name, city, country FROM airports
           WHERE lower(city) ~>=~ $2 AND lower(city) ~<~ $3 ORDER BY lower(city) LIMIT 10)
         LIMIT 10",
    )
    .bind(&prefix)
    .bind(&prefix)
    .bind(&upper)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------------------------
// Flight search with keyset pagination
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct SearchQuery {
    from: String,
    to: String,
    date: NaiveDate,
    #[serde(default = "default_cabin")]
    cabin: String,
    #[serde(default = "one")]
    passengers: i32,
    #[serde(default = "default_limit")]
    limit: i64,
    cursor: Option<String>,
}

fn default_cabin() -> String {
    "economy".into()
}
fn one() -> i32 {
    1
}
fn default_limit() -> i64 {
    20
}

#[derive(Serialize, Deserialize, Clone, sqlx::FromRow)]
struct Flight {
    flight_id: i64,
    flight_no: String,
    origin: String,
    destination: String,
    departs_at: DateTime<Utc>,
    arrives_at: DateTime<Utc>,
    aircraft: String,
    economy_price_cents: i32,
    business_price_cents: i32,
    economy_available: i32,
    business_available: i32,
}

#[derive(Serialize, Deserialize)]
struct SearchResult {
    flights: Vec<Flight>,
    next_cursor: Option<String>,
}

fn iata(code: &str, field: &str) -> AppResult<String> {
    let c = code.trim().to_uppercase();
    if c.len() == 3 && c.chars().all(|ch| ch.is_ascii_uppercase()) {
        Ok(c)
    } else {
        Err(AppError::BadRequest(format!("{field} must be a 3-letter airport code")))
    }
}

/// Cursor = position of the last row returned: "<departs_at millis>_<flight_id>".
fn encode_cursor(f: &Flight) -> String {
    format!("{}_{}", f.departs_at.timestamp_millis(), f.flight_id)
}

fn decode_cursor(c: &str) -> AppResult<(DateTime<Utc>, i64)> {
    let bad = || AppError::BadRequest("invalid cursor".into());
    let (ms, id) = c.split_once('_').ok_or_else(bad)?;
    let ts = DateTime::from_timestamp_millis(ms.parse().map_err(|_| bad())?).ok_or_else(bad)?;
    Ok((ts, id.parse().map_err(|_| bad())?))
}

async fn search(State(s): St, Query(q): Query<SearchQuery>) -> AppResult<Json<SearchResult>> {
    let (from, to) = (iata(&q.from, "from")?, iata(&q.to, "to")?);
    if q.cabin != "economy" && q.cabin != "business" {
        return Err(AppError::BadRequest("cabin must be economy or business".into()));
    }
    if !(1..=9).contains(&q.passengers) {
        return Err(AppError::BadRequest("passengers must be 1-9".into()));
    }
    let limit = q.limit.clamp(1, 50);
    // Keyset pagination: "rows after (departs_at, flight_id)". Unlike OFFSET, page 500 costs the
    // same as page 1, because the B-tree seeks straight to the cursor position.
    let (after_ts, after_id) = match &q.cursor {
        Some(c) => decode_cursor(c)?,
        None => (DateTime::<Utc>::UNIX_EPOCH, 0), // Postgres rejects chrono's MIN_UTC (before 4713 BC)
    };

    let key = format!(
        "search:v1:{from}:{to}:{}:{}:{}:{limit}:{}",
        q.date,
        q.cabin,
        q.passengers,
        q.cursor.as_deref().unwrap_or("-")
    );
    if let Some(hit) = s.cache.get::<SearchResult>(&key).await {
        return Ok(Json(hit));
    }

    let flights = sqlx::query_as::<_, Flight>(
        "SELECT flight_id, flight_no, origin, destination, departs_at, arrives_at, aircraft,
                economy_price_cents, business_price_cents, economy_available, business_available
           FROM flights
          WHERE origin = $1 AND destination = $2 AND departure_date = $3
            AND (departs_at, flight_id) > ($4, $5)
            AND CASE WHEN $8 = 'business' THEN business_available ELSE economy_available END >= $6
          ORDER BY departs_at, flight_id
          LIMIT $7",
    )
    .bind(&from)
    .bind(&to)
    .bind(q.date)
    .bind(after_ts)
    .bind(after_id)
    .bind(q.passengers)
    .bind(limit)
    .bind(&q.cabin)
    .fetch_all(&s.db)
    .await?;
    let next_cursor = (flights.len() as i64 == limit).then(|| encode_cursor(flights.last().unwrap()));
    let result = SearchResult { flights, next_cursor };
    s.cache.set(&key, &result).await;
    Ok(Json(result))
}

// ---------------------------------------------------------------------------------------------
// Fare calendar: cheapest fare per day for a route
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct CalendarQuery {
    from: String,
    to: String,
    start: NaiveDate,
    #[serde(default = "week")]
    days: i64,
}

fn week() -> i64 {
    7
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
struct DayFare {
    date: NaiveDate,
    flights: i64,
    cheapest_economy_cents: Option<i32>,
}

async fn calendar(State(s): St, Query(q): Query<CalendarQuery>) -> AppResult<Json<Vec<DayFare>>> {
    let (from, to) = (iata(&q.from, "from")?, iata(&q.to, "to")?);
    let days = q.days.clamp(1, 31);
    let end = q.start + Duration::days(days);
    let key = format!("calendar:v1:{from}:{to}:{}:{days}", q.start);
    if let Some(hit) = s.cache.get::<Vec<DayFare>>(&key).await {
        return Ok(Json(hit));
    }
    // One index range scan per partition the date range touches (usually 1-2 months).
    let rows = sqlx::query_as::<_, DayFare>(
        "SELECT departure_date AS date, count(*) AS flights,
                min(economy_price_cents) FILTER (WHERE economy_available > 0) AS cheapest_economy_cents
           FROM flights
          WHERE origin = $1 AND destination = $2 AND departure_date >= $3 AND departure_date < $4
          GROUP BY departure_date ORDER BY departure_date",
    )
    .bind(&from)
    .bind(&to)
    .bind(q.start)
    .bind(end)
    .fetch_all(&s.db)
    .await?;
    s.cache.set(&key, &rows).await;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------------------------
// Flight details by id
// ---------------------------------------------------------------------------------------------

/// flight_id = days since 2000-01-01 * 1_000_000 + n  (see db/catalog/0001_catalog.sql)
fn departure_date_of(flight_id: i64) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(2000, 1, 1)?.checked_add_signed(Duration::days(flight_id / 1_000_000))
}

async fn flight(State(s): St, Path(flight_id): Path<i64>) -> AppResult<Json<Flight>> {
    let date = departure_date_of(flight_id).ok_or_else(|| AppError::NotFound("flight".into()))?;
    // Including departure_date lets the planner prune to one partition and use the primary key.
    sqlx::query_as::<_, Flight>(
        "SELECT flight_id, flight_no, origin, destination, departs_at, arrives_at, aircraft,
                economy_price_cents, business_price_cents, economy_available, business_available
           FROM flights WHERE departure_date = $1 AND flight_id = $2",
    )
    .bind(date)
    .bind(flight_id)
    .fetch_optional(&s.db)
    .await?
    .map(Json)
    .ok_or_else(|| AppError::NotFound("flight".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upper_bound() {
        assert_eq!(prefix_upper_bound("lon").as_deref(), Some("loo"));
        assert_eq!(prefix_upper_bound("a").as_deref(), Some("b"));
    }

    #[test]
    fn cursor_roundtrip() {
        let ts = DateTime::from_timestamp_millis(1_800_000_000_123).unwrap();
        let (t, id) = decode_cursor(&format!("{}_{}", ts.timestamp_millis(), 42)).unwrap();
        assert_eq!((t, id), (ts, 42));
        assert!(decode_cursor("garbage").is_err());
    }

    #[test]
    fn flight_id_date() {
        let d = NaiveDate::from_ymd_opt(2027, 3, 14).unwrap();
        let days = (d - NaiveDate::from_ymd_opt(2000, 1, 1).unwrap()).num_days();
        assert_eq!(departure_date_of(days * 1_000_000 + 517), Some(d));
    }

    #[test]
    fn iata_validation() {
        assert_eq!(iata(" lhr ", "from").unwrap(), "LHR");
        assert!(iata("LH", "from").is_err());
        assert!(iata("L1R", "from").is_err());
    }
}
