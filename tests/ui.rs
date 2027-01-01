#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::time::Duration;

use common::{START, TestApp, wait_loaded};
use nsh_core::{Size, prelude::*};
use nsh_testing::DragOptions;

fn start_app() -> TestApp {
    TestApp::start()
}

#[test]
fn first_launch_shows_required_defaults() {
    let mut app = start_app();
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.wait_for("text:8 线程").unwrap();
    app.wait_for("text:平均速度").unwrap();
    app.wait_for(START).unwrap();
    app.wait_for("text:已保存记录").unwrap();
    assert!(app.shows("保持后台运行"));
    assert!(app.shows("总流量"));
    assert!(app.shows("带宽"));
    // An empty store is a normal first launch, not a storage failure.
    wait_loaded(&mut app);
    let texts = app.screen().texts();
    assert!(texts.iter().all(|text| !text.contains("失败")), "{texts:?}");
    // The round control is an icon button: its action is a name, not text.
    assert!(
        texts
            .iter()
            .all(|text| !matches!(*text, "开始" | "继续" | "暂停")),
        "{texts:?}"
    );
}

#[test]
fn it_and_about_show_the_same_information() {
    let mut app = start_app();
    app.wait_for(START).unwrap();
    app.press("text:关于").unwrap();
    app.wait_for("text:作者：lyon").unwrap();
    app.wait_for("text:QQ群：318082789").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for(START).unwrap();
    app.press("label:IT 项目信息").unwrap();
    app.wait_for("text:作者：lyon").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for(START).unwrap();
}

#[test]
fn custom_address_is_validated_and_added() {
    let mut app = start_app();
    app.wait_for("text:Cloudflare Speed").unwrap();
    wait_loaded(&mut app);
    app.press("label:编辑测速地址").unwrap();
    app.press("text:添加地址").unwrap();
    app.type_text("label:地址名称", "  ").unwrap();
    app.type_text("label:测速 URL", "not-a-url").unwrap();
    app.press("text:添加").unwrap();
    app.wait_for("text:名称不能为空").unwrap();
    app.wait_for("text:URL 格式不合法").unwrap();
    app.clear("label:地址名称").unwrap();
    app.type_text("label:地址名称", "本地节点").unwrap();
    app.clear("label:测速 URL").unwrap();
    app.type_text("label:测速 URL", "http://127.0.0.1:9000/download")
        .unwrap();
    app.press("text:添加").unwrap();
    app.wait_for("text:本地节点").unwrap();
}

#[test]
fn save_is_disabled_without_valid_results() {
    let mut app = start_app();
    app.wait_for(START).unwrap();
    assert!(app.shows("暂无记录。产生有效测速结果后，可点击“保存”。"));
    assert!(!app.screen().enabled("text:保存").unwrap());
}

/// Every single-choice control opens a dialog that names the current value,
/// and only choosing an option there changes anything.
#[test]
fn selection_dialogs_show_the_current_value_and_only_change_it_on_choice() {
    let mut app = start_app();
    wait_loaded(&mut app);

    // The function selector.
    app.press("label:功能列表").unwrap();
    app.wait_for("text:当前选中：网络面板").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for_gone("text:当前选中：网络面板", Duration::from_secs(2))
        .unwrap();

    // The address: closing keeps Cloudflare, so does Escape.
    app.press("label:测速地址").unwrap();
    app.wait_for("text:当前选中：Cloudflare Speed").unwrap();
    app.wait_for("text:当前").unwrap();
    app.press_key("escape").unwrap();
    app.wait_for_gone("text:当前选中：Cloudflare Speed", Duration::from_secs(2))
        .unwrap();
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.press("label:测速地址").unwrap();
    app.wait_for("text:当前选中：Cloudflare Speed").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for_gone("text:当前选中：Cloudflare Speed", Duration::from_secs(2))
        .unwrap();
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.press("label:测速地址").unwrap();
    app.wait_for("text:当前选中：Cloudflare Speed").unwrap();
    app.press("label:Cachefly").unwrap();
    app.wait_for_gone("text:当前选中：Cloudflare Speed", Duration::from_secs(2))
        .unwrap();
    app.wait_for("text:Cachefly").unwrap();

    // The traffic unit: GB stays until MB is chosen.
    app.press("label:总流量限制开关").unwrap();
    app.wait_for("label:总流量单位").unwrap();
    app.press("label:总流量单位").unwrap();
    app.wait_for("text:当前选中：GB").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for_gone("text:当前选中：GB", Duration::from_secs(2))
        .unwrap();
    app.press("label:总流量单位").unwrap();
    app.wait_for("text:当前选中：GB").unwrap();
    app.press("label:MB").unwrap();
    app.wait_for_gone("text:当前选中：GB", Duration::from_secs(2))
        .unwrap();
    app.wait_for("text:MB").unwrap();
    app.press("label:总流量单位").unwrap();
    app.wait_for("text:当前选中：MB").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for_gone("text:当前选中：MB", Duration::from_secs(2))
        .unwrap();

    // The bandwidth unit.
    app.press("label:带宽限制开关").unwrap();
    app.press("label:带宽单位").unwrap();
    app.wait_for("text:当前选中：Mbit/s").unwrap();
    app.press("label:Kbit/s").unwrap();
    app.wait_for_gone("text:当前选中：Mbit/s", Duration::from_secs(2))
        .unwrap();
    app.wait_for("text:Kbit/s").unwrap();
    app.press("label:带宽单位").unwrap();
    app.wait_for("text:当前选中：Kbit/s").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for_gone("text:当前选中：Kbit/s", Duration::from_secs(2))
        .unwrap();

    // None of it started a round.
    app.wait_for(START).unwrap();
}

