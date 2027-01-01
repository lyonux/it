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
        engine::{Engine, EngineSnapshot},
        records::SpeedRecord,
        speed::SPEED_SAMPLE_INTERVAL,
        state::RunStatus,
    },
    platform::{
        lifecycle::{LifecycleEvent, install_web_lifecycle},
        storage,
    },
};

/// 进入后台或被系统冻结而暂停时的提示；用户随后主动开始或继续，提示即清除。
const BACKGROUND_PAUSE_NOTICE: &str = "已进入后台，测速已暂停；返回后请主动继续";
const FROZEN_PAUSE_NOTICE: &str = "受系统后台限制，测速已暂停；已保留有效测速数据";

fn is_pause_notice(notice: &str) -> bool {
    matches!(notice, BACKGROUND_PAUSE_NOTICE | FROZEN_PAUSE_NOTICE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionKind {
    Function,
    Address,
    TrafficUnit,
    BandwidthUnit,
    Record,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DialogState {
    #[default]
    None,
    Info(String),
    AddressManager,
    AddAddress,
    Selection(SelectionKind),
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
    pub dialog: Signal<DialogState>,
    pub notice: Signal<Option<String>>,
    pub saving_record: Signal<bool>,
    pub deleting_record: Signal<bool>,
    pub resetting: Signal<bool>,
    pub loaded: Signal<bool>,
    /// 拖动并发线程滑块时的预览值；释放后才写入正式配置。
    pub thread_preview: Signal<Option<u32>>,
    engine: Engine,
    /// The application's owner: engine workers and the storage flows started
    /// from a control belong to it, not to the panel the control sits in, so
    /// they outlive that panel (the history view replaces it).
    owner: Owner,
    config_writer: LatestConfigWriter,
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
            dialog: signal(DialogState::None),
            notice: signal(None),
            saving_record: signal(false),
            deleting_record: signal(false),
            resetting: signal(false),
            loaded: signal(false),
            thread_preview: signal(None),
            engine,
            owner,
            config_writer,
        };

        {
            let notice = controller.notice;
            spawn(async move {
                while wake_receiver.next().await.is_some() {
                    loop {
                        let config = pending_config.borrow_mut().take();
                        let Some(config) = config else {
                            break;
                        };
                        if let Err(error) = storage::save_config(&config).await {
                            notice.set(Some(format!("配置未能保存：{error}")));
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
                            Err(error) => controller
                                .notice
                                .set(Some(format!("配置读取失败，当前使用默认配置：{error}"))),
                        }
                        if !warnings.is_empty() {
                            controller.notice.set(Some(warnings.join("；")));
                        }
                    }
                    Ok(None) => {}
                    Err(error) => controller
                        .notice
                        .set(Some(format!("配置读取失败，当前使用默认配置：{error}"))),
                }
                match storage::load_records().await {
                    Ok(loaded) => {
                        controller.records.set(loaded.records);
                        if !loaded.warnings.is_empty() {
                            controller.notice.set(Some(loaded.warnings.join("；")));
                        }
                    }
                    Err(error) => controller
                        .notice
                        .set(Some(format!("测速记录读取失败：{error}"))),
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
                    controller.notice.set(Some(FROZEN_PAUSE_NOTICE.to_owned()));
                }
                last_tick.set(now);
                if let Some(error) = lifecycle_error.borrow_mut().take() {
                    controller.notice.set(Some(error));
                }
                controller.engine.sample();
                controller.engine.reap_terminal();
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
                                    .notice
                                    .set(Some(BACKGROUND_PAUSE_NOTICE.to_owned()));
                            }
                        }
                        LifecycleEvent::Frozen => {
                            if lifecycle_controller.snapshot.get().status == RunStatus::Running {
                                lifecycle_controller.engine.pause();
                                lifecycle_controller
                                    .snapshot
                                    .set(lifecycle_controller.engine.snapshot());
                                lifecycle_controller
                                    .notice
                                    .set(Some(FROZEN_PAUSE_NOTICE.to_owned()));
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
                    controller
                        .notice
                        .set(Some(format!("页面生命周期监听安装失败：{error}")));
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

    pub fn start_or_pause(&self) {
        if self.snapshot.get().status == RunStatus::Running {
            // 磁盘保存或删除不得阻塞紧急暂停。
            self.engine.pause();
        } else {
            if !self.loaded.get() {
                return;
            }
            match self.owner.run(|| self.engine.start(self.config.get())) {
                Ok(()) => {
                    // 测速已重新开始或继续，后台暂停的提示不再成立。
                    if let Some(notice) = self.notice.get()
                        && is_pause_notice(&notice)
                    {
                        self.notice.set(None);
                    }
                }
                Err(error) => self.notice.set(Some(error)),
            }
        }
        self.refresh();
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
        );
        if !record.is_readable() {
            self.notice.set(Some(
                "首个有效采样尚未形成，请稍后保存；当前测速不受影响".to_owned(),
            ));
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
                    controller
                        .notice
                        .set(Some("测速记录已保存；当前测速未改变".to_owned()));
                }
                Err(error) => controller
                    .notice
                    .set(Some(format!("保存失败，当前测速数据仍保留：{error}"))),
            }
            controller.saving_record.set(false);
        });
    }

    pub fn confirm_delete_record(&self, record: SpeedRecord) {
        if self.deleting_record.get() {
            return;
        }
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
                        controller
                            .records
                            .update(|records| records.retain(|item| item.id != record.id));
                        if controller.history.get().as_ref().map(|item| &item.id)
                            == Some(&record.id)
                        {
                            controller.history.set(None);
                        }
                        controller.notice.set(Some("测速记录已删除".to_owned()));
                    }
                    Err(error) => controller.notice.set(Some(format!("删除失败：{error}"))),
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
                controller.notice.set(Some(
                    "当前页面已重置，历史记录与自定义地址已保留".to_owned(),
                ));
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
                    self.notice
                        .set(Some(format!("已添加测速地址“{}”", address.name)));
                }
                Err(error) => self.notice.set(Some(error)),
            },
            Err(error) => self.notice.set(Some(error)),
        }
    }

    pub fn delete_address(&self, id: String) {
        let mut config = self.config.get();
        match config.delete_custom_address(&id) {
            Ok(address) => match self.update_config(|target| *target = config) {
                Ok(()) => self
                    .notice
                    .set(Some(format!("已删除测速地址“{}”", address.name))),
                Err(error) => self.notice.set(Some(error)),
            },
            Err(error) => self.notice.set(Some(error)),
        }
    }

    /// Starts a flow under the application's owner rather than the view whose
    /// control asked for it, so it finishes whichever view shows meanwhile.
    fn spawn_owned<T: 'static>(&self, future: impl Future<Output = T> + 'static) {
        drop(self.owner.run(|| spawn(future)));
    }

    fn persist_config(&self, config: AppConfig) {
        if let Err(error) = self.config_writer.write(config) {
            self.notice.set(Some(format!("配置未能保存：{error}")));
        }
    }
}
