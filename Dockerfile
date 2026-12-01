FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p relay

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 handoff && mkdir -p /data/dist && chown -R handoff /data && chmod 700 /data
COPY --from=build /src/target/release/relay /usr/local/bin/relay
ENV HANDOFF_BIND=0.0.0.0:8787 HANDOFF_DB=/data/relay.redb HANDOFF_DIST=/data/dist
USER handoff
VOLUME /data
EXPOSE 8787
CMD ["relay"]
