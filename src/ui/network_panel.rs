use nsh_base::{SliderValue, button, slider, switch, theme};
use nsh_core::prelude::*;
use time::macros::format_description;

use crate::{
    core::{
        config::{AppConfig, DataUnit, NumericLimit, RateUnit},
        records::SpeedRecord,
        state::RunStatus,
        stats::{
            format_bits_per_second, format_bytes, format_duration, format_speed, speed_unit_for,
        },
    },
    ui::{
        controller::{AppController, DialogState, SelectionKind},
        selection::selection_trigger,
        speed_chart::{CurveData, speed_chart},
        theme::{action_button, caption, caption_one_line, card, live_title, section_title},
    },
};

const EDIT_ICON: ImageAsset = asset!("icons/edit.svg");
const PLAY_ICON: ImageAsset = asset!("icons/play.svg");
const PAUSE_ICON: ImageAsset = asset!("icons/pause.svg");

/// 圆形控制按钮的直径与图标边长。
const CONTROL_SIZE: f32 = 144.0;
const CONTROL_ICON: f32 = 60.0;

/// 三张指标卡主数值的字号。
const VALUE_SIZE: f32 = 22.0;
/// 卡片标题与上限后缀之间的距离。
const TITLE_GAP: f32 = 2.0;
/// 卡右上角编辑按钮的边长，以及它与卡边缘的距离。
const EDIT_SIZE: f32 = 24.0;
const CORNER: f32 = 4.0;

pub fn network_panel(controller: AppController) -> impl IntoElement {
    view()
        .w(relative(1.0))
        .max_w(px(760.0))
        .mx(auto())
        .p_4()
        .pb_safe_area_plus(px(32.0))
        .gap_4()
        .child(when(
            move || !controller.loaded.get(),
            || text("正在读取本地配置与测速记录…").text_sm(),
        ))
        .child(when(move || controller.history.get().is_none(), {
            let controller = controller.clone();
            move || current_panel(controller.clone())
        }))
        .child(dynamic({
            let controller = controller.clone();
            move || {
                controller
                    .history
                    .get()
                    .map(|_| history_panel(controller.clone()))
            }
        }))
        .child(records_section(controller))
}

fn current_panel(controller: AppController) -> impl IntoElement {
    view()
        .gap_4()
        .child(address_editor(controller.clone()))
        .child(thread_editor(controller.clone()))
        .child(background_editor(controller.clone()))
        .child(metrics_row(controller.clone()))
        .child(current_actions(controller.clone()))
        .child(error_panel(controller.clone()))
        .child(current_chart(controller))
}

fn address_editor(controller: AppController) -> impl IntoElement {
    let unloaded = {
        let controller = controller.clone();
        move || !controller.loaded.get()
    };
    card(
        view().gap_2().child(section_title("测速地址")).child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(view().flex_1().child(selection_trigger(
                    {
                        let controller = controller.clone();
                        move || controller.config.get().selected_address().name
                    },
                    "测速地址",
                    unloaded,
                    {
                        let controller = controller.clone();
                        move || {
                            controller
                                .dialog
                                .set(DialogState::Selection(SelectionKind::Address))
                        }
                    },
                )))
                .child(
                    button()
                        .accessibility_label("编辑测速地址")
                        .disabled(unloaded)
                        .on_press({
                            let controller = controller.clone();
                            move || controller.dialog.set(DialogState::AddressManager)
                        })
                        .size(px(44.0))
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded_lg()
                        .bg(move || theme().secondary)
                        .disabled_style(|s| s.opacity(0.42))
                        .child(
                            image(EDIT_ICON)
                                .size(px(19.0))
                                .tint_color(move || theme().secondary_foreground),
                        ),
                ),
        ),
    )
}

