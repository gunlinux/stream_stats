//! Sentry performance envelopes compatible with bugs.gunlinux.ru.
//!
//! bugs.gunlinux.ru reads `timestamp` as an RFC 3339 string for display, but
//! computes duration as `(timestamp.as_f64() or 0.0 - start_timestamp)`. We keep
//! `timestamp` as RFC 3339 and encode the measured duration as a negative
//! `start_timestamp`, so the tracker stores the real millisecond duration while
//! Last Seen keeps working.

use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use rand::random;
use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::timeout;
use uuid::Uuid;

pub const SERVICE_HOST: &str = "stats.gunlinux.ru";
pub const RELEASE: &str = "stream-stats@0.1.0";

pub fn status_name(status: u16) -> &'static str {
    match status {
        401 => "unauthenticated",
        403 => "permission_denied",
        404 => "not_found",
        409 => "already_exists",
        429 => "resource_exhausted",
        400..=499 => "invalid_argument",
        501 => "unimplemented",
        503 => "unavailable",
        500..=599 => "internal_error",
        200..=299 => "ok",
        _ => "unknown_error",
    }
}

pub fn normalize_host(host: Option<&str>) -> String {
    let Some(host) = host.filter(|h| !h.is_empty()) else {
        return SERVICE_HOST.to_string();
    };
    let host = host.split(':').next().unwrap_or("");
    if matches!(host, "127.0.0.1" | "localhost" | "stream_stats") {
        SERVICE_HOST.to_string()
    } else {
        host.to_string()
    }
}

pub fn db_transaction_name(statement: &str) -> String {
    let clean = statement.replace('"', " ");
    let tokens: Vec<&str> = clean.split_whitespace().collect();
    let op = tokens
        .first()
        .map(|t| t.to_ascii_uppercase())
        .unwrap_or_else(|| "QUERY".to_string());
    let mut table = None;
    for pair in tokens.windows(2) {
        let keyword = pair[0].to_ascii_uppercase();
        if matches!(keyword.as_str(), "FROM" | "INTO" | "UPDATE" | "JOIN") {
            let candidate = pair[1].trim_matches(|c| matches!(c, ',' | ';' | '(' | ')'));
            if !candidate.is_empty() && !candidate.starts_with('(') {
                table = Some(candidate.to_string());
                break;
            }
        }
    }
    match table {
        Some(table) => format!("{SERVICE_HOST} DB {op} {table}"),
        None => format!("{SERVICE_HOST} DB {op}"),
    }
}

