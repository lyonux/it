use std::{
    cell::{Cell, RefCell},
    future::Future,
    rc::Rc,
    time::Duration,
};

use futures_channel::mpsc::{Sender, channel};
use futures_util::StreamExt;
use nsh_base::alert_dialog;
use nsh_core::prelude::*;
use web_time::Instant;

use crate::{
    core::{
        config::AppConfig,
        engine::{Engine, EngineSnapshot, compress_off_thread},
        records::SpeedRecord,
        speed::SPEED_SAMPLE_INTERVAL,
        state::RunStatus,
    },
    platform::{
        lifecycle::{LifecycleEvent, install_web_lifecycle},
        storage,
    },
    ui::{
        network_panel::{LimitKind, format_record_time},
        sidebar::Feature,
        toasts::{ToastHub, ToastKind},
    },
};

/// 进入后台或被系统冻结而暂停时的提示。
const BACKGROUND_PAUSE_NOTICE: &str = "已进入后台，测速已暂停；返回后请主动继续";
const FROZEN_PAUSE_NOTICE: &str = "受系统后台限制，测速已暂停；已保留有效测速数据";

/// 保存成功后，保存按钮显示成功态的时长；只表示一下，不等同于提示的停留。
const SAVED_FLASH: Duration = Duration::from_millis(128);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionKind {
    Address,
    Record,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DialogState {
    #[default]
    None,
    About,
    AddressManager,
    AddAddress,
    Selection(SelectionKind),
    EditLimit(LimitKind),
    /// 并发线程滑块松开后等待确认的目标值；关闭即放弃，滑块回到当前值。
    ConfirmThreads(u32),
}

#[derive(Clone)]
struct LatestConfigWriter {
    pending: Rc<RefCell<Option<AppConfig>>>,
    wake: Rc<RefCell<Sender<()>>>,
}

impl LatestConfigWriter {
    fn write(&self, config: AppConfig) -> Result<(), String> {
        *self.pending.borrow_mut() = Some(config);
        if let Err(error) = self.wake.borrow_mut().try_send(())
            && error.is_disconnected()
        {
            return Err("配置保存任务已停止".to_owned());
        }
        // A wake already queued makes the writer read the slot's latest config.
        Ok(())
    }
}

#[derive(Clone)]
pub struct AppController {
    pub config: Signal<AppConfig>,
    pub snapshot: Signal<EngineSnapshot>,
    pub records: Signal<Vec<SpeedRecord>>,
    pub history: Signal<Option<SpeedRecord>>,
    /// 当前显示的功能页面；顶栏显示它的名称。
    pub feature: Signal<Feature>,
    /// 左侧导航抽屉是否展开。
    pub drawer_open: Signal<bool>,
    pub dialog: Signal<DialogState>,
    pub toasts: ToastHub,
    pub saving_record: Signal<bool>,
    /// 保存成功后短暂为真：保存按钮在这段时间里显示“已保存”。
    pub saved_flash: Signal<bool>,
    pub deleting_record: Signal<bool>,
    pub resetting: Signal<bool>,
    pub loaded: Signal<bool>,
    /// 拖动并发线程滑块时的预览值；松开后交给确认弹窗，确定才写入正式配置。
    pub thread_preview: Signal<Option<u32>>,
    engine: Engine,
    /// The application's owner: engine workers and the storage flows started
    /// from a control belong to it, not to the panel the control sits in, so
    /// they outlive that panel (the history view replaces it).
    owner: Owner,
    config_writer: LatestConfigWriter,
    /// 一个后台压缩任务在途时为真：同一时刻只跑一个。
    compressing: Rc<Cell<bool>>,
    saved_flash_timer: Rc<Cell<Option<Spawned<()>>>>,
}

impl AppController {
    pub fn new() -> Result<Self, String> {
        let config = AppConfig::default();
        let owner = Owner::current();
        let engine = Engine::new(config.clone())?;
        let (wake_sender, mut wake_receiver) = channel::<()>(1);
        let pending_config = Rc::new(RefCell::new(None));
        let config_writer = LatestConfigWriter {
            pending: Rc::clone(&pending_config),
            wake: Rc::new(RefCell::new(wake_sender)),
        };
        let controller = Self {
            config: signal(config),
            snapshot: signal(engine.snapshot()),
            records: signal(Vec::new()),
            history: signal(None),
            feature: signal(Feature::NetworkPanel),
            drawer_open: signal(false),
            dialog: signal(DialogState::None),
            toasts: ToastHub::new(),
            saving_record: signal(false),
            saved_flash: signal(false),
            deleting_record: signal(false),
            resetting: signal(false),
            loaded: signal(false),
            thread_preview: signal(None),
            engine,
            owner,
            config_writer,
            compressing: Rc::new(Cell::new(false)),
            saved_flash_timer: Rc::new(Cell::new(None)),
        };

        {
            let controller = controller.clone();
            spawn(async move {
                while wake_receiver.next().await.is_some() {
                    loop {
                        let config = pending_config.borrow_mut().take();
                        let Some(config) = config else {
                            break;
                        };
                        if let Err(error) = storage::save_config(&config).await {
                            controller.notify(ToastKind::Error, format!("配置未能保存：{error}"));
                        }
                    }
                }
            });
        }
        {
            let controller = controller.clone();
            spawn(async move {
                match storage::load_config().await {
                    Ok(Some((config, warnings))) => {
                        match controller.engine.update_config(config.clone()) {
                            Ok(()) => controller.config.set(config),
                            Err(error) => controller.notify(
                                ToastKind::Error,
                                format!("配置读取失败，当前使用默认配置：{error}"),
                            ),
                        }
                        if !warnings.is_empty() {
                            controller.notify(ToastKind::Info, warnings.join("；"));
                        }
                    }
                    Ok(None) => {}
                    Err(error) => controller.notify(
                        ToastKind::Error,
                        format!("配置读取失败，当前使用默认配置：{error}"),
                    ),
                }
                match storage::load_records().await {
                    Ok(loaded) => {
                        controller.records.set(loaded.records);
                        if !loaded.warnings.is_empty() {
                            controller.notify(ToastKind::Info, loaded.warnings.join("；"));
                        }
                    }
                    Err(error) => {
                        controller.notify(ToastKind::Error, format!("测速记录读取失败：{error}"));
                    }
                }
                controller.snapshot.set(controller.engine.snapshot());
                controller.loaded.set(true);
            });
        }

        let last_tick = Rc::new(Cell::new(Instant::now()));
        let lifecycle_error = Rc::new(RefCell::new(None::<String>));
        {
            let controller = controller.clone();
            let lifecycle_error = Rc::clone(&lifecycle_error);
            set_interval(SPEED_SAMPLE_INTERVAL, move || {
                let now = Instant::now();
                let gap = now
                    .checked_duration_since(last_tick.get())
                    .unwrap_or_default();
                if gap > Duration::from_secs(10)
                    && controller.snapshot.get().status == RunStatus::Running
                {
                    // 系统冻结期间无法执行代码；从最后一次有效刷新点停止计时。
                    controller.engine.pause_at(last_tick.get());
                    controller.notify(ToastKind::Info, FROZEN_PAUSE_NOTICE);
                }
                last_tick.set(now);
                if let Some(error) = lifecycle_error.borrow_mut().take() {
                    controller.notify(ToastKind::Error, error);
                }
                controller.engine.sample();
                controller.engine.reap_terminal();
                controller.compress_if_needed();
                controller.snapshot.set(controller.engine.snapshot());
            });
        }

        {
            let (lifecycle_sender, mut lifecycle_receiver) = channel::<LifecycleEvent>(16);
            let lifecycle_sender = Rc::new(RefCell::new(lifecycle_sender));
            let lifecycle_controller = controller.clone();
            spawn(async move {
                while let Some(event) = lifecycle_receiver.next().await {
                    match event {
                        LifecycleEvent::Background => {
                            if !lifecycle_controller.config.get().keep_background
                                && lifecycle_controller.snapshot.get().status == RunStatus::Running
                            {
                                lifecycle_controller.engine.pause();
                                lifecycle_controller
                                    .snapshot
                                    .set(lifecycle_controller.engine.snapshot());
                                lifecycle_controller
                                    .notify(ToastKind::Info, BACKGROUND_PAUSE_NOTICE);
                            }
                        }
                        LifecycleEvent::Frozen => {
                            if lifecycle_controller.snapshot.get().status == RunStatus::Running {
                                lifecycle_controller.engine.pause();
                                lifecycle_controller
                                    .snapshot
                                    .set(lifecycle_controller.engine.snapshot());
                                lifecycle_controller.notify(ToastKind::Info, FROZEN_PAUSE_NOTICE);
                            }
                        }
                        LifecycleEvent::Foreground => lifecycle_controller.refresh(),
                    }
                }
            });
            // The DOM callbacks run outside NSH's reactive runtime: they
            // only queue a plain event, never touch a signal or the engine.
            let callback_error = Rc::clone(&lifecycle_error);
            match install_web_lifecycle(move |event| {
                if let Err(error) = lifecycle_sender.borrow_mut().try_send(event) {
                    let message = format!("页面生命周期事件处理失败：{error}");
                    log::error!("{message}");
                    *callback_error.borrow_mut() = Some(message);
                }
            }) {
                Ok(Some(uninstall)) => cleanup(move || drop(uninstall)),
                Ok(None) => {}
                Err(error) => {
                    log::error!("页面生命周期监听安装失败：{error}");
                    controller.notify(
                        ToastKind::Error,
                        format!("页面生命周期监听安装失败：{error}"),
                    );
                }
            }
        }

        {
            let engine = controller.engine.clone();
            cleanup(move || engine.shutdown());
        }

        Ok(controller)
    }

    pub fn refresh(&self) {
        self.snapshot.set(self.engine.snapshot());
    }

    /// 一条顶部提示；所有操作反馈都走这里。
    pub fn notify(&self, kind: ToastKind, text: impl Into<String>) {
        self.toasts.notify(kind, text);
    }

    /// 切到功能 `feature` 的页面并收起抽屉；点当前功能也一样收起。
    pub fn select_feature(&self, feature: Feature) {
        self.feature.set(feature);
        self.drawer_open.set(false);
    }

    pub fn update_config(&self, update: impl FnOnce(&mut AppConfig)) -> Result<(), String> {
        let mut config = self.config.get();
        update(&mut config);
        self.owner
            .run(|| self.engine.update_config(config.clone()))?;
        self.config.set(config.clone());
        self.persist_config(config);
        self.refresh();
        Ok(())
    }

    /// 一次配置编辑：成功提示“{对象}已更新”，失败只提示原因。
    pub fn edit_config(
        &self,
        object: &str,
        update: impl FnOnce(&mut AppConfig),
    ) -> Result<(), String> {
        match self.update_config(update) {
            Ok(()) => {
                self.notify(ToastKind::Success, format!("{object}已更新"));
                Ok(())
            }
            Err(error) => {
                self.notify(ToastKind::Error, error.clone());
                Err(error)
            }
        }
    }

    /// 确认把并发线程数改为 `threads`：只有点「确定」才走到这里。成败都以顶部提示
    /// 反馈，弹窗随即关闭；失败时配置仍是原值，滑块回去。
    pub fn confirm_threads(&self, threads: u32) {
        self.edit_config("线程数", |config| config.threads = threads)
            .ok();
        self.dialog.set(DialogState::None);
    }

    pub fn start_or_pause(&self) {
        if self.snapshot.get().status == RunStatus::Running {
            // 磁盘保存或删除不得阻塞紧急暂停。
            self.engine.pause();
        } else if self.loaded.get() {
            match self.owner.run(|| self.engine.start(self.config.get())) {
                Ok(()) => {}
                Err(error) => self.notify(ToastKind::Error, error),
            }
        }
        self.refresh();
    }

    /// 原始采样点超过阈值时发起一次后台压缩；任务回来时曲线已被重置或
    /// 已被保存时的同步压缩收走的话，结果由采样器丢弃。
    fn compress_if_needed(&self) {
        if self.compressing.get() {
            return;
        }
        let Some(input) = self.engine.compression_input() else {
            return;
        };
        self.compressing.set(true);
        let controller = self.clone();
        self.spawn_owned(async move {
            if let Some(result) = compress_off_thread(input).await
                && controller.engine.apply_compressed(result)
            {
                controller.refresh();
            }
            controller.compressing.set(false);
        });
    }

    pub fn save_current(&self) {
        if self.saving_record.get() {
            return;
        }
        let snapshot = self.engine.snapshot_for_save();
        if snapshot.stats.bytes == 0 || snapshot.stats.active_ms == 0 {
            return;
        }
        let record = SpeedRecord::new(
            nsh_core::time::unix_ms() as i64,
            snapshot.config,
            snapshot.stats,
            snapshot.status,
            snapshot.speed.samples.to_vec(),
            snapshot.speed.envelope.to_vec(),
        );
        if !record.is_readable() {
            self.notify(
                ToastKind::Info,
                "首个有效采样尚未形成，请稍后保存；当前测速不受影响",
            );
            return;
        }
        self.saving_record.set(true);
        self.refresh();
        let controller = self.clone();
        self.spawn_owned(async move {
            match storage::save_record(&record).await {
                Ok(()) => {
                    controller.records.update(|records| {
                        records.insert(0, record.clone());
                        records.sort_by(|left, right| {
                            right.saved_at_unix_ms.cmp(&left.saved_at_unix_ms)
                        });
                    });
                    controller.saved_flash.set(true);
                    let flash = controller.clone();
                    if let Some(previous) = controller.saved_flash_timer.take() {
                        previous.cancel();
                    }
                    let timer = controller
                        .owner
                        .run(|| set_timeout(SAVED_FLASH, move || flash.saved_flash.set(false)));
                    controller.saved_flash_timer.set(Some(timer));
                    controller.notify(
                        ToastKind::Success,
                        format!("已保存测速记录 {}", format_record_time(&record)),
                    );
                }
                Err(error) => controller.notify(
                    ToastKind::Error,
                    format!("保存失败，当前测速数据仍保留：{error}"),
                ),
            }
            controller.saving_record.set(false);
        });
    }

    /// 删除正在查看的记录。删掉后优先切换到下一条记录；没有下一条就切换到
    /// 最后一条；记录列表空了就回到测速界面。
    pub fn confirm_delete_record(&self, record: SpeedRecord) {
        if self.deleting_record.get() {
            return;
        }
        let index = self
            .records
            .get()
            .iter()
            .position(|item| item.id == record.id);
        self.deleting_record.set(true);
        let controller = self.clone();
        self.spawn_owned(async move {
            let answer = alert_dialog()
                .title("删除这条测速记录？")
                .description("仅删除所选历史记录，不影响当前测速和未保存数据。")
                .cancel("cancel", "取消")
                .destructive("delete", "删除")
                .show()
                .await;
            if matches!(answer, Ok(result) if result.action.as_deref() == Some("delete")) {
                match storage::delete_record(&record.id).await {
                    Ok(()) => {
                        let viewing = controller
                            .history
                            .get()
                            .is_some_and(|item| item.id == record.id);
                        controller
                            .records
                            .update(|records| records.retain(|item| item.id != record.id));
                        if viewing {
                            let records = controller.records.get();
                            controller.history.set(
                                index
                                    .and_then(|index| records.get(index))
                                    .or_else(|| records.last())
                                    .cloned(),
                            );
                        }
                        controller.notify(
                            ToastKind::Success,
                            format!("测速记录 {} 已删除", format_record_time(&record)),
                        );
                    }
                    Err(error) => {
                        controller.notify(ToastKind::Error, format!("删除失败：{error}"));
                    }
                }
            }
            controller.deleting_record.set(false);
        });
    }

    pub fn confirm_delete_all_records(&self) {
        if self.deleting_record.get() || self.records.get().is_empty() {
            return;
        }
        self.deleting_record.set(true);
        let controller = self.clone();
        self.spawn_owned(async move {
            let count = controller.records.get().len();
            let answer = alert_dialog()
                .title("删除所有测速记录？")
                .description(format!(
                    "将删除全部 {count} 条已保存记录，不影响当前测速和未保存数据。"
                ))
                .cancel("cancel", "取消")
                .destructive("delete_all", "删除全部")
                .show()
                .await;
            if matches!(answer, Ok(result) if result.action.as_deref() == Some("delete_all")) {
                match storage::delete_all_records().await {
                    Ok(()) => {
                        controller.records.set(Vec::new());
                        controller.history.set(None);
                        controller.notify(ToastKind::Success, "所有记录已清空");
                    }
                    Err(error) => {
                        controller.notify(ToastKind::Error, format!("删除失败：{error}"));
                    }
                }
            }
            controller.deleting_record.set(false);
        });
    }

    pub fn confirm_reset(&self) {
        if self.resetting.get() {
            return;
        }
        self.resetting.set(true);
        let controller = self.clone();
        self.spawn_owned(async move {
            let answer = alert_dialog()
                .title("重置当前网络面板？")
                .description(
                    "将停止当前测速并清空未保存的页面数据；自定义地址和已保存记录不会删除。",
                )
                .cancel("cancel", "取消")
                .destructive("reset", "确认重置")
                .show()
                .await;
            if matches!(answer, Ok(result) if result.action.as_deref() == Some("reset")) {
                let config = controller.config.get().reset_preserving_addresses();
                controller.engine.reset(config.clone());
                controller.config.set(config.clone());
                controller.thread_preview.set(None);
                controller.persist_config(config);
                controller.history.set(None);
                controller.refresh();
                controller.notify(
                    ToastKind::Success,
                    "当前页面已重置，历史记录与自定义地址已保留",
                );
            }
            controller.resetting.set(false);
        });
    }

    pub fn add_address(&self, name: String, url: String) {
        let mut config = self.config.get();
        match config.add_address(&name, &url) {
            Ok(address) => match self.update_config(|target| *target = config) {
                Ok(()) => {
                    self.dialog.set(DialogState::None);
                    self.notify(
                        ToastKind::Success,
                        format!("已添加测速地址“{}”", address.name),
                    );
                }
                Err(error) => self.notify(ToastKind::Error, error),
            },
            Err(error) => self.notify(ToastKind::Error, error),
        }
    }

    pub fn delete_address(&self, id: String) {
        let mut config = self.config.get();
        match config.delete_custom_address(&id) {
            Ok(address) => match self.update_config(|target| *target = config) {
                Ok(()) => self.notify(
                    ToastKind::Success,
                    format!("已删除测速地址“{}”", address.name),
                ),
                Err(error) => self.notify(ToastKind::Error, error),
            },
            Err(error) => self.notify(ToastKind::Error, error),
        }
    }

    /// Starts a flow under the application's owner rather than the view whose
    /// control asked for it, so it finishes whichever view shows meanwhile.
    fn spawn_owned<T: 'static>(&self, future: impl Future<Output = T> + 'static) {
        drop(self.owner.run(|| spawn(future)));
    }

    fn persist_config(&self, config: AppConfig) {
        if let Err(error) = self.config_writer.write(config) {
            self.notify(ToastKind::Error, format!("配置未能保存：{error}"));
        }
    }
}
