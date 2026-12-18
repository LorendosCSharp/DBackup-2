FROM rust:1-bookworm AS builder

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked --release

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates docker.io openssh-client rsync \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /build/target/release/dbackup /usr/local/bin/dbackup
COPY settings.yaml ./settings.yaml
COPY backups_configs ./backups_configs

ENTRYPOINT ["dbackup"]
