use nsh_base::{SelectItem, SliderValue, button, input, select, slider, switch, theme};
use nsh_core::prelude::*;
use time::macros::format_description;

use crate::{
    core::{
        config::{DataUnit, RateUnit},
        records::SpeedRecord,
        state::RunStatus,
        stats::{format_bytes, format_duration, format_rate},
    },
    ui::{
        controller::{AppController, DialogState},
        theme::{action_button, caption, card, notice, section_title},
    },
};

const EDIT_ICON: ImageAsset = asset!("icons/edit.svg");
const CHEVRON_DOWN: ImageAsset = asset!("icons/chevron-down.svg");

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
        .child(traffic_editor(controller.clone()))
        .child(metrics_panel(controller.clone()))
        .child(bandwidth_editor(controller.clone()))
        .child(current_actions(controller.clone()))
        .child(error_panel(controller))
}

fn address_editor(controller: AppController) -> impl IntoElement {
    let disabled = {
        let controller = controller.clone();
        move || !controller.loaded.get() || controller.snapshot.get().status == RunStatus::Running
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
                    .child(
                        select()
                            .items({
                                let controller = controller.clone();
                                move || {
                                    controller
                                        .config
                                        .get()
                                        .all_addresses()
                                        .into_iter()
                                        .map(|address| SelectItem::new(address.id, address.name))
                                        .collect::<Vec<_>>()
                                }
                            })
                            .value({
                                let controller = controller.clone();
                                move || {
                                    Some(SharedString::from(
                                        controller.config.get().selected_address_id,
                                    ))
                                }
                            })
                            .on_change({
                                let controller = controller.clone();
                                move |next: &Option<SharedString>| {
                                    if let Some(id) = next {
                                        let id = id.to_string();
                                        controller.update_config(|config| {
                                            config.selected_address_id = id
                                        });
                                    }
                                }
                            })
                            .disabled(disabled.clone())
                            .accessibility_label("测速地址")
                            .flex_1()
                            .popup_style(|s| {
                                s.p_1()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(move || theme().border)
                                    .bg(move || theme().popover)
                                    .shadow_md()
                            })
                            .trigger(
                                view()
                                    .h_11()
                                    .w(relative(1.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .px_3()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(move || theme().input)
                                    .bg(move || theme().background)
                                    .child(text({
                                        let controller = controller.clone();
                                        move || controller.config.get().selected_address().name
                                    }))
                                    .child(
                                        image(CHEVRON_DOWN)
                                            .size(px(18.0))
                                            .tint_color(move || theme().muted_foreground),
                                    ),
                            ),
                    )
                    .child(
                        button()
                            .accessibility_label("编辑测速地址")
                            .disabled(disabled)
                            .on_press({
                                let controller = controller.clone();
                                move || controller.dialog.set(DialogState::AddressManager)
                            })
                            .size(px(44.0))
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
                "运行中不可切换；暂停后修改不会清空本轮累计结果。".to_owned()
            })),
    )
}

fn thread_editor(controller: AppController) -> impl IntoElement {
    let disabled = {
        let controller = controller.clone();
        move || !controller.loaded.get() || controller.snapshot.get().status == RunStatus::Running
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
                        text({
                            let controller = controller.clone();
                            move || format!("{} 线程", controller.config.get().threads)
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
                    .disabled(disabled)
                    .accessibility_label("并发线程数")
                    .on_change({
                        let controller = controller.clone();
                        move |next: &SliderValue| {
                            let value = next.end().round().clamp(1.0, 128.0) as u32;
                            controller.update_config(|config| config.threads = value);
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
                "1～128，默认 8；所有线程共享同一总带宽上限。".to_owned()
            })),
    )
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
                .child(
                    switch()
                        .checked({
                            let controller = controller.clone();
                            move || controller.config.get().keep_background
                        })
                        .disabled({
                            let controller = controller.clone();
                            move || !controller.loaded.get()
                        })
                        .accessibility_label("保持后台运行")
                        .accessibility_hint(
                            "关闭后，进入后台会暂停测速；开启时也受系统后台能力限制",
                        )
                        .on_change({
                            let controller = controller.clone();
                            move |next: &bool| {
                                controller.update_config(|config| config.keep_background = *next);
                            }
                        })
                        .track_style(|s| {
                            s.w_11()
                                .p_0p5()
                                .rounded_full()
                                .bg(move || theme().muted)
                                .checked(|s| s.bg(move || theme().primary))
                        })
                        .thumb_style(|s| {
                            s.size(px(20.0))
                                .rounded_full()
                                .bg(move || theme().card)
                                .shadow_sm()
                                .transition_transform()
                                .checked(|s| s.translate_x(px(20.0)))
                        }),
                ),
        ),
    )
}

