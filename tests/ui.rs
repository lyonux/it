#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::time::Duration;

use common::{START, TestApp, set_limit, wait_enabled, wait_for_texts_containing, wait_loaded};
use nsh_core::{Size, ViewKind, prelude::*};
use nsh_testing::{DragOptions, LayoutNode};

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
    // The helper texts the feedback asked to drop are gone.
    for gone in ["测速中也可切换", "不虚构后台结果", "纵轴 MB/s"] {
        assert!(
            texts.iter().all(|text| !text.contains(gone)),
            "{gone:?} is still shown: {texts:?}"
        );
    }
    drop(texts);
    // Both limits start unlimited, named after their card titles; a round
    // that never ran shows no traffic or throughput, in bytes per second.
    wait_for_texts_containing(&mut app, "/∞", 2);
    assert!(app.shows("B/s"));
    let traffic = app.screen().match_texts("label:本轮累计有效流量").unwrap();
    assert_eq!(traffic, ["-"]);
    let throughput = app.screen().match_texts("label:实际吞吐").unwrap();
    assert_eq!(throughput, ["-"]);
    // Deleting every record is offered, greyed out with nothing to delete.
    assert!(app.shows("删除所有记录"));
    assert!(!app.screen().enabled("text:删除所有记录").unwrap());
}

/// The top bar has the menu icon on the left, the current feature's name
/// in the middle as plain text, and "关于" on the right: "关于" is the only
/// way in to the information, and pressing the name does nothing.
#[test]
fn about_shows_the_information_and_the_top_bar_has_no_it_entry() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.wait_for("text:网络面板").unwrap();
    assert!(
        app.press("text:网络面板").is_err(),
        "the feature's name in the top bar still takes presses"
    );
    assert!(!app.screen().matches("label:IT 项目信息").unwrap());
    assert!(!app.screen().matches("label:功能列表").unwrap());

    app.press("text:关于").unwrap();
    app.wait_for("text:作者：lyon").unwrap();
    app.wait_for("text:QQ群：318082789").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for(START).unwrap();
}

/// The menu icon opens a drawer on the left: as wide as 30% of the
/// viewport, against the left edge and the full height, whatever the
/// window's width; it shows the project's mark and the current feature
/// selected. Escape closes it.
#[test]
fn the_menu_opens_a_drawer_a_third_of_the_viewport_wide() {
    let mut app = start_app();
    wait_loaded(&mut app);
    for (width, height) in [(360.0, 800.0), (760.0, 900.0), (1280.0, 900.0)] {
        app.set_viewport(Size::new(px(width), px(height))).unwrap();
        app.wait(Duration::from_millis(150)).unwrap();
        app.press("label:打开菜单").unwrap();
        app.wait_for("label:导航侧边栏").unwrap();
        // Let it finish sliding in.
        app.wait(Duration::from_millis(500)).unwrap();
        let panel = app
            .screen()
            .layout("label:导航侧边栏")
            .unwrap()
            .unwrap()
            .bounds;
        let (left, top) = (panel.left().0, panel.top().0);
        let (right, bottom) = (panel.right().0, panel.bottom().0);
        assert!(
            left.abs() <= 1.0 && top.abs() <= 1.0,
            "{width} px: the drawer starts at {left}, {top}"
        );
        assert!(
            (right - width * 0.3).abs() <= 1.0,
            "{width} px: the drawer is {} pt wide, not 30%",
            right - left
        );
        assert!(
            (bottom - height).abs() <= 1.0,
            "{width} px: the drawer ends at {bottom} in a {height} pt viewport"
        );
        app.wait_for("label:IT").unwrap();
        assert!(app.screen().selected("label:网络面板").unwrap());
        app.press_key("escape").unwrap();
        app.wait_for_gone("label:导航侧边栏", Duration::from_secs(2))
            .unwrap();
    }
}

