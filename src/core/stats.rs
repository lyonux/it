use serde::{Deserialize, Serialize};
use web_time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatsSnapshot {
    pub bytes: u64,
    pub active_ms: u64,
    pub average_bits_per_second: u64,
}

impl StatsSnapshot {
    pub fn average_bytes_per_second(&self) -> Option<u64> {
        (self.active_ms > 0).then(|| {
            ((u128::from(self.bytes) * 1_000) / u128::from(self.active_ms))
                .min(u128::from(u64::MAX)) as u64
        })
    }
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

/// 速度的展示单位，1024 进制；GB/s 是最大单位。
pub const SPEED_UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
const SPEED_UNIT_BYTES: [u64; 4] = [1, 1 << 10, 1 << 20, 1 << 30];

/// 使 `bytes_per_second` 换算后不小于 1 的最大单位。
pub fn speed_unit_for(bytes_per_second: u64) -> usize {
    SPEED_UNIT_BYTES
        .iter()
        .rposition(|&scale| bytes_per_second >= scale)
        .unwrap_or(0)
}

/// 单位 `unit` 对应的每秒字节数。
pub fn speed_unit_scale(unit: usize) -> f64 {
    SPEED_UNIT_BYTES[unit] as f64
}

/// 按给定单位格式化速度；没有有效数据时显示 `-`。
pub fn format_speed(bytes_per_second: Option<u64>, unit: usize) -> String {
    bytes_per_second.map_or_else(
        || "-".to_owned(),
        |value| {
            format!(
                "{:.2} {}",
                value as f64 / SPEED_UNIT_BYTES[unit] as f64,
                SPEED_UNITS[unit]
            )
        },
    )
}

const RATE_UNITS: [&str; 4] = ["bps", "Kbps", "Mbps", "Gbps"];
const RATE_UNIT_BITS: [u64; 4] = [1, 1_000, 1_000_000, 1_000_000_000];

/// 按当前幅值自适应的比特速率，1000 进制。
pub fn format_bits_per_second(bits_per_second: Option<u64>) -> String {
    bits_per_second.map_or_else(
        || "-".to_owned(),
        |value| {
            let unit = RATE_UNIT_BITS
                .iter()
                .rposition(|&scale| value >= scale)
                .unwrap_or(0);
            format!(
                "{:.2} {}",
                value as f64 / RATE_UNIT_BITS[unit] as f64,
                RATE_UNITS[unit]
            )
        },
    )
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
    fn formats_cumulative_bytes() {
        assert_eq!(format_bytes(0), "-");
        assert_eq!(format_bytes(1536), "1.50 KB");
    }

    #[test]
    fn speed_units_adapt_to_the_magnitude_with_a_1024_base() {
        assert_eq!(speed_unit_for(0), 0);
        assert_eq!(speed_unit_for(1_023), 0);
        assert_eq!(speed_unit_for(1_024), 1);
        assert_eq!(speed_unit_for(1_048_575), 1);
        assert_eq!(speed_unit_for(1_048_576), 2);
        assert_eq!(speed_unit_for(u64::MAX), 3);
        assert_eq!(format_speed(Some(512), 0), "512.00 B/s");
        // The unit is fixed by the round: a lower value still shows in it.
        assert_eq!(format_speed(Some(500_000), 2), "0.48 MB/s");
        assert_eq!(format_speed(Some(0), 1), "0.00 KB/s");
        assert_eq!(format_speed(None, 3), "-");
    }

    #[test]
    fn average_speed_comes_from_active_time_and_rates_use_decimal_units() {
        let snapshot = StatsSnapshot {
            bytes: 2_500_000,
            active_ms: 2_000,
            average_bits_per_second: 10_000_000,
        };
        assert_eq!(snapshot.average_bytes_per_second(), Some(1_250_000));
        assert_eq!(
            format_speed(snapshot.average_bytes_per_second(), 2),
            "1.19 MB/s"
        );
        assert_eq!(format_bits_per_second(Some(999)), "999.00 bps");
        assert_eq!(format_bits_per_second(Some(2_250_000)), "2.25 Mbps");
        assert_eq!(format_bits_per_second(Some(1_000_000_000)), "1.00 Gbps");
        assert_eq!(format_bits_per_second(Some(0)), "0.00 bps");
        assert_eq!(format_bits_per_second(None), "-");
    }
}
