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
    TestApp, answer_dialog, start_app_in, start_app_without_storage, wait_enabled, wait_for_dialog,
};
use nsh_testing::Headless;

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

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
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
            for _ in 0..8 {
                if stream.write_all(&body).is_err() {
                    break;
                }
                let _ = stream.flush();
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    active.fetch_sub(1, Ordering::SeqCst);
}

fn add_local_address(app: &mut Headless, server: &TestServer) {
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.wait_for_gone("text:正在读取本地配置与测速记录…", Duration::from_secs(5))
        .unwrap();
    app.press("label:编辑测速地址").unwrap();
    app.press("text:添加地址").unwrap();
    app.type_text("label:地址名称", "本地受控节点").unwrap();
    app.type_text("label:测速 URL", &server.url()).unwrap();
    app.press("text:添加").unwrap();
    app.wait_for("text:本地受控节点").unwrap();
}

fn pause(app: &mut Headless) {
    app.press("text:暂停").unwrap();
    app.wait_for("text:继续").unwrap();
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

fn save_snapshot(app: &mut Headless) -> String {
    app.press("text:保存").unwrap();
    app.wait_for("text:测速记录已保存；当前测速未改变").unwrap();
    traffic_text(app)
}

/// Opens the newest saved record from the selector.
fn open_newest_record(app: &mut Headless) {
    app.press("label:查看已保存测速记录").unwrap();
    let timestamp = app
        .screen()
        .texts()
        .into_iter()
        .find(|text| text.ends_with("UTC"))
        .expect("a saved record in the opened selector")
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
    app.press("text:开始").unwrap();
    app.wait(run).unwrap();
    pause(app);
    Measurement {
        bytes: traffic_bytes(app),
        seconds: started.elapsed().as_secs_f64(),
    }
}

#[test]
fn loops_downloads_pauses_and_saves_an_immutable_history_snapshot() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    add_local_address(&mut app, &server);
    app.press("text:开始").unwrap();
    wait_for_requests(&mut app, &server, 3);
    assert!(server.max_active() <= THREADS);

    pause(&mut app);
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
    app.press("text:返回当前测速").unwrap();
    app.wait_for("text:继续").unwrap();
}

#[test]
fn total_limit_stops_requests_and_confirmed_reset_preserves_custom_addresses() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    app.answer_dialogs_myself();
    add_local_address(&mut app, &server);
    app.press("label:总流量限制").unwrap();
    app.clear("label:总流量数值").unwrap();
    app.type_text("label:总流量数值", "1").unwrap();
    app.press("label:总流量单位").unwrap();
    app.press("text:KB").unwrap();
    app.press("text:开始").unwrap();
    app.wait_for("text:已达到流量上限").unwrap();
    app.wait_for("text:本轮累计有效流量：1.00 KB").unwrap();

    app.wait(Duration::from_millis(200)).unwrap();
    let stopped_at = server.request_count();
    app.press("text:开始").unwrap();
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
    add_local_address(&mut app, &server);
    app.press("text:开始").unwrap();
    wait_for_requests(&mut app, &server, 3);
    pause(&mut app);
    let paused_bytes = traffic_bytes(&app);
    assert!(paused_bytes > 0);

    let saved_traffic = save_snapshot(&mut app);
    assert_eq!(
        saved_traffic.trim_start_matches("本轮累计有效流量："),
        traffic_text(&app).trim_start_matches("本轮累计有效流量：")
    );

    let before_resume = server.request_count();
    app.press("text:继续").unwrap();
    app.wait_for("text:暂停").unwrap();
    wait_for_requests(&mut app, &server, before_resume + 3);
    pause(&mut app);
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
    app.wait_for("text:继续").unwrap();
    assert!(traffic_bytes(&app) > paused_bytes);
}

#[test]
fn failed_requests_keep_statistics_and_restarting_continues_the_same_round() {
    let server = TestServer::start();
    let mut app = TestApp::start();
    add_local_address(&mut app, &server);
    app.press("text:开始").unwrap();
    wait_for_requests(&mut app, &server, 3);
    pause(&mut app);
    let before_failure = traffic_bytes(&app);
    assert!(before_failure > 0);

    server.set_mode(MODE_FAIL);
    app.press("text:继续").unwrap();
    app.wait_for("text:失败／中断").unwrap();
    app.wait_for("text:本轮测速中断").unwrap();
    app.wait_for("text:测速地址返回 HTTP 503").unwrap();
    assert!(traffic_bytes(&app) >= before_failure);
    assert!(app.screen().enabled("text:保存").unwrap());
    assert_ne!(traffic_text(&app), "本轮累计有效流量：-");

    server.set_mode(MODE_OK);
    let before_restart = server.request_count();
    app.press("text:开始").unwrap();
    app.wait_for("text:暂停").unwrap();
    wait_for_requests(&mut app, &server, before_restart + 3);
    pause(&mut app);
    assert!(traffic_bytes(&app) > before_failure);
    assert!(!app.shows("失败／中断"));
}

