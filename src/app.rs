use nsh_base::{button, theme};
use nsh_core::{element::desktop::window as app_window, prelude::*};

use crate::ui::{
    controller::{AppController, DialogState, SelectionKind},
    dialogs::dialogs,
    network_panel::network_panel,
    selection::selection_trigger,
};

#[component]
pub fn App() -> impl IntoElement {
    let controller = AppController::new().expect("initialize the IT application");
    let content = {
        let controller = controller.clone();
        move || {
            view()
                .flex_1()
                .pt_safe_area()
                .bg(move || theme().background)
                .text_color(move || theme().foreground)
                .child(top_bar(controller.clone()))
                .child(scroll().flex_1().child(network_panel(controller.clone())))
                // 固定在可视区顶部的提示栈，在弹层之下。
                .child(controller.toasts.render())
                .child(dialogs(controller.clone()))
        }
    };
    app_window().id("main").content(content)
}

fn top_bar(controller: AppController) -> impl IntoElement {
    view()
        .h_16()
        .flex_row()
        .items_center()
        .px_3()
        .border_b_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(view().w(px(112.0)).child(selection_trigger(
            || "网络面板".to_owned(),
            "功能列表",
            || false,
            {
                let controller = controller.clone();
                move || {
                    controller
                        .dialog
                        .set(DialogState::Selection(SelectionKind::Function))
                }
            },
        )))
        .child(
            view().flex_1().items_center().child(
                button()
                    .accessibility_label("IT 项目信息")
                    .on_press({
                        let controller = controller.clone();
                        move || controller.dialog.set(DialogState::Info("IT".to_owned()))
                    })
                    .min_w(px(48.0))
                    .min_h(px(44.0))
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .child(text("IT").text_2xl().font_weight(FontWeight::BOLD)),
            ),
        )
        .child(
            view().w(px(112.0)).items_end().child(
                button()
                    .on_press(move || controller.dialog.set(DialogState::Info("关于".to_owned())))
                    .min_w(px(56.0))
                    .min_h(px(44.0))
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .child(text("关于").text_base()),
            ),
        )
}
