//! P2-T2.4：`[[hooks]]` 外部生命周期钩子——配置校验、上下文 JSON、逐行进度、超时杀树。

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use rsiot_desktop_core::hooks::{self, HookStage};
use rsiot_desktop_core::load_config;
#[cfg(unix)]
use rsiot_desktop_core::Progress;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-hooks-{}-{name}-{}",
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

fn write_config(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("console.toml");
    fs::write(&path, body).unwrap();
    path
}

#[cfg(unix)]
fn collect_stage(
    cfg: &Path,
    config: &rsiot_desktop_core::LauncherConfig,
    stage: HookStage,
) -> (Result<(), String>, Vec<(String, String)>) {
    let data_dir = rsiot_desktop_core::paths::data_dir(cfg, config).ok();
    let mut events: Vec<(String, String)> = Vec::new();
    let result = hooks::run_stage(cfg, config, stage, data_dir.as_deref(), &mut |p: Progress| {
        events.push((p.step, p.message));
    });
    (result, events)
}

#[test]
fn validation_rejects_bad_hooks() {
    let dir = temp_dir("validation");
    let cfg = write_config(
        &dir,
        r#"
[[hooks]]
id = "dup"
stage = "pre_start"
program = "sh"

[[hooks]]
id = "dup"
stage = "post_start"
program = "sh"
"#,
    );
    let err = load_config(&cfg).unwrap_err();
    assert!(err.contains("重复"), "{err}");

    let cfg = write_config(
        &dir,
        r#"
[[hooks]]
id = "empty-program"
stage = "pre_start"
program = "   "
"#,
    );
    let err = load_config(&cfg).unwrap_err();
    assert!(err.contains("program"), "{err}");

    let cfg = write_config(
        &dir,
        r#"
[[hooks]]
id = "zero-timeout"
stage = "pre_start"
program = "sh"
timeout_ms = 0
"#,
    );
    let err = load_config(&cfg).unwrap_err();
    assert!(err.contains("timeout"), "{err}");

    let cfg = write_config(
        &dir,
        r#"
[[hooks]]
id = "bad-stage"
stage = "whenever"
program = "sh"
"#,
    );
    assert!(load_config(&cfg).is_err(), "未知 stage 应解析失败");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn runs_stages_in_declaration_order_and_forwards_output() {
    let dir = temp_dir("order");
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let cfg = write_config(
        &dir,
        r#"
[host]
listen = "127.0.0.1:21010"
[host.upstreams]
core = "http://127.0.0.1:21000"

[vars.demo]
greeting = "hi"

[[hooks]]
id = "a"
stage = "pre_start"
program = "sh"
args = ["-c", "echo A1; echo A2"]

[[hooks]]
id = "b"
stage = "pre_start"
program = "sh"
args = ["-c", "echo B1"]

[[hooks]]
id = "c"
stage = "post_start"
program = "sh"
args = ["-c", "echo C1"]
"#,
    );
    let config = load_config(&cfg).unwrap();

    let (result, events) = collect_stage(&cfg, &config, HookStage::PreStart);
    assert!(result.is_ok(), "{result:?}");
    let seq: Vec<(&str, &str)> = events
        .iter()
        .map(|(s, m)| (s.as_str(), m.as_str()))
        .collect();
    assert_eq!(
        seq,
        vec![("hook:a", "A1"), ("hook:a", "A2"), ("hook:b", "B1")],
        "按声明顺序执行并逐行上报"
    );

    let (result, events) = collect_stage(&cfg, &config, HookStage::PostStart);
    assert!(result.is_ok());
    assert_eq!(
        events
            .iter()
            .map(|(s, m)| (s.as_str(), m.as_str()))
            .collect::<Vec<_>>(),
        vec![("hook:c", "C1")]
    );

    // 上下文 JSON：data_dir/state/log/profile/host_base/upstreams/vars 均在
    let ctx_path = dir.join(".desktop-console/hook-context.json");
    let ctx: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&ctx_path).unwrap()).unwrap();
    assert_eq!(ctx["data_dir"], dir.join("data").display().to_string());
    assert_eq!(
        ctx["state_dir"],
        dir.join(".desktop-console").display().to_string()
    );
    assert_eq!(
        ctx["log_dir"],
        dir.join(".desktop-console/logs").display().to_string()
    );
    assert_eq!(ctx["host_base"], "http://127.0.0.1:21010");
    assert_eq!(ctx["upstreams"]["core"], "http://127.0.0.1:21000");
    assert_eq!(ctx["vars"]["demo"]["greeting"], "hi");
    assert!(ctx["profile"].is_null());
    // 钩子日志文件落盘
    assert!(dir.join(".desktop-console/logs/hooks/a.log").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn required_false_warns_and_required_true_fails() {
    let dir = temp_dir("required");
    let cfg = write_config(
        &dir,
        r#"
[[hooks]]
id = "soft"
stage = "pre_start"
program = "sh"
args = ["-c", "echo boom; exit 3"]
required = false

[[hooks]]
id = "hard"
stage = "pre_start"
program = "sh"
args = ["-c", "echo boom; exit 3"]
"#,
    );
    let config = load_config(&cfg).unwrap();

    // 两条都失败：soft 只告警，hard 阻断 → Err
    let (result, events) = collect_stage(&cfg, &config, HookStage::PreStart);
    let err = result.expect_err("hard 钩子 required=true 必须失败");
    assert!(err.contains("hard"), "{err}");
    assert!(err.contains("boom"), "错误含最后输出: {err}");
    // soft 失败时有告警进度
    assert!(
        events
            .iter()
            .any(|(step, msg)| step == "hook:soft" && msg.contains("非致命")),
        "soft 失败应告警: {events:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn timeout_kills_process_tree_and_fails() {
    let dir = temp_dir("timeout");
    let cfg = write_config(
        &dir,
        r#"
[[hooks]]
id = "slow"
stage = "pre_start"
program = "sh"
args = ["-c", "sleep 30"]
timeout_ms = 300
"#,
    );
    let config = load_config(&cfg).unwrap();
    let started = std::time::Instant::now();
    let (result, _) = collect_stage(&cfg, &config, HookStage::PreStart);
    let elapsed = started.elapsed();
    let err = result.expect_err("超时必须失败");
    assert!(err.contains("超时"), "{err}");
    assert!(elapsed.as_secs() < 10, "超时应尽快返回，实际 {elapsed:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn env_and_placeholders_reach_hook() {
    let dir = temp_dir("env");
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let cfg = write_config(
        &dir,
        r#"
[app]
default_profile = "local"

[profile.local]

[[hooks]]
id = "envcheck"
stage = "post_start"
program = "sh"
env = { EXTRA = "X-{log_dir}" }
args = [
  "-c",
  "echo \"data={data_dir} cfg={config_path} state={state_dir} log={log_dir} id=$DESKTOP_HOOK_ID stage=$DESKTOP_HOOK_STAGE extra=$EXTRA prof=$DESKTOP_PROFILE ctx=$DESKTOP_CONTEXT_FILE\"",
]
"#,
    );
    let config = load_config(&cfg).unwrap();
    let (result, events) = collect_stage(&cfg, &config, HookStage::PostStart);
    assert!(result.is_ok(), "{result:?}");
    let line = events
        .iter()
        .find(|(step, _)| step == "hook:envcheck")
        .map(|(_, m)| m.clone())
        .expect("hook output line");
    assert!(line.contains(&format!("data={}", dir.join("data").display())), "{line}");
    assert!(line.contains(&format!("cfg={}", cfg.display())), "{line}");
    assert!(line.contains(&format!("state={}", dir.join(".desktop-console").display())), "{line}");
    assert!(line.contains(&format!("log={}", dir.join(".desktop-console/logs").display())), "{line}");
    assert!(line.contains("id=envcheck"), "{line}");
    assert!(line.contains("stage=post_start"), "{line}");
    assert!(
        line.contains(&format!(
            "extra=X-{}",
            dir.join(".desktop-console/logs").display()
        )),
        "{line}"
    );
    assert!(line.contains("prof=local"), "{line}");
    assert!(
        line.contains(&format!(
            "ctx={}",
            dir.join(".desktop-console/hook-context.json").display()
        )),
        "{line}"
    );
    let _ = fs::remove_dir_all(&dir);
}
