//! 速度图表：纵轴为速度，单位随本轮自适应（由标题行标明）；横轴为本轮累计
//! 有效测速时间（秒）。
//!
//! 横轴用有效测速时间而不是墙钟，暂停时段因此不出现在曲线上，也无需补零。
//! 压缩过的部分以上下包络带显示，最新的原始点保持原始粒度：同一条曲线的
//! 两种分辨率，包络盖住了桶内的峰值与谷值。
//! 纵轴刻度文本交给 NSH 的默认格式：小数位跟随刻度步长，整根轴保持一致。

use std::sync::Arc;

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
    let x_scale = {
        let data = data.clone();
        move || Scale::Linear {
            domain: Some([0.0, seconds_domain(&data())]),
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
    view()
        // 坐标轴标签画在图表盒外的留白里。
        .w(relative(1.0))
        .h(px(240.0))
        .pl(px(52.0))
        .pr(px(10.0))
        .pt(px(8.0))
        .pb(px(24.0))
        .child(
            plot()
                .accessibility_label("速度图表")
                .w(relative(1.0))
                .h(relative(1.0))
                .text_color(move || theme().muted_foreground)
                .stroke_width(px(2.0))
                .data(rows)
                .x(RowAccessor::key("seconds"))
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
                    plot_axis()
                        .placement(AxisPlacement::Bottom)
                        .ticks(5u32)
                        .format(TickFormat::from_fn(|value, _| seconds_tick(value)))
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
    let mut seconds = Vec::with_capacity(len);
    let mut upper = Vec::with_capacity(len);
    let mut lower = Vec::with_capacity(len);
    for pair in data.envelope.iter() {
        seconds.push(pair.active_ms as f64 / 1_000.0);
        upper.push(pair.upper as f64 / scale);
        lower.push(pair.lower as f64 / scale);
    }
    for sample in data.samples.iter() {
        seconds.push(sample.active_ms as f64 / 1_000.0);
        let value = sample.bytes_per_second as f64 / scale;
        upper.push(value);
        lower.push(value);
    }
    Rows::from_columns(
        len,
        [
            ("seconds".into(), seconds),
            ("upper".into(), upper),
            ("lower".into(), lower),
        ],
    )
}

fn seconds_domain(data: &CurveData) -> f64 {
    let last_ms = data.samples.last().map_or_else(
        || data.envelope.last().map(|pair| pair.active_ms),
        |sample| Some(sample.active_ms),
    );
    last_ms.map_or(1.0, |active_ms| (active_ms as f64 / 1_000.0).max(1.0))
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

fn seconds_tick(value: f64) -> SharedString {
    let label = if value < 10.0 {
        format!("{value:.1}s")
    } else if value < 60.0 {
        format!("{value:.0}s")
    } else {
        let total = value.round() as u64;
        format!("{}:{:02}", total / 60, total % 60)
    };
    label.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: usize = 2;

    fn sample(active_ms: u64, bytes_per_second: u64) -> SpeedSample {
        SpeedSample {
            recorded_at_unix_ms: active_ms as i64,
            active_ms,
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

    #[test]
    fn empty_and_flat_series_keep_a_usable_domain() {
        assert_eq!(seconds_domain(&data(&[], &[])), 1.0);
        assert_eq!(speed_domain(&data(&[], &[])), 1.0);
        assert_eq!(speed_domain(&data(&[], &[sample(500, 0)])), 1.0);
        // An envelope alone spans the chart too.
        let pair = EnvelopePair {
            active_ms: 3_000,
            upper: 1_048_576,
            lower: 0,
        };
        assert_eq!(seconds_domain(&data(&[pair], &[])), 3.0);
        assert_eq!(speed_domain(&data(&[pair], &[])), 2.0);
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
            active_ms: 1_000,
            upper: 2_500_000,
            lower: 500_000,
        };
        let rows = chart_rows(&data(&[pair], &[sample(2_000, 1_048_576)]));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.column("seconds"), Some(&[1.0, 2.0][..]));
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
    fn seconds_tick_labels_stay_short() {
        assert_eq!(seconds_tick(0.0).as_str(), "0.0s");
        assert_eq!(seconds_tick(2.5).as_str(), "2.5s");
        assert_eq!(seconds_tick(45.0).as_str(), "45s");
        assert_eq!(seconds_tick(125.0).as_str(), "2:05");
    }
}