fn thread_editor(controller: AppController) -> impl IntoElement {
    let preview = controller.thread_preview;
    let shown_value = {
        let controller = controller.clone();
        // 拖动中跟随预览，确认框开着时停在目标值，其余时候是当前生效值：取消后
        // 弹窗一关，滑块自己回到原位。
        move || SliderValue::Single(shown_threads(&controller) as f64)
    };
    let shown_text = {
        let controller = controller.clone();
        move || match (preview.get(), controller.dialog.get()) {
            (Some(value), _) => format!("{value} 线程（拖动中）"),
            (None, DialogState::ConfirmThreads(target)) => format!("{target} 线程（待确认）"),
            (None, _) => format!("{} 线程", controller.config.get().threads),
        }
    };
    card(
        view()
            .gap_3()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_title("并发线程"))
                    .child(
                        text(shown_text)
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums(),
                    ),
            )
            .child(
                slider()
                    .value(shown_value)
                    .min(1.0)
                    .max(128.0)
                    .step(1.0)
                    .disabled({
                        let controller = controller.clone();
                        move || !controller.loaded.get()
                    })
                    .accessibility_label("并发线程数")
                    // 拖动中只更新预览；释放（或一次键盘步进结束）交给确认框，
                    // 目标值与当前值相同（含拖回原位）时不弹、不改。
                    .on_change(move |next: &SliderValue| {
                        preview.set(Some(slider_threads(next)));
                    })
                    .on_change_end({
                        let controller = controller.clone();
                        move |next: &SliderValue| {
                            let target = slider_threads(next);
                            controller.thread_preview.set(None);
                            if target != controller.config.get().threads {
                                controller.dialog.set(DialogState::ConfirmThreads(target));
                            }
                        }
                    })
                    .track_style(|s| s.h_8().flex_1().justify_center().px_2())
                    .indicator_style(|s| s.h(px(6.0)).rounded_full().bg(move || theme().muted))
                    .range_style(|s| s.ml(-px(8.0)).rounded_full().bg(move || theme().primary))
                    .thumb_style(|s| {
                        s.size(px(20.0))
                            .rounded_full()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().card)
                            .shadow_sm()
                            .group_focus_visible(|s| {
                                s.outline(px(2.0)).outline_color(move || theme().ring)
                            })
                    }),
            )
            .child(caption(|| {
                "1～128，默认 8；拖动时仅预览，松开后确认生效，测速中调整不重置本轮。".to_owned()
            })),
    )
}

/// 滑块此刻显示的线程数：拖动预览、确认中的目标值，否则是当前生效值。
fn shown_threads(controller: &AppController) -> u32 {
    if let Some(value) = controller.thread_preview.get() {
        return value;
    }
    match controller.dialog.get() {
        DialogState::ConfirmThreads(target) => target,
        _ => controller.config.get().threads,
    }
}

fn slider_threads(value: &SliderValue) -> u32 {
    value.end().round().clamp(1.0, 128.0) as u32
}

fn background_editor(controller: AppController) -> impl IntoElement {
    card(
        view().gap_2().child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    view()
                        .flex_1()
                        .gap_1()
                        .child(section_title("保持后台运行"))
                        .child(caption(|| "系统不支持时将暂停并保留数据。".to_owned())),
                )
                .child(toggle(
                    {
                        let controller = controller.clone();
                        move || controller.config.get().keep_background
                    },
                    {
                        let controller = controller.clone();
                        move || !controller.loaded.get()
                    },
                    "保持后台运行",
                    false,
                    {
                        let controller = controller.clone();
                        move |next| {
                            controller
                                .edit_config("保持后台运行", |config| {
                                    config.keep_background = next
                                })
                                .ok();
                        }
                    },
                )),
        ),
    )
}

fn toggle(
    checked: impl Fn() -> bool + 'static,
    disabled: impl Fn() -> bool + 'static,
    label: &'static str,
    compact: bool,
    on_change: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let (track_width, thumb_size, travel, padding) = if compact {
        (36.0, 16.0, 16.0, 2.0)
    } else {
        (44.0, 20.0, 20.0, 2.0)
    };
    switch()
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label)
        .on_change(move |next: &bool| on_change(*next))
        .track_style(move |s| {
            s.w(px(track_width))
                .h(px(thumb_size + padding * 2.0))
                .p(px(padding))
                .rounded_full()
                .bg(move || theme().muted)
                .checked(|s| s.bg(move || theme().primary))
        })
        .thumb_style(move |s| {
            s.size(px(thumb_size))
                .rounded_full()
                .bg(move || theme().card)
                .shadow_sm()
                .transition_transform()
                .checked(move |s| s.translate_x(px(travel)))
        })
}

