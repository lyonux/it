use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::{
    config::{AddressEntry, AppConfig},
    speed::{EnvelopePair, SpeedSample, envelope_are_valid, samples_are_valid},
    state::RunStatus,
    stats::StatsSnapshot,
};

/// 当前记录格式：图表数据（包络与原始采样）以 Unix 毫秒时间戳为唯一时间字段，
/// 不带时区偏移。更早版本的记录不迁移、不做兼容读取：加载时原样留在存储里，
/// 既不读也不提示（见 [`stored_schema_version`]）。
pub const RECORD_SCHEMA_VERSION: u32 = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedRecord {
    pub schema_version: u32,
    pub id: String,
    pub saved_at_unix_ms: i64,
    pub address: AddressEntry,
    pub config: AppConfig,
    pub stats: StatsSnapshot,
    pub status: RunStatus,
    pub speed_samples: Vec<SpeedSample>,
    /// 压缩后的上下包络；原始采样点 `speed_samples` 是其后的最新部分。
    pub envelope: Vec<EnvelopePair>,
}

impl SpeedRecord {
    pub fn new(
        saved_at_unix_ms: i64,
        config: AppConfig,
        stats: StatsSnapshot,
        status: RunStatus,
        speed_samples: Vec<SpeedSample>,
        envelope: Vec<EnvelopePair>,
    ) -> Self {
        Self {
            schema_version: RECORD_SCHEMA_VERSION,
            id: Uuid::new_v4().to_string(),
            saved_at_unix_ms,
            address: config.selected_address(),
            config,
            stats,
            status,
            speed_samples,
            envelope,
        }
    }

    /// 内容完整可读：图表合法、标识是 UUID、有有效数据。
    pub fn is_readable(&self) -> bool {
        chart_is_valid(&self.speed_samples, &self.envelope)
            && Uuid::parse_str(&self.id).is_ok()
            && self.stats.bytes > 0
            && self.stats.active_ms > 0
    }
}

/// 当前版本的图表：包络与原始点各自合法，原始点全部晚于包络，且至少有一个点。
fn chart_is_valid(samples: &[SpeedSample], envelope: &[EnvelopePair]) -> bool {
    envelope_are_valid(envelope)
        && samples_are_valid(samples)
        && match (envelope.last(), samples.first()) {
            (Some(pair), Some(sample)) => sample.recorded_at_unix_ms > pair.recorded_at_unix_ms,
            (None, None) => false,
            _ => true,
        }
}

/// 只读出一条存储记录的格式版本，不解析其余内容。读不出来（不是 JSON 对象、
/// 没有这个字段或不是数字）为 `None`：这样的数据按无法解析处理，而不是当作旧版本。
pub fn stored_schema_version(raw: &str) -> Option<u32> {
    #[derive(Deserialize)]
    struct Version {
        schema_version: u32,
    }
    serde_json::from_str::<Version>(raw)
        .ok()
        .map(|version| version.schema_version)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordLoad {
    pub records: Vec<SpeedRecord>,
    pub warnings: Vec<String>,
}

impl RecordLoad {
    pub fn sort_and_deduplicate(&mut self) {
        self.records.sort_by(|left, right| {
            right
                .saved_at_unix_ms
                .cmp(&left.saved_at_unix_ms)
                .then_with(|| right.id.cmp(&left.id))
        });
        self.records.dedup_by(|left, right| left.id == right.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::AppConfig;

    fn stats() -> StatsSnapshot {
        StatsSnapshot {
            bytes: 1_000,
            active_ms: 2_000,
            average_bits_per_second: 4_000,
        }
    }

    fn sample(recorded_at_unix_ms: i64, bytes_per_second: u64) -> SpeedSample {
        SpeedSample {
            recorded_at_unix_ms,
            bytes_per_second,
        }
    }

    fn pair(recorded_at_unix_ms: i64, upper: u64, lower: u64) -> EnvelopePair {
        EnvelopePair {
            recorded_at_unix_ms,
            upper,
            lower,
        }
    }

    #[test]
    fn snapshots_are_immutable_when_config_changes() {
        let config = AppConfig::default();
        let record = SpeedRecord::new(
            123,
            config.clone(),
            stats(),
            RunStatus::Paused,
            vec![sample(2_000, 500)],
            Vec::new(),
        );
        let mut changed = config;
        changed.threads = 128;
        assert_eq!(record.config.threads, 8);
        assert_eq!(record.stats.average_bits_per_second, 4_000);
        assert_eq!(record.speed_samples[0].bytes_per_second, 500);
        assert!(record.is_readable());
    }

    #[test]
    fn new_records_require_a_valid_chart() {
        let mut record = SpeedRecord::new(
            123,
            AppConfig::default(),
            stats(),
            RunStatus::Paused,
            Vec::new(),
            Vec::new(),
        );
        assert!(!record.is_readable());
        // An envelope alone is enough, raw points alone are too.
        record.envelope = vec![pair(1_000, 900, 100)];
        assert!(record.is_readable());
        record.speed_samples = vec![sample(2_000, 500)];
        assert!(record.is_readable());
        // Raw points must come after the envelope.
        record.speed_samples = vec![sample(500, 500)];
        assert!(!record.is_readable());
        // Nor may a raw point share the envelope's last instant.
        record.speed_samples = vec![sample(1_000, 500)];
        assert!(!record.is_readable());
    }

    #[test]
    fn current_records_round_trip_with_timestamps_only() {
        let record = SpeedRecord::new(
            123,
            AppConfig::default(),
            stats(),
            RunStatus::Paused,
            vec![sample(1_700_000_003_000, 700)],
            vec![pair(1_700_000_001_000, 900, 100)],
        );
        assert_eq!(record.schema_version, RECORD_SCHEMA_VERSION);
        let text = serde_json::to_string(&record).unwrap();
        // A point's only time field is its Unix millisecond timestamp: no
        // effective time and no offset travel with it (the stats keep their
        // own active duration, which is not a point's time).
        assert!(text.contains(r#"{"recorded_at_unix_ms":1700000003000,"bytes_per_second":700}"#));
        assert!(text.contains(r#"{"recorded_at_unix_ms":1700000001000,"upper":900,"lower":100}"#));
        assert!(!text.contains("timezone") && !text.contains("offset"));
        let back: SpeedRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(back, record);
        assert!(back.is_readable());
        for broken in [
            pair(1_000, 100, 900),
            pair(0, 900, 100),
            pair(1_700_000_003_000, 900, 100),
        ] {
            let mut record = back.clone();
            record.envelope = vec![broken];
            assert!(!record.is_readable());
        }
    }

    #[test]
    fn the_stored_version_is_read_without_parsing_the_rest() {
        for version in [1_u32, 2, 3, 4, 99] {
            let raw = serde_json::json!({ "schema_version": version, "speed_samples": "broken" })
                .to_string();
            assert_eq!(stored_schema_version(&raw), Some(version));
        }
        assert_eq!(stored_schema_version("{}"), None);
        assert_eq!(stored_schema_version("{\"schema_version\":\"4\"}"), None);
        assert_eq!(stored_schema_version("{\"schema_version\":-1}"), None);
        assert_eq!(stored_schema_version("{broken"), None);
        assert_eq!(stored_schema_version("[1, 2, 3]"), None);
    }
}
