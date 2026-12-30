-- Simulated payment provider. One payment per booking (booking_id UNIQUE) makes charging idempotent:
-- if the booking service retries after a timeout, it gets the original result, not a second charge.
CREATE TABLE payments (
    payment_id    text        PRIMARY KEY,
    booking_id    bigint      NOT NULL UNIQUE,
    amount_cents  bigint      NOT NULL CHECK (amount_cents > 0),
    currency      char(3)     NOT NULL,
    status        text        NOT NULL,     -- authorized | declined | refunded
    decline_code  text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now()
);
