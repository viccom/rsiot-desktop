//! P3-T3.5 真实栈联调（门控）：真实 `rs-iot` + `webapp-host` + `rsiot-init`（Go）跑一遍
//! v2 配置：外部钩子（init / secure-admin / seed）→ 启动 → 三套前端/反代 → 停止无孤儿。
//!
//! 环境变量（未设 `RSIOT_DESKTOP_STACK_RSIOT` 则跳过整个测试）：
//! - `RSIOT_DESKTOP_STACK_RSIOT=<rs-iot 二进制>`
//! - `RSIOT_DESKTOP_STACK_HOST=<webapp-host 二进制>`（缺省 `target/debug/webapp-host`）
//! - `RSIOT_DESKTOP_STACK_INIT=<rsiot-init 二进制>`（缺省 `target/go/rsiot-init`）
//! - `RSIOT_DESKTOP_STACK_SIM=<simulator 二进制>`（可选；设了才起仿真台并断言 `/sim/`）
//!
//! 端口缺省 22100/22110/22130（避开本工作区常驻服务端口）；被占用则显式跳过。

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rsiot_desktop_core::{start_services, stop_services, system_status};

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

fn port_from_env(key: &str, default: u16) -> u16 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(default)
}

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

fn request(
    addr: &str,
    method: &str,
    path: &str,
    body: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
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
    (status, body.to_string())
}

fn get(addr: &str, path: &str) -> (u16, String) {
    request(addr, "GET", path, "", &[])
}

fn wait_until<F: Fn() -> Option<T>, T>(what: &str, f: F) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < deadline, "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn toml_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "\\\\")
}

