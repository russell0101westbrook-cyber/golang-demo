# Rust Gateway

A small HTTP gateway/reverse proxy written in Rust with no third-party runtime dependencies. It provides:

- TOML-like route configuration
- longest-prefix path routing
- optional prefix stripping before forwarding
- per-client fixed-window rate limiting
- `/health` readiness endpoint
- simple threaded HTTP/1.1 proxying for `http://` upstreams

## Run

```bash
cp gateway.example.toml gateway.toml
cargo run -- --config gateway.toml
```

The gateway listens on `listen` and forwards requests to the first route whose `prefix` matches a complete path segment. For example, `/api/users` matches `/api`, but `/apianalytics` does not.

## Configuration

```toml
listen = "127.0.0.1:8080"
request_timeout_ms = 30000

[rate_limit]
enabled = true
requests_per_window = 120
window_seconds = 60

[[routes]]
prefix = "/api"
upstream = "http://127.0.0.1:9000"
strip_prefix = true
```

Upstreams must use `http://host:port` without a path. Use `strip_prefix = true` when the upstream service expects paths without the gateway prefix.

## Endpoints

- `GET /health` returns `200 OK` with `ok`.
- All other paths are proxied according to the configured routes.
