use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

use nsh_base::{SliderValue, button, input, slider, switch, theme};
use nsh_core::prelude::*;
use time::macros::format_description;

use crate::{
    core::{
        config::AppConfig,
        records::SpeedRecord,
        speed::SpeedSample,
        state::RunStatus,
        stats::{format_bytes, format_duration, format_mb_per_second},
    },
    ui::{
        controller::{AppController, DialogState, SelectionKind},
        selection::{selection_trigger, unit_trigger},
        speed_chart::speed_chart,
        theme::{action_button, caption, card, notice, section_title},
    },
};

const EDIT_ICON: ImageAsset = asset!("icons/edit.svg");
const PLAY_ICON: ImageAsset = asset!("icons/play.svg");
const PAUSE_ICON: ImageAsset = asset!("icons/pause.svg");

/// 数字输入的合法值延迟提交：连续键入只保留最后一次，Engine 与磁盘都不接收中间值。
const INPUT_COMMIT_DELAY: Duration = Duration::from_millis(300);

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
        .child(notice({
            let controller = controller.clone();
            move || controller.notice.get()
        }))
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
        view()
            .gap_2()
            .child(section_title("测速地址"))
            .child(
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
            )
            .child(caption(|| {
                "测速中也可切换，后续请求使用新地址；累计结果不清零。".to_owned()
            })),
    )
}

