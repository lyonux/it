#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use common::{
    PAUSE, RESUME, START, TestApp, answer_dialog, pause_round, start_app_in,
    start_app_without_storage, start_round, wait_enabled, wait_for_dialog, wait_loaded,
};
use nsh_core::{Size, prelude::*};
use nsh_testing::{DragOptions, Headless};

/// What the controlled node answers with: a 4 KiB body in eight 512-byte
/// chunks 10 ms apart (about 50 KiB/s per connection), an HTTP error, or an
/// empty body.
const MODE_OK: u8 = 0;
const MODE_FAIL: u8 = 1;
const MODE_EMPTY: u8 = 2;
/// The app's default thread count.
const THREADS: usize = 8;

struct TestServer {
    address: SocketAddr,
    mode: Arc<AtomicU8>,
    requests: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mode = Arc::new(AtomicU8::new(MODE_OK));
        let stop = Arc::new(AtomicBool::new(false));
        let handle = {
            let mode = Arc::clone(&mode);
            let requests = Arc::clone(&requests);
            let active = Arc::clone(&active);
            let max_active = Arc::clone(&max_active);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (mode, requests, active, max_active) = (
                                Arc::clone(&mode),
                                Arc::clone(&requests),
                                Arc::clone(&active),
                                Arc::clone(&max_active),
                            );
                            thread::spawn(move || {
                                serve(stream, mode, requests, active, max_active);
                            });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            })
        };
        Self {
            address,
            mode,
            requests,
            active,
            max_active,
            stop,
            handle: Some(handle),
        }
    }

    fn set_mode(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    fn url(&self) -> String {
        format!("http://{}/download", self.address)
    }

    fn request_count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    fn active_connections(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }

    /// Forgets the peak so far: the next peak shows what happened since.
    fn reset_peak(&self) {
        self.max_active
            .store(self.active_connections(), Ordering::SeqCst);
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve(
    mut stream: TcpStream,
    mode: Arc<AtomicU8>,
    requests: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
) {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                request.extend_from_slice(&buffer[..read]);
                if request.len() > 16 * 1024 {
                    return;
                }
            }
        }
    }
    requests.fetch_add(1, Ordering::SeqCst);
    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
    max_active.fetch_max(current, Ordering::SeqCst);
    match mode.load(Ordering::SeqCst) {
        MODE_FAIL => {
            let _ = stream.write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
        MODE_EMPTY => {
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
        _ => {
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 4096\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            );
            let body = [0x5a_u8; 512];
            let mut held = true;
            for index in 0..8 {
                if index == 7 {
                    // Release the slot before the last bytes leave, so a
                    // client's next request never overlaps this one.
                    active.fetch_sub(1, Ordering::SeqCst);
                    held = false;
                }
                if stream.write_all(&body).is_err() {
                    break;
                }
                let _ = stream.flush();
                thread::sleep(Duration::from_millis(10));
            }
            if held {
                active.fetch_sub(1, Ordering::SeqCst);
            }
            return;
        }
    }
    active.fetch_sub(1, Ordering::SeqCst);
}

fn add_local_address(app: &mut Headless, server: &TestServer, name: &str) {
    wait_loaded(app);
    app.press("label:编辑测速地址").unwrap();
    app.press("text:添加地址").unwrap();
    app.type_text("label:地址名称", name).unwrap();
    app.type_text("label:测速 URL", &server.url()).unwrap();
    app.press("text:添加").unwrap();
    // Adding selects the new address, so the page names it at once.
    app.wait_for(format!("text:{name}").as_str()).unwrap();
}

