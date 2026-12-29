//! TCA-D6：profile 本地/远程核心切换。
//!
//! - 活动 profile：env `RSIOT_DESKTOP_PROFILE` > 状态文件 `<state_dir>/profile` > `[app].default_profile` > `local`
//! - `skip`：该 profile 下跳过的服务（remote 跳过本地核心）；`start` 不拉起、显式点名报错
//! - `host.toml` 的 `rsiot_base` 随 profile 重写并重启宿主（引用 host.toml 的服务）
//! - 非回环核心不做首启口令轮换（远端核心的凭据不属于本机）

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::first_run;
use rsiot_desktop_core::{active_profile_with, load_config};

// 启动真实进程的用例只在 unix 跑（夹具是 `sh -c sleep`）；其余断言与平台无关。
#[cfg(unix)]
use rsiot_desktop_core::{
    active_profile, start_services, stop_services, switch_profile, system_status, ui_snapshot,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-profile-{}-{name}-{}",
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

fn console(dir: &Path) -> PathBuf {
    fs::write(dir.join("portable.marker"), b"").unwrap();
    for rel in ["web/admin", "web/hmi", "web/sim"] {
        fs::create_dir_all(dir.join(rel)).unwrap();
    }
    let path = dir.join("console.toml");
    fs::write(
        &path,
        r#"
[app]
title = "Profile"
first_run = true
default_profile = "local"
state_dir = ".rsiot-desktop"

[catalog.rsiot]
program = "sh"
args = ["-c", "sleep 60"]
stop_timeout_ms = 2000

[catalog.host]
program = "sh"
args = ["-c", "sleep 60", "{data_dir}/host.toml"]
stop_timeout_ms = 2000

[[services]]
id = "rsiot"
name = "rs-iot 核心"
template = "rsiot"

[[services]]
id = "host"
name = "Web 宿主"
template = "host"
depends_on = ["rsiot"]

[host]
listen = "127.0.0.1:21010"
rsiot_base = "http://127.0.0.1:21000"
simulator_base = "http://127.0.0.1:21030"

[host.mounts]
admin = "web/admin"
hmi = "web/hmi"
sim = "web/sim"

[profile.local]
rsiot_base = "http://127.0.0.1:21000"

[profile.remote]
rsiot_base = "http://10.0.0.1:20000"
skip = ["rsiot"]
"#,
    )
    .unwrap();
    path
}

#[cfg(unix)]
fn status_by_id(
    config: &Path,
) -> std::collections::BTreeMap<String, rsiot_desktop_core::ServiceStatus> {
    system_status(config)
        .unwrap()
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect()
}

#[test]
fn active_profile_resolution_order_and_validation() {
    let dir = temp_dir("resolve");
    let config = load_config(&console(&dir)).unwrap();
    // 缺省 → local
    assert_eq!(
        active_profile_with(&config, None, None).unwrap().as_deref(),
        Some("local")
    );
    // 状态文件 > default
    assert_eq!(
        active_profile_with(&config, None, Some("remote"))
            .unwrap()
            .as_deref(),
        Some("remote")
    );
    // env > 状态文件
    assert_eq!(
        active_profile_with(&config, Some("local"), Some("remote"))
            .unwrap()
            .as_deref(),
        Some("local")
    );
    // 空串视为未设置
    assert_eq!(
        active_profile_with(&config, Some(""), Some(" "))
            .unwrap()
            .as_deref(),
        Some("local")
    );
    // 未知 profile → 明确报错并列出可用项
    let error = active_profile_with(&config, Some("ghost"), None).unwrap_err();
    assert!(
        error.contains("ghost") && error.contains("remote"),
        "{error}"
    );

    // default_profile 指向不存在的 profile → 配置错误
    let bad = dir.join("bad.toml");
    fs::write(
        &bad,
        "[app]\ndefault_profile = \"nope\"\n[profile.local]\nrsiot_base = \"http://127.0.0.1:1\"\n",
    )
    .unwrap();
    let error = load_config(&bad).unwrap_err();
    assert!(
        error.contains("default_profile") && error.contains("nope"),
        "{error}"
    );
    // skip 指向不存在的服务 → 配置错误
    let bad = dir.join("bad2.toml");
    fs::write(
        &bad,
        "[[services]]\nid = \"a\"\nprogram = \"sh\"\n[profile.local]\nskip = [\"ghost\"]\n",
    )
    .unwrap();
    let error = load_config(&bad).unwrap_err();
    assert!(error.contains("ghost"), "{error}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn effective_rsiot_base_follows_profile_and_loopback_is_detected() {
    assert!(first_run::is_loopback_base("http://127.0.0.1:21000"));
    assert!(first_run::is_loopback_base("http://localhost:21000"));
    assert!(first_run::is_loopback_base("http://[::1]:21000"));
    assert!(!first_run::is_loopback_base("http://10.0.0.1:20000"));
    assert!(!first_run::is_loopback_base("garbage"));
}

#[cfg(unix)]
#[test]
fn switching_to_remote_skips_local_core_rewrites_host_toml_and_restarts_host() {
    let dir = temp_dir("switch");
    let config = console(&dir);
    assert_eq!(
        active_profile(&config, &load_config(&config).unwrap())
            .unwrap()
            .as_deref(),
        Some("local")
    );

    start_services(&config, None, &mut |_| {}).expect("start local chain");
    let local = status_by_id(&config);
    assert!(local["rsiot"].alive && local["host"].alive);
    assert!(!local["rsiot"].skipped && !local["host"].skipped);
    let host_pid_local = local["host"].pid.unwrap();
    let host_toml = dir.join("data/host.toml");
    assert!(fs::read_to_string(&host_toml)
        .unwrap()
        .contains("rsiot_base = \"http://127.0.0.1:21000\""));

    // ---- 切到 remote：本地核心停止（skipped）、host.toml 指向远端、宿主重启 ----
    let report = switch_profile(&config, "remote").expect("switch to remote");
    assert_eq!(report.profile, "remote");
    assert_eq!(report.skipped, vec!["rsiot".to_string()]);
    assert!(
        report.host_rewritten,
        "host.toml 的 rsiot_base 必须随 profile 重写"
    );
    assert!(fs::read_to_string(&host_toml)
        .unwrap()
        .contains("rsiot_base = \"http://10.0.0.1:20000\""));
    assert!(
        fs::read_to_string(dir.join(".rsiot-desktop/profile"))
            .unwrap()
            .trim()
            == "remote",
        "状态文件记录活动 profile"
    );

    let remote = status_by_id(&config);
    assert!(
        remote["rsiot"].skipped && !remote["rsiot"].alive,
        "remote 下本地核心跳过且停止：{:?}",
        remote["rsiot"]
    );
    assert!(
        !remote["host"].skipped && remote["host"].alive,
        "宿主继续运行：{:?}",
        remote["host"]
    );
    assert_ne!(
        remote["host"].pid,
        Some(host_pid_local),
        "宿主必须重启以加载新 host.toml"
    );

    // 显式点名被跳过的服务 → 明确报错
    let error = start_services(&config, Some(&["rsiot".to_string()]), &mut |_| {}).unwrap_err();
    assert!(
        error.contains("rsiot") && error.contains("remote"),
        "{error}"
    );

    // 快照暴露 profile 信息
    let snapshot = ui_snapshot(&config).unwrap();
    assert_eq!(snapshot.profile, "remote");
    assert_eq!(
        snapshot.profiles,
        vec!["local".to_string(), "remote".to_string()]
    );
    assert!(snapshot.profile_remote);
    assert!(
        snapshot
            .services
            .iter()
            .find(|s| s.id == "rsiot")
            .unwrap()
            .skipped
    );

    // 非回环核心不做口令轮换：凭据保持未应用（不会去连 10.0.0.1）
    let creds: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("data/credentials.json")).unwrap())
            .unwrap();
    assert_eq!(creds["applied"], serde_json::Value::Bool(false));

    // ---- 切回 local：核心链重新拉起、host.toml 恢复、宿主再重启 ----
    let report = switch_profile(&config, "local").expect("switch back to local");
    assert!(report.host_rewritten);
    assert!(
        report.restarted.iter().any(|id| id == "host"),
        "{:?}",
        report.restarted
    );
    assert!(fs::read_to_string(&host_toml)
        .unwrap()
        .contains("rsiot_base = \"http://127.0.0.1:21000\""));
    let back = status_by_id(&config);
    assert!(
        back["rsiot"].alive && !back["rsiot"].skipped,
        "切回 local 核心应重新启动"
    );
    assert!(back["host"].alive);
    let _ = stop_services(&config, None, &mut |_| {});
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn start_in_remote_profile_never_touches_local_core_and_cli_reports_profile() {
    use std::process::Command;
    let dir = temp_dir("remote-start");
    let config = console(&dir);
    // 先切 remote（未启动任何服务）
    switch_profile(&config, "remote").expect("switch");
    start_services(&config, None, &mut |_| {}).expect("start in remote");
    let status = status_by_id(&config);
    assert!(status["rsiot"].skipped && !status["rsiot"].alive);
    assert!(status["host"].alive);

    let ctl = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_rsiotctl"))
            .arg("--config")
            .arg(&config)
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (code, out, err) = ctl(&["profile"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("remote") && out.contains("rsiot"),
        "profile 输出须含活动 profile 与跳过项：{out}"
    );
    let (code, out, err) = ctl(&["doctor"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("profile") && out.contains("remote"), "{out}");
    let (code, _, err) = ctl(&["profile", "ghost"]);
    assert_eq!(code, 2, "未知 profile 须为用法错误：{err}");
    let (code, _, err) = ctl(&["profile", "local"]);
    assert_eq!(code, 0, "{err}");
    let _ = stop_services(&config, None, &mut |_| {});
    let _ = fs::remove_dir_all(&dir);
}
