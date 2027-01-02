//! 速度图表：纵轴为速度，单位随本轮自适应（由标题行标明）；横轴为本地时间线。
//!
//! 每个点以 Unix 毫秒时间戳定位，范围覆盖本轮首个到最后一个采样点之间的真实时间：
//! 暂停期间不产生采样点，暂停时长因此直接体现为曲线上的横向间隔，折线跨过它连接，
//! 不裁剪、不补零、不断开。压缩过的部分以上下包络带显示，最新的原始点保持原始
//! 粒度：同一条曲线的两种分辨率，包络盖住了桶内的峰值与谷值。
//!
//! 横轴刻度对齐到本地时间的整秒／整分／整小时／整天，密度随绘图区宽度自适应；
//! 首尾采样时刻始终有标签，放不下的内部刻度让位。时区只在渲染时转换。
//! 纵轴刻度文本交给 NSH 的默认格式：小数位跟随刻度步长，整根轴保持一致。

use std::{rc::Rc, sync::Arc};

use chrono::{DateTime, Datelike, Days, Duration, Months, NaiveDateTime, TimeZone, Timelike};
use nsh_base::{
    plot::{
        AreaY0, AxisLabelStyle, AxisPlacement, Curve, Scale, TickFormat, area, grid, line, plot,
        plot_axis,
    },
    theme,
};
use nsh_core::{
    element::{RowAccessor, Rows, Style, StyleRefinement},
    prelude::*,
};

use crate::core::{
    speed::{EnvelopePair, SpeedSample},
    stats::{SPEED_UNITS, speed_unit_scale},
};

/// 绘图区左右的留白之和：左侧给纵轴标签，右侧留一点边。
const PLOT_PADDING_PX: f32 = 62.0;
/// 绘图区宽度尚未测得时按这个宽度估算刻度密度。
const FALLBACK_PLOT_WIDTH: f32 = 320.0;
/// text_sm 字号下一个标签字符的估算宽度，以及相邻两个标签之间的最小间距。
const LABEL_CHAR_PX: f32 = 7.5;
const LABEL_GAP_PX: f32 = 8.0;
/// 只有一个采样点时，横轴在它两侧各留的时间。
const SINGLE_POINT_SPAN_MS: i64 = 500;

/// 一次绘制用的曲线：包络、其后的原始点，以及两者共用的速度单位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurveData {
    pub envelope: Arc<[EnvelopePair]>,
    pub samples: Arc<[SpeedSample]>,
    pub unit: usize,
}

impl CurveData {
    pub fn unit_label(&self) -> &'static str {
        SPEED_UNITS[self.unit]
    }
}