fn wait_for_requests(app: &mut Headless, server: &TestServer, target: usize) {
    for _ in 0..200 {
        if server.request_count() >= target {
            return;
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "only {} requests; on screen: {:?}",
        server.request_count(),
        app.screen().texts()
    );
}

/// The accumulated traffic as the page words it, "本轮累计有效流量：…".
fn traffic_text(app: &Headless) -> String {
    app.screen()
        .texts()
        .into_iter()
        .find(|text| text.starts_with("本轮累计有效流量："))
        .unwrap_or_else(|| {
            panic!(
                "no accumulated traffic on screen: {:?}",
                app.screen().texts()
            )
        })
        .to_owned()
}

fn traffic_bytes(app: &Headless) -> u64 {
    let text = traffic_text(app);
    let amount = text.trim_start_matches("本轮累计有效流量：");
    let (number, unit) = amount
        .split_once(' ')
        .unwrap_or_else(|| panic!("{amount} is not an amount"));
    let scale = match unit {
        "B" => 1.0,
        "KB" => 1024.0,
        "MB" => 1024.0 * 1024.0,
        "GB" => 1024.0 * 1024.0 * 1024.0,
        other => panic!("{other} is not a byte unit"),
    };
    (number.parse::<f64>().unwrap() * scale).round() as u64
}

/// Waits until the running round has counted its first bytes.
fn wait_for_traffic(app: &mut Headless) -> u64 {
    for _ in 0..200 {
        if !app.shows("本轮累计有效流量：-") {
            return traffic_bytes(app);
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "no traffic was counted; on screen: {:?}",
        app.screen().texts()
    );
}

fn save_snapshot(app: &mut Headless) -> String {
    wait_enabled(app, "text:保存");
    app.press("text:保存").unwrap();
    app.wait_for("text:测速记录已保存；当前测速未改变").unwrap();
    traffic_text(app)
}

/// Opens the newest saved record from the selection dialog.
fn open_newest_record(app: &mut Headless) {
    app.press("label:查看已保存测速记录").unwrap();
    let timestamp = app
        .screen()
        .texts()
        .into_iter()
        .find(|text| text.ends_with("UTC"))
        .expect("a saved record in the opened dialog")
        .to_owned();
    app.press(format!("text:{timestamp}").as_str()).unwrap();
    app.wait_for("text:历史记录").unwrap();
}

/// The history view's "累计 …" line.
fn history_traffic(app: &Headless) -> String {
    app.screen()
        .texts()
        .into_iter()
        .find(|text| text.starts_with("累计 "))
        .unwrap_or_default()
        .to_owned()
}

struct Measurement {
    bytes: u64,
    seconds: f64,
}

/// Starts a round on the controlled node, lets it run for `run`, pauses it
/// and reports what accumulated over the whole running time.
fn measure_download(app: &mut Headless, run: Duration) -> Measurement {
    let started = Instant::now();
    start_round(app);
    app.wait(run).unwrap();
    pause_round(app);
    Measurement {
        bytes: traffic_bytes(app),
        seconds: started.elapsed().as_secs_f64(),
    }
}

#[test]
fn loops_downloads_pauses_and_saves_an_immutable_history_snapshot() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    assert!(server.max_active() <= THREADS);

    pause_round(&mut app);
    app.wait(Duration::from_millis(200)).unwrap();
    let stopped_at = server.request_count();
    app.wait(Duration::from_millis(300)).unwrap();
    assert_eq!(server.request_count(), stopped_at);
    assert!(app.screen().enabled("text:保存").unwrap());

    let paused_traffic = traffic_text(&app);
    app.press("text:保存").unwrap();
    app.wait_for("text:测速记录已保存；当前测速未改变").unwrap();
    assert_eq!(traffic_text(&app), paused_traffic);
    assert!(app.shows("已暂停"));

    open_newest_record(&mut app);
    app.wait_for("text:返回当前测速").unwrap();
    assert!(
        history_traffic(&app).starts_with(&format!(
            "累计 {}",
            paused_traffic.trim_start_matches("本轮累计有效流量：")
        )),
        "{:?}",
        app.screen().texts()
    );
    // The history keeps its own chart and offers no way to reset the round.
    assert!(app.shows("速度图表"));
    assert!(!app.shows("重置当前测速"));
    app.press("text:返回当前测速").unwrap();
    app.wait_for(RESUME).unwrap();
}

#[test]
fn total_limit_stops_requests_and_confirmed_reset_preserves_custom_addresses() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    app.answer_dialogs_myself();
    add_local_address(&mut app, &server, "本地受控节点");
    app.press("label:总流量限制开关").unwrap();
    wait_enabled(&mut app, "label:总流量数值");
    app.clear("label:总流量数值").unwrap();
    app.type_text("label:总流量数值", "1").unwrap();
    app.press("label:总流量单位").unwrap();
    app.press("label:KB").unwrap();
    app.wait_for_gone("text:当前选中：GB", Duration::from_secs(2))
        .unwrap();
    start_round(&mut app);
    app.wait_for("text:已达到流量上限").unwrap();
    app.wait_for("text:本轮累计有效流量：1.00 KB").unwrap();

    app.wait(Duration::from_millis(200)).unwrap();
    let stopped_at = server.request_count();
    app.press(START).unwrap();
    app.wait_for("text:本轮累计流量已达到当前上限；可提高上限后继续，或重置后开始新轮")
        .unwrap();
    app.wait(Duration::from_millis(200)).unwrap();
    assert_eq!(server.request_count(), stopped_at);

    // Backing out changes nothing.
    app.press("text:重置").unwrap();
    let (title, message, buttons) = wait_for_dialog(&mut app);
    assert_eq!(title.as_deref(), Some("重置当前网络面板？"));
    let message = message.unwrap_or_default();
    assert!(
        message.contains("将停止当前测速并清空未保存的页面数据"),
        "{message}"
    );
    assert!(message.contains("已保存记录不会删除"), "{message}");
    assert_eq!(buttons, ["取消", "确认重置"]);
    answer_dialog(&mut app, "取消");
    app.wait_for("text:已达到流量上限").unwrap();
    app.wait_for("text:本轮累计有效流量：1.00 KB").unwrap();
    assert!(app.shows("本地受控节点"));

    // Confirming restores the defaults and keeps the custom address.
    wait_enabled(&mut app, "text:重置");
    app.press("text:重置").unwrap();
    wait_for_dialog(&mut app);
    answer_dialog(&mut app, "确认重置");
    app.wait_for("text:当前页面已重置，历史记录与自定义地址已保留")
        .unwrap();
    app.wait_for("text:本轮累计有效流量：-").unwrap();
    app.wait_for("text:Cloudflare Speed").unwrap();
    assert!(!app.shows("已达到流量上限"));
    app.press("label:编辑测速地址").unwrap();
    app.wait_for("text:本地受控节点").unwrap();
    app.press("text:关闭").unwrap();
}

