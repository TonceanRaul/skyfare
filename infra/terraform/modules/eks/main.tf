# EKS control plane + one managed SPOT node group + core add-ons.
# IAM for in-cluster controllers uses EKS Pod Identity (no OIDC/IRSA plumbing needed).
terraform {
  required_providers {
    aws = { source = "hashicorp/aws", version = "~> 6.75" }
  }
}

variable "name" { type = string }
variable "kubernetes_version" { type = string }
variable "vpc_id" { type = string }
variable "subnet_ids" { type = list(string) }
variable "instance_types" { type = list(string) }
variable "capacity_type" { type = string }
variable "node_min" { type = number }
variable "node_max" { type = number }
variable "node_desired" { type = number }
variable "node_disk_gb" { type = number }
variable "public_access_cidrs" { type = list(string) }
variable "admin_principal_arns" {
  description = "Extra IAM principals (e.g. a CI deploy role) granted cluster-admin through EKS access entries."
  type        = list(string)
  default     = []
}

module "ebs_csi_pod_identity" {
  source  = "terraform-aws-modules/eks-pod-identity/aws"
  version = "2.12.0"

  name                      = "${var.name}-ebs-csi"
  attach_aws_ebs_csi_policy = true
}

module "eks" {
  source  = "terraform-aws-modules/eks/aws"
  version = "21.31.0"

  name               = var.name
  kubernetes_version = var.kubernetes_version

  iam_role_name            = "${var.name}-cluster"
  iam_role_use_name_prefix = false

  # Public endpoint (restricted by CIDR) so kubectl/helm work from a laptop or CI without a VPN.
  endpoint_public_access       = true
  endpoint_public_access_cidrs = var.public_access_cidrs

  vpc_id     = var.vpc_id
  subnet_ids = var.subnet_ids

  authentication_mode                      = "API"
  enable_cluster_creator_admin_permissions = true
  access_entries = {
    for i, arn in var.admin_principal_arns : "admin-${i}" => {
      principal_arn = arn
      policy_associations = {
        admin = {
          policy_arn   = "arn:aws:eks::aws:cluster-access-policy/AmazonEKSClusterAdminPolicy"
          access_scope = { type = "cluster" }
        }
      }
    }
  }

  # Cost: no control-plane logs to CloudWatch and no customer-managed KMS key ($1/month each,
  # and a 7-day pending-deletion window that outlives an on-demand env). Secrets still get
  # EKS default envelope encryption with an AWS-owned key.
  enabled_log_types           = []
  create_cloudwatch_log_group = false
  create_kms_key              = false
  encryption_config           = null

  addons = {
    vpc-cni = {
      before_compute = true
      # NetworkPolicy enforcement in the VPC CNI: the chart's policies are actually applied here
      # (kind's kindnet ignores them).
      configuration_values = jsonencode({ enableNetworkPolicy = "true" })
    }
    eks-pod-identity-agent = { before_compute = true }
    kube-proxy             = {}
    coredns                = {}
    metrics-server         = {}
    aws-ebs-csi-driver = {
      pod_identity_association = [{
        role_arn        = module.ebs_csi_pod_identity.iam_role_arn
        service_account = "ebs-csi-controller-sa"
      }]
    }
  }

  eks_managed_node_groups = {
    spot = {
      ami_type      = "AL2023_x86_64_STANDARD"
      capacity_type = var.capacity_type
      # Several similar sizes: spot capacity is drawn from whichever pool is cheapest/available,
      # which is what keeps interruptions rare.
      instance_types = var.instance_types

      min_size     = var.node_min
      max_size     = var.node_max
      desired_size = var.node_desired

      use_custom_launch_template = false
      disk_size                  = var.node_disk_gb

      # Predictable name, so the CI role can be limited to skyfare-* IAM roles.
      iam_role_name            = "${var.name}-node"
      iam_role_use_name_prefix = false

      labels        = { "skyfare/pool" = "general" }
      update_config = { max_unavailable = 1 }
    }
  }
}

output "cluster_name" { value = module.eks.cluster_name }
output "cluster_endpoint" { value = module.eks.cluster_endpoint }
output "cluster_ca" { value = module.eks.cluster_certificate_authority_data }