pub fn speed_chart(data: impl Fn() -> CurveData + Clone + 'static) -> impl IntoElement {
    let rows = {
        let data = data.clone();
        move || chart_rows(&data())
    };
    let domain = {
        let data = data.clone();
        move || time_domain(&data())
    };
    let x_scale = {
        let domain = domain.clone();
        move || Scale::Linear {
            domain: Some(domain()),
            reverse: false,
        }
    };
    let y_scale = {
        let data = data.clone();
        move || Scale::Linear {
            domain: Some([0.0, speed_domain(&data())]),
            reverse: false,
        }
    };
    let banded = {
        let data = data.clone();
        move || !data().envelope.is_empty()
    };
    let single_point = {
        let banded = banded.clone();
        let data = data.clone();
        move || !banded() && data().samples.len() == 1
    };
    let band = {
        let banded = banded.clone();
        move || banded()
    };
    let band_again = band.clone();
    // 刻度随曲线与绘图区宽度一起算：首尾采样时刻加对齐到本地整点的内部刻度。
    let plot_width = signal(FALLBACK_PLOT_WIDTH);
    let ticks = computed({
        let data = data.clone();
        move || {
            let Some((first, last)) = time_span(&data()) else {
                return Rc::<[Tick]>::from(Vec::new());
            };
            axis_ticks(&chrono::Local, first, last, plot_width.get().max(1.0))
        }
    });
    let tick_values = move || {
        Some(
            ticks
                .get()
                .iter()
                .map(|tick| tick.at_ms as f64)
                .collect::<Vec<f64>>(),
        )
    };
    let tick_format = TickFormat::from_fn(move |_, index| {
        ticks.with_untracked(|ticks| {
            ticks
                .get(index)
                .map_or_else(SharedString::default, |tick| tick.label.clone().into())
        })
    });
    view()
        // 坐标轴标签画在图表盒外的留白里。
        .w(relative(1.0))
        .h(px(240.0))
        .pl(px(52.0))
        .pr(px(10.0))
        .pt(px(8.0))
        .pb(px(24.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            plot_width.set((bounds.size.width.0 - PLOT_PADDING_PX).max(1.0))
        })
        .child(
            plot()
                .accessibility_label("速度图表")
                .w(relative(1.0))
                .h(relative(1.0))
                .text_color(move || theme().muted_foreground)
                .stroke_width(px(2.0))
                .data(rows)
                .x(RowAccessor::key("time"))
                .y(RowAccessor::key("upper"))
                .x_scale(x_scale)
                .y_scale(y_scale)
                .interactive(false)
                .child(grid().stroke_color(move || theme().border))
                // 包络带：上沿到下沿之间的区域，只在压缩过的部分出现。
                .child(when(band, || {
                    area()
                        .curve(Curve::Linear)
                        .y1(RowAccessor::key("upper"))
                        .y0(AreaY0::from("lower"))
                        .fill_color(move || theme().primary.opacity(0.18))
                }))
                // 上包络沿（也是原始点的曲线）。
                .child(
                    line()
                        .curve(Curve::Linear)
                        .y(RowAccessor::key("upper"))
                        .dot(single_point)
                        .dot_style(|s| s.size(px(6.0)).rounded_full().bg(move || theme().primary))
                        .stroke_color(move || theme().primary),
                )
                // 下包络沿，淡一些。
                .child(when(band_again, || {
                    line()
                        .curve(Curve::Linear)
                        .y(RowAccessor::key("lower"))
                        .stroke_color(move || theme().primary.opacity(0.45))
                }))
                .child(
                    // 纵轴用 NSH 的默认刻度文本：小数位跟随刻度步长，同一根轴上
                    // 不会出现“0.50”与“1.0”混排。
                    plot_axis()
                        .placement(AxisPlacement::Left)
                        .ticks(4u32)
                        .label_style(axis_labels())
                        .tick_style(|s| s.w(px(5.0)).h(px(1.0)).bg(move || theme().border))
                        .line_style(|s| s.w(px(1.0)).h(relative(1.0)).bg(move || theme().border)),
                )
                .child(
                    // 横轴：本地时间刻度，位置与文本出自同一份 `ticks`。
                    plot_axis()
                        .placement(AxisPlacement::Bottom)
                        .tick_values(tick_values)
                        .format(tick_format)
                        .label_style(axis_labels())
                        .tick_style(|s| s.w(px(1.0)).h(px(5.0)).bg(move || theme().border))
                        .line_style(|s| s.w(relative(1.0)).h(px(1.0)).bg(move || theme().border)),
                ),
        )
}

/// 包络在前、原始点在后，排成同一条曲线；原始点的上、下沿相同。
fn chart_rows(data: &CurveData) -> Rows {
    let scale = speed_unit_scale(data.unit);
    let len = data.envelope.len() + data.samples.len();
    let mut time = Vec::with_capacity(len);
    let mut upper = Vec::with_capacity(len);
    let mut lower = Vec::with_capacity(len);
    for pair in data.envelope.iter() {
        time.push(pair.recorded_at_unix_ms as f64);
        upper.push(pair.upper as f64 / scale);
        lower.push(pair.lower as f64 / scale);
    }
    for sample in data.samples.iter() {
        time.push(sample.recorded_at_unix_ms as f64);
        let value = sample.bytes_per_second as f64 / scale;
        upper.push(value);
        lower.push(value);
    }
    Rows::from_columns(
        len,
        [
            ("time".into(), time),
            ("upper".into(), upper),
            ("lower".into(), lower),
        ],
    )
}

