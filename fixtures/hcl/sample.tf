# Sample HCL fixture for rrg tier-2 tests.
terraform {
  required_version = ">= 1.0"
  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 5.0"
    }
  }
}

variable "region" {
  type    = string
  default = "us-east-1"
}

locals {
  name = "rrg-${var.region}"
  tags = merge({ app = "rrg" }, { env = "dev" })
}

resource "aws_s3_bucket" "data" {
  bucket = local.name

  tags = local.tags

  lifecycle {
    prevent_destroy = true
  }
}

output "bucket" {
  value = aws_s3_bucket.data.id
}
