# syntax=mirror.gcr.io/docker/dockerfile:1

# Build from the repository root: docker build -f apps/api/Dockerfile -t captures-api .
FROM mirror.gcr.io/library/rust:1.94-bookworm AS manifests
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY apps/api/Cargo.toml apps/api/Cargo.toml
COPY crates crates
# Keep workspace manifests and vendored crates intact so `cargo --locked`
# resolves without invalidating on desktop crate source edits.
RUN find crates -mindepth 2 -maxdepth 2 -not -path 'crates/vendor/*' -not -name 'Cargo.toml' -exec rm -rf {} + \
    && for f in crates/captures-*/Cargo.toml; do \
         d="$(dirname "$f")"; \
         mkdir -p "$d/src"; \
         touch "$d/src/lib.rs"; \
       done \
    && find /src -exec touch -h -d '@0' {} +

FROM mirror.gcr.io/library/rust:1.94-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends lld \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=manifests /src /app
COPY apps/api/src apps/api/src
RUN --mount=type=cache,id=captures-api-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=captures-api-cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=captures-api-target,target=/app/target \
    CARGO_INCREMENTAL=0 \
    CARGO_PROFILE_RELEASE_LTO=thin \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=4 \
    CARGO_PROFILE_RELEASE_STRIP=symbols \
    RUSTFLAGS="-C link-arg=-fuse-ld=lld" \
    cargo build --locked --release -p captures-api \
    && mkdir -p /out \
    && cp target/release/captures-api /out/captures-api

FROM mirror.gcr.io/library/debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 captures
COPY --from=build /out/captures-api /usr/local/bin/captures-api
USER captures
ENV CAPTURES_API_BIND=0.0.0.0:3001
EXPOSE 3001
ENTRYPOINT ["captures-api"]
