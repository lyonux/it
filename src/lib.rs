mod app;
mod core;
mod platform;
mod ui;

use nsh_core::prelude::*;

pub use app::App;

#[native_module("it/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
    registry.assets(assets!());
}
