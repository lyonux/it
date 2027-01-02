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
/// 同值裁剪的触发长度：连续这么多速度值相同的点只留首尾。
const SAME_VALUE_RUN: usize = 3;

/// 每个采样器各自的代际。重置会换一个新的，迟到的压缩结果因此写不进新一轮。
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

/// 一个采样点：采样时刻的 Unix 毫秒时间戳与窗口内算出的速度。时间戳是唯一的
/// 时间字段，图表与聚合都以它为准；本地时区只在渲染时转换，存储里不带偏移。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedSample {
    pub recorded_at_unix_ms: i64,
    pub bytes_per_second: u64,
}

/// 一对包络点：同一个桶起始时刻（Unix 毫秒）上的上、下包络速度。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopePair {
    pub recorded_at_unix_ms: i64,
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
    pub first_raw_at: Option<i64>,
    pub raw: Arc<[SpeedSample]>,
    pub envelope: Arc<[EnvelopePair]>,
    pub bucket_ms: u64,
}

/// 一次压缩的结果；只有它来源的那个采样器状态仍在时才写得回去。
pub struct Compressed {
    generation: u64,
    first_raw_at: Option<i64>,
    pub envelope: Arc<[EnvelopePair]>,
    /// 保留的原始尾部（已做同值裁剪）：它之后的原始点仍是原始粒度。
    pub tail: Arc<[SpeedSample]>,
    /// 输入里最后一个原始点的时刻；之后到达的点不属于这次聚合，原样保留。
    pub last_input_at: i64,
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
            first_raw_at: self
                .samples
                .front()
                .map(|sample| sample.recorded_at_unix_ms),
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
    /// 输入之后到达的原始点不属于这次聚合，原样保留，随下一次聚合一并裁剪。
    pub fn apply_compressed(&mut self, result: Compressed) -> bool {
        if result.generation != self.generation
            || result.first_raw_at
                != self
                    .samples
                    .front()
                    .map(|sample| sample.recorded_at_unix_ms)
        {
            return false;
        }
        let newer_from = self
            .samples
            .iter()
            .position(|sample| sample.recorded_at_unix_ms > result.last_input_at)
            .unwrap_or(self.samples.len());
        let newer = self.samples.split_off(newer_from);
        self.samples.clear();
        self.samples.extend(result.tail.iter().copied());
        self.samples.extend(newer);
        self.envelope = result.envelope;
        self.bucket_ms = result.bucket_ms;
        self.rebuild_snapshot();
        true
    }

    fn rebuild_snapshot(&mut self) {
        self.snapshot = self.samples.iter().copied().collect::<Vec<_>>().into();
    }