/// 曲线在时间轴上的首尾：最早的包络点（没有就是最早的原始点）与最晚的原始点
/// （没有就是最晚的包络点）。没有任何点时为 `None`。
fn time_span(data: &CurveData) -> Option<(i64, i64)> {
    let first = data
        .envelope
        .first()
        .map(|pair| pair.recorded_at_unix_ms)
        .or_else(|| {
            data.samples
                .first()
                .map(|sample| sample.recorded_at_unix_ms)
        });
    let last = data
        .samples
        .last()
        .map(|sample| sample.recorded_at_unix_ms)
        .or_else(|| data.envelope.last().map(|pair| pair.recorded_at_unix_ms));
    first.zip(last)
}

/// 横轴范围（Unix 毫秒）：首个到最后一个采样点；只有一个点时在它两侧各留
/// [`SINGLE_POINT_SPAN_MS`]，没有点时给一段可用的空范围。
fn time_domain(data: &CurveData) -> [f64; 2] {
    match time_span(data) {
        Some((first, last)) if first < last => [first as f64, last as f64],
        Some((at, _)) => [
            (at - SINGLE_POINT_SPAN_MS) as f64,
            (at + SINGLE_POINT_SPAN_MS) as f64,
        ],
        None => [0.0, 2.0 * SINGLE_POINT_SPAN_MS as f64],
    }
}

/// 本轮的最高速度，按展示单位换算。
fn peak(data: &CurveData) -> f64 {
    data.envelope
        .iter()
        .map(|pair| pair.upper)
        .chain(data.samples.iter().map(|sample| sample.bytes_per_second))
        .max()
        .unwrap_or(0) as f64
        / speed_unit_scale(data.unit)
}

/// 纵轴上限取“1 / 2 / 5 × 10ⁿ”中不低于峰值的档位，刻度才是整齐的数。
fn speed_domain(data: &CurveData) -> f64 {
    let peak = peak(data);
    if peak <= 0.0 {
        return 1.0;
    }
    let scaled = peak * 1.05;
    let exponent = 10f64.powf(scaled.log10().floor());
    let fraction = scaled / exponent;
    let step = if fraction <= 1.0 {
        1.0
    } else if fraction <= 2.0 {
        2.0
    } else if fraction <= 5.0 {
        5.0
    } else {
        10.0
    };
    step * exponent
}

/// 坐标轴的标签样式：由带类型的样式精修转成图表属性接收的 `Style`。
fn axis_labels() -> AxisLabelStyle {
    AxisLabelStyle::from(Style::from(StyleRefinement::default().text_sm()))
}

/// 横轴上的一个刻度：位置（Unix 毫秒）与标签文本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tick {
    pub at_ms: i64,
    pub label: String,
}

/// 刻度步长：在本地墙上时间里整秒、整天或整月递增。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Seconds(i64),
    Days(u64),
    Months(u32),
}

/// 候选步长，由小到大；横轴取第一个在绘图区宽度里放得下的。
const STEPS: [Step; 24] = [
    Step::Seconds(1),
    Step::Seconds(2),
    Step::Seconds(5),
    Step::Seconds(10),
    Step::Seconds(15),
    Step::Seconds(30),
    Step::Seconds(60),
    Step::Seconds(120),
    Step::Seconds(300),
    Step::Seconds(600),
    Step::Seconds(900),
    Step::Seconds(1_800),
    Step::Seconds(3_600),
    Step::Seconds(7_200),
    Step::Seconds(10_800),
    Step::Seconds(21_600),
    Step::Seconds(43_200),
    Step::Days(1),
    Step::Days(2),
    Step::Days(7),
    Step::Months(1),
    Step::Months(3),
    Step::Months(6),
    Step::Months(12),
];

