#!/usr/bin/env bash
# Prove that no seat was oversold or lost. For every flight and cabin, on every booking shard:
#     capacity - available  ==  seats in active holds + seats in confirmed/pending bookings
#   scripts/verify-inventory.sh           against the compose stack
#   scripts/verify-inventory.sh kube      against Kubernetes (current context, namespace skyfare)
# Exits 1 if any row disagrees.
set -euo pipefail
cd "$(dirname "$0")/.."
export MSYS_NO_PATHCONV=1
mode="${1:-compose}"
sql="WITH h AS (SELECT flight_id, cabin, sum(seats) AS n FROM holds WHERE status = 'active' GROUP BY 1, 2),
          b AS (SELECT flight_id, cabin, sum(seats) AS n FROM bookings WHERE status IN ('confirmed', 'pending_payment') GROUP BY 1, 2)
     SELECT count(*), count(*) FILTER (WHERE i.capacity - i.available <> coalesce(h.n, 0) + coalesce(b.n, 0)),
            count(*) FILTER (WHERE i.available = 0)
       FROM flight_inventory i LEFT JOIN h USING (flight_id, cabin) LEFT JOIN b USING (flight_id, cabin)"

query() { # $1 = shard number
  if [ "$mode" = kube ]; then
    local pod
    pod=$(kubectl -n skyfare get pod -l "cnpg.io/cluster=skyfare-booking-$1,cnpg.io/instanceRole=primary" -o name)
    kubectl -n skyfare exec "$pod" -c postgres -- psql -d app -At -F ' ' -c "$sql"
  else
    docker compose -f deploy/compose/docker-compose.yml exec -T "booking-shard-$1" psql -U skyfare -d skyfare -At -F ' ' -c "$sql"
  fi
}

rc=0
for shard in $(seq 0 $((${SHARDS:-2} - 1))); do
  out=$(query "$shard" | tr -d '\r')
  read -r rows bad full <<<"$out"
  echo "shard $shard: $rows inventory rows, $bad inconsistent, $full sold out"
  if [ "$rows" -eq 0 ] || [ "$bad" -ne 0 ]; then rc=1; fi
done
[ $rc -eq 0 ] && echo "OK: no overselling, no lost seats" || echo "FAILED"
exit $rc