#[test]
fn resume_keeps_accumulated_results_and_saved_snapshots_stay_immutable() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    pause_round(&mut app);
    let paused_bytes = traffic_bytes(&app);
    assert!(paused_bytes > 0);

    let saved_traffic = save_snapshot(&mut app);
    assert_eq!(
        saved_traffic.trim_start_matches("本轮累计有效流量："),
        traffic_text(&app).trim_start_matches("本轮累计有效流量：")
    );

    let before_resume = server.request_count();
    app.press(RESUME).unwrap();
    app.wait_for(PAUSE).unwrap();
    wait_for_requests(&mut app, &server, before_resume + 3);
    pause_round(&mut app);
    assert!(
        traffic_bytes(&app) > paused_bytes,
        "resuming lost the accumulated traffic: {:?}",
        app.screen().texts()
    );

    open_newest_record(&mut app);
    assert!(
        history_traffic(&app).starts_with(&format!(
            "累计 {}",
            saved_traffic.trim_start_matches("本轮累计有效流量：")
        )),
        "{:?}",
        app.screen().texts()
    );
    app.press("text:返回当前测速").unwrap();
    app.wait_for(RESUME).unwrap();
    assert!(traffic_bytes(&app) > paused_bytes);
}

#[test]
fn failed_requests_keep_statistics_and_restarting_continues_the_same_round() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    pause_round(&mut app);
    let before_failure = traffic_bytes(&app);
    assert!(before_failure > 0);

    server.set_mode(MODE_FAIL);
    app.press(RESUME).unwrap();
    app.wait_for("text:失败／中断").unwrap();
    app.wait_for("text:本轮测速中断").unwrap();
    app.wait_for("text:测速地址返回 HTTP 503").unwrap();
    assert!(traffic_bytes(&app) >= before_failure);
    assert!(app.screen().enabled("text:保存").unwrap());
    assert_ne!(traffic_text(&app), "本轮累计有效流量：-");

    server.set_mode(MODE_OK);
    let before_restart = server.request_count();
    app.press(START).unwrap();
    app.wait_for(PAUSE).unwrap();
    wait_for_requests(&mut app, &server, before_restart + 3);
    pause_round(&mut app);
    assert!(traffic_bytes(&app) > before_failure);
    assert!(!app.shows("失败／中断"));
}

