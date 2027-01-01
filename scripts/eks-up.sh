#!/usr/bin/env bash
# Create the on-demand AWS environment and deploy SkyFare to it. COSTS MONEY until scripts/eks-down.sh.
#   scripts/eks-up.sh plan     show what would be created (free)
#   scripts/eks-up.sh          create + deploy; asks first (ASSUME_YES=1 skips the question, for CI)
#   SITE_DOMAIN=www.example.com scripts/eks-up.sh   serve a domain proxied by Cloudflare (docs/aws.md)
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
  read -r -p "This creates billable AWS resources (roughly \$0.51/hour, see docs/aws.md). Type 'yes': " a
  [ "$a" = yes ] || exit 1
fi
$TF apply -input=false dev.tfplan
cluster=$($TF output -raw cluster_name)
registry=$($TF output -raw ecr_registry)
aws eks update-kubeconfig --region "$AWS_REGION" --name "$cluster" --alias "$cluster"

tag="$(git rev-parse --short=12 HEAD)"
# A throwaway Docker config: Windows' credential store rejects ECR tokens as too long, and this way the
# token never stays on disk either.
docker_cfg=$(mktemp -d); trap 'rm -rf "$docker_cfg"' EXIT
auth=$(printf 'AWS:%s' "$(aws ecr get-login-password --region "$AWS_REGION")" | base64 | tr -d '\r\n')
(umask 077; printf '{"auths":{"%s":{"auth":"%s"}}}' "${registry%%/*}" "$auth" >"$docker_cfg/config.json")
for s in gateway identity search booking payment worker seed; do
  docker tag "skyfare/$s:dev" "$registry/$s:$tag"
  docker --config "$docker_cfg" push --quiet "$registry/$s:$tag"
done

# Rollouts wait until the ALB reports each new pod healthy before stopping an old one.
kubectl --context "$cluster" create namespace skyfare --dry-run=client -o yaml | kubectl --context "$cluster" apply -f -
kubectl --context "$cluster" label namespace skyfare elbv2.k8s.aws/pod-readiness-gate-inject=enabled --overwrite

extra=()
[ -z "${SITE_DOMAIN:-}" ] || extra=(-f deploy/helm/skyfare/values-cloudflare.yaml)
helm --kube-context "$cluster" upgrade --install skyfare deploy/helm/skyfare -n skyfare --create-namespace \
  -f deploy/helm/skyfare/values-eks.yaml "${extra[@]}" --set image.registry="$registry" --set-string image.tag="$tag" \
  --set seed.scale="${SEED_SCALE:-small}" --wait --timeout 25m

for _ in $(seq 60); do
  host=$(kubectl --context "$cluster" -n skyfare get ingress skyfare-gateway -o jsonpath='{.status.loadBalancer.ingress[0].hostname}')
  if [ -n "$host" ] && [ -n "${SITE_DOMAIN:-}" ]; then
    # Only Cloudflare can reach this load balancer, so it can't be checked from here.
    echo "Deployed. In Cloudflare, point the proxied CNAME record of $SITE_DOMAIN at: $host"
    echo "Then open https://$SITE_DOMAIN. Remember: scripts/eks-down.sh when you are done."
    [ -n "${GITHUB_OUTPUT:-}" ] && echo "url=https://$SITE_DOMAIN" >>"$GITHUB_OUTPUT"
    exit 0
  fi
  if [ -n "$host" ] && curl -fsS -o /dev/null "http://$host/healthz" 2>/dev/null; then
    echo "SkyFare is up: http://$host"
    echo "Remember: scripts/eks-down.sh when you are done."
    [ -n "${GITHUB_OUTPUT:-}" ] && echo "url=http://$host" >>"$GITHUB_OUTPUT"
    exit 0
  fi
  sleep 10
done
echo "the load balancer did not become healthy in 10 minutes"; exit 1