/// 标签写到的精度：秒、分，或只写日期（月步长写到月）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Precision {
    Seconds,
    Minutes,
    Date,
    Month,
}

impl Precision {
    /// 用来估算宽度的样例标签：与真实标签等长。
    fn sample(self, with_date: bool) -> String {
        let plain = match self {
            Precision::Seconds => "00:00:00",
            Precision::Minutes => "00:00",
            Precision::Date => "00-00",
            Precision::Month => "0000-00",
        };
        // Only time labels carry the date; date and month labels are one.
        if with_date && matches!(self, Precision::Seconds | Precision::Minutes) {
            format!("00-00 {plain}")
        } else {
            plain.to_owned()
        }
    }
}

impl Step {
    /// 一步的大致时长（毫秒），只用来估算刻度数量。
    fn approx_ms(self) -> f64 {
        match self {
            Step::Seconds(seconds) => seconds as f64 * 1_000.0,
            Step::Days(days) => days as f64 * 86_400_000.0,
            Step::Months(months) => months as f64 * 2_592_000_000.0,
        }
    }

    /// 内部刻度写到的精度。
    fn precision(self) -> Precision {
        match self {
            Step::Seconds(seconds) if seconds < 60 => Precision::Seconds,
            Step::Seconds(_) => Precision::Minutes,
            Step::Days(_) => Precision::Date,
            Step::Months(_) => Precision::Month,
        }
    }

    /// 严格晚于 `after` 的第一个步长边界（本地墙上时间）：秒级边界按一天里的秒数
    /// 对齐，天级边界是午夜，月级边界是月初。
    fn first_after(self, after: NaiveDateTime) -> NaiveDateTime {
        let midnight = after.date().and_hms_opt(0, 0, 0).expect("midnight exists");
        match self {
            Step::Seconds(seconds) => {
                let elapsed = after.num_seconds_from_midnight() as i64;
                midnight + Duration::seconds((elapsed / seconds + 1) * seconds)
            }
            Step::Days(_) => midnight + Days::new(1),
            Step::Months(_) => {
                let first_of_month = after.date().with_day(1).expect("day 1 exists");
                first_of_month
                    .and_hms_opt(0, 0, 0)
                    .expect("midnight exists")
                    + Months::new(1)
            }
        }
    }

    /// 本地墙上时间推进一步。
    fn advance(self, at: NaiveDateTime) -> NaiveDateTime {
        match self {
            Step::Seconds(seconds) => at + Duration::seconds(seconds),
            Step::Days(days) => at + Days::new(days),
            Step::Months(months) => at + Months::new(months),
        }
    }
}

