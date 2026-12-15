# Captures API

Rust HTTP API service for Captures. Stateless — no database, no accounts, and no authentication.

## Endpoints

| Route | Behavior |
| --- | --- |
| `GET /health`, `GET /api/health` | Process readiness (`{"status":"ok"}`) |
| `GET /api/updates/preview` | Cached proxy for the public `latest.json` updater feed (60s TTL, stale-on-error fallback) |
| `POST /api/feedback`, `OPTIONS /api/feedback` | Rate-limited in-app feedback and redacted crash-summary relay to Discord |

## Runtime configuration

| Variable | Meaning |
| --- | --- |
| `CAPTURES_API_BIND` | Bind address; defaults to `127.0.0.1:3001` (`0.0.0.0:3001` in Docker) |
| `DISCORD_WEBHOOK_URL` | Optional Discord HTTPS webhook for `/api/feedback`; returns 503 when unset |
| `RUST_LOG` | Optional `tracing` log filter; defaults to `info` |

## Local run & test

```sh
cargo test -p captures-api
cargo run -p captures-api
```

## Production image

The `AWS API image` workflow builds `apps/api/Dockerfile` for `linux/arm64`, verifies `/health`, `/api/health`, and `/api/feedback` inside the container, publishes `api-<git-sha>` to ECR, and dispatches `Ship` in `joswayski/infrastructure`.
