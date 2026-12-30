# The "skyfare" AWS account forbids spot instances (organization policy), so use on-demand nodes.
# m7i-flex.large (2 vCPU / 8 GiB) is one of the types allowed on the AWS free plan.
capacity_type  = "ON_DEMAND"
instance_types = ["m7i-flex.large"]
