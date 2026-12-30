# syntax=docker/dockerfile:1.7
# One Dockerfile, one target per service:  docker build -f deploy/docker/Dockerfile --target booking .
#
# Stage 1-2 (cargo-chef): compile only the dependencies, as their own cached layer. Changing
# application code then rebuilds in seconds instead of recompiling ~300 crates.
FROM lukemathwalker/cargo-chef:latest-rust-1.98-slim-bookworm AS chef
WORKDIR /app

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json
COPY . .
RUN cargo build --release --locked --bins

# Quality gate: docker build --target check .   (used by Jenkins; GitHub Actions runs the same commands natively)
FROM rust:1.98-slim-bookworm AS check
WORKDIR /app
RUN rustup component add rustfmt clippy
COPY . .
RUN cargo fmt --all -- --check \
 && cargo clippy --workspace --all-targets --locked -- -D warnings \
 && cargo test --workspace --locked

# Runtime: distroless = no shell, no package manager, runs as a non-root user. ~30 MB images,
# and almost nothing for an attacker (or a CVE scanner) to find.
FROM gcr.io/distroless/cc-debian13:nonroot AS runtime
WORKDIR /app
# Numeric, so Kubernetes can verify runAsNonRoot (it cannot resolve user names).
USER 65532:65532
ENTRYPOINT ["/app/service"]

FROM runtime AS gateway
COPY --from=builder /app/target/release/gateway /app/service
COPY web /app/web
ENV WEB_DIR=/app/web PORT=8080
EXPOSE 8080

FROM runtime AS identity
COPY --from=builder /app/target/release/identity /app/service
ENV PORT=8081
EXPOSE 8081

FROM runtime AS search
COPY --from=builder /app/target/release/search /app/service
ENV PORT=8082
EXPOSE 8082

FROM runtime AS booking
COPY --from=builder /app/target/release/booking /app/service
ENV PORT=8083
EXPOSE 8083

FROM runtime AS payment
COPY --from=builder /app/target/release/payment /app/service
ENV PORT=8084
EXPOSE 8084

FROM runtime AS worker
COPY --from=builder /app/target/release/worker /app/service
ENV PORT=8085
EXPOSE 8085

FROM runtime AS seed
COPY --from=builder /app/target/release/seed /app/service
