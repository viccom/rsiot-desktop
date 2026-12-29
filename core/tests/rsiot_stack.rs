//! TCA-T8 真实栈联调（门控）：用真实 `rs-iot` + `webapp-host`（+ 可选 `simulator`）跑一遍
//! 首启生成 → 启动 → 三套前端/反代/口令轮换 → 停止无孤儿。
//!
//! 环境变量：
//! - `RSIOT_DESKTOP_STACK_RSIOT=<rs-iot 二进制>`（未设则跳过整个文件）
//! - `RSIOT_DESKTOP_STACK_HOST=<webapp-host 二进制>`（缺省 `target/debug/webapp-host`）
//! - `RSIOT_DESKTOP_STACK_SIM=<simulator 二进制>`（可选；设了才起仿真台并断言 `/sim/`）
//!
//! 端口缺省 21000/21001/21010/21030（D2，lux = 核心 + 1）；被别的进程占用时显式跳过
//! （预检见 `ports_busy`）。`RSIOT_DESKTOP_STACK_PORT_CORE/_HOST/_SIM` 可整体换一组端口。

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rsiot_desktop_core::{start_services, stop_services, switch_profile, system_status};

/// 测试失败（panic）时也停掉整条链，不留孤儿进程占着 21xxx 端口。
struct StackGuard {
    config: PathBuf,
}

