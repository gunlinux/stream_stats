use std::sync::Arc;
use std::time::Instant;

use axum::extract::{MatchedPath, Query, State};
use axum::http::header::{AUTHORIZATION, HOST, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgPool};
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer};

use crate::config::Config;
use crate::performance::{Perf, normalize_host, status_name};

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub perf: Option<Perf>,
}

impl AppState {
    pub fn record_db(&self, statement: &str, started: Instant) {
        if let Some(perf) = &self.perf {
            perf.record_db(statement, started);
        }
    }
}

#[derive(Debug)]
pub enum ApiError {
    NotFound(String),
    Unprocessable(String),
    Internal(String),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::NotFound(detail) => {
                (StatusCode::NOT_FOUND, Json(json!({ "detail": detail }))).into_response()
            }
            ApiError::Unprocessable(detail) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "detail": detail })),
            )
                .into_response(),
            ApiError::Internal(detail) => {
                tracing::error!("internal error: {detail}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "detail": "Internal Server Error" })),
                )
                    .into_response()
            }
        }
    }
}

#[derive(Debug, Serialize, FromRow)]
pub struct Message {
    pub id: i32,
    pub body: String,
    pub source: i32,
    pub message_id: String,
    pub author_id: String,
    pub author: String,
    pub stream_id: String,
    pub channel_id: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct MessageCreate {
    pub body: String,
    pub source: i32,
    pub message_id: String,
    pub author_id: String,
    #[serde(default)]
    pub author: String,
    pub stream_id: String,
    pub channel_id: String,
}

#[derive(Debug, Serialize)]
pub struct HealthCheck {
    pub status: &'static str,
    pub timestamp: DateTime<Utc>,
    pub database: &'static str,
}

const MESSAGE_COLUMNS: &str =
    "id, body, source, message_id, author_id, author, stream_id, channel_id, created_at";

pub fn router(state: AppState) -> Router {
    let prefix = state.config.api_prefix.clone();
    let api = Router::new()
        .route("/messages", get(list_messages).post(create_message))
        .route(
            "/messages/{message_id}",
            get(get_message).delete(delete_message),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));
    let api = if prefix.is_empty() || prefix == "/" {
        api
    } else {
        Router::new().nest(&prefix, api)
    };

    let cors = build_cors(&state.config.cors_origins);

    Router::new()
        .route("/health", get(health))
        .merge(api)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            perf_middleware,
        ))
        .layer(cors)
        .with_state(state)
}

fn build_cors(origins: &[String]) -> CorsLayer {
    let parsed: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();
    let allow_origin = if parsed.is_empty() {
        AllowOrigin::list(Vec::<HeaderValue>::new())
    } else {
        AllowOrigin::list(parsed)
    };
    CorsLayer::new()
        .allow_origin(allow_origin)
        .allow_credentials(true)
        .allow_methods(AllowMethods::mirror_request())
        .allow_headers(AllowHeaders::mirror_request())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn auth_middleware(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let token = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            let (scheme, token) = value.split_once(' ')?;
            if scheme.eq_ignore_ascii_case("bearer") {
                Some(token)
            } else {
                None
            }
        });

    let authorized = token
        .map(|token| constant_time_eq(token.as_bytes(), state.config.api_token.as_bytes()))
        .unwrap_or(false);

    if authorized {
        return next.run(req).await;
    }

    let mut response = (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "detail": "Invalid or missing API token" })),
    )
        .into_response();
    response
        .headers_mut()
        .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

async fn perf_middleware(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let Some(perf) = state.perf.clone() else {
        return next.run(req).await;
    };
    let started = Instant::now();
    let method = req.method().to_string();
    let host = normalize_host(req.headers().get(HOST).and_then(|v| v.to_str().ok()));
    let path = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| req.uri().path().to_string());

    let response = next.run(req).await;
    let duration = started.elapsed().as_secs_f64();
    perf.record(
        &format!("{host} {path}"),
        "http.server",
        &method,
        status_name(response.status().as_u16()),
        duration,
    );
    response
}

