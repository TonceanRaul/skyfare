# Architecture

| Service | Job | Data |
|---|---|---|
| gateway | Only public entry point. Routes `/api`, serves the web UI, rate limits per user or IP | Valkey |
| identity | Sign-up, login (Argon2), JWTs | `identity`, users hash-partitioned 8 ways |
| search | Airports, flight search, fare calendar. Read-only | catalog replica, Valkey |
| booking | Seat holds, bookings, cancellation | booking shards |
| payment | Simulated card processor. Never exposed publicly | `payments` |
| worker | Applies events to the read models, triggers refunds, creates partitions | catalog primary, booking shards |

## Buying a ticket

```mermaid
sequenceDiagram
  participant C as Customer
  participant B as booking
  participant D as shard
  participant P as payment
  participant W as worker
  C->>B: hold 2 seats
  B->>D: UPDATE ... available >= 2, insert hold + event (one statement)
  B-->>C: held until it expires
  C->>B: book (Idempotency-Key)
  B->>D: booking = pending_payment, hold = converted
  B->>P: charge (no database lock held)
  P-->>B: authorized
  B->>D: booking = confirmed + event
  B-->>C: 201
  D-->>W: event, via the outbox and NATS
  W->>W: update search results and "my bookings"
```

## What happens when things fail

| Failure | Result |
|---|---|
| Customer never pays | A sweeper releases the expired hold's seats |
| Card declined | Booking becomes `payment_failed`, seats are released |
| Crash or timeout during payment | Booking stays `pending_payment`; a reconciler asks payment what happened and finishes it |
| NATS is down | Bookings still work. Events wait in the outbox table and are sent later |
| An event arrives twice or out of order | Handlers are idempotent and seat counts carry a version, so old ones are ignored |
| Valkey is down | Search goes to the database and rate limiting is off |
| One booking shard is down | Its flights can't be booked. The booking service also reports itself not ready (see limits) |

## Consistency

The booking shard is the truth. Search results come from a copy that is updated by events, replicated and cached for
30 seconds, so a search can show a seat that is already gone. The hold is what decides, and it answers "sold out".

## Known limits

- **Readiness is all-or-nothing.** `booking` is ready only if every shard answers, so one lost shard takes all booking
  traffic out of rotation. With many shards, a per-shard circuit breaker would be better.
- **Single instances.** NATS, Valkey and the `core` database run one copy each to keep the cluster cheap. Production
  would use three NATS nodes and a replicated core database.
- **No backups are configured.** The AWS environment is disposable.
- **Not built:** real payments, email, multi-leg trips, metrics dashboards (every service does expose `/metrics`).
