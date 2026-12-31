#![cfg(not(target_arch = "wasm32"))]

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;

struct TestServer {
    address: SocketAddr,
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
        let stop = Arc::new(AtomicBool::new(false));
        let handle = {
            let requests = Arc::clone(&requests);
            let active = Arc::clone(&active);
            let max_active = Arc::clone(&max_active);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let requests = Arc::clone(&requests);
                            let active = Arc::clone(&active);
                            let max_active = Arc::clone(&max_active);
                            thread::spawn(move || {
                                serve(stream, requests, active, max_active);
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
            requests,
            active,
            max_active,
            stop,
            handle: Some(handle),
        }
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
    active.fetch_sub(1, Ordering::SeqCst);
}

fn start_app() -> Headless {
    Headless::start(EngineConfig::new(Root::of::<infra_tool::App>())).unwrap()
}

fn add_local_address(app: &mut Headless, url: &str) {
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.press("label:编辑测速地址").unwrap();
    app.press("text:添加地址").unwrap();
    app.type_text("label:地址名称", "本地受控节点").unwrap();
    app.type_text("label:测速 URL", url).unwrap();
    app.press("text:添加").unwrap();
    app.wait_for("text:本地受控节点").unwrap();
}

fn wait_for_requests(app: &mut Headless, server: &TestServer, target: usize) {
    for _ in 0..200 {
        if server.request_count() >= target {
            return;
        }
        app.run_for(Duration::from_millis(50)).unwrap();
    }
    panic!(
        "only {} requests; screen: {:?}",
        server.request_count(),
        app.screen().texts()
    );
}

#[test]
fn loops_downloads_pauses_and_saves_an_immutable_history_snapshot() {
    let server = TestServer::start();
    let mut app = start_app();
    add_local_address(&mut app, &server.url());
    app.press("text:开始").unwrap();
    wait_for_requests(&mut app, &server, 3);
    assert!(server.max_active() <= 8);

    app.press("text:暂停").unwrap();
    app.wait_for("text:继续").unwrap();
    app.run_for(Duration::from_millis(200)).unwrap();
    let stopped_at = server.request_count();
    app.run_for(Duration::from_millis(300)).unwrap();
    assert_eq!(server.request_count(), stopped_at);
    assert!(app.enabled("text:保存").unwrap());

    app.press("text:保存").unwrap();
    app.wait_for("text:测速记录已保存；当前测速未改变").unwrap();
    app.press("label:查看已保存测速记录").unwrap();
    let timestamp = app
        .screen()
        .texts()
        .into_iter()
        .find(|text| text.ends_with("UTC"))
        .expect("saved record timestamp in the opened selector");
    app.press(format!("text:{timestamp}")).unwrap();
    app.wait_for("text:历史记录").unwrap();
    app.wait_for("text:返回当前测速").unwrap();
    app.press("text:返回当前测速").unwrap();
    app.wait_for("text:继续").unwrap();
}

#[test]
fn total_limit_stops_requests_and_confirmed_reset_preserves_custom_addresses() {
    let server = TestServer::start();
    let mut app = start_app();
    add_local_address(&mut app, &server.url());
    app.press("label:总流量限制").unwrap();
    app.clear("label:总流量数值").unwrap();
    app.type_text("label:总流量数值", "1").unwrap();
    app.press("label:总流量单位").unwrap();
    app.press("text:KB").unwrap();
    app.press("text:开始").unwrap();
    app.wait_for("text:已达到流量上限").unwrap();
    app.wait_for("text:本轮累计有效流量：1.00 KB").unwrap();

    app.run_for(Duration::from_millis(200)).unwrap();
    let stopped_at = server.request_count();
    app.press("text:开始").unwrap();
    app.wait_for("text:本轮累计流量已达到当前上限；可提高上限后继续，或重置后开始新轮")
        .unwrap();
    app.run_for(Duration::from_millis(200)).unwrap();
    assert_eq!(server.request_count(), stopped_at);

    app.press("text:重置").unwrap();
    app.press("text:确认重置").unwrap();
    app.wait_for("text:开始").unwrap();
    app.wait_for("text:本轮累计有效流量：-").unwrap();
    app.wait_for("text:Cloudflare Speed").unwrap();
    app.press("label:编辑测速地址").unwrap();
    app.wait_for("text:本地受控节点").unwrap();
}
