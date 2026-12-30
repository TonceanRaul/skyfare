#!/usr/bin/env bash
# Security scan. Fails on HIGH/CRITICAL problems that have a fix.
#   scripts/ci/scan.sh source    dependencies (Cargo.lock), leaked secrets, IaC misconfiguration
#   scripts/ci/scan.sh images    the built container images
set -euo pipefail
cd "$(dirname "$0")/../.."
export MSYS_NO_PATHCONV=1
src="$(pwd -W 2>/dev/null || pwd)"
trivy() {
  docker run --rm -v skyfare-trivy-cache:/root/.cache -v /var/run/docker.sock:/var/run/docker.sock -v "$src:/src:ro" -w /src \
    aquasec/trivy:0.77.0 "$@" --quiet --severity HIGH,CRITICAL --exit-code 1
}
case "${1:-source}" in
  source) trivy fs . --scanners vuln,secret,misconfig --ignore-unfixed --ignorefile .trivyignore.yaml --skip-dirs target --skip-dirs '**/.terraform' ;;
  images)
    for s in gateway identity search booking payment worker seed; do
      echo "== $s"
      trivy image --scanners vuln --ignore-unfixed "skyfare/$s:${TAG:-dev}"
    done ;;
  *) echo "usage: scan.sh source|images"; exit 2 ;;
esac
