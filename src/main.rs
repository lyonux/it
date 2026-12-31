//! 在本机桌面后端直接运行 IT；移动与 Web 使用 `nsh run --target …`。

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::init();
    let app = infra_tool::registry();
    let assets = asset_directory(&app).expect("copy IT's registered assets");
    platform::set_ui_sets(vec![nsh_base::registry(), app]);
    let theme =
        nsh_base::Theme::from_json(include_str!("../theme.json")).expect("IT's theme is valid");
    let app_id = "cn.lyonux.it";
    platform::run_app(
        platform::AppSource::Rust(
            platform::Root::of::<infra_tool::App>()
                .tokens(theme.into_tokens())
                .app_id(app_id),
        ),
        platform::AppOptions {
            title: "IT".to_owned(),
            asset_base: Some(platform::AssetBase::Directory(assets)),
            app_id: app_id.to_owned(),
            size: (960, 860),
            ..Default::default()
        },
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!(
    "Run this binary on macOS, Windows or Linux; use nsh run for iOS, Android and the web."
);

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn asset_directory(registry: &nsh_core::element::Registry) -> std::io::Result<std::path::PathBuf> {
    let base = std::env::temp_dir().join(format!("infra-tool-assets-{}", std::process::id()));
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let own = concat!("@", env!("CARGO_PKG_NAME"), "/");
    for file in registry.asset_files() {
        let source = file
            .path()
            .strip_prefix(own)
            .expect("IT ships its own crate's files");
        let destination = base.join(file.path());
        std::fs::create_dir_all(
            destination
                .parent()
                .expect("an asset has a parent directory"),
        )?;
        std::fs::copy(assets.join(source), destination)?;
    }
    Ok(base)
}