/// While the drawer is open its backdrop covers the page: a control under
/// it cannot be pressed, and a press on the backdrop, right where that
/// control is, only closes the drawer. The control keeps its value and no
/// dialog opens.
#[test]
fn a_press_on_the_backdrop_closes_the_drawer_and_reaches_nothing_under_it() {
    let mut app = start_app();
    wait_loaded(&mut app);
    let (width, height) = (800.0, 1000.0);
    app.set_viewport(Size::new(px(width), px(height))).unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    let toggle = "label:保持后台运行";
    let before = app.screen().accessibility_state(toggle).unwrap().checked;
    app.press("label:打开菜单").unwrap();
    app.wait_for("label:导航侧边栏").unwrap();
    app.wait(Duration::from_millis(500)).unwrap();

    // The control under the backdrop is covered: the press never reaches it.
    let error = app.press(toggle).unwrap_err();
    assert!(error.contains("covered"), "{error}");
    assert_eq!(
        app.screen().accessibility_state(toggle).unwrap().checked,
        before
    );

    // On the backdrop, over that control's own spot: the drawer closes.
    let backdrop = backdrop_view(&app, width, height);
    let over = app
        .screen()
        .layout(toggle)
        .unwrap()
        .unwrap()
        .bounds
        .center();
    app.press_at(&backdrop, point(over.x, over.y)).unwrap();
    app.wait_for_gone("label:导航侧边栏", Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        app.screen().accessibility_state(toggle).unwrap().checked,
        before
    );
    assert!(!app.shows("保持后台运行已更新"));
    let texts = app.screen().texts();
    assert!(
        texts
            .iter()
            .all(|text| !text.starts_with("当前选中：") && *text != "作者：lyon"),
        "a dialog opened through the backdrop: {texts:?}"
    );
}

/// Choosing "网络面板" in the drawer closes it; the top bar names it and
/// the page below is the network panel, still usable.
#[test]
fn choosing_a_feature_closes_the_drawer_and_names_it_in_the_top_bar() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.press("label:打开菜单").unwrap();
    app.wait_for("label:网络面板").unwrap();
    app.press("label:网络面板").unwrap();
    app.wait_for_gone("label:导航侧边栏", Duration::from_secs(2))
        .unwrap();
    app.wait_for("text:网络面板").unwrap();
    wait_enabled(&mut app, START);
    let texts = app.screen().texts();
    assert!(
        texts.iter().all(|text| !text.starts_with("当前选中：")),
        "a dialog opened along the way: {texts:?}"
    );
}

/// The selector of the drawer's backdrop: the view under its modal root
/// that covers the whole `width` × `height` viewport (the panel itself is
/// only 30% of it).
fn backdrop_view(app: &TestApp, width: f32, height: f32) -> String {
    let nodes = app.screen().layout_nodes();
    let modal = nodes
        .iter()
        .find(|node| node.kind == ViewKind::Modal)
        .expect("the drawer presents a modal");
    let covers = |node: &LayoutNode| {
        (node.bounds.size.width.0 - width).abs() <= 1.0
            && (node.bounds.size.height.0 - height).abs() <= 1.0
    };
    nodes
        .iter()
        .filter(|node| node.parent == modal.id && covers(node))
        .map(|node| format!("view:{}", node.id))
        .next()
        .expect("the backdrop covers the viewport")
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
    app.wait_for("text:已添加测速地址“本地节点”").unwrap();
}

#[test]
fn save_is_disabled_without_valid_results() {
    let mut app = start_app();
    app.wait_for(START).unwrap();
    assert!(app.shows("暂无记录。产生有效测速结果后，可点击“保存”。"));
    assert!(!app.screen().enabled("text:保存").unwrap());
    assert!(!app.screen().enabled("text:删除所有记录").unwrap());
}

/// The address and record selectors open a dialog that names the current
/// value, and only choosing an option there changes anything.
#[test]
fn selection_dialogs_show_the_current_value_and_only_change_it_on_choice() {
    let mut app = start_app();
    wait_loaded(&mut app);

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
    // Only choosing applies it, and says so.
    app.press("label:测速地址").unwrap();
    app.wait_for("text:当前选中：Cloudflare Speed").unwrap();
    app.press("label:Cachefly").unwrap();
    app.wait_for_gone("text:当前选中：Cloudflare Speed", Duration::from_secs(2))
        .unwrap();
    app.wait_for("text:Cachefly").unwrap();
    app.wait_for("text:测速地址已更新").unwrap();

    // None of it started a round.
    app.wait_for(START).unwrap();
}

