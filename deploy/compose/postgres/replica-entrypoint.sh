#!/bin/bash
# Streaming read replica: on first start, clone the primary with pg_basebackup (-R writes the
# standby config), then run as a hot standby that serves read-only queries.
set -euo pipefail
if [ ! -s "$PGDATA/PG_VERSION" ]; then
  echo "replica: waiting for primary ${PRIMARY_HOST}"
  until pg_isready -h "$PRIMARY_HOST" -U "$POSTGRES_USER" -q; do sleep 1; done
  sleep 2  # let the primary finish its init scripts (replication role)
  mkdir -p "$PGDATA" && chown -R postgres:postgres "$(dirname "$PGDATA")" && chmod 700 "$PGDATA"
  until gosu postgres env PGPASSWORD="$REPLICATION_PASSWORD" \
      pg_basebackup -h "$PRIMARY_HOST" -U replicator -D "$PGDATA" -Fp -Xs -P -R; do
    echo "replica: base backup failed, retrying"; rm -rf "${PGDATA:?}"/*; sleep 2
  done
fi
# hot_standby_feedback: stops the primary vacuuming rows a long replica query still needs
# (otherwise such queries get cancelled with "conflict with recovery").
exec docker-entrypoint.sh postgres -c hot_standby=on -c hot_standby_feedback=on "$@"