#[test]
fn empty_responses_fail_the_round_after_backoff_without_a_tight_loop() {
    let server = TestServer::start();
    server.set_mode(MODE_EMPTY);
    let mut app = TestApp::start();
    add_local_address(&mut app, &server);
    app.press("text:开始").unwrap();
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
        add_local_address(&mut app, &server);
        measure_download(&mut app, Duration::from_millis(1000))
    };
    let limited = {
        let mut app = TestApp::start();
        add_local_address(&mut app, &server);
        app.press("label:带宽限制").unwrap();
        app.clear("label:带宽数值").unwrap();
        app.type_text("label:带宽数值", "200").unwrap();
        app.press("label:带宽单位").unwrap();
        app.press("text:Kbit/s").unwrap();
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

#[test]
fn deleting_a_record_requires_confirmation_and_persists_across_restart() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_app_in(dir.path());
    app.answer_dialogs_myself();
    add_local_address(&mut app, &server);
    app.press("text:开始").unwrap();
    wait_for_requests(&mut app, &server, 3);
    pause(&mut app);
    save_snapshot(&mut app);
    open_newest_record(&mut app);

    // Backing out keeps the record.
    app.press("text:删除").unwrap();
    let (title, message, buttons) = wait_for_dialog(&mut app);
    assert_eq!(title.as_deref(), Some("删除这条测速记录？"));
    assert!(message.unwrap_or_default().contains("仅删除所选历史记录"));
    assert_eq!(buttons, ["取消", "删除"]);
    answer_dialog(&mut app, "取消");
    app.wait_for("text:历史记录").unwrap();
    wait_enabled(&mut app, "text:删除");

    app.press("text:删除").unwrap();
    wait_for_dialog(&mut app);
    answer_dialog(&mut app, "删除");
    app.wait_for("text:测速记录已删除").unwrap();
    app.wait_for("text:暂无记录。产生有效测速结果后，可点击“保存”。")
        .unwrap();
    app.wait_for("text:继续").unwrap();
    assert!(!app.shows("历史记录"));
    assert!(traffic_bytes(&app) > 0);
    drop(app);

    let mut app = start_app_in(dir.path());
    app.wait_for_gone("text:正在读取本地配置与测速记录…", Duration::from_secs(5))
        .unwrap();
    app.wait_for("text:暂无记录。产生有效测速结果后，可点击“保存”。")
        .unwrap();
    app.wait_for("text:本地受控节点").unwrap();
}

#[test]
fn restart_restores_custom_addresses_limits_and_records() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut app = start_app_in(dir.path());
    add_local_address(&mut app, &server);
    app.press("label:总流量限制").unwrap();
    app.clear("label:总流量数值").unwrap();
    app.type_text("label:总流量数值", "1").unwrap();
    app.press("label:总流量单位").unwrap();
    app.press("text:MB").unwrap();
    app.press("text:开始").unwrap();
    wait_for_requests(&mut app, &server, 3);
    pause(&mut app);
    let saved_traffic = save_snapshot(&mut app);
    // The config writer is a task of its own: let it flush before closing.
    app.wait(Duration::from_millis(700)).unwrap();
    drop(app);

    let mut app = start_app_in(dir.path());
    app.wait_for_gone("text:正在读取本地配置与测速记录…", Duration::from_secs(5))
        .unwrap();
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
    // The record keeps the limits of its round.
    assert!(
        texts.iter().any(|text| text.contains("总流量 1MB")),
        "{texts:?}"
    );
}

#[test]
fn unavailable_storage_reports_save_failure_without_fake_records() {
    let server = TestServer::start();
    let mut app = start_app_without_storage();
    add_local_address(&mut app, &server);
    app.press("text:开始").unwrap();
    wait_for_requests(&mut app, &server, 3);
    pause(&mut app);
    let before = traffic_text(&app);

    app.press("text:保存").unwrap();
    app.wait_for("text:保存失败，当前测速数据仍保留：当前环境没有可用的应用私有存储目录")
        .unwrap();
    assert!(app.shows("暂无记录。产生有效测速结果后，可点击“保存”。"));
    assert_eq!(traffic_text(&app), before);
    assert!(app.shows("已暂停"));
    wait_enabled(&mut app, "text:保存");
}