/// The limit is edited in a dialog with a value box and a unit box side by
/// side: an empty value means no limit, and nothing changes before "确定".
#[test]
fn edit_limit_dialog_sets_clears_and_keeps_limits() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.set_viewport(Size::new(px(360.0), px(800.0))).unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    let number = "label:总流量数值";

    // Cancelling leaves the unlimited state alone, typed value or not.
    app.press("label:编辑总流量上限").unwrap();
    app.wait_for("text:留空则无上限").unwrap();
    app.type_text(number, "9").unwrap();
    app.press("text:取消").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
    wait_for_texts_containing(&mut app, "/∞", 2);
    // So does the backdrop.
    app.press("label:编辑总流量上限").unwrap();
    app.wait_for("text:确定").unwrap();
    app.press_key("escape").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
    wait_for_texts_containing(&mut app, "/∞", 2);

    // A value and a unit apply together; the card title names the new limit.
    set_limit(
        &mut app,
        "label:编辑总流量上限",
        number,
        "5",
        "label:总流量单位MB",
    );
    app.wait_for("label:总流量上限值").unwrap();
    app.wait_for("text:总流量上限已更新").unwrap();
    wait_for_texts_containing(&mut app, "/∞", 1);

    // The dialog reopens with what was set, and refuses a bad value in place.
    app.press("label:编辑总流量上限").unwrap();
    app.wait_for("text:确定").unwrap();
    assert_eq!(app.screen().input_text(number).unwrap(), Some("5"));
    app.clear(number).unwrap();
    app.type_text(number, "abc").unwrap();
    // The typed text reaches the value signal a frame later.
    app.wait(Duration::from_millis(150)).unwrap();
    app.press("text:确定").unwrap();
    app.wait_for("text:请输入最多两位小数的正数").unwrap();
    app.wait(Duration::from_millis(400)).unwrap();
    assert!(app.shows("确定"), "a bad value closed the dialog");

    // Cancelling there keeps the limit; leaving it empty means no limit.
    app.press("text:取消").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
    app.wait_for("label:总流量上限值").unwrap();
    wait_for_texts_containing(&mut app, "/5MB", 1);
    app.press("label:编辑总流量上限").unwrap();
    wait_enabled(&mut app, number);
    app.clear(number).unwrap();
    app.press("text:确定").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
    wait_for_texts_containing(&mut app, "/∞", 2);
}

/// “总流量”“速度”“带宽” are three equal columns on one row at every width,
/// and nothing in them is cut off.
#[test]
fn metrics_stay_in_one_equal_row_at_every_width() {
    let mut app = start_app();
    wait_loaded(&mut app);
    // Both limits on: their titles then carry a limit after the name.
    set_limit(
        &mut app,
        "label:编辑总流量上限",
        "label:总流量数值",
        "5",
        "label:总流量单位MB",
    );
    set_limit(
        &mut app,
        "label:编辑带宽上限",
        "label:带宽数值",
        "200",
        "label:带宽单位Kbps",
    );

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
        // One row, as tall as its tallest column: the cards end level.
        let heights = [&traffic, &speed, &bandwidth]
            .map(|column| column.bounds.bottom().0 - column.bounds.top().0);
        assert!(
            heights
                .iter()
                .all(|height| (height - heights[0]).abs() <= 0.5),
            "{width} px: column heights {heights:?}"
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
        inside("label:编辑总流量上限", (t_left, t_right));
        inside("label:本轮累计有效流量", (t_left, t_right));
        inside("label:总流量上限值", (t_left, t_right));
        inside("label:编辑带宽上限", (b_left, b_right));
        inside("label:实际吞吐", (b_left, b_right));
        inside("label:带宽上限值", (b_left, b_right));
        // The limit never drops to a line of its own: it shares the title's
        // line at every width.
        for (title, limit) in [
            ("text:总流量", "label:总流量上限值"),
            ("text:带宽", "label:带宽上限值"),
        ] {
            let (title, limit) = (layout(title), layout(limit));
            assert!(
                limit.bounds.top().0 < title.bounds.bottom().0
                    && limit.bounds.bottom().0 > title.bounds.top().0,
                "{width} px: {limit:?} is not on the title's line {title:?}"
            );
        }
        // The three titles are set in one size: one line height.
        let title_heights = ["text:总流量", "text:平均速度", "text:带宽"].map(|title| {
            let bounds = layout(title).bounds;
            bounds.bottom().0 - bounds.top().0
        });
        assert!(
            title_heights
                .iter()
                .all(|height| (height - title_heights[0]).abs() <= 0.5),
            "{width} px: title heights {title_heights:?}"
        );
    }
}

