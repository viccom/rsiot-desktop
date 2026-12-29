//! 单口同源宿主行为测试：前缀静态 + SPA fallback + 反代路径映射 + 安全边界。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use tower::ServiceExt;
use webapp_host::{build_router, HostConfig, HostState};

/// 建临时前端目录（admin/hmi/sim 各一个 index.html + 一个资源文件）。
fn fixtures() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-webapp-host-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    for (key, marker) in [("admin", "ADMIN"), ("hmi", "HMI"), ("sim", "SIM")] {
        let d = dir.join(key);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("index.html"), format!("<html>{marker}</html>")).unwrap();
    }
    std::fs::create_dir_all(dir.join("hmi/assets")).unwrap();
    std::fs::write(dir.join("hmi/assets/app.js"), "// hmi asset").unwrap();
    std::fs::create_dir_all(dir.join("admin/assets")).unwrap();
    std::fs::write(dir.join("admin/assets/app.js"), "// admin asset").unwrap();
    dir
}

fn state_with_bases(dir: PathBuf, rsiot_base: &str, simulator_base: &str) -> Arc<HostState> {
    let cfg = HostConfig {
        listen: Some("127.0.0.1:21010".into()),
        rsiot_base: Some(rsiot_base.into()),
        simulator_base: Some(simulator_base.into()),
        mounts: [("admin", "admin"), ("hmi", "hmi"), ("sim", "sim")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    };
    HostState::new(&cfg, dir).unwrap()
}

fn state(dir: PathBuf) -> Arc<HostState> {
    state_with_bases(dir, "http://127.0.0.1:21000", "http://127.0.0.1:21030")
}

async fn get(app: axum::Router, path: &str) -> (StatusCode, HeaderMap, String) {
    let resp = app
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, headers, String::from_utf8_lossy(&body).to_string())
}

// ---- 记录型上游：验证前缀语义（/api/rsiot/* 不双拼、/api/sim/* → /api/v1/*）----

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: String,
}

type SeenLog = Arc<Mutex<Vec<Seen>>>;

async fn spawn_upstream() -> (String, SeenLog) {
    let log: SeenLog = Arc::default();
    let rec = log.clone();
    let app = Router::new().fallback(move |req: Request<Body>| {
        let rec = rec.clone();
        async move {
            let method = req.method().to_string();
            let path = req.uri().path().to_string();
            let query = req.uri().query().unwrap_or("").to_string();
            let headers = req
                .headers()
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
                .collect();
            let body = axum::body::to_bytes(req.into_body(), 1 << 20)
                .await
                .unwrap();
            rec.lock().unwrap().push(Seen {
                method,
                path,
                query,
                headers,
                body: String::from_utf8_lossy(&body).to_string(),
            });
            axum::response::Response::builder()
                .status(200)
                .header("content-type", "text/plain")
                .body(Body::from("upstream-ok"))
                .unwrap()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), log)
}

#[tokio::test]
async fn proxy_maps_api_prefixes_without_double_v1() {
    let (base, log) = spawn_upstream().await;
    let app = build_router(
        state_with_bases(fixtures(), &base, &base),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );

    // 管理台/ HMI 契约：/api/rsiot/api/v1/... → 核心 /api/v1/...（不是 /api/v1/api/v1/...）
    let (s, _, b) = get(app.clone(), "/api/rsiot/api/v1/rtdatas?limit=5").await;
    assert_eq!(s, StatusCode::OK, "body={b}");
    assert_eq!(b, "upstream-ok");

    // 登录：/api/gw/login → 核心 /api/v1/user/login（POST + body 原样）
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/gw/login")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 仿真台副本：/api/sim/<rest> → simulator /api/v1/<rest>
    let (s, _, _) = get(app.clone(), "/api/sim/config/plant?fresh=1").await;
    assert_eq!(s, StatusCode::OK);

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "三次请求都应命中上游: {seen:?}");
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].path, "/api/v1/rtdatas", "不得双拼 /api/v1");
    assert_eq!(seen[0].query, "limit=5");
    assert_eq!(seen[1].method, "POST");
    assert_eq!(seen[1].path, "/api/v1/user/login");
    assert_eq!(seen[1].body, r#"{"username":"admin"}"#);
    assert_eq!(seen[2].path, "/api/v1/config/plant");
    assert_eq!(seen[2].query, "fresh=1");
}

