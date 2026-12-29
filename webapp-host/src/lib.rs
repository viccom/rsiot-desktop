//! webapp-host：单口同源 Web 宿主（桌面客户端用，替代 rsiot-web）。
//!
//! 一个 origin 托管三套外置前端并反代各自 API，供 iframe 无重登、无闪断切换：
//! - `/`             → `mounts["admin"]`（SPA fallback）+ `/api/rsiot/*`、`/api/gw/login` → rs-iot 核心
//! - `/hmi/*`        → `mounts["hmi"]`（资源本就 `/hmi/assets|models`）
//! - `/sim/*`        → `mounts["sim"]`（控制台副本，资源 `/sim/assets`，API 前缀 `/api/sim`）
//! - `/__shell`/其余 → 外壳页（顶部导航 + 单 iframe）
//!
//! 反代路径语义（与 rsiot-web 同形）：`/api/rsiot/api/v1/x` → 核心 `/api/v1/x`；
//! `/api/gw/login` → 核心 `/api/v1/user/login`；`/api/sim/x` → simulator `/api/v1/x`。
//! 未知 `/api/*` 一律 404（不回落 SPA HTML）；`?token=<jwt>` 转 `Authorization: Bearer`
//! 并从上游 URL 摘除（EventSource 刷新场景，同 rsiot-web）。
//!
//! 配置来自 `console.toml`（`[host]` 段，见 `packaging/console.toml`）。

pub mod control;

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::Router;
use serde::Deserialize;

/// 上游请求超时（约束「请求上行 + 响应头到达」；响应体流式阶段不设超时，SSE 可长连）。
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(30);

/// 宿主配置（`[host]` 段）。
#[derive(Debug, Clone, Deserialize, Default)]
pub struct HostConfig {
    #[serde(default)]
    pub listen: Option<String>,
    #[serde(default)]
    pub rsiot_base: Option<String>,
    #[serde(default)]
    pub simulator_base: Option<String>,
    #[serde(default)]
    pub mounts: BTreeMap<String, String>,
}

impl HostConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let value: toml::Value = toml::from_str(&text)?;
        let host = value
            .get("host")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing [host] section in {}", path.display()))?;
        Ok(host.try_into()?)
    }

    pub fn listen(&self) -> String {
        std::env::var("RSIOT_HOST_LISTEN")
            .ok()
            .or_else(|| self.listen.clone())
            .unwrap_or_else(|| "127.0.0.1:21010".into())
    }
}

#[derive(Clone)]
pub struct HostState {
    pub base_dir: PathBuf,
    pub mounts: BTreeMap<String, String>,
    pub rsiot_base: String,
    pub simulator_base: String,
    /// 实际监听地址（`[host].listen` / `RSIOT_HOST_LISTEN`）：本机安全闸据此核对 `Host`/`Origin`。
    pub listen: String,
    pub client: reqwest::Client,
}

impl HostState {
    pub fn new(config: &HostConfig, base_dir: PathBuf) -> anyhow::Result<Arc<Self>> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .build()?;
        Ok(Arc::new(Self {
            base_dir,
            listen: config.listen(),
            mounts: config.mounts.clone(),
            rsiot_base: config
                .rsiot_base
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:21000".into())
                .trim_end_matches('/')
                .to_string(),
            simulator_base: config
                .simulator_base
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:21030".into())
                .trim_end_matches('/')
                .to_string(),
            client,
        }))
    }

    /// 挂载点解析：绝对路径原样使用（首启生成的 host.toml 即此形态）；相对路径按
    /// 配置文件所在目录解析（包内 `web/admin` 等）。
    fn dir(&self, key: &str) -> Option<PathBuf> {
        let value = self.mounts.get(key)?;
        let path = PathBuf::from(value);
        Some(if path.is_absolute() {
            path
        } else {
            self.base_dir.join(value.trim_start_matches('/'))
        })
    }
}

