//! Bulk data generator. `seed --scale small|medium|large [--force]`
//!
//! Streams rows with PostgreSQL COPY (10-100x faster than INSERTs) into the catalog, every
//! booking shard and the identity database. Booking rows go to the shard of their flight;
//! the "my bookings" index rows go to the shard of their user, exactly like the live services.
mod airports;

use std::fmt::Write as _;
use std::time::Instant;

use argon2::Argon2;
use argon2::password_hash::PasswordHasher;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use common::config::{env_list, env_required};
use common::shard::{ShardMap, Shards};
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use sqlx::pool::PoolConnection;
use sqlx::postgres::PgCopyIn;
use sqlx::postgres::PgPoolCopyExt;
use sqlx::{AssertSqlSafe, PgPool, Postgres};

use airports::{AIRPORTS, HUBS, distance_km};

struct Scale {
    name: &'static str,
    days_back: i64,
    days_ahead: i64,
    routes: usize,
    users: i64,
}

const SCALES: &[Scale] = &[
    Scale { name: "tiny", days_back: 3, days_ahead: 14, routes: 80, users: 5_000 },
    Scale { name: "small", days_back: 14, days_ahead: 45, routes: 400, users: 200_000 },
    Scale { name: "medium", days_back: 30, days_ahead: 120, routes: 1_500, users: 1_000_000 },
    Scale { name: "large", days_back: 60, days_ahead: 365, routes: 3_000, users: 5_000_000 },
];

const AIRCRAFT: &[(&str, i32, i32, f64)] = &[
    // (type, economy seats, business seats, max range km)
    ("A220-300", 130, 8, 3_000.0),
    ("A320neo", 168, 12, 4_500.0),
    ("B737-8", 162, 12, 4_500.0),
    ("A321neo", 196, 16, 6_000.0),
    ("B787-9", 246, 28, 13_000.0),
    ("A350-900", 283, 36, 15_000.0),
];

const FIRST: &[&str] = &[
    "Alex", "Maria", "Andrei", "Elena", "Sam", "Ioana", "Chris", "Ana", "Mihai", "Sofia", "David", "Laura", "Radu",
    "Emma", "Luca", "Noah", "Mia", "Vlad", "Irina", "Tom", "Sara", "Dan", "Eva", "Paul",
];
const LAST: &[&str] = &[
    "Popescu", "Smith", "Ionescu", "Garcia", "Muller", "Rossi", "Dubois", "Novak", "Silva", "Kowalski", "Jansen",
    "Nagy", "Petrov", "Lopez", "Fischer", "Costa", "Marin", "Stan", "Brown", "Weber",
];

/// A COPY stream with a write buffer.
struct Sink {
    copy: PgCopyIn<PoolConnection<Postgres>>,
    buf: String,
    rows: u64,
}

impl Sink {
    async fn open(pool: &PgPool, table_and_cols: &str) -> anyhow::Result<Self> {
        let copy = pool.copy_in_raw(&format!("COPY {table_and_cols} FROM STDIN WITH (FORMAT csv)")).await?;
        Ok(Self { copy, buf: String::with_capacity(1 << 21), rows: 0 })
    }

    async fn line(&mut self, f: impl FnOnce(&mut String)) -> anyhow::Result<()> {
        f(&mut self.buf);
        self.buf.push('\n');
        self.rows += 1;
        if self.buf.len() > 1 << 20 {
            self.copy.send(std::mem::take(&mut self.buf).into_bytes()).await?;
            self.buf.reserve(1 << 21);
        }
        Ok(())
    }

    async fn finish(mut self) -> anyhow::Result<u64> {
        if !self.buf.is_empty() {
            self.copy.send(std::mem::take(&mut self.buf).into_bytes()).await?;
        }
        self.copy.finish().await?;
        Ok(self.rows)
    }
}

