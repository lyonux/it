use std::{cell::Cell, rc::Rc, time::Duration};

use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_util::StreamExt;
use nsh_base::alert_dialog;
use nsh_core::prelude::*;
use web_time::Instant;

use crate::{
    core::{
        config::AppConfig,
        engine::{Engine, EngineSnapshot},
        records::SpeedRecord,
        state::RunStatus,
    },
    platform::{
        lifecycle::{LifecycleEvent, install_web_lifecycle},
        storage,
    },
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DialogState {
    #[default]
    None,
    Info(String),
    AddressManager,
    AddAddress,
}

#[derive(Clone)]
pub struct AppController {
    pub config: Signal<AppConfig>,
    pub snapshot: Signal<EngineSnapshot>,
    pub records: Signal<Vec<SpeedRecord>>,
    pub history: Signal<Option<SpeedRecord>>,
    pub dialog: Signal<DialogState>,
    pub notice: Signal<Option<String>>,
    pub pending: Signal<bool>,
    pub loaded: Signal<bool>,
    engine: Engine,
    config_writer: UnboundedSender<AppConfig>,
}

impl AppController {
    pub fn new() -> Result<Self, String> {
        let config = AppConfig::default();
        let engine = Engine::new(config.clone())?;
        let (config_writer, mut config_receiver) = unbounded::<AppConfig>();
        let controller = Self {
            config: signal(config),
            snapshot: signal(engine.snapshot()),
            records: signal(Vec::new()),
            history: signal(None),
            dialog: signal(DialogState::None),
            notice: signal(None),
            pending: signal(false),
            loaded: signal(false),
            engine,
            config_writer,
        };

        {
            let notice = controller.notice;
            spawn(async move {
                while let Some(config) = config_receiver.next().await {
                    if let Err(error) = storage::save_config(&config).await {
                        notice.set(Some(format!("配置未能保存：{error}")));
                    }
                }
            });
        }
        {
            let controller = controller.clone();
            spawn(async move {
                match storage::load_config().await {
                    Ok(Some((config, warnings))) => {
                        controller.engine.update_config(config.clone());
                        controller.config.set(config);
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
        {
            let controller = controller.clone();
            set_interval(Duration::from_millis(500), move || {
                let now = Instant::now();
                let gap = now
                    .checked_duration_since(last_tick.get())
                    .unwrap_or_default();
                if gap > Duration::from_secs(10)
                    && controller.snapshot.get().status == RunStatus::Running
                {
                    // 系统冻结期间无法执行代码；从最后一次有效刷新点停止计时。
                    controller.engine.pause_at(last_tick.get());
                    controller.notice.set(Some(
                        "受系统后台限制，测速已暂停；已保留有效测速数据".to_owned(),
                    ));
                }
                last_tick.set(now);
                controller.engine.reap_terminal();
                controller.snapshot.set(controller.engine.snapshot());
            });
        }

        {
            let controller = controller.clone();
            if let Some(uninstall) = install_web_lifecycle(move |event| match event {
                LifecycleEvent::Background => {
                    if !controller.config.get().keep_background
                        && controller.snapshot.get().status == RunStatus::Running
                    {
                        controller.engine.pause();
                        controller.snapshot.set(controller.engine.snapshot());
                        controller
                            .notice
                            .set(Some("已进入后台，测速已暂停；返回后请主动继续".to_owned()));
                    }
                }
                LifecycleEvent::Frozen => {
                    if controller.snapshot.get().status == RunStatus::Running {
                        controller.engine.pause();
                        controller.snapshot.set(controller.engine.snapshot());
                        controller.notice.set(Some(
                            "受系统后台限制，测速已暂停；已保留有效测速数据".to_owned(),
                        ));
                    }
                }
                LifecycleEvent::Foreground => {}
            }) {
                cleanup(move || drop(uninstall));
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

    pub fn update_config(&self, update: impl FnOnce(&mut AppConfig)) {
        let mut config = self.config.get();
        update(&mut config);
        self.config.set(config.clone());
        self.engine.update_config(config.clone());
        let _ = self.config_writer.unbounded_send(config);
        self.refresh();
    }

    pub fn start_or_pause(&self) {
        if self.snapshot.get().status == RunStatus::Running {
            // 磁盘保存或删除不得阻塞紧急暂停。
            self.engine.pause();
        } else {
            if !self.loaded.get() || self.pending.get() {
                return;
            }
            if let Err(error) = self.engine.start(self.config.get()) {
                self.notice.set(Some(error));
            }
        }
        self.refresh();
    }

    pub fn save_current(&self) {
        if self.pending.get() {
            return;
        }
        let snapshot = self.engine.snapshot();
        if snapshot.stats.bytes == 0 || snapshot.stats.active_ms == 0 {
            return;
        }
        self.pending.set(true);
        let record = SpeedRecord::new(
            nsh_core::time::unix_ms() as i64,
            snapshot.config,
            snapshot.stats,
            snapshot.status,
        );
        let controller = self.clone();
        spawn(async move {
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
            controller.pending.set(false);
        });
    }

    pub fn confirm_delete_record(&self, record: SpeedRecord) {
        if self.pending.get() {
            return;
        }
        self.pending.set(true);
        let controller = self.clone();
        spawn(async move {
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
            controller.pending.set(false);
        });
    }

    pub fn confirm_reset(&self) {
        if self.pending.get() {
            return;
        }
        self.pending.set(true);
        let controller = self.clone();
        spawn(async move {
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
                let _ = controller.config_writer.unbounded_send(config);
                controller.history.set(None);
                controller.refresh();
                controller.notice.set(Some(
                    "当前页面已重置，历史记录与自定义地址已保留".to_owned(),
                ));
            }
            controller.pending.set(false);
        });
    }

    pub fn add_address(&self, name: String, url: String) {
        let mut config = self.config.get();
        match config.add_address(&name, &url) {
            Ok(address) => {
                self.update_config(|target| *target = config);
                self.dialog.set(DialogState::None);
                self.notice
                    .set(Some(format!("已添加测速地址“{}”", address.name)));
            }
            Err(error) => self.notice.set(Some(error)),
        }
    }

    pub fn delete_address(&self, id: String) {
        let mut config = self.config.get();
        match config.delete_custom_address(&id) {
            Ok(address) => {
                self.update_config(|target| *target = config);
                self.notice
                    .set(Some(format!("已删除测速地址“{}”", address.name)));
            }
            Err(error) => self.notice.set(Some(error)),
        }
    }
}
