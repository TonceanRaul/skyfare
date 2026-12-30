#!/usr/bin/env bash
# End-to-end test of the built images on a throwaway compose stack (own project name and volumes,
# so it never touches the data of your normal local stack). Needs the images: docker buildx bake --load
set -euo pipefail
cd "$(dirname "$0")/../.."
export COMPOSE_PROJECT_NAME=skyfare-ci NETWORK=skyfare-ci_default RATE_LIMIT_PER_MIN=0
dc() { docker compose -f deploy/compose/docker-compose.yml --profile tools "$@"; }
cleanup() {
  rc=$?
  if [ $rc -ne 0 ]; then dc ps -a; dc logs --tail 60; fi
  dc down -v --remove-orphans >/dev/null 2>&1 || true
  exit $rc
}
trap cleanup EXIT

dc down -v --remove-orphans >/dev/null 2>&1 || true
dc run --rm seed --scale tiny
docker compose -f deploy/compose/docker-compose.yml up -d --no-build

echo "waiting for every service to be ready ..."
for svc in gateway:8080 identity:8081 search:8082 booking:8083 payment:8084 worker:8085; do
  docker run --rm --network "$NETWORK" curlimages/curl:8.17.0 -fsS -o /dev/null --retry 60 --retry-delay 1 --retry-all-errors "http://$svc/readyz"
done
scripts/loadtest.sh smoke --quiet
scripts/loadtest.sh flash_sale --quiet
sleep 3
scripts/verify-inventory.sh
