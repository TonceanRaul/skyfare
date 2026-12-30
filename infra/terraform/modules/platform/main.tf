# In-cluster platform pieces the app chart depends on:
#   - gp3 StorageClass (default) for Postgres volumes
#   - AWS Load Balancer Controller (turns the chart's Ingress into an ALB)
#   - CloudNativePG operator (turns the chart's Cluster resources into Postgres primaries/replicas)
terraform {
  required_providers {
    aws        = { source = "hashicorp/aws", version = "~> 6.75" }
    helm       = { source = "hashicorp/helm", version = "~> 3.3" }
    kubernetes = { source = "hashicorp/kubernetes", version = "~> 3.6" }
  }
}

variable "cluster_name" { type = string }
variable "vpc_id" { type = string }
variable "region" { type = string }
variable "lb_controller_chart_version" { type = string }
variable "cnpg_chart_version" { type = string }

resource "kubernetes_storage_class_v1" "gp3" {
  metadata {
    name        = "gp3"
    annotations = { "storageclass.kubernetes.io/is-default-class" = "true" }
  }
  storage_provisioner    = "ebs.csi.aws.com"
  reclaim_policy         = "Delete" # on-demand env: volumes go away with the cluster
  volume_binding_mode    = "WaitForFirstConsumer"
  allow_volume_expansion = true
  parameters = {
    type      = "gp3" # 3000 IOPS / 125 MB/s baseline included in the price, unlike gp2
    encrypted = "true"
    fsType    = "ext4"
  }
}

module "lb_controller_pod_identity" {
  source  = "terraform-aws-modules/eks-pod-identity/aws"
  version = "2.12.0"

  name                            = "${var.cluster_name}-aws-lbc"
  attach_aws_lb_controller_policy = true
  associations = {
    this = {
      cluster_name    = var.cluster_name
      namespace       = "kube-system"
      service_account = "aws-load-balancer-controller"
    }
  }
}

resource "helm_release" "lb_controller" {
  name       = "aws-load-balancer-controller"
  namespace  = "kube-system"
  repository = "https://aws.github.io/eks-charts"
  chart      = "aws-load-balancer-controller"
  version    = var.lb_controller_chart_version
  wait       = true

  set = [
    { name = "clusterName", value = var.cluster_name },
    { name = "region", value = var.region },
    { name = "vpcId", value = var.vpc_id },
    { name = "serviceAccount.name", value = "aws-load-balancer-controller" },
    { name = "replicaCount", value = "1" },
  ]

  depends_on = [module.lb_controller_pod_identity]
}

resource "helm_release" "cnpg" {
  name             = "cnpg"
  namespace        = "cnpg-system"
  create_namespace = true
  repository       = "https://cloudnative-pg.github.io/charts"
  chart            = "cloudnative-pg"
  version          = var.cnpg_chart_version
  wait             = true
}
