# Sample Dockerfile fixture for rrg tier-2 tests.
FROM rust:1.100 AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
RUN cargo fetch && \
    cargo build --release && \
    cp target/release/rrg /usr/local/bin/rrg
COPY src/ ./src/
RUN cargo build --release
FROM debian:bookworm-slim
COPY --from=builder /usr/local/bin/rrg /usr/local/bin/rrg
ENV RUST_LOG=info
EXPOSE 8080
CMD ["rrg", "--help"]
