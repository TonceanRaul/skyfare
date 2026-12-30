# Build every image with one shared builder stage:   docker buildx bake --load
variable "TAG" { default = "dev" }

group "default" { targets = ["service"] }

target "service" {
  name       = svc
  matrix     = { svc = ["gateway", "identity", "search", "booking", "payment", "worker", "seed"] }
  context    = "."
  dockerfile = "deploy/docker/Dockerfile"
  target     = svc
  tags       = ["skyfare/${svc}:${TAG}"]
}
