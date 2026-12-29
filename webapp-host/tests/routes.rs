//! P1-T1.2：声明式路由表（`[[host.static]]` / `[[host.proxy]]` / `[host.upstreams]`）
//! 的行为测试：与旧硬编码 `route()` 等价 + 表驱动新语义（顺序 / 最长前缀 / exact / spa=false）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use tower::ServiceExt;
use webapp_host::{build_router, HostState};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-webapp-routes-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixtures(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    for (key, marker) in [("admin", "ADMIN"), ("hmi", "HMI"), ("sim", "SIM")] {
        let d = dir.join(key);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("index.html"), format!("<html>{marker}</html>")).unwrap();
    }
    std::fs::create_dir_all(dir.join("admin/assets")).unwrap();
    std::fs::write(dir.join("admin/assets/app.js"), "// admin asset").unwrap();
    std::fs::create_dir_all(dir.join("hmi/assets")).unwrap();
    std::fs::write(dir.join("hmi/assets/app.js"), "// hmi asset").unwrap();
    dir
}

fn state_from_config(dir: &Path, text: &str) -> (Arc<HostState>, PathBuf) {
    let cfg = dir.join("console.toml");
    std::fs::write(&cfg, text).unwrap();
    let state = HostState::from_config_path(&cfg).expect("config must load");
    (state, cfg)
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

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    query: String,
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
            let body = axum::body::to_bytes(req.into_body(), 1 << 20)
                .await
                .unwrap();
            rec.lock().unwrap().push(Seen {
                method,
                path,
                query,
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

fn v2_config(a: &str, b: &str) -> String {
    format!(
        r#"
[host]
listen = "127.0.0.1:21010"
api_prefixes = ["/api"]

[host.upstreams]
core = "{a}"
sim = "{b}"

[[host.static]]
mount = "/"
dir = "admin"
spa = true

[[host.static]]
mount = "/hmi"
dir = "hmi"
spa = true

[[host.static]]
mount = "/sim"
dir = "sim"
spa = true

[[host.proxy]]
mount = "/api/rsiot"
upstream = "core"

[[host.proxy]]
match = "exact"
mount = "/api/gw/login"
upstream = "core"
target = "/api/v1/user/login"

[[host.proxy]]
mount = "/api/sim"
upstream = "sim"
strip = "/api/sim"
add_prefix = "/api/v1"
"#
    )
}

#[tokio::test]
async fn declarative_table_matches_legacy_behaviour() {
    let (a, log_a) = spawn_upstream().await;
    let (b, log_b) = spawn_upstream().await;
    let dir = fixtures("legacy-equiv");
    let (state, cfg) = state_from_config(&dir, &v2_config(&a, &b));
    let app = build_router(state, vec![], cfg);

    // 1) /api/rsiot/api/v1/... → core /api/v1/...（默认 strip = mount）
    let (s, _, body) = get(app.clone(), "/api/rsiot/api/v1/rtdatas?limit=5").await;
    assert_eq!(s, StatusCode::OK, "body={body}");
    assert_eq!(body, "upstream-ok");
    // 2) exact 登录映射（POST + body 原样）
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
    // 3) /api/sim/<rest> → sim /api/v1/<rest>
    let (s, _, _) = get(app.clone(), "/api/sim/config/plant?fresh=1").await;
    assert_eq!(s, StatusCode::OK);

    let seen_a = log_a.lock().unwrap().clone();
    let seen_b = log_b.lock().unwrap().clone();
    assert_eq!(seen_a.len(), 2, "core 上游收到两次请求: {seen_a:?}");
    assert_eq!(seen_a[0].method, "GET");
    assert_eq!(seen_a[0].path, "/api/v1/rtdatas");
    assert_eq!(seen_a[0].query, "limit=5");
    assert_eq!(seen_a[1].method, "POST");
    assert_eq!(seen_a[1].path, "/api/v1/user/login");
    assert_eq!(seen_a[1].body, r#"{"username":"admin"}"#);
    assert_eq!(seen_b.len(), 1);
    assert_eq!(seen_b[0].path, "/api/v1/config/plant");
    assert_eq!(seen_b[0].query, "fresh=1");

    // 4) 未知 API → 404，不回落 SPA
    let (s, _, b) = get(app.clone(), "/api/unknown/thing").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "unknown api body={b}");
    assert!(!b.contains("ADMIN"));

    // 5) 静态：/ → admin、资源、SPA fallback、段边界、/hmi、/sim
    let (s, _, b) = get(app.clone(), "/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("ADMIN"), "{b}");
    let (s, _, b) = get(app.clone(), "/assets/app.js").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("admin asset"), "{b}");
    let (s, _, b) = get(app.clone(), "/some/deep/route").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("ADMIN"), "SPA fallback: {b}");
    let (s, _, b) = get(app.clone(), "/hmix").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("ADMIN"), "/hmix 不该命中 /hmi: {b}");
    let (s, _, b) = get(app.clone(), "/hmi/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("HMI"), "{b}");
    let (s, _, b) = get(app.clone(), "/hmi/assets/app.js").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("hmi asset"), "{b}");
    let (s, _, b) = get(app, "/sim/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("SIM"), "{b}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn prefix_rules_are_ordered_and_longest_static_wins() {
    let (a, log_a) = spawn_upstream().await;
    let (b, _log_b) = spawn_upstream().await;
    let dir = fixtures("order");
    let config = format!(
        r#"
[host.upstreams]
core = "{a}"
sim = "{b}"

[[host.proxy]]
mount = "/api"
upstream = "core"
add_prefix = "/first"

[[host.proxy]]
mount = "/api/rsiot"
upstream = "sim"

[[host.static]]
mount = "/"
dir = "admin"
spa = true

[[host.static]]
mount = "/hmi"
dir = "hmi"
spa = true
"#
    );
    let (state, cfg) = state_from_config(&dir, &config);
    let app = build_router(state, vec![], cfg);

    // 反代按声明顺序先匹配 /api → /first/rsiot/x，不会命中后面的 /api/rsiot
    let (s, _, _) = get(app.clone(), "/api/rsiot/x").await;
    assert_eq!(s, StatusCode::OK);
    let seen = log_a.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/first/rsiot/x");

    // 静态按最长前缀：/hmi 先声明还是后声明都盖过 /
    let (s, _, b) = get(app.clone(), "/hmi/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("HMI"), "{b}");
    let (s, _, b) = get(app.clone(), "/hmi/deep").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("HMI"), "hmi SPA fallback: {b}");
    let (s, _, b) = get(app, "/hmix").await;
    assert_eq!(s, StatusCode::OK);
    assert!(b.contains("ADMIN"), "/hmix → root: {b}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn exact_proxy_does_not_match_subpath() {
    let (a, log_a) = spawn_upstream().await;
    let dir = fixtures("exact");
    let config = format!(
        r#"
[host.upstreams]
core = "{a}"

[[host.proxy]]
match = "exact"
mount = "/api/gw/login"
upstream = "core"
target = "/api/v1/user/login"
"#
    );
    let (state, cfg) = state_from_config(&dir, &config);
    let app = build_router(state, vec![], cfg);

    // 子路径不是 exact 命中 → 走 api_prefixes 默认 ["/api"] → 404
    let (s, _, b) = get(app.clone(), "/api/gw/login/x").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "exact 不匹配子路径: {b}");

    // exact 命中且保留 query
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/gw/login?next=1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let seen = log_a.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/api/v1/user/login");
    assert_eq!(seen[0].query, "next=1");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn spa_false_returns_404_for_unknown_path() {
    let dir = fixtures("spa-false");
    let (state, cfg) = state_from_config(
        &dir,
        r#"
[[host.static]]
mount = "/plain"
dir = "admin"
spa = false
"#,
    );
    let app = build_router(state, vec![], cfg);

    let (s, _, b) = get(app.clone(), "/plain/").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert!(b.contains("ADMIN"));
    let (s, _, _) = get(app.clone(), "/plain/assets/app.js").await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = get(app.clone(), "/plain/deep").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "spa=false 不回落 index.html");
    let (s, _, _) = get(app, "/outside").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "无匹配挂载 → 404");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn profile_override_changes_upstream_base() {
    let (a, _log_a) = spawn_upstream().await;
    let dir = fixtures("profile");
    let dead = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}")
    };
    let cfg_path = dir.join("console.toml");
    std::fs::write(
        &cfg_path,
        format!(
            r#"
[host.upstreams]
core = "{a}"

[profile.remote]
[profile.remote.upstreams]
core = "{dead}"

[[host.proxy]]
mount = "/api/rsiot"
upstream = "core"
"#
        ),
    )
    .unwrap();
    let config = rsiot_desktop_core::load_config(&cfg_path).unwrap();

    // 默认 profile：core 指向活上游 → 200
    let state = HostState::from_launcher_config(&cfg_path, &config, None).unwrap();
    let app = build_router(state, vec![], cfg_path.clone());
    let (s, _, _) = get(app, "/api/rsiot/x").await;
    assert_eq!(s, StatusCode::OK);

    // remote profile 覆盖 core 上游为不可达地址 → 502
    let state = HostState::from_launcher_config(&cfg_path, &config, Some("remote")).unwrap();
    let app = build_router(state, vec![], cfg_path);
    let (s, _, _) = get(app, "/api/rsiot/x").await;
    assert_eq!(s, StatusCode::BAD_GATEWAY);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 验收 G2（设计 §10.3.3）：第 4 个静态挂载 + 第 3 个上游只改 `console.toml`，不动 Rust。
#[tokio::test]
async fn fourth_static_mount_and_third_upstream_are_config_only() {
    let (a, log_a) = spawn_upstream().await;
    let (b, log_b) = spawn_upstream().await;
    let (c, log_c) = spawn_upstream().await;
    let dir = fixtures("four-upstreams");
    let extra = dir.join("extra");
    std::fs::create_dir_all(&extra).unwrap();
    std::fs::write(extra.join("index.html"), "<html>EXTRA</html>").unwrap();
    let config = format!(
        r#"
[host]
listen = "127.0.0.1:21010"
api_prefixes = ["/api"]

[host.upstreams]
a = "{a}"
b = "{b}"
c = "{c}"

[[host.static]]
mount = "/"
dir = "admin"
spa = true

[[host.static]]
mount = "/hmi"
dir = "hmi"
spa = true

[[host.static]]
mount = "/sim"
dir = "sim"
spa = true

[[host.static]]
mount = "/extra"
dir = "extra"
spa = true

[[host.proxy]]
mount = "/api/a"
upstream = "a"
strip = "/api/a"

[[host.proxy]]
mount = "/api/b"
upstream = "b"
strip = "/api/b"
add_prefix = "/v1"

[[host.proxy]]
mount = "/api/c"
upstream = "c"
strip = "/api/c"
"#
    );
    let (state, cfg) = state_from_config(&dir, &config);
    let app = build_router(state, vec![], cfg);

    let (s, _, body) = get(app.clone(), "/extra/").await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert!(body.contains("EXTRA"), "{body}");
    let (s, _, _) = get(app.clone(), "/api/a/x").await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = get(app.clone(), "/api/b/y").await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = get(app, "/api/c/z").await;
    assert_eq!(s, StatusCode::OK);

    let seen_a = log_a.lock().unwrap().clone();
    let seen_b = log_b.lock().unwrap().clone();
    let seen_c = log_c.lock().unwrap().clone();
    assert_eq!(seen_a[0].path, "/x");
    assert_eq!(seen_b[0].path, "/v1/y");
    assert_eq!(seen_c[0].path, "/z");
    let _ = std::fs::remove_dir_all(&dir);
}
