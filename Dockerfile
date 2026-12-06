FROM rust:1-slim AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY migrations ./migrations
COPY src ./src
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /data
COPY --from=build /app/target/release/boolbot /usr/local/bin/boolbot
ENV DATABASE_URL=sqlite:///data/boolbot.db
VOLUME /data
CMD ["boolbot"]
