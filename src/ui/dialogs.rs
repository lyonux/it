use nsh_base::{button, dialog, input, link, theme};
use nsh_core::prelude::*;

use crate::{
    core::config::validate_address,
    ui::{
        controller::{AppController, DialogState},
        network_panel::LimitKind,
        selection::selection_dialog,
        theme::{action_button, caption, section_title},
    },
};

pub fn dialogs(controller: AppController) -> impl IntoElement {
    view()
        .child(when(
            {
                let controller = controller.clone();
                move || controller.dialog.get() == DialogState::About
            },
            {
                let controller = controller.clone();
                move || about_dialog(controller.clone())
            },
        ))
        .child(when(
            {
                let controller = controller.clone();
                move || controller.dialog.get() == DialogState::AddressManager
            },
            {
                let controller = controller.clone();
                move || address_manager(controller.clone())
            },
        ))
        .child(when(
            {
                let controller = controller.clone();
                move || controller.dialog.get() == DialogState::AddAddress
            },
            {
                let controller = controller.clone();
                move || add_address_dialog(controller.clone())
            },
        ))
        .child(when(
            {
                let controller = controller.clone();
                move || matches!(controller.dialog.get(), DialogState::EditLimit(_))
            },
            {
                let controller = controller.clone();
                move || edit_limit_dialog(controller.clone())
            },
        ))
        .child(when(
            {
                let controller = controller.clone();
                move || matches!(controller.dialog.get(), DialogState::Selection(_))
            },
            {
                let controller = controller.clone();
                move || selection_dialog(controller.clone())
            },
        ))
        .child(when(
            {
                let controller = controller.clone();
                move || matches!(controller.dialog.get(), DialogState::ConfirmThreads(_))
            },
            {
                let controller = controller.clone();
                move || {
                    let DialogState::ConfirmThreads(target) = controller.dialog.get() else {
                        return view().into_element();
                    };
                    confirm_threads_dialog(controller.clone(), target).into_element()
                }
            },
        ))
}

/// 并发线程滑块松开后的确认框：展示目标值，「确定」才生效。遮罩、Escape、系统
/// 返回键与「取消」都只关闭弹窗，线程数保持原值，滑块随之回去。
fn confirm_threads_dialog(controller: AppController, target: u32) -> impl IntoElement {
    modal(
        controller.clone(),
        "调整线程数".to_owned(),
        view()
            .gap_3()
            .child(text(format!("线程数将调整为 {target}，确定生效？")))
            .child(caption(|| {
                "测速中调整不重置本轮；取消则保持当前线程数。".to_owned()
            }))
            .child(
                view()
                    .flex_row()
                    .gap_3()
                    .child(action_button(
                        || "取消".to_owned(),
                        false,
                        false,
                        || false,
                        {
                            let controller = controller.clone();
                            move || controller.dialog.set(DialogState::None)
                        },
                    ))
                    .child(action_button(
                        || "确定".to_owned(),
                        true,
                        false,
                        || false,
                        move || controller.confirm_threads(target),
                    )),
            ),
    )
}

/// “关于”信息页：标题固定为“关于”，内容原样展示，不虚构作者信息。
fn about_dialog(controller: AppController) -> impl IntoElement {
    modal(
        controller.clone(),
        "关于".to_owned(),
        view()
            .gap_4()
            .child(
                view()
                    .gap_2()
                    .child(text("作者：lyon"))
                    .child(text("QQ：318082789"))
                    .child(text("QQ群：318082789"))
                    .child(
                        link()
                            .href("https://github.com/lyonux/it")
                            .text_color(move || theme().foreground)
                            .underline()
                            .focus_visible(|s| {
                                s.outline(px(2.0)).outline_color(move || theme().ring)
                            })
                            .child(text("开源地址：https://github.com/lyonux/it")),
                    ),
            )
            .child(caption(|| "IT（Infra Tool）· 基础设施工具".to_owned()))
            .child(action_button(
                || "关闭".to_owned(),
                true,
                false,
                || false,
                move || controller.dialog.set(DialogState::None),
            )),
    )
}

