//! 统一的单选控件：触发按钮加弹窗选择。同类控件默认复用这里，不再内联展开下拉列表。

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::ui::{
    controller::{AppController, DialogState, SelectionKind},
    dialogs::modal,
    network_panel::format_record_time,
    theme::{action_button, caption},
};

const CHEVRON_DOWN: ImageAsset = asset!("icons/chevron-down.svg");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionOption {
    pub id: String,
    pub label: String,
}

struct SelectionPage {
    title: &'static str,
    current: String,
    options: Vec<SelectionOption>,
}

/// 显示当前值的选择按钮；点击只打开弹窗，不改变任何配置或任务状态。
pub fn selection_trigger(
    label: impl Fn() -> String + 'static,
    accessibility_label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .accessibility_label(accessibility_label)
        .disabled(disabled)
        .on_press(on_press)
        .h(px(44.0))
        .w(relative(1.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .rounded_lg()
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().background)
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.42))
        .child(view().flex_1().min_w(px(0.0)).child(text(label)))
        .child(
            image(CHEVRON_DOWN)
                .size(px(18.0))
                .tint_color(move || theme().muted_foreground),
        )
}

pub fn selection_dialog(controller: AppController) -> impl IntoElement {
    let kind = match controller.dialog.get() {
        DialogState::Selection(kind) => Some(kind),
        _ => None,
    };
    let page = kind.map_or_else(
        || SelectionPage {
            title: "选择",
            current: String::new(),
            options: Vec::new(),
        },
        |kind| selection_page(&controller, kind),
    );
    let SelectionPage {
        title,
        current,
        options,
    } = page;
    let current_caption = current.clone();
    // The list is fixed while the dialog is open: it is read once here.
    let has_options = !options.is_empty();
    let current_label = current.clone();
    let list_controller = controller.clone();
    // An empty option list never renders the list, so the kind is known there.
    let list_kind = kind.unwrap_or(SelectionKind::Function);
    modal(
        controller.clone(),
        title.to_owned(),
        view()
            .gap_3()
            .child(caption(move || format!("当前选中：{current_caption}")))
            .child(when(
                move || !has_options,
                || caption(|| "暂无可选项。".to_owned()),
            ))
            .child(when(
                move || has_options,
                move || {
                    // Only pressing an option applies it; the current one is marked.
                    view()
                        .gap_2()
                        .child(options.clone().into_iter().map(|option| {
                            let selected = option.label == current_label;
                            option_button(list_controller.clone(), list_kind, option, selected)
                        }))
                },
            ))
            .child(action_button(
                || "关闭".to_owned(),
                false,
                false,
                || false,
                {
                    let controller = controller.clone();
                    move || controller.dialog.set(DialogState::None)
                },
            )),
    )
}

fn selection_page(controller: &AppController, kind: SelectionKind) -> SelectionPage {
    match kind {
        SelectionKind::Function => SelectionPage {
            title: "功能",
            current: "网络面板".to_owned(),
            options: vec![SelectionOption {
                id: "network".to_owned(),
                label: "网络面板".to_owned(),
            }],
        },
        SelectionKind::Address => SelectionPage {
            title: "测速地址",
            current: controller.config.get().selected_address().name,
            options: controller
                .config
                .get()
                .all_addresses()
                .into_iter()
                .map(|address| SelectionOption {
                    id: address.id,
                    label: address.name,
                })
                .collect(),
        },
        SelectionKind::Record => SelectionPage {
            title: "已保存测速记录",
            current: controller
                .history
                .get()
                .map_or_else(|| "未选择".to_owned(), |record| format_record_time(&record)),
            options: controller
                .records
                .get()
                .iter()
                .map(|record| SelectionOption {
                    id: record.id.clone(),
                    label: format_record_time(record),
                })
                .collect(),
        },
    }
}

/// 只有在这里才写入选中值；关闭、取消和遮罩都不经过此函数。
fn apply_selection(controller: &AppController, kind: SelectionKind, id: &str) {
    match kind {
        SelectionKind::Function => {}
        SelectionKind::Address => {
            if controller
                .edit_config("测速地址", |config| {
                    config.selected_address_id = id.to_owned()
                })
                .is_ok()
            {
                controller.dialog.set(DialogState::None);
            }
        }
        SelectionKind::Record => {
            let record = controller
                .records
                .get()
                .into_iter()
                .find(|record| record.id == id);
            controller.history.set(record);
            controller.dialog.set(DialogState::None);
        }
    }
}

fn option_button(
    controller: AppController,
    kind: SelectionKind,
    option: SelectionOption,
    current: bool,
) -> impl IntoElement {
    let label = option.label.clone();
    let base = button()
        .accessibility_label(label.clone())
        .on_press(move || apply_selection(&controller, kind, &option.id))
        .w(relative(1.0))
        .min_h(px(48.0))
        .px(px(12.0))
        .py(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded_lg()
        .border_1()
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring));
    let base = if current {
        base.border_color(move || theme().primary)
            .bg(move || theme().accent)
    } else {
        base.border_color(move || theme().border)
            .bg(move || theme().background)
    };
    base.child(text(label)).child(when(
        move || current,
        || {
            text("当前")
                .text_sm()
                .text_color(move || theme().accent_foreground)
        },
    ))
}
