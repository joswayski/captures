# Build from the repository root: docker build -f apps/api/Dockerfile -t captures-api .
FROM rust:1.94-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY apps/api apps/api
COPY crates crates
RUN CARGO_PROFILE_RELEASE_LTO=thin \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
    CARGO_PROFILE_RELEASE_STRIP=symbols \
    cargo build --locked --release -p captures-api

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 captures
COPY --from=build /app/target/release/captures-api /usr/local/bin/captures-api
USER captures
ENV CAPTURES_API_BIND=0.0.0.0:3001
EXPOSE 3001
ENTRYPOINT ["captures-api"]
