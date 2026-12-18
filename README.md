# stream_stats

Rust (axum + sqlx/PostgreSQL) API storing Twitch/YouTube chat messages for analytics (`stats.gunlinux.ru`).

## Endpoints

- `GET /health` — `{status, timestamp, database}` (no auth, used for liveness)
- `GET /api/v1/messages?limit=100&offset=0` — list messages, newest first
- `POST /api/v1/messages` — create message (idempotent by `(source, message_id)`)
- `GET /api/v1/messages/{id}` — fetch message
- `DELETE /api/v1/messages/{id}` — delete message

All `/api/v1/*` routes require `Authorization: Bearer <API_TOKEN>`.

## Configuration

- `DATABASE_URL` — default `postgresql://postgres:postgres@localhost:5432/postgres`
- `API_TOKEN` — required, non-empty
- `API_PREFIX` — default `/api/v1`
- `CORS_ORIGINS` — comma-separated allowed origins
- `APP_NAME`, `ENVIRONMENT`, `DEBUG`
- `SENTRY_DSN`, `SENTRY_TRACES_SAMPLE_RATE`
- `HOST` / `PORT` — default `127.0.0.1:8001`

Schema is created/updated idempotently on startup.

## Development

```bash
make build
make test    # integration test runs when TEST_DATABASE_URL is set
make lint
make format
```

## Deployment

GitHub Actions (`CI` → `Deploy`) builds and pushes `gunlinuxloki/stream_stats:<sha>` and runs
`.github/deploy.sh` on `gunlinux.ru` (`stream_stats.service`, `--network host`).
