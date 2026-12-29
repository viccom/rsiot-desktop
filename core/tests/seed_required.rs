//! `[app] seed_required`：演示工程播种失败的**可见性**契约（2026-12-29 实测）。
//!
//! 九屏演示包里，`seed/*/manifest.json` 灌进去的模型/设备/实例/画面就是这个包的「数据」。
//! 旧行为是播种失败只发一行告警、`start` 仍返回 Ok：引导页据此放行 → 用户看到
//! 「页面能开，但管理台/HMI 取不到数」，且界面上没有任何失败痕迹。
//!
//! - `seed_required = true`（演示便携包）：播种失败必须让 `start` 以 Err 收尾，
//!   CLI 退出码非 0，引导页显示原因。
//! - 缺省 false（通用编排形态）：保持原行为 —— 无种子/播种失败都不拦核心链启动。
//!
//! 两例都用「服务无 health + 核心端口指向已释放端口」构造确定性失败：
//! 服务照起（`sh -c "sleep 30"`），但播种登录必 connection-refused → 快速失败，不依赖真栈。

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::{start_services, stop_services, Progress};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-seedreq-{}-{name}-{}",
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

/// 停掉测试拉起的服务并删除临时目录（panic 路径也要收，别留孤儿 sleep）。
struct Guard(PathBuf);
impl Drop for Guard {
    fn drop(&mut self) {
        if !self.0.exists() {
            return;
        }
        let _ = stop_services(&self.0.join("console.toml"), None, &mut |_| {});
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 一个确定没人监听的回环端口（绑定后立刻释放）。
fn dead_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// 便携包最小骨架：`portable.marker` + 一个无 health 的服务 + 一份可装载的种子。
/// `seed_required` 为 None 时整行不写（走缺省分支）。
fn write_package(dir: &Path, core_port: u16, seed_required: Option<bool>) -> PathBuf {
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let config_path = dir.join("console.toml");
    fs::write(
        &config_path,
        format!(
            r#"
[app]
title = "seed_required 契约"
first_run = true
auto_start = false
admin_password = "admin"
{seed_required}

[[services]]
id = "sleeper"
name = "占位服务"
program = "sh"
args = ["-c", "sleep 30"]
stop_timeout_ms = 3000

[host]
listen = "127.0.0.1:0"
rsiot_base = "http://127.0.0.1:{core_port}"
"#,
            seed_required = match seed_required {
                Some(value) => format!("seed_required = {value}"),
                None => String::new(),
            },
        ),
    )
    .unwrap();

    let seed = dir.join("seed/demo");
    fs::create_dir_all(seed.join("screens")).unwrap();
    fs::write(
        seed.join("manifest.json"),
        r#"{"name":"demo","screens":[{"slug":"a","file":"screens/a.json"}]}"#,
    )
    .unwrap();
    fs::write(seed.join("screens/a.json"), r#"{"name":"A"}"#).unwrap();
    config_path
}

fn run_start(config: &Path) -> (Result<(), String>, Vec<Progress>) {
    let mut progress = Vec::new();
    let result = start_services(config, None, &mut |item| progress.push(item));
    (result, progress)
}

fn demo_lines(progress: &[Progress]) -> Vec<String> {
    progress
        .iter()
        .filter(|item| item.step == "demo")
        .map(|item| item.message.clone())
        .collect()
}

/// 演示形态：播种失败 → start 必须失败，并把原因带出来（引导页据此停在错误态）。
#[cfg(unix)]
#[test]
fn seed_required_true_makes_start_fail() {
    let dir = temp_dir("required");
    let _guard = Guard(dir.clone());
    let config = write_package(&dir, dead_port(), Some(true));

    let (result, progress) = run_start(&config);
    let error = result.expect_err("seed_required=true 时播种失败必须让 start 失败");
    assert!(error.contains("演示工程"), "{error}");
    let lines = demo_lines(&progress);
    assert!(
        lines.iter().any(|line| line.contains("播种未完成")),
        "应有一行 demo 失败进度：{lines:?}"
    );
}

/// 通用形态（缺省）：播种失败只告警，核心链照起、`start` 照返回 Ok —— 不因缺种子起不来。
#[cfg(unix)]
#[test]
fn seed_required_default_stays_non_fatal() {
    let dir = temp_dir("default");
    let _guard = Guard(dir.clone());
    let config = write_package(&dir, dead_port(), None);

    let (result, progress) = run_start(&config);
    result.unwrap_or_else(|error| panic!("缺省 seed_required=false：播种失败不该拦启动：{error}"));
    let lines = demo_lines(&progress);
    assert!(
        lines.iter().any(|line| line.contains("播种未完成")),
        "仍须把失败说出来（只是不致命）：{lines:?}"
    );
    // 服务确实起来了（说明失败发生在服务链之后，而不是把链带崩）。
    let status = rsiot_desktop_core::system_status(&config).unwrap();
    assert!(
        status.iter().any(|item| item.id == "sleeper" && item.alive),
        "{status:?}"
    );
}