fn shell_html(entries: &[(String, String)]) -> String {
    let tabs: String = entries
        .iter()
        .enumerate()
        .map(|(i, (title, url))| {
            format!(
                r#"<button data-url="{url}" class="{}" onclick="show('{url}',this)">{title}</button>"#,
                if i == 0 { "active" } else { "" }
            )
        })
        .collect();
    let first = entries
        .first()
        .map(|(_, u)| u.as_str())
        .unwrap_or("about:blank");
    format!(
        r#"<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8">
<title>rs-iot 桌面</title><style>
html,body{{margin:0;height:100%;font:14px/1.4 system-ui,sans-serif}}
#bar{{display:flex;gap:4px;padding:6px 10px;background:#1f2937;color:#e5e7eb}}
#bar button{{background:#374151;color:#e5e7eb;border:0;padding:6px 14px;border-radius:6px;cursor:pointer}}
#bar button.active{{background:#2563eb}}
#frame{{width:100%;height:calc(100% - 44px);border:0;display:block}}
</style></head><body>
<div id="bar">{tabs}</div>
<iframe id="frame" src="{first}" referrerpolicy="same-origin"></iframe>
<script>
function show(url,btn){{document.getElementById('frame').src=url;
for(const b of document.querySelectorAll('#bar button'))b.classList.remove('active');
btn.classList.add('active');}}
</script></body></html>"#
    )
}

/// 构建路由器（测试直接驱动）。
///
/// `config_path`：`/__ctl/*` 控制面用它读 `console.toml`（桌面壳同源外壳页调 `/__ctl/snapshot` 等）。
/// `entries` 用于**退路**内嵌外壳页（`/__shell_embedded`，无 shell 目录时使用）。
pub fn build_router(
    state: Arc<HostState>,
    entries: Vec<(String, String)>,
    config_path: std::path::PathBuf,
) -> Router {
    let embedded = Arc::new(shell_html(&entries));
    let st = state.clone();
    let st_shell = state.clone();
    Router::new()
        // 宿主同源外壳页（顶层直载；与 HMI/管理台同源 → 无跨站 cookie 问题）。
        .route(
            "/__shell",
            get(move |req: Request<Body>| {
                let st = st_shell.clone();
                async move { shell_page(st, req).await }
            }),
        )
        // 外壳页的静态资产（/__shell/app.js|app.css）：同 handler，按剩余路径取文件。
        .route(
            "/__shell/{*rest}",
            get({
                let st_assets = state.clone();
                move |req: Request<Body>| {
                    let st = st_assets.clone();
                    async move { shell_page(st, req).await }
                }
            }),
        )
        // 退路：内嵌简易外壳页（无 webapp-host/shell 资产时）。
        .route(
            "/__shell_embedded",
            any(move || {
                let embedded = embedded.clone();
                async move {
                    Response::builder()
                        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                        .header(header::CACHE_CONTROL, "no-cache")
                        .body(Body::from(embedded.to_string()))
                        .unwrap()
                }
            }),
        )
        // 控制面（进程编排，直调 rsiot-desktop-core）。
        .nest("/__ctl", crate::control::router(config_path))
        .fallback(any(move |req: Request<Body>| {
            let st = st.clone();
            async move { route(st, req).await }
        }))
        // 本机安全闸（2026-12-29 审查）：Host 白名单防 DNS rebinding；/__ctl 变更请求要求同源 Origin
        // + JSON 内容类型，防任意网页跨站伪造停服务/退出（已用 curl 复现）。详见 [`local_only_guard`]。
        .layer(from_fn_with_state(state.clone(), local_only_guard))
}

/// 本机宿主的安全闸（两道，2026-12-29 审查发现并复现）：
///
/// 1. **`Host` 白名单——防 DNS rebinding。** 恶意网页把 `evil.com` 解析到 127.0.0.1 后向本宿主发请求，
///    请求的 `Host` 仍是 `evil.com:21010`；不在白名单即 403，读不到 `/__ctl/snapshot`（随机口令）等本机接口。
///    缺省监听 `127.0.0.1:21010` 时放行 {listen, 127.0.0.1:port, localhost:port, [::1]:port}；监听通配地址
///    （`0.0.0.0` / `::`，局域网访问）无法枚举主机名，只核对端口。缺失 `Host`（HTTP/1.0 客户端 / 测试）
///    视为非浏览器客户端放行——浏览器发不出没有 Host 的请求。
/// 2. **`/__ctl/*` 变更请求（非 GET/HEAD）要求 `Content-Type: application/json` 且 `Origin`（若有）同源——防 CSRF。**
///    浏览器对 `fetch(mode:'no-cors')` / 表单提交这类「简单请求」不发预检；简单请求的内容类型只能是
///    text/plain、multipart、urlencoded——要求 JSON 本身就挡住了它们；`Origin` 同源核对是第二道。
///    外壳页同源 `fetch` 两项都带；`rsiotctl`/curl 不发 `Origin` 也可，但必须带 JSON 内容类型。
async fn local_only_guard(
    State(st): State<Arc<HostState>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if let Some(host) = req
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    {
        if !host_allowed(host, &st.listen) {
            return (StatusCode::FORBIDDEN, "host not allowed").into_response();
        }
    }
    let path = req.uri().path();
    if path.starts_with("/__ctl") && req.method() != Method::GET && req.method() != Method::HEAD {
        // 先判 Origin（跨站 → 403，语义准确、便于排障），再判内容类型（简单请求 → 415）。
        if let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
        {
            if !origin_allowed(origin, &st.listen) {
                return (StatusCode::FORBIDDEN, "cross-origin request rejected").into_response();
            }
        }
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            });
        if !is_json {
            return (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "application/json required",
            )
                .into_response();
        }
    }
    next.run(req).await
}

