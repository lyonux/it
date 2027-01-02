use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::{
    config::{AddressEntry, AppConfig},
    speed::{EnvelopePair, SpeedSample, envelope_are_valid, samples_are_valid},
    state::RunStatus,
    stats::StatsSnapshot,
};

pub const LEGACY_RECORD_SCHEMA_VERSION: u32 = 1;
/// 带原始采样点、尚无包络的记录版本。
pub const SAMPLED_RECORD_SCHEMA_VERSION: u32 = 2;
pub const RECORD_SCHEMA_VERSION: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedRecord {
    pub schema_version: u32,
    pub id: String,
    pub saved_at_unix_ms: i64,
    pub address: AddressEntry,
    pub config: AppConfig,
    pub stats: StatsSnapshot,
    pub status: RunStatus,
    #[serde(default)]
    pub speed_samples: Vec<SpeedSample>,
    /// 压缩后的上下包络；原始采样点 `speed_samples` 是其后的最新部分。
    #[serde(default)]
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

    pub fn is_readable(&self) -> bool {
        let readable_chart = match self.schema_version {
            LEGACY_RECORD_SCHEMA_VERSION => {
                (self.speed_samples.is_empty() && self.envelope.is_empty())
                    || (samples_are_valid(&self.speed_samples) && self.envelope.is_empty())
            }
            SAMPLED_RECORD_SCHEMA_VERSION => {
                !self.speed_samples.is_empty()
                    && samples_are_valid(&self.speed_samples)
                    && self.envelope.is_empty()
            }
            RECORD_SCHEMA_VERSION => chart_is_valid(&self.speed_samples, &self.envelope),
            _ => false,
        };
        readable_chart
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
            (Some(pair), Some(sample)) => sample.active_ms > pair.active_ms,
            (None, None) => false,
            _ => true,
        }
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

    fn sample(active_ms: u64, bytes_per_second: u64) -> SpeedSample {
        SpeedSample {
            recorded_at_unix_ms: 123,
            active_ms,
            bytes_per_second,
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
    fn legacy_records_without_samples_remain_readable() {
        let raw = serde_json::json!({
            "schema_version": LEGACY_RECORD_SCHEMA_VERSION,
            "id": Uuid::new_v4().to_string(),
            "saved_at_unix_ms": 123,
            "address": AddressEntry::cloudflare(),
            "config": AppConfig::default(),
            "stats": {
                "bytes": 1_000,
                "active_ms": 2_000,
                "average_bits_per_second": 4_000
            },
            "status": "Paused"
        })
        .to_string();
        let record: SpeedRecord = serde_json::from_str(&raw).unwrap();
        assert!(record.speed_samples.is_empty());
        assert!(record.envelope.is_empty());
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
        record.envelope = vec![EnvelopePair {
            active_ms: 1_000,
            upper: 900,
            lower: 100,
        }];
        assert!(record.is_readable());
        record.speed_samples = vec![sample(2_000, 500)];
        assert!(record.is_readable());
        // Raw points must come after the envelope.
        record.speed_samples = vec![sample(500, 500)];
        assert!(!record.is_readable());
    }

    #[test]
    fn sampled_records_stay_readable_and_current_ones_round_trip() {
        // A schema-2 record (raw points only) reads as before.
        let raw = serde_json::json!({
            "schema_version": SAMPLED_RECORD_SCHEMA_VERSION,
            "id": Uuid::new_v4().to_string(),
            "saved_at_unix_ms": 123,
            "address": AddressEntry::cloudflare(),
            "config": AppConfig::default(),
            "stats": { "bytes": 1_000, "active_ms": 2_000, "average_bits_per_second": 4_000 },
            "status": "Paused",
            "speed_samples": [sample(2_000, 500)]
        })
        .to_string();
        let record: SpeedRecord = serde_json::from_str(&raw).unwrap();
        assert!(record.is_readable());

        // The current schema round-trips with its envelope, and rejects
        // envelopes that are not a real one.
        let record = SpeedRecord::new(
            123,
            AppConfig::default(),
            stats(),
            RunStatus::Paused,
            vec![sample(3_000, 700)],
            vec![EnvelopePair {
                active_ms: 1_000,
                upper: 900,
                lower: 100,
            }],
        );
        let text = serde_json::to_string(&record).unwrap();
        let back: SpeedRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(back, record);
        assert!(back.is_readable());
        for broken in [
            EnvelopePair {
                active_ms: 1_000,
                upper: 100,
                lower: 900,
            },
            EnvelopePair {
                active_ms: 0,
                upper: 900,
                lower: 100,
            },
        ] {
            let mut record = back.clone();
            record.envelope = vec![broken];
            assert!(!record.is_readable());
        }
    }
}
