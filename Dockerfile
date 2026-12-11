# Tranche : image du serveur (API + PWA). La base et les couvertures vivent dans /data (volume).
FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY migrations migrations
COPY src src
RUN cargo build --release --locked

FROM debian:stable-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/tranche /usr/local/bin/tranche
COPY web /app/web
ENV TRANCHE_DATA=/data TRANCHE_WEB=/app/web TRANCHE_ADDR=0.0.0.0:8080
VOLUME /data
EXPOSE 8080
ENTRYPOINT ["tranche"]
CMD ["serve"]
