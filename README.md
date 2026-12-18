# stream_stats

Rust (axum + sqlx/PostgreSQL) API storing Twitch/YouTube chat messages for analytics.

Production: **https://stats.gunlinux.ru** (health check: https://stats.gunlinux.ru/health).

## Quick access

- **Public URL:** `https://stats.gunlinux.ru` (nginx → `127.0.0.1:8001` on `gunlinux.ru`)
- **Health (no auth):** `curl https://stats.gunlinux.ru/health`
- **API base:** `/api/v1` (configurable via `API_PREFIX`)
- **Auth:** every `/api/v1/*` request needs `Authorization: Bearer <API_TOKEN>`.
  The token lives in `/home/loki/projects/stream_stats/.env` (mode 600) on `gunlinux.ru`.
  Requests with a missing/invalid token get `401` and `WWW-Authenticate: Bearer`.
- **SSH host:** `ssh -p 187 loki@gunlinux.ru`

```bash
# health
curl -s https://stats.gunlinux.ru/health

# get the token without printing it to logs, then call the API
TOKEN=$(ssh -p 187 loki@gunlinux.ru "grep '^API_TOKEN=' /home/loki/projects/stream_stats/.env | cut -d= -f2-")
curl -s -H "Authorization: Bearer $TOKEN" \
  'https://stats.gunlinux.ru/api/v1/messages?limit=10&offset=0'

# create a message (idempotent by source + message_id)
curl -s -X POST https://stats.gunlinux.ru/api/v1/messages \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{
    "body": "Hello world",
    "source": 0,
    "message_id": "ext-msg-1",
    "author_id": "user-123",
    "author": "Viewer",
    "stream_id": "stream-456",
    "channel_id": "channel-789"
  }'

# fetch / delete by id
curl -s -H "Authorization: Bearer $TOKEN" https://stats.gunlinux.ru/api/v1/messages/1
curl -s -X DELETE -H "Authorization: Bearer $TOKEN" https://stats.gunlinux.ru/api/v1/messages/1
```

`source`: `0` = Twitch, `1` = YouTube.

## Endpoints

| Method | Path | Auth | Description |
| --- | --- | --- | --- |
| GET | `/health` | no | `{status, timestamp, database}`; `status` is `healthy`/`unhealthy`, `database` is `connected`/`disconnected` |
| GET | `/api/v1/messages?limit=100&offset=0` | Bearer | messages newest first (`created_at DESC, id DESC`); `limit` 1..1000 |
| POST | `/api/v1/messages` | Bearer | create message, `201`; duplicate `(source, message_id)` returns the existing row |
| GET | `/api/v1/messages/{id}` | Bearer | fetch message; `404 {"detail":"Message <id> not found"}` |
| DELETE | `/api/v1/messages/{id}` | Bearer | delete message; `204` or `404` |

Message JSON:

```json
{
  "id": 1,
  "body": "Hello world",
  "source": 0,
  "message_id": "ext-msg-1",
  "author_id": "user-123",
  "author": "Viewer",
  "stream_id": "stream-456",
  "channel_id": "channel-789",
  "created_at": "2026-12-18T07:24:29.471695Z"
}
```

## Production layout

- **Host:** `gunlinux.ru`
- **Repo checkout:** `/home/loki/projects/stream_stats`
- **Env file:** `/home/loki/projects/stream_stats/.env` (mode 600)
- **Systemd unit:** `stream_stats.service` (`deploy/stream_stats.service`)
- **Container:** `stream_stats`, image `gunlinuxloki/stream_stats:<sha7>`, `--network host`
- **Bind:** `127.0.0.1:8001` (`HOST=127.0.0.1`, `PORT=8001`)
- **nginx:** `https://stats.gunlinux.ru` → upstream `stream_stats_api` / `127.0.0.1:8001`
- **PostgreSQL:** container `db` (`postgres:18.4`) on `127.0.0.1:5433`, database `stream_stats`
- **Schema:** created/updated idempotently on startup (`messages` table, `author` column, unique index `(source, message_id)`); existing data is preserved and no destructive migrations run
- **Sentry:** project `/8` (`SENTRY_DSN` in `.env`); WARNING/ERROR logs and performance transactions report to `bugs.gunlinux.ru`

## Configuration

Environment variables (also in `env.example`):

- `DATABASE_URL` — default `postgresql://postgres:postgres@localhost:5432/postgres`
- `API_TOKEN` — required, non-empty (startup fails otherwise)
- `API_PREFIX` — default `/api/v1`
- `CORS_ORIGINS` — comma-separated allowed origins (credentials enabled)
- `APP_NAME`, `ENVIRONMENT`, `DEBUG`
- `SENTRY_DSN`, `SENTRY_TRACES_SAMPLE_RATE`
- `HOST` / `PORT` — default `127.0.0.1:8001`

## Development

```bash
make build
make test    # integration test runs when TEST_DATABASE_URL is set
make lint
make format
```

## Deployment / operations

Pushing to `main` runs GitHub Actions `CI` (fmt, clippy, tests with Postgres), then `Deploy to Server` builds and
pushes `gunlinuxloki/stream_stats:<sha7>` and executes `.github/deploy.sh` on `gunlinux.ru`, which resets the
checkout, installs/restarts `stream_stats.service`, and verifies the container is running.

```bash
ssh -p 187 loki@gunlinux.ru 'systemctl status stream_stats.service'
ssh -p 187 loki@gunlinux.ru 'journalctl -u stream_stats.service -n 100 --no-pager'
ssh -p 187 loki@gunlinux.ru 'sudo systemctl restart stream_stats.service'
```

Rollback: set the desired image tag in the unit (`deploy/stream_stats.service`) or redeploy a previous commit.