/// “总流量”“速度”“带宽” are three equal columns on one row at every width,
/// and nothing in them is cut off.
#[test]
fn metrics_stay_in_one_equal_row_at_every_width() {
    let mut app = start_app();
    wait_loaded(&mut app);
    // Both limits on: the inputs and unit buttons then take part in the row.
    app.press("label:总流量限制开关").unwrap();
    app.press("label:带宽限制开关").unwrap();

    for (width, height) in [(360.0, 800.0), (760.0, 900.0), (1280.0, 900.0)] {
        app.set_viewport(Size::new(px(width), px(height))).unwrap();
        app.wait(Duration::from_millis(150)).unwrap();

        let layout = |selector: &str| {
            app.screen()
                .layout(selector)
                .unwrap()
                .unwrap_or_else(|| panic!("nothing matches {selector} at {width} px"))
        };
        let (traffic, speed, bandwidth) = (
            layout("label:总流量指标"),
            layout("label:速度指标"),
            layout("label:带宽指标"),
        );
        let same = |left: f32, right: f32| (left - right).abs() < 0.5;
        let (t_left, t_right) = (traffic.bounds.left().0, traffic.bounds.right().0);
        let (s_left, s_right) = (speed.bounds.left().0, speed.bounds.right().0);
        let (b_left, b_right) = (bandwidth.bounds.left().0, bandwidth.bounds.right().0);

        // One row.
        assert!(
            same(traffic.bounds.top().0, speed.bounds.top().0)
                && same(speed.bounds.top().0, bandwidth.bounds.top().0),
            "{width} px: tops {} {} {}",
            traffic.bounds.top().0,
            speed.bounds.top().0,
            bandwidth.bounds.top().0
        );
        // Three columns in order, inside the window.
        assert!(
            t_left >= 0.0 && t_right <= s_left && s_right <= b_left && b_right <= width,
            "{width} px: {t_left}..{t_right}, {s_left}..{s_right}, {b_left}..{b_right}"
        );
        // Equal widths and equal gaps: each share is rounded to whole
        // points, so the columns may differ by that rounding, no more.
        let same_column = |left: f32, right: f32| (left - right).abs() <= 1.0;
        assert!(
            same_column(t_right - t_left, s_right - s_left)
                && same_column(s_right - s_left, b_right - b_left),
            "{width} px: widths {} {} {}",
            t_right - t_left,
            s_right - s_left,
            b_right - b_left
        );
        assert!(
            same(s_left - t_right, b_left - s_right),
            "{width} px: gaps {} {}",
            s_left - t_right,
            b_left - s_right
        );
        assert!(!traffic.clipped && !speed.clipped && !bandwidth.clipped);

        // What the columns hold stays inside them, unclipped.
        let inside = |selector: &str, (left, right): (f32, f32)| {
            let part = layout(selector);
            let (p_left, p_right) = (part.bounds.left().0, part.bounds.right().0);
            assert!(
                p_left >= left - 0.5 && p_right <= right + 0.5 && !part.clipped,
                "{width} px: {selector} spans {p_left}..{p_right}, its column {left}..{right}"
            );
        };
        inside("label:总流量数值", (t_left, t_right));
        inside("label:总流量单位", (t_left, t_right));
        inside("label:带宽数值", (b_left, b_right));
        inside("label:带宽单位", (b_left, b_right));
    }
}

/// Dragging only previews the thread count; releasing applies it.
#[test]
fn thread_slider_previews_while_dragging_and_applies_on_release() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.set_viewport(Size::new(px(800.0), px(1000.0))).unwrap();
    app.wait_for("text:8 线程").unwrap();

    app.drag_and_hold(
        "label:并发线程数",
        point(px(-600.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    let texts = app.screen().texts();
    let preview = texts
        .iter()
        .find(|text| text.ends_with(" 线程（拖动中）"))
        .unwrap_or_else(|| panic!("no preview while dragging: {texts:?}"));
    assert_ne!(
        *preview, "8 线程（拖动中）",
        "the drag did not move the slider"
    );

    app.drop_held().unwrap();
    app.wait_for("text:1 线程").unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(
        app.screen()
            .texts()
            .iter()
            .all(|text| !text.contains("拖动中")),
        "the preview outlived the release"
    );
}