#[tokio::test]
async fn proxy_converts_query_token_to_bearer_and_strips_it() {
    let (base, log) = spawn_upstream().await;
    let app = build_router(
        state_with_bases(fixtures(), &base, &base),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );

    // 无 query token → 原样透传 Authorization 一份
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/rsiot/api/v1/events")
                .header("authorization", "Bearer HDR")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 有 query token → 以它为准（EventSource 刷新场景），且从上游 URL 摘除
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/rsiot/api/v1/events?token=QRY&x=1")
                .header("authorization", "Bearer HDR")
                .header("cookie", "token=OLD")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let seen = log.lock().unwrap().clone();
    let auths = |i: usize| -> Vec<String> {
        seen[i]
            .headers
            .iter()
            .filter(|(n, _)| n == "authorization")
            .map(|(_, v)| v.clone())
            .collect()
    };
    assert_eq!(auths(0), vec!["Bearer HDR"]);
    assert_eq!(auths(1), vec!["Bearer QRY"], "query token 优先且仅一份");
    assert_eq!(seen[1].query, "x=1", "token= 必须从上游 query 摘除");
}

#[tokio::test]
async fn unknown_api_prefix_is_404_not_spa_html() {
    let app = build_router(
        state(fixtures()),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, b) = get(app, "/api/unknown/thing").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "未知 /api 前缀不应回落 SPA: {b}");
}

// ---- 既有行为（静态 / SPA / 挂载边界 / 外壳 / 502）----

#[tokio::test]
async fn admin_serves_index_and_assets_and_spa_fallback() {
    let app = build_router(
        state(fixtures()),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, b) = get(app.clone(), "/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("ADMIN"), "root → admin index: {b}");

    let (s, _, b) = get(app.clone(), "/assets/app.js").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("admin asset"), "admin asset: {b}");

    // SPA fallback：未知路径回退 admin/index.html
    let (s, _, b) = get(app.clone(), "/some/deep/route").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("ADMIN"), "SPA fallback → admin index: {b}");

    // 段边界：/hmix 不是 /hmi 挂载，应回落 admin SPA
    let (s, _, b) = get(app, "/hmix").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("ADMIN"), "/hmix 不该命中 /hmi: {b}");
}

#[tokio::test]
async fn hmi_prefix_serves_its_own_site() {
    let app = build_router(
        state(fixtures()),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, b) = get(app.clone(), "/hmi/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("HMI"), "hmi index: {b}");
    let (s, _, b) = get(app, "/hmi/assets/app.js").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("hmi asset"), "hmi asset: {b}");
}

#[tokio::test]
async fn sim_prefix_serves_its_own_site() {
    let app = build_router(
        state(fixtures()),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, b) = get(app, "/sim/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("SIM"), "sim index: {b}");
}

#[tokio::test]
async fn path_traversal_and_methods_are_rejected() {
    let app = build_router(
        state(fixtures()),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, _) = get(app.clone(), "/hmi/../admin/index.html").await;
    assert_ne!(s, StatusCode::OK, "traversal must not escape mount");
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/hmi/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);

    // 缺失的带扩展名资源 404，不回落 SPA HTML（否则前端把 HTML 当 JS 解析）
    let (s, _, b) = get(app, "/hmi/assets/missing.js").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "missing asset body={b}");
}

