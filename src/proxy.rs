use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

use crate::{
    config::{GatewayConfig, RouteConfig},
    rate_limit::{RateLimitDecision, RateLimiter},
};

pub fn handle_connection(
    mut client: TcpStream,
    peer: SocketAddr,
    config: &GatewayConfig,
    rate_limiter: &RateLimiter,
) {
    if let Err(error) = handle_connection_inner(&mut client, peer, config, rate_limiter) {
        let _ = write_response(
            &mut client,
            500,
            "Internal Server Error",
            &format!("gateway error: {error}"),
            &[],
        );
    }
}

fn handle_connection_inner(
    client: &mut TcpStream,
    peer: SocketAddr,
    config: &GatewayConfig,
    rate_limiter: &RateLimiter,
) -> Result<(), String> {
    match rate_limiter.check(peer.ip()) {
        RateLimitDecision::Allowed => {}
        RateLimitDecision::Limited {
            retry_after_seconds,
        } => {
            return write_response(
                client,
                429,
                "Too Many Requests",
                "rate limit exceeded",
                &[(&"Retry-After".to_string(), retry_after_seconds.to_string())],
            );
        }
    }

    let request = HttpRequest::read(client)?;
    if request.path == "/health" {
        return write_response(client, 200, "OK", "ok", &[]);
    }

    let Some(route) = find_route(&config.routes, &request.path) else {
        return write_response(client, 404, "Not Found", "no matching gateway route", &[]);
    };

    let timeout = Duration::from_millis(config.request_timeout_ms);
    let mut upstream = TcpStream::connect((route.upstream.host.as_str(), route.upstream.port))
        .map_err(|error| format!("failed to connect upstream: {error}"))?;
    upstream
        .set_read_timeout(Some(timeout))
        .map_err(|error| format!("failed to set upstream read timeout: {error}"))?;
    upstream
        .set_write_timeout(Some(timeout))
        .map_err(|error| format!("failed to set upstream write timeout: {error}"))?;

    forward_request(&mut upstream, &request, route, peer)?;
    copy_response(&mut upstream, client)
}

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    version: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn read(stream: &mut TcpStream) -> Result<Self, String> {
        let mut reader = BufReader::new(stream.try_clone().map_err(|error| error.to_string())?);
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .map_err(|error| format!("failed to read request line: {error}"))?;
        let request_line = request_line.trim_end_matches(['\r', '\n']);
        let mut request_parts = request_line.split_whitespace();
        let method = request_parts
            .next()
            .ok_or_else(|| "missing request method".to_string())?
            .to_string();
        let target = request_parts
            .next()
            .ok_or_else(|| "missing request target".to_string())?;
        let version = request_parts
            .next()
            .ok_or_else(|| "missing HTTP version".to_string())?
            .to_string();
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader
                .read_line(&mut line)
                .map_err(|error| format!("failed to read header: {error}"))?;
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                break;
            }
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| format!("invalid header line: {line}"))?;
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }

        let content_length = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = vec![0; content_length];
        reader
            .read_exact(&mut body)
            .map_err(|error| format!("failed to read body: {error}"))?;

        Ok(Self {
            method,
            path: target.to_string(),
            version,
            headers,
            body,
        })
    }
}

pub fn find_route<'a>(routes: &'a [RouteConfig], path_and_query: &str) -> Option<&'a RouteConfig> {
    let path = path_and_query
        .split_once('?')
        .map(|(path, _)| path)
        .unwrap_or(path_and_query);
    routes.iter().find(|route| {
        path == route.prefix
            || path
                .strip_prefix(&route.prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

pub fn build_forward_target(route: &RouteConfig, path_and_query: &str) -> String {
    let (path, query) = path_and_query
        .split_once('?')
        .map_or((path_and_query, None), |(path, query)| (path, Some(query)));
    let forwarded_path = if route.strip_prefix {
        let stripped = path.strip_prefix(&route.prefix).unwrap_or(path);
        if stripped.is_empty() {
            "/"
        } else {
            stripped
        }
    } else {
        path
    };

    match query {
        Some(query) => format!("{forwarded_path}?{query}"),
        None => forwarded_path.to_string(),
    }
}

fn forward_request(
    upstream: &mut TcpStream,
    request: &HttpRequest,
    route: &RouteConfig,
    peer: SocketAddr,
) -> Result<(), String> {
    let target = build_forward_target(route, &request.path);
    write!(
        upstream,
        "{} {} {}\r\n",
        request.method, target, request.version
    )
    .map_err(|error| format!("failed to write upstream request line: {error}"))?;
    write!(
        upstream,
        "Host: {}:{}\r\nX-Forwarded-For: {}\r\nConnection: close\r\n",
        route.upstream.host,
        route.upstream.port,
        peer.ip()
    )
    .map_err(|error| format!("failed to write upstream headers: {error}"))?;

    for (name, value) in &request.headers {
        if should_forward_header(name) {
            write!(upstream, "{name}: {value}\r\n")
                .map_err(|error| format!("failed to write upstream header: {error}"))?;
        }
    }
    upstream
        .write_all(b"\r\n")
        .map_err(|error| format!("failed to finish upstream headers: {error}"))?;
    upstream
        .write_all(&request.body)
        .map_err(|error| format!("failed to write upstream body: {error}"))?;
    upstream
        .flush()
        .map_err(|error| format!("failed to flush upstream request: {error}"))?;
    Ok(())
}

fn should_forward_header(name: &str) -> bool {
    !matches!(
        name.to_ascii_lowercase().as_str(),
        "host" | "connection" | "proxy-connection" | "transfer-encoding"
    )
}

fn copy_response(upstream: &mut TcpStream, client: &mut TcpStream) -> Result<(), String> {
    std::io::copy(upstream, client).map_err(|error| format!("failed to copy response: {error}"))?;
    Ok(())
}

fn write_response(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    body: &str,
    headers: &[(&String, String)],
) -> Result<(), String> {
    write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n",
        body.len()
    )
    .map_err(|error| format!("failed to write response status: {error}"))?;
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n")
            .map_err(|error| format!("failed to write response header: {error}"))?;
    }
    write!(stream, "\r\n{body}")
        .map_err(|error| format!("failed to write response body: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Upstream;

    use super::*;

    fn route(prefix: &str, strip_prefix: bool) -> RouteConfig {
        RouteConfig {
            prefix: prefix.to_string(),
            upstream: Upstream {
                host: "127.0.0.1".to_string(),
                port: 9000,
            },
            strip_prefix,
        }
    }

    #[test]
    fn matches_only_complete_path_segments() {
        let routes = vec![route("/api", false)];

        assert!(find_route(&routes, "/api").is_some());
        assert!(find_route(&routes, "/api/users").is_some());
        assert!(find_route(&routes, "/apianalytics").is_none());
    }

    #[test]
    fn builds_forward_target_with_optional_prefix_stripping_and_query() {
        assert_eq!(
            build_forward_target(&route("/api", true), "/api/users?id=42"),
            "/users?id=42"
        );
        assert_eq!(build_forward_target(&route("/api", true), "/api"), "/");
    }
}
