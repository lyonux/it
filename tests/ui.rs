#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::time::Duration;

use common::TestApp;

fn start_app() -> TestApp {
    TestApp::start()
}

#[test]
fn first_launch_shows_required_defaults() {
    let mut app = start_app();
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.wait_for("text:8 线程").unwrap();
    app.wait_for("text:平均速度").unwrap();
    app.wait_for("text:开始").unwrap();
    app.wait_for("text:已保存记录").unwrap();
    assert!(app.shows("保持后台运行"));
    assert!(app.shows("总流量限制"));
    assert!(app.shows("带宽限制"));
    // An empty store is a normal first launch, not a storage failure.
    app.wait_for_gone("text:正在读取本地配置与测速记录…", Duration::from_secs(5))
        .unwrap();
    let texts = app.screen().texts();
    assert!(texts.iter().all(|text| !text.contains("失败")), "{texts:?}");
}

#[test]
fn it_and_about_show_the_same_information() {
    let mut app = start_app();
    app.wait_for("text:开始").unwrap();
    app.press("text:关于").unwrap();
    app.wait_for("text:作者：lyon").unwrap();
    app.wait_for("text:QQ群：318082789").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for("text:开始").unwrap();
    app.press("label:IT 项目信息").unwrap();
    app.wait_for("text:作者：lyon").unwrap();
    app.press("text:关闭").unwrap();
    app.wait_for("text:开始").unwrap();
}

#[test]
fn custom_address_is_validated_and_added() {
    let mut app = start_app();
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.wait_for_gone("text:正在读取本地配置与测速记录…", Duration::from_secs(5))
        .unwrap();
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
    app.wait_for("text:开始").unwrap();
    assert!(app.shows("暂无记录。产生有效测速结果后，可点击“保存”。"));
    assert!(!app.screen().enabled("text:保存").unwrap());
}
