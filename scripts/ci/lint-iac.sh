#!/usr/bin/env bash
# Lint everything that is not Rust: Terraform, Helm, shell scripts, GitHub workflows.
# Runs in containers, so it behaves the same on a laptop, in Jenkins and in GitHub Actions.
set -euo pipefail
cd "$(dirname "$0")/../.."
export MSYS_NO_PATHCONV=1
src="$(pwd -W 2>/dev/null || pwd)"

echo "== terraform fmt + validate"
docker run --rm -v "$src/infra/terraform:/src:ro" --entrypoint sh hashicorp/terraform:1.17.3 -ec '
  terraform fmt -check -diff -recursive /src
  mkdir /tmp/w && cd /src && tar --exclude=.terraform --exclude="*.tfstate*" -cf - . | tar -xf - -C /tmp/w
  for d in bootstrap envs/dev; do
    cd /tmp/w/$d && terraform init -backend=false -input=false >/dev/null && terraform validate
  done'

echo "== helm lint + schema validation"
for v in kind eks; do
  docker run --rm -v "$src/deploy/helm:/c:ro" alpine/helm:4.3.3 lint /c/skyfare -f "/c/skyfare/values-$v.yaml" --quiet
  docker run --rm -v "$src/deploy/helm:/c:ro" alpine/helm:4.3.3 template skyfare /c/skyfare -f "/c/skyfare/values-$v.yaml" |
    docker run --rm -i ghcr.io/yannh/kubeconform:v0.8.0 -strict -summary -skip Cluster,Database
done

echo "== shellcheck"
docker run --rm -v "$src:/mnt:ro" koalaman/shellcheck:v0.12.0 -S warning scripts/*.sh scripts/ci/*.sh deploy/compose/postgres/*.sh

echo "== actionlint"
docker run --rm -v "$src:/repo:ro" -w /repo rhysd/actionlint:1.7.12 -color .github/workflows/*.yml
