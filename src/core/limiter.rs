use std::time::Duration;

use web_time::Instant;

pub const READ_CHUNK_BYTES: u64 = 16 * 1024;
pub const REFILL_WINDOW: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserve {
    Grant(u64),
    Wait(Duration),
}

/// 所有下载工作循环共享的令牌桶。配置值始终由十进制整数换算而来，
/// 浮点数只用于调度小数令牌，不参与配置或统计口径。
#[derive(Debug)]
pub struct RateLimiter {
    bytes_per_second: Option<f64>,
    tokens: f64,
    capacity: f64,
    last_refill: Instant,
}

impl RateLimiter {
    pub fn new(bits_per_second: Option<u64>, now: Instant) -> Self {
        let bytes_per_second = bits_per_second.map(|value| value as f64 / 8.0);
        let capacity = bytes_per_second.map_or(0.0, |rate| (rate * 0.1).max(1.0));
        Self {
            bytes_per_second,
            tokens: 0.0,
            capacity,
            last_refill: now,
        }
    }

    pub fn reserve(&mut self, maximum: u64, now: Instant) -> Reserve {
        let maximum = maximum.min(READ_CHUNK_BYTES);
        if maximum == 0 {
            return Reserve::Wait(REFILL_WINDOW);
        }
        let Some(rate) = self.bytes_per_second else {
            return Reserve::Grant(maximum);
        };
        self.refill(now, rate);
        if self.tokens < 1.0 {
            let missing = 1.0 - self.tokens;
            let wait = Duration::from_secs_f64((missing / rate).clamp(0.001, 60.0));
            return Reserve::Wait(wait);
        }
        let grant = maximum.min(self.tokens.floor() as u64);
        self.tokens -= grant as f64;
        Reserve::Grant(grant)
    }

    pub fn release(&mut self, granted: u64, now: Instant) {
        let Some(rate) = self.bytes_per_second else {
            return;
        };
        self.refill(now, rate);
        self.tokens = (self.tokens + granted as f64).min(self.capacity);
    }

    fn refill(&mut self, now: Instant, rate: f64) {
        let elapsed = now
            .checked_duration_since(self.last_refill)
            .unwrap_or_default()
            .as_secs_f64();
        self.tokens = (self.tokens + elapsed * rate).min(self.capacity);
        self.last_refill = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_workers_share_one_budget() {
        let now = Instant::now();
        // 8 Kbit/s = 1000 B/s，100ms 最多补充 100 B。
        let mut limiter = RateLimiter::new(Some(8_000), now);
        assert_eq!(
            limiter.reserve(16_384, now),
            Reserve::Wait(Duration::from_millis(1))
        );
        let later = now + Duration::from_millis(100);
        assert_eq!(limiter.reserve(16_384, later), Reserve::Grant(100));
        assert!(matches!(limiter.reserve(16_384, later), Reserve::Wait(_)));
        let later = later + Duration::from_millis(100);
        assert_eq!(limiter.reserve(16_384, later), Reserve::Grant(100));
    }

    #[test]
    fn unused_capacity_is_returned_without_exceeding_burst() {
        let now = Instant::now();
        let mut limiter = RateLimiter::new(Some(8_000), now);
        let later = now + Duration::from_millis(100);
        assert_eq!(limiter.reserve(16_384, later), Reserve::Grant(100));
        limiter.release(50, later);
        assert_eq!(limiter.reserve(16_384, later), Reserve::Grant(50));
    }
}
