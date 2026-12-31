use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use futures_util::future::Either;
use nsh_core::prelude::*;
use web_time::Instant;

use crate::{
    core::{
        config::{AppConfig, MAX_THREADS},
        limiter::{READ_CHUNK_BYTES, RateLimiter, Reserve},
        state::{RunStatus, SpeedSession},
        stats::StatsSnapshot,
    },
    platform::http::{HttpBody, HttpClient},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONSECUTIVE_FAILURES: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct EngineSnapshot {
    pub config: AppConfig,
    pub status: RunStatus,
    pub stats: StatsSnapshot,
    pub error: Option<String>,
    pub running_workers: usize,
}

#[derive(Debug)]
struct Shared {
    session: SpeedSession,
    config: AppConfig,
    generation: u64,
    limiter: RateLimiter,
    reserved_bytes: u64,
    consecutive_failures: u32,
    running_workers: usize,
}

impl Shared {
    fn new(config: AppConfig) -> Self {
        let limit = config.bandwidth.as_bits_per_second().ok().flatten();
        Self {
            session: SpeedSession::default(),
            config,
            generation: 0,
            limiter: RateLimiter::new(limit, Instant::now()),
            reserved_bytes: 0,
            consecutive_failures: 0,
            running_workers: 0,
        }
    }
}

#[derive(Clone)]
pub struct Engine {
    shared: Arc<Mutex<Shared>>,
    tasks: std::rc::Rc<std::cell::RefCell<Vec<Spawned<()>>>>,
    client: HttpClient,
}

impl Engine {
    pub fn new(config: AppConfig) -> Result<Self, String> {
        Ok(Self {
            shared: Arc::new(Mutex::new(Shared::new(config))),
            tasks: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            client: HttpClient::new()?,
        })
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        let shared = lock(&self.shared);
        EngineSnapshot {
            config: shared.config.clone(),
            status: shared.session.status,
            stats: shared.session.snapshot(Instant::now()),
            error: shared.session.error.clone(),
            running_workers: shared.running_workers,
        }
    }

    pub fn update_config(&self, config: AppConfig) {
        let mut shared = lock(&self.shared);
        if shared.session.status == RunStatus::Running {
            // 运行中仅后台开关可改；它不改变当前下载参数，但应进入保存时快照。
            shared.config.keep_background = config.keep_background;
        } else {
            shared.config = config;
        }
    }

    pub fn start(&self, config: AppConfig) -> Result<(), String> {
        config.validate()?;
        if config.threads == 0 || config.threads > MAX_THREADS {
            return Err("线程数必须为 1～128 的整数".to_owned());
        }
        if lock(&self.shared).session.status == RunStatus::Running {
            return Ok(());
        }
        // 先取消并释放旧代资源，再创建新限速桶，避免旧 Permit 污染新代额度。
        self.cancel_tasks();
        let now = Instant::now();
        let total_limit = config.total_traffic.as_bytes()?;
        let rate_limit = config.bandwidth.as_bits_per_second()?;
        let generation = {
            let mut shared = lock(&self.shared);
            shared.config = config.clone();
            if total_limit.is_some_and(|limit| shared.session.stats.bytes() >= limit) {
                shared.session.reach_limit(now)?;
                return Err(
                    "本轮累计流量已达到当前上限；可提高上限后继续，或重置后开始新轮".to_owned(),
                );
            }
            shared.generation = shared.generation.wrapping_add(1);
            shared.session.start(now);
            shared.limiter = RateLimiter::new(rate_limit, now);
            shared.reserved_bytes = 0;
            shared.consecutive_failures = 0;
            shared.running_workers = 0;
            shared.generation
        };
        let mut tasks = self.tasks.borrow_mut();
        for worker_id in 0..config.threads {
            let engine = self.clone();
            let completed = self.clone();
            tasks.push(spawn(async move {
                engine.worker(generation, worker_id).await;
                let mut shared = lock(&completed.shared);
                if generation == shared.generation {
                    shared.running_workers = shared.running_workers.saturating_sub(1);
                }
            }));
        }
        drop(tasks);
        lock(&self.shared).running_workers = config.threads as usize;
        Ok(())
    }

    pub fn pause(&self) {
        self.pause_at(Instant::now());
    }

    pub fn pause_at(&self, stopped_at: Instant) {
        let mut shared = lock(&self.shared);
        shared.generation = shared.generation.wrapping_add(1);
        shared.running_workers = 0;
        if let Err(error) = shared.session.pause(stopped_at) {
            shared.session.status = RunStatus::Failed;
            shared.session.error = Some(error);
        }
        drop(shared);
        self.cancel_tasks();
    }

    pub fn reset(&self, config: AppConfig) {
        self.cancel_tasks();
        let mut shared = lock(&self.shared);
        shared.generation = shared.generation.wrapping_add(1);
        shared.session.reset();
        shared.config = config;
        shared.reserved_bytes = 0;
        shared.consecutive_failures = 0;
        shared.running_workers = 0;
    }

    /// 页面退出时幂等停止任务，保留内存中的统计供当前生命周期检查。
    pub fn shutdown(&self) {
        let mut shared = lock(&self.shared);
        shared.generation = shared.generation.wrapping_add(1);
        if shared.session.status == RunStatus::Running {
            let _ = shared.session.pause(Instant::now());
        }
        drop(shared);
        self.cancel_tasks();
    }

    /// 终止达到上限或失败后的其余请求，通常在 UI 的 500ms 刷新点调用。
    pub fn reap_terminal(&self) {
        let terminal = lock(&self.shared).session.status != RunStatus::Running;
        if terminal {
            self.cancel_tasks();
        }
    }

    fn cancel_tasks(&self) {
        for task in self.tasks.borrow_mut().drain(..) {
            task.cancel();
        }
        lock(&self.shared).running_workers = 0;
    }

    async fn worker(self, generation: u64, _worker_id: u32) {
        loop {
            let url = {
                let shared = lock(&self.shared);
                if generation != shared.generation || shared.session.status != RunStatus::Running {
                    return;
                }
                shared.config.selected_address().url
            };
            match with_timeout(self.client.get(&url), CONNECT_TIMEOUT).await {
                Ok(Ok(response)) if (200..300).contains(&response.status) => {
                    match self.consume_response(generation, response.body).await {
                        Ok(()) => {
                            let mut shared = lock(&self.shared);
                            if generation == shared.generation
                                && shared.session.status == RunStatus::Running
                            {
                                shared.consecutive_failures = 0;
                            } else {
                                return;
                            }
                        }
                        Err(reason) => {
                            if !self.backoff_after_failure(generation, reason).await {
                                return;
                            }
                        }
                    }
                }
                Ok(Ok(response)) => {
                    let reason = format!("测速地址返回 HTTP {}", response.status);
                    if !self.backoff_after_failure(generation, reason).await {
                        return;
                    }
                }
                Ok(Err(reason)) | Err(reason) => {
                    if !self.backoff_after_failure(generation, reason).await {
                        return;
                    }
                }
            }
        }
    }

    async fn consume_response(&self, generation: u64, mut body: HttpBody) -> Result<(), String> {
        let mut received_any = false;
        loop {
            let permit = match self.reserve(generation) {
                ReserveDecision::Granted(permit) => permit,
                ReserveDecision::Wait(duration) => {
                    timer(duration).await;
                    continue;
                }
                ReserveDecision::Stopped => return Ok(()),
            };
            let maximum = permit.granted as usize;
            let chunk = with_timeout(body.read(maximum), IDLE_READ_TIMEOUT).await;
            match chunk {
                Ok(Ok(Some(chunk))) if !chunk.is_empty() => {
                    received_any = true;
                    if permit.commit(chunk.len() as u64) == Commit::Stopped {
                        return Ok(());
                    }
                }
                Ok(Ok(Some(_))) => continue,
                Ok(Ok(None)) if received_any => return Ok(()),
                Ok(Ok(None)) => return Err("测速地址返回了空响应正文".to_owned()),
                Ok(Err(reason)) | Err(reason) => return Err(reason),
            }
        }
    }

    fn reserve(&self, generation: u64) -> ReserveDecision {
        let mut shared = lock(&self.shared);
        let now = Instant::now();
        if generation != shared.generation || shared.session.status != RunStatus::Running {
            return ReserveDecision::Stopped;
        }
        let total_limit = match shared.config.total_traffic.as_bytes() {
            Ok(limit) => limit,
            Err(error) => {
                let _ = shared.session.fail(now, error);
                return ReserveDecision::Stopped;
            }
        };
        if let Some(limit) = total_limit {
            let used = shared.session.stats.bytes();
            if used >= limit {
                let _ = shared.session.reach_limit(now);
                return ReserveDecision::Stopped;
            }
            let reserved = shared.reserved_bytes;
            let remaining = limit.saturating_sub(used.saturating_add(reserved));
            if remaining == 0 {
                return ReserveDecision::Wait(Duration::from_millis(10));
            }
            match shared.limiter.reserve(remaining.min(READ_CHUNK_BYTES), now) {
                Reserve::Grant(granted) => {
                    shared.reserved_bytes = shared.reserved_bytes.saturating_add(granted);
                    ReserveDecision::Granted(Permit {
                        shared: Arc::clone(&self.shared),
                        generation,
                        granted,
                        active: true,
                    })
                }
                Reserve::Wait(duration) => ReserveDecision::Wait(duration),
            }
        } else {
            match shared.limiter.reserve(READ_CHUNK_BYTES, now) {
                Reserve::Grant(granted) => {
                    shared.reserved_bytes = shared.reserved_bytes.saturating_add(granted);
                    ReserveDecision::Granted(Permit {
                        shared: Arc::clone(&self.shared),
                        generation,
                        granted,
                        active: true,
                    })
                }
                Reserve::Wait(duration) => ReserveDecision::Wait(duration),
            }
        }
    }

    async fn backoff_after_failure(&self, generation: u64, reason: String) -> bool {
        let delay = {
            let mut shared = lock(&self.shared);
            if generation != shared.generation || shared.session.status != RunStatus::Running {
                return false;
            }
            shared.consecutive_failures = shared.consecutive_failures.saturating_add(1);
            let failures = shared.consecutive_failures;
            if failures >= MAX_CONSECUTIVE_FAILURES {
                let _ = shared.session.fail(Instant::now(), reason);
                return false;
            }
            Duration::from_secs(1 << (failures - 1))
        };
        timer(delay).await;
        lock(&self.shared).generation == generation
            && lock(&self.shared).session.status == RunStatus::Running
    }
}

fn lock(shared: &Arc<Mutex<Shared>>) -> MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

async fn with_timeout<F>(future: F, duration: Duration) -> Result<F::Output, String>
where
    F: std::future::Future,
{
    let timeout = timer(duration);
    futures_util::pin_mut!(future, timeout);
    match futures_util::future::select(future, timeout).await {
        Either::Left((output, _)) => Ok(output),
        Either::Right(((), _)) => Err(format!("请求超过 {} 秒未响应", duration.as_secs())),
    }
}

enum ReserveDecision {
    Granted(Permit),
    Wait(Duration),
    Stopped,
}

struct Permit {
    shared: Arc<Mutex<Shared>>,
    generation: u64,
    granted: u64,
    active: bool,
}

impl Permit {
    fn commit(mut self, count: u64) -> Commit {
        let now = Instant::now();
        let mut shared = lock(&self.shared);
        shared.reserved_bytes = shared.reserved_bytes.saturating_sub(self.granted);
        shared
            .limiter
            .release(self.granted.saturating_sub(count), now);
        self.active = false;
        if self.generation != shared.generation {
            return Commit::Stopped;
        }
        let status = shared.session.status;
        if matches!(status, RunStatus::Idle | RunStatus::Paused) {
            return Commit::Stopped;
        }
        // 失败或到量后，其他 worker 已经读出的同代字节仍按实际接收计入；
        // 但不因此重新开启有效计时段。
        if let Err(error) = shared.session.stats.add_bytes(count, now) {
            if status == RunStatus::Running {
                let _ = shared.session.fail(now, error);
            }
            return Commit::Stopped;
        }
        if status != RunStatus::Running {
            let _ = shared.session.stats.stop(now);
            return Commit::Stopped;
        }
        if let Ok(Some(limit)) = shared.config.total_traffic.as_bytes()
            && shared.session.stats.bytes() >= limit
        {
            let _ = shared.session.reach_limit(now);
            return Commit::Stopped;
        }
        Commit::Continue
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut shared = lock(&self.shared);
        shared.reserved_bytes = shared.reserved_bytes.saturating_sub(self.granted);
        shared.limiter.release(self.granted, Instant::now());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Commit {
    Continue,
    Stopped,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{DataUnit, TrafficLimit};

    #[test]
    fn lower_limit_immediately_enters_limit_reached_without_new_tasks() {
        let now = Instant::now();
        let engine = Engine::new(AppConfig::default()).unwrap();
        {
            let mut shared = lock(&engine.shared);
            shared.session.start(now);
            shared.session.stats.add_bytes(100, now).unwrap();
            shared.session.pause(now + Duration::from_secs(1)).unwrap();
        }
        let config = AppConfig {
            total_traffic: TrafficLimit {
                enabled: true,
                value: "0.01".to_owned(),
                unit: DataUnit::KB,
            },
            ..AppConfig::default()
        };
        assert!(engine.start(config).is_err());
        assert_eq!(engine.snapshot().status, RunStatus::LimitReached);
        assert_eq!(engine.snapshot().stats.bytes, 100);
        assert_eq!(engine.snapshot().running_workers, 0);
    }

    #[test]
    fn same_generation_bytes_after_failure_are_counted_without_new_time() {
        let now = Instant::now();
        let mut shared = Shared::new(AppConfig::default());
        shared.generation = 7;
        shared.session.start(now);
        shared.session.stats.add_bytes(100, now).unwrap();
        shared
            .session
            .fail(now + Duration::from_secs(1), "连接中断".to_owned())
            .unwrap();
        let shared = Arc::new(Mutex::new(shared));
        let permit = Permit {
            shared: Arc::clone(&shared),
            generation: 7,
            granted: 50,
            active: true,
        };
        assert_eq!(permit.commit(50), Commit::Stopped);
        let snapshot = lock(&shared)
            .session
            .snapshot(now + Duration::from_secs(20));
        assert_eq!(snapshot.bytes, 150);
        assert_eq!(snapshot.active_ms, 1_000);
    }

    #[test]
    fn late_bytes_after_pause_are_not_counted() {
        let now = Instant::now();
        let mut shared = Shared::new(AppConfig::default());
        shared.generation = 7;
        shared.session.start(now);
        shared.session.stats.add_bytes(100, now).unwrap();
        shared.session.pause(now + Duration::from_secs(1)).unwrap();
        let shared = Arc::new(Mutex::new(shared));
        let permit = Permit {
            shared: Arc::clone(&shared),
            generation: 7,
            granted: 50,
            active: true,
        };
        assert_eq!(permit.commit(50), Commit::Stopped);
        assert_eq!(lock(&shared).session.stats.bytes(), 100);
    }
}
