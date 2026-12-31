use serde::{Deserialize, Serialize};
use web_time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatsSnapshot {
    pub bytes: u64,
    pub active_ms: u64,
    pub average_bits_per_second: u64,
}

#[derive(Debug, Default)]
pub struct SessionStats {
    bytes: u64,
    active_ms: u64,
    segment_started: Option<Instant>,
    first_byte_received: bool,
}

impl SessionStats {
    /// 开始一个运行段。本轮尚无首字节时，计时等待首个有效字节。
    pub fn start(&mut self, now: Instant) {
        self.segment_started = self.first_byte_received.then_some(now);
    }

    pub fn add_bytes(&mut self, count: u64, now: Instant) -> Result<(), String> {
        if count == 0 {
            return Ok(());
        }
        if !self.first_byte_received {
            self.first_byte_received = true;
            self.segment_started = Some(now);
        }
        self.bytes = self
            .bytes
            .checked_add(count)
            .ok_or_else(|| "累计流量超出可表示范围".to_owned())?;
        Ok(())
    }

    pub fn stop(&mut self, now: Instant) -> Result<(), String> {
        if let Some(started) = self.segment_started.take() {
            let elapsed = duration_ms(started, now);
            self.active_ms = self
                .active_ms
                .checked_add(elapsed)
                .ok_or_else(|| "有效测速时长超出可表示范围".to_owned())?;
        }
        Ok(())
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn snapshot(&self, now: Instant) -> StatsSnapshot {
        let running_ms = self
            .segment_started
            .map_or(0, |started| duration_ms(started, now));
        let active_ms = self.active_ms.saturating_add(running_ms);
        let average_bits_per_second = if active_ms == 0 {
            0
        } else {
            ((u128::from(self.bytes) * 8_000) / u128::from(active_ms)).min(u128::from(u64::MAX))
                as u64
        };
        StatsSnapshot {
            bytes: self.bytes,
            active_ms,
            average_bits_per_second,
        }
    }
}

fn duration_ms(started: Instant, now: Instant) -> u64 {
    now.checked_duration_since(started)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes == 0 {
        return "-".to_owned();
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

pub fn format_rate(bits_per_second: u64) -> String {
    const UNITS: [&str; 4] = ["bit/s", "Kbit/s", "Mbit/s", "Gbit/s"];
    if bits_per_second == 0 {
        return "-".to_owned();
    }
    let mut value = bits_per_second as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bits_per_second} bit/s")
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

pub fn format_duration(active_ms: u64) -> String {
    let seconds = active_ms / 1000;
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn time_starts_at_first_byte_and_excludes_pause() {
        let start = Instant::now();
        let mut stats = SessionStats::default();
        stats.start(start);
        assert_eq!(stats.snapshot(start + Duration::from_secs(5)).active_ms, 0);
        stats
            .add_bytes(1_000, start + Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            stats.snapshot(start + Duration::from_secs(7)).active_ms,
            2_000
        );
        stats.stop(start + Duration::from_secs(7)).unwrap();
        assert_eq!(
            stats.snapshot(start + Duration::from_secs(20)).active_ms,
            2_000
        );
        stats.start(start + Duration::from_secs(20));
        assert_eq!(
            stats.snapshot(start + Duration::from_secs(22)).active_ms,
            4_000
        );
        assert_eq!(
            stats
                .snapshot(start + Duration::from_secs(22))
                .average_bits_per_second,
            2_000
        );
    }

    #[test]
    fn formats_binary_bytes_and_decimal_rates() {
        assert_eq!(format_bytes(0), "-");
        assert_eq!(format_bytes(1536), "1.50 KB");
        assert_eq!(format_rate(2_250_000), "2.25 Mbit/s");
        assert_eq!(format_rate(0), "-");
    }
}
