FROM rust:1.100-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY tests ./tests
COPY catalog.toml ./catalog.toml
RUN cargo test --locked && cargo build --locked --release
FROM ubuntu:26.04@sha256:6a06111c3b0a8600feadb270aec771dc239bf407b25625f93f44ab00e11f4d3c
RUN apt-get update && apt-get install -y --no-install-recommends libssl3t64 ca-certificates \
    && rm -rf /var/lib/apt/lists/* && useradd --uid 10001 --create-home worker
COPY --from=build /src/target/release/wifi-wordlists /usr/local/bin/wifi-wordlists
COPY catalog.toml /usr/local/bin/catalog.toml
USER 10001:10001
WORKDIR /home/worker
ENTRYPOINT ["/usr/local/bin/wifi-wordlists"]
CMD ["--help"]
