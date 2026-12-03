FROM rust:1.93-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY tests ./tests
COPY catalog.toml ./catalog.toml
RUN cargo test --locked && cargo build --locked --release
FROM ubuntu:26.04@sha256:d66b366dac61b575bee2aef07e9c26e8070096fbe84a3d4d3eb0da069b5d76db
RUN apt-get update && apt-get install -y --no-install-recommends libssl3t64 ca-certificates \
    && rm -rf /var/lib/apt/lists/* && useradd --uid 10001 --create-home worker
COPY --from=build /src/target/release/wifi-wordlists /usr/local/bin/wifi-wordlists
COPY catalog.toml /usr/local/bin/catalog.toml
USER 10001:10001
WORKDIR /home/worker
ENTRYPOINT ["/usr/local/bin/wifi-wordlists"]
CMD ["--help"]
