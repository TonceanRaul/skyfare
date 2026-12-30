#!/usr/bin/env bash
# Create the on-demand AWS environment and deploy SkyFare to it. COSTS MONEY until scripts/eks-down.sh.
#   scripts/eks-up.sh plan     show what would be created (free)
#   scripts/eks-up.sh          create + deploy; asks first (ASSUME_YES=1 skips the question, for CI)
# Needs: aws, terraform, kubectl, helm, docker, and the images (docker buildx bake --load).
set -euo pipefail
cd "$(dirname "$0")/.."
export AWS_REGION="${AWS_REGION:-eu-north-1}"
export TF_VAR_region="$AWS_REGION"
TF="terraform -chdir=infra/terraform/envs/dev"
scripts/tf-init.sh
$TF plan -input=false -out=dev.tfplan
[ "${1:-up}" = plan ] && exit 0

if [ "${ASSUME_YES:-0}" != 1 ]; then
  read -r -p "This creates billable AWS resources (roughly \$0.30/hour, see docs/cost.md). Type 'yes': " a
  [ "$a" = yes ] || exit 1
fi
$TF apply -input=false dev.tfplan
cluster=$($TF output -raw cluster_name)
registry=$($TF output -raw ecr_registry)
aws eks update-kubeconfig --region "$AWS_REGION" --name "$cluster" --alias "$cluster"

tag="$(git rev-parse --short=12 HEAD)"
aws ecr get-login-password --region "$AWS_REGION" | docker login --username AWS --password-stdin "${registry%%/*}"
for s in gateway identity search booking payment worker seed; do
  docker tag "skyfare/$s:dev" "$registry/$s:$tag"
  docker push --quiet "$registry/$s:$tag"
done

helm --kube-context "$cluster" upgrade --install skyfare deploy/helm/skyfare -n skyfare --create-namespace \
  -f deploy/helm/skyfare/values-eks.yaml --set image.registry="$registry" --set-string image.tag="$tag" \
  --set seed.scale="${SEED_SCALE:-small}" --wait --timeout 25m

for _ in $(seq 60); do
  host=$(kubectl --context "$cluster" -n skyfare get ingress skyfare-gateway -o jsonpath='{.status.loadBalancer.ingress[0].hostname}')
  if [ -n "$host" ] && curl -fsS -o /dev/null "http://$host/healthz" 2>/dev/null; then
    echo "SkyFare is up: http://$host"
    echo "Remember: scripts/eks-down.sh when you are done."
    [ -n "${GITHUB_OUTPUT:-}" ] && echo "url=http://$host" >>"$GITHUB_OUTPUT"
    exit 0
  fi
  sleep 10
done
echo "the load balancer did not become healthy in 10 minutes"; exit 1