fn traffic_editor(controller: AppController) -> impl IntoElement {
    let validation = signal(None::<String>);
    let disabled = {
        let controller = controller.clone();
        move || !controller.loaded.get() || controller.snapshot.get().status == RunStatus::Running
    };
    card(
        view()
            .gap_3()
            .child(limit_header(
                "总流量限制",
                "限制本轮累计有效响应正文流量，达到后停止。",
                {
                    let controller = controller.clone();
                    move || controller.config.get().total_traffic.enabled
                },
                {
                    let controller = controller.clone();
                    move |enabled| {
                        controller.update_config(|config| config.total_traffic.enabled = enabled);
                    }
                },
                disabled.clone(),
            ))
            .child(when(
                {
                    let controller = controller.clone();
                    move || controller.config.get().total_traffic.enabled
                },
                {
                    let controller = controller.clone();
                    move || {
                        view()
                            .flex_row()
                            .gap_2()
                            .child(
                                input()
                                    .value({
                                        let controller = controller.clone();
                                        move || controller.config.get().total_traffic.value
                                    })
                                    .on_change({
                                        let controller = controller.clone();
                                        move |value: &str| {
                                            validation.set(None);
                                            controller.update_config(|config| {
                                                config.total_traffic.value = value.to_owned()
                                            });
                                        }
                                    })
                                    .on_blur({
                                        let controller = controller.clone();
                                        move || {
                                            validation.set(
                                                controller
                                                    .config
                                                    .get()
                                                    .total_traffic
                                                    .as_bytes()
                                                    .err(),
                                            );
                                        }
                                    })
                                    .disabled({
                                        let controller = controller.clone();
                                        move || {
                                            disabled()
                                                || !controller.config.get().total_traffic.enabled
                                        }
                                    })
                                    .keyboard_type(KeyboardType::Decimal)
                                    .label("总流量数值")
                                    .flex_1()
                                    .h_11()
                                    .px_3()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(move || theme().input)
                                    .bg(move || theme().background),
                            )
                            .child(data_unit_select(controller.clone(), disabled.clone()))
                    }
                },
            ))
            .child(when(
                move || validation.get().is_some(),
                move || {
                    text(move || validation.get().unwrap_or_default())
                        .text_sm()
                        .text_color(move || theme().destructive)
                },
            ))
            .child(caption({
                let controller = controller.clone();
                move || {
                    let bytes = controller.snapshot.get().stats.bytes;
                    format!("本轮累计有效流量：{}", format_bytes(bytes))
                }
            })),
    )
}

fn bandwidth_editor(controller: AppController) -> impl IntoElement {
    let validation = signal(None::<String>);
    let disabled = {
        let controller = controller.clone();
        move || !controller.loaded.get() || controller.snapshot.get().status == RunStatus::Running
    };
    card(
        view()
            .gap_3()
            .child(limit_header(
                "带宽限制",
                "所有测速线程共享整体下载速率上限，不是每线程一份。",
                {
                    let controller = controller.clone();
                    move || controller.config.get().bandwidth.enabled
                },
                {
                    let controller = controller.clone();
                    move |enabled| {
                        controller.update_config(|config| config.bandwidth.enabled = enabled);
                    }
                },
                disabled.clone(),
            ))
            .child(when(
                {
                    let controller = controller.clone();
                    move || controller.config.get().bandwidth.enabled
                },
                {
                    let controller = controller.clone();
                    move || {
                        view()
                            .flex_row()
                            .gap_2()
                            .child(
                                input()
                                    .value({
                                        let controller = controller.clone();
                                        move || controller.config.get().bandwidth.value
                                    })
                                    .on_change({
                                        let controller = controller.clone();
                                        move |value: &str| {
                                            validation.set(None);
                                            controller.update_config(|config| {
                                                config.bandwidth.value = value.to_owned()
                                            });
                                        }
                                    })
                                    .on_blur({
                                        let controller = controller.clone();
                                        move || {
                                            validation.set(
                                                controller
                                                    .config
                                                    .get()
                                                    .bandwidth
                                                    .as_bits_per_second()
                                                    .err(),
                                            );
                                        }
                                    })
                                    .disabled({
                                        let controller = controller.clone();
                                        move || {
                                            disabled() || !controller.config.get().bandwidth.enabled
                                        }
                                    })
                                    .keyboard_type(KeyboardType::Decimal)
                                    .label("带宽数值")
                                    .flex_1()
                                    .h_11()
                                    .px_3()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(move || theme().input)
                                    .bg(move || theme().background),
                            )
                            .child(rate_unit_select(controller.clone(), disabled.clone()))
                    }
                },
            ))
            .child(when(
                move || validation.get().is_some(),
                move || {
                    text(move || validation.get().unwrap_or_default())
                        .text_sm()
                        .text_color(move || theme().destructive)
                },
            ))
            .child(caption(|| {
                "默认不限；与总流量限制同时生效，互不复位。".to_owned()
            })),
    )
}

