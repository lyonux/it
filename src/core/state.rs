use serde::{Deserialize, Serialize};
use web_time::Instant;

use crate::core::stats::{SessionStats, StatsSnapshot};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunStatus {
    #[default]
    Idle,
    Running,
    Paused,
    LimitReached,
    Failed,
}

impl RunStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "未开始",
            Self::Running => "运行中",
            Self::Paused => "已暂停",
            Self::LimitReached => "已达到流量上限",
            Self::Failed => "失败／中断",
        }
    }

    pub fn action_label(self) -> &'static str {
        match self {
            Self::Running => "暂停",
            Self::Paused => "继续",
            Self::Idle | Self::LimitReached | Self::Failed => "开始",
        }
    }

    pub fn is_running(self) -> bool {
        self == Self::Running
    }
}

#[derive(Debug, Default)]
pub struct SpeedSession {
    pub status: RunStatus,
    pub stats: SessionStats,
    pub error: Option<String>,
}

impl SpeedSession {
    pub fn start(&mut self, now: Instant) {
        self.status = RunStatus::Running;
        self.error = None;
        self.stats.start(now);
    }

    pub fn pause(&mut self, now: Instant) -> Result<(), String> {
        if self.status == RunStatus::Running {
            self.stats.stop(now)?;
            self.status = RunStatus::Paused;
        }
        Ok(())
    }

    pub fn fail(&mut self, now: Instant, reason: String) -> Result<(), String> {
        if self.status == RunStatus::Running {
            self.stats.stop(now)?;
        }
        self.status = RunStatus::Failed;
        self.error = Some(reason);
        Ok(())
    }

    pub fn reach_limit(&mut self, now: Instant) -> Result<(), String> {
        if self.status == RunStatus::Running {
            self.stats.stop(now)?;
        }
        self.status = RunStatus::LimitReached;
        self.error = None;
        Ok(())
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn snapshot(&self, now: Instant) -> StatsSnapshot {
        self.stats.snapshot(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn failure_and_restart_keep_accumulated_results() {
        let now = Instant::now();
        let mut session = SpeedSession::default();
        session.start(now);
        session.stats.add_bytes(1_000, now).unwrap();
        session
            .fail(now + Duration::from_secs(1), "连接失败".to_owned())
            .unwrap();
        assert_eq!(session.status, RunStatus::Failed);
        assert_eq!(session.snapshot(now + Duration::from_secs(20)).bytes, 1_000);
        session.start(now + Duration::from_secs(20));
        assert_eq!(session.status, RunStatus::Running);
        assert_eq!(session.snapshot(now + Duration::from_secs(21)).bytes, 1_000);
        assert_eq!(
            session.snapshot(now + Duration::from_secs(21)).active_ms,
            2_000
        );
    }

    #[test]
    fn only_reset_clears_the_session() {
        let now = Instant::now();
        let mut session = SpeedSession::default();
        session.start(now);
        session.stats.add_bytes(100, now).unwrap();
        session.pause(now + Duration::from_secs(1)).unwrap();
        assert_eq!(session.snapshot(now).bytes, 100);
        session.reset();
        assert_eq!(session.status, RunStatus::Idle);
        assert_eq!(session.snapshot(now).bytes, 0);
        assert_eq!(session.snapshot(now).active_ms, 0);
    }
}