/// “总流量”“速度”“带宽”同排等宽等高的三列。窄屏下三列保持不变，只让列内
/// 内容换行。
fn metrics_row(controller: AppController) -> impl IntoElement {
    view()
        .gap_3()
        .child(
            view()
                .flex_row()
                .gap_3()
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .label("总流量指标")
                        .child(limit_column(controller.clone(), LimitKind::Traffic)),
                )
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .label("速度指标")
                        .child(speed_column(controller.clone())),
                )
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .label("带宽指标")
                        .child(limit_column(controller.clone(), LimitKind::Bandwidth)),
                ),
        )
        .child(caption({
            let controller = controller.clone();
            move || {
                let snapshot = controller.snapshot.get();
                format!(
                    "有效时长 {} · 活跃任务 {}",
                    format_duration(snapshot.stats.active_ms),
                    snapshot.running_workers
                )
            }
        }))
        .child(caption(|| {
            "总流量限制本轮累计流量，达到后停止；带宽为所有线程共享的整体上限。测速中修改即时生效，不重置本轮结果。"
                .to_owned()
        }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LimitKind {
    Traffic,
    Bandwidth,
}

impl LimitKind {
    fn title(self) -> &'static str {
        match self {
            Self::Traffic => "总流量",
            Self::Bandwidth => "带宽",
        }
    }

    /// 编辑弹窗的标题，也是“已更新”提示里的对象。
    pub(crate) fn object(self) -> &'static str {
        match self {
            Self::Traffic => "总流量上限",
            Self::Bandwidth => "带宽上限",
        }
    }

    pub(crate) fn value_label(self) -> &'static str {
        match self {
            Self::Traffic => "总流量数值",
            Self::Bandwidth => "带宽数值",
        }
    }

    pub(crate) fn unit_label(self) -> &'static str {
        match self {
            Self::Traffic => "总流量单位",
            Self::Bandwidth => "带宽单位",
        }
    }

    /// 卡片标题后的小号上限文字在测试中的名字。
    fn suffix_label(self) -> &'static str {
        match self {
            Self::Traffic => "总流量上限值",
            Self::Bandwidth => "带宽上限值",
        }
    }

    fn edit_label(self) -> &'static str {
        match self {
            Self::Traffic => "编辑总流量上限",
            Self::Bandwidth => "编辑带宽上限",
        }
    }

    pub(crate) fn units(self) -> Vec<String> {
        match self {
            Self::Traffic => DataUnit::ALL
                .iter()
                .map(|unit| unit.label().to_owned())
                .collect(),
            Self::Bandwidth => RateUnit::ALL
                .iter()
                .map(|unit| unit.label().to_owned())
                .collect(),
        }
    }

    pub(crate) fn enabled(self, config: &AppConfig) -> bool {
        match self {
            Self::Traffic => config.total_traffic.enabled,
            Self::Bandwidth => config.bandwidth.enabled,
        }
    }

    pub(crate) fn value(self, config: &AppConfig) -> String {
        match self {
            Self::Traffic => config.total_traffic.value.clone(),
            Self::Bandwidth => config.bandwidth.value.clone(),
        }
    }

    pub(crate) fn unit(self, config: &AppConfig) -> String {
        match self {
            Self::Traffic => config.total_traffic.unit.label().to_owned(),
            Self::Bandwidth => config.bandwidth.unit.label().to_owned(),
        }
    }

    /// 卡片标题后的“/{数值}{单位}”；无上限时“/∞”。
    fn suffix(self, config: &AppConfig) -> String {
        let (enabled, value, unit) = match self {
            Self::Traffic => (
                config.total_traffic.enabled,
                &config.total_traffic.value,
                config.total_traffic.unit.label(),
            ),
            Self::Bandwidth => (
                config.bandwidth.enabled,
                &config.bandwidth.value,
                config.bandwidth.unit.label(),
            ),
        };
        if enabled {
            format!("/{value}{unit}")
        } else {
            "/∞".to_owned()
        }
    }

    /// 写入上限：`None` 表示无上限（单位和数值留作下次使用）；有数值时先按
    /// 单位校验，不合法就不写入。
    pub(crate) fn apply(
        self,
        config: &mut AppConfig,
        value: Option<&str>,
        unit: &str,
    ) -> Result<(), String> {
        match self {
            Self::Traffic => {
                let unit = DataUnit::from_label(unit).ok_or("未知的总流量单位")?;
                let next = NumericLimit {
                    enabled: value.is_some(),
                    value: value.map_or_else(|| config.total_traffic.value.clone(), str::to_owned),
                    unit,
                };
                next.as_bytes().map(|_| ())?;
                config.total_traffic = next;
            }
            Self::Bandwidth => {
                let unit = RateUnit::from_label(unit).ok_or("未知的带宽单位")?;
                let next = NumericLimit {
                    enabled: value.is_some(),
                    value: value.map_or_else(|| config.bandwidth.value.clone(), str::to_owned),
                    unit,
                };
                next.as_bits_per_second().map(|_| ())?;
                config.bandwidth = next;
            }
        }
        Ok(())
    }
}