fn thread_editor(controller: AppController) -> impl IntoElement {
    let preview = controller.thread_preview;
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
                        text(move || {
                            // 拖动中只显示预览，并说明它尚未生效。
                            match preview.get() {
                                Some(value) => format!("{value} 线程（拖动中）"),
                                None => format!("{} 线程", controller.config.get().threads),
                            }
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums(),
                    ),
            )
            .child(
                slider()
                    .value({
                        let controller = controller.clone();
                        move || SliderValue::Single(controller.config.get().threads as f64)
                    })
                    .min(1.0)
                    .max(128.0)
                    .step(1.0)
                    .disabled({
                        let controller = controller.clone();
                        move || !controller.loaded.get()
                    })
                    .accessibility_label("并发线程数")
                    // 拖动中只更新预览；释放（或一次键盘步进结束）才提交。
                    .on_change(move |next: &SliderValue| {
                        preview.set(Some(slider_threads(next)));
                    })
                    .on_change_end({
                        let controller = controller.clone();
                        move |next: &SliderValue| {
                            controller.thread_preview.set(None);
                            if let Err(error) = controller
                                .update_config(|config| config.threads = slider_threads(next))
                            {
                                controller.notice.set(Some(error));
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
                "1～128，默认 8；拖动时仅预览，松开后生效，测速中调整不重置本轮。".to_owned()
            })),
    )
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
                        .child(caption(|| {
                            "系统不支持时将暂停并保留数据，不虚构后台结果。".to_owned()
                        })),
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
                            if let Err(error) =
                                controller.update_config(|config| config.keep_background = next)
                            {
                                controller.notice.set(Some(error));
                            }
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

/// “总流量”“速度”“带宽”同排等宽的三列。窄屏下三列保持不变，只让列内内容换行。
fn metrics_row(controller: AppController) -> impl IntoElement {
    view()
        .gap_3()
        .child(
            view()
                .flex_row()
                .items_start()
                .gap_3()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .label("总流量指标")
                        .child(limit_column(controller.clone(), LimitKind::Traffic)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .label("速度指标")
                        .child(speed_column(controller.clone())),
                )
                .child(
                    view()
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
                format!(
                    "本轮累计有效流量：{}",
                    format_bytes(controller.snapshot.get().stats.bytes)
                )
            }
        }))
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
enum LimitKind {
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

    fn value_label(self) -> &'static str {
        match self {
            Self::Traffic => "总流量数值",
            Self::Bandwidth => "带宽数值",
        }
    }

    fn enabled(self, config: &AppConfig) -> bool {
        match self {
            Self::Traffic => config.total_traffic.enabled,
            Self::Bandwidth => config.bandwidth.enabled,
        }
    }

    fn value(self, config: &AppConfig) -> String {
        match self {
            Self::Traffic => config.total_traffic.value.clone(),
            Self::Bandwidth => config.bandwidth.value.clone(),
        }
    }

    fn unit_label(self, config: &AppConfig) -> &'static str {
        match self {
            Self::Traffic => config.total_traffic.unit.label(),
            Self::Bandwidth => config.bandwidth.unit.label(),
        }
    }

    fn selection(self) -> SelectionKind {
        match self {
            Self::Traffic => SelectionKind::TrafficUnit,
            Self::Bandwidth => SelectionKind::BandwidthUnit,
        }
    }

    fn set_enabled(self, config: &mut AppConfig, enabled: bool) {
        match self {
            Self::Traffic => config.total_traffic.enabled = enabled,
            Self::Bandwidth => config.bandwidth.enabled = enabled,
        }
    }

    /// 写入草稿并按当前单位校验；非法的中间输入返回错误，不进入正式配置。
    fn set_value(self, config: &mut AppConfig, value: &str) -> Result<(), String> {
        match self {
            Self::Traffic => {
                config.total_traffic.value = value.to_owned();
                config.total_traffic.as_bytes().map(|_| ())
            }
            Self::Bandwidth => {
                config.bandwidth.value = value.to_owned();
                config.bandwidth.as_bits_per_second().map(|_| ())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    /// 草稿基于的正式值；正式值被别处改动（例如重置）后，草稿作废。
    origin: String,
    value: String,
}

#[derive(Clone)]
struct NumberEditor {
    kind: LimitKind,
    draft: Signal<Option<Draft>>,
    validation: Signal<Option<String>>,
    timer: Rc<Cell<Option<Spawned<()>>>>,
}

impl NumberEditor {
    fn new(kind: LimitKind) -> Self {
        Self {
            kind,
            draft: signal(None),
            validation: signal(None),
            timer: Rc::new(Cell::new(None)),
        }
    }

    fn shown(&self, controller: &AppController) -> String {
        let current = self.kind.value(&controller.config.get());
        match self.draft.get() {
            Some(draft) if draft.origin == current => draft.value,
            _ => current,
        }
    }

    fn change(&self, controller: &AppController, value: &str) {
        let origin = self.kind.value(&controller.config.get());
        self.validation.set(None);
        self.draft.set(Some(Draft {
            origin,
            value: value.to_owned(),
        }));
        let editor = self.clone();
        let controller = controller.clone();
        if let Some(previous) = self.timer.take() {
            previous.cancel();
        }
        self.timer
            .set(Some(set_timeout(INPUT_COMMIT_DELAY, move || {
                editor.commit(&controller, false)
            })));
    }

    fn blur(&self, controller: &AppController) {
        if let Some(previous) = self.timer.take() {
            previous.cancel();
        }
        self.commit(controller, true);
    }

    fn commit(&self, controller: &AppController, report_invalid: bool) {
        let Some(draft) = self.draft.get() else {
            return;
        };
        let mut config = controller.config.get();
        if let Err(error) = self.kind.set_value(&mut config, &draft.value) {
            if report_invalid {
                self.validation.set(Some(error));
            }
            return;
        }
        match controller.update_config(|target| *target = config) {
            Ok(()) => {
                self.draft.set(None);
                self.validation.set(None);
            }
            Err(error) => {
                if report_invalid {
                    self.validation.set(Some(error.clone()));
                }
                controller.notice.set(Some(error));
            }
        }
    }
}

fn limit_column(controller: AppController, kind: LimitKind) -> impl IntoElement {
    let editor = NumberEditor::new(kind);
    column_card(
        view()
            .gap_2()
            .child(section_title(kind.title()))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(view().flex_1().child(caption(|| "限制".to_owned())))
                    .child(toggle(
                        {
                            let controller = controller.clone();
                            move || kind.enabled(&controller.config.get())
                        },
                        {
                            let controller = controller.clone();
                            move || !controller.loaded.get()
                        },
                        match kind {
                            LimitKind::Traffic => "总流量限制开关",
                            LimitKind::Bandwidth => "带宽限制开关",
                        },
                        true,
                        {
                            let controller = controller.clone();
                            move |next| {
                                if let Err(error) = controller
                                    .update_config(|config| kind.set_enabled(config, next))
                                {
                                    controller.notice.set(Some(error));
                                }
                            }
                        },
                    )),
            )
            .child(when(
                {
                    let controller = controller.clone();
                    move || kind.enabled(&controller.config.get())
                },
                {
                    let controller = controller.clone();
                    let editor = editor.clone();
                    move || {
                        view().gap_2().child(
                            input()
                                .value({
                                    let editor = editor.clone();
                                    let controller = controller.clone();
                                    move || editor.shown(&controller)
                                })
                                .on_change({
                                    let editor = editor.clone();
                                    let controller = controller.clone();
                                    move |value: &str| editor.change(&controller, value)
                                })
                                .on_blur({
                                    let editor = editor.clone();
                                    let controller = controller.clone();
                                    move || editor.blur(&controller)
                                })
                                .disabled({
                                    let controller = controller.clone();
                                    move || !controller.loaded.get()
                                })
                                .keyboard_type(KeyboardType::Decimal)
                                .label(kind.value_label())
                                .w(relative(1.0))
                                .h(px(40.0))
                                .px_2()
                                .text_sm()
                                .rounded_lg()
                                .border_1()
                                .border_color(move || theme().input)
                                .bg(move || theme().background),
                        )
                    }
                },
            ))
            .child(when(
                {
                    let controller = controller.clone();
                    move || kind.enabled(&controller.config.get())
                },
                {
                    let controller = controller.clone();
                    move || {
                        unit_trigger(
                            {
                                let controller = controller.clone();
                                move || kind.unit_label(&controller.config.get()).to_owned()
                            },
                            match kind {
                                LimitKind::Traffic => "总流量单位",
                                LimitKind::Bandwidth => "带宽单位",
                            },
                            {
                                let controller = controller.clone();
                                move || !controller.loaded.get()
                            },
                            {
                                let controller = controller.clone();
                                move || {
                                    controller
                                        .dialog
                                        .set(DialogState::Selection(kind.selection()))
                                }
                            },
                        )
                    }
                },
            ))
            .child(when(
                move || editor.validation.get().is_some(),
                move || {
                    text(move || editor.validation.get().unwrap_or_default())
                        .text_sm()
                        .text_color(move || theme().destructive)
                },
            )),
    )
}

fn speed_column(controller: AppController) -> impl IntoElement {
    column_card(
        view()
            .gap_2()
            .items_center()
            .child(
                text({
                    let controller = controller.clone();
                    move || {
                        if controller.snapshot.get().status == RunStatus::Running {
                            "实时速度".to_owned()
                        } else {
                            "平均速度".to_owned()
                        }
                    }
                })
                .text_sm()
                .text_color(move || theme().muted_foreground),
            )
            .child(
                text({
                    let controller = controller.clone();
                    move || {
                        let snapshot = controller.snapshot.get();
                        let running = snapshot.status == RunStatus::Running;
                        // 运行中显示当前窗口的实时速度；其余状态显示截至此刻的本轮平均。
                        let value = if running {
                            snapshot.speed.realtime_bytes_per_second
                        } else {
                            snapshot.stats.average_bytes_per_second()
                        };
                        format_mb_per_second(value)
                    }
                })
                .w(relative(1.0))
                .text_center()
                .text_size(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums(),
            )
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
    )
}

fn column_card(content: impl IntoElement) -> impl IntoElement {
    view()
        .w(relative(1.0))
        .min_w(px(0.0))
        .p_3()
        .rounded(px(14.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .shadow_sm()
        .child(content)
}

fn current_actions(controller: AppController) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_3()
        .child(control_button(controller.clone()))
        .child(view().flex_1().child(action_button(
            || "保存".to_owned(),
            false,
            false,
            {
                let controller = controller.clone();
                move || {
                    let stats = controller.snapshot.get().stats;
                    !controller.loaded.get()
                        || controller.saving_record.get()
                        || stats.bytes == 0
                        || stats.active_ms == 0
                }
            },
            {
                let controller = controller.clone();
                move || controller.save_current()
            },
        )))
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
        )))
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
        .size(px(72.0))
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
                .size(px(30.0))
                .child(icon_layer(PAUSE_ICON, running))
                .child(icon_layer(PLAY_ICON, not_running)),
        )
}

