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

pub fn section_title(value: &'static str) -> impl IntoElement {
    text(value)
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || theme().foreground)
}

pub fn notice(value: impl Fn() -> Option<String> + Clone + 'static) -> impl IntoElement {
    let text_value = value.clone();
    when(
        move || value().is_some(),
        move || {
            let content = text_value.clone();
            text(move || content().unwrap_or_default())
                .w(relative(1.0))
                .p_3()
                .rounded_lg()
                .bg(move || theme().accent)
                .text_color(move || theme().accent_foreground)
                .text_sm()
                .line_height(px(21.0))
        },
    )
}
