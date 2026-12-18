# AGENTS.md

Instructional context for AI agents and contributors working in this repository.

## Project Overview

Rust web API (axum + sqlx/PostgreSQL) storing Twitch/YouTube chat messages for analytics at **https://stats.gunlinux.ru**.

- Health endpoint `GET /health` is unauthenticated.
- `/api/v1/messages` CRUD is protected by a static bearer token (`API_TOKEN`, required and non-empty — the service fails to start otherwise).
- Messages are created idempotently by the unique `(source, message_id)` pair.

## Tech Stack

| Concern | Tool |
| --- | --- |
| Language | Rust 2024 edition |
| Web framework | axum 0.8 + tower-http CORS |
| Database | PostgreSQL via sqlx 0.8 (`runtime-tokio-rustls`) |
| Config | environment variables + `.env` via `dotenvy` |
| Sentry | `sentry` 0.40 + custom performance envelopes compatible with `bugs.gunlinux.ru` |
| Testing | `cargo test` (unit tests + one Postgres integration test gated by `TEST_DATABASE_URL`) |
| Lint/format | `cargo fmt`, `cargo clippy --all-targets --locked -- -D warnings` |

## Project Structure

```
├── src/
│   ├── main.rs          # startup: config, tracing, Sentry, DB wait/schema, server
│   ├── config.rs        # env configuration
│   ├── db.rs            # Postgres pool retry + idempotent schema setup
│   ├── api.rs           # messages routes, bearer auth, CORS, health, perf middleware, tests
│   └── performance.rs   # Sentry envelope builder/sender
├── deploy/stream_stats.service
├── Dockerfile           # multi-stage Rust build
├── Cargo.toml / Cargo.lock
├── env.example
├── README.md            # access, endpoints, production layout, deployment
└── Makefile
```

## Building & Running

```bash
make build     # cargo build --release --locked
make test      # cargo test --locked
make lint      # cargo fmt --check && clippy -D warnings
make format    # cargo fmt
```

The integration test (`messages_api_flow`) runs when `TEST_DATABASE_URL` points at a reachable Postgres database; otherwise it returns early. CI starts a `postgres:16` service and sets `TEST_DATABASE_URL`.

## Configuration

Read in `src/config.rs` from the environment (`.env` loaded at startup):

- `DATABASE_URL` — default `postgresql://postgres:postgres@localhost:5432/postgres`
- `API_TOKEN` — required, non-empty; missing/blank fails startup
- `API_PREFIX` — default `/api/v1`
- `CORS_ORIGINS` — comma-separated origins (credentials enabled)
- `APP_NAME`, `ENVIRONMENT`, `DEBUG`
- `SENTRY_DSN`, `SENTRY_TRACES_SAMPLE_RATE`
- `HOST` / `PORT` — default `127.0.0.1:8001`

## Conventions

- Keep the `/health` response shape `{status, timestamp, database}` and the `/api/v1/messages` JSON shape stable — `stream_stats_consumer` writes to this API.
- Keep `POST /api/v1/messages` idempotent via the unique index on `(source, message_id)`; duplicates must return the existing row with `201`.
- Schema changes must be idempotent and non-destructive on startup (`CREATE TABLE IF NOT EXISTS`, `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`, `CREATE INDEX IF NOT EXISTS`); the existing production database already contains data.
- Use sqlx bind parameters (`$1`, `$2`, ...), never SQL string interpolation of values.
- Bearer auth compares tokens in constant time; `/health` stays open.
- Errors: `401` with `WWW-Authenticate: Bearer`, `404 {"detail":"Message <id> not found"}`, `422` for validation failures.
- Keep `cargo fmt`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo test --locked` green.

## Production

- URL: `https://stats.gunlinux.ru` (nginx → `127.0.0.1:8001`)
- Host `gunlinux.ru`, checkout `/home/loki/projects/stream_stats`, env `/home/loki/projects/stream_stats/.env`
- Unit `stream_stats.service`, container `stream_stats` (`gunlinuxloki/stream_stats:<sha7>`, `--network host`)
- DB: Postgres container `db` at `127.0.0.1:5433`, database `stream_stats`
- Push to `main` → GitHub Actions `CI` → `Deploy to Server` (image build/push + SSH deploy script)
- Never commit real tokens or `.env`; never run destructive schema changes against production.
