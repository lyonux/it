//! 平台生命周期适配。桌面端保持任务；Web 在页面隐藏、离开或回收时按配置处理。

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleEvent {
    Foreground,
    Background,
    Frozen,
}

#[cfg(target_arch = "wasm32")]
pub fn install_web_lifecycle<F>(callback: F) -> Option<Box<dyn FnOnce()>>
where
    F: Fn(LifecycleEvent) + 'static,
{
    use wasm_bindgen::{JsCast, closure::Closure};

    let window = web_sys::window()?;
    let document = window.document()?;
    let callback = std::rc::Rc::new(callback);

    let visibility_callback = {
        let document = document.clone();
        let callback = std::rc::Rc::clone(&callback);
        Closure::<dyn Fn()>::new(move || {
            if document.visibility_state() == web_sys::VisibilityState::Hidden {
                callback(LifecycleEvent::Background);
            } else {
                callback(LifecycleEvent::Foreground);
            }
        })
    };
    document
        .add_event_listener_with_callback(
            "visibilitychange",
            visibility_callback.as_ref().unchecked_ref(),
        )
        .ok()?;

    let pagehide_callback = {
        let callback = std::rc::Rc::clone(&callback);
        Closure::<dyn Fn()>::new(move || callback(LifecycleEvent::Frozen))
    };
    window
        .add_event_listener_with_callback("pagehide", pagehide_callback.as_ref().unchecked_ref())
        .ok()?;

    let pageshow_callback = {
        let callback = std::rc::Rc::clone(&callback);
        Closure::<dyn Fn()>::new(move || callback(LifecycleEvent::Foreground))
    };
    window
        .add_event_listener_with_callback("pageshow", pageshow_callback.as_ref().unchecked_ref())
        .ok()?;

    Some(Box::new(move || {
        let _ = document.remove_event_listener_with_callback(
            "visibilitychange",
            visibility_callback.as_ref().unchecked_ref(),
        );
        let _ = window.remove_event_listener_with_callback(
            "pagehide",
            pagehide_callback.as_ref().unchecked_ref(),
        );
        let _ = window.remove_event_listener_with_callback(
            "pageshow",
            pageshow_callback.as_ref().unchecked_ref(),
        );
    }))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn install_web_lifecycle<F>(_callback: F) -> Option<Box<dyn FnOnce()>>
where
    F: Fn(LifecycleEvent) + 'static,
{
    None
}
