//! 平台生命周期适配。桌面端保持任务；Web 在页面隐藏、离开或回收时按配置处理。

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleEvent {
    Foreground,
    Background,
    Frozen,
}

#[cfg(target_arch = "wasm32")]
pub fn install_web_lifecycle<F>(callback: F) -> Result<Option<Box<dyn FnOnce()>>, String>
where
    F: Fn(LifecycleEvent) + 'static,
{
    use wasm_bindgen::{JsCast, closure::Closure};

    let window = web_sys::window().ok_or_else(|| "当前页面没有 Window 对象".to_owned())?;
    let document = window
        .document()
        .ok_or_else(|| "当前页面没有 Document 对象".to_owned())?;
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
        .map_err(|_| "无法注册页面可见性监听".to_owned())?;

    let pagehide_callback = {
        let callback = std::rc::Rc::clone(&callback);
        Closure::<dyn Fn()>::new(move || callback(LifecycleEvent::Frozen))
    };
    if window
        .add_event_listener_with_callback("pagehide", pagehide_callback.as_ref().unchecked_ref())
        .is_err()
    {
        let _ = document.remove_event_listener_with_callback(
            "visibilitychange",
            visibility_callback.as_ref().unchecked_ref(),
        );
        return Err("无法注册页面离开监听".to_owned());
    }

    let pageshow_callback = {
        let callback = std::rc::Rc::clone(&callback);
        Closure::<dyn Fn()>::new(move || callback(LifecycleEvent::Foreground))
    };
    if window
        .add_event_listener_with_callback("pageshow", pageshow_callback.as_ref().unchecked_ref())
        .is_err()
    {
        let _ = document.remove_event_listener_with_callback(
            "visibilitychange",
            visibility_callback.as_ref().unchecked_ref(),
        );
        let _ = window.remove_event_listener_with_callback(
            "pagehide",
            pagehide_callback.as_ref().unchecked_ref(),
        );
        return Err("无法注册页面恢复监听".to_owned());
    }

    Ok(Some(Box::new(move || {
        if document
            .remove_event_listener_with_callback(
                "visibilitychange",
                visibility_callback.as_ref().unchecked_ref(),
            )
            .is_err()
        {
            log::error!("无法移除页面可见性监听");
        }
        if window
            .remove_event_listener_with_callback(
                "pagehide",
                pagehide_callback.as_ref().unchecked_ref(),
            )
            .is_err()
        {
            log::error!("无法移除页面离开监听");
        }
        if window
            .remove_event_listener_with_callback(
                "pageshow",
                pageshow_callback.as_ref().unchecked_ref(),
            )
            .is_err()
        {
            log::error!("无法移除页面恢复监听");
        }
    })))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn install_web_lifecycle<F>(_callback: F) -> Result<Option<Box<dyn FnOnce()>>, String>
where
    F: Fn(LifecycleEvent) + 'static,
{
    Ok(None)
}
