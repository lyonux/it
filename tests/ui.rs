#![cfg(not(target_arch = "wasm32"))]

use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;

fn start_app() -> Headless {
    Headless::start(EngineConfig::new(Root::of::<infra_tool::App>())).unwrap()
}

#[test]
fn first_launch_shows_required_defaults() {
    let mut app = start_app();
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.wait_for("text:8 线程").unwrap();
    app.wait_for("text:平均速度").unwrap();
    app.wait_for("text:开始").unwrap();
    app.wait_for("text:已保存记录").unwrap();
    assert!(app.shows("text:保持后台运行"));
    assert!(app.shows("text:总流量限制"));
    assert!(app.shows("text:带宽限制"));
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
    assert!(app.shows("text:暂无记录。产生有效测速结果后，可点击“保存”。"));
    assert!(!app.enabled("text:保存").unwrap());
}
