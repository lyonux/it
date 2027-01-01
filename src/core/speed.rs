use std::{collections::VecDeque, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

pub const SPEED_SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
/// 不足半个采样周期的窗口不单独成点：几十毫秒里的几个数据块算不出稳定的速度，
/// 在暂停或继续的边界上只会留下虚假的尖峰或凹陷。
pub const MIN_SAMPLE_WINDOW: Duration = Duration::from_millis(250);
pub const MAX_SPEED_SAMPLES: usize = 1_200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedSample {
    pub recorded_at_unix_ms: i64,
    pub active_ms: u64,
    pub bytes_per_second: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeedSnapshot {
    pub samples: Arc<[SpeedSample]>,
    pub realtime_bytes_per_second: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
struct SampleBaseline {
    bytes: u64,
    active_ms: u64,
}

#[derive(Debug, Default)]
pub struct SpeedSampler {
    samples: VecDeque<SpeedSample>,
    snapshot: Arc<[SpeedSample]>,
    baseline: Option<SampleBaseline>,
    realtime_bytes_per_second: Option<u64>,
}

impl SpeedSampler {
    /// 开始新的运行段，但保留此前曲线。首个新窗口完成前不显示旧实时速度。
    pub fn start(&mut self, bytes: u64, active_ms: u64) {
        self.baseline = Some(SampleBaseline { bytes, active_ms });
        self.realtime_bytes_per_second = None;
    }

    /// 记录一个窗口终点。有效时间不足 [`MIN_SAMPLE_WINDOW`] 的零头（包括为零）
    /// 不丢弃已收到字节，而留给下一窗口计量。
    pub fn sample(&mut self, bytes: u64, active_ms: u64, recorded_at_unix_ms: i64) -> bool {
        if self.settle(bytes, active_ms, recorded_at_unix_ms, min_window_ms()) {
            self.realtime_bytes_per_second =
                self.samples.back().map(|sample| sample.bytes_per_second);
            return true;
        }
        false
    }

    /// 结算已经发生的零头，不论窗口多短。只在曲线还没有任何一点、却要保存记录时
    /// 使用：有了有效数据就能保存，不让一个零头把记录整个挡住。
    pub fn sample_scraps(&mut self, bytes: u64, active_ms: u64, recorded_at_unix_ms: i64) -> bool {
        self.settle(bytes, active_ms, recorded_at_unix_ms, 1)
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn snapshot(&self) -> SpeedSnapshot {
        SpeedSnapshot {
            samples: Arc::clone(&self.snapshot),
            realtime_bytes_per_second: self.realtime_bytes_per_second,
        }
    }

    fn rebuild_snapshot(&mut self) {
        self.snapshot = self.samples.iter().copied().collect::<Vec<_>>().into();
    }

    /// 窗口自基线起已持续 `min_window_ms` 才成点，并把基线移到这个终点。
    fn settle(
        &mut self,
        bytes: u64,
        active_ms: u64,
        recorded_at_unix_ms: i64,
        min_window_ms: u64,
    ) -> bool {
        let Some(baseline) = self.baseline else {
            return false;
        };
        let elapsed = active_ms.saturating_sub(baseline.active_ms);
        if elapsed < min_window_ms {
            return false;
        }
        let received = bytes.saturating_sub(baseline.bytes);
        let bytes_per_second =
            ((u128::from(received) * 1_000) / u128::from(elapsed)).min(u128::from(u64::MAX)) as u64;
        self.baseline = Some(SampleBaseline { bytes, active_ms });
        self.samples.push_back(SpeedSample {
            recorded_at_unix_ms,
            active_ms,
            bytes_per_second,
        });
        if self.samples.len() > MAX_SPEED_SAMPLES {
            self.samples.pop_front();
        }
        self.rebuild_snapshot();
        true
    }
}

fn min_window_ms() -> u64 {
    MIN_SAMPLE_WINDOW.as_millis() as u64
}

pub fn samples_are_valid(samples: &[SpeedSample]) -> bool {
    samples.len() <= MAX_SPEED_SAMPLES
        && samples.iter().all(|sample| sample.active_ms > 0)
        && samples
            .windows(2)
            .all(|pair| pair[0].active_ms < pair[1].active_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_speed_uses_only_the_current_active_window() {
        let mut sampler = SpeedSampler::default();
        sampler.start(0, 0);
        assert!(!sampler.sample(100, 0, 1));
        assert!(sampler.sample(600, 500, 501));
        assert!(sampler.sample(600, 1_000, 1_001));
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), 2);
        assert_eq!(snapshot.samples[0].bytes_per_second, 1_200);
        assert_eq!(snapshot.samples[1].bytes_per_second, 0);
        assert_eq!(snapshot.realtime_bytes_per_second, Some(0));
    }

    #[test]
    fn resume_does_not_include_paused_time_or_duplicate_bytes() {
        let mut sampler = SpeedSampler::default();
        sampler.start(0, 0);
        sampler.sample(1_000, 500, 500);
        sampler.start(1_000, 500);
        assert!(sampler.snapshot().realtime_bytes_per_second.is_none());
        sampler.sample(1_500, 1_000, 20_000);
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), 2);
        assert_eq!(snapshot.samples[1].active_ms, 1_000);
        assert_eq!(snapshot.samples[1].bytes_per_second, 1_000);
        assert_eq!(snapshot.samples[1].recorded_at_unix_ms, 20_000);
    }

    #[test]
    fn short_scraps_of_a_window_do_not_become_samples() {
        assert_eq!(MIN_SAMPLE_WINDOW * 2, SPEED_SAMPLE_INTERVAL);
        let mut sampler = SpeedSampler::default();
        sampler.start(0, 0);
        sampler.sample(1_000, 500, 500);
        // A pause 100 ms into the next window leaves no point of its own,
        // and the last real-time value stands until a window completes.
        assert!(!sampler.sample(1_200, 600, 601));
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), 1);
        assert_eq!(snapshot.realtime_bytes_per_second, Some(2_000));
        // Nor does a tick 100 ms after a resume: its bytes join the next
        // window instead of starting the curve again with a noisy dip.
        sampler.start(1_200, 600);
        assert!(!sampler.sample(1_300, 700, 701));
        assert!(sampler.snapshot().realtime_bytes_per_second.is_none());
        assert!(sampler.sample(1_825, 1_100, 1_101));
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), 2);
        assert_eq!(snapshot.samples[1].active_ms, 1_100);
        assert_eq!(snapshot.samples[1].bytes_per_second, 1_250);
        // Half a window is enough to be a point.
        assert!(sampler.sample(1_900, 1_350, 1_351));
        assert_eq!(sampler.snapshot().samples.len(), 3);
    }

    #[test]
    fn a_scrap_can_still_form_the_first_point_of_a_saved_record() {
        let mut sampler = SpeedSampler::default();
        sampler.start(0, 0);
        // Too short for a regular point, and the real-time value stays unset...
        assert!(!sampler.sample(400, 100, 1));
        assert!(sampler.is_empty());
        // ...but a save settles what has happened when nothing else would be charted.
        assert!(sampler.sample_scraps(400, 100, 2));
        assert!(sampler.snapshot().realtime_bytes_per_second.is_none());
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), 1);
        assert_eq!(snapshot.samples[0].bytes_per_second, 4_000);
        // Nothing new has happened since: a second save adds nothing.
        assert!(!sampler.sample_scraps(400, 100, 3));
        assert_eq!(sampler.snapshot().samples.len(), 1);
    }

    #[test]
    fn capacity_is_bounded_and_older_snapshots_stay_intact() {
        let step = SPEED_SAMPLE_INTERVAL.as_millis() as u64;
        let mut sampler = SpeedSampler::default();
        sampler.start(0, 0);
        for index in 0..=MAX_SPEED_SAMPLES {
            let active_ms = (index as u64 + 1) * step;
            assert!(sampler.sample(0, active_ms, index as i64));
        }
        let retained = sampler.snapshot();
        assert_eq!(retained.samples.len(), MAX_SPEED_SAMPLES);
        assert_eq!(retained.samples[0].active_ms, 2 * step);
        // Later samples drop the oldest ones without touching what was handed out.
        sampler.sample(0, (MAX_SPEED_SAMPLES as u64 + 2) * step, 0);
        assert_eq!(retained.samples.len(), MAX_SPEED_SAMPLES);
        assert_eq!(retained.samples[0].active_ms, 2 * step);
        assert_eq!(sampler.snapshot().samples[0].active_ms, 3 * step);
    }

    #[test]
    fn persisted_samples_must_be_ordered_and_bounded() {
        let valid = SpeedSample {
            recorded_at_unix_ms: 1,
            active_ms: 500,
            bytes_per_second: 10,
        };
        assert!(samples_are_valid(&[valid]));
        assert!(!samples_are_valid(&[SpeedSample {
            active_ms: 0,
            ..valid
        }]));
        assert!(!samples_are_valid(&[valid, valid]));
        assert!(!samples_are_valid(&vec![
            SpeedSample {
                active_ms: 1,
                ..valid
            };
            MAX_SPEED_SAMPLES + 1
        ]));
    }
}
