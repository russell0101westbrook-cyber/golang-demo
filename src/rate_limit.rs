use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::config::RateLimitConfig;

#[derive(Clone, Debug)]
pub struct RateLimiter {
    config: RateLimitConfig,
    buckets: Arc<Mutex<HashMap<IpAddr, Bucket>>>,
}

#[derive(Clone, Debug)]
struct Bucket {
    count: u32,
    reset_at: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RateLimitDecision {
    Allowed,
    Limited { retry_after_seconds: u64 },
}

impl RateLimiter {
    pub fn new(config: RateLimitConfig) -> Self {
        Self {
            config,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn check(&self, ip: IpAddr) -> RateLimitDecision {
        if !self.config.enabled {
            return RateLimitDecision::Allowed;
        }

        let now = Instant::now();
        let window = Duration::from_secs(self.config.window_seconds.max(1));
        let mut buckets = self.buckets.lock().expect("rate limiter lock poisoned");
        let bucket = buckets.entry(ip).or_insert_with(|| Bucket {
            count: 0,
            reset_at: now + window,
        });

        if now >= bucket.reset_at {
            bucket.count = 0;
            bucket.reset_at = now + window;
        }

        if bucket.count >= self.config.requests_per_window {
            let retry_after_seconds = bucket
                .reset_at
                .saturating_duration_since(now)
                .as_secs()
                .max(1);
            return RateLimitDecision::Limited {
                retry_after_seconds,
            };
        }

        bucket.count += 1;
        RateLimitDecision::Allowed
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    #[test]
    fn limits_after_configured_number_of_requests() {
        let limiter = RateLimiter::new(RateLimitConfig {
            enabled: true,
            requests_per_window: 2,
            window_seconds: 60,
        });
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        assert_eq!(limiter.check(ip), RateLimitDecision::Allowed);
        assert_eq!(limiter.check(ip), RateLimitDecision::Allowed);
        assert!(matches!(
            limiter.check(ip),
            RateLimitDecision::Limited { retry_after_seconds } if retry_after_seconds > 0
        ));
    }
}
