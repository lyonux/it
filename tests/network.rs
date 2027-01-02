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
    PAUSE, RESUME, START, TestApp, answer_dialog, pause_round, set_limit, start_app_in,
    start_app_paused_in, start_app_without_storage, start_round, wait_enabled, wait_for_dialog,
    wait_for_text_starting, wait_for_texts_containing, wait_loaded,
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
/// A saved record as the picker names it: its save time.
const RECORD_LABEL: &str = "text:/^\\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2} UTC$/";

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

/// The traffic card's value: this round's accumulated bytes.
fn traffic_text(app: &Headless) -> String {
    app.screen()
        .match_texts("label:本轮累计有效流量")
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            panic!(
                "no accumulated traffic on screen: {:?}",
                app.screen().texts()
            )
        })
}

fn traffic_bytes(app: &Headless) -> u64 {
    let amount = traffic_text(app);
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
        if traffic_text(app) != "-" {
            return traffic_bytes(app);
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "no traffic was counted; on screen: {:?}",
        app.screen().texts()
    );
}

/// Waits for the traffic card to read `text`.
fn wait_for_traffic_text(app: &mut Headless, text: &str) {
    for _ in 0..100 {
        if traffic_text(app) == text {
            return;
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "the traffic reads {:?}, not {text:?}; on screen: {:?}",
        traffic_text(app),
        app.screen().texts()
    );
}

/// Saves the round, waits for the toast that names the record and returns
/// that name.
fn save_snapshot(app: &mut Headless) -> String {
    wait_enabled(app, "text:保存");
    app.press("text:保存").unwrap();
    // The button's 128 ms success state is too brief for a real-time wait to
    // catch; `saving_flashes_the_button_for_128_ms_while_the_toast_stays`
    // reads it on a clock the test moves.
    let toast = wait_for_text_starting(app, "已保存测速记录 ");
    toast
        .strip_prefix("已保存测速记录 ")
        .unwrap_or_else(|| panic!("{toast} names no record"))
        .to_owned()
}

/// Saves the round at the start of a fresh second and returns the record's
/// name. Records are named by their save time to the second, so two saved in
/// one second would share a name; waiting for the earlier save's toast to go
/// and then for a second to begin keeps every save in a second of its own.
fn save_in_a_new_second(app: &mut Headless) -> String {
    wait_enabled(app, "text:保存");
    // An earlier save's toast must be gone, or the new one could be missed
    // for it.
    let started = Instant::now();
    while app
        .screen()
        .texts()
        .iter()
        .any(|text| text.starts_with("已保存测速记录 "))
    {
        assert!(
            started.elapsed().as_millis() < 8_000,
            "an earlier save's toast stayed; on screen: {:?}",
            app.screen().texts()
        );
        app.wait(Duration::from_millis(50)).unwrap();
    }
    let millis_into_second = || nsh_core::time::unix_ms() as u64 % 1_000;
    wait_until(app, 3_000, || millis_into_second() < 300);
    app.press("text:保存").unwrap();
    let toast = wait_for_text_starting(app, "已保存测速记录 ");
    toast
        .strip_prefix("已保存测速记录 ")
        .unwrap_or_else(|| panic!("{toast} names no record"))
        .to_owned()
}

/// The saved records as the picker lists them, newest first. Only the
/// dialog's own options count: the trigger and a toast behind it name a
/// record too.
fn record_labels(app: &mut Headless) -> Vec<String> {
    app.press("label:查看已保存测速记录").unwrap();
    app.wait_for("text:已保存测速记录").unwrap();
    let labels = app
        .screen()
        .match_texts(&format!("role:dialog >> {RECORD_LABEL}"))
        .unwrap();
    app.press_key("escape").unwrap();
    app.wait_for_gone("text:已保存测速记录", Duration::from_secs(2))
        .unwrap();
    labels
}

/// Opens the newest saved record from the selection dialog.
fn open_newest_record(app: &mut Headless) {
    open_record(app, None);
}

/// Opens the saved record the picker calls `label` (the newest without one).
fn open_record(app: &mut Headless, label: Option<&str>) {
    app.press("label:查看已保存测速记录").unwrap();
    app.wait_for("text:已保存测速记录").unwrap();
    let label = label.map_or_else(
        || {
            app.screen()
                .match_texts(&format!("role:dialog >> {RECORD_LABEL}"))
                .unwrap()
                .first()
                .expect("a saved record in the opened dialog")
                .clone()
        },
        str::to_owned,
    );
    app.press(format!("text:{label}").as_str()).unwrap();
    app.wait_for("text:历史记录").unwrap();
}

/// Confirms deleting the record `label` being viewed and waits for its toast.
fn delete_open_record(app: &mut Headless, label: &str) {
    wait_enabled(app, "text:删除这条记录");
    app.press("text:删除这条记录").unwrap();
    let (_, _, buttons) = wait_for_dialog(app);
    assert_eq!(buttons, ["取消", "删除"]);
    answer_dialog(app, "删除");
    app.wait_for(format!("text:测速记录 {label} 已删除").as_str())
        .unwrap();
    // The flow is over once the shared guard lets the delete button up again
    // (on an empty list the page has returned to the round, where it is gone).
    let started = Instant::now();
    while app.screen().enabled("text:删除这条记录") == Ok(false) && app.shows("历史记录")
    {
        assert!(
            started.elapsed().as_millis() < 5_000,
            "the delete flow did not end; on screen: {:?}",
            app.screen().texts()
        );
        app.wait(Duration::from_millis(50)).unwrap();
    }
}

/// The speed card's value while a round ran at about 400 KiB/s: in KB/s,
/// since the round never reached a megabyte per second.
fn speed_value(app: &Headless, unit: &str) -> Option<f64> {
    app.screen()
        .texts()
        .into_iter()
        .find_map(|text| text.strip_suffix(&format!(" {unit}")))?
        .parse()
        .ok()
}

/// The bandwidth card's throughput, in whatever unit it chose.
fn throughput(app: &Headless) -> Option<f64> {
    let text = app
        .screen()
        .match_texts("label:实际吞吐")
        .unwrap()
        .remove(0);
    if text == "-" {
        return None;
    }
    Some(
        text.split_once(' ')
            .unwrap_or_else(|| panic!("{text} is not a rate"))
            .0
            .parse()
            .unwrap(),
    )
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
    wait_for_text_starting(&mut app, "已保存测速记录 ");
    assert_eq!(traffic_text(&app), paused_traffic);
    assert!(app.shows("已暂停"));

    open_newest_record(&mut app);
    app.wait_for("text:返回当前测速").unwrap();
    assert!(
        history_traffic(&app).starts_with(&format!("累计 {paused_traffic}")),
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
    set_limit(
        &mut app,
        "label:编辑总流量上限",
        "label:总流量数值",
        "1",
        "label:总流量单位KB",
    );
    // A 1 KB limit is reached within the first window, so the round may end
    // before "暂停测速" is ever drawn: wait for the end, not for the start.
    wait_enabled(&mut app, START);
    app.press(START).unwrap();
    app.wait_for("text:已达到流量上限").unwrap();
    wait_for_traffic_text(&mut app, "1.00 KB");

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
    wait_for_traffic_text(&mut app, "1.00 KB");
    assert!(app.shows("本地受控节点"));

    // Confirming restores the defaults and keeps the custom address.
    wait_enabled(&mut app, "text:重置");
    app.press("text:重置").unwrap();
    wait_for_dialog(&mut app);
    answer_dialog(&mut app, "确认重置");
    app.wait_for("text:当前页面已重置，历史记录与自定义地址已保留")
        .unwrap();
    wait_for_traffic_text(&mut app, "-");
    wait_for_texts_containing(&mut app, "/∞", 2);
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

    save_snapshot(&mut app);
    let saved_traffic = traffic_text(&app);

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
        history_traffic(&app).starts_with(&format!("累计 {saved_traffic}")),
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
    assert_ne!(traffic_text(&app), "-");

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
    assert_eq!(traffic_text(&app), "-");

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
        set_limit(
            &mut app,
            "label:编辑带宽上限",
            "label:带宽数值",
            "200",
            "label:带宽单位Kbps",
        );
        app.wait_for("label:带宽上限值").unwrap();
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

    // Released: a confirmation asks about 1, and until it is answered the
    // eight workers are still at their posts.
    app.drop_held().unwrap();
    app.wait_for("text:线程数将调整为 1，确定生效？").unwrap();
    app.wait_for("text:1 线程（待确认）").unwrap();
    second.reset_peak();
    app.wait(Duration::from_millis(400)).unwrap();
    assert!(
        second.max_active() >= 2,
        "the thread count changed before the slider's change was confirmed"
    );

    // Confirmed: the extra workers finish their response and stop.
    app.press("text:确定").unwrap();
    app.wait_for("text:线程数已更新").unwrap();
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
    // raises the count, confirmed in the dialog that follows.
    let before_raise = traffic_bytes(&app);
    app.drag(
        "label:并发线程数",
        point(px(60.0), px(0.0)),
        DragOptions::default(),
    )
    .unwrap();
    app.wait_for("text:调整线程数").unwrap();
    app.press("text:确定").unwrap();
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
    set_limit(
        &mut app,
        "label:编辑带宽上限",
        "label:带宽数值",
        "1",
        "label:带宽单位Kbps",
    );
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
    set_limit(
        &mut app,
        "label:编辑总流量上限",
        "label:总流量数值",
        "1",
        "label:总流量单位KB",
    );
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

    save_snapshot(&mut app);
    let saved_bytes = traffic_bytes(&app);
    assert!(saved_bytes > 0);
    // The round was never paused for the save.
    app.wait_for(PAUSE).unwrap();
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(traffic_bytes(&app) >= saved_bytes, "{saved_bytes}");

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

/// Records of earlier schemas are not read, not migrated and not reported:
/// they are skipped silently, and left where they were on disk.
#[test]
fn old_format_records_are_skipped_silently_and_left_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let address = serde_json::json!({
        "id": "cloudflare-speed",
        "name": "Cloudflare Speed",
        "url": "https://speed.cloudflare.com/__down?bytes=274877906944",
        "built_in": true
    });
    let stats = serde_json::json!({
        "bytes": 1_024,
        "active_ms": 2_000,
        "average_bits_per_second": 4_096
    });
    let record =
        |schema_version: u64, tail: &str, saved_at_unix_ms: i64, chart: serde_json::Value| {
            let mut record = serde_json::json!({
                "schema_version": schema_version,
                "id": format!("11111111-2222-4333-8444-{tail}"),
                "saved_at_unix_ms": saved_at_unix_ms,
                "address": address,
                "config": {},
                "stats": stats,
                "status": "Paused"
            });
            for (key, value) in chart.as_object().unwrap() {
                record[key.as_str()] = value.clone();
            }
            record.to_string()
        };
    let stored = [
        // Schema 1: no chart data at all.
        record(1, "555555555555", 1_700_000_000_000, serde_json::json!({})),
        // Schema 2: raw samples keyed by effective time.
        record(
            2,
            "666666666666",
            1_700_000_001_000,
            serde_json::json!({"speed_samples": [
                {"recorded_at_unix_ms": 1_700_000_001_000_i64, "active_ms": 1_000, "bytes_per_second": 512},
                {"recorded_at_unix_ms": 1_700_000_001_500_i64, "active_ms": 2_000, "bytes_per_second": 512}
            ]}),
        ),
        // Schema 3: an envelope and a raw tail, both keyed by effective time.
        record(
            3,
            "777777777777",
            1_700_000_002_000,
            serde_json::json!({
                "envelope": [{"active_ms": 500, "upper": 600, "lower": 500}],
                "speed_samples": [
                    {"recorded_at_unix_ms": 1_700_000_002_000_i64, "active_ms": 1_000, "bytes_per_second": 512}
                ]
            }),
        ),
        // The current schema: timestamps only.
        record(
            4,
            "888888888888",
            1_700_000_003_000,
            serde_json::json!({
                "envelope": [],
                "speed_samples": [
                    {"recorded_at_unix_ms": 1_700_000_003_000_i64, "bytes_per_second": 512},
                    {"recorded_at_unix_ms": 1_700_000_003_500_i64, "bytes_per_second": 512}
                ]
            }),
        ),
    ];
    let table: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("entries");
    {
        let database = redb::Database::create(dir.path().join("it.redb")).unwrap();
        let transaction = database.begin_write().unwrap();
        {
            let mut table = transaction.open_table(table).unwrap();
            for raw in &stored {
                let id = serde_json::from_str::<serde_json::Value>(raw).unwrap()["id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                table
                    .insert(format!("record:{id}").as_str(), raw.as_str())
                    .unwrap();
            }
        }
        transaction.commit().unwrap();
    }

    let mut app = start_app_in(dir.path());
    wait_loaded(&mut app);
    let texts = app.screen().texts();
    assert!(
        !texts.iter().any(|text| text.contains("已隔离")),
        "an old record was reported: {texts:?}"
    );
    // Only the current record is listed, and its chart is drawn as saved.
    let labels = record_labels(&mut app);
    assert_eq!(labels, ["2023-11-14 22:13:23 UTC"]);
    open_newest_record(&mut app);
    assert!(app.shows("速度图表"));
    assert!(!app.shows("旧版记录未保存图表采样数据"));
    app.press("text:返回当前测速").unwrap();
    app.wait_for(START).unwrap();
    drop(app);
    // Nothing was deleted or rewritten: all four are still on disk.
    let database = redb::Database::open(dir.path().join("it.redb")).unwrap();
    let mut keys = Vec::new();
    {
        let read = redb::ReadableDatabase::begin_read(&database).unwrap();
        let table = read.open_table(table).unwrap();
        for entry in redb::ReadableTable::iter(&table).unwrap() {
            let (key, value) = entry.unwrap();
            let key = key.value().to_owned();
            if key.starts_with("record:") {
                let raw: serde_json::Value = serde_json::from_str(value.value()).unwrap();
                keys.push((key, raw["schema_version"].as_u64().unwrap()));
            }
        }
    }
    keys.sort();
    assert_eq!(
        keys,
        [
            ("record:11111111-2222-4333-8444-555555555555".to_owned(), 1),
            ("record:11111111-2222-4333-8444-666666666666".to_owned(), 2),
            ("record:11111111-2222-4333-8444-777777777777".to_owned(), 3),
            ("record:11111111-2222-4333-8444-888888888888".to_owned(), 4),
        ]
    );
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
    let label = save_snapshot(&mut app);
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

    // Confirming removes it, says which one, and returns to the round.
    app.press("text:删除这条记录").unwrap();
    wait_for_dialog(&mut app);
    answer_dialog(&mut app, "删除");
    app.wait_for(format!("text:测速记录 {label} 已删除").as_str())
        .unwrap();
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

/// Deleting the record being viewed moves on to the next one, else the last
/// one; with none left the page returns to the round. "删除所有记录" clears
/// the rest after a confirmation.
#[test]
fn deleting_the_viewed_record_moves_on_and_deleting_all_clears_the_rest() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_app_in(dir.path());
    app.answer_dialogs_myself();
    add_local_address(&mut app, &server, "本地受控节点");
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    pause_round(&mut app);

    // Three records, each saved in its own second (see `save_in_a_new_second`).
    for _ in 0..3 {
        save_in_a_new_second(&mut app);
    }
    let labels = record_labels(&mut app);
    let [newest, middle, oldest] = &labels[..] else {
        panic!("three records, {labels:?}")
    };
    assert!(newest != middle && middle != oldest, "{labels:?}");

    // The oldest gone: the one after it in the list is now the last, and
    // that is what shows.
    open_record(&mut app, Some(oldest.as_str()));
    delete_open_record(&mut app, oldest);
    app.wait_for("text:历史记录").unwrap();
    assert!(app.shows(middle), "{:?}", app.screen().texts());
    assert!(!app.shows(oldest));

    // The newest gone: the next one takes its place.
    open_record(&mut app, Some(newest.as_str()));
    delete_open_record(&mut app, newest);
    app.wait_for("text:历史记录").unwrap();
    assert!(app.shows(middle));
    let remaining = record_labels(&mut app);
    assert_eq!(
        remaining.len(),
        1,
        "{remaining:?} after deleting {newest:?}"
    );

    // The last one gone: back to the round, with nothing left to delete.
    delete_open_record(&mut app, middle);
    app.wait_for("text:暂无记录。产生有效测速结果后，可点击“保存”。")
        .unwrap();
    app.wait_for(RESUME).unwrap();
    assert!(!app.shows("历史记录"));
    assert!(traffic_bytes(&app) > 0);
    assert!(!app.screen().enabled("text:删除所有记录").unwrap());

    // Two more records; deleting all of them asks first, and cancel keeps them.
    save_in_a_new_second(&mut app);
    save_in_a_new_second(&mut app);
    wait_enabled(&mut app, "text:删除所有记录");
    app.press("text:删除所有记录").unwrap();
    let (title, message, buttons) = wait_for_dialog(&mut app);
    assert_eq!(title.as_deref(), Some("删除所有测速记录？"));
    let message = message.unwrap_or_default();
    assert!(message.contains("全部 2 条"), "{message}");
    assert!(message.contains("不影响当前测速"), "{message}");
    assert_eq!(buttons, ["取消", "删除全部"]);
    answer_dialog(&mut app, "取消");
    wait_enabled(&mut app, "text:删除所有记录");
    app.wait(Duration::from_millis(300)).unwrap();
    assert_eq!(record_labels(&mut app).len(), 2);

    app.press("text:删除所有记录").unwrap();
    wait_for_dialog(&mut app);
    answer_dialog(&mut app, "删除全部");
    app.wait_for("text:所有记录已清空").unwrap();
    app.wait_for("text:暂无记录。产生有效测速结果后，可点击“保存”。")
        .unwrap();
    assert!(!app.screen().enabled("text:删除所有记录").unwrap());
    assert!(app.shows("已暂停"));
    drop(app);

    let mut app = start_app_in(dir.path());
    wait_loaded(&mut app);
    app.wait_for("text:暂无记录。产生有效测速结果后，可点击“保存”。")
        .unwrap();
}

/// The speed unit adapts to the round and stays while it lasts; the
/// bandwidth card shows the live throughput and keeps it when paused.
#[test]
fn speed_and_throughput_units_follow_the_round() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    app.answer_dialogs_myself();
    add_local_address(&mut app, &server, "本地受控节点");
    // About 400 KiB/s over eight threads: below a megabyte per second.
    start_round(&mut app);
    // The controlled node is slow to answer: wait for the first live window.
    for _ in 0..160 {
        if app.shows("实时速度") && speed_value(&app, "KB/s").is_some_and(|v| v > 100.0) {
            break;
        }
        app.wait(Duration::from_millis(50)).unwrap();
    }
    assert!(app.shows("实时速度"));
    assert!(
        speed_value(&app, "KB/s").is_some_and(|v| v > 100.0),
        "{:?}",
        app.screen().texts()
    );
    assert!(app.shows("KB/s"), "the chart names the unit");
    assert!(throughput(&app).unwrap() > 0.0);

    pause_round(&mut app);
    app.wait_for("text:平均速度").unwrap();
    assert!(speed_value(&app, "KB/s").is_some_and(|v| v > 100.0));
    // The throughput keeps its last live value.
    assert!(
        throughput(&app).unwrap() > 0.0,
        "{:?}",
        app.screen().texts()
    );

    // A new round starts over: the unit adapts again from bytes.
    app.press("text:重置").unwrap();
    wait_for_dialog(&mut app);
    answer_dialog(&mut app, "确认重置");
    app.wait_for("text:B/s").unwrap();
    assert_eq!(traffic_text(&app), "-");
    assert_eq!(throughput(&app), None);
}

#[test]
fn restart_restores_custom_addresses_limits_and_records() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_app_in(dir.path());
    add_local_address(&mut app, &server, "本地受控节点");
    set_limit(
        &mut app,
        "label:编辑总流量上限",
        "label:总流量数值",
        "1",
        "label:总流量单位MB",
    );
    start_round(&mut app);
    wait_for_requests(&mut app, &server, 3);
    pause_round(&mut app);
    app.wait(Duration::from_millis(700)).unwrap();
    save_snapshot(&mut app);
    let saved_traffic = traffic_text(&app);
    // The config writer is a task of its own: let it flush before closing.
    app.wait(Duration::from_millis(700)).unwrap();
    drop(app);

    let mut app = start_app_in(dir.path());
    wait_loaded(&mut app);
    app.wait_for("text:本地受控节点").unwrap();
    app.wait_for("label:总流量上限值").unwrap();
    assert!(!app.shows("历史记录"));

    open_newest_record(&mut app);
    let texts = app.screen().texts();
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with(&format!("累计 {saved_traffic}"))),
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
}

