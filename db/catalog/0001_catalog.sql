-- Flight catalog: read-heavy (search), so it runs as a primary + streaming read replica(s).
-- Writes: the seeder, and the worker updating seat counts from booking events.

CREATE TABLE airports (
    iata     char(3) PRIMARY KEY,
    name     text NOT NULL,
    city     text NOT NULL,
    country  char(2) NOT NULL,
    lat      double precision NOT NULL,
    lon      double precision NOT NULL,
    tz       text NOT NULL
);
-- B-tree on lower(city) with text_pattern_ops: lets `lower(city) LIKE 'lon%'` (autocomplete)
-- use the index. A plain B-tree under a non-C collation can't serve LIKE prefixes.
CREATE INDEX airports_city_prefix ON airports (lower(city) text_pattern_ops);

-- Flights are RANGE-partitioned by month: queries always name a date, so the planner only
-- touches one partition (partition pruning), each partition's indexes stay small enough to
-- stay in RAM, and old months can be detached/dropped instantly instead of DELETEd row by row.
--
-- flight_id encodes the departure date: flight_id = days_since_2000_01_01 * 1_000_000 + n,
-- so a lookup by id alone can still be routed to the right partition.
CREATE TABLE flights (
    flight_id             bigint      NOT NULL,
    departure_date        date        NOT NULL,
    flight_no             text        NOT NULL,
    origin                char(3)     NOT NULL REFERENCES airports,
    destination           char(3)     NOT NULL REFERENCES airports,
    departs_at            timestamptz NOT NULL,
    arrives_at            timestamptz NOT NULL,
    aircraft              text        NOT NULL,
    economy_price_cents   integer     NOT NULL,
    business_price_cents  integer     NOT NULL,
    economy_available     integer     NOT NULL,
    business_available    integer     NOT NULL,
    economy_version       bigint      NOT NULL DEFAULT 0,   -- last applied inventory version per cabin:
    business_version      bigint      NOT NULL DEFAULT 0,   -- events can arrive out of order
    status                text        NOT NULL DEFAULT 'scheduled',
    PRIMARY KEY (departure_date, flight_id)   -- a partitioned table's PK must contain the partition key
) PARTITION BY RANGE (departure_date);

-- The search query is `WHERE origin = ? AND destination = ? AND departure_date = ? ORDER BY departs_at`.
-- A composite B-tree in exactly that column order answers it with one index range scan, already sorted
-- (flight_id last = tie-breaker for keyset pagination),
-- so there is no sort step and `LIMIT 20` stops after 20 entries.
--
-- The seat counts are deliberately NOT in the index (no INCLUDE): they change on every booking, and
-- updating an indexed column prevents HOT updates (an update that stays inside the same heap page
-- and touches no index). Keeping mutable columns out of indexes + fillfactor 90 keeps updates cheap.
CREATE INDEX flights_search ON flights (origin, destination, departure_date, departs_at, flight_id);

-- Monthly partitions, created ahead of time. The worker calls this daily so there is always a
-- partition for the next 18 months.
CREATE OR REPLACE FUNCTION ensure_flight_partitions(from_month date, months int) RETURNS int
LANGUAGE plpgsql AS $$
DECLARE
    start_d date;
    created int := 0;
    part    text;
BEGIN
    FOR i IN 0 .. months - 1 LOOP
        start_d := (date_trunc('month', from_month) + make_interval(months => i))::date;
        part := format('flights_%s', to_char(start_d, 'YYYY_MM'));
        IF to_regclass(part) IS NULL THEN
            EXECUTE format('CREATE TABLE %I PARTITION OF flights FOR VALUES FROM (%L) TO (%L) WITH (fillfactor = 90)',
                           part, start_d, (start_d + interval '1 month')::date);
            created := created + 1;
        END IF;
    END LOOP;
    RETURN created;
END $$;

SELECT ensure_flight_partitions((current_date - interval '2 months')::date, 20);