fn address_manager(controller: AppController) -> impl IntoElement {
    modal(
        controller.clone(),
        "测速地址管理".to_owned(),
        view()
            .gap_4()
            .child(caption(|| {
                "Cloudflare Speed 与 Cachefly 为内置地址，不可删除。".to_owned()
            }))
            .child(dynamic({
                let controller = controller.clone();
                move || {
                    let addresses = controller.config.get().custom_addresses;
                    if addresses.is_empty() {
                        return caption(|| "暂无自定义地址。".to_owned()).into_element();
                    }
                    view()
                        .gap_2()
                        .child(addresses.into_iter().map(|address| {
                            let controller = controller.clone();
                            let id = address.id.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .p_3()
                                .rounded_lg()
                                .bg(move || theme().secondary)
                                .child(
                                    view()
                                        .flex_1()
                                        .gap_1()
                                        .child(text(address.name).font_weight(FontWeight::MEDIUM))
                                        .child(text(address.url).text_sm().number_of_lines(2)),
                                )
                                .child(action_button(
                                    || "删除".to_owned(),
                                    false,
                                    false,
                                    || false,
                                    move || controller.delete_address(id.clone()),
                                ))
                        }))
                        .into_element()
                }
            }))
            .child(action_button(
                || "添加地址".to_owned(),
                true,
                false,
                || false,
                {
                    let controller = controller.clone();
                    move || controller.dialog.set(DialogState::AddAddress)
                },
            ))
            .child(action_button(
                || "关闭".to_owned(),
                false,
                false,
                || false,
                move || controller.dialog.set(DialogState::None),
            )),
    )
}

fn add_address_dialog(controller: AppController) -> impl IntoElement {
    let name = signal(String::new());
    let url = signal(String::new());
    let name_error = signal(None::<String>);
    let url_error = signal(None::<String>);
    modal(
        controller.clone(),
        "添加测速地址".to_owned(),
        view()
            .gap_3()
            .child(section_title("名称"))
            .child(
                input()
                    .value(name)
                    .on_change(move |value: &str| {
                        name_error.set(None);
                        name.set(value.to_owned());
                    })
                    .placeholder("例如：内网测速节点")
                    .label("地址名称")
                    .max_length(80)
                    .h_11()
                    .px_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(move || theme().input),
            )
            .child(when(
                move || name_error.get().is_some(),
                move || {
                    text(move || name_error.get().unwrap_or_default())
                        .text_sm()
                        .text_color(move || theme().destructive)
                },
            ))
            .child(section_title("URL"))
            .child(
                input()
                    .value(url)
                    .on_change(move |value: &str| {
                        url_error.set(None);
                        url.set(value.to_owned());
                    })
                    .placeholder("https://example.com/download")
                    .label("测速 URL")
                    .keyboard_type(KeyboardType::Url)
                    .auto_capitalize(AutoCapitalize::None)
                    .auto_correct(false)
                    .h_11()
                    .px_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(move || theme().input),
            )
            .child(when(
                move || url_error.get().is_some(),
                move || {
                    text(move || url_error.get().unwrap_or_default())
                        .text_sm()
                        .text_color(move || theme().destructive)
                },
            ))
            .child(caption(|| {
                "仅支持合法的 http:// 或 https:// 地址；Web 端仍受跨域与混合内容限制。".to_owned()
            }))
            .child(
                view()
                    .flex_row()
                    .gap_3()
                    .child(action_button(
                        || "取消".to_owned(),
                        false,
                        false,
                        || false,
                        {
                            let controller = controller.clone();
                            move || controller.dialog.set(DialogState::AddressManager)
                        },
                    ))
                    .child(action_button(
                        || "添加".to_owned(),
                        true,
                        false,
                        || false,
                        move || {
                            let name_value = name.get();
                            let url_value = url.get();
                            let mut valid = true;
                            if name_value.trim().is_empty() {
                                name_error.set(Some("名称不能为空".to_owned()));
                                valid = false;
                            }
                            if let Err(error) = validate_address("地址", &url_value) {
                                url_error.set(Some(error));
                                valid = false;
                            }
                            if valid {
                                controller.add_address(name_value, url_value);
                            }
                        },
                    )),
            ),
    )
}