/// CSV-quote a field (doubles embedded quotes).
fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn ts(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M:%S%.3f+00").to_string()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::telemetry::init("seed");
    let args: Vec<String> = std::env::args().collect();
    let scale_name =
        args.iter().position(|a| a == "--scale").and_then(|i| args.get(i + 1)).map(String::as_str).unwrap_or("small");
    let force = args.iter().any(|a| a == "--force");
    let scale =
        SCALES.iter().find(|s| s.name == scale_name).ok_or_else(|| anyhow::anyhow!("unknown scale {scale_name}"))?;
    let t0 = Instant::now();

    // --- connect + migrate everything ---------------------------------------------------------
    let catalog = common::db::connect(&env_required("CATALOG_URL")?, 4).await?;
    sqlx::migrate!("../../db/catalog").run(&catalog).await?;
    let identity = common::db::connect(&env_required("IDENTITY_DB_URL")?, 4).await?;
    sqlx::migrate!("../../db/identity").run(&identity).await?;
    let urls = env_list("BOOKING_SHARD_URLS")?;
    let mut pools = Vec::new();
    for (i, url) in urls.iter().enumerate() {
        let p = common::db::connect(url, 8).await?;
        sqlx::migrate!("../../db/booking").run(&p).await?;
        let ddl = format!("CREATE SEQUENCE IF NOT EXISTS global_id_seq START WITH {}", common::ids::sequence_start(i));
        sqlx::query(AssertSqlSafe(ddl)).execute(&p).await?;
        pools.push(p);
    }
    let map = match std::env::var("SHARD_MAP") {
        Ok(s) if !s.trim().is_empty() => ShardMap::parse(&s, urls.len())?,
        _ => ShardMap::contiguous(urls.len()),
    };
    let shards = Shards::new(pools, map);

    // Flights are committed last, so they mark a complete seed. Airports without flights mean an
    // earlier run was interrupted: wipe the leftovers and start again.
    let (complete, started): (bool, bool) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM flights), EXISTS (SELECT 1 FROM airports)")
            .fetch_one(&catalog)
            .await?;
    if complete && !force {
        println!("already seeded. Use --force to wipe and reseed.");
        return Ok(());
    }
    if force || started {
        println!("wiping existing data ...");
        sqlx::query("TRUNCATE flights, airports CASCADE").execute(&catalog).await?;
        sqlx::query("TRUNCATE users, user_emails").execute(&identity).await?;
        for p in &shards.pools {
            sqlx::query("TRUNCATE flight_inventory, holds, bookings, user_bookings, outbox").execute(p).await?;
        }
    }

    let mut rng = SmallRng::seed_from_u64(20_270_101);
    let today = Utc::now().date_naive();
    let first_day = today - Duration::days(scale.days_back);
    let last_day = today + Duration::days(scale.days_ahead);
    sqlx::query("SELECT ensure_flight_partitions($1, $2)")
        .bind(first_day)
        .bind(((scale.days_back + scale.days_ahead) / 28 + 3) as i32)
        .execute(&catalog)
        .await?;

    // --- airports -----------------------------------------------------------------------------
    for a in AIRPORTS {
        sqlx::query("INSERT INTO airports VALUES ($1,$2,$3,$4,$5,$6,$7)")
            .bind(a.iata)
            .bind(a.name)
            .bind(a.city)
            .bind(a.country)
            .bind(a.lat)
            .bind(a.lon)
            .bind(a.tz)
            .execute(&catalog)
            .await?;
    }

    // --- users --------------------------------------------------------------------------------
    // Every seeded user's password is "password123" (one hash, computed once: Argon2 is slow on purpose).
    let hash = Argon2::default().hash_password(b"password123").map_err(|e| anyhow::anyhow!("{e}"))?.to_string();
    let mut users = Sink::open(&identity, "users (user_id, email, full_name, password_hash, created_at)").await?;
    let mut emails = Sink::open(&identity, "user_emails (email, user_id)").await?;
    let created = ts(Utc::now() - Duration::days(400));
    for id in 1..=scale.users {
        let name = format!("{} {}", FIRST[rng.random_range(0..FIRST.len())], LAST[rng.random_range(0..LAST.len())]);
        users
            .line(|b| {
                let _ = write!(b, "{id},user{id}@example.com,{},{},{created}", q(&name), q(&hash));
            })
            .await?;
        emails
            .line(|b| {
                let _ = write!(b, "user{id}@example.com,{id}");
            })
            .await?;
    }
    let n_users = users.finish().await?;
    emails.finish().await?;
    sqlx::query("SELECT setval('users_id_seq', $1)").bind(scale.users).execute(&identity).await?;
    println!("users: {n_users} ({:.0?})", t0.elapsed());

    // --- routes -------------------------------------------------------------------------------
    // Hub-and-spoke: every hub connects to every other airport (if in range); then random
    // spoke-to-spoke routes until we reach the target. Each route gets 1-4 daily frequencies.
    let mut routes: Vec<(usize, usize, u32)> = Vec::new();
    let max_range = AIRCRAFT.iter().map(|a| a.3).fold(0.0, f64::max);
    for (h, hub) in AIRPORTS.iter().enumerate().take(HUBS) {
        for (o, other) in AIRPORTS.iter().enumerate() {
            if o != h && distance_km(hub, other) < max_range {
                routes.push((h, o, if o < HUBS { 4 } else { 2 }));
            }
        }
    }
    while routes.len() < scale.routes {
        let (a, b) = (rng.random_range(HUBS..AIRPORTS.len()), rng.random_range(HUBS..AIRPORTS.len()));
        let d = distance_km(&AIRPORTS[a], &AIRPORTS[b]);
        if a != b && d > 200.0 && d < 4_500.0 && !routes.iter().any(|r| r.0 == a && r.1 == b) {
            routes.push((a, b, 1));
        }
    }
    routes.truncate(scale.routes.max(routes.len().min(scale.routes)));
    println!("routes: {}", routes.len());

    // --- flights, inventory, bookings ----------------------------------------------------------
    let mut flights = Sink::open(
        &catalog,
        "flights (flight_id, departure_date, flight_no, origin, destination, departs_at, arrives_at, aircraft, \
         economy_price_cents, business_price_cents, economy_available, business_available)",
    )
    .await?;
    let mut inventory = Vec::new();
    let mut bookings = Vec::new();
    let mut user_bookings = Vec::new();
    for p in &shards.pools {
        inventory.push(
            Sink::open(p, "flight_inventory (flight_id, cabin, vshard, capacity, available, price_cents, departs_at)")
                .await?,
        );
        bookings.push(Sink::open(p,
            "bookings (booking_id, vshard, user_id, flight_id, cabin, seats, total_cents, status, payment_id, passengers, created_at, updated_at)").await?);
        user_bookings.push(
            Sink::open(
                p,
                "user_bookings (user_id, booking_id, vshard, flight_id, cabin, seats, total_cents, status, created_at)",
            )
            .await?,
        );
    }
    // Per-physical-shard ID counters, in the same disjoint ranges the live sequence uses.
    let mut next_seq: Vec<i64> = (0..shards.pools.len()).map(common::ids::sequence_start).collect();
    let epoch = NaiveDate::from_ymd_opt(2000, 1, 1).unwrap();
    let now = Utc::now();
    let mut n_bookings = 0u64;

    let mut day = first_day;
    while day <= last_day {
        let day_no = (day - epoch).num_days();
        let mut n_on_day = 0i64;
        for (ri, &(o, d, freq)) in routes.iter().enumerate() {
            let (oa, da) = (&AIRPORTS[o], &AIRPORTS[d]);
            let km = distance_km(oa, da);
            let (ac, eco_cap, biz_cap, _) =
                *AIRCRAFT.iter().find(|a| a.3 >= km * 1.1).unwrap_or(&AIRCRAFT[AIRCRAFT.len() - 1]);
            let minutes = (km / 800.0 * 60.0 + 35.0) as i64;
            for slot in 0..freq {
                n_on_day += 1;
                let flight_id = day_no * 1_000_000 + n_on_day;
                let hour = 6 + (slot as i64 * 16 / freq as i64) + (ri as i64 % 3);
                let departs =
                    day.and_hms_opt(hour as u32, ((ri * 7 + slot as usize * 13) % 60) as u32, 0).unwrap().and_utc();
                let arrives = departs + Duration::minutes(minutes);
                let base = 3_000.0 + km * 9.0; // cents
                let eco_price = (base * rng.random_range(0.8..1.25)) as i32;
                let biz_price = (eco_price as f64 * rng.random_range(3.0..4.5)) as i32;

                // Load factor: departed flights are nearly full; future ones fill up as departure nears.
                let days_ahead = (day - today).num_days() as f64;
                let lf = if days_ahead < 0.0 {
                    rng.random_range(0.75..0.97)
                } else {
                    (0.88 * (-days_ahead / 50.0).exp() + rng.random_range(0.02..0.12)).min(0.97)
                };
                let (vshard, phys, _) = shards.for_key(flight_id);
                let mut avail = [eco_cap, biz_cap];
                for (ci, (cabin, cap, price)) in
                    [("economy", eco_cap, eco_price), ("business", biz_cap, biz_price)].into_iter().enumerate()
                {
                    let target = (cap as f64 * lf * if ci == 1 { 0.6 } else { 1.0 }) as i32;
                    let mut booked = 0;
                    while booked < target {
                        let seats = match rng.random_range(0..100) {
                            0..55 => 1,
                            55..85 => 2,
                            85..93 => 3,
                            _ => 4,
                        }
                        .min(target - booked);
                        let cancelled = rng.random_range(0..100) < 4;
                        if !cancelled {
                            booked += seats;
                        }
                        let user_id = rng.random_range(1..=scale.users);
                        let seq = next_seq[phys];
                        next_seq[phys] += 1;
                        let booking_id = common::ids::compose(seq, vshard);
                        let lead = rng.random_range(1..90);
                        let created = (departs - Duration::days(lead) - Duration::minutes(rng.random_range(0..1440)))
                            .min(now - Duration::minutes(5));
                        let status = if cancelled { "cancelled" } else { "confirmed" };
                        let mut pax = String::from("[");
                        for i in 0..seats {
                            if i > 0 {
                                pax.push(',');
                            }
                            let _ = write!(
                                pax,
                                "{{\"full_name\":\"{} {}\"}}",
                                FIRST[rng.random_range(0..FIRST.len())],
                                LAST[rng.random_range(0..LAST.len())]
                            );
                        }
                        pax.push(']');
                        let total = price as i64 * seats as i64;
                        let c = ts(created);
                        bookings[phys].line(|b| { let _ = write!(b, "{booking_id},{vshard},{user_id},{flight_id},{cabin},{seats},{total},{status},pay_seed_{booking_id},{},{c},{c}", q(&pax)); }).await?;
                        let (uv, uphys, _) = shards.for_key(user_id);
                        user_bookings[uphys]
                            .line(|b| {
                                let _ = write!(
                                    b,
                                    "{user_id},{booking_id},{uv},{flight_id},{cabin},{seats},{total},{status},{c}"
                                );
                            })
                            .await?;
                        n_bookings += 1;
                    }
                    avail[ci] = cap - booked;
                    inventory[phys]
                        .line(|b| {
                            let _ = write!(
                                b,
                                "{flight_id},{cabin},{vshard},{cap},{},{price},{}",
                                cap - booked,
                                ts(departs)
                            );
                        })
                        .await?;
                }
                flights
                    .line(|b| {
                        let _ = write!(
                            b,
                            "{flight_id},{day},ZZ{},{},{},{},{},{ac},{eco_price},{biz_price},{},{}",
                            100 + ri * 4 + slot as usize,
                            oa.iata,
                            da.iata,
                            ts(departs),
                            ts(arrives),
                            avail[0],
                            avail[1]
                        );
                    })
                    .await?;
            }
        }
        if (day - first_day).num_days() % 10 == 0 {
            println!("  {day}: {} flights, {n_bookings} bookings so far ({:.0?})", flights.rows, t0.elapsed());
        }
        day += Duration::days(1);
    }
    for s in inventory {
        s.finish().await?;
    }
    for s in bookings {
        s.finish().await?;
    }
    for s in user_bookings {
        s.finish().await?;
    }

    // Move each shard's live ID sequence past the IDs we generated.
    for (i, p) in shards.pools.iter().enumerate() {
        sqlx::query("SELECT setval('global_id_seq', $1)").bind(next_seq[i]).execute(p).await?;
    }
    let n_flights = flights.finish().await?; // last: marks the seed as complete
    // Fresh statistics, or the planner guesses row counts and may pick bad plans.
    println!("analyzing ...");
    sqlx::query("ANALYZE").execute(&catalog).await?;
    sqlx::query("ANALYZE").execute(&identity).await?;
    for p in &shards.pools {
        sqlx::query("ANALYZE").execute(p).await?;
    }
    println!(
        "done in {:.1?}: {n_users} users, {} routes, {n_flights} flights ({first_day}..{last_day}), {n_bookings} bookings over {} shards",
        t0.elapsed(),
        routes.len(),
        shards.pools.len()
    );
    Ok(())
}
