//! P2-T2.1：`paths` 模块——通用数据/状态目录解析与占位符展开。
//! 用例从旧 `first_run.rs` 测试迁移并扩展（`placeholders` 增加 state/log）。

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::paths::{self, PlaceholderCtx};
use rsiot_desktop_core::{LauncherConfig, ServiceConfig};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-paths-{}-{name}-{}",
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

fn config_path(dir: &Path) -> PathBuf {
    let path = dir.join("console.toml");
    fs::write(&path, "[app]\n").unwrap();
    path
}

#[test]
fn explicit_data_dir_wins_over_portable_and_user_dir() {
    let dir = temp_dir("explicit");
    let cfg_path = config_path(&dir);
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let mut config = LauncherConfig::default();
    config.app.data_dir = Some("custom/data".into());
    let out = paths::data_dir_in(&cfg_path, &config, Some(dir.join("home"))).unwrap();
    assert_eq!(out, dir.join("custom/data"));

    // 绝对路径原样使用
    config.app.data_dir = Some(dir.join("abs").display().to_string());
    let out = paths::data_dir_in(&cfg_path, &config, None).unwrap();
    assert_eq!(out, dir.join("abs"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn portable_marker_wins_over_user_data_dir() {
    let dir = temp_dir("portable");
    let cfg_path = config_path(&dir);
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let config = LauncherConfig::default();
    let out = paths::data_dir_in(&cfg_path, &config, Some(dir.join("home"))).unwrap();
    assert_eq!(out, dir.join("data"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn per_user_data_dir_uses_app_id_and_reuses_legacy_dir() {
    let dir = temp_dir("per-user");
    let cfg_path = config_path(&dir);
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let config = LauncherConfig::default();
    let out = paths::data_dir_in(&cfg_path, &config, Some(home.clone())).unwrap();
    assert_eq!(out, home.join("desktop-console"));

    // 显式 app.id 改变目录名
    let mut config = LauncherConfig::default();
    config.app.id = Some("my-app".into());
    let out = paths::data_dir_in(&cfg_path, &config, Some(home.clone())).unwrap();
    assert_eq!(out, home.join("my-app"));

    // 旧目录存在且未配置 id → 沿用 rsiot-desktop（升级兼容）
    fs::create_dir_all(home.join("rsiot-desktop")).unwrap();
    let out = paths::data_dir_in(&cfg_path, &LauncherConfig::default(), Some(home.clone())).unwrap();
    assert_eq!(out, home.join("rsiot-desktop"));
    // 旧目录存在但显式配置了 id → 按显式值
    let mut config = LauncherConfig::default();
    config.app.id = Some("my-app".into());
    let out = paths::data_dir_in(&cfg_path, &config, Some(home.clone())).unwrap();
    assert_eq!(out, home.join("my-app"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_user_home_reports_how_to_fix() {
    let dir = temp_dir("no-home");
    let cfg_path = config_path(&dir);
    let err = paths::data_dir_in(&cfg_path, &LauncherConfig::default(), None).unwrap_err();
    assert!(err.contains("portable.marker"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn state_dir_and_log_dir_defaults_and_legacy_reuse() {
    let dir = temp_dir("state");
    let cfg_path = config_path(&dir);
    let config = LauncherConfig::default();
    assert_eq!(paths::state_dir(&cfg_path, &config), dir.join(".desktop-console"));
    assert_eq!(
        paths::log_dir(&cfg_path, &config),
        dir.join(".desktop-console/logs")
    );

    // 旧状态目录存在 → 沿用
    fs::create_dir_all(dir.join(".rsiot-desktop")).unwrap();
    assert_eq!(paths::state_dir(&cfg_path, &config), dir.join(".rsiot-desktop"));

    // 显式 state_dir/log_dir 生效（相对配置目录）
    let mut config = LauncherConfig::default();
    config.app.state_dir = Some(".state".into());
    config.app.log_dir = Some("logs2".into());
    assert_eq!(paths::state_dir(&cfg_path, &config), dir.join(".state"));
    assert_eq!(paths::log_dir(&cfg_path, &config), dir.join("logs2"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn needs_data_dir_is_lazy() {
    let dir = temp_dir("needs");
    let cfg_path = config_path(&dir);
    let config = LauncherConfig::default();
    assert!(!paths::needs_data_dir(&cfg_path, &config));

    // 显式 data_dir → 需要
    let mut config = LauncherConfig::default();
    config.app.data_dir = Some("data".into());
    assert!(paths::needs_data_dir(&cfg_path, &config));

    // 服务 args/env 使用 {data_dir} → 需要
    let mut config = LauncherConfig::default();
    let mut svc = ServiceConfig {
        id: "s".into(),
        program: "sh".into(),
        ..Default::default()
    };
    svc.args = vec!["--data".into(), "{data_dir}/x".into()];
    config.services.push(svc);
    assert!(paths::needs_data_dir(&cfg_path, &config));

    // portable.marker → 需要
    let mut config = LauncherConfig::default();
    config.services.push(ServiceConfig {
        id: "s".into(),
        program: "sh".into(),
        ..Default::default()
    });
    fs::write(dir.join("portable.marker"), b"").unwrap();
    assert!(paths::needs_data_dir(&cfg_path, &config));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn placeholders_expand_data_config_state_log_and_keep_unknown() {
    let dir = temp_dir("placeholders");
    let cfg = dir.join("console.toml");
    let ctx = PlaceholderCtx {
        data_dir: Some(Path::new("/data/x")),
        config_path: &cfg,
        state_dir: Path::new("/state"),
        log_dir: Path::new("/logs"),
    };
    let out = paths::expand(
        "a={data_dir}|b={config_path}|c={state_dir}|d={log_dir}|e={unknown}|f={data_dir}/y",
        &ctx,
    );
    assert_eq!(
        out,
        format!(
            "a=/data/x|b={}|c=/state|d=/logs|e={{unknown}}|f=/data/x/y",
            cfg.display()
        )
    );

    // data_dir 为 None 时 {data_dir} 原样保留
    let ctx = PlaceholderCtx {
        data_dir: None,
        config_path: &cfg,
        state_dir: Path::new("/state"),
        log_dir: Path::new("/logs"),
    };
    assert_eq!(paths::expand("{data_dir}/x", &ctx), "{data_dir}/x");
    let _ = fs::remove_dir_all(&dir);
}

/// 多适配包并存：Tauri 应用标识按 `[app].id` 派生（`net.iotgit.<id>`），
/// 单实例互斥量 / WebView2 用户数据目录 / 窗口状态文件都随之按包分开（2026-12-30）。
#[test]
fn runtime_app_identifier_maps_adapter_ids_to_distinct_tauri_identifiers() {
    // 两个现役适配包：rsiot-desktop 必须与 tauri.conf.json 的编译期默认值逐字相同（旧包身份不变）
    assert_eq!(
        paths::runtime_app_identifier(Some("rsiot-desktop")).as_deref(),
        Some("net.iotgit.rsiot-desktop")
    );
    assert_eq!(
        paths::runtime_app_identifier(Some("simv2-demo-desktop")).as_deref(),
        Some("net.iotgit.simv2-demo-desktop")
    );
    assert_eq!(
        paths::runtime_app_identifier(Some("  demo  ")).as_deref(),
        Some("net.iotgit.demo"),
        "两端空白忽略"
    );
    assert_eq!(
        paths::runtime_app_identifier(Some("acme.tool")).as_deref(),
        Some("net.iotgit.acme.tool"),
        "带点的 id 原样进入命名空间后"
    );
    // 缺省或非法 → None（壳保留编译期默认标识，不生成奇怪的互斥量 / D-Bus 名）
    for bad in [
        None,
        Some(""),
        Some("   "),
        Some("1abc"),
        Some("-abc"),
        Some("a/b"),
        Some("a b"),
        Some("a..b"),
        Some("a."),
        Some(".a"),
        Some("a_b"),
        Some("中文"),
    ] {
        assert_eq!(paths::runtime_app_identifier(bad), None, "{bad:?} 应不可用");
    }
}