/// 编辑总流量或带宽上限：左右并列的数值框与单位框。数值留空即无上限；
/// 遮罩、Escape 和取消都只关闭弹窗，不改任何值。
fn edit_limit_dialog(controller: AppController) -> impl IntoElement {
    let kind = match controller.dialog.get() {
        DialogState::EditLimit(kind) => kind,
        _ => LimitKind::Traffic,
    };
    let config = controller.config.get();
    let value = signal(if kind.enabled(&config) {
        kind.value(&config)
    } else {
        String::new()
    });
    let unit = signal(kind.unit(&config));
    let error = signal(None::<String>);
    modal(
        controller.clone(),
        kind.object().to_owned(),
        view()
            .gap_3()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        view().flex_1().min_w(px(0.0)).child(
                            input()
                                .value(value)
                                .on_change(move |text: &str| {
                                    error.set(None);
                                    value.set(text.to_owned());
                                })
                                .placeholder("留空则无上限")
                                .label(kind.value_label())
                                .keyboard_type(KeyboardType::Decimal)
                                .h_11()
                                .px_3()
                                .text_base()
                                .rounded_lg()
                                .border_1()
                                .border_color(move || theme().input)
                                .bg(move || theme().background),
                        ),
                    )
                    .child(segmented_units(kind.unit_label(), kind.units(), unit)),
            )
            .child(when(
                move || error.get().is_some(),
                move || {
                    text(move || error.get().unwrap_or_default())
                        .text_sm()
                        .text_color(move || theme().destructive)
                },
            ))
            .child(caption(|| {
                "测速中修改即时生效，不重置本轮结果。".to_owned()
            }))
            .child(
                view()
                    .flex_row()
                    .gap_3()
                    .child(action_button(
                        || "取消".to_owned(),
                        false,
                        false,
                        || false,
                        {
                            let controller = controller.clone();
                            move || controller.dialog.set(DialogState::None)
                        },
                    ))
                    .child(action_button(
                        || "确定".to_owned(),
                        true,
                        false,
                        || false,
                        move || {
                            let text = value.get();
                            let text = text.trim();
                            let mut config = controller.config.get();
                            let limit = if text.is_empty() { None } else { Some(text) };
                            if let Err(problem) = kind.apply(&mut config, limit, &unit.get()) {
                                error.set(Some(problem));
                                return;
                            }
                            if controller
                                .edit_config(kind.object(), |target| *target = config)
                                .is_ok()
                            {
                                controller.dialog.set(DialogState::None);
                            }
                        },
                    )),
            ),
    )
}

/// 单位框：几个并排的单位按钮，点选即切换；弹窗关闭前不写入配置。
fn segmented_units(
    label: &'static str,
    units: Vec<String>,
    selected: Signal<String>,
) -> impl IntoElement {
    view()
        .label(label)
        .flex_row()
        .items_center()
        .gap_1()
        .h_11()
        .px_1()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().background)
        .child(units.into_iter().map(|unit| {
            let shown = unit.clone();
            let pressed = unit.clone();
            let current = move || selected.get() == shown;
            let current_bg = current.clone();
            let current_fg = current.clone();
            button()
                .accessibility_label(format!("{label}{unit}"))
                .on_press({
                    let pressed = pressed.clone();
                    move || selected.set(pressed.clone())
                })
                .h(px(34.0))
                .px_2()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .bg(move || {
                    if current_bg() {
                        theme().accent
                    } else {
                        theme().background
                    }
                })
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(
                    text(unit.clone())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || {
                            if current_fg() {
                                theme().accent_foreground
                            } else {
                                theme().muted_foreground
                            }
                        }),
                )
        }))
}

/// 所有弹层共用的模态容器：遮罩、Escape 和系统返回都只关闭弹层，不改任何值。
///
/// 触摸端输入框聚焦（输入法弹出）时：卡片让出键盘的高度，确定／取消不会被键盘
/// 遮住；滚动区把被控件处理的点击照常送达控件，只有落在空白处的点击才收起输入法
/// （NSH 的默认值会在输入法弹出时吞掉所有点击，只收键盘）。这样一次点击既提交了
/// 输入框的草稿，也触发了被点控件的动作，不需要再点第二次。
pub(crate) fn modal(
    controller: AppController,
    title: String,
    content: impl IntoElement,
) -> impl IntoElement {
    dialog()
        .animation(ModalAnimation::Fade)
        .label(title.clone())
        .on_cancel({
            let controller = controller.clone();
            move || controller.dialog.set(DialogState::None)
        })
        .flex_1()
        .child(view().absolute().inset_0().bg(rgba(0x10211c66)).on_press({
            let controller = controller.clone();
            move || controller.dialog.set(DialogState::None)
        }))
        .child(
            // 输入法弹出时底部随键盘内缩，卡片留在键盘之上。
            view().flex_1().pb_keyboard().child(
                view()
                    .m(auto())
                    .mt_safe_area_plus(px(16.0))
                    .mb_safe_area_plus(px(16.0))
                    .w(relative(0.92))
                    .max_w(px(560.0))
                    .max_h(relative(1.0))
                    .flex_shrink(1.0)
                    .rounded(px(20.0))
                    .border_1()
                    .border_color(move || theme().border)
                    .bg(move || theme().card)
                    .shadow_xl()
                    .child(
                        view()
                            .p_5()
                            .gap_4()
                            .child(text(title).text_2xl().font_weight(FontWeight::SEMIBOLD))
                            .child(
                                scroll()
                                    .keyboard_taps(KeyboardTaps::Handled)
                                    .flex_shrink(1.0)
                                    .child(content),
                            ),
                    ),
            ),
        )
}