#[test]
fn empty_responses_fail_the_round_after_backoff_without_a_tight_loop() {
    let server = TestServer::start();
    server.set_mode(MODE_EMPTY);
    let mut app = TestApp::start();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    app.wait_for("text:测速地址返回了空响应正文").unwrap();
    app.wait_for("text:失败／中断").unwrap();
    assert_eq!(traffic_text(&app), "本轮累计有效流量：-");

    // Longer than the first backoff: the round is over, nothing is retried.
    app.wait(Duration::from_millis(1500)).unwrap();
    assert!(
        server.request_count() <= THREADS,
        "{} requests for {} threads",
        server.request_count(),
        THREADS
    );
    assert!(!app.screen().enabled("text:保存").unwrap());
}

#[test]
fn bandwidth_limit_is_shared_by_all_threads() {
    let server = TestServer::start();
    let unlimited = {
        let mut app = TestApp::start();
        add_local_address(&mut app, &server, "本地受控节点");
        measure_download(&mut app, Duration::from_millis(1000))
    };
    let limited = {
        let mut app = TestApp::start();
        add_local_address(&mut app, &server, "本地受控节点");
        app.press("label:带宽限制开关").unwrap();
        wait_enabled(&mut app, "label:带宽数值");
        app.clear("label:带宽数值").unwrap();
        app.type_text("label:带宽数值", "200").unwrap();
        app.press("label:带宽单位").unwrap();
        app.press("label:Kbit/s").unwrap();
        app.wait_for_gone("text:当前选中：Mbit/s", Duration::from_secs(2))
            .unwrap();
        measure_download(&mut app, Duration::from_millis(1000))
    };
    assert!(
        unlimited.bytes > 4 * limited.bytes,
        "the limit did not slow the round down: unlimited {} B in {:.2}s, limited {} B in {:.2}s",
        unlimited.bytes,
        unlimited.seconds,
        limited.bytes,
        limited.seconds
    );
    // 200 Kbit/s is 25 000 B/s for all threads together, plus the bucket's
    // 100 ms burst and a chunk per thread still in flight.
    assert!(
        limited.bytes >= 8 * 1024,
        "too little traffic: {}",
        limited.bytes
    );
    assert!(
        limited.bytes as f64 <= 25_000.0 * limited.seconds + 9_000.0,
        "the shared limit was exceeded: {} B in {:.2}s",
        limited.bytes,
        limited.seconds
    );
}