fn is_wildcard_host(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::" | "[::]")
}

/// `Host` 头是否属于本宿主自己：等于监听地址，或（非通配监听时）是同一端口的回环写法。
fn host_allowed(host: &str, listen: &str) -> bool {
    let host = host.trim();
    if host.eq_ignore_ascii_case(listen.trim()) {
        return true;
    }
    let Some((listen_host, port)) = listen.trim().rsplit_once(':') else {
        return false;
    };
    if is_wildcard_host(listen_host) {
        return host
            .rsplit_once(':')
            .is_some_and(|(_, candidate)| candidate == port);
    }
    [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
    .iter()
    .any(|candidate| host.eq_ignore_ascii_case(candidate))
}

/// `Origin`（`http://host[:port]`）是否同源：剥掉 `http://` 后按 Host 规则核对；非 http 一律拒绝。
fn origin_allowed(origin: &str, listen: &str) -> bool {
    origin
        .trim()
        .strip_prefix("http://")
        .is_some_and(|authority| host_allowed(authority, listen))
}

/// `/__shell` 及其资产：`webapp-host/shell/{index.html,app.js,app.css}`（相对 `[host.mounts].shell`
/// 或包内 `webapp-host/shell`）。资产缺失时退回落盘内嵌简易页。
async fn shell_page(st: Arc<HostState>, req: Request<Body>) -> Response {
    let dir = st.dir("shell").or_else(|| {
        let guess = st.base_dir.join("shell");
        guess.is_dir().then_some(guess)
    });
    let Some(dir) = dir else {
        return (StatusCode::NOT_FOUND, "shell assets not found").into_response();
    };
    let rel = req.uri().path();
    let rel = if rel == "/__shell" {
        "/index.html"
    } else {
        rel.strip_prefix("/__shell").unwrap_or(rel)
    };
    let rel = rel.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    // 与 serve_dir 同一道闸：`..`/绝对路径/反斜杠/NUL 一律 400。2026-12-29 审查复现：
    // `GET /__shell/../console.toml` 曾 200 返回包根配置（含 DMP token 与 admin 口令）。
    if !is_safe_rel(rel) {
        return (StatusCode::BAD_REQUEST, "invalid path").into_response();
    }
    let path = dir.join(rel);
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            Response::builder()
                .header(header::CONTENT_TYPE, mime.as_ref())
                .header(header::CACHE_CONTROL, "no-cache")
                .body(Body::from(bytes))
                .unwrap()
        }
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// 按路径段边界剥前缀：`/hmi`/`/hmi/x` 命中，`/hmix` 不命中。返回剩余部分（空或 `/...`）。
fn strip_prefix_boundary<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if path == prefix {
        return Some("");
    }
    path.strip_prefix(prefix)
        .filter(|rest| rest.starts_with('/'))
}

async fn route(st: Arc<HostState>, req: Request<Body>) -> Response {
    let path = req.uri().path().to_string();
    if path == "/api/gw/login" {
        let base = st.rsiot_base.clone();
        return proxy(st, req, "/api/v1/user/login", &base).await;
    }
    // 管理台/HMI 契约：前端已带 `/api/v1`（如 /api/rsiot/api/v1/rtdatas），
    // 宿主只剥 `/api/rsiot` → 直接发核心（与 rsiot-web nest 剥前缀同语义）。
    if let Some(rest) = strip_prefix_boundary(&path, "/api/rsiot") {
        let target = if rest.is_empty() { "/" } else { rest };
        let base = st.rsiot_base.clone();
        return proxy(st, req, target, &base).await;
    }
    // 仿真台副本契约：副本把 `/api/v1` 重定为 `/api/sim`，宿主补回 `/api/v1`。
    if let Some(rest) = strip_prefix_boundary(&path, "/api/sim") {
        let target = format!("/api/v1{rest}");
        let base = st.simulator_base.clone();
        return proxy(st, req, &target, &base).await;
    }
    if path == "/api" || path.starts_with("/api/") {
        return (StatusCode::NOT_FOUND, "unknown api prefix").into_response();
    }
    if let Some(rest) = strip_prefix_boundary(&path, "/hmi") {
        return serve_dir(st, req, "hmi", rest).await;
    }
    if let Some(rest) = strip_prefix_boundary(&path, "/sim") {
        return serve_dir(st, req, "sim", rest).await;
    }
    serve_dir(st, req, "admin", &path).await
}