impl Drop for StackGuard {
    fn drop(&mut self) {
        let _ = stop_services(&self.config, None, &mut |_| {});
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-stack-{}-{name}-{}",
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

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn request(
    addr: &str,
    method: &str,
    path: &str,
    body: &str,
    headers: &[(&str, &str)],
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (key, value) in headers {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).to_string();
    let (headers, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    (status, headers.to_string(), body.to_string())
}

fn port_from_env(key: &str, default: u16) -> u16 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(default)
}

fn get(addr: &str, path: &str) -> (u16, String, String) {
    request(addr, "GET", path, "", &[])
}

/// 生成的 host.toml 是否指向给定核心基址。
fn rsiot_ctl_host_config_base(data_dir: &Path, base: &str) -> bool {
    std::fs::read_to_string(data_dir.join("host.toml"))
        .map(|text| text.contains(&format!("rsiot_base = \"{base}\"")))
        .unwrap_or(false)
}

/// 21xxx 是本工具默认端口（D2）。被别的进程占用时，内核的 TCP 健康检查会被那个进程
/// 满足——我们的核心其实没起来，断言会以令人困惑的方式失败。故预检并显式跳过。
fn ports_busy(ports: &[u16]) -> Vec<u16> {
    ports
        .iter()
        .copied()
        .filter(|port| {
            let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
            TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
        })
        .collect()
}

/// 轮询直到谓词满足（核心 HTTP 就绪可能晚于 TCP 健康）。
fn wait_until<F: Fn() -> Option<T>, T>(what: &str, f: F) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < deadline, "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// 仿真器演示模型（`@SIM_PORT@` 由参数替换；YAML 里全是花括号，故不用 format!）。
fn plant_yaml(sim_port: u16) -> String {
    PLANT_TEMPLATE
        .replace("@SIM_PORT@", &sim_port.to_string())
        .to_string()
}

const PLANT_TEMPLATE: &str = r#"
version: 1
plant: { id: desktop-stack }
simulation: { tick_ms: 10, clock: virtual, epoch_ms: 0 }
rest: { enabled: true, bind: "127.0.0.1:@SIM_PORT@", enable_web: true }
log: { level: error }
device_types:
  bench:
    variables:
      - { id: value, type: u16, kind: measurement, access: R, owner: source, default: 1,
          source: { constant: { value: 1 } } }
devices:
  - { id: dev1, type: bench }
drivers: {}
"#;

#[test]
fn real_stack_first_run_serves_three_fronts_and_rotates_admin_password() {
    let Ok(rsiot_bin) = std::env::var("RSIOT_DESKTOP_STACK_RSIOT") else {
        eprintln!("skip: RSIOT_DESKTOP_STACK_RSIOT not set");
        return;
    };
    let host_bin = std::env::var("RSIOT_DESKTOP_STACK_HOST")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root().join("target/debug/webapp-host"));
    let sim_bin = std::env::var("RSIOT_DESKTOP_STACK_SIM")
        .ok()
        .map(PathBuf::from);
    assert!(
        Path::new(&rsiot_bin).is_file(),
        "rs-iot binary missing: {rsiot_bin}"
    );
    assert!(
        host_bin.is_file(),
        "webapp-host binary missing: {}",
        host_bin.display()
    );
    let core_port = port_from_env("RSIOT_DESKTOP_STACK_PORT_CORE", 21000);
    let host_port = port_from_env("RSIOT_DESKTOP_STACK_PORT_HOST", 21010);
    let sim_port = port_from_env("RSIOT_DESKTOP_STACK_PORT_SIM", 21030);
    let mut ports = vec![core_port, core_port + 1, host_port];
    if sim_bin.is_some() {
        ports.push(sim_port);
    }
    let busy = ports_busy(&ports);
    if !busy.is_empty() {
        eprintln!("skip: 默认端口被其它进程占用 {busy:?}（本工具用 21xxx，见 D2）");
        return;
    }

    let dir = temp_dir("stack");
    fs::write(dir.join("portable.marker"), b"").unwrap();
    fs::write(dir.join("plant.yaml"), plant_yaml(sim_port)).unwrap();
    let web = repo_root().join("web");
    let toml_str = |p: &Path| p.display().to_string().replace('\\', "\\\\");
    let simulator_service = match &sim_bin {
        Some(path) => format!(
            r#"
[[services]]
id = "simulator"
name = "协议仿真器"
program = "{}"
args = ["run", "plant.yaml"]
required = false
health = "http://127.0.0.1:{sim_port}/"
start_timeout_ms = 30_000
stop_timeout_ms = 8_000
"#,
            toml_str(path)
        ),
        None => String::new(),
    };
    let config = dir.join("console.toml");
    fs::write(
        &config,
        format!(
            r#"
[app]
title = "rsiot-desktop 栈联调"
first_run = true

[[services]]
id = "rsiot"
name = "rs-iot 核心"
program = "{rsiot}"
args = ["run", "--config", "{{data_dir}}/rs-iot.toml"]
health = "tcp://127.0.0.1:{core_port}"
start_timeout_ms = 60_000
stop_timeout_ms = 10_000

[[services]]
id = "host"
name = "Web 宿主"
program = "{host}"
args = ["--config", "{{data_dir}}/host.toml"]
depends_on = ["rsiot"]
health = "http://127.0.0.1:{host_port}/"
start_timeout_ms = 20_000
stop_timeout_ms = 5_000
{sim}
[host]
listen = "127.0.0.1:{host_port}"
rsiot_base = "http://127.0.0.1:{core_port}"
simulator_base = "http://127.0.0.1:{sim_port}"

[host.mounts]
admin = "{web_admin}"
hmi = "{web_hmi}"
sim = "{web_sim}"

[profile.local]
rsiot_base = "http://127.0.0.1:{core_port}"

[profile.remote]
rsiot_base = "http://10.0.0.1:20000"
skip = ["rsiot"]
"#,
            rsiot = toml_str(Path::new(&rsiot_bin)),
            host = toml_str(&host_bin),
            sim = simulator_service,
            web_admin = toml_str(&web.join("admin")),
            web_hmi = toml_str(&web.join("hmi")),
            web_sim = toml_str(&web.join("sim")),
        ),
    )
    .unwrap();

    let _guard = StackGuard {
        config: config.clone(),
    };

    // ---- 首启 + 启动核心链（不点名 → 不起可选的 simulator）----
    let mut steps = Vec::new();
    start_services(&config, None, &mut |progress| {
        eprintln!("[start] {} {}", progress.step, progress.message);
        steps.push(progress.step.clone());
    })
    .expect("start core chain");
    assert!(
        steps.iter().any(|step| step == "init"),
        "start 须包含首启步骤：{steps:?}"
    );
    let data_dir = dir.join("data");
    assert!(data_dir.join("rs-iot.toml").is_file());
    assert!(data_dir.join("host.toml").is_file());
    let creds_path = data_dir.join("credentials.json");
    let creds: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&creds_path).unwrap()).unwrap();
    let password = creds["password"].as_str().unwrap().to_string();
    assert_eq!(
        creds["applied"],
        serde_json::Value::Bool(true),
        "start 后随机口令必须已应用到核心：{creds}"
    );

    let status = system_status(&config).unwrap();
    for id in ["rsiot", "host"] {
        let item = status.iter().find(|item| item.id == id).expect(id);
        assert!(
            item.alive && item.healthy,
            "核心链 {id} 须存活且健康：{status:?}"
        );
    }
    if sim_bin.is_some() {
        assert!(
            !status.iter().find(|s| s.id == "simulator").unwrap().alive,
            "可选程序不得随 start 拉起"
        );
    }

    // ---- 核心 / 宿主 / 三套前端 / 反代 ----
    let core = format!("127.0.0.1:{core_port}");
    let host = format!("127.0.0.1:{host_port}");
    let core = core.as_str();
    let host = host.as_str();
    wait_until("core /metrics", || {
        let (status, _, _) = get(core, "/metrics");
        (status == 200).then_some(())
    });
    let (status, _, body) = wait_until("host /", || {
        let (status, _, body) = get(host, "/");
        (status == 200 && body.contains("rs-iot 管理台")).then_some((status, String::new(), body))
    });
    assert_eq!(status, 200);
    // 管理台 API 契约固化在入口 bundle 里（index.html 只引用 bundle）
    let needle = "src=\"";
    let rest = &body[body.find(needle).expect("index 引用入口 bundle") + needle.len()..];
    let entry_js = &rest[..rest.find('"').unwrap()];
    let (status, _, js) = get(host, entry_js);
    assert_eq!(status, 200, "admin entry bundle {entry_js}");
    assert!(js.contains("/api/rsiot/api/v1"), "管理台 API 基址契约");
    assert!(js.contains("/api/gw/login"), "管理台登录入口契约");

    let (status, _, body) = get(host, "/hmi/");
    assert_eq!(status, 200, "/hmi/: {body}");
    assert!(body.contains("hmi-studio-v2"));
    let (status, _, _) = get(host, "/hmi/models/cabinet.glb");
    assert_eq!(status, 200, "/hmi/models/cabinet.glb");

    // 反代路径语义：/api/rsiot/api/v1/* → 核心（未鉴权 401，而非双前缀 404）
    let (status, _, _) = get(host, "/api/rsiot/api/v1/rtdatas");
    assert_eq!(status, 401, "经宿主反代的核心端点应 401（未登录）");
    let (status, _, _) = get(host, "/api/v1/rtdatas");
    assert_eq!(status, 404, "未知 /api 前缀不得回落 SPA");

    // 默认口令必须已失效，随机口令可登录（经宿主 /api/gw/login），Bearer 可用
    let (status, _, _) = request(
        host,
        "POST",
        "/api/gw/login",
        r#"{"user_id":"admin","pass":"admin"}"#,
        &[],
    );
    assert_eq!(status, 401, "默认 admin/admin 必须已被轮换掉");
    let (status, headers, body) = request(
        host,
        "POST",
        "/api/gw/login",
        &format!(r#"{{"user_id":"admin","pass":"{password}"}}"#),
        &[],
    );
    assert_eq!(status, 200, "随机口令登录失败：{body}");
    assert!(
        headers.to_ascii_lowercase().contains("set-cookie"),
        "{headers}"
    );
    let token = serde_json::from_str::<serde_json::Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    // 中间件鉴权认 `Authorization: Bearer <jwt>`（checktoken 端点则直接拿头原值验签，口径不同）
    let (status, _, body) = request(
        host,
        "GET",
        "/api/rsiot/api/v1/users",
        "",
        &[("Authorization", &format!("Bearer {token}"))],
    );
    assert_eq!(status, 200, "users list with Bearer via host: {body}");
    let (status, _, body) = request(
        host,
        "GET",
        "/api/rsiot/api/v1/user/checktoken",
        "",
        &[("Authorization", token.as_str())],
    );
    assert_eq!(status, 200, "checktoken with raw token: {body}");
    let (status, _, _) = get(host, "/api/rsiot/api/v1/users");
    assert_eq!(status, 401, "无凭证访问受保护端点应 401");

    // ---- 可选程序：显式 start simulator → /sim/ 与 /api/sim 反代 ----
    if sim_bin.is_some() {
        start_services(&config, Some(&["simulator".to_string()]), &mut |_| {})
            .expect("start simulator");
        let (_, _, body) = wait_until("host /sim/", || {
            let (status, _, body) = get(host, "/sim/");
            (status == 200 && body.contains("simulator-v2")).then_some((
                status,
                String::new(),
                body,
            ))
        });
        assert!(body.contains("/sim/assets/app.js"), "{body}");
        let (status, _, js) = get(host, "/sim/assets/app.js");
        assert_eq!(status, 200);
        assert!(js.contains("/api/sim/"), "仿真台 API 前缀重定");
        let (status, _, features) = get(host, "/api/sim/features");
        assert_eq!(status, 200, "/api/sim/features: {features}");
        assert!(features.contains("features"), "{features}");
    }

    // ---- D6 profile 切换（真实核心）：remote 停本地核心、宿主重启指远端 → 502；切回恢复 ----
    let before = system_status(&config).unwrap();
    let host_pid_before = before.iter().find(|s| s.id == "host").unwrap().pid;
    let report = switch_profile(&config, "remote").expect("switch to remote");
    assert!(report.host_rewritten, "host.toml 须按 remote 重写");
    let after = system_status(&config).unwrap();
    let rsiot = after.iter().find(|s| s.id == "rsiot").unwrap();
    assert!(
        rsiot.skipped && !rsiot.alive,
        "remote 下本地核心须停止：{rsiot:?}"
    );
    let host_status = after.iter().find(|s| s.id == "host").unwrap();
    assert!(host_status.alive && !host_status.skipped);
    assert_ne!(
        host_status.pid, host_pid_before,
        "宿主须重启以加载远端 rsiot_base"
    );
    assert!(!rsiot_ctl_host_config_base(
        &data_dir,
        &format!("http://127.0.0.1:{core_port}")
    ));
    assert!(rsiot_ctl_host_config_base(
        &data_dir,
        "http://10.0.0.1:20000"
    ));
    // 远端 10.0.0.1:20000 不可达 → 经宿主反代 502（而不是 401/404）
    let (status, _, _) = get(host, "/api/rsiot/api/v1/users");
    assert_eq!(status, 502, "远端核心不可达时宿主应 502：{status}");
    // 核心进程已停：核心端口不再监听
    let core_addr: SocketAddr = format!("127.0.0.1:{core_port}").parse().unwrap();
    assert!(TcpStream::connect_timeout(&core_addr, Duration::from_millis(300)).is_err());

    let report = switch_profile(&config, "local").expect("switch back to local");
    assert!(report.host_rewritten);
    let back = system_status(&config).unwrap();
    assert!(
        back.iter().find(|s| s.id == "rsiot").unwrap().alive,
        "切回 local 核心须重新拉起"
    );
    let (status, _, _) = wait_until("host /api/rsiot 401 after switching back", || {
        let (status, _, _) = get(host, "/api/rsiot/api/v1/users");
        (status == 401).then_some((status, String::new(), String::new()))
    });
    assert_eq!(status, 401);

    // ---- 停止：全部退出、端口释放、无孤儿 ----
    stop_services(&config, None, &mut |_| {}).expect("stop all");
    let status = system_status(&config).unwrap();
    assert!(status.iter().all(|item| !item.alive), "{status:?}");
    for port in ports.clone() {
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        assert!(
            TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_err(),
            "端口 {port} 仍被占用（孤儿进程）"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}