/// The round control is twice its former size, alone on its row and centered.
#[test]
fn control_button_is_large_and_centered_on_its_own_row() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.set_viewport(Size::new(px(360.0), px(800.0))).unwrap();
    app.wait(Duration::from_millis(150)).unwrap();

    let control = app.screen().layout(START).unwrap().unwrap();
    let (left, right) = (control.bounds.left().0, control.bounds.right().0);
    assert!(
        ((right - left) - 144.0).abs() <= 1.0,
        "the control is {} pt wide",
        right - left
    );
    assert!(
        (left - (360.0 - right)).abs() <= 1.0,
        "the control is off center: {left} pt left, {} pt right",
        360.0 - right
    );
    // 保存 and 重置 sit below it, not beside it.
    for below in ["text:保存", "text:重置"] {
        let part = app.screen().layout(below).unwrap().unwrap();
        assert!(
            part.bounds.top().0 >= control.bounds.bottom().0,
            "{below} shares the control's row"
        );
    }
}

/// Every edit is answered by a toast at the top; two stay, a third makes the
/// oldest one leave, they go by themselves, and the page under them still
/// takes clicks.
#[test]
fn toasts_keep_two_let_the_oldest_go_and_do_not_block_the_page() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.set_viewport(Size::new(px(360.0), px(800.0))).unwrap();
    app.wait(Duration::from_millis(150)).unwrap();

    // Two edits, two toasts.
    app.press("label:保持后台运行").unwrap();
    app.wait_for("text:保持后台运行已更新").unwrap();
    app.press("label:测速地址").unwrap();
    app.press("label:Cachefly").unwrap();
    app.wait_for("text:测速地址已更新").unwrap();
    // A third: the oldest one fades out, the other two stay.
    app.press("label:保持后台运行").unwrap();
    app.wait(Duration::from_millis(700)).unwrap();
    assert_eq!(app.screen().count("text:保持后台运行已更新").unwrap(), 1);
    assert!(app.shows("测速地址已更新"));

    // Each toast is a wide card centered at the very top, over the top bar
    // (so it never covers the address controls below it), never a sliver
    // squeezed by the stack's absolutely placed items.
    let card = app
        .screen()
        .layout("label:测速地址已更新")
        .unwrap()
        .unwrap();
    let (left, right) = (card.bounds.left().0, card.bounds.right().0);
    assert!(
        right - left > 240.0,
        "the toast is {} pt wide at 360 px",
        right - left
    );
    assert!(
        (left - (360.0 - right)).abs() <= 1.0,
        "the toast is off center: {left} pt left, {} pt right",
        360.0 - right
    );
    assert!(
        (card.bounds.top().0 - 12.0).abs() <= 1.0,
        "the toast starts at {} instead of 12 pt from the top",
        card.bounds.top().0
    );
    // A control under the overlay but beside the toasts still takes a press.
    app.press("label:编辑带宽上限").unwrap();
    app.wait_for("text:带宽上限").unwrap();
    app.press("text:取消").unwrap();
    app.wait_for_gone("text:取消", Duration::from_secs(2))
        .unwrap();

    // Five seconds each, then they are gone on their own.
    for toast in ["text:保持后台运行已更新", "text:测速地址已更新"] {
        app.wait_for_gone(toast, Duration::from_secs(7)).unwrap();
    }
    assert!(app.shows("关于"));
}

/// Drags the thread slider to its lowest stop, checks the preview while the
/// finger is down, releases, and waits for the confirmation to ask about 1.
fn drag_threads_to_1_and_release(app: &mut TestApp) {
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
    app.wait_for("text:线程数将调整为 1，确定生效？").unwrap();
    app.wait_for("text:1 线程（待确认）").unwrap();
}

fn wait_for_threads(app: &mut TestApp, text: &str) {
    app.wait_for_gone("text:线程数将调整为 1，确定生效？", Duration::from_secs(2))
        .unwrap();
    app.wait_for(text).unwrap();
}