async fn serve_dir(st: Arc<HostState>, req: Request<Body>, key: &str, rest: &str) -> Response {
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD")],
            "method not allowed",
        )
            .into_response();
    }
    let Some(root) = st.dir(key) else {
        return (StatusCode::NOT_FOUND, format!("mount {key} not configured")).into_response();
    };
    let rel = rest.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if !is_safe_rel(rel) {
        return (StatusCode::BAD_REQUEST, "invalid path").into_response();
    }
    let candidate = root.join(rel);
    if candidate.is_file() {
        return file_response(&candidate, method == Method::HEAD, req.headers());
    }
    // 带扩展名的路径视为静态文件缺失 → 404（防断链资源被当 HTML 返致控制台报错）。
    if rel
        .rsplit('/')
        .next()
        .is_some_and(|last| last.contains('.'))
    {
        return (StatusCode::NOT_FOUND, format!("{key}: {rel} not found")).into_response();
    }
    // SPA fallback：非文件路径回 index.html，交给前端 vue-router / history 路由。
    let fallback = root.join("index.html");
    if fallback.is_file() {
        return file_response(&fallback, method == Method::HEAD, req.headers());
    }
    (
        StatusCode::NOT_FOUND,
        format!("{key}: index.html not found"),
    )
        .into_response()
}

/// 相对路径安全：拒绝 `..`、绝对路径、反斜杠与 NUL（防穿越出挂载根）。
fn is_safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains('\\')
        && !rel.contains('\0')
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// 磁盘静态响应：每次现读（改 dist 即生效），`no-cache` + 内容弱 ETag/304，HEAD 空体。
///
/// 统一 `no-cache` 而非 `immutable`：三套 dist 混用内容哈希名（admin/hmi）与固定名
/// （sim `assets/app.js`），固定名标 immutable 会让升级后浏览器长期持旧文件。
fn file_response(path: &Path, is_head: bool, req_headers: &HeaderMap) -> Response {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("read: {e}")).into_response(),
    };
    let ct = mime_guess::from_path(path)
        .first_or_octet_stream()
        .to_string();
    let etag = weak_etag(&bytes);
    if req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag))
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::empty())
            .unwrap();
    }
    let len = bytes.len();
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, ct)
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::ETAG, etag)
        .header(header::CONTENT_LENGTH, len);
    if is_head {
        builder = builder.status(StatusCode::OK);
        return builder.body(Body::empty()).unwrap();
    }
    builder
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn weak_etag(bytes: &[u8]) -> HeaderValue {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    let tag = format!("W/\"{}-{:016x}\"", bytes.len(), h.finish());
    HeaderValue::from_str(&tag).unwrap_or_else(|_| HeaderValue::from_static("W/\"0\""))
}