fn limit_column(controller: AppController, kind: LimitKind) -> impl IntoElement {
    let value: AnyElement = match kind {
        LimitKind::Traffic => traffic_value(controller.clone()).into_element(),
        LimitKind::Bandwidth => throughput_value(controller.clone()).into_element(),
    };
    column_card(
        view()
            .gap_2()
            .child(limit_title(controller.clone(), kind))
            .child(value),
        Some(edit_limit_button(controller, kind).into_element()),
    )
}

/// 标题行：名称和紧随其后的小号“/{上限}”（无上限时 /∞）。两者同在一行、
/// 基线对齐，任何宽度都不换行；放不下的上限文字以省略号收尾。
fn limit_title(controller: AppController, kind: LimitKind) -> impl IntoElement {
    view()
        .flex_row()
        .items_baseline()
        .gap(px(TITLE_GAP))
        .child(section_title(kind.title()))
        .child(
            view()
                .label(kind.suffix_label())
                .min_w(px(0.0))
                .flex_shrink(1.0)
                .child(caption_one_line(move || {
                    kind.suffix(&controller.config.get())
                })),
        )
}

/// 编辑按钮：压在卡的右上角，不占标题行的宽度——360 px 宽的窗口里一张卡
/// 只有 101 px，标题加“/∞”刚好一行，按钮再大就会压到后缀上。
fn edit_limit_button(controller: AppController, kind: LimitKind) -> impl IntoElement {
    view().absolute().top(px(CORNER)).right(px(CORNER)).child(
        button()
            .accessibility_label(kind.edit_label())
            .disabled({
                let controller = controller.clone();
                move || !controller.loaded.get()
            })
            .on_press(move || controller.dialog.set(DialogState::EditLimit(kind)))
            .size(px(EDIT_SIZE))
            .items_center()
            .justify_center()
            .rounded_lg()
            .bg(move || theme().secondary)
            .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
            .disabled_style(|s| s.opacity(0.42))
            .child(
                image(EDIT_ICON)
                    .size(px(EDIT_SIZE / 2.0))
                    .tint_color(move || theme().secondary_foreground),
            ),
    )
}

/// 三张卡共用的主数值：同一种字体规格，居中，窄屏下单位换到下一行。
fn main_value(value: impl Fn() -> String + 'static) -> impl IntoElement {
    text(value)
        .w(relative(1.0))
        .text_center()
        .text_size(px(VALUE_SIZE))
        .font_weight(FontWeight::SEMIBOLD)
        .tabular_nums()
}

/// 总流量卡：本轮累计有效流量。
fn traffic_value(controller: AppController) -> impl IntoElement {
    view()
        .label("本轮累计有效流量")
        .w(relative(1.0))
        .child(main_value(move || {
            format_bytes(controller.snapshot.get().stats.bytes)
        }))
}

/// 带宽卡：实际吞吐。运行中是当前窗口的实时速率，暂停后保留最后一次实时值。
fn throughput_value(controller: AppController) -> impl IntoElement {
    view()
        .label("实际吞吐")
        .w(relative(1.0))
        .child(main_value(move || {
            let realtime = controller.snapshot.get().speed.realtime_bytes_per_second;
            format_bits_per_second(
                realtime.map(|bytes| ((u128::from(bytes) * 8).min(u128::from(u64::MAX))) as u64),
            )
        }))
}

