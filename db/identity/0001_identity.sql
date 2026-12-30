-- Users, HASH-partitioned into 8 partitions by user_id. (Partitioning = one database split into
-- smaller tables; sharding = rows spread over several databases. This service shows the first,
-- the booking service the second.)
CREATE SEQUENCE users_id_seq;

CREATE TABLE users (
    user_id        bigint      NOT NULL DEFAULT nextval('users_id_seq'),
    email          text        NOT NULL,
    full_name      text        NOT NULL,
    password_hash  text        NOT NULL,
    created_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id)
) PARTITION BY HASH (user_id);

DO $$
BEGIN
    FOR i IN 0..7 LOOP
        EXECUTE format('CREATE TABLE users_p%s PARTITION OF users FOR VALUES WITH (MODULUS 8, REMAINDER %s)', i, i);
    END LOOP;
END $$;

-- A UNIQUE constraint on a partitioned table must include the partition key, so "each email
-- is used once" can't be a constraint on users. A separate lookup table enforces it (and makes
-- login a primary-key lookup: email -> user_id -> one partition).
CREATE TABLE user_emails (
    email    text   PRIMARY KEY,
    user_id  bigint NOT NULL
);
