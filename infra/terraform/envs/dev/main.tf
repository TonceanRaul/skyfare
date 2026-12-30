# The whole on-demand dev environment:  terraform apply  ->  use it  ->  scripts/eks-down.sh
locals {
  services = ["gateway", "identity", "search", "booking", "payment", "worker", "seed"]
}

module "network" {
  source       = "../../modules/network"
  name         = var.name
  cidr         = var.vpc_cidr
  az_count     = var.az_count
  cluster_name = var.name
}

module "ecr" {
  source   = "../../modules/ecr"
  prefix   = "skyfare"
  services = local.services
}

module "eks" {
  source               = "../../modules/eks"
  name                 = var.name
  kubernetes_version   = var.kubernetes_version
  vpc_id               = module.network.vpc_id
  subnet_ids           = module.network.private_subnets
  instance_types       = var.instance_types
  capacity_type        = var.capacity_type
  node_min             = var.node_min
  node_max             = var.node_max
  node_desired         = var.node_desired
  node_disk_gb         = var.node_disk_gb
  public_access_cidrs  = var.public_access_cidrs
  admin_principal_arns = var.admin_principal_arns
}

module "platform" {
  source                      = "../../modules/platform"
  cluster_name                = module.eks.cluster_name
  vpc_id                      = module.network.vpc_id
  region                      = var.region
  lb_controller_chart_version = var.lb_controller_chart_version
  cnpg_chart_version          = var.cnpg_chart_version

  # Install after the nodes exist, and on destroy remove these while nodes still run.
  depends_on = [module.eks]
}

# Safety net for an on-demand env someone forgets to destroy.
resource "aws_budgets_budget" "monthly" {
  count        = var.budget_email == "" ? 0 : 1
  name         = "${var.name}-monthly"
  budget_type  = "COST"
  limit_amount = tostring(var.budget_monthly_usd)
  limit_unit   = "USD"
  time_unit    = "MONTHLY"

  # Count usage before free credits. Otherwise the alert stays silent while credits are being burned.
  cost_types {
    include_credit = false
    include_refund = false
  }

  # Account-wide on purpose: a tag filter silently matches nothing until the tag is activated for billing.

  notification {
    comparison_operator        = "GREATER_THAN"
    threshold                  = 50
    threshold_type             = "PERCENTAGE"
    notification_type          = "ACTUAL"
    subscriber_email_addresses = [var.budget_email]
  }
  notification {
    comparison_operator        = "GREATER_THAN"
    threshold                  = 100
    threshold_type             = "PERCENTAGE"
    notification_type          = "FORECASTED"
    subscriber_email_addresses = [var.budget_email]
  }
}