fn speed_column(controller: AppController) -> impl IntoElement {
    column_card(
        view()
            .gap_2()
            .items_center()
            // 与另外两张卡的标题同一种排版，切换文字时不换规格。
            .child(live_title({
                let controller = controller.clone();
                move || {
                    if controller.snapshot.get().status == RunStatus::Running {
                        "实时速度".to_owned()
                    } else {
                        "平均速度".to_owned()
                    }
                }
            }))
            .child(main_value({
                let controller = controller.clone();
                move || {
                    let snapshot = controller.snapshot.get();
                    // 运行中显示当前窗口的实时速度；其余状态显示截至此刻的本轮平均。
                    // 单位由本轮峰值决定，只升不降。
                    let value = if snapshot.status == RunStatus::Running {
                        snapshot.speed.realtime_bytes_per_second
                    } else {
                        snapshot.stats.average_bytes_per_second()
                    };
                    format_speed(value, speed_unit_for(snapshot.speed.peak_bytes_per_second))
                }
            }))
            .child(
                view()
                    .max_w(relative(1.0))
                    .px_2()
                    .py_1()
                    .rounded_full()
                    .bg(move || theme().secondary)
                    .child(
                        text({
                            let controller = controller.clone();
                            move || controller.snapshot.get().status.label().to_owned()
                        })
                        .text_center()
                        .text_sm()
                        .text_color(move || theme().secondary_foreground),
                    ),
            ),
        None,
    )
}

/// 三张卡共用：等宽的列里撑满行高，最矮的一张也不比别的矮；`corner` 是压在
/// 卡右上角的控件，不占内容行的宽度。
fn column_card(content: impl IntoElement, corner: Option<AnyElement>) -> impl IntoElement {
    let card = view()
        .relative()
        .w(relative(1.0))
        .flex_1()
        .min_w(px(0.0))
        .p_2()
        .rounded(px(14.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .shadow_sm()
        .child(content);
    match corner {
        Some(corner) => card.child(corner).into_element(),
        None => card.into_element(),
    }
}

fn current_actions(controller: AppController) -> impl IntoElement {
    view()
        .gap_3()
        // 圆形控制按钮独占一行，水平居中。
        .child(
            view()
                .w(relative(1.0))
                .items_center()
                .child(control_button(controller.clone())),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(view().flex_1().child(save_button(controller.clone())))
                .child(view().flex_1().child(action_button(
                    || "重置".to_owned(),
                    false,
                    false,
                    {
                        let controller = controller.clone();
                        move || !controller.loaded.get() || controller.resetting.get()
                    },
                    {
                        let controller = controller.clone();
                        move || controller.confirm_reset()
                    },
                ))),
        )
}

/// 保存按钮：成功后短暂显示“已保存”。
fn save_button(controller: AppController) -> impl IntoElement {
    let saved = {
        let controller = controller.clone();
        move || controller.saved_flash.get()
    };
    button()
        .on_press({
            let controller = controller.clone();
            move || controller.save_current()
        })
        .disabled({
            let controller = controller.clone();
            move || {
                let stats = controller.snapshot.get().stats;
                !controller.loaded.get()
                    || controller.saving_record.get()
                    || stats.bytes == 0
                    || stats.active_ms == 0
            }
        })
        .w(relative(1.0))
        .min_h(px(44.0))
        .items_center()
        .justify_center()
        .px_5()
        .py_3()
        .rounded(px(12.0))
        .bg(move || {
            if saved() {
                theme().accent
            } else {
                theme().secondary
            }
        })
        .active(|s| s.opacity(0.82))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.42))
        .child(
            text(move || {
                if saved() {
                    "已保存".to_owned()
                } else {
                    "保存".to_owned()
                }
            })
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || {
                if saved() {
                    theme().accent_foreground
                } else {
                    theme().secondary_foreground
                }
            }),
        )
}

/// 圆形控制按钮：图标表达将要执行的操作，文字只留给读屏。
fn control_button(controller: AppController) -> impl IntoElement {
    let running = {
        let controller = controller.clone();
        move || controller.snapshot.get().status == RunStatus::Running
    };
    let not_running = {
        let controller = controller.clone();
        move || controller.snapshot.get().status != RunStatus::Running
    };
    button()
        .accessibility_label({
            let controller = controller.clone();
            move || {
                Some(SharedString::from(
                    controller.snapshot.get().status.action_label(),
                ))
            }
        })
        .disabled({
            let controller = controller.clone();
            move || !controller.loaded.get() || controller.resetting.get()
        })
        .on_press({
            let controller = controller.clone();
            move || controller.start_or_pause()
        })
        .size(px(CONTROL_SIZE))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(move || theme().primary)
        .active(|s| s.opacity(0.82))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.42))
        // Both icons are made at once so each loads when the app starts:
        // once a round hogs the browser's connections to the app's own
        // origin, a late image would wait behind them.
        .child(
            view()
                .size(px(CONTROL_ICON))
                .child(icon_layer(PAUSE_ICON, running))
                .child(icon_layer(PLAY_ICON, not_running)),
        )
}

