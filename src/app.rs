use nsh_base::{button, theme};
use nsh_core::{element::desktop::window as app_window, prelude::*};

use crate::ui::{
    controller::{AppController, DialogState},
    dialogs::dialogs,
    sidebar::{menu_button, nav_drawer},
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
                // 键盘弹出时，被控件处理的点击照常送达控件（与弹层同一规则）。
                .child(
                    scroll()
                        .keyboard_taps(KeyboardTaps::Handled)
                        .flex_1()
                        .child(dynamic({
                            let controller = controller.clone();
                            move || controller.feature.get().panel(controller.clone())
                        })),
                )
                // 固定在可视区顶部的提示栈，在弹层之下。
                .child(controller.toasts.render())
                .child(dialogs(controller.clone()))
                // 导航抽屉是模态的，盖在提示栈之上。
                .child(nav_drawer(controller.clone()))
        }
    };
    app_window().id("main").content(content)
}

/// 顶栏：左边菜单图标、中间当前功能页的名称（纯文字，不可点）、右边
/// “关于”。
fn top_bar(controller: AppController) -> impl IntoElement {
    view()
        .h_16()
        .flex_row()
        .items_center()
        .px_3()
        .border_b_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(view().w(px(112.0)).child(menu_button(controller.clone())))
        .child(
            view().flex_1().items_center().child(
                text(move || controller.feature.get().title().to_owned())
                    .text_2xl()
                    .font_weight(FontWeight::BOLD),
            ),
        )
        .child(
            view().w(px(112.0)).items_end().child(
                button()
                    .on_press({
                        let controller = controller.clone();
                        move || controller.dialog.set(DialogState::About)
                    })
                    .min_w(px(56.0))
                    .min_h(px(44.0))
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .child(text("关于").text_base()),
            ),
        )
}
