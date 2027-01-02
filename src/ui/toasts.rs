//! 顶部 Toast：所有操作反馈都从这里出现。`ToastManager` 管生命周期（进入、
//! 5 秒超时、退出淡出），`ToastStack` 把最新的一条放在最上面、旧的往下排成
//! 一列；整个栈挂在覆盖根视图的 `overlay()` 里，固定在可视区顶部（盖在顶栏上），
//! 不随页面滚动。

use std::{cell::Cell, rc::Rc, time::Duration};

use nsh_base::{
    Anchor, ToastManager, ToastMotion, ToastOptions, ToastStackState, ToastTransitionStatus, theme,
    toast, toast_stack,
};
use nsh_core::prelude::*;

/// 同屏最多显示的条数；多出的最旧一条立即开始退出淡出。
pub const VISIBLE_TOASTS: usize = 2;
/// 一条提示的停留时间。
pub const TOAST_TIMEOUT: Duration = Duration::from_secs(5);
/// 退出过渡的时长，与 `ToastMotion::exit_duration` 一致。
const EXIT_MS: f32 = 200.0;
/// 进入阶段的长短：停留时间从进入结束才开始计，所以它要短。
const ENTER_MS: u64 = 100;
/// 提示栈的宽度；窗口更窄时收窄到窗口减去两侧边距。
const TOAST_WIDTH: f32 = 420.0;
/// 提示与可视区上沿（安全区之下）、左右边缘的间距。
const EDGE: f32 = 12.0;
/// 两条提示之间的距离。
const LIST_GAP: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastMessage {
    pub kind: ToastKind,
    pub text: String,
}

pub type ToastEntry = (u64, ToastMessage, ToastTransitionStatus);

/// 顶部提示的队列与它的显示状态。
#[derive(Clone)]
pub struct ToastHub {
    manager: Stored<ToastManager<u64, ToastMessage>>,
    state: ToastStackState,
    shown: Signal<Vec<ToastEntry>>,
    /// 每条在屏提示量到的高度（按 id）：栈按最高的那条排间距，两条才不重叠。
    heights: Signal<Vec<(u64, f32)>>,
    next_id: Rc<Cell<u64>>,
}

impl ToastHub {
    pub fn new() -> Self {
        let hub = Self {
            manager: stored(ToastManager::<u64, ToastMessage>::new(motion())),
            state: ToastStackState::new(),
            shown: signal(Vec::new()),
            heights: signal(Vec::new()),
            next_id: Rc::new(Cell::new(0)),
        };
        // 推进生命周期；指针停在栈上（展开）时暂停计时。
        let ticker = hub.clone();
        set_interval(Duration::from_millis(50), move || ticker.advance());
        hub
    }

    /// 一条新提示；同屏超过上限时最旧的一条让位。
    pub fn notify(&self, kind: ToastKind, text: impl Into<String>) {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        self.manager.with(|manager| {
            manager.push(
                id,
                ToastMessage {
                    kind,
                    text: text.into(),
                },
                ToastOptions::timeout(Some(TOAST_TIMEOUT)),
                nsh_core::time::now(),
            );
            // `visible` 只是藏起多出的条目；让它们真正退出，才有淡出。
            let leaving = manager
                .iter()
                .filter(|(.., status)| *status != ToastTransitionStatus::Ending)
                .count()
                .saturating_sub(VISIBLE_TOASTS);
            let oldest: Vec<u64> = manager
                .iter()
                .filter(|(.., status)| *status != ToastTransitionStatus::Ending)
                .take(leaving)
                .map(|(id, ..)| *id)
                .collect();
            for id in oldest {
                manager.dismiss(&id, nsh_core::time::now());
            }
        });
        self.sync();
    }

    fn advance(&self) {
        let changed = self.manager.with(|manager| {
            manager
                .advance(nsh_core::time::now(), self.state.is_expanded())
                .changed
        });
        if changed {
            self.sync();
        }
    }

    fn sync(&self) {
        let shown = self.shown;
        let heights = self.heights;
        let visible: Vec<ToastEntry> = self.manager.with(|manager| {
            manager
                .visible(VISIBLE_TOASTS)
                .map(|(id, message, status)| (*id, message.clone(), status))
                .collect()
        });
        heights.update(|all| all.retain(|(id, _)| visible.iter().any(|entry| entry.0 == *id)));
        shown.set(visible);
    }