/// PERF-01: while a round runs, the address, thread count, bandwidth and
/// total limit change under it without a pause, a restart or a reset.
#[test]
fn running_config_changes_apply_without_resetting_the_round() {
    let first = TestServer::start();
    let second = TestServer::start();
    let mut app = TestApp::start();
    app.set_viewport(Size::new(px(800.0), px(1200.0))).unwrap();
    add_local_address(&mut app, &first, "节点甲");
    add_local_address(&mut app, &second, "节点乙");
    // Adding selects the new address; start on the first node.
    app.press("label:测速地址").unwrap();
    app.press("label:节点甲").unwrap();
    app.wait_for_gone("text:当前选中：节点乙", Duration::from_secs(2))
        .unwrap();

    start_round(&mut app);
    wait_for_requests(&mut app, &first, THREADS);
    let before_switch = wait_for_traffic(&mut app);

    // A new address serves the requests that come next; the round goes on.
    app.press("label:测速地址").unwrap();
    app.press("label:节点乙").unwrap();
    app.wait_for_gone("text:当前选中：节点甲", Duration::from_secs(2))
        .unwrap();
    wait_for_requests(&mut app, &second, 3);
    app.wait(Duration::from_millis(400)).unwrap();
    let first_stopped = first.request_count();
    app.wait(Duration::from_millis(300)).unwrap();
    assert_eq!(
        first.request_count(),
        first_stopped,
        "the old address is still used"
    );
    app.wait_for(PAUSE).unwrap();
    assert!(traffic_bytes(&app) >= before_switch);

    // Dragging only previews: the eight workers are still at their posts.
    app.drag_and_hold(
        "label:并发线程数",
        point(px(-700.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    app.wait(Duration::from_millis(400)).unwrap();
    assert!(
        app.shows("1 线程（拖动中）"),
        "no preview of the lowest count: {:?}",
        app.screen().texts()
    );
    second.reset_peak();
    app.wait(Duration::from_millis(400)).unwrap();
    assert!(
        second.max_active() >= 2,
        "the thread count changed before the slider was released"
    );

    // Released: the extra workers finish their response and stop.
    app.drop_held().unwrap();
    app.wait_for("text:1 线程").unwrap();
    // The requests already in flight when the count dropped run to their end
    // (about 100 ms each); only what starts after that shows the new count.
    app.wait(Duration::from_millis(700)).unwrap();
    second.reset_peak();
    app.wait(Duration::from_millis(400)).unwrap();
    assert!(
        second.max_active() <= 1,
        "{} workers still download after the count dropped",
        second.max_active()
    );
    app.wait_for(PAUSE).unwrap();

    // Raised again: only the missing workers are added. The slider's name
    // is its thumb, which sits at the lowest value: a drag to the right
    // raises the count.
    let before_raise = traffic_bytes(&app);
    app.drag(
        "label:并发线程数",
        point(px(60.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    wait_until(&mut app, 3_000, || second.active_connections() >= 3);
    app.wait_for(PAUSE).unwrap();
    assert!(traffic_bytes(&app) >= before_raise);
    let threads: u64 = app
        .screen()
        .texts()
        .iter()
        .find_map(|text| {
            text.strip_suffix(" 线程")
                .and_then(|value| value.parse().ok())
        })
        .expect("the thread count on screen");
    assert!((3..=128).contains(&threads), "{threads} threads");
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(
        second.max_active() <= threads as usize,
        "{} active for {threads} threads",
        second.max_active()
    );

    // A bandwidth limit applies to every worker at once, and the round goes
    // on. What was in flight under the old rate finishes first; then 1 Kbit/s
    // is 125 B/s for all workers together. The page shows bytes in steps of
    // up to 10 KiB here, which sets how finely this can be measured.
    app.press("label:带宽限制开关").unwrap();
    app.press("label:带宽单位").unwrap();
    app.press("label:Kbit/s").unwrap();
    app.wait_for_gone("text:当前选中：Mbit/s", Duration::from_secs(2))
        .unwrap();
    app.wait(Duration::from_millis(700)).unwrap();
    let limited = traffic_bytes(&app);
    app.wait(Duration::from_millis(1000)).unwrap();
    let limited_later = traffic_bytes(&app);
    app.wait_for(PAUSE).unwrap();
    assert!(
        limited_later >= limited && limited_later <= limited + 11_000,
        "1 Kbit/s still let {} bytes through in a second",
        limited_later.saturating_sub(limited)
    );

    // Lowering the total limit under what the round already used ends it.
    app.press("label:总流量限制开关").unwrap();
    wait_enabled(&mut app, "label:总流量数值");
    app.clear("label:总流量数值").unwrap();
    app.type_text("label:总流量数值", "1").unwrap();
    app.press("label:总流量单位").unwrap();
    app.press("label:KB").unwrap();
    app.wait_for("text:已达到流量上限").unwrap();
    let at_limit = traffic_bytes(&app);
    assert!(
        at_limit > 1_024,
        "the limit was not applied to the running round"
    );
    assert!(at_limit >= limited);
    app.wait(Duration::from_millis(300)).unwrap();
    let stopped_at = second.request_count();
    app.wait(Duration::from_millis(300)).unwrap();
    assert_eq!(second.request_count(), stopped_at);
}

/// Waits while `condition` stays false, for at most `millis`.
fn wait_until(app: &mut Headless, millis: u64, mut condition: impl FnMut() -> bool) {
    let started = Instant::now();
    while !condition() {
        assert!(
            started.elapsed().as_millis() < millis.into(),
            "condition not met; on screen: {:?}",
            app.screen().texts()
        );
        app.wait(Duration::from_millis(50)).unwrap();
    }
}

/// PERF-01: saving and reading a record leave the running round alone.
#[test]
fn saving_and_viewing_history_while_running_does_not_interrupt_the_round() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    wait_for_requests(&mut app, &server, THREADS);
    wait_for_traffic(&mut app);
    // At least one sampling window closes before there is a chart to save.
    app.wait(Duration::from_millis(1200)).unwrap();

    let saved = save_snapshot(&mut app);
    let saved_bytes = traffic_bytes(&app);
    assert!(saved_bytes > 0);
    // The round was never paused for the save.
    app.wait_for(PAUSE).unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(traffic_bytes(&app) >= saved_bytes, "{saved}");

    let before_view = server.request_count();
    open_newest_record(&mut app);
    app.wait_for("text:返回当前测速").unwrap();
    assert!(
        !app.shows("重置当前测速"),
        "history must not reset the round"
    );
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(
        server.request_count() > before_view,
        "viewing the record stopped the downloads"
    );
    app.press("text:返回当前测速").unwrap();
    app.wait_for(PAUSE).unwrap();
    wait_for_requests(&mut app, &server, before_view + THREADS);
    pause_round(&mut app);
    assert!(traffic_bytes(&app) > 0);
}

/// A record of the earlier schema, with no chart samples, stays readable.
#[test]
fn legacy_records_stay_readable_and_show_an_empty_chart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let database = redb::Database::create(dir.path().join("it.redb")).unwrap();
        let table: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("entries");
        let legacy = serde_json::json!({
            "schema_version": 1,
            "id": "11111111-2222-4333-8444-555555555555",
            "saved_at_unix_ms": 1_700_000_000_000_i64,
            "address": {
                "id": "cloudflare-speed",
                "name": "Cloudflare Speed",
                "url": "https://speed.cloudflare.com/__down?bytes=274877906944",
                "built_in": true
            },
            "config": {},
            "stats": {
                "bytes": 1_024,
                "active_ms": 2_000,
                "average_bits_per_second": 4_096
            },
            "status": "Paused"
        })
        .to_string();
        let transaction = database.begin_write().unwrap();
        {
            let mut table = transaction.open_table(table).unwrap();
            table
                .insert(
                    "record:11111111-2222-4333-8444-555555555555",
                    legacy.as_str(),
                )
                .unwrap();
        }
        transaction.commit().unwrap();
    }

    let mut app = start_app_in(dir.path());
    wait_loaded(&mut app);
    let texts = app.screen().texts();
    assert!(
        !texts.iter().any(|text| text.contains("已隔离")),
        "the legacy record was set aside: {texts:?}"
    );
    open_newest_record(&mut app);
    app.wait_for("text:旧版记录未保存图表采样数据，无法重绘曲线。")
        .unwrap();
    assert!(!app.shows("重置当前测速"));
    app.press("text:返回当前测速").unwrap();
    app.wait_for(START).unwrap();
}

#[test]
fn deleting_a_record_requires_confirmation_and_persists_across_restart() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_app_in(dir.path());
    app.answer_dialogs_myself();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    pause_round(&mut app);
    save_snapshot(&mut app);
    open_newest_record(&mut app);

    // Backing out keeps the record.
    app.press("text:删除这条记录").unwrap();
    let (title, message, buttons) = wait_for_dialog(&mut app);
    assert_eq!(title.as_deref(), Some("删除这条测速记录？"));
    assert!(message.unwrap_or_default().contains("仅删除所选历史记录"));
    assert_eq!(buttons, ["取消", "删除"]);
    answer_dialog(&mut app, "取消");
    app.wait_for("text:历史记录").unwrap();
    wait_enabled(&mut app, "text:删除这条记录");

    app.press("text:删除这条记录").unwrap();
    wait_for_dialog(&mut app);
    answer_dialog(&mut app, "删除");
    app.wait_for("text:测速记录已删除").unwrap();
    app.wait_for("text:暂无记录。产生有效测速结果后，可点击“保存”。")
        .unwrap();
    app.wait_for(RESUME).unwrap();
    assert!(!app.shows("历史记录"));
    assert!(traffic_bytes(&app) > 0);
    drop(app);

    let mut app = start_app_in(dir.path());
    wait_loaded(&mut app);
    app.wait_for("text:暂无记录。产生有效测速结果后，可点击“保存”。")
        .unwrap();
    app.wait_for("text:本地受控节点").unwrap();
}

#[test]
fn restart_restores_custom_addresses_limits_and_records() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_app_in(dir.path());
    add_local_address(&mut app, &server, "本地受控节点");
    app.press("label:总流量限制开关").unwrap();
    wait_enabled(&mut app, "label:总流量数值");
    app.clear("label:总流量数值").unwrap();
    app.type_text("label:总流量数值", "1").unwrap();
    app.press("label:总流量单位").unwrap();
    app.press("label:MB").unwrap();
    app.wait_for_gone("text:当前选中：GB", Duration::from_secs(2))
        .unwrap();
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    pause_round(&mut app);
    app.wait(Duration::from_millis(700)).unwrap();
    let saved_traffic = save_snapshot(&mut app);
    // The config writer is a task of its own: let it flush before closing.
    app.wait(Duration::from_millis(700)).unwrap();
    drop(app);

    let mut app = start_app_in(dir.path());
    wait_loaded(&mut app);
    app.wait_for("text:本地受控节点").unwrap();
    app.wait_for("text:MB").unwrap();
    assert!(!app.shows("历史记录"));

    open_newest_record(&mut app);
    let texts = app.screen().texts();
    assert!(
        texts.iter().any(|text| text.starts_with(&format!(
            "累计 {}",
            saved_traffic.trim_start_matches("本轮累计有效流量：")
        ))),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("地址：本地受控节点（")),
        "{texts:?}"
    );
    // The record keeps the limits of its round, and its chart came back.
    assert!(
        texts.iter().any(|text| text.contains("总流量 1MB")),
        "{texts:?}"
    );
    assert!(app.shows("速度图表"));
    assert!(!app.shows("旧版记录未保存图表采样数据"));
}

#[test]
fn unavailable_storage_reports_save_failure_without_fake_records() {
    let server = TestServer::start();
    let mut app = start_app_without_storage();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    pause_round(&mut app);
    let before = traffic_text(&app);

    wait_enabled(&mut app, "text:保存");
    app.press("text:保存").unwrap();
    app.wait_for("text:保存失败，当前测速数据仍保留：当前环境没有可用的应用私有存储目录")
        .unwrap();
    assert!(app.shows("暂无记录。产生有效测速结果后，可点击“保存”。"));
    assert_eq!(traffic_text(&app), before);
    assert!(app.shows("已暂停"));
    wait_enabled(&mut app, "text:保存");
}
