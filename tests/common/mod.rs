#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

use std::{
    ops::{Deref, DerefMut},
    path::Path,
    time::{Duration, SystemTime},
};

use nsh_engine::{EngineConfig, Root};
use nsh_testing::{DialogAnswer, Headless};

/// The round control is an icon button: tests name it by its accessibility
/// label, which tells the action a press performs.
pub const START: &str = "label:开始测速";
pub const PAUSE: &str = "label:暂停测速";
pub const RESUME: &str = "label:继续测速";

/// A headless IT app with a private data directory of its own, so config and
/// records go through the real store, as on a device.
pub struct TestApp {
    // Dropped first: the app closes before its directory is removed.
    app: Headless,
    _dir: tempfile::TempDir,
}

impl TestApp {
    pub fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            app: start_app_in(dir.path()),
            _dir: dir,
        }
    }
}

impl Deref for TestApp {
    type Target = Headless;

    fn deref(&self) -> &Headless {
        &self.app
    }
}

impl DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut Headless {
        &mut self.app
    }
}

/// Starts the app keeping its data in `data_dir`. An engine made for a test
/// keeps nothing on disk unless its config names a directory.
pub fn start_app_in(data_dir: &Path) -> Headless {
    Headless::start(EngineConfig {
        data_dir: Some(data_dir.to_path_buf()),
        ..EngineConfig::new(Root::of::<infra_tool::App>())
    })
    .unwrap()
}

/// Starts the app keeping its data in `data_dir`, on a clock only the test's
/// steps move (`pause_clock`, `run_for`): its timers can be read to the
/// millisecond, and what shows for 128 ms cannot be missed.
pub fn start_app_paused_in(data_dir: &Path) -> Headless {
    let mut app = Headless::start(EngineConfig {
        data_dir: Some(data_dir.to_path_buf()),
        clock: nsh_engine::Clock::manual(SystemTime::now()),
        ..EngineConfig::new(Root::of::<infra_tool::App>())
    })
    .unwrap();
    app.pause_clock().unwrap();
    app
}

/// Starts the app without any private directory, as on a host that offers no
/// storage: every save must then fail where the user sees it.
pub fn start_app_without_storage() -> Headless {
    Headless::start(EngineConfig::new(Root::of::<infra_tool::App>())).unwrap()
}

/// What a native dialog says: title, message and the buttons, in order.
pub type Dialog = (Option<String>, Option<String>, Vec<String>);

/// Waits for the native dialog the last step left pending
/// (`Headless::answer_dialogs_myself`), which never shows in the view tree.
pub fn wait_for_dialog(app: &mut Headless) -> Dialog {
    for _ in 0..100 {
        if let Some(dialog) = app.pending_dialog() {
            return (
                dialog.title.clone(),
                dialog.message.clone(),
                dialog
                    .buttons
                    .iter()
                    .map(|button| button.text.clone())
                    .collect(),
            );
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!("no dialog was shown; on screen: {:?}", app.screen().texts());
}

/// Answers the pending dialog by pressing its button `text`.
pub fn answer_dialog(app: &mut Headless, text: &str) {
    app.answer_dialog(DialogAnswer::Press(text.to_owned()))
        .unwrap();
}

/// Waits until the view matching `selector` is enabled.
pub fn wait_enabled(app: &mut Headless, selector: &str) {
    for _ in 0..100 {
        if app.screen().enabled(selector).unwrap_or(false) {
            return;
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "{selector} stayed disabled; on screen: {:?}",
        app.screen().texts()
    );
}

/// Waits until exactly `count` texts on screen equal `text`.
pub fn wait_for_count(app: &mut Headless, selector: &str, count: usize) {
    for _ in 0..100 {
        if app.screen().count(selector).unwrap_or(0) == count {
            return;
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "{selector} is not shown {count} times; on screen: {:?}",
        app.screen().texts()
    );
}

/// Waits until exactly `count` texts on screen contain `part`.
pub fn wait_for_texts_containing(app: &mut Headless, part: &str, count: usize) {
    for _ in 0..100 {
        let found = app
            .screen()
            .texts()
            .into_iter()
            .filter(|text| text.contains(part))
            .count();
        if found == count {
            return;
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "{part:?} is not in {count} texts; on screen: {:?}",
        app.screen().texts()
    );
}

/// Waits for a text that starts with `prefix` (a toast names its record) and
/// returns it.
pub fn wait_for_text_starting(app: &mut Headless, prefix: &str) -> String {
    for _ in 0..100 {
        if let Some(text) = app
            .screen()
            .texts()
            .into_iter()
            .find(|text| text.starts_with(prefix))
        {
            return text.to_owned();
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "no text starts with {prefix:?}; on screen: {:?}",
        app.screen().texts()
    );
}

/// Sets a limit through its edit dialog: `edit` opens it, `number` is its
/// value box and `unit` one of its unit buttons. An empty value means no limit.
pub fn set_limit(app: &mut Headless, edit: &str, number: &str, value: &str, unit: &str) {
    app.press(edit).unwrap();
    wait_enabled(app, number);
    app.clear(number).unwrap();
    if !value.is_empty() {
        app.type_text(number, value).unwrap();
    }
    app.press(unit).unwrap();
    // The unit's highlight redraws before the next press is placed.
    app.wait(Duration::from_millis(150)).unwrap();
    app.press("text:确定").unwrap();
    app.wait_for_gone("text:确定", Duration::from_secs(2))
        .unwrap();
}

/// Waits for the first frame, then until the app finished reading its
/// config and records. Without the first frame "gone" would hold at once,
/// before anything was ever shown.
pub fn wait_loaded(app: &mut Headless) {
    app.wait_for(START).unwrap();
    app.wait_for_gone("text:正在读取本地配置与测速记录…", Duration::from_secs(5))
        .unwrap();
}

/// Starts a round and waits for the control to offer pausing.
pub fn start_round(app: &mut Headless) {
    wait_enabled(app, START);
    app.press(START).unwrap();
    app.wait_for(PAUSE).unwrap();
}

/// Pauses the running round and waits for the control to offer resuming.
pub fn pause_round(app: &mut Headless) {
    app.press(PAUSE).unwrap();
    app.wait_for(RESUME).unwrap();
}
