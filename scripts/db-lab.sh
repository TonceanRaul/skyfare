#!/usr/bin/env bash
# Database lab: measure what the indexing / partitioning / sharding choices buy you, on the seeded data.
# Read-only except for one temporary index it creates and drops. Output: docs/db-lab-results.txt
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
C="docker compose -f deploy/compose/docker-compose.yml exec -T"
out=docs/db-lab-results.txt
mkdir -p docs; : > "$out"
say() { printf '\n=== %s\n' "$*" | tee -a "$out"; }
sql() { local svc=$1 db=$2; shift 2; $C "$svc" psql -U skyfare -d "$db" -X -q -P pager=off -c "$*" 2>&1 | tee -a "$out"; }
# EXPLAIN ANALYZE, keeping only the plan shape and timings
plan() { local svc=$1 db=$2; shift 2; $C "$svc" psql -U skyfare -d "$db" -X -q -At -c "EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, SUMMARY ON) $*" 2>&1 \
  | grep -E "Scan|Sort|Limit|Append|Subplans Removed|Buffers: shared|Execution Time|Planning Time|Rows Removed|Heap Fetches" | head -14 | tee -a "$out"; }

D=$(date -u -d '+10 days' +%F 2>/dev/null || date -u -v+10d +%F)

say "Data volume"
sql catalog-primary skyfare "SELECT (SELECT count(*) FROM flights) AS flights, (SELECT count(DISTINCT departure_date) FROM flights) AS days,
  (SELECT pg_size_pretty(sum(pg_total_relation_size(relid))) FROM pg_partition_tree('flights')) AS size_with_indexes;"
sql catalog-primary skyfare "SELECT count(*) AS partitions FROM pg_inherits WHERE inhparent = 'flights'::regclass;"
for s in booking-shard-0 booking-shard-1; do
  sql $s skyfare "SELECT '$s' AS shard, (SELECT count(*) FROM bookings) AS bookings, (SELECT count(*) FROM user_bookings) AS user_index_rows,
    (SELECT count(*) FROM flight_inventory) AS inventory_rows, pg_size_pretty(pg_database_size('skyfare')) AS db_size;"
done
sql core-db identity "SELECT count(*) AS users FROM users;"

say "1. Flight search: composite B-tree (origin, destination, departure_date, departs_at, flight_id)"
Q="SELECT flight_id, departs_at FROM flights WHERE origin='LHR' AND destination='CDG' AND departure_date='$D' ORDER BY departs_at, flight_id LIMIT 20"
plan catalog-replica skyfare "$Q"
say "1b. The same query with index scans disabled (what it would cost without the index)"
$C catalog-replica psql -U skyfare -d skyfare -X -q -At -c "SET enable_indexscan=off; SET enable_bitmapscan=off; SET enable_indexonlyscan=off; EXPLAIN (ANALYZE, BUFFERS, COSTS OFF) $Q" 2>&1 \
  | grep -E "Scan|Sort|Limit|Append|Subplans Removed|Buffers: shared|Execution Time|Rows Removed" | head -10 | tee -a "$out"

say "2. Partition pruning: a date range touches only its month(s)"
plan catalog-replica skyfare "SELECT count(*) FROM flights WHERE origin='FRA' AND destination='OTP' AND departure_date BETWEEN '$D' AND date '$D' + 6"
say "2b. No date predicate: every partition is scanned"
plan catalog-replica skyfare "SELECT count(*) FROM flights WHERE flight_no = 'ZZ101'"

say "3. Pagination on the user index: OFFSET vs keyset"
U=$($C booking-shard-0 psql -U skyfare -d skyfare -At -c "SELECT user_id FROM user_bookings GROUP BY user_id ORDER BY count(*) DESC LIMIT 1" | tr -d '\r')
echo "most active user on shard 0: $U" | tee -a "$out"
say "3a. OFFSET 40 (page 3) - reads and discards every earlier row"
plan booking-shard-0 skyfare "SELECT booking_id FROM user_bookings WHERE user_id=$U ORDER BY created_at DESC, booking_id DESC OFFSET 40 LIMIT 20"
say "3b. Keyset: seek straight to the cursor"
CUR=$($C booking-shard-0 psql -U skyfare -d skyfare -At -c "SELECT created_at||'|'||booking_id FROM user_bookings WHERE user_id=$U ORDER BY created_at DESC, booking_id DESC OFFSET 39 LIMIT 1" | tr -d '\r')
plan booking-shard-0 skyfare "SELECT booking_id FROM user_bookings WHERE user_id=$U AND (created_at, booking_id) < ('${CUR%%|*}', ${CUR##*|}) ORDER BY created_at DESC, booking_id DESC LIMIT 20"
say "3c. Deep OFFSET on the whole bookings table (page 5000) vs keyset"
plan booking-shard-0 skyfare "SELECT booking_id FROM bookings ORDER BY booking_id OFFSET 100000 LIMIT 20"
K=$($C booking-shard-0 psql -U skyfare -d skyfare -At -c "SELECT booking_id FROM bookings ORDER BY booking_id OFFSET 100000 LIMIT 1" | tr -d '\r')
plan booking-shard-0 skyfare "SELECT booking_id FROM bookings WHERE booking_id > $K ORDER BY booking_id LIMIT 20"

say "4. BRIN vs B-tree on bookings.created_at (append-only, time-ordered)"
$C booking-shard-0 psql -U skyfare -d skyfare -X -q -c "CREATE INDEX IF NOT EXISTS lab_created_btree ON bookings (created_at)" >/dev/null 2>&1
sql booking-shard-0 skyfare "SELECT indexrelname AS index, pg_size_pretty(pg_relation_size(indexrelid)) AS size
  FROM pg_stat_user_indexes WHERE indexrelname IN ('bookings_created_brin','lab_created_btree','bookings_pkey') ORDER BY pg_relation_size(indexrelid) DESC;"
sql booking-shard-0 skyfare "SELECT correlation FROM pg_stats WHERE tablename='bookings' AND attname='created_at';"
echo "(BRIN works when correlation is near 1: rows were written in time order. The seed writes bookings" | tee -a "$out"
echo " in flight order, not creation order, so correlation is low here; live traffic appends in time order.)" | tee -a "$out"
$C booking-shard-0 psql -U skyfare -d skyfare -X -q -c "DROP INDEX IF EXISTS lab_created_btree" >/dev/null 2>&1

say "5. Hash partitioning (users): a lookup by user_id touches 1 of 8 partitions"
plan core-db identity "SELECT email FROM users WHERE user_id = 4242"
say "5b. Login path: email -> user_emails (PK) -> users (one partition)"
plan core-db identity "SELECT u.user_id FROM user_emails e JOIN users u ON u.user_id = e.user_id WHERE e.email = 'user4242@example.com'"

say "6. Partial index: active holds only"
sql booking-shard-0 skyfare "SELECT pg_size_pretty(pg_relation_size('holds_active_expiry')) AS partial_index, pg_size_pretty(pg_relation_size('holds_pkey')) AS full_pk,
  (SELECT count(*) FROM holds) AS holds, (SELECT count(*) FROM holds WHERE status='active') AS active;"

say "7. Shard balance (virtual shards hashed with SplitMix64)"
for s in booking-shard-0 booking-shard-1; do
  sql $s skyfare "SELECT '$s' AS shard, count(DISTINCT vshard) AS vshards, count(*) AS inventory_rows, min(vshard), max(vshard) FROM flight_inventory;"
done
echo; echo "results written to $out"