    /// 固定在可视区顶部的整栈提示；其余区域不拦截页面的点击。
    pub fn render(&self) -> impl IntoElement {
        let shown = self.shown;
        let state = self.state;
        let manager = self.manager;
        let heights = self.heights;
        // Sonner 的动势，只是收起时两条也排成一列：每条往下错开“最高一条
        // 加间距”，不缩小、不互相遮挡。
        let stack_motion = move || {
            let tallest = heights
                .get()
                .iter()
                .map(|(.., height)| *height)
                .fold(0.0, f32::max);
            ToastMotion {
                collapsed_peek: Points(tallest + LIST_GAP),
                collapsed_scale_step: 0.0,
                collapsed_visible: VISIBLE_TOASTS,
                ..ToastMotion::sonner()
            }
        };
        overlay()
            // 覆盖整个根视图：不带 inset 的 overlay 只按内容收缩，
            // 里面的百分比宽度会全部解析成 0。
            .absolute()
            .inset_0()
            .flex_col()
            .items_center()
            // 紧贴可视区上沿、盖在顶栏上：顶栏下就是测速地址的控件，
            // 提示落在那里会把刚编辑完、马上要再点的按钮挡住 5 秒。
            .pt_safe_area_plus(px(EDGE))
            .px(px(EDGE))
            .pointer_events(PointerEvents::BoxNone)
            .child(
                // 宽度是定值：栈里的条目绝对定位，没有固有宽度，
                // 靠内容撑开的容器会把它们压成 0 宽。
                toast_stack()
                    .placement(Anchor::TopCenter)
                    .state(state)
                    .motion(stack_motion)
                    .w(px(TOAST_WIDTH))
                    .max_w(relative(1.0))
                    .child(each(
                        shown,
                        |(id, _, _)| *id,
                        move |item, _| {
                            let manager = manager;
                            let id = item.get().0;
                            let dismiss = move || {
                                manager.with(|manager| {
                                    manager.dismiss(&item.get().0, nsh_core::time::now())
                                });
                            };
                            view()
                                .on_layout(move |frame: &Bounds<Points>| {
                                    let height = frame.size.height.0;
                                    heights.update(|all| {
                                        match all.iter_mut().find(|(seen, _)| *seen == id) {
                                            Some((_, seen)) if (*seen - height).abs() < 0.5 => {}
                                            Some((_, seen)) => *seen = height,
                                            None => all.push((id, height)),
                                        }
                                    });
                                })
                                .child(
                                    toast()
                                        .transition_status(move || item.get().2)
                                        .accessibility_label(move || {
                                            Some(item.get().1.text.clone().into())
                                        })
                                        .on_dismiss_request(dismiss)
                                        .rounded_xl()
                                        .px_4()
                                        .py_3()
                                        .border_1()
                                        .border_color(move || theme().border)
                                        .bg(move || theme().card)
                                        .shadow_lg()
                                        .transition_all()
                                        .duration(EXIT_MS)
                                        .starting_class("opacity-0 translate-y-4")
                                        .ending_class("opacity-0 scale-95")
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_start()
                                                .gap_3()
                                                .child(
                                                    view()
                                                        .size(px(10.0))
                                                        .mt(px(5.0))
                                                        .flex_none()
                                                        .rounded_full()
                                                        .bg(move || match item.get().1.kind {
                                                            ToastKind::Success => theme().primary,
                                                            ToastKind::Error => theme().destructive,
                                                            ToastKind::Info => {
                                                                theme().muted_foreground
                                                            }
                                                        }),
                                                )
                                                .child(
                                                    text(move || item.get().1.text.clone())
                                                        .text_base(),
                                                ),
                                        ),
                                )
                        },
                    )),
            )
    }
}

/// 生命周期的时长：进入 100 ms 后开始计 5 秒，退出淡出 200 ms。
fn motion() -> ToastMotion {
    ToastMotion {
        duration: Duration::from_millis(ENTER_MS),
        ..ToastMotion::sonner()
    }
}
