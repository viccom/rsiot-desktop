//! 验收 G1（设计 §10.3）：**不含任何 rs-iot 词**的最小 `console.toml` 能完整编排——
//! 服务 start/stop/status + pre/post 钩子 + 声明式静态挂载/反代配置（路由由 webapp-host 侧
//! 的同构配置测试覆盖）。本文件是「通用层零业务词」的证明。

#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use rsiot_desktop_core::{load_config, start_services, stop_services, system_status, ui_snapshot};

#[cfg(unix)]
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-generic-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

const CONFIG: &str = r#"
[app]
title = "Demo Console"
auto_start = true

[[services]]
id = "backend"
name = "后端"
program = "sh"
args = ["-c", "echo backend >> order; sleep 60"]
stop_timeout_ms = 2000

[[hooks]]
id = "pre"
stage = "pre_start"
program = "sh"
args = ["-c", "echo pre >> order"]

[[hooks]]
id = "post"
stage = "post_start"
program = "sh"
args = ["-c", "echo post >> order"]

[host]
listen = "127.0.0.1:21010"
api_prefixes = ["/api"]

[host.upstreams]
backend = "http://127.0.0.1:21100"

[[host.static]]
mount = "/"
dir = "web"
spa = true

[[host.proxy]]
mount = "/api"
upstream = "backend"
strip = "/api"

[[web_entries]]
id = "main"
title = "控制台"
url = "/"
service = "backend"
default = true
"#;

#[cfg(unix)]
#[test]
fn generic_config_orchestrates_services_hooks_and_declarative_host() {
    let dir = temp_dir("orchestrate");
    let config = dir.join("console.toml");
    fs::write(&config, CONFIG).unwrap();

    // 配置本身（含声明式宿主表）可加载、校验通过
    let loaded = load_config(&config).expect("generic config must load");
    assert_eq!(loaded.host.static_mounts.len(), 1);
    assert_eq!(loaded.host.proxies.len(), 1);
    assert_eq!(
        loaded.host.upstreams.get("backend").map(String::as_str),
        Some("http://127.0.0.1:21100")
    );

    // 智能编排：pre 钩子 → 服务 → post 钩子
    start_services(&config, None, &mut |_| {}).expect("generic start");
    let order = fs::read_to_string(dir.join("order")).unwrap();
    assert_eq!(
        order.lines().collect::<Vec<_>>(),
        vec!["pre", "backend", "post"]
    );
    let status = system_status(&config).unwrap();
    let backend = status.iter().find(|item| item.id == "backend").unwrap();
    assert!(backend.alive, "{status:?}");

    // 快照带通用界面字段（标题/壳层），无业务词
    let snapshot = ui_snapshot(&config).unwrap();
    assert_eq!(snapshot.title, "Demo Console");
    assert_eq!(snapshot.upstreams.len(), 1);

    stop_services(&config, None, &mut |_| {}).expect("generic stop");
    let status = system_status(&config).unwrap();
    assert!(status.iter().all(|item| !item.alive), "{status:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn generic_config_contains_no_business_words() {
    // 验收边界：这份配置是「通用程序」而不是 rs-iot 适配包。
    let lower = CONFIG.to_ascii_lowercase();
    for word in ["rsiot", "rs-iot", "devmodel", "ninescreen"] {
        assert!(!lower.contains(word), "通用配置不得含业务词 {word}");
    }
}
