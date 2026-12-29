//! TCA-D9：服务目录（catalog）——`[catalog.<name>]` 内置模板 + `[[services]].template` 引用；
//! 实例的非空字段覆盖模板；`enabled = false` 的模板不可引用；未知键 fail-fast。

use std::path::{Path, PathBuf};

use rsiot_desktop_core::{load_config, ui_snapshot};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-catalog-{}-{name}-{}",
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

fn write(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("console.toml");
    std::fs::write(&path, text).unwrap();
    path
}

fn catalog_config() -> &'static str {
    r#"
[app]
title = "Catalog"

[catalog.rsiot]
program = "bin/rs-iot"
args = ["run", "--config", "{data_dir}/rs-iot.toml"]
health = "tcp://127.0.0.1:21000"
start_timeout_ms = 30_000
stop_timeout_ms = 8_000

[catalog.host]
program = "bin/webapp-host.exe"
args = ["--config", "{data_dir}/host.toml"]
health = "http://127.0.0.1:21010/"

[catalog.simulator]
program = "bin/simulator"
args = ["run", "plant.demo.yaml"]
cwd = "simulator"
required = false

[[services]]
id = "rsiot"
name = "rs-iot 核心"
template = "rsiot"

[[services]]
id = "host"
name = "Web 宿主"
template = "host"
depends_on = ["rsiot"]

[[services]]
id = "sim"
template = "simulator"
args = ["run", "other.yaml"]
"#
}

