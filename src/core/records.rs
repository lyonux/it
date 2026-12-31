use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::{
    config::{AddressEntry, AppConfig},
    state::RunStatus,
    stats::StatsSnapshot,
};

pub const RECORD_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedRecord {
    pub schema_version: u32,
    pub id: String,
    pub saved_at_unix_ms: i64,
    pub address: AddressEntry,
    pub config: AppConfig,
    pub stats: StatsSnapshot,
    pub status: RunStatus,
}

impl SpeedRecord {
    pub fn new(
        saved_at_unix_ms: i64,
        config: AppConfig,
        stats: StatsSnapshot,
        status: RunStatus,
    ) -> Self {
        Self {
            schema_version: RECORD_SCHEMA_VERSION,
            id: Uuid::new_v4().to_string(),
            saved_at_unix_ms,
            address: config.selected_address(),
            config,
            stats,
            status,
        }
    }

    pub fn is_readable(&self) -> bool {
        self.schema_version == RECORD_SCHEMA_VERSION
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
        let record = SpeedRecord::new(123, config.clone(), stats, RunStatus::Paused);
        let mut changed = config;
        changed.threads = 128;
        assert_eq!(record.config.threads, 8);
        assert_eq!(record.stats.average_bits_per_second, 4_000);
        assert!(record.is_readable());
    }
}