async fn proxy(st: Arc<HostState>, req: Request<Body>, target: &str, base: &str) -> Response {
    let method = req.method().clone();
    let raw_query = req.uri().query().unwrap_or("").to_string();
    // EventSource 刷新场景的 ?token=<jwt>：转成 Authorization: Bearer，并从上游 URL 摘除
    //（防 JWT 泄漏到上游日志）；无 token 时原样透传入站 Authorization（同 rsiot-web A5）。
    let inbound_jwt = extract_query_token(&raw_query).filter(|t| !t.is_empty());
    let clean_query = strip_token_from_query(&raw_query);
    let url = if clean_query.is_empty() {
        format!("{base}{target}")
    } else {
        format!("{base}{target}?{clean_query}")
    };

    let req_headers = req.headers().clone();
    let drop_headers = hop_drop_set(&req_headers);
    let client_auth = req_headers.get(header::AUTHORIZATION).cloned();
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("read body: {e}")).into_response(),
    };
    let mut out = st.client.request(method, &url);
    for (k, v) in req_headers.iter() {
        if drop_headers.contains(k.as_str())
            || k == header::HOST
            || k == header::CONTENT_LENGTH
            || k == header::AUTHORIZATION
        {
            continue;
        }
        out = out.header(k, v);
    }
    if let Some(jwt) = inbound_jwt {
        match HeaderValue::from_str(&format!("Bearer {jwt}")) {
            Ok(hv) => out = out.header(header::AUTHORIZATION, hv),
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid token characters").into_response(),
        }
    } else if let Some(v) = client_auth {
        out = out.header(header::AUTHORIZATION, v);
    }
    let send = out.body(body).send();
    let upstream = match tokio::time::timeout(UPSTREAM_TIMEOUT, send).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            return (StatusCode::BAD_GATEWAY, format!("proxy {url}: {e}")).into_response()
        }
        Err(_) => {
            tracing::warn!(%url, timeout_s = UPSTREAM_TIMEOUT.as_secs(), "upstream timed out");
            return (StatusCode::GATEWAY_TIMEOUT, "upstream timeout").into_response();
        }
    };
    let status = upstream.status();
    let resp_headers = upstream.headers().clone();
    let is_sse = resp_headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/event-stream"));
    let stream = upstream.bytes_stream();
    let mut builder = Response::builder().status(status);
    {
        let hm = builder.headers_mut().unwrap();
        for (k, v) in resp_headers.iter() {
            if is_hop_header(k.as_str()) {
                continue;
            }
            hm.append(k, v.clone());
        }
        if is_sse {
            hm.insert("x-accel-buffering", HeaderValue::from_static("no"));
        }
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn is_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    )
}

/// 请求头摘除集合 = 固定 hop-by-hop ∪ `Connection:` 点名头（RFC 7230 §6.1，同 rsiot-web A14）。
fn hop_drop_set(headers: &HeaderMap) -> HashSet<String> {
    let mut drop: HashSet<String> = [
        "host",
        "connection",
        "proxy-authorization",
        "proxy-authenticate",
        "te",
        "trailers",
        "transfer-encoding",
        "upgrade",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    for value in headers.get_all(header::CONNECTION).iter() {
        if let Ok(s) = value.to_str() {
            for token in s.split(',') {
                let t = token.trim().to_ascii_lowercase();
                if !t.is_empty() {
                    drop.insert(t);
                }
            }
        }
    }
    drop
}

fn extract_query_token(query: &str) -> Option<String> {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("token=").map(str::to_string))
}

fn strip_token_from_query(query: &str) -> String {
    query
        .split('&')
        .filter(|kv| !kv.is_empty() && !kv.starts_with("token="))
        .collect::<Vec<_>>()
        .join("&")
}

/// 解析配置路径：`--config <path>` / `-c <path>` / 位置参数，其次 `RSIOT_HOST_CONFIG`，
/// 最后 cwd 下 `console.toml`。返回 `Ok(None)` 表示 `--help`。
pub fn resolve_config_path<I>(args: I, env: Option<String>) -> anyhow::Result<Option<PathBuf>>
where
    I: IntoIterator<Item = String>,
{
    let mut it = args.into_iter();
    let mut path = None;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" | "-c" => {
                let value = it
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("{arg} 需要路径参数"))?;
                path = Some(PathBuf::from(value));
            }
            "-h" | "--help" => return Ok(None),
            _ => path = Some(PathBuf::from(arg)),
        }
    }
    let path = path
        .or_else(|| env.filter(|v| !v.trim().is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("console.toml"));
    Ok(Some(path))
}

/// 从 `console.toml` 取外壳导航条目（`[[web_entries]]`）。
#[derive(Debug, Clone, Default)]
pub struct LauncherEntries {
    pub entries: Vec<(String, String)>,
}

