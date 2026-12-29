//! 真实外置 dist 冒烟：`web/admin`、`web/hmi`、`web/sim` 经单口宿主全通。
//!
//! 锁定 T4 验收（`/`、`/hmi/`、`/sim/` 资源与新前缀）与 C-7/C-8 契约
//! （管理台 `/api/rsiot/api/v1`、HMI `/hmi/` base + `/api/rsiot`、仿真器副本
//! `/sim/assets` + `/api/sim`）。

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use rsiot_desktop_core::{HostConfig, LauncherConfig, ProxyMatch, ProxyRule, StaticMount};
use tower::ServiceExt;
use webapp_host::{build_router, HostState};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn real_state() -> Arc<HostState> {
    let mut upstreams = std::collections::BTreeMap::new();
    upstreams.insert("core".into(), "http://127.0.0.1:21000".into());
    upstreams.insert("sim".into(), "http://127.0.0.1:21030".into());
    let static_mount = |mount: &str, dir: &str| StaticMount {
        mount: mount.into(),
        dir: dir.into(),
        spa: true,
        index: "index.html".into(),
    };
    let cfg = LauncherConfig {
        host: HostConfig {
            listen: Some("127.0.0.1:21010".into()),
            api_prefixes: vec!["/api".into()],
            upstreams,
            static_mounts: vec![
                static_mount("/", "web/admin"),
                static_mount("/hmi", "web/hmi"),
                static_mount("/sim", "web/sim"),
            ],
            proxies: vec![
                ProxyRule {
                    mount: "/api/rsiot".into(),
                    match_kind: ProxyMatch::Prefix,
                    upstream: "core".into(),
                    strip: Some("/api/rsiot".into()),
                    add_prefix: None,
                    target: None,
                    websocket: None,
                },
                ProxyRule {
                    mount: "/api/gw/login".into(),
                    match_kind: ProxyMatch::Exact,
                    upstream: "core".into(),
                    strip: None,
                    add_prefix: None,
                    target: Some("/api/v1/user/login".into()),
                    websocket: None,
                },
                ProxyRule {
                    mount: "/api/sim".into(),
                    match_kind: ProxyMatch::Prefix,
                    upstream: "sim".into(),
                    strip: Some("/api/sim".into()),
                    add_prefix: Some("/api/v1".into()),
                    target: None,
                    websocket: None,
                },
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    HostState::from_launcher_config(&repo_root().join("console.toml"), &cfg, None).unwrap()
}

async fn get(app: axum::Router, path: &str) -> (StatusCode, HeaderMap, String) {
    let resp = app
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = axum::body::to_bytes(resp.into_body(), 32 << 20)
        .await
        .unwrap();
    (status, headers, String::from_utf8_lossy(&body).to_string())
}

/// 从 HTML 中取 `needle`（如 `src="/assets/`）之后到下一个引号的内容。
fn attr_after<'a>(html: &'a str, needle: &str) -> &'a str {
    let i = html
        .find(needle)
        .unwrap_or_else(|| panic!("missing {needle:?} in {html}"));
    let rest = &html[i + needle.len()..];
    &rest[..rest.find('"').expect("unterminated attribute")]
}

#[tokio::test]
async fn admin_dist_and_contract_are_served() {
    let app = build_router(
        real_state(),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, h, html) = get(app.clone(), "/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(html.contains("rs-iot 管理台"), "admin index: {html}");
    assert!(h
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/html"));

    let js_url = format!("/{}", attr_after(&html, "src=\"/"));
    let (s, h, js) = get(app.clone(), &js_url).await;
    assert_eq!(s, StatusCode::OK, "{js_url}");
    assert!(
        h.get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("javascript"),
        "admin entry js content-type"
    );
    // C-7 契约：管理台固化 /api/rsiot/api/v1 与 /api/gw/login
    assert!(js.contains("/api/rsiot/api/v1"), "admin API base missing");
    assert!(js.contains("/api/gw/login"), "admin login path missing");

    // SPA fallback（刷新任意前端路由不 404）
    let (s, _, spa) = get(app, "/instances/abc").await;
    assert_eq!(s, StatusCode::OK);
    assert!(spa.contains("rs-iot 管理台"), "admin SPA fallback");
}

#[tokio::test]
async fn hmi_dist_assets_and_models_are_served() {
    let app = build_router(
        real_state(),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, html) = get(app.clone(), "/hmi/").await;
    assert_eq!(s, StatusCode::OK, "/hmi/");
    assert!(html.contains("hmi-studio-v2"), "hmi index: {html}");
    assert!(
        html.contains("/hmi/assets/"),
        "hmi 资源必须带 /hmi/ 前缀: {html}"
    );

    let js_url = attr_after(&html, "src=\"");
    let (s, h, js) = get(app.clone(), js_url).await;
    assert_eq!(s, StatusCode::OK, "{js_url}");
    assert!(h
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("javascript"));
    // C-8 契约：HMI API base /api/rsiot + 登录 /api/gw/login
    assert!(js.contains("/api/rsiot"), "hmi API base missing");
    assert!(js.contains("/api/gw/login"), "hmi login path missing");

    let css_url = attr_after(&html, "href=\"/hmi/");
    let css_url = format!("/hmi/{css_url}");
    let (s, _, _) = get(app.clone(), &css_url).await;
    assert_eq!(s, StatusCode::OK, "{css_url}");

    // 3D 模型随 dist 外置（/hmi/models/*）
    let (s, h, body) = get(app.clone(), "/hmi/models/cabinet.glb").await;
    assert_eq!(s, StatusCode::OK, "cabinet.glb");
    assert!(!body.is_empty(), "cabinet.glb 内容为空");
    assert!(h.contains_key("content-length") || h.contains_key("transfer-encoding"));

    // HMI SPA fallback（history 路由）
    let (s, _, spa) = get(app, "/hmi/edit/demo-screen").await;
    assert_eq!(s, StatusCode::OK);
    assert!(spa.contains("hmi-studio-v2"), "hmi SPA fallback");
}

#[tokio::test]
async fn sim_dist_is_rebased_to_sim_and_api_sim() {
    let app = build_router(
        real_state(),
        vec![],
        std::path::PathBuf::from("console.toml"),
    );
    let (s, _, html) = get(app.clone(), "/sim/").await;
    assert_eq!(s, StatusCode::OK, "/sim/");
    assert!(html.contains("simulator-v2"), "sim index: {html}");
    assert!(
        html.contains("/sim/assets/app.css") && html.contains("/sim/assets/app.js"),
        "sim 资源必须重定到 /sim/assets/: {html}"
    );
    assert!(
        !html.contains("\"/assets/"),
        "sim index 不应残留根绝对 /assets/: {html}"
    );
    assert!(html.contains("href=\"/hmi/\""), "sim 的 HMI 链接应保留");

    let (s, h, js) = get(app.clone(), "/sim/assets/app.js").await;
    assert_eq!(s, StatusCode::OK);
    assert!(h
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("javascript"));
    assert!(
        js.contains("/api/sim/config/plant"),
        "sim API 必须重定到 /api/sim/"
    );
    assert!(
        !js.contains("/api/v1/"),
        "sim 副本不应残留 /api/v1/（宿主按 /api/sim → /api/v1 映射）"
    );
    assert!(
        js.contains("/sim/assets/generation.js"),
        "sim 的 ES module 导入需重定"
    );

    let (s, _, gen) = get(app.clone(), "/sim/assets/generation.js").await;
    assert_eq!(s, StatusCode::OK);
    assert!(gen.contains("/api/sim/features"), "generation.js API 重定");

    let (s, _, css) = get(app.clone(), "/sim/assets/app.css").await;
    assert_eq!(s, StatusCode::OK);
    assert!(!css.is_empty());

    // 缺失资源 404（不回落 admin SPA）
    let (s, _, _) = get(app, "/sim/assets/nope.js").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}
