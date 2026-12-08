FROM rust:1.100.0-bookworm AS builder
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends jq \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
RUN cargo build --locked --release --bins
COPY tests/ tests/
RUN cargo test --locked --release --test istio --no-run --message-format=json > /tmp/artifacts && \
    install "$(jq -r 'select(.reason == "compiler-artifact" and .target.kind == ["test"] and .target.name == "istio") | .executable' /tmp/artifacts)" /usr/local/bin/istio-test

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /build/target/release/tonic-xds-client /usr/local/bin/
COPY --from=builder /build/target/release/greeter_server /usr/local/bin/
COPY --from=builder /usr/local/bin/istio-test /usr/local/bin/
CMD ["greeter_server"]
