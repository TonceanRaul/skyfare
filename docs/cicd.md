# CI/CD

Both systems run the same scripts from `scripts/ci/`, so you can also run any check on your own machine.

```mermaid
flowchart LR
  R[Rust: fmt, clippy, tests] --> Pub
  I[Terraform, Helm,<br/>shell, workflow lint] --> Pub
  S[Security scan] --> Pub
  B[Build + scan images] --> C[E2E on Compose] --> Pub[Publish to GHCR]
  B --> K[Deploy to Kubernetes + E2E] --> Pub
  Pub -. manual .-> A[AWS up / down]
```

## GitHub Actions

- **[ci.yml](../.github/workflows/ci.yml)** runs on every pull request and push to `main`. Images are built once; the ones
  that pass both end-to-end tests are the ones published, tagged with the commit.
- **[aws.yml](../.github/workflows/aws.yml)** is started by hand with `plan`, `up` or `down`. See [AWS](aws.md) for setup.

Actions are pinned to commit hashes, and Dependabot proposes updates monthly. Accepted security findings are listed with
reasons in [.trivyignore.yaml](../.trivyignore.yaml).

## Jenkins

A local Jenkins, configured entirely from code: Configuration as Code for the server, Job DSL for the job, and the
[Jenkinsfile](../Jenkinsfile) for the pipeline. It has its own private Docker daemon.

```bash
export JENKINS_ADMIN_PASSWORD='choose-one'
docker compose -f deploy/jenkins/compose.yml up -d --build
```

Open <http://localhost:8090>, sign in as `admin`, and build the `skyfare` job. It builds the last **commit** on your local
`main`, not uncommitted changes. The first run compiles everything from scratch.

Remove it, including its data, with `docker compose -f deploy/jenkins/compose.yml down -v`.