/// A 30-point layer holding one control icon, shown only while `shown`.
fn icon_layer(icon: ImageAsset, shown: impl Fn() -> bool + 'static) -> impl IntoElement {
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .style_with(move |s| if shown() { s } else { s.invisible() })
        .child(
            image(icon)
                .size(px(30.0))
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
    let samples = {
        let controller = controller.clone();
        move || controller.snapshot.get().speed.samples
    };
    card(
        view()
            .gap_3()
            .child(section_title("速度图表"))
            .child(caption(|| {
                "纵轴 MB/s，横轴为本轮有效测速时间；每 0.5 秒采样，最多保留最近 1200 个采样点。"
                    .to_owned()
            }))
            .child(when(
                move || samples().is_empty(),
                || chart_empty("开始测速后，这里显示实时速度曲线。"),
            ))
            .child(when(
                move || !samples().is_empty(),
                move || speed_chart(samples),
            )),
    )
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
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(view().flex_1().child(selection_trigger(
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
                            )))
                    }
                },
            ))
            .child(when(
                {
                    let controller = controller.clone();
                    move || !controller.records.get().is_empty()
                },
                {
                    let controller = controller.clone();
                    move || {
                        action_button(
                            || "删除所选记录".to_owned(),
                            false,
                            false,
                            {
                                let controller = controller.clone();
                                move || {
                                    controller.history.get().is_none()
                                        || controller.deleting_record.get()
                                }
                            },
                            {
                                let controller = controller.clone();
                                move || {
                                    if let Some(record) = controller.history.get() {
                                        controller.confirm_delete_record(record);
                                    }
                                }
                            },
                        )
                    }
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
        )
    });
    let samples: Arc<[SpeedSample]> = record.speed_samples.clone().into();
    let legacy = record.speed_samples.is_empty();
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
                    text(format_mb_per_second(
                        record.stats.average_bytes_per_second(),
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
                .child(section_title("速度图表"))
                .child(when(
                    move || legacy,
                    || chart_empty("旧版记录未保存图表采样数据，无法重绘曲线。"),
                ))
                .child(when(
                    move || !legacy,
                    move || {
                        let samples = samples.clone();
                        speed_chart(move || samples.clone())
                    },
                )),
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
