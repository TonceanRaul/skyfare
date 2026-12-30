#!/usr/bin/env bash
# Destroy the AWS environment. Order matters: the load balancer and the disks were created by
# controllers inside the cluster, so Terraform does not know them. Remove them first, while the
# controllers still run, or they keep costing money after the cluster is gone.
set -euo pipefail
cd "$(dirname "$0")/.."
export AWS_REGION="${AWS_REGION:-eu-north-1}"
export TF_VAR_region="$AWS_REGION"
TF="terraform -chdir=infra/terraform/envs/dev"
scripts/tf-init.sh
cluster="${CLUSTER_NAME:-skyfare-dev}"

if [ "${ASSUME_YES:-0}" != 1 ]; then
  read -r -p "Delete $cluster and ALL its data? Type 'yes': " a
  [ "$a" = yes ] || exit 1
fi
if aws eks describe-cluster --region "$AWS_REGION" --name "$cluster" >/dev/null 2>&1; then
  aws eks update-kubeconfig --region "$AWS_REGION" --name "$cluster" --alias "$cluster"
  k="kubectl --context $cluster"
  helm --kube-context "$cluster" uninstall skyfare -n skyfare --ignore-not-found --wait --timeout 10m
  $k delete namespace skyfare --ignore-not-found --timeout=10m   # takes the volumes claims with it
  for _ in $(seq 60); do
    [ -z "$($k get pv -o name)" ] && break
    sleep 5
  done
fi
$TF destroy -input=false -auto-approve

echo "Checking for leftovers ..."
left=$(aws resourcegroupstaggingapi get-resources --region "$AWS_REGION" \
  --tag-filters "Key=kubernetes.io/cluster/$cluster" --query 'ResourceTagMappingList[].ResourceARN' --output text)
lbs=$(aws elbv2 describe-load-balancers --region "$AWS_REGION" --query "LoadBalancers[?starts_with(LoadBalancerName, 'k8s-skyfare')].LoadBalancerArn" --output text)
if [ -n "$left$lbs" ]; then
  echo "Still listed (recently deleted resources can linger here for a while; check in the console):"
  echo "$left $lbs"
else
  echo "Nothing left behind."
fi
