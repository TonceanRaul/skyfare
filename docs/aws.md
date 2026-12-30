# AWS

An on-demand environment: create it, use it, destroy it. It runs on EKS with spot nodes, and PostgreSQL runs inside the
cluster (CloudNativePG) instead of on RDS to save money.

## Cost

About **$0.25 per hour**, so roughly $2 for an 8-hour day or **$180 for a forgotten month**. Prices are for Stockholm
(`eu-north-1`), checked on 2026-12-30, before tax and data transfer.

| Item | Per hour |
|---|---|
| EKS control plane | $0.100 |
| 3 spot nodes, 2 vCPU / 8 GB (price varies) | $0.04 to $0.06 |
| NAT gateway | $0.046 |
| Load balancer | $0.024 + usage |
| 3 public IPv4 addresses | $0.015 |
| About 160 GB of gp3 disk | $0.018 |

Stay on a Kubernetes version in standard support: extended support raises the control plane to $0.60 per hour.

## From your machine

You need `aws` (signed in), `terraform`, `kubectl`, `helm` and `docker`.

```bash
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