/// A `CONTROL_ICON` layer holding one control icon, shown only while `shown`.
fn icon_layer(icon: ImageAsset, shown: impl Fn() -> bool + 'static) -> impl IntoElement {
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .style_with(move |s| if shown() { s } else { s.invisible() })
        .child(
            image(icon)
                .size(px(CONTROL_ICON))
                .tint_color(move || theme().primary_foreground),
        )
}

fn error_panel(controller: AppController) -> impl IntoElement {
    when(
        move || controller.snapshot.get().error.is_some(),
        move || {
            card(
                view()
                    .gap_1()
                    .child(text("本轮测速中断").font_weight(FontWeight::SEMIBOLD))
                    .child(
                        text(move || {
                            controller
                                .snapshot
                                .get()
                                .error
                                .unwrap_or_else(|| "未知网络错误".to_owned())
                        })
                        .text_sm()
                        .text_color(move || theme().destructive),
                    )
                    .child(caption(|| {
                        "已产生的有效统计保留；点击“开始”将在原累计结果上继续。".to_owned()
                    })),
            )
        },
    )
}

fn current_chart(controller: AppController) -> impl IntoElement {
    let data = {
        let controller = controller.clone();
        move || {
            let snapshot = controller.snapshot.get();
            CurveData {
                envelope: snapshot.speed.envelope,
                samples: snapshot.speed.samples,
                unit: speed_unit_for(snapshot.speed.peak_bytes_per_second),
            }
        }
    };
    let empty = move || data().envelope.is_empty() && data().samples.is_empty();
    let not_empty = move || !(data().envelope.is_empty() && data().samples.is_empty());
    let unit = move || data().unit_label().to_owned();
    let chart = move || speed_chart(data);
    card(
        view()
            .gap_3()
            .child(chart_title(unit))
            .child(when(empty, || {
                chart_empty("开始测速后，这里显示实时速度曲线。")
            }))
            .child(when(not_empty, chart)),
    )
}

/// 图表标题行：名称之后以小号文字标明纵轴单位。
fn chart_title(unit: impl Fn() -> String + 'static) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(section_title("速度图表"))
        .child(caption(unit))
}

fn chart_empty(message: &'static str) -> impl IntoElement {
    view()
        .w(relative(1.0))
        .h(px(160.0))
        .items_center()
        .justify_center()
        .px_4()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().background)
        .child(caption(move || message.to_owned()))
}

fn records_section(controller: AppController) -> impl IntoElement {
    card(
        view()
            .gap_3()
            .child(section_title("已保存记录"))
            .child(when(
                {
                    let controller = controller.clone();
                    move || controller.records.get().is_empty()
                },
                || caption(|| "暂无记录。产生有效测速结果后，可点击“保存”。".to_owned()),
            ))
            .child(when(
                {
                    let controller = controller.clone();
                    move || !controller.records.get().is_empty()
                },
                {
                    let controller = controller.clone();
                    move || {
                        selection_trigger(
                            {
                                let controller = controller.clone();
                                move || {
                                    controller.history.get().as_ref().map_or_else(
                                        || "选择记录查看".to_owned(),
                                        format_record_time,
                                    )
                                }
                            },
                            "查看已保存测速记录",
                            {
                                let controller = controller.clone();
                                move || !controller.loaded.get()
                            },
                            {
                                let controller = controller.clone();
                                move || {
                                    controller
                                        .dialog
                                        .set(DialogState::Selection(SelectionKind::Record))
                                }
                            },
                        )
                    }
                },
            ))
            // 两页都能点；没有记录时置灰。
            .child(action_button(
                || "删除所有记录".to_owned(),
                false,
                false,
                {
                    let controller = controller.clone();
                    move || {
                        !controller.loaded.get()
                            || controller.records.get().is_empty()
                            || controller.deleting_record.get()
                    }
                },
                {
                    let controller = controller.clone();
                    move || controller.confirm_delete_all_records()
                },
            )),
    )
}

