# One ECR repository per service image: skyfare/<service>.
terraform {
  required_providers {
    aws = { source = "hashicorp/aws", version = "~> 6.75" }
  }
}

variable "prefix" { type = string }
variable "services" { type = list(string) }
variable "keep_images" {
  type    = number
  default = 10
}

resource "aws_ecr_repository" "svc" {
  for_each             = toset(var.services)
  name                 = "${var.prefix}/${each.value}"
  image_tag_mutability = "MUTABLE" # images are tagged by git sha; re-running eks-up.sh pushes the same tag again
  force_delete         = true      # on-demand env: terraform destroy must be able to remove it
  image_scanning_configuration { scan_on_push = true }
  encryption_configuration { encryption_type = "AES256" }
}

resource "aws_ecr_lifecycle_policy" "svc" {
  for_each   = aws_ecr_repository.svc
  repository = each.value.name
  policy = jsonencode({
    rules = [
      {
        rulePriority = 1
        description  = "drop untagged layers after 1 day"
        selection    = { tagStatus = "untagged", countType = "sinceImagePushed", countUnit = "days", countNumber = 1 }
        action       = { type = "expire" }
      },
      {
        rulePriority = 2
        description  = "keep the last N images"
        selection    = { tagStatus = "any", countType = "imageCountMoreThan", countNumber = var.keep_images }
        action       = { type = "expire" }
      }
    ]
  })
}

output "registry" {
  # <account>.dkr.ecr.<region>.amazonaws.com/<prefix> : the chart's image.registry value
  value = "${split("/", values(aws_ecr_repository.svc)[0].repository_url)[0]}/${var.prefix}"
}
output "repository_arns" { value = [for r in aws_ecr_repository.svc : r.arn] }
