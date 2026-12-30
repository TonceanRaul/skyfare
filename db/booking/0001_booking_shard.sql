-- Booking shard schema: identical on every physical shard.
-- Inventory, holds and bookings are sharded by flight_id, so every write in the booking flow
-- (decrement seats, create hold, convert to booking) is a single-shard ACID transaction:
-- no distributed transactions. Each row stores its vshard so it can be moved during resharding.

-- One row per flight cabin with a seat counter. Booking = conditional decrement:
--   UPDATE flight_inventory SET available = available - n WHERE ... AND available >= n
-- Postgres row locks serialize concurrent buyers of the same flight; the CHECK makes overselling
-- impossible even if application code had a bug.
CREATE TABLE flight_inventory (
    flight_id    bigint      NOT NULL,
    cabin        text        NOT NULL CHECK (cabin IN ('economy', 'business')),
    vshard       smallint    NOT NULL,
    capacity     integer     NOT NULL,
    available    integer     NOT NULL,
    price_cents  integer     NOT NULL,
    departs_at   timestamptz NOT NULL,
    version      bigint      NOT NULL DEFAULT 0,
    PRIMARY KEY (flight_id, cabin),
    CHECK (available >= 0 AND available <= capacity)
) WITH (fillfactor = 80);   -- hot rows, updated constantly: leave free space for HOT updates
CREATE INDEX flight_inventory_vshard ON flight_inventory (vshard);

-- Seats held for 10 minutes while the customer pays.
CREATE TABLE holds (
    hold_id           bigint      PRIMARY KEY,
    vshard            smallint    NOT NULL,
    user_id           bigint      NOT NULL,
    flight_id         bigint      NOT NULL,
    cabin             text        NOT NULL,
    seats             integer     NOT NULL CHECK (seats BETWEEN 1 AND 9),
    unit_price_cents  integer     NOT NULL,
    status            text        NOT NULL DEFAULT 'active',   -- active | converted | expired
    expires_at        timestamptz NOT NULL,
    created_at        timestamptz NOT NULL DEFAULT now()
);
-- Partial index: only the (few) active holds are indexed, so the expiry sweeper's
-- `WHERE status = 'active' AND expires_at < now()` is tiny no matter how many old holds exist.
CREATE INDEX holds_active_expiry ON holds (expires_at) WHERE status = 'active';
CREATE INDEX holds_vshard ON holds (vshard);

CREATE TABLE bookings (
    booking_id       bigint      PRIMARY KEY,
    vshard           smallint    NOT NULL,
    user_id          bigint      NOT NULL,
    flight_id        bigint      NOT NULL,
    cabin            text        NOT NULL,
    seats            integer     NOT NULL,
    total_cents      bigint      NOT NULL,
    status           text        NOT NULL,   -- pending_payment | confirmed | payment_failed | cancelled
    hold_id          bigint      UNIQUE,
    idempotency_key  text,
    payment_id       text,
    passengers       jsonb       NOT NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    UNIQUE (user_id, idempotency_key)        -- a retried POST returns the same booking
);
CREATE INDEX bookings_flight ON bookings (flight_id);
CREATE INDEX bookings_vshard ON bookings (vshard);
-- Bookings arrive in time order, so created_at correlates with physical row order.
-- A BRIN index stores min/max per block range: ~1000x smaller than a B-tree, and good enough
-- for "bookings created last week" reports. (See docs/db-lab.md for the measured sizes.)
CREATE INDEX bookings_created_brin ON bookings USING brin (created_at);
-- The payment reconciler looks for bookings stuck in pending_payment.
CREATE INDEX bookings_pending ON bookings (updated_at) WHERE status = 'pending_payment';

-- "My bookings": a per-user index, sharded by user_id (not flight_id), maintained by the worker
-- from BookingConfirmed/Cancelled events. Without it, listing a user's bookings would mean
-- querying every shard (scatter-gather). It's eventually consistent: a new booking appears
-- here a moment after it is confirmed.
CREATE TABLE user_bookings (
    user_id      bigint      NOT NULL,
    booking_id   bigint      NOT NULL,
    vshard       smallint    NOT NULL,        -- vshard of user_id
    flight_id    bigint      NOT NULL,
    cabin        text        NOT NULL,
    seats        integer     NOT NULL,
    total_cents  bigint      NOT NULL,
    status       text        NOT NULL,
    created_at   timestamptz NOT NULL,
    PRIMARY KEY (user_id, booking_id)
);
-- Keyset pagination: WHERE user_id = ? AND (created_at, booking_id) < (?, ?) ORDER BY created_at DESC, booking_id DESC
CREATE INDEX user_bookings_recent ON user_bookings (user_id, created_at DESC, booking_id DESC);
CREATE INDEX user_bookings_vshard ON user_bookings (vshard);

-- Transactional outbox: events are written in the same transaction as the change they describe,
-- then a relay publishes them to NATS JetStream and deletes them.
CREATE TABLE outbox (
    id          bigserial   PRIMARY KEY,
    subject     text        NOT NULL,
    payload     jsonb       NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);