/// 图表横轴的刻度：首尾采样时刻各一个标签（精确到秒），中间按步长对齐到本地整点。
/// 步长取第一个在 `plot_width` 宽的绘图区里标签放得下（不重叠）的规整值；仍与首尾
/// 标签相碰的内部刻度让位。只有一个点时只标它自己。
pub fn axis_ticks<T: TimeZone>(tz: &T, first_ms: i64, last_ms: i64, plot_width: f32) -> Rc<[Tick]> {
    let Some(first) = local_time(tz, first_ms) else {
        return Rc::<[Tick]>::from(Vec::new());
    };
    let Some(last) = local_time(tz, last_ms) else {
        return Rc::<[Tick]>::from(Vec::new());
    };
    if first_ms >= last_ms {
        return vec![Tick {
            at_ms: first_ms,
            label: exact_label(first.naive_local(), false),
        }]
        .into();
    }
    let crosses_days = first.naive_local().date() != last.naive_local().date();
    let endpoints = [
        Tick {
            at_ms: first_ms,
            label: exact_label(first.naive_local(), crosses_days),
        },
        Tick {
            at_ms: last_ms,
            label: exact_label(last.naive_local(), crosses_days),
        },
    ];
    let left_px = label_px(&endpoints[0].label);
    let right_px = label_px(&endpoints[1].label);
    let span_ms = (last_ms - first_ms) as f64;
    let position =
        |at_ms: i64| (at_ms - first_ms) as f32 / (last_ms - first_ms) as f32 * plot_width;

    let mut ticks = vec![endpoints[0].clone()];
    // 下一个标签的左边缘至少到这里：先是首端标签之后，然后是上一个刻度之后。
    let mut free_from = left_px + LABEL_GAP_PX;
    let free_until = plot_width - right_px - LABEL_GAP_PX;
    let room = free_until - free_from;
    if let Some(step) = STEPS
        .into_iter()
        .find(|step| step_fits(*step, span_ms, crosses_days, room))
    {
        let precision = step.precision();
        let mut cursor = step.first_after(first.naive_local());
        let last_local = last.naive_local();
        // 月级步长最多几十个刻度；这个上限只防日历算法出错时死循环。
        for _ in 0..10_000 {
            if cursor >= last_local {
                break;
            }
            let current = cursor;
            cursor = step.advance(cursor);
            // 夏令时切换造成的本地时刻空档没有对应的时间戳，跳过。
            let Some(at) = tz.from_local_datetime(&current).earliest() else {
                continue;
            };
            let at_ms = at.timestamp_millis();
            if at_ms <= first_ms || at_ms >= last_ms {
                continue;
            }
            let label = format_label(at.naive_local(), precision, crosses_days);
            let centre = position(at_ms);
            let half = label_px(&label) / 2.0;
            // 右侧再放不下的话，后面的刻度更靠右，也放不下。
            if centre + half > free_until {
                break;
            }
            if centre - half < free_from {
                continue;
            }
            free_from = centre + half + LABEL_GAP_PX;
            ticks.push(Tick { at_ms, label });
        }
    }
    ticks.push(endpoints[1].clone());
    ticks.into()
}

/// 这个步长的刻度在 `room` 宽的剩余空间里大致放得下。
fn step_fits(step: Step, span_ms: f64, with_date: bool, room: f32) -> bool {
    let count = (span_ms / step.approx_ms()).ceil() as f32;
    count * (label_px(&step.precision().sample(with_date)) + LABEL_GAP_PX) <= room
}

fn local_time<T: TimeZone>(tz: &T, at_ms: i64) -> Option<DateTime<T>> {
    tz.timestamp_millis_opt(at_ms).single()
}

/// 首尾采样时刻：精确到秒；跨天时带上日期。
fn exact_label(at: NaiveDateTime, with_date: bool) -> String {
    format_label(at, Precision::Seconds, with_date)
}

fn format_label(at: NaiveDateTime, precision: Precision, with_date: bool) -> String {
    let date = format!("{:02}-{:02}", at.month(), at.day());
    let with_optional_date = |time: String| {
        if with_date {
            format!("{date} {time}")
        } else {
            time
        }
    };
    match precision {
        Precision::Seconds => with_optional_date(format!(
            "{:02}:{:02}:{:02}",
            at.hour(),
            at.minute(),
            at.second()
        )),
        Precision::Minutes => with_optional_date(format!("{:02}:{:02}", at.hour(), at.minute())),
        Precision::Date => date,
        Precision::Month => format!("{:04}-{:02}", at.year(), at.month()),
    }
}

