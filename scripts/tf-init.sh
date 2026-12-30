#!/usr/bin/env bash
# Initialise the dev environment against the S3 state bucket.
# The bucket comes from $TF_STATE_BUCKET (CI) or from the local bootstrap state (laptop).
set -euo pipefail
cd "$(dirname "$0")/../infra/terraform"
region="${AWS_REGION:-eu-north-1}"
bucket="${TF_STATE_BUCKET:-$(terraform -chdir=bootstrap output -raw state_bucket)}"
terraform -chdir=envs/dev init -input=false -reconfigure \
  -backend-config="bucket=$bucket" -backend-config="region=$region"
