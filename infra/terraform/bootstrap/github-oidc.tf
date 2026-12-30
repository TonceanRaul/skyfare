# Lets GitHub Actions deploy without any stored AWS keys: GitHub signs a short-lived token, AWS
# exchanges it for temporary credentials. Created only when github_subject is set.
variable "github_subject" {
  description = <<-EOT
    The exact "sub" claim allowed to deploy. Repositories created after 2026-07-15 include numeric IDs:
      repo:OWNER@OWNER_ID/REPO@REPO_ID:environment:aws-dev
    Get the IDs with: gh api repos/OWNER/REPO -q '.owner.id, .id'
  EOT
  type        = string
  default     = ""
}

locals {
  oidc = var.github_subject == "" ? 0 : 1
}

resource "aws_iam_openid_connect_provider" "github" {
  count          = local.oidc
  url            = "https://token.actions.githubusercontent.com"
  client_id_list = ["sts.amazonaws.com"]
}

resource "aws_iam_role" "deploy" {
  count                = local.oidc
  name                 = "github-skyfare-deploy"
  max_session_duration = 7200
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Action    = "sts:AssumeRoleWithWebIdentity"
      Principal = { Federated = aws_iam_openid_connect_provider.github[0].arn }
      Condition = {
        StringEquals = {
          "token.actions.githubusercontent.com:aud" = "sts.amazonaws.com"
          "token.actions.githubusercontent.com:sub" = var.github_subject # exact match, no wildcards
        }
      }
    }]
  })
}

# Everything except IAM ...
resource "aws_iam_role_policy_attachment" "power_user" {
  count      = local.oidc
  role       = aws_iam_role.deploy[0].name
  policy_arn = "arn:aws:iam::aws:policy/PowerUserAccess"
}

# ... plus IAM limited to this project's names. Note: whoever can create roles can create a powerful
# one, so treat write access to the repository as access to this AWS account.
resource "aws_iam_role_policy" "project_iam" {
  count = local.oidc
  name  = "skyfare-iam"
  role  = aws_iam_role.deploy[0].id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect = "Allow"
        Action = ["iam:*Role", "iam:*RolePolicy", "iam:*RolePolicies", "iam:*RoleTags", "iam:UpdateAssumeRolePolicy",
        "iam:ListInstanceProfilesForRole", "iam:*Policy", "iam:*PolicyVersion", "iam:ListPolicyVersions", "iam:ListPolicyTags"]
        Resource = [
          "arn:aws:iam::${data.aws_caller_identity.me.account_id}:role/skyfare-*",
          "arn:aws:iam::${data.aws_caller_identity.me.account_id}:policy/*",
        ]
      },
      {
        Effect   = "Allow"
        Action   = ["iam:Get*", "iam:List*"]
        Resource = "*"
      }
    ]
  })
}

output "github_deploy_role_arn" {
  value = one(aws_iam_role.deploy[*].arn)
}