    /// 窗口自基线起已持续 `min_window_ms` 才成点，并把基线移到这个终点。
    /// 时间戳只在采样时刻记录一次；时钟回拨或停摆时至少比上一点晚 1 ms，
    /// 持久化的序列因此始终严格递增。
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
        let recorded_at_unix_ms =
            recorded_at_unix_ms.max(self.samples.back().map_or(recorded_at_unix_ms, |sample| {
                sample.recorded_at_unix_ms.saturating_add(1)
            }));
        self.baseline = Some(SampleBaseline { bytes, active_ms });
        self.samples.push_back(SpeedSample {
            recorded_at_unix_ms,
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

/// 把较早的原始样本与现有包络按时间戳分桶，每个桶输出一对包络点：上包络取桶内
/// 最大速度，下包络取桶内最小速度，时间取桶起始时刻，不用均值，桶内的峰值与谷值
/// 都留着。最新 [`RAW_TAIL`] 个原始点保持原样。桶宽从 [`MIN_BUCKET_MS`] 起按 2 倍
/// 增长，直到点对数不超过 [`MAX_ENVELOPE_PAIRS`]；锚点是最早被压缩的样本，之后
/// 每次都从它起算，旧包络因此整桶并进新桶。
///
/// 同值裁剪不单独成步，只在这次聚合里一并执行：聚合输出（包络点对与保留的原始
/// 尾部）中连续 [`SAME_VALUE_RUN`] 个及以上速度值相同的点只留首尾。两次聚合之间
/// 新到的原始点不裁剪，等下一次聚合。
pub fn compress(input: CompressionInput) -> Option<Compressed> {
    let raw = &input.raw;
    if raw.len() <= RAW_TAIL {
        return None;
    }
    let tail_start = raw.len() - RAW_TAIL;
    let anchor = input
        .envelope
        .first()
        .map_or(raw[0].recorded_at_unix_ms, |pair| pair.recorded_at_unix_ms);
    let last_input_at = raw[raw.len() - 1].recorded_at_unix_ms;
    let span = u64::try_from(
        raw[tail_start - 1]
            .recorded_at_unix_ms
            .saturating_sub(anchor),
    )
    .unwrap_or(0);
    let needed = span.div_ceil((MAX_ENVELOPE_PAIRS as u64) - 1);
    let bucket_ms = bucket_width(needed.max(MIN_BUCKET_MS).max(input.bucket_ms));

    let mut buckets: Vec<EnvelopePair> = Vec::with_capacity(MAX_ENVELOPE_PAIRS + 1);
    let mut fold = |time: i64, upper: u64, lower: u64| {
        let offset = u64::try_from(time.saturating_sub(anchor)).unwrap_or(0);
        let start = anchor + ((offset / bucket_ms) * bucket_ms) as i64;
        if let Some(last) = buckets.last_mut()
            && last.recorded_at_unix_ms == start
        {
            last.upper = last.upper.max(upper);
            last.lower = last.lower.min(lower);
        } else {
            buckets.push(EnvelopePair {
                recorded_at_unix_ms: start,
                upper,
                lower,
            });
        }
    };
    for pair in input.envelope.iter() {
        fold(pair.recorded_at_unix_ms, pair.upper, pair.lower);
    }
    for sample in &raw[..tail_start] {
        fold(
            sample.recorded_at_unix_ms,
            sample.bytes_per_second,
            sample.bytes_per_second,
        );
    }
    // 裁剪以存储的速度值精确相等判定：包络按点对（上下都相同），原始尾部按速度。
    let envelope = trim_same_runs(&buckets, |pair: &EnvelopePair| (pair.upper, pair.lower));
    let tail = trim_same_runs(&raw[tail_start..], |sample: &SpeedSample| {
        sample.bytes_per_second
    });
    Some(Compressed {
        generation: input.generation,
        first_raw_at: input.first_raw_at,
        envelope: envelope.into(),
        tail: tail.into(),
        last_input_at,
        bucket_ms,
    })
}

/// 同值裁剪：连续 [`SAME_VALUE_RUN`] 个及以上 `key` 相同的点只留最左与最右两个，
/// 恰好两个不裁。被裁掉的水平段由留下的首尾两点唯一确定，折线形状不变。
fn trim_same_runs<T: Copy, K: PartialEq>(items: &[T], key: impl Fn(&T) -> K) -> Vec<T> {
    /// 一段同值点：够长就只留首尾，否则原样保留。
    fn flush<T: Copy>(run: &[T], kept: &mut Vec<T>) {
        if run.len() >= SAME_VALUE_RUN {
            kept.push(run[0]);
            kept.push(run[run.len() - 1]);
        } else {
            kept.extend_from_slice(run);
        }
    }

    let mut kept = Vec::with_capacity(items.len());
    let mut run_start = 0;
    for (index, item) in items.iter().enumerate().skip(1) {
        if key(&items[run_start]) != key(item) {
            flush(&items[run_start..index], &mut kept);
            run_start = index;
        }
    }
    flush(&items[run_start..], &mut kept);
    kept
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
        && samples.iter().all(|sample| sample.recorded_at_unix_ms > 0)
        && samples
            .windows(2)
            .all(|pair| pair[0].recorded_at_unix_ms < pair[1].recorded_at_unix_ms)
}

pub fn envelope_are_valid(envelope: &[EnvelopePair]) -> bool {
    envelope.len() <= MAX_ENVELOPE_PAIRS
        && envelope
            .iter()
            .all(|pair| pair.recorded_at_unix_ms > 0 && pair.upper >= pair.lower)
        && envelope
            .windows(2)
            .all(|pair| pair[0].recorded_at_unix_ms < pair[1].recorded_at_unix_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::stats::speed_unit_for;

    /// 以 500 ms 为步长记录若干点，每步收到 `delta` 字节：速度因此是 `2 × delta`。
    /// 时间戳与有效时间同步推进（有效时间即毫秒数），暂停等留空的情形由各用例自己排。
    fn record(sampler: &mut SpeedSampler, bytes: &mut u64, deltas: impl IntoIterator<Item = u64>) {
        let first = sampler
            .snapshot()
            .samples
            .last()
            .map_or(0, |sample| sample.recorded_at_unix_ms as u64);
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
    fn a_pause_leaves_a_gap_on_the_time_axis_and_adds_no_point() {
        let mut sampler = SpeedSampler::default();
        sampler.start(0, 0);
        sampler.sample(1_000, 500, 500);
        // 暂停期间不采样；继续后有效时间接着算，时间戳却是真实时刻。
        sampler.start(1_000, 500);
        assert!(sampler.snapshot().realtime_bytes_per_second.is_none());
        sampler.sample(1_500, 1_000, 120_500);
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), 2);
        assert_eq!(snapshot.samples[0].recorded_at_unix_ms, 500);
        assert_eq!(snapshot.samples[1].recorded_at_unix_ms, 120_500);
        // The pause is the 120 s between the two points, and nothing fills it.
        assert_eq!(
            snapshot.samples[1].recorded_at_unix_ms - snapshot.samples[0].recorded_at_unix_ms,
            120_000
        );
        // Paused wall time and idle bytes stay out of the speed.
        assert_eq!(snapshot.samples[1].bytes_per_second, 1_000);
    }

    #[test]
    fn a_clock_that_stands_still_cannot_break_the_strictly_increasing_series() {
        let mut sampler = SpeedSampler::default();
        sampler.start(0, 0);
        assert!(sampler.sample(1_000, 500, 1_000));
        // The same millisecond again, then one going backwards.
        assert!(sampler.sample(2_000, 1_000, 1_000));
        assert!(sampler.sample(3_000, 1_500, 900));
        let stamps: Vec<i64> = sampler
            .snapshot()
            .samples
            .iter()
            .map(|sample| sample.recorded_at_unix_ms)
            .collect();
        assert_eq!(stamps, [1_000, 1_001, 1_002]);
        assert!(samples_are_valid(&sampler.snapshot().samples));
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
        assert_eq!(snapshot.samples[1].recorded_at_unix_ms, 1_101);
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
        assert_eq!(snapshot.samples[0].recorded_at_unix_ms, 1_802 * 500);
        assert_eq!(snapshot.envelope.len(), 901);
        assert!(envelope_are_valid(&snapshot.envelope));
        assert_eq!(snapshot.envelope[0].recorded_at_unix_ms, 500);
        assert_eq!(
            (snapshot.envelope[0].upper, snapshot.envelope[0].lower),
            (4, 2)
        );
        assert_eq!(snapshot.envelope[900].recorded_at_unix_ms, 900_500);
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
                    .find(|pair| pair.recorded_at_unix_ms <= old.recorded_at_unix_ms)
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
                assert_eq!(
                    pair[1].recorded_at_unix_ms - pair[0].recorded_at_unix_ms,
                    bucket_ms as i64
                );
            }
            assert_eq!(
                (snapshot.envelope[0].recorded_at_unix_ms - 500) % bucket_ms as i64,
                0
            );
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
            bytes_per_second: 10,
        };
        assert!(samples_are_valid(&[valid]));
        assert!(!samples_are_valid(&[SpeedSample {
            recorded_at_unix_ms: 0,
            ..valid
        }]));
        assert!(!samples_are_valid(&[valid, valid]));
        assert!(!samples_are_valid(&vec![
            SpeedSample {
                recorded_at_unix_ms: 1,
                ..valid
            };
            COMPRESS_ABOVE + 1
        ]));
        let pair = EnvelopePair {
            recorded_at_unix_ms: 1_000,
            upper: 10,
            lower: 5,
        };
        assert!(envelope_are_valid(&[pair]));
        assert!(!envelope_are_valid(&[EnvelopePair { lower: 11, ..pair }]));
        assert!(!envelope_are_valid(&[pair, pair]));
        assert!(!envelope_are_valid(&vec![
            EnvelopePair {
                recorded_at_unix_ms: 1,
                ..pair
            };
            MAX_ENVELOPE_PAIRS + 1
        ]));
    }

    #[test]
    fn same_value_runs_keep_only_their_ends() {
        let points = |values: &[u64]| {
            values
                .iter()
                .enumerate()
                .map(|(i, v)| (i as i64, *v))
                .collect::<Vec<_>>()
        };
        let kept = |values: &[u64]| trim_same_runs(&points(values), |point: &(i64, u64)| point.1);
        // A A A A B keeps the first and the last A with their own instants
        // (0 and 3), so the horizontal span and the line are the same, and B.
        assert_eq!(kept(&[1, 1, 1, 1, 2]), [(0, 1), (3, 1), (4, 2)]);
        assert_eq!(kept(&[1, 1, 1]), [(0, 1), (2, 1)]);
        assert_eq!(
            kept(&[5, 1, 1, 1, 2, 2, 2, 7]),
            [(0, 5), (1, 1), (3, 1), (4, 2), (6, 2), (7, 7)]
        );
        // Exactly two equal values are not trimmed, in either position.
        assert_eq!(kept(&[1, 1, 2, 1, 1]), points(&[1, 1, 2, 1, 1]));
        assert_eq!(kept(&[1, 2, 2]), points(&[1, 2, 2]));
        assert_eq!(kept(&[1]), [(0, 1)]);
        assert!(kept(&[]).is_empty());
    }

    #[test]
    fn constant_speed_folds_into_two_pairs_and_two_raw_points() {
        // 3001 points at one speed: compression keeps the first and the last
        // of the run on both sides of the cut, and nothing else. The 1801
        // older points land in 1 s buckets from the first sample (500 ms):
        // the last bucket of the 901 starts at 900_500; the raw tail begins
        // right after it.
        let mut sampler = SpeedSampler::default();
        let mut bytes = 0;
        sampler.start(0, 0);
        record(&mut sampler, &mut bytes, std::iter::repeat_n(7, 3_001));
        sampler.compress_now();
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.envelope.len(), 2);
        assert_eq!(snapshot.samples.len(), 2);
        assert_eq!(snapshot.envelope[0].recorded_at_unix_ms, 500);
        assert_eq!(snapshot.envelope[1].recorded_at_unix_ms, 900_500);
        assert_eq!(snapshot.samples[0].recorded_at_unix_ms, 901_000);
        assert_eq!(snapshot.samples[1].recorded_at_unix_ms, 3_001 * 500);
        assert!(
            snapshot
                .envelope
                .iter()
                .all(|pair| pair.upper == 14 && pair.lower == 14)
        );
        assert!(
            snapshot
                .samples
                .iter()
                .all(|sample| sample.bytes_per_second == 14)
        );
        assert!(envelope_are_valid(&snapshot.envelope) && samples_are_valid(&snapshot.samples));
        assert_eq!(snapshot.peak_bytes_per_second, 14);
        // The run goes on past the trigger again: the next compression
        // folds the two pairs and the trimmed tail into wider (2 s) buckets,
        // and trims once more. The first point of the round is always kept.
        record(&mut sampler, &mut bytes, std::iter::repeat_n(7, 3_000));
        assert!(sampler.needs_compression());
        sampler.compress_now();
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.envelope.len(), 2);
        assert_eq!(snapshot.samples.len(), 2);
        assert_eq!(snapshot.envelope[0].recorded_at_unix_ms, 500);
        assert_eq!(snapshot.envelope[1].recorded_at_unix_ms, 2_400_500);
        assert_eq!(snapshot.samples[0].recorded_at_unix_ms, 2_401_000);
        assert_eq!(snapshot.samples[1].recorded_at_unix_ms, 6_001 * 500);
        assert!(envelope_are_valid(&snapshot.envelope) && samples_are_valid(&snapshot.samples));
    }

    #[test]
    fn nothing_is_trimmed_before_compression_triggers() {
        let mut sampler = SpeedSampler::default();
        let mut bytes = 0;
        sampler.start(0, 0);
        record(&mut sampler, &mut bytes, std::iter::repeat_n(7, 2_000));
        assert!(!sampler.needs_compression());
        sampler.compress_now();
        let snapshot = sampler.snapshot();
        assert_eq!(snapshot.samples.len(), 2_000);
        assert!(snapshot.envelope.is_empty());
        assert!(
            snapshot
                .samples
                .iter()
                .all(|sample| sample.bytes_per_second == 14)
        );
    }
}
