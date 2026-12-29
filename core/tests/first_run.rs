//! TCA-T2：首启配置生成 + 凭据（落盘/幂等/便携模式/权限/占位符）。
//!
//! `ensure_in(.., Some(user_data_home))` 显式注入用户数据目录，测试不依赖进程环境变量。

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::first_run::{self, FirstRunOutcome};
use rsiot_desktop_core::load_config;

// 启动真实进程与用权限位模拟只读目录的用例只在 unix 跑（Windows 的只读位不阻止
// 在目录内创建文件，语义不同）。
#[cfg(unix)]
use rsiot_desktop_core::{start_services, stop_services, system_status};
#[cfg(unix)]
use std::sync::Arc;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-first-run-{}-{name}-{}",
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

/// 用例结束清临时目录；unix 下顺带恢复被测试改成只读的目录权限。
struct Guard(PathBuf);

impl Drop for Guard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 写一份开启首启生成的 console.toml（三套挂载目录真实存在），可选 portable.marker。
fn console(dir: &Path, portable: bool) -> PathBuf {
    for rel in ["web/admin", "web/hmi", "web/sim"] {
        fs::create_dir_all(dir.join(rel)).unwrap();
        fs::write(dir.join(rel).join("index.html"), "<html></html>").unwrap();
    }
    if portable {
        fs::write(dir.join("portable.marker"), b"").unwrap();
    }
    let path = dir.join("console.toml");
    fs::write(
        &path,
        r#"
[app]
title = "First Run"
first_run = true

[[services]]
id = "rsiot"
program = "bin/rs-iot"
args = ["run", "--config", "{data_dir}/rs-iot.toml"]
health = "tcp://127.0.0.1:21000"

[[services]]
id = "host"
program = "webapp-host"
args = ["--config", "{data_dir}/host.toml"]
depends_on = ["rsiot"]
health = "http://127.0.0.1:21010/"

[host]
listen = "127.0.0.1:21010"
rsiot_base = "http://127.0.0.1:21000"
simulator_base = "http://127.0.0.1:21030"

[host.mounts]
admin = "web/admin"
hmi = "web/hmi"
sim = "web/sim"
"#,
    )
    .unwrap();
    path
}

fn ensure(config: &Path, user_home: Option<&Path>) -> Result<FirstRunOutcome, String> {
    let cfg = load_config(config).unwrap();
    first_run::ensure_in(config, &cfg, user_home.map(Path::to_path_buf))
}

#[test]
fn generates_core_host_and_credentials_in_user_data_dir() {
    let dir = temp_dir("user");
    let guard = Guard(dir.clone());
    let config = console(&dir, false);
    let home = dir.join("xdg-data");
    fs::create_dir_all(&home).unwrap();

    let out = ensure(&config, Some(&home)).expect("first run must succeed");
    assert_eq!(
        out.data_dir,
        home.join("rsiot-desktop"),
        "D4：默认 per-user 数据目录"
    );
    assert!(out.created.rsiot_toml && out.created.host_toml && out.created.credentials);

    // --- rsiot.toml：逐项断言（端口/绑定/强密钥/mqtt 关闭/数据目录）---
    let text = fs::read_to_string(&out.rsiot_toml).unwrap();
    let v: toml::Value = text.parse().expect("generated rsiot.toml must parse");
    assert_eq!(v["api_port"].as_integer(), Some(21000));
    assert_eq!(v["api_bind_host"].as_str(), Some("127.0.0.1"));
    let secret = v["jwt_secret"].as_str().expect("jwt_secret");
    assert_eq!(secret.len(), 64, "32 字节 → 64 hex");
    assert!(secret
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_ne!(
        secret,
        first_run::CORE_DEFAULT_WEAK_JWT_SECRET,
        "绝不能把核心弱默认密钥写进生成配置"
    );
    assert_eq!(v["lux"]["port"].as_integer(), Some(21001));
    assert_eq!(v["lux"]["bind_host"].as_str(), Some("127.0.0.1"));
    assert_eq!(
        Path::new(v["lux"]["data_dir"].as_str().unwrap()),
        out.data_dir.join("lux"),
        "lux 数据必须落在数据目录"
    );
    assert_eq!(
        Path::new(v["log"]["dir"].as_str().unwrap()),
        out.data_dir.join("logs")
    );
    assert_eq!(v["mqtt"]["host"].as_str(), Some(""), "mqtt 默认不出网");

    // --- host.toml：[host] 原样 + 挂载点解析为绝对路径 ---
    let h: toml::Value = fs::read_to_string(&out.host_toml)
        .unwrap()
        .parse()
        .expect("generated host.toml must parse");
    assert_eq!(h["host"]["listen"].as_str(), Some("127.0.0.1:21010"));
    assert_eq!(
        h["host"]["rsiot_base"].as_str(),
        Some("http://127.0.0.1:21000")
    );
    assert_eq!(
        h["host"]["simulator_base"].as_str(),
        Some("http://127.0.0.1:21030")
    );
    for (key, rel) in [
        ("admin", "web/admin"),
        ("hmi", "web/hmi"),
        ("sim", "web/sim"),
    ] {
        let mount = PathBuf::from(h["host"]["mounts"][key].as_str().expect("mount"));
        assert!(
            mount.is_absolute(),
            "host.toml 挂载点须为绝对路径：{mount:?}"
        );
        assert_eq!(mount, dir.join(rel));
        assert!(mount.is_dir(), "挂载目录须存在：{mount:?}");
    }

    // --- credentials.json：admin + 20 位口令 + 0600 ---
    let creds: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&out.credentials).unwrap()).unwrap();
    assert_eq!(creds["username"], "admin");
    let password = creds["password"].as_str().unwrap();
    assert_eq!(password.chars().count(), 20);
    assert!(password.chars().all(|c| c.is_ascii_alphanumeric()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&out.credentials).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "credentials.json 必须 0600");
    }
    drop(guard);
}