pub fn read_entries(path: &Path) -> LauncherEntries {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default)]
        web_entries: Vec<E>,
    }
    #[derive(Deserialize)]
    struct E {
        title: String,
        url: String,
    }
    match std::fs::read_to_string(path)
        .ok()
        .and_then(|t| toml::from_str::<Raw>(&t).ok())
    {
        Some(raw) => LauncherEntries {
            entries: raw
                .web_entries
                .into_iter()
                .map(|e| (e.title, e.url))
                .collect(),
        },
        None => LauncherEntries::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundary_prefix_matching() {
        assert_eq!(strip_prefix_boundary("/hmi", "/hmi"), Some(""));
        assert_eq!(strip_prefix_boundary("/hmi/", "/hmi"), Some("/"));
        assert_eq!(strip_prefix_boundary("/hmi/a.js", "/hmi"), Some("/a.js"));
        assert_eq!(strip_prefix_boundary("/hmix/a.js", "/hmi"), None);
        assert_eq!(
            strip_prefix_boundary("/api/rsiot/api/v1", "/api/rsiot"),
            Some("/api/v1")
        );
        assert_eq!(strip_prefix_boundary("/api/rsiotx", "/api/rsiot"), None);
    }

    #[test]
    fn path_safety_rejects_traversal_and_absolute() {
        assert!(is_safe_rel("index.html"));
        assert!(is_safe_rel("assets/app.js"));
        assert!(!is_safe_rel("../admin/index.html"));
        assert!(!is_safe_rel("assets/../../x"));
        assert!(!is_safe_rel("/etc/passwd"));
        assert!(!is_safe_rel("a\\b"));
        assert!(!is_safe_rel(""));
    }

    #[test]
    fn host_allowlist_blocks_rebinding_and_allows_loopback_spellings() {
        let listen = "127.0.0.1:21010";
        for ok in [
            "127.0.0.1:21010",
            "localhost:21010",
            "[::1]:21010",
            "127.0.0.1:21010".to_string().as_str(),
        ] {
            assert!(host_allowed(ok, listen), "{ok} 应放行");
        }
        for bad in [
            "evil.example:21010",
            "127.0.0.1",
            "127.0.0.1:8080",
            "localhost",
            "10.0.0.5:21010",
        ] {
            assert!(
                !host_allowed(bad, listen),
                "{bad} 应拒绝（DNS rebinding / 端口漂移）"
            );
        }
        // 通配监听：无法枚举主机名，只核对端口
        assert!(host_allowed("192.168.1.9:21010", "0.0.0.0:21010"));
        assert!(!host_allowed("evil.example:8080", "0.0.0.0:21010"));
    }

    #[test]
    fn origin_allowlist_requires_http_same_host() {
        let listen = "127.0.0.1:21010";
        assert!(origin_allowed("http://127.0.0.1:21010", listen));
        assert!(origin_allowed("http://localhost:21010", listen));
        assert!(
            !origin_allowed("http://evil.example:21010", listen),
            "跨域 Origin 必须拒绝"
        );
        assert!(
            !origin_allowed("https://127.0.0.1:21010", listen),
            "本宿主只有 http"
        );
        assert!(
            !origin_allowed("null", listen),
            "file:// / 沙箱页的 Origin: null 必须拒绝"
        );
    }

    #[test]
    fn query_token_helpers() {
        assert_eq!(extract_query_token("a=1&token=QRY"), Some("QRY".into()));
        assert_eq!(extract_query_token("a=1"), None);
        assert_eq!(strip_token_from_query("a=1&token=QRY&b=2"), "a=1&b=2");
        assert_eq!(strip_token_from_query("token=QRY"), "");
        assert_eq!(strip_token_from_query("a=1"), "a=1");
    }

    #[test]
    fn config_path_supports_flag_positional_env_and_help() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            resolve_config_path(args(&["--config", "data/host.toml"]), None)
                .unwrap()
                .unwrap(),
            PathBuf::from("data/host.toml")
        );
        assert_eq!(
            resolve_config_path(args(&["-c", "x.toml"]), None)
                .unwrap()
                .unwrap(),
            PathBuf::from("x.toml")
        );
        assert_eq!(
            resolve_config_path(args(&["pos.toml"]), Some("env.toml".into()))
                .unwrap()
                .unwrap(),
            PathBuf::from("pos.toml"),
            "位置参数优先于环境变量"
        );
        assert_eq!(
            resolve_config_path(args(&[]), Some("env.toml".into()))
                .unwrap()
                .unwrap(),
            PathBuf::from("env.toml")
        );
        assert_eq!(
            resolve_config_path(args(&[]), Some("  ".into()))
                .unwrap()
                .unwrap(),
            PathBuf::from("console.toml"),
            "空环境变量回落默认值"
        );
        assert!(resolve_config_path(args(&["--help"]), None)
            .unwrap()
            .is_none());
        assert!(resolve_config_path(args(&["--config"]), None).is_err());
    }

    #[test]
    fn hop_drop_set_includes_connection_named_headers() {
        let mut h = HeaderMap::new();
        h.insert(
            header::CONNECTION,
            HeaderValue::from_static("X-Hop, keep-alive"),
        );
        let drop = hop_drop_set(&h);
        assert!(drop.contains("x-hop"));
        assert!(drop.contains("keep-alive"));
        assert!(drop.contains("connection"));
        assert!(!drop.contains("authorization"));
    }
}
