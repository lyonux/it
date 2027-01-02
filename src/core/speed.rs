use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};

pub const SPEED_SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
/// 不足半个采样周期的窗口不单独成点：几十毫秒里的几个数据块算不出稳定的速度，
/// 在暂停或继续的边界上只会留下虚假的尖峰或凹陷。
pub const MIN_SAMPLE_WINDOW: Duration = Duration::from_millis(250);
/// 原始采样点超过这个数就触发聚合降采样。采样本身不设丢弃上限：更早的
/// 样本以上下包络的形式保留，只有重置才清空曲线。
pub const COMPRESS_ABOVE: usize = 3_000;
/// 压缩后包络点对（上、下各一点）的数量上限。
pub const MAX_ENVELOPE_PAIRS: usize = 2_400;
/// 压缩时最新这些原始点保持原始粒度，只聚合更早的样本。
pub const RAW_TAIL: usize = 1_200;
/// 桶宽的下限（两个采样周期）：只装得下一个点的桶起不到压缩作用。
const MIN_BUCKET_MS: u64 = 1_000;

/// 每个采样器各自的代际。重置会换一个新的，迟到的压缩结果因此写不进新一轮。
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedSample {
    pub recorded_at_unix_ms: i64,
    pub active_ms: u64,
    pub bytes_per_second: u64,
}

/// 一对包络点：同一个桶起始时间上的上、下包络速度。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopePair {
    pub active_ms: u64,
    pub upper: u64,
    pub lower: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeedSnapshot {
    pub samples: Arc<[SpeedSample]>,
    pub envelope: Arc<[EnvelopePair]>,
    pub realtime_bytes_per_second: Option<u64>,
    /// 本轮出现过的最高速度；速度的展示单位据此只升不降。
    pub peak_bytes_per_second: u64,
}

#[derive(Clone, Copy, Debug)]
struct SampleBaseline {
    bytes: u64,
    active_ms: u64,
}

/// 一次压缩的输入，连同识别它的两个标记：代际，以及输入时最早的原始点。
pub struct CompressionInput {
    pub generation: u64,
    pub first_raw_ms: Option<u64>,
    pub raw: Arc<[SpeedSample]>,
    pub envelope: Arc<[EnvelopePair]>,
    pub bucket_ms: u64,
}

/// 一次压缩的结果；只有它来源的那个采样器状态仍在时才写得回去。
pub struct Compressed {
    generation: u64,
    first_raw_ms: Option<u64>,
    pub envelope: Arc<[EnvelopePair]>,
    /// 从这个有效时间起的原始点仍是原始粒度。
    pub cut_active_ms: u64,
    pub bucket_ms: u64,
}

#[derive(Debug)]
pub struct SpeedSampler {
    samples: VecDeque<SpeedSample>,
    snapshot: Arc<[SpeedSample]>,
    envelope: Arc<[EnvelopePair]>,
    bucket_ms: u64,
    baseline: Option<SampleBaseline>,
    realtime_bytes_per_second: Option<u64>,
    peak_bytes_per_second: u64,
    generation: u64,
}

