#!/usr/bin/env bash
# Run a k6 script from loadtest/ against the local compose stack, using the k6 Docker image.
#   scripts/loadtest.sh smoke | mixed | flash_sale   [extra k6 args, e.g. -e VUS=500]
set -euo pipefail
cd "$(dirname "$0")/.."
script="${1:-smoke}"; shift || true
mkdir -p loadtest/results
# Git Bash on Windows: keep paths as-is for docker.
export MSYS_NO_PATHCONV=1
dir="$(pwd -W 2>/dev/null || pwd)"
# Linux: write results as the current user. Docker Desktop on Windows/macOS maps ownership itself.
user=()
[ "$(uname -s)" = Linux ] && user=(--user "$(id -u):$(id -g)")
docker run --rm -i "${user[@]}" --network "${NETWORK:-skyfare_default}" \
  -v "${dir}/loadtest:/scripts" \
  -e BASE_URL="${BASE_URL:-http://gateway:8080}" -e SEEDED_USERS="${SEEDED_USERS:-5000}" \
  "${K6_IMAGE:-grafana/k6:2.4.0}" run --summary-export "/scripts/results/${script}.json" "$@" "/scripts/${script}.js"