/// 把仓库提交的九屏种子复制到临时配置目录（rsiot-init 以 config_dir/seed_dir 定位）。
fn copy_seed(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_seed(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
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
fn real_stack_v2_hooks_serve_fronts_and_seed() {
    let Ok(rsiot_bin) = std::env::var("RSIOT_DESKTOP_STACK_RSIOT") else {
        eprintln!("skip: RSIOT_DESKTOP_STACK_RSIOT not set");
        return;
    };
    let host_bin = std::env::var("RSIOT_DESKTOP_STACK_HOST")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root().join("target/debug/webapp-host"));
    let init_bin = std::env::var("RSIOT_DESKTOP_STACK_INIT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root().join("target/go/rsiot-init"));
    let sim_bin = std::env::var("RSIOT_DESKTOP_STACK_SIM")
        .ok()
        .map(PathBuf::from);
    for (what, path) in [
        ("rs-iot", PathBuf::from(&rsiot_bin)),
        ("webapp-host", host_bin.clone()),
        ("rsiot-init", init_bin.clone()),
    ] {
        assert!(path.is_file(), "{what} binary missing: {}", path.display());
    }

    let core_port = port_from_env("RSIOT_DESKTOP_STACK_PORT_CORE", 22100);
    let host_port = port_from_env("RSIOT_DESKTOP_STACK_PORT_HOST", 22110);
    let sim_port = port_from_env("RSIOT_DESKTOP_STACK_PORT_SIM", 22130);
    let mut ports = vec![core_port, core_port + 1, host_port];
    if sim_bin.is_some() {
        ports.push(sim_port);
    }
    let busy = ports_busy(&ports);
    if !busy.is_empty() {
        eprintln!("skip: 默认端口被其它进程占用 {busy:?}");
        return;
    }

    let dir = temp_dir("stack");
    fs::write(dir.join("portable.marker"), b"").unwrap();
    copy_seed(&repo_root().join("seed/ninescreen"), &dir.join("seed/ninescreen"));
    let web = repo_root().join("web");

    let sim_service = match &sim_bin {
        Some(path) => {
            fs::write(
                dir.join("plant.yaml"),
                PLANT_TEMPLATE.replace("@SIM_PORT@", &sim_port.to_string()),
            )
            .unwrap();
            format!(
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
                toml_path(path)
            )
        }
        None => String::new(),
    };
    let sim_upstream = match &sim_bin {
        Some(_) => format!(
            "sim = \"http://127.0.0.1:{sim_port}\"\n\n[[host.proxy]]\nmount = \"/api/sim\"\nupstream = \"sim\"\nstrip = \"/api/sim\"\nadd_prefix = \"/api/v1\"\n"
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
auto_start = true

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
args = ["--config", "{{config_path}}"]
depends_on = ["rsiot"]
health = "http://127.0.0.1:{host_port}/"
start_timeout_ms = 20_000
stop_timeout_ms = 5_000
resident = true
reload_on_profile = true
{sim_service}
[[hooks]]
id = "rsiot-init"
stage = "pre_start"
program = "{init}"
args = ["init"]

[[hooks]]
id = "rsiot-secure-admin"
stage = "post_start"
program = "{init}"
args = ["secure-admin"]
required = false

[[hooks]]
id = "rsiot-seed"
stage = "post_start"
program = "{init}"
args = ["seed"]
required = true

[host]
listen = "127.0.0.1:{host_port}"
api_prefixes = ["/api"]

[host.upstreams]
core = "http://127.0.0.1:{core_port}"
{sim_upstream}

[[host.static]]
mount = "/"
dir = "{web_admin}"
spa = true

[[host.static]]
mount = "/hmi"
dir = "{web_hmi}"
spa = true

[[host.static]]
mount = "/sim"
dir = "{web_sim}"
spa = true

[[host.proxy]]
mount = "/api/rsiot"
upstream = "core"
strip = "/api/rsiot"

[[host.proxy]]
match = "exact"
mount = "/api/gw/login"
upstream = "core"
target = "/api/v1/user/login"

[[web_entries]]
id = "admin"
title = "管理台"
url = "/"
service = "host"
default = true

[vars.rsiot]
api_port = {core_port}
lux_port = {lux_port}
admin_password = "admin"
seed_dir = "seed"
"#,
            rsiot = toml_path(Path::new(&rsiot_bin)),
            host = toml_path(&host_bin),
            init = toml_path(&init_bin),
            web_admin = toml_path(&web.join("admin")),
            web_hmi = toml_path(&web.join("hmi")),
            web_sim = toml_path(&web.join("sim")),
            lux_port = core_port + 1,
        ),
    )
    .unwrap();

    let _guard = StackGuard {
        config: config.clone(),
    };

    let mut steps = Vec::new();
    start_services(&config, None, &mut |progress| {
        eprintln!("[start] {} {}", progress.step, progress.message);
        steps.push(progress.step.clone());
    })
    .expect("start core chain with hooks");
    for hook_step in ["hook:rsiot-init", "hook:rsiot-secure-admin", "hook:rsiot-seed"] {
        assert!(
            steps.iter().any(|step| step == hook_step),
            "start 须执行钩子 {hook_step}: {steps:?}"
        );
    }
    let data_dir = dir.join("data");
    assert!(data_dir.join("rs-iot.toml").is_file(), "rsiot-init 应生成 rs-iot.toml");
    assert!(
        !data_dir.join("credentials.json").exists(),
        "固定口令模式不生成 credentials.json"
    );

    let status = system_status(&config).unwrap();
    for id in ["rsiot", "host"] {
        let item = status.iter().find(|item| item.id == id).expect(id);
        assert!(item.alive && item.healthy, "{id} 须存活且健康: {status:?}");
    }

    let core_addr = format!("127.0.0.1:{core_port}");
    let host_addr = format!("127.0.0.1:{host_port}");
    wait_until("core /metrics", || {
        let (status, _) = get(&core_addr, "/metrics");
        (status == 200).then_some(())
    });
    let (status, body) = wait_until("host /", || {
        let (status, body) = get(&host_addr, "/");
        (status == 200 && body.contains("rs-iot 管理台")).then_some((status, body))
    });
    assert_eq!(status, 200);
    let (status, _) = get(&host_addr, "/hmi/");
    assert_eq!(status, 200, "/hmi/");
    let (status, _) = get(&host_addr, "/sim/");
    assert_eq!(status, 200, "/sim/");
    let _ = body;

    // 反代 + 登录（固定 admin/admin）+ 播种结果（m1 模型、s1 画面）
    let (status, login_body) = request(
        &host_addr,
        "POST",
        "/api/gw/login",
        r#"{"user_id":"admin","pass":"admin"}"#,
        &[],
    );
    assert_eq!(status, 200, "login: {login_body}");
    let token = login_body
        .split("\"token\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("login 响应应含 token")
        .to_string();
    let auth = format!("Bearer {token}");
    let (status, models) = request(
        &host_addr,
        "GET",
        "/api/rsiot/api/v1/devmodels",
        "",
        &[("Authorization", &auth)],
    );
    assert_eq!(status, 200, "devmodels: {models}");
    let models: serde_json::Value = serde_json::from_str(&models).expect("devmodels JSON");
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(repo_root().join("seed/ninescreen/manifest.json")).unwrap())
            .expect("seed manifest JSON");
    let expected_models = manifest["models"].as_array().expect("models");
    assert_eq!(expected_models.len(), 7);
    for model in expected_models {
        let id = model["model_id"].as_str().expect("model_id");
        assert!(models.get(id).is_some(), "播种的模型 {id} 应在核心: {models}");
    }

    let (status, devices) = request(
        &host_addr,
        "GET",
        "/api/rsiot/api/v1/devreg",
        "",
        &[("Authorization", &auth)],
    );
    assert_eq!(status, 200, "devreg: {devices}");
    let devices: serde_json::Value = serde_json::from_str(&devices).expect("devreg JSON");
    let expected_devices = manifest["devices"].as_array().expect("devices");
    assert_eq!(expected_devices.len(), 7);
    for device in expected_devices {
        let id = device["devid"].as_str().expect("devid");
        assert!(devices.get(id).is_some(), "播种的设备 {id} 应在核心: {devices}");
    }

    let (status, insts) = request(
        &host_addr,
        "GET",
        "/api/rsiot/api/v1/insts",
        "",
        &[("Authorization", &auth)],
    );
    assert_eq!(status, 200, "insts: {insts}");
    let insts: serde_json::Value = serde_json::from_str(&insts).expect("insts JSON");
    assert_eq!(insts.as_object().map(|m| m.len()), Some(3), "九屏种子应播种 3 个实例: {insts}");

    let (status, screens) = request(
        &host_addr,
        "GET",
        "/api/rsiot/api/v1/screens",
        "",
        &[("Authorization", &auth)],
    );
    assert_eq!(status, 200, "screens: {screens}");
    let screens: serde_json::Value = serde_json::from_str(&screens).expect("screens JSON");
    assert_eq!(
        screens["screens"].as_array().map(|s| s.len()),
        Some(9),
        "九屏种子应播种 9 个画面: {screens}"
    );

    // 可选仿真器：显式点名启动（required=false 不随 start 拉起），/api/sim 反代通
    if sim_bin.is_some() {
        start_services(&config, Some(&["simulator".to_string()]), &mut |_| {})
            .expect("start simulator");
        wait_until("sim /api/sim/features", || {
            let (status, _) = get(&host_addr, "/api/sim/features");
            (status == 200).then_some(())
        });
    }

    stop_services(&config, None, &mut |_| {}).expect("stop stack");
    let status = system_status(&config).unwrap();
    assert!(
        status.iter().all(|item| !item.alive),
        "停止后不得有存活服务: {status:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}
