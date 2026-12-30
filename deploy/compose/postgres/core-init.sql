-- One Postgres server, one database per service (identity, payments): services never share tables.
CREATE DATABASE identity;
CREATE DATABASE payments;
