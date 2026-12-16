import json

from src.infrastructure.performance import (
    _normalize_host,
    build_batch_envelope,
    build_envelope,
    db_transaction_name,
)


def test_envelope_is_bugs_compatible():
    built = build_envelope(
        "https://abc123@bugs.gunlinux.ru/8",
        "stats.gunlinux.ru /api/v1/messages",
        "http.server",
        "GET",
        "ok",
        0.0123,
        event_id="a" * 32,
    )
    assert built is not None
    url, key, body = built
    assert url == "https://bugs.gunlinux.ru/api/8/envelope/"
    assert key == "abc123"
    lines = body.decode().splitlines()
    assert json.loads(lines[0])["event_id"] == "a" * 32
    assert json.loads(lines[1])["type"] == "transaction"
    txn = json.loads(lines[2])
    assert txn["transaction"] == "stats.gunlinux.ru /api/v1/messages"
    assert txn["start_timestamp"] == -0.0123
    assert txn["timestamp"].endswith("Z")


def test_batch_envelope_contains_all_transactions():
    built = build_batch_envelope(
        "https://abc123@bugs.gunlinux.ru/8",
        [
            ("stats.gunlinux.ru /health", "http.server", "GET", "ok", 0.01),
            ("stats.gunlinux.ru DB SELECT messages", "db.query", "", "ok", 0.002),
        ],
    )
    assert built is not None
    lines = built[2].decode().splitlines()
    assert json.loads(lines[1])["type"] == "transaction"
    assert json.loads(lines[2])["transaction"] == "stats.gunlinux.ru /health"
    assert json.loads(lines[3])["type"] == "transaction"
    second = json.loads(lines[4])
    assert second["transaction"] == "stats.gunlinux.ru DB SELECT messages"
    assert second["start_timestamp"] == -0.002


def test_db_names_and_host():
    assert (
        db_transaction_name("SELECT * FROM messages WHERE id = $1")
        == "stats.gunlinux.ru DB SELECT messages"
    )
    assert (
        db_transaction_name("INSERT INTO messages (body) VALUES ($1)")
        == "stats.gunlinux.ru DB INSERT messages"
    )
    assert _normalize_host("127.0.0.1:8001") == "stats.gunlinux.ru"
    assert _normalize_host("stats.gunlinux.ru:443") == "stats.gunlinux.ru"
