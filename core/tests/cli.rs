//! TCA-T6：`rsiotctl` 命令契约——`status --json` / `start [id]` / `stop` / `init` / `doctor`，
//! 退出码 0（成功）/ 2（用法或配置错误）/ 3（运行失败或 doctor 发现问题）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiotctl-cli-{}-{name}-{}",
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

struct Guard(PathBuf);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 运行真实二进制，返回 (exit code, stdout, stderr)。
fn ctl(config: Option<&Path>, args: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsiotctl"));
    if let Some(config) = config {
        command.arg("--config").arg(config);
    }
    command.args(args);
    let output = command.output().expect("spawn rsiotctl");
    let code = output.status.code().unwrap_or(-1);
    (
        code,
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

#[cfg(unix)]
fn status_json(config: &Path) -> Vec<serde_json::Value> {
    let (code, out, err) = ctl(Some(config), &["status", "--json"]);
    assert_eq!(code, 0, "status --json failed: {err}");
    serde_json::from_str(&out).expect("status --json must be a JSON array")
}

#[cfg(unix)]
fn sleep_config(dir: &Path) -> PathBuf {
    let path = dir.join("console.toml");
    fs::write(
        &path,
        r#"
[app]
title = "CLI"

[[services]]
id = "base"
program = "sh"
args = ["-c", "sleep 60"]
stop_timeout_ms = 2000

[[services]]
id = "middle"
program = "sh"
args = ["-c", "sleep 60"]
depends_on = ["base"]
stop_timeout_ms = 2000

[[services]]
id = "leaf"
program = "sh"
args = ["-c", "sleep 60"]
depends_on = ["middle"]
stop_timeout_ms = 2000

[[services]]
id = "optional"
program = "sh"
args = ["-c", "sleep 60"]
required = false
stop_timeout_ms = 2000
"#,
    )
    .unwrap();
    path
}

#[cfg(unix)]
#[test]
fn status_json_exposes_the_ui_contract() {
    let dir = temp_dir("status");
    let guard = Guard(dir.clone());
    let config = sleep_config(&dir);
    let items = status_json(&config);
    assert_eq!(items.len(), 4);
    for item in &items {
        for key in [
            "id",
            "name",
            "program",
            "args",
            "depends_on",
            "health",
            "alive",
            "healthy",
            "managed",
            "log",
            "log_tail",
            // 引导页据 required 决定「进外壳前必须就绪」的服务集合；缺这个字段时
            // bootstrap.js 会把可选程序也当门槛 → 裁剪包（required=false）永久卡在引导页。
            "required",
            // 外壳页据 resident 把常驻控制台（webapp-host）从服务列表里剔除，且「停止全部」
            // 不停它；缺这个字段时宿主行会重新出现、被用户当成「停不掉的后台进程」。
            "resident",
        ] {
            assert!(item.get(key).is_some(), "status item 缺字段 {key}: {item}");
        }
        assert_eq!(item["alive"], false);
        assert_eq!(item["managed"], false);
        assert!(item["pid"].is_null());
        assert_eq!(item["resident"], false, "普通后台服务不是常驻控制台");
    }
    let (code, out, _) = ctl(Some(&config), &["status"]);
    assert_eq!(code, 0);
    assert_eq!(
        out.lines().count(),
        4,
        "text status: one line per service:\n{out}"
    );
    assert!(out.lines().all(|line| line.contains("\tstopped\t")));
    drop(guard);
}

#[cfg(unix)]
#[test]
fn start_with_id_pulls_dependencies_only_and_stop_is_targeted() {
    let dir = temp_dir("ids");
    let guard = Guard(dir.clone());
    let config = sleep_config(&dir);

    let (code, out, err) = ctl(Some(&config), &["start", "leaf"]);
    assert_eq!(code, 0, "start leaf: {err}");
    assert!(
        out.contains("base 已就绪") && out.contains("middle 已就绪") && out.contains("leaf 已就绪")
    );
    let alive = |id: &str| {
        status_json(&config)
            .into_iter()
            .find(|item| item["id"] == id)
            .map(|item| item["alive"] == true)
            .unwrap_or(false)
    };
    assert!(alive("base") && alive("middle") && alive("leaf"));
    assert!(!alive("optional"), "未被请求的可选程序不得启动");

    let (code, _, err) = ctl(Some(&config), &["stop", "leaf"]);
    assert_eq!(code, 0, "stop leaf: {err}");
    assert!(!alive("leaf"));
    assert!(alive("base") && alive("middle"), "stop 只停被点名的服务");

    let (code, _, err) = ctl(Some(&config), &["stop"]);
    assert_eq!(code, 0, "{err}");
    assert!(status_json(&config)
        .iter()
        .all(|item| item["alive"] == false));
    drop(guard);
}

#[cfg(unix)]
#[test]
fn start_without_ids_skips_optional_programs() {
    let dir = temp_dir("optional");
    let guard = Guard(dir.clone());
    let config = sleep_config(&dir);
    let (code, out, err) = ctl(Some(&config), &["start"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        !out.contains("optional 已就绪"),
        "可选程序不得随 start 拉起：{out}"
    );
    let alive = |id: &str| {
        status_json(&config)
            .into_iter()
            .find(|item| item["id"] == id)
            .map(|item| item["alive"] == true)
            .unwrap_or(false)
    };
    assert!(alive("base") && alive("middle") && alive("leaf"));
    assert!(!alive("optional"));
    let (code, _, err) = ctl(Some(&config), &["start", "optional"]);
    assert_eq!(code, 0, "显式点名可选程序应可启动：{err}");
    assert!(alive("optional"));
    let (code, _, err) = ctl(Some(&config), &["stop"]);
    assert_eq!(code, 0, "{err}");
    drop(guard);
}

/// 当前平台一定存在的 shell 名（doctor 会探测 program 能否在 PATH/包根定位）。
fn shell_program() -> &'static str {
    if cfg!(windows) {
        "cmd"
    } else {
        "sh"
    }
}

/// 通用配置（便携模式）：服务 args 引用 {data_dir} + 一个 init 钩子。
fn hook_config(dir: &Path, program: &str) -> PathBuf {
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let path = dir.join("console.toml");
    fs::write(
        &path,
        format!(
            r#"
[app]
title = "Doctor"

[[services]]
id = "core"
program = "{program}"
args = ["run", "--config", "{{data_dir}}/core.toml"]
health = "tcp://127.0.0.1:21000"

[host]
listen = "127.0.0.1:21010"

[host.upstreams]
core = "http://127.0.0.1:21000"

[[host.proxy]]
mount = "/api/core"
upstream = "core"
strip = "/api/core"

[[hooks]]
id = "init"
stage = "pre_start"
program = "{shell}"
args = ["-c", "echo hook-ran"]
"#,
            shell = shell_program()
        ),
    )
    .unwrap();
    path
}

#[test]
fn doctor_reports_data_and_hooks_and_hook_cli_runs() {
    let dir = temp_dir("doctor");
    let guard = Guard(dir.clone());
    let config = hook_config(&dir, shell_program());

    let (code, out, err) = ctl(Some(&config), &["doctor"]);
    assert_eq!(code, 0, "doctor: {err}\n{out}");
    assert!(
        out.contains(&dir.join("data").display().to_string()),
        "便携数据目录应出现在 doctor 输出：{out}"
    );
    let (code, out, err) = ctl(Some(&config), &["doctor", "--json"]);
    assert_eq!(code, 0, "{err}");
    let report: serde_json::Value = serde_json::from_str(&out).expect("doctor --json must parse");
    assert_eq!(report["ok"], true, "{out}");
    let items = report["items"].as_array().unwrap();
    for key in [
        "config",
        "profile",
        "data",
        "hook:init",
        "bin:core",
        "port:core",
        "writable",
    ] {
        assert!(
            items.iter().any(|item| item["kind"] == key),
            "doctor 缺检查项 {key}: {out}"
        );
    }

    let (code, out, err) = ctl(Some(&config), &["hooks", "--json"]);
    assert_eq!(code, 0, "{err}");
    let hooks: serde_json::Value = serde_json::from_str(&out).expect("hooks --json");
    assert_eq!(hooks[0]["id"], "init");
    assert_eq!(hooks[0]["stage"], "pre_start");

    #[cfg(unix)]
    {
        let (code, out, err) = ctl(Some(&config), &["hook", "init"]);
        assert_eq!(code, 0, "hook init: {err}");
        assert!(out.contains("hook-ran"), "{out}");
        let (code, _, _) = ctl(Some(&config), &["hook", "ghost"]);
        assert_eq!(code, 3, "未知 hook id 属运行失败（3）");
    }
    drop(guard);
}

#[test]
fn doctor_fails_with_exit_3_when_a_program_is_missing() {
    let dir = temp_dir("missing-bin");
    let guard = Guard(dir.clone());
    let config = hook_config(&dir, "bin/does-not-exist");
    let (code, out, err) = ctl(Some(&config), &["doctor"]);
    assert_eq!(code, 3, "missing program must be exit 3: {err}");
    assert!(out.contains("missing"), "{out}");
    assert!(out.contains("does-not-exist"), "{out}");
    let (code, out, _) = ctl(Some(&config), &["doctor", "--json"]);
    assert_eq!(code, 3);
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["ok"], false);
    assert!(report["problems"].as_u64().unwrap() >= 1);
    drop(guard);
}

#[test]
fn exit_codes_are_contractual() {
    let dir = temp_dir("exit-codes");
    let guard = Guard(dir.clone());
    let config = hook_config(&dir, shell_program());

    // 2：未知命令 / 缺少参数 / 配置文件不存在 / 非法配置 / 未知服务 id
    let (code, _, err) = ctl(Some(&config), &["frobnicate"]);
    assert_eq!(code, 2, "unknown command must be exit 2: {err}");
    let (code, _, err) = ctl(Some(&config), &["--config"]);
    assert_eq!(code, 2, "missing --config value must be exit 2: {err}");
    let (code, _, err) = ctl(Some(&dir.join("nope.toml")), &["status"]);
    assert_eq!(code, 2, "missing config must be exit 2: {err}");
    fs::write(dir.join("broken.toml"), "[app\n").unwrap();
    let (code, _, err) = ctl(Some(&dir.join("broken.toml")), &["status"]);
    assert_eq!(code, 2, "invalid config must be exit 2: {err}");
    let (code, out, err) = ctl(Some(&config), &["start", "ghost"]);
    assert_eq!(code, 2, "unknown service id must be exit 2: {err}{out}");

    // 2：已移除的 rs-iot 专用命令 → 明确迁移提示
    for command in ["init", "secure-admin", "demo"] {
        let (code, _, err) = ctl(Some(&config), &[command]);
        assert_eq!(code, 2, "{command} 已移除应为用法错误: {err}");
        assert!(err.contains("已移除"), "{command}: {err}");
    }

    // 0：--help 列出通用命令
    let (code, out, _) = ctl(None, &["--help"]);
    assert_eq!(code, 0);
    for word in [
        "status",
        "start",
        "stop",
        "hooks",
        "hook",
        "doctor",
        "snapshot",
    ] {
        assert!(out.contains(word), "help must list {word}:\n{out}");
    }
    drop(guard);
}

#[cfg(unix)]
#[test]
fn start_failure_is_exit_3_and_reports_progress() {
    let dir = temp_dir("fail");
    let guard = Guard(dir.clone());
    let path = dir.join("console.toml");
    fs::write(
        &path,
        r#"
[app]
title = "Fail"
[[services]]
id = "boom"
program = "sh"
args = ["-c", "echo exploded-on-purpose >&2; exit 9"]
stop_timeout_ms = 2000
"#,
    )
    .unwrap();
    let (code, out, err) = ctl(Some(&path), &["start"]);
    assert_eq!(code, 3, "runtime start failure must be exit 3: {err}");
    assert!(
        out.contains("starting") || err.contains("boom"),
        "{out}{err}"
    );
    drop(guard);
}

#[test]
fn config_env_aliases_new_and_legacy() {
    let dir = temp_dir("env-alias");
    let guard = Guard(dir.clone());
    let config = hook_config(&dir, shell_program());

    let run = |new_env: Option<&Path>, old_env: Option<&Path>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rsiotctl"));
        command
            .env_remove("DESKTOP_CONSOLE_CONFIG")
            .env_remove("RSIOT_DESKTOP_CONFIG")
            .arg("status");
        if let Some(path) = new_env {
            command.env("DESKTOP_CONSOLE_CONFIG", path);
        }
        if let Some(path) = old_env {
            command.env("RSIOT_DESKTOP_CONFIG", path);
        }
        let output = command.output().expect("spawn rsiotctl");
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).to_string(),
            String::from_utf8_lossy(&output.stderr).to_string(),
        )
    };

    // 旧名仍可用
    let (code, out, err) = run(None, Some(&config));
    assert_eq!(code, 0, "legacy env: {err}\n{out}");
    assert!(out.contains("core"), "{out}");
    // 新名可用
    let (code, out, err) = run(Some(&config), None);
    assert_eq!(code, 0, "new env: {err}\n{out}");
    assert!(out.contains("core"), "{out}");
    // 新名优先于旧名（旧名指向不存在的文件也不影响）
    let (code, out, err) = run(Some(&config), Some(&dir.join("nope.toml")));
    assert_eq!(code, 0, "new env must win: {err}\n{out}");
    assert!(out.contains("core"), "{out}");
    drop(guard);
}
