#![cfg(unix)]
//! P2-T2.6：start/stop 接入外部钩子的生命周期语义（设计 §4.3）。
//! 顺序文件 `<config_dir>/order` 记录 pre/svc/post 与 prestop/poststop。

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::{start_services, stop_services, switch_profile, system_status};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-hooklife-{}-{name}-{}",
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

fn console(dir: &Path, hooks: &str) -> PathBuf {
    let path = dir.join("console.toml");
    fs::write(
        &path,
        format!(
            r#"
[app]
auto_start = true

[[services]]
id = "svc"
program = "sh"
args = ["-c", "echo svc >> order; sleep 60"]
stop_timeout_ms = 2000
{hooks}
"#
        ),
    )
    .unwrap();
    path
}

fn order(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("order"))
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

#[cfg(unix)]
#[test]
fn start_runs_pre_and_post_hooks_around_services_in_order() {
    let dir = temp_dir("order");
    let config = console(
        &dir,
        r#"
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
"#,
    );
    start_services(&config, None, &mut |_| {}).expect("start ok");
    assert_eq!(order(&dir), vec!["pre", "svc", "post"]);
    stop_services(&config, None, &mut |_| {}).expect("stop ok");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn pre_start_required_failure_prevents_service_start() {
    let dir = temp_dir("pre-fail");
    let config = console(
        &dir,
        r#"
[[hooks]]
id = "broken"
stage = "pre_start"
program = "sh"
args = ["-c", "echo nope >&2; exit 1"]
"#,
    );
    let err = start_services(&config, None, &mut |_| {}).expect_err("pre_start 失败必须阻断");
    assert!(err.contains("broken"), "{err}");
    assert!(order(&dir).is_empty(), "服务不得启动: {:?}", order(&dir));
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn post_start_required_failure_returns_err_with_services_running() {
    let dir = temp_dir("post-fail");
    let config = console(
        &dir,
        r#"
[[hooks]]
id = "broken"
stage = "post_start"
program = "sh"
args = ["-c", "exit 2"]
"#,
    );
    let err = start_services(&config, None, &mut |_| {}).expect_err("post_start 失败必须返回 Err");
    assert!(err.contains("broken"), "{err}");
    // 服务已启动并保持运行（与旧 seed_required 行为一致：重试 start 可续跑）
    let status = system_status(&config).unwrap();
    assert!(status.iter().any(|s| s.id == "svc" && s.alive), "{status:?}");
    stop_services(&config, None, &mut |_| {}).expect("stop ok");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn stop_runs_pre_stop_and_post_stop_hooks() {
    let dir = temp_dir("stop-hooks");
    let config = console(
        &dir,
        r#"
[[hooks]]
id = "pre-stop"
stage = "pre_stop"
program = "sh"
args = ["-c", "echo prestop >> order"]

[[hooks]]
id = "post-stop"
stage = "post_stop"
program = "sh"
args = ["-c", "echo poststop >> order"]
"#,
    );
    start_services(&config, None, &mut |_| {}).expect("start ok");
    stop_services(&config, None, &mut |_| {}).expect("stop ok");
    let lines = order(&dir);
    assert_eq!(lines, vec!["svc", "prestop", "poststop"]);
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn profile_switch_runs_hooks_via_start_stop() {
    let dir = temp_dir("profile");
    let path = dir.join("console.toml");
    fs::write(
        &path,
        r#"
[app]
default_profile = "local"

[[services]]
id = "svc"
program = "sh"
args = ["-c", "echo svc >> order; sleep 60"]
stop_timeout_ms = 2000

[[hooks]]
id = "pre"
stage = "pre_start"
program = "sh"
args = ["-c", "echo pre >> order"]

[profile.local]

[profile.remote]
skip = ["svc"]
"#,
    )
    .unwrap();
    start_services(&path, None, &mut |_| {}).expect("start ok");
    assert_eq!(order(&dir), vec!["pre", "svc"]);
    // 切到 remote：svc 被 skip → stop_services(Some([svc]))；切换前有服务在跑 → 重新 start（跑 pre_start）
    let report = switch_profile(&path, "remote").expect("switch ok");
    assert_eq!(report.profile, "remote");
    let lines = order(&dir);
    assert_eq!(
        lines,
        vec!["pre", "svc", "pre"],
        "profile 切换经 start/stop 触发钩子: {lines:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn service_args_expand_all_placeholders() {
    let dir = temp_dir("placeholders");
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let path = dir.join("console.toml");
    fs::write(
        &path,
        r#"
[[services]]
id = "svc"
program = "sh"
args = [
  "-c",
  "echo {config_path} > cfg.txt; echo {state_dir} > state.txt; echo {log_dir} > log.txt; echo {data_dir} > data.txt; sleep 60",
]
stop_timeout_ms = 2000
"#,
    )
    .unwrap();
    start_services(&path, None, &mut |_| {}).expect("start ok");
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap().trim().to_string();
    assert_eq!(read("cfg.txt"), path.display().to_string());
    assert_eq!(read("state.txt"), dir.join(".desktop-console").display().to_string());
    assert_eq!(
        read("log.txt"),
        dir.join(".desktop-console/logs").display().to_string()
    );
    assert_eq!(read("data.txt"), dir.join("data").display().to_string());
    stop_services(&path, None, &mut |_| {}).expect("stop ok");
    let _ = fs::remove_dir_all(&dir);
}
