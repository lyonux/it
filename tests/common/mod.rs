#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

use std::{
    ops::{Deref, DerefMut},
    path::Path,
    time::Duration,
};

use nsh_engine::{EngineConfig, Root};
use nsh_testing::{DialogAnswer, Headless};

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