/// 标签的估算宽度（像素）。
fn label_px(label: &str) -> f32 {
    label.chars().count() as f32 * LABEL_CHAR_PX
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    const MB: usize = 2;
    /// 东八区：与本地时区无关的确定性测试。
    const PLUS_8: FixedOffset = FixedOffset::east_opt(8 * 3600).unwrap();

    fn sample(recorded_at_unix_ms: i64, bytes_per_second: u64) -> SpeedSample {
        SpeedSample {
            recorded_at_unix_ms,
            bytes_per_second,
        }
    }

    fn data(envelope: &[EnvelopePair], samples: &[SpeedSample]) -> CurveData {
        CurveData {
            envelope: envelope.to_vec().into(),
            samples: samples.to_vec().into(),
            unit: MB,
        }
    }

    /// 本地时间 `yyyy-mm-dd hh:mm:ss`（东八区）对应的 Unix 毫秒。
    fn at(date: (i32, u32, u32), time: (u32, u32, u32)) -> i64 {
        PLUS_8
            .with_ymd_and_hms(date.0, date.1, date.2, time.0, time.1, time.2)
            .unwrap()
            .timestamp_millis()
    }

    fn labels(ticks: &Rc<[Tick]>) -> Vec<&str> {
        ticks.iter().map(|tick| tick.label.as_str()).collect()
    }

    #[test]
    fn empty_and_flat_series_keep_a_usable_domain() {
        assert_eq!(time_domain(&data(&[], &[])), [0.0, 1_000.0]);
        assert_eq!(speed_domain(&data(&[], &[])), 1.0);
        assert_eq!(speed_domain(&data(&[], &[sample(500, 0)])), 1.0);
        // A lone point sits in the middle of a one-second span...
        assert_eq!(
            time_domain(&data(&[], &[sample(1_700_000_000_000, 1)])),
            [1_699_999_999_500.0, 1_700_000_000_500.0]
        );
        // ...an envelope alone too, and a curve runs from its first to its last point.
        let pair = EnvelopePair {
            recorded_at_unix_ms: 3_000,
            upper: 1_048_576,
            lower: 0,
        };
        assert_eq!(time_domain(&data(&[pair], &[])), [2_500.0, 3_500.0]);
        assert_eq!(speed_domain(&data(&[pair], &[])), 2.0);
        let curve = data(&[pair], &[sample(9_000, 1)]);
        assert_eq!(time_domain(&curve), [3_000.0, 9_000.0]);
        assert_eq!(time_span(&curve), Some((3_000, 9_000)));
    }

    #[test]
    fn peak_always_sits_below_a_nice_ceiling() {
        let cases = [
            (250_000.0, 0.5),
            (1_000_000.0, 2.0),
            (2_400_000.0, 5.0),
            (7_500_000.0, 10.0),
            (83_000_000.0, 100.0),
        ];
        for (peak, ceiling) in cases {
            let domain = speed_domain(&data(&[], &[sample(500, peak as u64)]));
            assert_eq!(domain, ceiling, "peak {peak}");
            assert!(peak / 1_048_576.0 < domain, "peak {peak}");
        }
    }

    #[test]
    fn rows_follow_one_curve_in_the_chosen_unit() {
        let pair = EnvelopePair {
            recorded_at_unix_ms: 1_700_000_001_000,
            upper: 2_500_000,
            lower: 500_000,
        };
        let rows = chart_rows(&data(&[pair], &[sample(1_700_000_002_000, 1_048_576)]));
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.column("time"),
            Some(&[1_700_000_001_000.0, 1_700_000_002_000.0][..])
        );
        assert_eq!(
            rows.column("upper"),
            Some(&[2_500_000.0 / 1_048_576.0, 1.0][..])
        );
        assert_eq!(
            rows.column("lower"),
            Some(&[500_000.0 / 1_048_576.0, 1.0][..])
        );
        assert_eq!(CurveData::unit_label(&data(&[], &[])), "MB/s");
    }

    #[test]
    fn ticks_run_from_the_first_to_the_last_sample_in_local_time() {
        let jan_2 = (2027, 1, 2);
        let first = at(jan_2, (14, 0, 0));
        let last = at(jan_2, (14, 5, 0));
        // A wide chart shows every whole minute between the two ends.
        let ticks = axis_ticks(&PLUS_8, first, last, 600.0);
        assert_eq!(
            labels(&ticks),
            ["14:00:00", "14:01", "14:02", "14:03", "14:04", "14:05:00"]
        );
        assert_eq!(ticks[1].at_ms, at(jan_2, (14, 1, 0)));
        // A narrow one keeps the two ends and drops what does not fit.
        let ticks = axis_ticks(&PLUS_8, first, last, 200.0);
        assert_eq!(labels(&ticks), ["14:00:00", "14:05:00"]);
        // The ends keep their exact times when they are not on a boundary,
        // and a whole-minute tick too close to the end gives way.
        let first = at(jan_2, (14, 0, 7));
        let last = at(jan_2, (14, 5, 43));
        let ticks = axis_ticks(&PLUS_8, first, last, 600.0);
        assert_eq!(
            labels(&ticks),
            ["14:00:07", "14:01", "14:02", "14:03", "14:04", "14:05:43"]
        );
    }

    #[test]
    fn tick_density_adapts_to_the_width_without_overlap() {
        let jan_2 = (2027, 1, 2);
        let first = at(jan_2, (9, 0, 0));
        let last = at(jan_2, (19, 0, 0));
        // Ten hours: hourly ticks on a wide chart.
        let wide = axis_ticks(&PLUS_8, first, last, 1_000.0);
        assert_eq!(
            labels(&wide),
            [
                "09:00:00", "10:00", "11:00", "12:00", "13:00", "14:00", "15:00", "16:00", "17:00",
                "18:00", "19:00:00"
            ]
        );
        // Narrower: every three hours, still both ends.
        let narrow = axis_ticks(&PLUS_8, first, last, 320.0);
        assert_eq!(labels(&narrow), ["09:00:00", "12:00", "15:00", "19:00:00"]);
        // In between (400 px): two-hour ticks, the ones next to the ends give way.
        assert_eq!(
            labels(&axis_ticks(&PLUS_8, first, last, 400.0)),
            ["09:00:00", "12:00", "14:00", "16:00", "19:00:00"]
        );
        // Wider still (2000 px): every quarter hour from 09:30 to 18:30; the
        // quarter hours next to the two ends give way to them.
        let huge = axis_ticks(&PLUS_8, first, last, 2_000.0);
        assert_eq!(huge.len(), 39);
        assert_eq!(labels(&huge)[..3], ["09:00:00", "09:30", "09:45"]);
        assert_eq!(labels(&huge)[36..], ["18:15", "18:30", "19:00:00"]);
        // Whatever the width, ticks are in order and strictly increasing.
        for width in [80.0_f32, 150.0, 333.0, 480.0, 777.0, 1_024.0] {
            let ticks = axis_ticks(&PLUS_8, first, last, width);
            assert!(
                ticks.windows(2).all(|pair| pair[0].at_ms < pair[1].at_ms),
                "{width}"
            );
            assert_eq!(ticks.first().unwrap().at_ms, first, "{width}");
            assert_eq!(ticks.last().unwrap().at_ms, last, "{width}");
        }
    }

    #[test]
    fn labels_carry_the_date_once_the_curve_crosses_midnight() {
        let first = at((2027, 1, 2), (23, 50, 0));
        let last = at((2027, 1, 3), (0, 10, 0));
        let ticks = axis_ticks(&PLUS_8, first, last, 800.0);
        assert_eq!(
            labels(&ticks),
            [
                "01-02 23:50:00",
                "01-02 23:55",
                "01-03 00:00",
                "01-03 00:05",
                "01-03 00:10:00"
            ]
        );
        // Whole days are labelled by date alone.
        let first = at((2027, 1, 1), (0, 0, 0));
        let last = at((2027, 1, 11), (0, 0, 0));
        let ticks = axis_ticks(&PLUS_8, first, last, 800.0);
        assert_eq!(
            labels(&ticks),
            [
                "01-01 00:00:00",
                "01-03",
                "01-04",
                "01-05",
                "01-06",
                "01-07",
                "01-08",
                "01-09",
                "01-11 00:00:00"
            ]
        );
    }

    #[test]
    fn a_single_point_gets_one_exact_tick() {
        let only = at((2027, 1, 2), (14, 3, 25));
        let ticks = axis_ticks(&PLUS_8, only, only, 600.0);
        assert_eq!(labels(&ticks), ["14:03:25"]);
        assert_eq!(ticks[0].at_ms, only);
        // Without any point there is nothing to tick.
        assert_eq!(time_span(&data(&[], &[])), None);
    }
}
