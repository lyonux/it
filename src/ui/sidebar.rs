//! 左侧导航抽屉：顶栏左上角的菜单图标把它拉开，里面是项目标识和功能
//! 列表；点一项切到对应的功能页面并收起，点右侧遮罩只收起。抽屉本身
//! 用 NSH 的 `Sheet`（贴左边缘的面板加一层吃掉点击的遮罩），宽度按
//! 视口的 30% 计算，各平台同一规则。

use nsh_base::{SheetEvent, button, sheet, theme};
use nsh_core::prelude::*;

use crate::ui::{controller::AppController, network_panel::network_panel};

const MENU_ICON: ImageAsset = asset!("icons/menu.svg");
const PROJECT_ICON: ImageAsset = asset!("icons/it.png");

/// 抽屉宽度占视口宽度的比例。
const DRAWER_SHARE: f32 = 0.30;

/// 一个功能页面。侧边栏按 [`Feature::ALL`] 列出它们，顶栏显示当前
/// 功能的名称；新增功能只需加一个变体并在 [`Feature::panel`] 里接上页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    NetworkPanel,
}

impl Feature {
    pub const ALL: [Feature; 1] = [Feature::NetworkPanel];

    /// 顶栏和侧边栏里显示的名称。
    pub fn title(self) -> &'static str {
        match self {
            Feature::NetworkPanel => "网络面板",
        }
    }

    /// 这个功能的页面内容。
    pub fn panel(self, controller: AppController) -> AnyElement {
        match self {
            Feature::NetworkPanel => network_panel(controller).into_element(),
        }
    }
}

/// 顶栏左上角的菜单按钮：点一下拉开抽屉。
pub fn menu_button(controller: AppController) -> impl IntoElement {
    button()
        .accessibility_label("打开菜单")
        .on_press({
            let drawer_open = controller.drawer_open;
            move || drawer_open.set(true)
        })
        .min_w(px(48.0))
        .min_h(px(44.0))
        .items_center()
        .justify_center()
        .rounded_lg()
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(
            image(MENU_ICON)
                .size(px(24.0))
                .tint_color(move || theme().foreground),
        )
}

/// 整个抽屉：开着时从左边滑入，遮罩盖住其余区域；遮罩、Escape 和
/// 系统返回键都只让它收起，碰不到下面的页面。
pub fn nav_drawer(controller: AppController) -> impl IntoElement {
    let open = controller.drawer_open;
    sheet()
        .side(Placement::Left)
        .open(move || Some(open.get()))
        .on_open_change(move |event: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .accessibility_label("导航")
        .auto_focus(false)
        // 遮罩与弹窗的遮罩同色：压暗右边的页面，不显示文字。
        .backdrop_style(|style| style.bg(rgba(0x10211c66)))
        .child(drawer_panel(controller))
}

/// 贴着左边缘的面板：宽度是视口的 30%，高度撑满；里面是项目标识和
/// 功能列表。
fn drawer_panel(controller: AppController) -> impl IntoElement {
    view()
        .label("导航侧边栏")
        .w(move || px(window().width.0 * DRAWER_SHARE))
        .h(relative(1.0))
        .flex_col()
        .gap_3()
        .pt_safe_area_plus(px(16.0))
        .pl_safe_area_plus(px(12.0))
        .pr(px(12.0))
        .pb_safe_area_plus(px(16.0))
        .bg(move || theme().card)
        .border_r_1()
        .border_color(move || theme().border)
        .child(brand())
        .child(
            view().flex_col().gap_1().children(
                Feature::ALL
                    .into_iter()
                    .map(|feature| nav_item(controller.clone(), feature)),
            ),
        )
}

/// 项目标识：图标加“IT”字样。
fn brand() -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .label("IT")
        .child(
            image(PROJECT_ICON)
                .size(px(36.0))
                .rounded(px(8.0))
                .flex_none(),
        )
        .child(text("IT").text_xl().font_weight(FontWeight::BOLD))
}

/// 一个功能项；当前功能高亮，并带一条主题色竖条。
fn nav_item(controller: AppController, feature: Feature) -> impl IntoElement {
    let current = move || controller.feature.get() == feature;
    let bar_shown = current;
    let weight = current;
    button()
        .accessibility_label(feature.title())
        .accessibility_state(move || AccessibilityState {
            selected: current(),
            ..Default::default()
        })
        .on_press(move || controller.select_feature(feature))
        .w(relative(1.0))
        .min_h(px(48.0))
        .flex_row()
        .items_center()
        .gap_2()
        .px(px(8.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(move || {
            if current() {
                theme().accent
            } else {
                theme().card
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(
            view()
                .w(px(3.0))
                .h(px(20.0))
                .flex_none()
                .rounded_full()
                .bg(move || {
                    if bar_shown() {
                        theme().primary
                    } else {
                        theme().border
                    }
                }),
        )
        // 字重只接受固定值，随选中态变化的文字要整个重建。
        .child(dynamic(move || {
            let weight = if weight() {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            };
            text(feature.title()).font_weight(weight)
        }))
}
