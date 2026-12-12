FROM rust:1-bookworm AS builder
WORKDIR /src
COPY Cargo.toml hive-mind.md ./
COPY src ./src
COPY templates ./templates
COPY third-party ./third-party
COPY examples ./examples
RUN cargo build --release --no-default-features --bin hive-mind-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* && useradd -m -u 10001 hive
COPY --from=builder /src/target/release/hive-mind-server /usr/local/bin/hive-mind-server
RUN mkdir /data && chown hive:hive /data
USER hive
WORKDIR /data
ENV HIVE_BIND=0.0.0.0:8787
EXPOSE 8787
VOLUME ["/data"]
ENTRYPOINT ["hive-mind-server"]
