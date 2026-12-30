variable "region" {
  type    = string
  default = "eu-north-1" # Stockholm: same EKS price, EC2/EBS a bit cheaper than Frankfurt
}
variable "name" {
  type    = string
  default = "skyfare-dev"
}
variable "kubernetes_version" {
  type    = string
  default = "1.36" # same minor as kind. Keep it in standard support: extended support costs $0.60/h, not $0.10/h
}
variable "vpc_cidr" {
  type    = string
  default = "10.42.0.0/16"
}
variable "az_count" {
  type    = number
  default = 2
}
variable "instance_types" {
  description = "Spot pool: 2 vCPU / 8 GiB x86 types available in most regions."
  type        = list(string)
  default     = ["t3.large", "t3a.large", "m5.large", "m6i.large", "m7i.large"]
}
variable "capacity_type" {
  type    = string
  default = "SPOT"
  validation {
    condition     = contains(["SPOT", "ON_DEMAND"], var.capacity_type)
    error_message = "SPOT or ON_DEMAND."
  }
}
variable "node_min" {
  type    = number
  default = 3
}
variable "node_desired" {
  type    = number
  default = 3
}
variable "node_max" {
  type    = number
  default = 5
}
variable "node_disk_gb" {
  type    = number
  default = 30
}
variable "public_access_cidrs" {
  description = "Who may reach the Kubernetes API. Narrow to your IP (x.x.x.x/32) when you can."
  type        = list(string)
  default     = ["0.0.0.0/0"]
}
variable "admin_principal_arns" {
  type    = list(string)
  default = []
}
variable "budget_email" {
  description = "Email for the monthly cost alert (covers the whole account). Empty = no budget created."
  type        = string
  default     = ""
}
variable "budget_monthly_usd" {
  type    = number
  default = 30
}
variable "lb_controller_chart_version" {
  type    = string
  default = "3.8.0"
}
variable "cnpg_chart_version" {
  type    = string
  default = "0.30.0"
}