impl Default for SpeedSampler {
    fn default() -> Self {
        Self {
            samples: VecDeque::new(),
            snapshot: Vec::new().into(),
            envelope: Vec::new().into(),
            bucket_ms: 0,
            baseline: None,
            realtime_bytes_per_second: None,
            peak_bytes_per_second: 0,
            generation: GENERATIONS.fetch_add(1, Ordering::Relaxed),
        }
    }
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
        self.samples.is_empty() && self.envelope.is_empty()
    }

    pub fn snapshot(&self) -> SpeedSnapshot {
        SpeedSnapshot {
            samples: Arc::clone(&self.snapshot),
            envelope: Arc::clone(&self.envelope),
            realtime_bytes_per_second: self.realtime_bytes_per_second,
            peak_bytes_per_second: self.peak_bytes_per_second,
        }
    }

    pub fn needs_compression(&self) -> bool {
        self.samples.len() > COMPRESS_ABOVE
    }

    /// 当前可压缩时的输入；原始点还不够多时为 `None`。
    pub fn compression_input(&self) -> Option<CompressionInput> {
        self.needs_compression().then(|| CompressionInput {
            generation: self.generation,
            first_raw_ms: self.samples.front().map(|sample| sample.active_ms),
            raw: Arc::clone(&self.snapshot),
            envelope: Arc::clone(&self.envelope),
            bucket_ms: self.bucket_ms,
        })
    }

    /// 保存记录前的同步压缩：后台任务还没回来时，记录也写压缩后的包络。
    pub fn compress_now(&mut self) {
        let Some(input) = self.compression_input() else {
            return;
        };
        if let Some(result) = compress(input) {
            self.apply_compressed(result);
        }
    }

    /// 写回压缩结果。过时的结果（重置之后，或原始点已被后来的压缩收走）直接丢弃。
    pub fn apply_compressed(&mut self, result: Compressed) -> bool {
        if result.generation != self.generation
            || result.first_raw_ms != self.samples.front().map(|sample| sample.active_ms)
        {
            return false;
        }
        self.samples
            .retain(|sample| sample.active_ms >= result.cut_active_ms);
        self.envelope = result.envelope;
        self.bucket_ms = result.bucket_ms;
        self.rebuild_snapshot();
        true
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
        self.peak_bytes_per_second = self.peak_bytes_per_second.max(bytes_per_second);
        self.rebuild_snapshot();
        true
    }
}

fn min_window_ms() -> u64 {
    MIN_SAMPLE_WINDOW.as_millis() as u64
}

/// 把较早的原始样本与现有包络按有效时间分桶，每个桶输出一对包络点：上包络取
/// 桶内最大速度，下包络取桶内最小速度，时间取桶起始时间，不用均值，桶内的
/// 峰值与谷值都留着。最新 [`RAW_TAIL`] 个原始点保持原样。桶宽从 [`MIN_BUCKET_MS`]
/// 起按 2 倍增长，直到点对数不超过 [`MAX_ENVELOPE_PAIRS`]；锚点是最早被压缩的
/// 样本，之后每次都从它起算，旧包络因此整桶并进新桶。
pub fn compress(input: CompressionInput) -> Option<Compressed> {
    let raw = &input.raw;
    if raw.len() <= RAW_TAIL {
        return None;
    }
    let cut_active_ms = raw[raw.len() - RAW_TAIL].active_ms;
    let anchor = input
        .envelope
        .first()
        .map_or(raw[0].active_ms, |pair| pair.active_ms);
    let last = raw[raw.len() - RAW_TAIL - 1].active_ms;
    let span = last.saturating_sub(anchor);
    let needed = span.div_ceil((MAX_ENVELOPE_PAIRS as u64) - 1);
    let bucket_ms = bucket_width(needed.max(MIN_BUCKET_MS).max(input.bucket_ms));

    let mut buckets: Vec<EnvelopePair> = Vec::with_capacity(MAX_ENVELOPE_PAIRS + 1);
    let mut fold = |time: u64, upper: u64, lower: u64| {
        let start = anchor + time.saturating_sub(anchor) / bucket_ms * bucket_ms;
        if let Some(last) = buckets.last_mut()
            && last.active_ms == start
        {
            last.upper = last.upper.max(upper);
            last.lower = last.lower.min(lower);
        } else {
            buckets.push(EnvelopePair {
                active_ms: start,
                upper,
                lower,
            });
        }
    };
    for pair in input.envelope.iter() {
        fold(pair.active_ms, pair.upper, pair.lower);
    }
    for sample in &raw[..raw.len() - RAW_TAIL] {
        fold(
            sample.active_ms,
            sample.bytes_per_second,
            sample.bytes_per_second,
        );
    }
    Some(Compressed {
        generation: input.generation,
        first_raw_ms: input.first_raw_ms,
        envelope: buckets.into(),
        cut_active_ms,
        bucket_ms,
    })
}

/// 不低于 `at_least` 的桶宽：[`MIN_BUCKET_MS`] 的 2 的幂倍。
fn bucket_width(at_least: u64) -> u64 {
    let mut width = MIN_BUCKET_MS;
    while width < at_least {
        width *= 2;
    }
    width
}