fn history_panel(controller: AppController) -> impl IntoElement {
    let record = controller.history.get().unwrap_or_else(|| {
        SpeedRecord::new(
            0,
            Default::default(),
            Default::default(),
            RunStatus::Idle,
            Vec::new(),
            Vec::new(),
        )
    });
    let data = CurveData {
        envelope: record.envelope.clone().into(),
        samples: record.speed_samples.clone().into(),
        // 这一页的主数值是平均速度，单位按它来选。
        unit: speed_unit_for(record.stats.average_bytes_per_second().unwrap_or(0)),
    };
    // 能进列表的记录都有图表数据：旧格式的记录在加载时就被跳过了。
    let chart = {
        let data = data.clone();
        move || {
            let data = data.clone();
            speed_chart(move || data.clone())
        }
    };
    let stats_record = record.clone();
    let address_record = record.clone();
    let config_record = record.clone();
    view()
        .gap_4()
        .child(card(
            view()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(section_title("历史记录"))
                        .child(text(format_record_time(&record)).text_sm()),
                )
                .child(
                    text("平均速度")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(format_speed(
                        record.stats.average_bytes_per_second(),
                        data.unit,
                    ))
                    .text_size(px(36.0))
                    .font_weight(FontWeight::SEMIBOLD),
                )
                .child(caption(move || {
                    format!(
                        "累计 {} · 有效时长 {} · 保存时状态：{}",
                        format_bytes(stats_record.stats.bytes),
                        format_duration(stats_record.stats.active_ms),
                        stats_record.status.label()
                    )
                }))
                .child(caption(move || {
                    format!(
                        "地址：{}（{}）",
                        address_record.address.name, address_record.address.url
                    )
                }))
                .child(caption(move || {
                    format!(
                        "线程 {} · 后台运行 {} · 总流量 {} · 带宽 {}",
                        config_record.config.threads,
                        if config_record.config.keep_background {
                            "开启"
                        } else {
                            "关闭"
                        },
                        format_traffic_limit(&config_record),
                        format_bandwidth_limit(&config_record)
                    )
                }))
                .child(caption(|| {
                    "统计为本轮累计结果；地址与参数是保存时快照，不代表整个测速过程未发生变化。"
                        .to_owned()
                })),
        ))
        .child(card(
            view()
                .gap_3()
                .child(chart_title({
                    let data = data.clone();
                    move || data.unit_label().to_owned()
                }))
                .child(dynamic(chart)),
        ))
        .child(action_button(
            || "返回当前测速".to_owned(),
            true,
            false,
            || false,
            {
                let controller = controller.clone();
                move || controller.history.set(None)
            },
        ))
        .child(action_button(
            || "删除这条记录".to_owned(),
            false,
            false,
            {
                let controller = controller.clone();
                move || controller.deleting_record.get()
            },
            {
                let controller = controller.clone();
                move || {
                    let record = controller.history.get().unwrap_or_else(|| {
                        SpeedRecord::new(
                            0,
                            Default::default(),
                            Default::default(),
                            RunStatus::Idle,
                            Vec::new(),
                            Vec::new(),
                        )
                    });
                    controller.confirm_delete_record(record)
                }
            },
        ))
}

pub(crate) fn format_record_time(record: &SpeedRecord) -> String {
    time::OffsetDateTime::from_unix_timestamp(record.saved_at_unix_ms.div_euclid(1000))
        .ok()
        .and_then(|time| {
            time.format(format_description!(
                "[year]-[month]-[day] [hour]:[minute]:[second] UTC"
            ))
            .ok()
        })
        .unwrap_or_else(|| record.saved_at_unix_ms.to_string())
}

fn format_traffic_limit(record: &SpeedRecord) -> String {
    if record.config.total_traffic.enabled {
        format!(
            "{}{}",
            record.config.total_traffic.value,
            record.config.total_traffic.unit.label()
        )
    } else {
        "不限".to_owned()
    }
}

fn format_bandwidth_limit(record: &SpeedRecord) -> String {
    if record.config.bandwidth.enabled {
        format!(
            "{}{}",
            record.config.bandwidth.value,
            record.config.bandwidth.unit.label()
        )
    } else {
        "不限".to_owned()
    }
}