/// Dragging only previews the thread count; releasing asks for confirmation,
/// and only "确定" applies it. Everything else just closes the dialog.
#[test]
fn thread_slider_previews_then_confirms_before_applying() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.set_viewport(Size::new(px(800.0), px(1000.0))).unwrap();
    app.wait_for("text:8 线程").unwrap();

    // While the question is up the slider shows the target, not 8, and the
    // mask keeps the slider under it from being dragged again.
    drag_threads_to_1_and_release(&mut app);
    let error = app.press("label:并发线程数").unwrap_err();
    assert!(error.contains("covered"), "{error}");

    // 取消 keeps 8; the slider goes back to it; nothing was announced.
    app.press("text:取消").unwrap();
    wait_for_threads(&mut app, "text:8 线程");
    assert!(!app.shows("线程数已更新"));

    // So do Escape, the backdrop and the system back key.
    drag_threads_to_1_and_release(&mut app);
    app.press_key("escape").unwrap();
    wait_for_threads(&mut app, "text:8 线程");

    drag_threads_to_1_and_release(&mut app);
    let backdrop = backdrop_view(&app, 800.0, 1000.0);
    app.press_at(&backdrop, point(px(400.0), px(900.0)))
        .unwrap();
    wait_for_threads(&mut app, "text:8 线程");

    drag_threads_to_1_and_release(&mut app);
    app.back().unwrap();
    wait_for_threads(&mut app, "text:8 线程");
    assert!(!app.shows("线程数已更新"));

    // 确定 applies it: the toast follows and the slider stays at 1.
    drag_threads_to_1_and_release(&mut app);
    app.press("text:确定").unwrap();
    app.wait_for("text:线程数已更新").unwrap();
    wait_for_threads(&mut app, "text:1 线程");
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(
        app.screen()
            .texts()
            .iter()
            .all(|text| !text.contains("待确认") && !text.contains("拖动中")),
        "the confirmation outlived the release"
    );

    // A drag that ends on the current value asks nothing and changes nothing.
    app.drag(
        "label:并发线程数",
        point(px(2.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(
        app.shows("1 线程"),
        "the unchanged drag changed something: {:?}",
        app.screen().texts()
    );
    assert!(!app.shows("线程数将调整为 1，确定生效？"));
    assert!(!app.shows("调整线程数"));
}

/// While an input has the focus, a press on another control reaches that
/// control in the same press: a unit button switches the unit with the dialog
/// open, and "确定" commits the draft and closes it, with no blur in between.
#[test]
fn controls_respond_in_the_same_press_while_an_input_has_the_focus() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.set_viewport(Size::new(px(360.0), px(800.0))).unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    let number = "label:总流量数值";

    app.press("label:编辑总流量上限").unwrap();
    app.wait_for("text:确定").unwrap();
    app.type_text(number, "5").unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    // The unit button takes the press; the dialog stays and the draft stays.
    app.press("label:总流量单位GB").unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    assert!(
        app.shows("确定"),
        "the unit button closed the dialog: {:?}",
        app.screen().texts()
    );
    assert_eq!(app.screen().input_text(number).unwrap(), Some("5"));
    // "确定" in the same flow: the value applies with the unit chosen.
    app.press("text:确定").unwrap();
    app.wait_for("text:总流量上限已更新").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
    wait_for_texts_containing(&mut app, "/5GB", 1);

    // A bad draft is refused in place: the control's press is not swallowed
    // either, the error shows and the limit is unchanged.
    app.press("label:编辑总流量上限").unwrap();
    app.wait_for("text:确定").unwrap();
    assert_eq!(app.screen().input_text(number).unwrap(), Some("5"));
    app.clear(number).unwrap();
    app.type_text(number, "abc").unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    app.press("text:确定").unwrap();
    app.wait_for("text:请输入最多两位小数的正数").unwrap();
    assert!(app.shows("确定"), "a bad value closed the dialog");
    wait_for_texts_containing(&mut app, "/5GB", 1);
    app.press("text:取消").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
}

/// With the software keyboard up, the dialog keeps its buttons above the
/// keyboard, so the one press that commits the draft can reach "确定".
#[test]
fn the_dialog_keeps_its_buttons_above_the_keyboard() {
    let mut app = start_app();
    wait_loaded(&mut app);
    app.set_viewport(Size::new(px(390.0), px(844.0))).unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    app.press("label:编辑总流量上限").unwrap();
    app.wait_for("text:确定").unwrap();
    // As tall as a phone's keyboard; the dialog lifts by it.
    app.set_environment("setKeyboardHeight(336)", |environment| {
        environment.keyboard_height = px(336.0);
    })
    .unwrap();
    app.wait(Duration::from_millis(150)).unwrap();
    let keyboard_top = 844.0 - 336.0;
    for selector in ["label:总流量数值", "text:取消", "text:确定"] {
        let bounds = app.screen().layout(selector).unwrap().unwrap().bounds;
        let bottom = bounds.origin.y.0 + bounds.size.height.0;
        assert!(
            bottom <= keyboard_top + 0.5,
            "{selector} sits under the keyboard: bottom {bottom} > {keyboard_top}"
        );
    }
    // The press still lands on "确定".
    app.press("text:确定").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
}
