# SkyFare

A flight search and booking platform built as Rust microservices, with sharded and replicated PostgreSQL, event
streaming, Kubernetes, Terraform and CI/CD. It is a learning and portfolio project: the airline data is generated and
payments are simulated, but the hard parts (no overselling, safe retries, millions of rows) are real and tested.

![CI](https://github.com/TonceanRaul/skyfare/actions/workflows/ci.yml/badge.svg)

```mermaid
flowchart LR
  U[Browser] --> G[gateway<br/>routing, rate limit]
  G --> I[identity] --> CDB[(core DB<br/>users, payments)]
  G --> S[search] --> V[(Valkey cache)]
  S --> CR[(catalog replica)]
  G --> B[booking] --> S0[(booking shard 0)] & S1[(booking shard 1)]
  B --> P[payment<br/>internal only] --> CDB
  B -- outbox --> N{{NATS JetStream}} --> W[worker]
  W --> CP[(catalog primary)] -. streaming replication .-> CR
  W --> S0 & S1
```

## What it demonstrates

| Problem | Solution | Evidence |
|---|---|---|
| 300 people want the last 32 seats | One conditional `UPDATE` holds the row lock for a single statement | Exactly 32 won, 268 got a clean "sold out", 0 errors |
| Double click, network retry | Idempotency keys, enforced by a unique index | Smoke test sends two identical bookings at once and gets one |
| Crash between payment and confirmation | Saga with a reconciler; events through a transactional outbox | [architecture](docs/architecture.md) |
| Millions of bookings | 256 virtual shards over N databases; the booking ID says where it lives | 4.7M bookings, shards balanced within 0.3% |
| Fast reads | Composite B-tree indexes, monthly partitions, keyset pagination, a read replica, a cache | [measured query plans](docs/database.md) |
| "Did we lose or oversell a seat?" | [`verify-inventory.sh`](scripts/verify-inventory.sh) recounts every flight on every shard | Runs after the load in every CI build |

## Run it

You need Docker. The first build takes several minutes.

```bash
docker buildx bake --load
docker compose -f deploy/compose/docker-compose.yml up -d
docker compose -f deploy/compose/docker-compose.yml run --rm seed --scale tiny
```

Open <http://localhost:8080> and sign in as `user1@example.com` / `password123`. Seed scales are `tiny` (5k users),
`small` (200k users, 4.7M bookings, a few minutes), `medium` and `large`.

On Windows, run the scripts below in Git Bash.

```bash
scripts/loadtest.sh smoke         # one full customer journey
scripts/loadtest.sh flash_sale    # 300 buyers, one flight
scripts/loadtest.sh mixed         # 200 concurrent users
scripts/verify-inventory.sh       # prove no seat was oversold or lost
scripts/kind-up.sh                # the same system on local Kubernetes: http://localhost:8088
```

## Documentation

- [Architecture](docs/architecture.md): services, the booking flow, failure handling, known limits
- [Database design](docs/database.md): sharding, partitioning, indexes, measurements
- [CI/CD](docs/cicd.md): GitHub Actions and Jenkins
- [AWS](docs/aws.md): deploying to EKS, what it costs, tearing it down

## Layout

```
crates/      Rust services (gateway, identity, search, booking, payment, worker), shared code, data generator
db/          SQL migrations, one folder per database
deploy/      Dockerfile, Compose, Helm chart, kind, Jenkins
infra/       Terraform: network, EKS, ECR, platform add-ons
loadtest/    k6 scenarios
scripts/     run, test, deploy; scripts/ci is shared by GitHub Actions and Jenkins
```
