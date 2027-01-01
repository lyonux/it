//! 速度图表：纵轴 MB/s，横轴为本轮累计有效测速时间（秒）。
//!
//! 横轴用有效测速时间而不是墙钟，暂停时段因此不出现在曲线上，也无需补零。
//! 纵轴刻度文本交给 NSH 的默认格式：小数位跟随刻度步长，整根轴保持一致。

use std::sync::Arc;

use nsh_base::{
    plot::{AxisLabelStyle, AxisPlacement, Curve, Scale, TickFormat, grid, line, plot, plot_axis},
    theme,
};
use nsh_core::{
    element::{RowAccessor, Rows, Style, StyleRefinement},
    prelude::*,
};

use crate::core::speed::SpeedSample;

pub fn speed_chart(samples: impl Fn() -> Arc<[SpeedSample]> + Clone + 'static) -> impl IntoElement {
    let rows = {
        let samples = samples.clone();
        move || chart_rows(&samples())
    };
    let x_scale = {
        let samples = samples.clone();
        move || Scale::Linear {
            domain: Some([0.0, seconds_domain(&samples())]),
            reverse: false,
        }
    };
    let y_scale = {
        let samples = samples.clone();
        move || Scale::Linear {
            domain: Some([0.0, mb_domain(&samples())]),
            reverse: false,
        }
    };
    let single_point = {
        let samples = samples.clone();
        move || samples().len() == 1
    };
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
                .y(RowAccessor::key("mb_per_second"))
                .x_scale(x_scale)
                .y_scale(y_scale)
                .interactive(false)
                .child(grid().stroke_color(move || theme().border))
                .child(
                    line()
                        .curve(Curve::Linear)
                        .dot(single_point)
                        .dot_style(|s| s.size(px(6.0)).rounded_full().bg(move || theme().primary))
                        .stroke_color(move || theme().primary),
                )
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

fn chart_rows(samples: &[SpeedSample]) -> Rows {
    Rows::from_columns(
        samples.len(),
        [
            (
                "seconds".into(),
                samples
                    .iter()
                    .map(|sample| sample.active_ms as f64 / 1_000.0)
                    .collect(),
            ),
            (
                "mb_per_second".into(),
                samples
                    .iter()
                    .map(|sample| sample.bytes_per_second as f64 / 1_000_000.0)
                    .collect(),
            ),
        ],
    )
}

fn seconds_domain(samples: &[SpeedSample]) -> f64 {
    samples
        .last()
        .map_or(1.0, |sample| (sample.active_ms as f64 / 1_000.0).max(1.0))
}

/// 纵轴上限取“1 / 2 / 5 × 10ⁿ”中不低于峰值的档位，刻度才是整齐的数。
fn mb_domain(samples: &[SpeedSample]) -> f64 {
    let peak = samples
        .iter()
        .map(|sample| sample.bytes_per_second)
        .max()
        .unwrap_or(0) as f64
        / 1_000_000.0;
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

    fn sample(active_ms: u64, bytes_per_second: u64) -> SpeedSample {
        SpeedSample {
            recorded_at_unix_ms: active_ms as i64,
            active_ms,
            bytes_per_second,
        }
    }

    #[test]
    fn empty_and_flat_series_keep_a_usable_domain() {
        assert_eq!(seconds_domain(&[]), 1.0);
        assert_eq!(mb_domain(&[]), 1.0);
        assert_eq!(mb_domain(&[sample(500, 0)]), 1.0);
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
            let domain = mb_domain(&[sample(500, peak as u64)]);
            assert_eq!(domain, ceiling, "peak {peak}");
            assert!(peak / 1_000_000.0 < domain, "peak {peak}");
        }
    }

    #[test]
    fn rows_use_seconds_and_mb_per_second() {
        let rows = chart_rows(&[sample(500, 2_500_000), sample(1_000, 0)]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.column("seconds"), Some(&[0.5, 1.0][..]));
        assert_eq!(rows.column("mb_per_second"), Some(&[2.5, 0.0][..]));
    }

    #[test]
    fn seconds_tick_labels_stay_short() {
        assert_eq!(seconds_tick(0.0).as_str(), "0.0s");
        assert_eq!(seconds_tick(2.5).as_str(), "2.5s");
        assert_eq!(seconds_tick(45.0).as_str(), "45s");
        assert_eq!(seconds_tick(125.0).as_str(), "2:05");
    }
}
