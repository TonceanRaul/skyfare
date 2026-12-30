#!/usr/bin/env bash
# Local Kubernetes: kind cluster + metrics-server + CloudNativePG operator + SkyFare (Helm).
#   scripts/kind-up.sh            create/upgrade everything (images: docker compose build first)
#   kind delete cluster --name skyfare     tear down
set -euo pipefail
cd "$(dirname "$0")/.."
CLUSTER=skyfare
SERVICES="gateway identity search booking payment worker seed"

if ! grep -qx "$CLUSTER" <<<"$(kind get clusters 2>/dev/null | tr -d '\r')"; then
  kind create cluster --config deploy/kind/kind.yaml
fi
kubectl config use-context "kind-$CLUSTER" >/dev/null

helm repo add cnpg https://cloudnative-pg.github.io/charts >/dev/null 2>&1 || true
helm repo add metrics-server https://kubernetes-sigs.github.io/metrics-server/ >/dev/null 2>&1 || true
helm repo add nats https://nats-io.github.io/k8s/helm/charts/ >/dev/null 2>&1 || true
helm repo update >/dev/null

# metrics-server feeds CPU usage to the HorizontalPodAutoscalers (kind's kubelets use self-signed certs).
helm upgrade --install metrics-server metrics-server/metrics-server -n kube-system \
  --set 'args={--kubelet-insecure-tls}' --wait
# The Postgres operator: turns the Cluster resources in our chart into primary/replica Postgres pods.
helm upgrade --install cnpg cnpg/cloudnative-pg -n cnpg-system --create-namespace --wait

echo "loading images into kind ..."
for s in $SERVICES; do kind load docker-image "skyfare/$s:dev" --name "$CLUSTER" >/dev/null; done

helm dependency build deploy/helm/skyfare >/dev/null
helm upgrade --install skyfare deploy/helm/skyfare -n skyfare --create-namespace \
  -f deploy/helm/skyfare/values-kind.yaml --wait --timeout 15m
# The :dev tag is reused, so restart to be sure freshly loaded images are running.
kubectl -n skyfare rollout restart deployment -l app.kubernetes.io/part-of=skyfare >/dev/null
for d in $(kubectl -n skyfare get deployment -o name); do kubectl -n skyfare rollout status "$d" --timeout=5m; done
kubectl -n skyfare get pods -o wide
echo "SkyFare is up: http://localhost:8088"
