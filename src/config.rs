use std::{fs, net::SocketAddr, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayConfig {
    pub listen: SocketAddr,
    pub request_timeout_ms: u64,
    pub rate_limit: RateLimitConfig,
    pub routes: Vec<RouteConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteConfig {
    /// URL path prefix handled by this route, for example `/api`.
    pub prefix: String,
    /// Upstream base URL, for example `http://127.0.0.1:9000`.
    pub upstream: Upstream,
    /// Remove `prefix` before forwarding to the upstream.
    pub strip_prefix: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateLimitConfig {
    pub enabled: bool,
    pub requests_per_window: u32,
    pub window_seconds: u64,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8080".parse().expect("valid default listen"),
            request_timeout_ms: 30_000,
            rate_limit: RateLimitConfig::default(),
            routes: Vec::new(),
        }
    }
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            requests_per_window: 120,
            window_seconds: 60,
        }
    }
}

impl GatewayConfig {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let contents = fs::read_to_string(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        Self::from_toml_like(&contents)
    }

    pub fn from_toml_like(contents: &str) -> Result<Self, String> {
        let mut config = GatewayConfig::default();
        let mut section = Section::Root;
        let mut current_route: Option<RouteDraft> = None;

        for (line_number, raw_line) in contents.lines().enumerate() {
            let line = raw_line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }

            match line {
                "[rate_limit]" => {
                    push_route(&mut config.routes, current_route.take())?;
                    section = Section::RateLimit;
                    continue;
                }
                "[[routes]]" => {
                    push_route(&mut config.routes, current_route.take())?;
                    section = Section::Route;
                    current_route = Some(RouteDraft::default());
                    continue;
                }
                _ => {}
            }

            let (key, value) = parse_key_value(line)
                .ok_or_else(|| format!("invalid config line {}: {raw_line}", line_number + 1))?;
            match section {
                Section::Root => match key {
                    "listen" => {
                        config.listen = parse_string(value)?
                            .parse()
                            .map_err(|error| format!("invalid listen address: {error}"))?;
                    }
                    "request_timeout_ms" => config.request_timeout_ms = parse_u64(value)?,
                    _ => return Err(format!("unknown root key: {key}")),
                },
                Section::RateLimit => match key {
                    "enabled" => config.rate_limit.enabled = parse_bool(value)?,
                    "requests_per_window" => {
                        config.rate_limit.requests_per_window = parse_u32(value)?
                    }
                    "window_seconds" => config.rate_limit.window_seconds = parse_u64(value)?,
                    _ => return Err(format!("unknown rate_limit key: {key}")),
                },
                Section::Route => {
                    let route = current_route
                        .as_mut()
                        .ok_or_else(|| "route field appeared before [[routes]]".to_string())?;
                    match key {
                        "prefix" => route.prefix = Some(parse_string(value)?),
                        "upstream" => route.upstream = Some(parse_upstream(&parse_string(value)?)?),
                        "strip_prefix" => route.strip_prefix = parse_bool(value)?,
                        _ => return Err(format!("unknown route key: {key}")),
                    }
                }
            }
        }

        push_route(&mut config.routes, current_route.take())?;
        config
            .routes
            .sort_by(|left, right| right.prefix.len().cmp(&left.prefix.len()));
        Ok(config)
    }
}

#[derive(Clone, Copy)]
enum Section {
    Root,
    RateLimit,
    Route,
}

#[derive(Default)]
struct RouteDraft {
    prefix: Option<String>,
    upstream: Option<Upstream>,
    strip_prefix: bool,
}

fn push_route(routes: &mut Vec<RouteConfig>, draft: Option<RouteDraft>) -> Result<(), String> {
    let Some(draft) = draft else {
        return Ok(());
    };
    let mut prefix = draft
        .prefix
        .ok_or_else(|| "route is missing prefix".to_string())?;
    if !prefix.starts_with('/') {
        prefix.insert(0, '/');
    }
    if prefix.len() > 1 {
        prefix = prefix.trim_end_matches('/').to_string();
    }
    routes.push(RouteConfig {
        prefix,
        upstream: draft
            .upstream
            .ok_or_else(|| "route is missing upstream".to_string())?,
        strip_prefix: draft.strip_prefix,
    });
    Ok(())
}

fn parse_key_value(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

fn parse_string(value: &str) -> Result<String, String> {
    value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .map(ToString::to_string)
        .ok_or_else(|| format!("expected quoted string, got {value}"))
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("expected boolean, got {value}")),
    }
}

fn parse_u32(value: &str) -> Result<u32, String> {
    value
        .parse()
        .map_err(|error| format!("expected integer, got {value}: {error}"))
}

fn parse_u64(value: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|error| format!("expected integer, got {value}: {error}"))
}

fn parse_upstream(value: &str) -> Result<Upstream, String> {
    let value = value
        .strip_prefix("http://")
        .ok_or_else(|| "only http:// upstreams are supported".to_string())?
        .trim_end_matches('/');
    if value.contains('/') {
        return Err("upstream must not include a path".to_string());
    }
    let (host, port) = value
        .rsplit_once(':')
        .ok_or_else(|| "upstream must include an explicit port".to_string())?;
    Ok(Upstream {
        host: host.to_string(),
        port: port
            .parse()
            .map_err(|error| format!("invalid upstream port: {error}"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_routes_and_orders_longest_prefix_first() {
        let config = GatewayConfig::from_toml_like(
            r#"
            listen = "127.0.0.1:8081"

            [[routes]]
            prefix = "api"
            upstream = "http://127.0.0.1:9000/"

            [[routes]]
            prefix = "/api/admin/"
            upstream = "http://127.0.0.1:9001"
            strip_prefix = true
            "#,
        )
        .unwrap();

        assert_eq!(config.listen, "127.0.0.1:8081".parse().unwrap());
        assert_eq!(config.routes[0].prefix, "/api/admin");
        assert_eq!(config.routes[1].prefix, "/api");
        assert!(config.routes[0].strip_prefix);
    }
}