async fn health(State(state): State<AppState>) -> Json<HealthCheck> {
    let connected = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
        .is_ok();
    Json(HealthCheck {
        status: if connected { "healthy" } else { "unhealthy" },
        timestamp: Utc::now(),
        database: if connected {
            "connected"
        } else {
            "disconnected"
        },
    })
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    limit: Option<String>,
    offset: Option<String>,
}

async fn list_messages(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Vec<Message>>, ApiError> {
    let limit = match query.limit {
        Some(raw) => raw
            .parse::<i64>()
            .map_err(|_| ApiError::Unprocessable("limit must be an integer".into()))?,
        None => 100,
    };
    if !(1..=1000).contains(&limit) {
        return Err(ApiError::Unprocessable(
            "limit must be between 1 and 1000".into(),
        ));
    }
    let offset = match query.offset {
        Some(raw) => raw
            .parse::<i64>()
            .map_err(|_| ApiError::Unprocessable("offset must be an integer".into()))?,
        None => 0,
    };
    if offset < 0 {
        return Err(ApiError::Unprocessable("offset must be >= 0".into()));
    }

    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages ORDER BY created_at DESC, id DESC LIMIT $1 OFFSET $2"
    );
    let started = Instant::now();
    let rows = sqlx::query_as::<_, Message>(&sql)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| ApiError::Internal(err.to_string()))?;
    state.record_db(&sql, started);
    Ok(Json(rows))
}

async fn create_message(
    State(state): State<AppState>,
    Json(input): Json<MessageCreate>,
) -> Result<impl IntoResponse, ApiError> {
    if !(0..=1).contains(&input.source) {
        return Err(ApiError::Unprocessable(
            "source must be 0 (twitch) or 1 (youtube)".into(),
        ));
    }
    let now = Utc::now();
    let insert_sql = format!(
        "INSERT INTO messages (body, source, message_id, author_id, author, stream_id, channel_id, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (source, message_id) DO NOTHING \
         RETURNING {MESSAGE_COLUMNS}"
    );
    let started = Instant::now();
    let inserted = sqlx::query_as::<_, Message>(&insert_sql)
        .bind(&input.body)
        .bind(input.source)
        .bind(&input.message_id)
        .bind(&input.author_id)
        .bind(&input.author)
        .bind(&input.stream_id)
        .bind(&input.channel_id)
        .bind(now)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| ApiError::Internal(err.to_string()))?;
    state.record_db(&insert_sql, started);

    let message = match inserted {
        Some(message) => message,
        None => {
            let select_sql = format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages WHERE source = $1 AND message_id = $2"
            );
            let started = Instant::now();
            let existing = sqlx::query_as::<_, Message>(&select_sql)
                .bind(input.source)
                .bind(&input.message_id)
                .fetch_optional(&state.pool)
                .await
                .map_err(|err| ApiError::Internal(err.to_string()))?;
            state.record_db(&select_sql, started);
            existing.ok_or_else(|| {
                ApiError::Internal(format!(
                    "Failed to create message (source={}, message_id={})",
                    input.source, input.message_id
                ))
            })?
        }
    };

    Ok((StatusCode::CREATED, Json(message)))
}

async fn get_message(
    State(state): State<AppState>,
    axum::extract::Path(message_id): axum::extract::Path<i32>,
) -> Result<Json<Message>, ApiError> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE id = $1");
    let started = Instant::now();
    let message = sqlx::query_as::<_, Message>(&sql)
        .bind(message_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| ApiError::Internal(err.to_string()))?;
    state.record_db(&sql, started);
    match message {
        Some(message) => Ok(Json(message)),
        None => Err(ApiError::NotFound(format!(
            "Message {message_id} not found"
        ))),
    }
}