pub fn samples_are_valid(samples: &[SpeedSample]) -> bool {
    samples.len() <= COMPRESS_ABOVE
        && samples.iter().all(|sample| sample.active_ms > 0)
        && samples
            .windows(2)
            .all(|pair| pair[0].active_ms < pair[1].active_ms)
}

pub fn envelope_are_valid(envelope: &[EnvelopePair]) -> bool {
    envelope.len() <= MAX_ENVELOPE_PAIRS
        && envelope
            .iter()
            .all(|pair| pair.active_ms > 0 && pair.upper >= pair.lower)
        && envelope
            .windows(2)
            .all(|pair| pair[0].active_ms < pair[1].active_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::stats::speed_unit_for;

    /// 以 500 ms 为步长记录若干点，每步收到 `delta` 字节：速度因此是 `2 × delta`。
    fn record(sampler: &mut SpeedSampler, bytes: &mut u64, deltas: impl IntoIterator<Item = u64>) {
        let first = sampler
            .snapshot()
            .samples
            .last()
            .map_or(0, |sample| sample.active_ms);
        for (index, delta) in deltas.into_iter().enumerate() {
            *bytes += delta;
            let active_ms = first + (index as u64 + 1) * 500;
            assert!(sampler.sample(*bytes, active_ms, active_ms as i64));
        }
    }

    /// 一轮超过触发阈值的原始点（3001 个），尚未压缩。
    fn over_threshold() -> (SpeedSampler, u64) {
        let mut sampler = SpeedSampler::default();
        let mut bytes = 0;
        sampler.start(0, 0);
        record(&mut sampler, &mut bytes, 1..=3_001);
        assert!(sampler.needs_compression());
        (sampler, bytes)
    }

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
        assert_eq!(snapshot.peak_bytes_per_second, 1_200);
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
    fn older_samples_fold_into_an_envelope_instead_of_being_dropped() {
        let (mut sampler, _bytes) = over_threshold();
        let result = compress(sampler.compression_input().unwrap()).unwrap();
        assert!(sampler.apply_compressed(result));
        let snapshot = sampler.snapshot();
        // The newest 1200 points keep their granularity, nothing is lost:
        // the 1801 older ones became 901 pairs of two in 1 s buckets.
        assert_eq!(snapshot.samples.len(), RAW_TAIL);
        assert_eq!(snapshot.samples[0].active_ms, 1_802 * 500);
        assert_eq!(snapshot.envelope.len(), 901);
        assert!(envelope_are_valid(&snapshot.envelope));
        assert_eq!(snapshot.envelope[0].active_ms, 500);
        assert_eq!(
            (snapshot.envelope[0].upper, snapshot.envelope[0].lower),
            (4, 2)
        );
        assert_eq!(snapshot.envelope[900].active_ms, 900_500);
        // 1801 older points: 900 buckets of two, then one alone.
        assert_eq!(
            (snapshot.envelope[900].upper, snapshot.envelope[900].lower),
            (3_602, 3_602)
        );
        assert!(!sampler.needs_compression());
        assert_eq!(snapshot.peak_bytes_per_second, 6_002);
        assert_eq!(sampler.snapshot().samples, snapshot.samples);
    }

    #[test]
    fn recompression_widens_the_buckets_and_keeps_every_peak_and_valley() {
        let (mut sampler, mut bytes) = over_threshold();
        sampler.compress_now();
        let first = sampler.snapshot();
        assert_eq!(first.envelope.len(), 901);
        // Twice more past the trigger, with a sawtooth so each bucket has
        // a distinct high and low. 1 s buckets still hold the first round's
        // 901 + 1200 pairs; the second needs 2 s buckets (1651 pairs). The
        // recorded bytes come out as twice as many bytes per second.
        for (round, pairs, bucket_ms, top) in [(0, 2_101, 1_000, 21_200), (1, 1_651, 2_000, 23_200)]
        {
            record(
                &mut sampler,
                &mut bytes,
                (0..2_400).map(|index| 10_000 + round * 1_000 + (index % 7) * 100),
            );
            assert!(sampler.needs_compression());
            sampler.compress_now();
            let snapshot = sampler.snapshot();
            assert!(envelope_are_valid(&snapshot.envelope));
            assert_eq!(snapshot.envelope.len(), pairs);
            assert_eq!(snapshot.samples.len(), RAW_TAIL);
            // Every earlier pair lies inside a later one: its peak and valley
            // survive the merge.
            for old in first.envelope.iter() {
                let new = snapshot
                    .envelope
                    .iter()
                    .rev()
                    .find(|pair| pair.active_ms <= old.active_ms)
                    .unwrap();
                assert!(new.upper >= old.upper && new.lower <= old.lower);
            }
            assert_eq!(
                snapshot.envelope.iter().map(|pair| pair.upper).max(),
                Some(top)
            );
            assert_eq!(
                snapshot.envelope.iter().map(|pair| pair.lower).min(),
                Some(2)
            );
            // Every start is still on the original anchor, in buckets of
            // `bucket_ms`.
            for pair in snapshot.envelope.windows(2) {
                assert_eq!(pair[1].active_ms - pair[0].active_ms, bucket_ms);
            }
            assert_eq!((snapshot.envelope[0].active_ms - 500) % bucket_ms, 0);
        }
    }

    #[test]
    fn stale_results_never_reach_a_reset_or_a_newer_state() {
        // After a reset the old round's envelope must not come back.
        let (mut sampler, _bytes) = over_threshold();
        let stale = compress(sampler.compression_input().unwrap()).unwrap();
        sampler = SpeedSampler::default();
        assert!(!sampler.apply_compressed(stale));
        assert!(sampler.is_empty());

        // A synchronous compression (a save) got there first.
        let (mut sampler, _bytes) = over_threshold();
        let stale = compress(sampler.compression_input().unwrap()).unwrap();
        sampler.compress_now();
        let before = sampler.snapshot();
        assert!(!sampler.apply_compressed(stale));
        assert_eq!(sampler.snapshot(), before);

        // Samples that arrived meanwhile stay: the input is still current.
        let (mut sampler, mut bytes) = over_threshold();
        let result = compress(sampler.compression_input().unwrap()).unwrap();
        record(&mut sampler, &mut bytes, [7, 8, 9]);
        assert!(sampler.apply_compressed(result));
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), RAW_TAIL + 3);
        assert_eq!(snapshot.samples.last().unwrap().bytes_per_second, 18);
    }

    #[test]
    fn the_peak_drives_the_unit_and_only_a_reset_clears_it() {
        let mut sampler = SpeedSampler::default();
        let mut bytes = 0;
        sampler.start(0, 0);
        record(&mut sampler, &mut bytes, [100]);
        assert_eq!(speed_unit_for(sampler.snapshot().peak_bytes_per_second), 0);
        record(&mut sampler, &mut bytes, [1_000_000]);
        assert_eq!(speed_unit_for(sampler.snapshot().peak_bytes_per_second), 2);
        // Resuming and compressing both keep the peak.
        sampler.start(bytes, 1_000);
        record(&mut sampler, &mut bytes, std::iter::repeat_n(1, 3_100));
        sampler.compress_now();
        assert_eq!(sampler.snapshot().peak_bytes_per_second, 2_000_000);
        assert_eq!(SpeedSampler::default().snapshot().peak_bytes_per_second, 0);
    }

    #[test]
    fn persisted_series_must_be_ordered_and_bounded() {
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
            COMPRESS_ABOVE + 1
        ]));
        let pair = EnvelopePair {
            active_ms: 1_000,
            upper: 10,
            lower: 5,
        };
        assert!(envelope_are_valid(&[pair]));
        assert!(!envelope_are_valid(&[EnvelopePair { lower: 11, ..pair }]));
        assert!(!envelope_are_valid(&[pair, pair]));
        assert!(!envelope_are_valid(&vec![
            EnvelopePair {
                active_ms: 1,
                ..pair
            };
            MAX_ENVELOPE_PAIRS + 1
        ]));
    }
}