#[tokio::test]
async fn static_etag_304_and_head() {
    let app = build_router(
        state(fixtures()),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, headers, b) = get(app.clone(), "/hmi/assets/app.js").await;
    assert_eq!(s, StatusCode::OK);
    let etag = headers
        .get("etag")
        .expect("静态资源应带 ETag")
        .to_str()
        .unwrap()
        .to_string();
    assert!(!b.is_empty());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/hmi/assets/app.js")
                .header("if-none-match", &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(body.is_empty(), "304 必须无体");

    let resp = app
        .oneshot(
            Request::builder()
                .method("HEAD")
                .uri("/hmi/assets/app.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().contains_key("content-length"));
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(body.is_empty(), "HEAD 必须无体");
}

#[tokio::test]
async fn absolute_mounts_are_used_as_is_and_relative_follow_config_dir() {
    // 首启生成的 host.toml 位于 data/，挂载点是绝对路径；包内 console.toml 用相对路径。
    let fixtures = fixtures();
    let cfg = |mounts: BTreeMap<String, String>| HostConfig {
        listen: None,
        rsiot_base: None,
        simulator_base: None,
        mounts,
    };
    // 绝对挂载：base_dir 故意指到一个不存在的目录，仍须命中
    let mut mounts = BTreeMap::new();
    mounts.insert("admin".into(), fixtures.join("admin").display().to_string());
    mounts.insert("hmi".into(), fixtures.join("hmi").display().to_string());
    let state = HostState::new(&cfg(mounts), fixtures.join("elsewhere")).unwrap();
    let app = build_router(state, vec![], std::path::PathBuf::from("console.toml"));
    let (s, _, b) = get(app.clone(), "/").await;
    assert_eq!(s, StatusCode::OK, "absolute admin mount: {b}");
    assert!(b.contains("ADMIN"));
    let (s, _, b) = get(app.clone(), "/hmi/").await;
    assert_eq!(s, StatusCode::OK, "absolute hmi mount: {b}");
    assert!(b.contains("HMI"));

    // 相对挂载：按配置文件所在目录（base_dir）解析；未配置的挂载点 404
    let mut mounts = BTreeMap::new();
    mounts.insert("admin".into(), fixtures.join("admin").display().to_string());
    mounts.insert("sim".into(), "sim".into());
    let state = HostState::new(&cfg(mounts), fixtures.clone()).unwrap();
    let app = build_router(state, vec![], std::path::PathBuf::from("console.toml"));
    let (s, _, b) = get(app.clone(), "/sim/").await;
    assert_eq!(
        s,
        StatusCode::OK,
        "relative sim mount resolves against base_dir: {b}"
    );
    assert!(b.contains("SIM"));
    let (s, _, _) = get(app, "/hmi/").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "未配置的挂载点 404");
}

#[tokio::test]
async fn shell_page_has_nav_and_iframe() {
    let app = build_router(
        state(fixtures()),
        vec![
            ("管理台".into(), "/".into()),
            ("HMI 组态".into(), "/hmi/".into()),
        ],
        std::path::PathBuf::from("console.toml"),
    );
    // 内嵌退路外壳页（无 webapp-host/shell 资产时）；真实宿主外壳页见 shell_page_serves_host_assets。
    let (s, _, b) = get(app, "/__shell_embedded").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("<iframe"), "shell must embed iframe: {b}");
    assert!(
        b.contains("管理台") && b.contains("HMI 组态"),
        "nav tabs: {b}"
    );
}

#[tokio::test]
async fn api_proxy_returns_502_when_upstream_down() {
    // 上游未起：反代应 502（而非 404/500），证明 /api/rsiot 路由被识别。
    // 端口用「绑定后立即释放」的临时端口，避免机器上恰好有服务占用固定端口（2026-12-29 实测 21000 被外部 node 进程占用）。
    let dead = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}")
    };
    let app = build_router(
        state_with_bases(fixtures(), &dead, &dead),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, _) = get(app.clone(), "/api/rsiot/api/v1/rtdatas").await;
    assert_eq!(s, StatusCode::BAD_GATEWAY);
    let (s, _, _) = get(app, "/api/sim/features").await;
    assert_eq!(s, StatusCode::BAD_GATEWAY);
}

// ---- 控制面：面板「完全退出」只写标记文件（壳消费后全停并退出）----