/// The save button's success state lasts 128 ms and no longer, while the
/// toast naming the record stays: on a clock only the test moves, the
/// timers are read to the millisecond.
#[test]
fn saving_flashes_the_button_for_128_ms_while_the_toast_stays() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_app_paused_in(dir.path());
    wait_loaded(&mut app);
    add_local_address(&mut app, &server, "本地受控节点");
    // Bytes arrive in real time; the clock moves only when the test says so.
    wait_enabled(&mut app, START);
    app.press(START).unwrap();
    wait_for_requests(&mut app, &server, 3);
    app.run_for(Duration::from_millis(600)).unwrap();
    wait_enabled(&mut app, "text:保存");

    app.press("text:保存").unwrap();
    app.wait_for("text:已保存").unwrap();
    app.run_for(Duration::from_millis(100)).unwrap();
    assert!(
        app.shows("已保存"),
        "the success state ended within 100 ms: {:?}",
        app.screen().texts()
    );
    app.run_for(Duration::from_millis(40)).unwrap();
    assert!(
        !app.shows("已保存"),
        "the success state outlived 140 ms: {:?}",
        app.screen().texts()
    );
    assert!(app.shows("保存"));
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|text| text.starts_with("已保存测速记录 ")),
        "the toast went with the flash: {:?}",
        app.screen().texts()
    );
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
    assert!(app.shows("保存"), "no success state for a failed save");
    assert!(app.shows("已暂停"));
    wait_enabled(&mut app, "text:保存");
}