#[test]
fn templates_merge_into_instances_and_non_empty_fields_override() {
    let dir = temp_dir("merge");
    let config = load_config(&write(&dir, catalog_config())).expect("catalog config loads");
    let by = |id: &str| config.services.iter().find(|s| s.id == id).expect(id);

    let rsiot = by("rsiot");
    assert_eq!(rsiot.template.as_deref(), Some("rsiot"));
    assert_eq!(rsiot.program, "bin/rs-iot", "program 继承模板");
    assert_eq!(
        rsiot.args,
        vec!["run", "--config", "{data_dir}/rs-iot.toml"]
    );
    assert_eq!(rsiot.health.as_deref(), Some("tcp://127.0.0.1:21000"));
    assert_eq!(rsiot.start_timeout_ms, Some(30_000));
    assert_eq!(rsiot.stop_timeout_ms, Some(8_000));
    assert_eq!(
        rsiot.required, None,
        "模板未写 required → 实例也为 None（核心链）"
    );
    assert_eq!(rsiot.name.as_deref(), Some("rs-iot 核心"), "实例 name 覆盖");

    let host = by("host");
    assert_eq!(host.program, "bin/webapp-host.exe");
    assert_eq!(
        host.depends_on,
        vec!["rsiot".to_string()],
        "实例 depends_on 覆盖模板"
    );
    assert_eq!(host.health.as_deref(), Some("http://127.0.0.1:21010/"));

    let sim = by("sim");
    assert_eq!(sim.program, "bin/simulator", "未覆盖的字段继承模板");
    assert_eq!(
        sim.args,
        vec!["run", "other.yaml"],
        "实例 args 覆盖模板 args"
    );
    assert_eq!(sim.required, Some(false), "模板 required=false 继承");
    assert_eq!(sim.cwd.as_deref(), Some("simulator"), "模板 cwd 继承");
    assert_eq!(sim.name, None);

    // 快照暴露 template（UI 显示来源）
    let snapshot = ui_snapshot(&dir.join("console.toml")).unwrap();
    let templates: Vec<Option<String>> = snapshot
        .services
        .iter()
        .map(|s| s.template.clone())
        .collect();
    assert_eq!(
        templates,
        vec![
            Some("rsiot".into()),
            Some("host".into()),
            Some("simulator".into())
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn disabled_or_unknown_template_is_rejected_with_a_clear_error() {
    let dir = temp_dir("reject");
    let disabled = r#"
[catalog.core]
program = "bin/core"
enabled = false
[[services]]
id = "a"
template = "core"
"#;
    let error = load_config(&write(&dir, disabled)).unwrap_err();
    assert!(error.contains("禁用") && error.contains("core"), "{error}");

    let unknown = r#"
[[services]]
id = "a"
template = "ghost"
"#;
    let error = load_config(&write(&dir, unknown)).unwrap_err();
    assert!(
        error.contains("ghost") && error.contains("catalog"),
        "{error}"
    );

    // 实例自己声明 program、不引用模板 → 不受 catalog 影响
    let plain = r#"
[catalog.core]
program = "bin/core"
enabled = false
[[services]]
id = "a"
program = "sh"
"#;
    load_config(&write(&dir, plain)).expect("unused disabled template is fine");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_keys_fail_fast_everywhere() {
    let dir = temp_dir("unknown");
    let cases = [
        ("top", "[app]\ntitle = \"x\"\nbogus = 1\n"),
        (
            "service",
            "[[services]]\nid = \"a\"\nprogram = \"sh\"\nbogus = 1\n",
        ),
        ("catalog", "[catalog.c]\nprogram = \"sh\"\nbogus = 1\n"),
        (
            "profile",
            "[profile.local]\nrsiot_base = \"http://127.0.0.1:1\"\nbogus = 1\n",
        ),
        ("host", "[host]\nbogus = \"x\"\n"),
        (
            "web",
            "[[web_entries]]\nid = \"w\"\ntitle = \"W\"\nurl = \"http://127.0.0.1/\"\nbogus = 1\n",
        ),
    ];
    for (name, text) in cases {
        let error = load_config(&write(&dir, text)).unwrap_err();
        assert!(error.contains("unknown field"), "{name}: {error}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn packaging_console_declares_templates_for_every_service() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../packaging/console.toml");
    let config = load_config(&path).expect("packaging/console.toml loads");
    for service in &config.services {
        assert!(
            service.template.is_some(),
            "服务 {} 应通过 [catalog] 模板声明：{:?}",
            service.id,
            service.template
        );
    }
    let by = |id: &str| config.services.iter().find(|s| s.id == id).unwrap();
    assert_eq!(by("rsiot").program, "bin/rs-iot");
    assert_eq!(by("host").program, "bin/webapp-host.exe");
    // 宿主依赖整条链（数据源 + 核心）：引导页以「必需服务全绿」为放行门槛，
    // 进外壳时 /api/rsiot 与 /api/sim 两个反代目标必须都已在线。
    assert_eq!(
        by("host").depends_on,
        vec!["simulator".to_string(), "rsiot".to_string()]
    );
    // 仿真器不带 depends_on —— 它是链首（数据源），核心起来时从站须已在监听。
    assert!(by("simulator").depends_on.is_empty());
    // 仿真器默认随核心链启动（九屏演示数据源）；按需在 console.toml 改回 false 手动拉起。
    assert_eq!(by("simulator").required, Some(true));
    assert!(config.catalog.contains_key("rsiot"));
    assert!(config.catalog.contains_key("host"));
    assert!(config.catalog.contains_key("simulator"));
    for (name, entry) in &config.catalog {
        assert!(entry.enabled, "打包模板 {name} 应启用");
        assert!(!entry.program.is_empty());
    }
}

#[test]
fn catalog_list_reports_enabled_and_used_by() {
    use rsiot_desktop_core::catalog_list;
    let dir = temp_dir("list");
    let config = load_config(&write(&dir, catalog_config())).unwrap();
    let list = catalog_list(&config);
    let names: Vec<&str> = list.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["host", "rsiot", "simulator"], "按名称排序");
    let rsiot = list.iter().find(|item| item.name == "rsiot").unwrap();
    assert!(rsiot.enabled);
    assert_eq!(rsiot.used_by, vec!["rsiot".to_string()]);
    let sim = list.iter().find(|item| item.name == "simulator").unwrap();
    assert_eq!(sim.used_by, vec!["sim".to_string()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn cli_catalog_and_snapshot_expose_templates() {
    use std::process::Command;
    let dir = temp_dir("cli");
    let config = write(&dir, catalog_config());
    let out = Command::new(env!("CARGO_BIN_EXE_rsiotctl"))
        .arg("--config")
        .arg(&config)
        .args(["catalog", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let list: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert!(list
        .iter()
        .any(|item| item["name"] == "rsiot" && item["enabled"] == true));
    assert!(list
        .iter()
        .any(|item| item["name"] == "simulator" && item["used_by"] == serde_json::json!(["sim"])));
    let out = Command::new(env!("CARGO_BIN_EXE_rsiotctl"))
        .arg("--config")
        .arg(&config)
        .args(["snapshot"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let snapshot: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(snapshot["services"][0]["template"], "rsiot");
    let out = Command::new(env!("CARGO_BIN_EXE_rsiotctl"))
        .arg("--config")
        .arg(&config)
        .args(["catalog"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("rsiot") && text.contains("enabled") && text.contains("used_by"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
