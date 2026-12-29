//! `packaging/console.toml` 是契约：内核与壳都必须能加载并校验它，
//! 且依赖图必须把核心链排在前（rsiot → host），仿真器为可选程序。

use std::path::PathBuf;

use rsiot_desktop_core::{load_config, validate_config};

fn demo_config() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../packaging/console.toml")
}

#[test]
fn console_config_parses_and_validates() {
    let path = demo_config();
    let config = load_config(&path).expect("packaging/console.toml must load");
    validate_config(&config).expect("packaging/console.toml must validate");

    assert_eq!(config.app.title.as_deref(), Some("rs-iot 桌面"));
    assert!(config.app.auto_start, "桌面演示须自启核心链");
    assert!(config.app.auto_open, "就绪后须自动打开默认入口");
    assert_eq!(
        config.app.default_profile.as_deref(),
        Some("local"),
        "默认 profile = local"
    );
}

#[test]
fn service_topology_puts_core_chain_first() {
    let config = load_config(&demo_config()).unwrap();
    let ids: Vec<&str> = config.services.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["rsiot", "host", "simulator"]);

    let host = config
        .services
        .iter()
        .find(|s| s.id == "host")
        .expect("host service");
    assert_eq!(host.depends_on, vec!["rsiot".to_string()]);
    assert_eq!(host.health.as_deref(), Some("http://127.0.0.1:21010/"));

    let sim = config
        .services
        .iter()
        .find(|s| s.id == "simulator")
        .expect("simulator service");
    assert_eq!(
        sim.required,
        Some(true),
        "仿真器默认随核心链启动（提供 9 台演示设备数据）；按需可在 console.toml 改回 false"
    );
}

#[test]
fn host_mounts_and_profile_are_declared() {
    let config = load_config(&demo_config()).unwrap();
    assert_eq!(config.host.listen.as_deref(), Some("127.0.0.1:21010"));
    assert_eq!(
        config.host.rsiot_base.as_deref(),
        Some("http://127.0.0.1:21000")
    );
    for key in ["admin", "hmi", "sim", "shell"] {
        assert!(
            config.host.mounts.contains_key(key),
            "host.mounts 缺少挂载点 {key}"
        );
    }
    assert!(config.profile.contains_key("local"));
    // [profile.remote] 默认屏蔽（保留为注释示例）；启用远端核心时再取消注释。
    assert!(
        !config.profile.contains_key("remote"),
        "remote profile 默认应屏蔽"
    );
    assert_eq!(
        config.profile["local"].rsiot_base.as_deref(),
        Some("http://127.0.0.1:21000")
    );
}

#[test]
fn web_entries_are_single_origin() {
    let config = load_config(&demo_config()).unwrap();
    let ids: Vec<&str> = config.web_entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, vec!["admin", "hmi", "simulator"]);
    assert_eq!(
        config.web_entries.iter().filter(|e| e.default).count(),
        1,
        "恰有一个默认入口"
    );
    for entry in &config.web_entries {
        // 三入口同源（同一 host:port），保证 iframe 内切换共享登录/SSE。
        assert!(
            entry.url.starts_with("http://127.0.0.1:21010/"),
            "入口 {} 必须指向单口宿主：{}",
            entry.id,
            entry.url
        );
    }
}
