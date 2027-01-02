use nsh_base::{button, theme};
use nsh_core::prelude::*;

pub fn card(content: impl IntoElement) -> impl IntoElement {
    view()
        .w(relative(1.0))
        .p_4()
        .rounded(px(18.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .shadow_sm()
        .child(content)
}

pub fn action_button(
    label: impl Fn() -> String + 'static,
    primary: bool,
    large: bool,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .disabled(disabled)
        .items_center()
        .justify_center()
        .min_h(px(if large { 64.0 } else { 44.0 }))
        .px_5()
        .py_3()
        .rounded(px(if large { 18.0 } else { 12.0 }))
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .active(|s| s.opacity(0.82))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.42))
        .child(
            text(label)
                .text_size(px(if large { 20.0 } else { 15.0 }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if primary {
                        theme().primary_foreground
                    } else {
                        theme().secondary_foreground
                    }
                }),
        )
}

pub fn caption(value: impl Fn() -> String + 'static) -> impl IntoElement {
    text(value)
        .text_sm()
        .text_color(move || theme().muted_foreground)
        .line_height(px(21.0))
}

/// [`caption`] 的排版，但只占一行：放不下时以省略号收尾，不换行。
pub fn caption_one_line(value: impl Fn() -> String + 'static) -> impl IntoElement {
    text(value)
        .text_sm()
        .text_color(move || theme().muted_foreground)
        .truncate()
}

/// 分区标题，也是三张指标卡标题共用的排版（字号、字重、颜色只有这一处）。
pub fn section_title(value: &'static str) -> impl IntoElement {
    title_style(move || value.to_owned())
}

/// 会变的标题（速度卡在“平均速度／实时速度”之间切换）：排版与
/// [`section_title`] 完全相同，换了文字也不换规格。
pub fn live_title(value: impl Fn() -> String + 'static) -> impl IntoElement {
    title_style(value)
}

fn title_style(value: impl Fn() -> String + 'static) -> impl IntoElement {
    text(value)
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || theme().foreground)
}
