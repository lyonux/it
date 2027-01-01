use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::{
    config::{AddressEntry, AppConfig},
    speed::{SpeedSample, samples_are_valid},
    state::RunStatus,
    stats::StatsSnapshot,
};

pub const LEGACY_RECORD_SCHEMA_VERSION: u32 = 1;
pub const RECORD_SCHEMA_VERSION: u32 = 2;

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
}

impl SpeedRecord {
    pub fn new(
        saved_at_unix_ms: i64,
        config: AppConfig,
        stats: StatsSnapshot,
        status: RunStatus,
        speed_samples: Vec<SpeedSample>,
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
        }
    }

    pub fn is_readable(&self) -> bool {
        let readable_samples = match self.schema_version {
            LEGACY_RECORD_SCHEMA_VERSION => {
                self.speed_samples.is_empty() || samples_are_valid(&self.speed_samples)
            }
            RECORD_SCHEMA_VERSION => {
                !self.speed_samples.is_empty() && samples_are_valid(&self.speed_samples)
            }
            _ => false,
        };
        readable_samples
            && Uuid::parse_str(&self.id).is_ok()
            && self.stats.bytes > 0
            && self.stats.active_ms > 0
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

    #[test]
    fn snapshots_are_immutable_when_config_changes() {
        let config = AppConfig::default();
        let stats = StatsSnapshot {
            bytes: 1_000,
            active_ms: 2_000,
            average_bits_per_second: 4_000,
        };
        let samples = vec![SpeedSample {
            recorded_at_unix_ms: 123,
            active_ms: 2_000,
            bytes_per_second: 500,
        }];
        let record = SpeedRecord::new(123, config.clone(), stats, RunStatus::Paused, samples);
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
        assert!(record.is_readable());
    }

    #[test]
    fn new_records_require_valid_chart_samples() {
        let mut record = SpeedRecord::new(
            123,
            AppConfig::default(),
            StatsSnapshot {
                bytes: 1_000,
                active_ms: 2_000,
                average_bits_per_second: 4_000,
            },
            RunStatus::Paused,
            Vec::new(),
        );
        assert!(!record.is_readable());
        record.speed_samples.push(SpeedSample {
            recorded_at_unix_ms: 123,
            active_ms: 2_000,
            bytes_per_second: 500,
        });
        assert!(record.is_readable());
    }
}