fn limit_header(
    title: &'static str,
    description: &'static str,
    checked: impl Fn() -> bool + 'static,
    on_change: impl Fn(bool) + 'static,
    disabled: impl Fn() -> bool + 'static,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            view()
                .flex_1()
                .gap_1()
                .child(section_title(title))
                .child(caption(move || description.to_owned())),
        )
        .child(
            switch()
                .checked(checked)
                .disabled(disabled)
                .accessibility_label(title)
                .on_change(move |next: &bool| on_change(*next))
                .track_style(|s| {
                    s.w_11()
                        .p_0p5()
                        .rounded_full()
                        .bg(move || theme().muted)
                        .checked(|s| s.bg(move || theme().primary))
                })
                .thumb_style(|s| {
                    s.size(px(20.0))
                        .rounded_full()
                        .bg(move || theme().card)
                        .shadow_sm()
                        .transition_transform()
                        .checked(|s| s.translate_x(px(20.0)))
                }),
        )
}

fn data_unit_select(
    controller: AppController,
    disabled: impl Fn() -> bool + 'static,
) -> impl IntoElement {
    select()
        .items(
            DataUnit::ALL
                .map(|unit| SelectItem::new(unit.label(), unit.label()))
                .to_vec(),
        )
        .value({
            let controller = controller.clone();
            move || {
                Some(SharedString::from(
                    controller.config.get().total_traffic.unit.label(),
                ))
            }
        })
        .on_change({
            let controller = controller.clone();
            move |next: &Option<SharedString>| {
                if let Some(unit) = next {
                    let unit = match unit.as_str() {
                        "KB" => DataUnit::KB,
                        "MB" => DataUnit::MB,
                        _ => DataUnit::GB,
                    };
                    controller.update_config(|config| config.total_traffic.unit = unit);
                }
            }
        })
        .disabled(disabled)
        .accessibility_label("总流量单位")
        .trigger(
            view()
                .h_11()
                .px_3()
                .rounded_lg()
                .border_1()
                .border_color(move || theme().input)
                .child(text({
                    let controller = controller.clone();
                    move || controller.config.get().total_traffic.unit.label()
                })),
        )
}

fn rate_unit_select(
    controller: AppController,
    disabled: impl Fn() -> bool + 'static,
) -> impl IntoElement {
    select()
        .items(
            RateUnit::ALL
                .map(|unit| SelectItem::new(unit.label(), unit.label()))
                .to_vec(),
        )
        .value({
            let controller = controller.clone();
            move || {
                Some(SharedString::from(
                    controller.config.get().bandwidth.unit.label(),
                ))
            }
        })
        .on_change({
            let controller = controller.clone();
            move |next: &Option<SharedString>| {
                if let Some(unit) = next {
                    let unit = match unit.as_str() {
                        "Kbit/s" => RateUnit::Kbit,
                        "Mbit/s" => RateUnit::Mbit,
                        _ => RateUnit::Gbit,
                    };
                    controller.update_config(|config| config.bandwidth.unit = unit);
                }
            }
        })
        .disabled(disabled)
        .accessibility_label("带宽单位")
        .trigger(
            view()
                .h_11()
                .px_3()
                .rounded_lg()
                .border_1()
                .border_color(move || theme().input)
                .child(text({
                    let controller = controller.clone();
                    move || controller.config.get().bandwidth.unit.label()
                })),
        )
}

fn metrics_panel(controller: AppController) -> impl IntoElement {
    card(
        view()
            .items_center()
            .gap_2()
            .py_3()
            .child(
                text("平均速度")
                    .text_sm()
                    .text_color(move || theme().muted_foreground),
            )
            .child(
                text({
                    let controller = controller.clone();
                    move || format_rate(controller.snapshot.get().stats.average_bits_per_second)
                })
                .text_size(px(42.0))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums(),
            )
            .child(
                view()
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(move || theme().secondary)
                    .child(
                        text({
                            let controller = controller.clone();
                            move || controller.snapshot.get().status.label()
                        })
                        .text_sm()
                        .text_color(move || theme().secondary_foreground),
                    ),
            )
            .child(caption({
                let controller = controller.clone();
                move || {
                    let snapshot = controller.snapshot.get();
                    format!(
                        "{} · 有效时长 {} · 活跃任务 {}",
                        format_bytes(snapshot.stats.bytes),
                        format_duration(snapshot.stats.active_ms),
                        snapshot.running_workers
                    )
                }
            }))
            .child(caption(|| {
                "结果受测速节点、设备性能及系统网络策略影响，不代表运营商承诺带宽。".to_owned()
            })),
    )
}

