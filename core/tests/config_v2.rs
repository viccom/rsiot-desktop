//! P2-T2.5：配置 v2 增量（非破坏）——`[app].icon/window`、服务的 `resident`/`reload_on_profile`
//! （含 catalog 继承与旧启发式回落）。`[vars]`/`[shell]`/`[[hooks]]` 见各自测试。

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::{is_resident, load_config, reloads_on_profile};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-cfgv2-{}-{name}-{}",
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

fn write(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("console.toml");
    fs::write(&path, body).unwrap();
    path
}

#[test]
fn app_window_and_icon_parse_with_defaults() {
    let dir = temp_dir("app");
    let cfg = write(
        &dir,
        r#"
[app]
title = "My Console"
icon = "brand/icon.png"

[app.window]
width = 1200
height = 800
min_width = 800
min_height = 600
"#,
    );
    let c = load_config(&cfg).unwrap();
    assert_eq!(c.app.title.as_deref(), Some("My Console"));
    assert_eq!(c.app.icon.as_deref(), Some("brand/icon.png"));
    assert_eq!(c.app.window.width(), 1200.0);
    assert_eq!(c.app.window.height(), 800.0);
    assert_eq!(c.app.window.min_width(), 800.0);
    assert_eq!(c.app.window.min_height(), 600.0);

    // 缺省：未配置时回落现值（900×900 / 最小 640×560）
    let c = load_config(&write(&dir, "[app]\n")).unwrap();
    assert!(c.app.icon.is_none());
    assert_eq!(c.app.window.width(), 900.0);
    assert_eq!(c.app.window.height(), 900.0);
    assert_eq!(c.app.window.min_width(), 640.0);
    assert_eq!(c.app.window.min_height(), 560.0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn service_resident_and_reload_flags_inherit_from_catalog() {
    let dir = temp_dir("flags");
    let cfg = write(
        &dir,
        r#"
[catalog.host]
program = "bin/webapp-host.exe"
args = ["--config", "{config_path}"]
resident = true
reload_on_profile = true

[catalog.core]
program = "bin/core"

[[services]]
id = "host"
template = "host"

[[services]]
id = "core"
template = "core"
"#,
    );
    let c = load_config(&cfg).unwrap();
    let by = |id: &str| c.services.iter().find(|s| s.id == id).unwrap();
    assert!(is_resident(by("host")), "catalog 的 resident=true 继承到实例");
    assert!(reloads_on_profile(by("host")));
    assert!(!is_resident(by("core")));
    assert!(!reloads_on_profile(by("core")));

    // 实例显式覆盖模板
    let cfg = write(
        &dir,
        r#"
[catalog.host]
program = "bin/webapp-host.exe"
resident = true

[[services]]
id = "host"
template = "host"
resident = false
"#,
    );
    let c = load_config(&cfg).unwrap();
    assert!(!is_resident(&c.services[0]), "实例 resident=false 覆盖模板");

    // 旧启发式回落：未声明时 program 文件名以 webapp-host 起头 → 常驻；args 含 host.toml → profile 切换重启
    let mut legacy = rsiot_desktop_core::ServiceConfig {
        id: "host".into(),
        program: "bin/webapp-host.exe".into(),
        ..Default::default()
    };
    legacy.args = vec!["--config".into(), "{data_dir}/host.toml".into()];
    assert!(is_resident(&legacy));
    assert!(reloads_on_profile(&legacy));
    let plain = rsiot_desktop_core::ServiceConfig {
        id: "x".into(),
        program: "bin/other".into(),
        ..Default::default()
    };
    assert!(!is_resident(&plain));
    assert!(!reloads_on_profile(&plain));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn shell_config_defaults_show_everything() {
    let dir = temp_dir("shell");
    let cfg = write(
        &dir,
        r#"
[shell]
show_profile = false

[shell.labels]
start = "启动"
"#,
    );
    let c = load_config(&cfg).unwrap();
    assert_eq!(c.shell.show_profile, Some(false));
    assert_eq!(c.shell.labels.get("start").map(String::as_str), Some("启动"));
    assert!(c.shell.dir.is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn legacy_app_fields_fail_with_migration_hint() {
    let dir = temp_dir("legacy-app");
    let cases = [
        ("first_run", "[app]\nfirst_run = true\n", "[[hooks]]"),
        ("admin_password", "[app]\nadmin_password = \"admin\"\n", "[vars]"),
        ("seed_required", "[app]\nseed_required = true\n", "required"),
    ];
    for (name, body, needle) in cases {
        let err = load_config(&write(&dir, body)).expect_err("legacy field must be rejected");
        assert!(err.contains(needle), "{name}: {err}");
    }
    // first_run = false 可接受（等价缺省）
    assert!(load_config(&write(&dir, "[app]\nfirst_run = false\n")).is_ok());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn legacy_rsiot_section_moves_into_vars_rsiot() {
    let dir = temp_dir("legacy-rsiot");
    let cfg = write(
        &dir,
        r#"
[rsiot]
devmodel_catalog_token = "TOKEN"
lua_package_catalog_url = "https://example.test/catalog"
"#,
    );
    let c = load_config(&cfg).unwrap();
    assert_eq!(c.vars["rsiot"]["devmodel_catalog_token"].as_str(), Some("TOKEN"));
    assert_eq!(
        c.vars["rsiot"]["lua_package_catalog_url"].as_str(),
        Some("https://example.test/catalog")
    );
    // 显式 [vars.rsiot] 优先，不被旧段覆盖
    let cfg = write(
        &dir,
        r#"
[rsiot]
devmodel_catalog_token = "OLD"
[vars.rsiot]
devmodel_catalog_token = "NEW"
"#,
    );
    let c = load_config(&cfg).unwrap();
    assert_eq!(c.vars["rsiot"]["devmodel_catalog_token"].as_str(), Some("NEW"));
    let _ = fs::remove_dir_all(&dir);
}