#[test]
fn is_idempotent_and_never_overwrites_user_edits() {
    let dir = temp_dir("idem");
    let guard = Guard(dir.clone());
    let config = console(&dir, true);
    let first = ensure(&config, None).expect("portable: no user home needed");
    assert_eq!(first.data_dir, dir.join("data"), "portable.marker → ./data");
    assert!(first.created.rsiot_toml);

    // 用户手改核心配置（例如调端口），首启不得覆盖
    let mut text = fs::read_to_string(&first.rsiot_toml).unwrap();
    text.push_str("# user-edit\n");
    fs::write(&first.rsiot_toml, &text).unwrap();
    let host_before = fs::read(&first.host_toml).unwrap();
    let creds_before = fs::read(&first.credentials).unwrap();

    let second = ensure(&config, None).expect("second run must succeed");
    assert!(
        !second.created.any(),
        "二次运行不得报告任何新建：{:?}",
        second.created
    );
    assert_eq!(fs::read_to_string(&first.rsiot_toml).unwrap(), text);
    assert_eq!(fs::read(&second.host_toml).unwrap(), host_before);
    assert_eq!(fs::read(&second.credentials).unwrap(), creds_before);
    assert_eq!(second.rsiot_toml, first.rsiot_toml);
    assert_eq!(second.data_dir, first.data_dir);
    drop(guard);
}

#[test]
fn portable_marker_wins_over_user_data_dir() {
    let dir = temp_dir("portable");
    let guard = Guard(dir.clone());
    let config = console(&dir, true);
    let home = dir.join("xdg-data");
    fs::create_dir_all(&home).unwrap();
    let out = ensure(&config, Some(&home)).unwrap();
    assert_eq!(out.data_dir, dir.join("data"));
    assert!(out.rsiot_toml.starts_with(&dir));
    assert!(
        !home.join("rsiot-desktop").exists(),
        "便携模式不得碰用户目录"
    );
    drop(guard);
}

#[test]
fn without_marker_and_user_home_reports_how_to_fix() {
    let dir = temp_dir("nohome");
    let guard = Guard(dir.clone());
    let config = console(&dir, false);
    let error = ensure(&config, None).expect_err("no portable.marker and no user home must fail");
    assert!(
        error.contains("portable.marker"),
        "错误信息应提示便携模式：{error}"
    );
    drop(guard);
}

#[cfg(unix)]
#[test]
fn unwritable_data_dir_reports_the_path() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("readonly");
    let guard = Guard(dir.clone());
    let config = console(&dir, true);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let error = ensure(&config, None).expect_err("read-only package dir must fail");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        error.contains(&dir.display().to_string()),
        "错误信息须包含不可写路径：{error}"
    );
    drop(guard);
}

#[test]
fn placeholder_expansion_is_literal_and_only_for_data_dir() {
    let dir = temp_dir("placeholder");
    let guard = Guard(dir.clone());
    let expanded = first_run::expand_placeholders("{data_dir}/rs-iot.toml {data_dir}", &dir);
    assert_eq!(
        expanded,
        format!("{} {}", dir.join("rs-iot.toml").display(), dir.display())
    );
    assert_eq!(
        first_run::expand_placeholders("plain {other} arg", &dir),
        "plain {other} arg",
        "只替换 {{data_dir}}"
    );
    drop(guard);
}

#[cfg(unix)]
#[test]
fn start_substitutes_data_dir_placeholder_into_service_args() {
    let dir = temp_dir("args");
    let guard = Guard(dir.clone());
    let config = console(&dir, true);
    // 追加一个只有占位符替换正确才能存活的服务（文件不存在则立刻退出 → start 失败；
    // 不用 exec：内核按 exe 名校验进程身份，exec 成 sleep 会被判为已退出）
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str(
        r#"
[[services]]
id = "probe"
program = "sh"
args = ["-c", "test -f \"$0/rs-iot.toml\" && while :; do sleep 1; done", "{data_dir}"]
stop_timeout_ms = 2000
"#,
    );
    fs::write(&config, text).unwrap();

    // 只启动 probe（不碰 bin/rs-iot/webapp-host，它们在测试机不存在）
    let mut seen = Vec::new();
    start_services(&config, Some(&["probe".to_string()]), &mut |progress| {
        seen.push(progress.step.clone());
    })
    .expect("start must generate first-run config and expand {data_dir}");
    assert!(
        seen.iter().any(|step| step == "init"),
        "start 须报告首启步骤：{seen:?}"
    );
    let status: Arc<_> = Arc::new(system_status(&config).unwrap());
    let probe = status
        .iter()
        .find(|item| item.id == "probe")
        .expect("probe");
    assert!(probe.alive, "占位符替换正确时 probe 应存活");
    stop_services(&config, Some(&["probe".to_string()]), &mut |_| {}).unwrap();
    drop(guard);
}