async fn delete_message(
    State(state): State<AppState>,
    axum::extract::Path(message_id): axum::extract::Path<i32>,
) -> Result<StatusCode, ApiError> {
    let started = Instant::now();
    let deleted = sqlx::query_scalar::<_, i32>("DELETE FROM messages WHERE id = $1 RETURNING id")
        .bind(message_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| ApiError::Internal(err.to_string()))?;
    state.record_db("DELETE FROM messages WHERE id = $1 RETURNING id", started);
    if deleted.is_some() {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!(
            "Message {message_id} not found"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    #[test]
    fn constant_time_compare_works() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secrex"));
        assert!(!constant_time_eq(b"secret", b"short"));
    }

    async fn request(
        app: &Router,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Option<serde_json::Value>,
    ) -> (StatusCode, axum::http::HeaderMap, String) {
        let mut builder = axum::http::Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let body = match body {
            Some(value) => {
                builder = builder.header("content-type", "application/json");
                Body::from(value.to_string())
            }
            None => Body::empty(),
        };
        let response = app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8_lossy(&bytes).to_string())
    }

    #[tokio::test]
    async fn messages_api_flow() {
        let Ok(database_url) = std::env::var("TEST_DATABASE_URL") else {
            return;
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&database_url)
            .await
            .unwrap();
        crate::db::apply_schema(&pool).await.unwrap();
        sqlx::query("TRUNCATE messages RESTART IDENTITY")
            .execute(&pool)
            .await
            .unwrap();

        let config = Config {
            database_url,
            app_name: "test".into(),
            environment: "test".into(),
            debug: false,
            sentry_dsn: String::new(),
            sentry_traces_sample_rate: 1.0,
            api_prefix: "/api/v1".into(),
            api_token: "test-api-token".into(),
            cors_origins: vec!["http://localhost:8000".into()],
            host: "127.0.0.1".into(),
            port: 0,
        };
        let app = router(AppState {
            pool,
            config: Arc::new(config),
            perf: None,
        });

        let (status, _, text) = request(&app, "GET", "/health", None, None).await;
        assert_eq!(status, StatusCode::OK);
        let health: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(health["status"], "healthy");
        assert_eq!(health["database"], "connected");

        let (status, headers, _) = request(&app, "GET", "/api/v1/messages", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(headers.get("www-authenticate").unwrap(), "Bearer");

        let payload = json!({
            "body": "Hello world",
            "source": 0,
            "message_id": "ext-msg-1",
            "author_id": "user-123",
            "author": "Viewer",
            "stream_id": "stream-456",
            "channel_id": "channel-789",
        });
        let (status, _, text) = request(
            &app,
            "POST",
            "/api/v1/messages",
            Some("test-api-token"),
            Some(payload.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let created: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(created["author"], "Viewer");
        let id = created["id"].as_i64().unwrap();

        let (status, _, text) = request(
            &app,
            "POST",
            "/api/v1/messages",
            Some("test-api-token"),
            Some(payload),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let duplicate: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(duplicate["id"], id);

        let (status, _, text) = request(
            &app,
            "GET",
            "/api/v1/messages?limit=10&offset=0",
            Some("test-api-token"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let list: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["id"], id);

        let (status, _, _) = request(
            &app,
            "POST",
            "/api/v1/messages",
            Some("test-api-token"),
            Some(json!({
                "body": "x",
                "source": 2,
                "message_id": "bad",
                "author_id": "u",
                "stream_id": "s",
                "channel_id": "c",
            })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let (status, _, text) = request(
            &app,
            "GET",
            "/api/v1/messages/999999",
            Some("test-api-token"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(text.contains("not found"));

        let (status, _, _) = request(
            &app,
            "DELETE",
            &format!("/api/v1/messages/{id}"),
            Some("test-api-token"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, _, _) = request(
            &app,
            "DELETE",
            &format!("/api/v1/messages/{id}"),
            Some("test-api-token"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
