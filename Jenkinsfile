// The same checks as .github/workflows/ci.yml (both call scripts/ci/*), on your own Jenkins.
// Start it with: docker compose -f deploy/jenkins/compose.yml up -d --build   (see docs/cicd.md)
pipeline {
  agent any
  options {
    timestamps()
    timeout(time: 60, unit: 'MINUTES')
    disableConcurrentBuilds()
    buildDiscarder(logRotator(numToKeepStr: '10'))
  }
  stages {
    stage('Checks') {
      parallel {
        stage('Rust') { steps { sh 'docker build --progress=plain -f deploy/docker/Dockerfile --target check .' } }
        stage('Terraform, Helm, scripts') { steps { sh 'bash scripts/ci/lint-iac.sh' } }
        stage('Security scan') { steps { sh 'bash scripts/ci/scan.sh source' } }
      }
    }
    stage('Build images') { steps { sh 'docker buildx bake --load --progress=plain' } }
    stage('Scan images') { steps { sh 'bash scripts/ci/scan.sh images' } }
    stage('E2E') { steps { sh 'bash scripts/ci/e2e-compose.sh' } }
  }
  post {
    always { archiveArtifacts artifacts: 'loadtest/results/*.json', allowEmptyArchive: true }
  }
}
