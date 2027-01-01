# AWS

An on-demand environment: create it, use it, destroy it. It runs on EKS, and PostgreSQL runs inside the
cluster (CloudNativePG) instead of on RDS to save money.

## Cost

About **$0.51 per hour**, so roughly $4 for an 8-hour day or **$370 for a forgotten month**. Prices are for Stockholm
(`eu-north-1`), checked on 2026-12-30, before tax and data transfer.

| Item | Per hour |
|---|---|
| EKS control plane | $0.100 |
| 3 on-demand `m7i-flex.large` nodes, 2 vCPU / 8 GB | $0.305 |
| NAT gateway | $0.046 |
| Load balancer | $0.024 + usage |
| 3 public IPv4 addresses | $0.015 |
| About 160 GB of gp3 disk | $0.018 |

Spot nodes would cut the total to about $0.25. They are the module default, but the account used here forbids them, so
[dev.auto.tfvars](../infra/terraform/envs/dev/dev.auto.tfvars) selects on-demand. Delete that file if your account allows spot.

Stay on a Kubernetes version in standard support: extended support raises the control plane to $0.60 per hour.

## Measured on AWS

Tested on 2026-12-30 over the public internet with 200,000 users and 4.68M bookings.

| Test | Result |
|---|---|
| 300 buyers, 24 seats left | 24 won, 276 "sold out", 0 errors |
| 200 concurrent users, 3 minutes | 173 requests/s; p95: search 57 ms, hold 58 ms, booking 171 ms, including about 45 ms of network |
| Restarting the gateway under traffic | 14 of 5,143 requests failed at first; 0 of 5,804 after adding connection draining |
| 900 requests, each with a different fake IP | 600 allowed, 300 rate limited |
| Calling payment from an unrelated pod | Blocked by the network policy |

The load test itself had 6 failures in 34,743 requests. It started right after a gateway restart and ran before the
draining fix. The pods never scaled out, because CPU stayed below the 70% target.

## From your machine

You need `aws` (signed in), `terraform`, `kubectl`, `helm` and `docker`.

```bash
# Terraform 1.10 can't read an `aws login` session for its S3 state. A helper profile fixes that:
aws configure set region eu-north-1 --profile skyfare-tf
aws configure set credential_process "aws configure export-credentials --profile YOUR_PROFILE --format process" --profile skyfare-tf
export AWS_PROFILE=skyfare-tf

# once: the bucket for Terraform state
terraform -chdir=infra/terraform/bootstrap init
terraform -chdir=infra/terraform/bootstrap apply

export TF_VAR_budget_email=you@example.com   # recommended: email alerts for account spend
scripts/eks-up.sh plan                       # free: shows what would be created
docker buildx bake --load
scripts/eks-up.sh                            # asks before spending; prints the URL
scripts/eks-down.sh                          # destroys everything except the state bucket
```

Always use `eks-down.sh`, not a bare `terraform destroy`. The load balancer and disks are created from inside the cluster,
so Terraform doesn't know about them and they would keep costing money.

## Custom domain with HTTPS (Cloudflare)

The load balancer only speaks HTTP. Cloudflare's free plan adds HTTPS in front of it.

1. Add the domain to Cloudflare and switch its nameservers to the two Cloudflare gives you.
2. Deploy with `SITE_DOMAIN=www.example.com scripts/eks-up.sh`. It prints the load balancer address.
3. In Cloudflare, add CNAME records `www` and `@` with that address as the target, both **Proxied**.
4. Under SSL/TLS, set the mode to **Flexible**. Under Edge Certificates, turn on **Always Use HTTPS**.

With `SITE_DOMAIN` set, only Cloudflare can reach the load balancer, and rate limiting uses the visitor IP that Cloudflare
reports. Every new environment gets a new load balancer address, so repeat step 3 each time.

Traffic between Cloudflare and AWS is still unencrypted HTTP. That is acceptable for demo data only. A real site needs a
certificate on the load balancer too; AWS Certificate Manager is blocked by policy in the account used here.

## From GitHub Actions

No AWS keys are stored. GitHub proves its identity with a short-lived token (OIDC).

```bash
gh api repos/OWNER/REPO -q '.owner.id, .id'      # the two IDs for the next command
terraform -chdir=infra/terraform/bootstrap apply \
  -var 'github_subject=repo:OWNER@OWNER_ID/REPO@REPO_ID:environment:aws-dev'
gh variable set AWS_ROLE_ARN    --body "$(terraform -chdir=infra/terraform/bootstrap output -raw github_deploy_role_arn)"
gh variable set TF_STATE_BUCKET --body "$(terraform -chdir=infra/terraform/bootstrap output -raw state_bucket)"
```

Then run the **AWS environment** workflow. The deploy role is powerful, so treat write access to the repository as access
to the AWS account.

Create and destroy from the same place. Only the identity that created the cluster is its administrator; to use both,
add the other one to `admin_principal_arns`.
