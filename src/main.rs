mod config;
mod proxy;
mod rate_limit;

use std::{env, net::TcpListener, sync::Arc, thread};

use config::GatewayConfig;
use proxy::handle_connection;
use rate_limit::RateLimiter;

fn main() -> Result<(), String> {
    let config_path = parse_config_path(env::args().skip(1))?;
    let config = Arc::new(GatewayConfig::from_path(&config_path)?);
    let rate_limiter = Arc::new(RateLimiter::new(config.rate_limit.clone()));
    let listener = TcpListener::bind(config.listen)
        .map_err(|error| format!("failed to bind {}: {error}", config.listen))?;

    eprintln!("gateway listening on {}", config.listen);
    for connection in listener.incoming() {
        let stream = connection.map_err(|error| format!("failed to accept connection: {error}"))?;
        let peer = stream
            .peer_addr()
            .map_err(|error| format!("failed to read peer address: {error}"))?;
        let config = Arc::clone(&config);
        let rate_limiter = Arc::clone(&rate_limiter);
        thread::spawn(move || handle_connection(stream, peer, &config, &rate_limiter));
    }
    Ok(())
}

fn parse_config_path(mut args: impl Iterator<Item = String>) -> Result<String, String> {
    let mut config_path = "gateway.toml".to_string();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => {
                config_path = args
                    .next()
                    .ok_or_else(|| "--config requires a path".to_string())?;
            }
            "-h" | "--help" => {
                println!("Usage: rust-gateway [--config gateway.toml]\n\nOptions:\n  -c, --config <PATH>  Path to gateway config file");
                std::process::exit(0);
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    Ok(config_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_path_argument() {
        assert_eq!(
            parse_config_path(["--config".to_string(), "dev.toml".to_string()].into_iter())
                .unwrap(),
            "dev.toml"
        );
        assert_eq!(
            parse_config_path(std::iter::empty()).unwrap(),
            "gateway.toml"
        );
    }
}
