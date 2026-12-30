# Database design

Measured on one laptop with PostgreSQL 18, the `small` seed (58,800 flights, 4.68M bookings, 200,000 users) and warm
caches. Raw output: [db-lab-results.txt](db-lab-results.txt); reproduce it with `scripts/db-lab.sh`.

## Results

| Technique | With | Without |
|---|---|---|
| Composite B-tree for flight search | 0.046 ms | 1.70 ms, scanning one month's partition |
| Keyset pagination at row 100,000 | 0.047 ms | 12.99 ms with `OFFSET` |
| BRIN index on `created_at` | 32 kB | 19 MB as a B-tree |

The BRIN size is real, but it only speeds up queries when rows are stored in time order. The seed writes them in flight
order (correlation 0.52), so don't read this as a speed result.

## Sharding

Bookings are sharded by **flight**, because a sale must check and change one flight's seats in one transaction. No
purchase ever needs a distributed transaction.

- A flight ID hashes (SplitMix64) to one of 256 **virtual shards**, and a map assigns those to physical databases.
- Hold and booking IDs contain their virtual shard, so looking one up goes straight to the right database.
- "My bookings" is a question about a **user**, which would have to ask every shard. A second table, sharded by user and
  filled from events, answers it from one.

With two databases, the 4.68M bookings split 2,342,511 to 2,336,767.

## Partitioning

- **flights** by month: a search with a date reads one partition, and old months can be dropped instantly. The worker
  creates partitions 18 months ahead.
- **users** by hash into 8. Email uniqueness can't be enforced across partitions, so a small `user_emails` table does it.

## Indexes worth a look

| Index | Why |
|---|---|
| `flights (origin, destination, departure_date, departs_at, flight_id)` | Equality columns first, then the sort order, so no sort is needed |
| `holds (expires_at) WHERE status = 'active'` | The sweeper only needs active holds, a tiny part of the table |
| `lower(city) text_pattern_ops` | Prefix search for airport autocomplete |
| `bookings UNIQUE (user_id, idempotency_key)` | Correctness, not speed: makes retries safe |

## Growing from 2 to 4 shards

This is the intended procedure. The routing is unit-tested, but the move itself **has not been rehearsed**.

1. Create the new databases and append them to `BOOKING_SHARD_URLS`, with `SHARD_MAP` still pointing to the old ones.
2. Copy the rows of the moving virtual shards (every table has a `vshard` column) with logical replication and a row filter.
3. Stop writes to those virtual shards, let replication catch up, and compare counts.
4. Change `SHARD_MAP`, roll out `booking` and `worker`, run `scripts/verify-inventory.sh`, then delete the old copies.

Only half of the data moves. Each database hands out IDs from its own range, so IDs never collide.