#[tokio::test]
async fn ctl_exit_writes_the_marker_the_shell_consumes() {
    use rsiot_desktop_core::exit_request_path;
    let dir = fixtures();
    let config = dir.join("console.toml");
    std::fs::write(
        &config,
        "[app]\ntitle = \"t\"\nstate_dir = \".state\"\n\n[[services]]\nid = \"a\"\nprogram = \"sh\"\n",
    )
    .unwrap();
    let app = build_router(state(dir.clone()), vec![], config.clone());
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/__ctl/exit")
                .header("host", "127.0.0.1:21010")
                .header("origin", "http://127.0.0.1:21010")
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "exit 请求须被接受");
    let body = axum::body::to_bytes(resp.into_body(), 1 << 10)
        .await
        .unwrap();
    assert_eq!(&body[..], b"{\"status\":\"accepted\"}");
    let marker = exit_request_path(&config).unwrap();
    assert!(
        marker.is_file(),
        "壳要消费的标记须落盘：{}",
        marker.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 本机安全闸（2026-12-29 审查发现并复现的三条）----

fn shell_fixture() -> PathBuf {
    let dir = fixtures();
    let shell = dir.join("shell");
    std::fs::create_dir_all(&shell).unwrap();
    std::fs::write(shell.join("index.html"), "<html>shell</html>").unwrap();
    std::fs::write(shell.join("app.js"), "// app").unwrap();
    // 包根的敏感文件：穿越若成功就能读到它（合法 console.toml：控制面也要能加载它）
    std::fs::write(
        dir.join("console.toml"),
        "[app]\ntitle = \"t\"\n\n[rsiot]\ndevmodel_catalog_token = \"SECRET-TOKEN\"\n\n[[services]]\nid = \"a\"\nprogram = \"sh\"\n",
    )
    .unwrap();
    dir
}

fn state_with_shell(dir: PathBuf) -> Arc<HostState> {
    let cfg = HostConfig {
        listen: Some("127.0.0.1:21010".into()),
        rsiot_base: Some("http://127.0.0.1:21000".into()),
        simulator_base: Some("http://127.0.0.1:21030".into()),
        mounts: [
            ("admin", "admin"),
            ("hmi", "hmi"),
            ("sim", "sim"),
            ("shell", "shell"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect(),
    };
    HostState::new(&cfg, dir).unwrap()
}

/// 高危 1：`/__shell/{*rest}` 曾直接 `dir.join(rest)`，`GET /__shell/../console.toml` 200 返回包根配置。
#[tokio::test]
async fn shell_assets_reject_parent_traversal() {
    let dir = shell_fixture();
    let app = build_router(
        state_with_shell(dir.clone()),
        vec![],
        dir.join("console.toml"),
    );
    for raw in [
        "/__shell/../console.toml",
        "/__shell/..%2Fconsole.toml",
        "/__shell/%2e%2e/console.toml",
        "/__shell/..\\console.toml",
        "/__shell/etc/passwd",
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(raw).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(
            !status.is_success() && !text.contains("SECRET-TOKEN"),
            "{raw} 不得命中包根文件：{status} {text:?}"
        );
    }
    // 正常资产仍可取；目录形式回落 index.html
    let (status, _, body) = get(app.clone(), "/__shell/app.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("// app"));
    let (status, _, body) = get(app, "/__shell").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("shell"),
        "/__shell 应回 shell/index.html：{body}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 中危 2a：Host 白名单——DNS rebinding 时 Host 是攻击者域名，必须 403；回环写法放行。
#[tokio::test]
async fn foreign_host_header_is_rejected_like_dns_rebinding() {
    let dir = shell_fixture();
    let app = build_router(
        state_with_shell(dir.clone()),
        vec![],
        dir.join("console.toml"),
    );
    for (host, expect_ok) in [
        ("evil.example:21010", false),
        ("evil.example", false),
        ("127.0.0.1:21010", true),
        ("localhost:21010", true),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/__shell/app.js")
                    .header("host", host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status().is_success(),
            expect_ok,
            "Host={host}: 期望 {} 实际 {}",
            if expect_ok { "放行" } else { "403" },
            resp.status()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 中危 2b：`/__ctl` 变更请求——外域 Origin 403 且**不得产生副作用**（退出标记不落盘）；
/// 非 JSON 内容类型 415；同源 + JSON 放行。
#[tokio::test]
async fn ctl_mutations_reject_cross_origin_and_non_json() {
    use rsiot_desktop_core::exit_request_path;
    let dir = shell_fixture();
    let config = dir.join("console.toml");
    let app = build_router(state_with_shell(dir.clone()), vec![], config.clone());
    let marker = exit_request_path(&config).unwrap();
    let post = |app: Router, origin: Option<&str>, content_type: Option<&str>| {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/__ctl/exit")
            .header("host", "127.0.0.1:21010");
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        if let Some(content_type) = content_type {
            builder = builder.header("content-type", content_type);
        }
        async move {
            app.oneshot(builder.body(Body::empty()).unwrap())
                .await
                .unwrap()
        }
    };
    // 跨站「简单请求」形态（curl 复现过的那条）：text/plain + 外域 Origin → 403，标记不落盘
    let resp = post(app.clone(), Some("http://evil.example"), Some("text/plain")).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "外域 Origin 必须 403");
    assert!(!marker.exists(), "被拒请求不得产生副作用");
    // 表单形态：无 Origin（老浏览器/服务端渲染表单）+ urlencoded → 415
    let resp = post(app.clone(), None, Some("application/x-www-form-urlencoded")).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "非 JSON 内容类型必须 415"
    );
    assert!(!marker.exists());
    // `Origin: null`（file:// / 沙箱 iframe）→ 403
    let resp = post(app.clone(), Some("null"), Some("application/json")).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    // 同源 + JSON → 放行并落标记
    let resp = post(
        app.clone(),
        Some("http://127.0.0.1:21010"),
        Some("application/json"),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK, "外壳页同源请求必须放行");
    assert!(marker.exists(), "放行后退出标记落盘");
    let _ = std::fs::remove_file(&marker);
    // 非浏览器客户端（curl/rsiotctl）：无 Origin、带 JSON → 放行
    let resp = post(app, None, Some("application/json")).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "无 Origin 的本机客户端带 JSON 应放行"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
