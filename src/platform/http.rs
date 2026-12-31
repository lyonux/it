#[derive(Clone)]
pub struct HttpClient {
    #[cfg(not(target_arch = "wasm32"))]
    client: reqwest::Client,
}

pub struct HttpResponse {
    pub status: u16,
    pub body: HttpBody,
}

pub struct HttpBody {
    #[cfg(not(target_arch = "wasm32"))]
    stream: futures_util::stream::BoxStream<'static, Result<Vec<u8>, String>>,
    #[cfg(target_arch = "wasm32")]
    reader: web_sys::ReadableStreamDefaultReader,
    pending: Vec<u8>,
    offset: usize,
    #[cfg(target_arch = "wasm32")]
    _abort: AbortGuard,
}

impl HttpClient {
    pub fn new() -> Result<Self, String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let client = reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .user_agent(concat!("IT/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|error| format!("无法初始化网络组件：{error}"))?;
            Ok(Self { client })
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(Self {})
        }
    }

    pub async fn get(&self, url: &str) -> Result<HttpResponse, String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let runtime = native_runtime()?;
            let _entered = runtime.handle().enter();
            let response = self
                .client
                .get(url)
                .header(reqwest::header::CACHE_CONTROL, "no-cache")
                .header(reqwest::header::PRAGMA, "no-cache")
                .send()
                .await
                .map_err(|error| format!("请求失败：{error}"))?;
            let status = response.status().as_u16();
            use futures_util::StreamExt;
            let stream = response
                .bytes_stream()
                .map(|chunk| {
                    chunk
                        .map(|bytes| bytes.to_vec())
                        .map_err(|error| format!("读取响应正文失败：{error}"))
                })
                .boxed();
            Ok(HttpResponse {
                status,
                body: HttpBody {
                    stream,
                    pending: Vec::new(),
                    offset: 0,
                },
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.get_web(url).await
        }
    }

    #[cfg(target_arch = "wasm32")]
    async fn get_web(&self, url: &str) -> Result<HttpResponse, String> {
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;
        use web_sys::{RequestCache, RequestInit};

        let window = web_sys::window().ok_or_else(|| "浏览器窗口不可用".to_owned())?;
        if window.location().protocol().ok().as_deref() == Some("https:")
            && url.to_ascii_lowercase().starts_with("http://")
        {
            return Err(
                "当前页面使用 HTTPS，浏览器会拦截 HTTP 测速地址（混合内容限制）".to_owned(),
            );
        }
        let abort = AbortGuard::new()?;
        let init = RequestInit::new();
        init.set_method("GET");
        init.set_cache(RequestCache::NoStore);
        init.set_signal(Some(&abort.controller.signal()));
        let request = web_sys::Request::new_with_str_and_init(url, &init)
            .map_err(|_| "测速 URL 无法用于浏览器请求".to_owned())?;
        let response = JsFuture::from(window.fetch_with_request(&request))
            .await
            .map_err(|error| {
                format!(
                    "请求失败（可能是网络不可用、跨域限制或地址失效）：{}",
                    error.as_string().unwrap_or_else(|| format!("{error:?}"))
                )
            })?
            .dyn_into::<web_sys::Response>()
            .map_err(|_| "浏览器返回了无法识别的响应".to_owned())?;
        let status = response.status();
        let stream = response
            .body()
            .ok_or_else(|| "浏览器响应不支持流式正文".to_owned())?;
        let reader = stream.get_reader();
        let reader: web_sys::ReadableStreamDefaultReader = reader
            .dyn_into()
            .map_err(|_| "浏览器响应读取器不受支持".to_owned())?;
        Ok(HttpResponse {
            status,
            body: HttpBody {
                reader,
                pending: Vec::new(),
                offset: 0,
                _abort: abort,
            },
        })
    }
}

impl HttpBody {
    /// 最多读取 `maximum` 字节；正文结束时返回 `Ok(None)`。
    pub async fn read(&mut self, maximum: usize) -> Result<Option<Vec<u8>>, String> {
        if self.offset == self.pending.len() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                use futures_util::StreamExt;
                match self.stream.next().await {
                    Some(Ok(bytes)) => self.pending = bytes,
                    Some(Err(error)) => return Err(error),
                    None => return Ok(None),
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                use wasm_bindgen::JsCast;
                use wasm_bindgen_futures::JsFuture;

                let result = JsFuture::from(self.reader.read()).await.map_err(|error| {
                    format!(
                        "读取响应正文失败：{}",
                        error.as_string().unwrap_or_else(|| format!("{error:?}"))
                    )
                })?;
                let done = js_sys::Reflect::get(&result, &wasm_bindgen::JsValue::from_str("done"))
                    .ok()
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                if done {
                    return Ok(None);
                }
                let value =
                    js_sys::Reflect::get(&result, &wasm_bindgen::JsValue::from_str("value"))
                        .map_err(|_| "浏览器响应块格式不合法".to_owned())?;
                let bytes = js_sys::Uint8Array::new(&value);
                self.pending = bytes.to_vec();
            }
            self.offset = 0;
            if self.pending.is_empty() {
                return Ok(Some(Vec::new()));
            }
        }
        let end = (self.offset + maximum.max(1)).min(self.pending.len());
        let chunk = self.pending[self.offset..end].to_vec();
        self.offset = end;
        Ok(Some(chunk))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("it-network")
                .build()
                .map_err(|error| format!("无法初始化异步网络运行时：{error}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[cfg(target_arch = "wasm32")]
struct AbortGuard {
    controller: web_sys::AbortController,
}

#[cfg(target_arch = "wasm32")]
impl AbortGuard {
    fn new() -> Result<Self, String> {
        Ok(Self {
            controller: web_sys::AbortController::new()
                .map_err(|_| "无法创建浏览器请求取消器".to_owned())?,
        })
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for AbortGuard {
    fn drop(&mut self) {
        self.controller.abort();
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for HttpBody {
    fn drop(&mut self) {
        self.reader.release_lock();
    }
}