fn envelope_target(dsn: &str) -> Option<(String, String)> {
    let url = url::Url::parse(dsn).ok()?;
    let scheme = url.scheme();
    if scheme.is_empty() {
        return None;
    }
    let host = url.host_str()?;
    let username = url.username();
    if username.is_empty() {
        return None;
    }
    let project_id = url.path().trim_matches('/');
    if project_id.is_empty() {
        return None;
    }
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    Some((
        format!("{scheme}://{host}/api/{project_id}/envelope/"),
        username.to_string(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn transaction_item(
    name: &str,
    op: &str,
    method: &str,
    status: &str,
    duration_secs: f64,
    environment: &str,
    release: &str,
    event_id: Option<&str>,
) -> (String, Vec<u8>) {
    let event_id = event_id
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut transaction = json!({
        "event_id": event_id,
        "transaction": name,
        "start_timestamp": -duration_secs,
        "timestamp": timestamp,
        "platform": "python",
        "environment": environment,
        "release": release,
        "contexts": {
            "trace": {
                "op": op,
                "status": status,
                "trace_id": Uuid::new_v4().simple().to_string(),
            }
        },
    });
    if !method.is_empty() {
        transaction["request"] = json!({ "method": method });
    }
    let payload = serde_json::to_vec(&transaction).unwrap_or_default();
    let item_header = serde_json::to_vec(&json!({
        "type": "transaction",
        "length": payload.len(),
    }))
    .unwrap_or_default();
    let mut item = item_header;
    item.push(b'\n');
    item.extend_from_slice(&payload);
    item.push(b'\n');
    (event_id, item)
}

#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub fn build_envelope(
    dsn: &str,
    name: &str,
    op: &str,
    method: &str,
    status: &str,
    duration_secs: f64,
    environment: &str,
    release: &str,
    event_id: Option<&str>,
) -> Option<(String, String, Vec<u8>)> {
    let (url, key) = envelope_target(dsn)?;
    let (event_id, item) = transaction_item(
        name,
        op,
        method,
        status,
        duration_secs,
        environment,
        release,
        event_id,
    );
    let header = serde_json::to_vec(&json!({ "event_id": event_id })).ok()?;
    let mut body = header;
    body.push(b'\n');
    body.extend_from_slice(&item);
    Some((url, key, body))
}

pub type BatchEntry<'a> = (&'a str, &'a str, &'a str, &'a str, f64);

pub fn build_batch_envelope(
    dsn: &str,
    entries: &[BatchEntry<'_>],
    environment: &str,
    release: &str,
) -> Option<(String, String, Vec<u8>)> {
    let (url, key) = envelope_target(dsn)?;
    if entries.is_empty() {
        return None;
    }
    let header = serde_json::to_vec(&json!({
        "event_id": Uuid::new_v4().simple().to_string(),
    }))
    .ok()?;
    let mut body = header;
    body.push(b'\n');
    for (name, op, method, status, duration_secs) in entries {
        let (_, item) = transaction_item(
            name,
            op,
            method,
            status,
            *duration_secs,
            environment,
            release,
            None,
        );
        body.extend_from_slice(&item);
    }
    Some((url, key, body))
}

#[derive(Debug)]
struct Entry {
    name: String,
    op: String,
    method: String,
    status: String,
    duration_secs: f64,
}

#[derive(Clone)]
pub struct Perf {
    tx: mpsc::UnboundedSender<Entry>,
    sample_rate: f64,
}

impl Perf {
    pub fn start(dsn: &str, environment: &str, sample_rate: f64) -> Option<Self> {
        if dsn.is_empty() {
            return None;
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<Entry>();
        let dsn = dsn.to_string();
        let environment = environment.to_string();
        tokio::spawn(async move {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(3))
                .build()
                .ok();
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                let deadline = Instant::now() + Duration::from_millis(100);
                while batch.len() < 200 {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    match timeout(remaining, rx.recv()).await {
                        Ok(Some(entry)) => batch.push(entry),
                        _ => break,
                    }
                }
                let entries: Vec<BatchEntry<'_>> = batch
                    .iter()
                    .map(|e| {
                        (
                            e.name.as_str(),
                            e.op.as_str(),
                            e.method.as_str(),
                            e.status.as_str(),
                            e.duration_secs,
                        )
                    })
                    .collect();
                if let Some((url, key, body)) =
                    build_batch_envelope(&dsn, &entries, &environment, RELEASE)
                    && let Some(client) = &client
                {
                    let auth = format!("Sentry sentry_version=7, sentry_key={key}");
                    let _ = client
                        .post(&url)
                        .header("X-Sentry-Auth", auth)
                        .header("Content-Type", "application/x-sentry-envelope")
                        .body(body)
                        .send()
                        .await;
                }
            }
        });
        Some(Self { tx, sample_rate })
    }

    pub fn record(&self, name: &str, op: &str, method: &str, status: &str, duration_secs: f64) {
        if self.sample_rate <= 0.0 {
            return;
        }
        if self.sample_rate < 1.0 && random::<f64>() >= self.sample_rate {
            return;
        }
        let _ = self.tx.send(Entry {
            name: name.to_string(),
            op: op.to_string(),
            method: method.to_string(),
            status: status.to_string(),
            duration_secs,
        });
    }

    pub fn record_db(&self, statement: &str, started: Instant) {
        if statement.trim().eq_ignore_ascii_case("SELECT 1") {
            return;
        }
        self.record(
            &db_transaction_name(statement),
            "db.query",
            "",
            "ok",
            started.elapsed().as_secs_f64(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn envelope_is_bugs_compatible() {
        let built = build_envelope(
            "https://abc123@bugs.gunlinux.ru/8",
            "stats.gunlinux.ru /api/v1/messages",
            "http.server",
            "GET",
            "ok",
            0.0123,
            "production",
            RELEASE,
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        )
        .unwrap();
        assert_eq!(built.0, "https://bugs.gunlinux.ru/api/8/envelope/");
        assert_eq!(built.1, "abc123");
        let text = String::from_utf8(built.2).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            serde_json::from_str::<Value>(lines[0]).unwrap()["event_id"],
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert_eq!(
            serde_json::from_str::<Value>(lines[1]).unwrap()["type"],
            "transaction"
        );
        let txn: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(txn["transaction"], "stats.gunlinux.ru /api/v1/messages");
        assert_eq!(txn["start_timestamp"], -0.0123);
        assert!(txn["timestamp"].as_str().unwrap().ends_with('Z'));
    }

    #[test]
    fn batch_envelope_contains_all_transactions() {
        let built = build_batch_envelope(
            "https://abc123@bugs.gunlinux.ru/8",
            &[
                (
                    "stats.gunlinux.ru /health",
                    "http.server",
                    "GET",
                    "ok",
                    0.01,
                ),
                (
                    "stats.gunlinux.ru DB SELECT messages",
                    "db.query",
                    "",
                    "ok",
                    0.002,
                ),
            ],
            "production",
            RELEASE,
        )
        .unwrap();
        let text = String::from_utf8(built.2).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            serde_json::from_str::<Value>(lines[1]).unwrap()["type"],
            "transaction"
        );
        assert_eq!(
            serde_json::from_str::<Value>(lines[2]).unwrap()["transaction"],
            "stats.gunlinux.ru /health"
        );
        assert_eq!(
            serde_json::from_str::<Value>(lines[3]).unwrap()["type"],
            "transaction"
        );
        let second: Value = serde_json::from_str(lines[4]).unwrap();
        assert_eq!(
            second["transaction"],
            "stats.gunlinux.ru DB SELECT messages"
        );
        assert_eq!(second["start_timestamp"], -0.002);
    }

    #[test]
    fn db_names_and_host() {
        assert_eq!(
            db_transaction_name("SELECT * FROM messages WHERE id = $1"),
            "stats.gunlinux.ru DB SELECT messages"
        );
        assert_eq!(
            db_transaction_name("INSERT INTO messages (body) VALUES ($1)"),
            "stats.gunlinux.ru DB INSERT messages"
        );
        assert_eq!(normalize_host(Some("127.0.0.1:8001")), "stats.gunlinux.ru");
        assert_eq!(
            normalize_host(Some("stats.gunlinux.ru:443")),
            "stats.gunlinux.ru"
        );
    }
}