fn current_actions(controller: AppController) -> impl IntoElement {
    view()
        .gap_3()
        .child(action_button(
            {
                let controller = controller.clone();
                move || controller.snapshot.get().status.action_label().to_owned()
            },
            true,
            true,
            {
                let controller = controller.clone();
                move || {
                    !controller.loaded.get()
                        || (controller.pending.get()
                            && controller.snapshot.get().status != RunStatus::Running)
                }
            },
            {
                let controller = controller.clone();
                move || controller.start_or_pause()
            },
        ))
        .child(
            view()
                .flex_row()
                .gap_3()
                .child(action_button(
                    || "保存".to_owned(),
                    false,
                    false,
                    {
                        let controller = controller.clone();
                        move || {
                            let stats = controller.snapshot.get().stats;
                            !controller.loaded.get()
                                || controller.pending.get()
                                || stats.bytes == 0
                                || stats.active_ms == 0
                        }
                    },
                    {
                        let controller = controller.clone();
                        move || controller.save_current()
                    },
                ))
                .child(action_button(
                    || "重置".to_owned(),
                    false,
                    false,
                    {
                        let controller = controller.clone();
                        move || !controller.loaded.get() || controller.pending.get()
                    },
                    {
                        let controller = controller.clone();
                        move || controller.confirm_reset()
                    },
                )),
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
                            .child(
                                select()
                                    .items({
                                        let controller = controller.clone();
                                        move || {
                                            controller
                                                .records
                                                .get()
                                                .iter()
                                                .map(|record| {
                                                    SelectItem::new(
                                                        record.id.clone(),
                                                        format_record_time(record),
                                                    )
                                                })
                                                .collect::<Vec<_>>()
                                        }
                                    })
                                    .value({
                                        let controller = controller.clone();
                                        move || {
                                            controller
                                                .history
                                                .get()
                                                .map(|record| SharedString::from(record.id))
                                        }
                                    })
                                    .on_change({
                                        let controller = controller.clone();
                                        move |next: &Option<SharedString>| {
                                            if let Some(id) = next {
                                                let record =
                                                    controller.records.get().into_iter().find(
                                                        |record| record.id.as_str() == id.as_str(),
                                                    );
                                                controller.history.set(record);
                                            }
                                        }
                                    })
                                    .accessibility_label("查看已保存测速记录")
                                    .flex_1()
                                    .popup_style(|s| {
                                        s.p_1().rounded_lg().bg(move || theme().popover).shadow_md()
                                    })
                                    .trigger(
                                        view()
                                            .h_11()
                                            .w(relative(1.0))
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .px_3()
                                            .rounded_lg()
                                            .border_1()
                                            .border_color(move || theme().input)
                                            .child(text({
                                                let controller = controller.clone();
                                                move || {
                                                    controller.history.get().as_ref().map_or_else(
                                                        || "选择记录查看".to_owned(),
                                                        format_record_time,
                                                    )
                                                }
                                            }))
                                            .child(
                                                image(CHEVRON_DOWN)
                                                    .size(px(18.0))
                                                    .tint_color(move || theme().muted_foreground),
                                            ),
                                    ),
                            )
                            .child(action_button(
                                || "删除".to_owned(),
                                false,
                                false,
                                {
                                    let controller = controller.clone();
                                    move || {
                                        controller.history.get().is_none()
                                            || controller.pending.get()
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
                            ))
                    }
                },
            )),
    )
}

fn history_panel(controller: AppController) -> impl IntoElement {
    let record = controller.history.get().unwrap_or_else(|| {
        SpeedRecord::new(0, Default::default(), Default::default(), RunStatus::Idle)
    });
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
                    text(format_rate(record.stats.average_bits_per_second))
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
            || "重置当前测速".to_owned(),
            false,
            false,
            {
                let controller = controller.clone();
                move || controller.pending.get()
            },
            move || controller.confirm_reset(),
        ))
}

fn format_record_time(record: &SpeedRecord) -> String {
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
