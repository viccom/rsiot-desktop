//! P3-T3.5 门控：`rsiot-init seed` 对真实 rs-iot 核心的九屏播种（7 模型 / 7 设备 / 3 实例 /
//! 9 画面）与幂等重跑。未设 `RSIOT_DESKTOP_STACK_RSIOT` 时跳过。
//!
//! 环境变量：
//! - `RSIOT_DESKTOP_STACK_RSIOT=<rs-iot 二进制>`
//! - `RSIOT_DESKTOP_STACK_INIT=<rsiot-init 二进制>`（缺省 `target/go/rsiot-init`）
//! - `RSIOT_DESKTOP_SEED_PORT_CORE=<端口>`（缺省 22200；lux = +1）

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rsiot_desktop_core::{start_services, stop_services, system_status};

struct Guard(PathBuf);
impl Drop for Guard {
    fn drop(&mut self) {
        if self.0.exists() {
            if let Err(error) = stop_services(&self.0, None, &mut |_| {}) {
                eprintln!("Guard stop_services 失败：{error}");
            }
            let _ = fs::remove_dir_all(self.0.parent().unwrap_or(Path::new(".")));
        }
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-seed-{}-{name}-{}",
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

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn request(addr: &str, method: &str, path: &str, body: &str, bearer: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(bearer) = bearer {
        head.push_str(&format!("Authorization: Bearer {bearer}\r\n"));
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

fn wait_until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < deadline, "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn port_free(port: u16) -> bool {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err()
}

fn toml_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "\\\\")
}

fn count_seeded(value: &serde_json::Value, id_key: &str) -> Vec<String> {
    let mut ids: Vec<String> = value
        .as_object()
        .map(|map| {
            map.values()
                .filter_map(|item| item.get(id_key).and_then(|id| id.as_str()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

#[test]
fn rsiot_init_seed_provisions_ninescreen_and_is_idempotent() {
    let Ok(rsiot_bin) = std::env::var("RSIOT_DESKTOP_STACK_RSIOT") else {
        eprintln!("skip: RSIOT_DESKTOP_STACK_RSIOT not set");
        return;
    };
    let init_bin = std::env::var("RSIOT_DESKTOP_STACK_INIT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root().join("target/go/rsiot-init"));
    assert!(Path::new(&rsiot_bin).is_file(), "rs-iot binary missing");
    assert!(init_bin.is_file(), "rsiot-init binary missing: {}", init_bin.display());

    let core_port = std::env::var("RSIOT_DESKTOP_SEED_PORT_CORE")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(22200);
    if !port_free(core_port) || !port_free(core_port + 1) {
        eprintln!("skip: 端口 {core_port}/{} 被占用", core_port + 1);
        return;
    }

    let dir = temp_dir("ninescreen");
    fs::write(dir.join("portable.marker"), b"").unwrap();
    copy_dir(&repo_root().join("seed/ninescreen"), &dir.join("seed/ninescreen"));

    let config = dir.join("console.toml");
    let _guard = Guard(config.clone());
    fs::write(
        &config,
        format!(
            r#"
[app]
auto_start = true

[[services]]
id = "core"
program = "{rsiot}"
args = ["run", "--config", "{{data_dir}}/rs-iot.toml"]
health = "tcp://127.0.0.1:{core_port}"
start_timeout_ms = 60_000
stop_timeout_ms = 10_000

[host.upstreams]
core = "http://127.0.0.1:{core_port}"

[[hooks]]
id = "init"
stage = "pre_start"
program = "{init}"
args = ["init"]

[[hooks]]
id = "secure-admin"
stage = "post_start"
program = "{init}"
args = ["secure-admin"]
required = false

[[hooks]]
id = "seed"
stage = "post_start"
program = "{init}"
args = ["seed"]
required = true

[vars.rsiot]
api_port = {core_port}
lux_port = {lux}
admin_password = "admin"
seed_dir = "seed"
"#,
            rsiot = toml_path(Path::new(&rsiot_bin)),
            init = toml_path(&init_bin),
            lux = core_port + 1,
        ),
    )
    .unwrap();

    start_services(&config, None, &mut |_| {}).expect("start + seed");
    let data = dir.join("data");
    assert!(data.join("rs-iot.toml").is_file());
    assert!(!data.join("credentials.json").exists(), "固定口令模式不写凭据");

    let addr = format!("127.0.0.1:{core_port}");
    let (status, login) = wait_until("login", || {
        let (status, body) = request(
            &addr,
            "POST",
            "/api/v1/user/login",
            r#"{"user_id":"admin","pass":"admin"}"#,
            None,
        );
        (status == 200 && body.contains("token")).then_some((status, body))
    });
    assert_eq!(status, 200, "{login}");
    let token = login
        .split("\"token\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("token")
        .to_string();

    let get = |path: &str| request(&addr, "GET", path, "", Some(&token));
    let (status, body) = get("/api/v1/devmodels");
    assert_eq!(status, 200);
    let models: serde_json::Value = serde_json::from_str(&body).unwrap();
    let model_ids = count_seeded(&models, "model_id");
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(repo_root().join("seed/ninescreen/manifest.json")).unwrap())
            .unwrap();
    let expected_models: Vec<String> = manifest["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["model_id"].as_str().unwrap().to_string())
        .collect();
    for id in &expected_models {
        assert!(model_ids.contains(id), "模型 {id} 未播种: {model_ids:?}");
    }
    assert_eq!(expected_models.len(), 7);

    let (_, body) = get("/api/v1/devreg");
    let devices: serde_json::Value = serde_json::from_str(&body).unwrap();
    let device_ids = count_seeded(&devices, "devid");
    for device in manifest["devices"].as_array().unwrap() {
        let id = device["devid"].as_str().unwrap();
        assert!(device_ids.iter().any(|actual| actual == id), "设备 {id} 未播种");
    }
    let (_, body) = get("/api/v1/insts");
    let insts: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(insts.as_object().map(|m| m.len()), Some(3), "应播种 3 个实例: {body}");
    let (_, body) = get("/api/v1/screens");
    let screens: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        screens["screens"].as_array().map(|s| s.len()),
        Some(9),
        "应播种 9 个画面: {body}"
    );

    // 手动重跑 seed：幂等（计数不变、退出 0）
    let context = dir.join(".desktop-console/hook-context.json");
    let output = Command::new(&init_bin)
        .arg("seed")
        .env("DESKTOP_CONTEXT_FILE", &context)
        .output()
        .expect("run rsiot-init seed");
    assert!(
        output.status.success(),
        "seed rerun failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (_, body) = get("/api/v1/screens");
    let screens: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        screens["screens"].as_array().map(|s| s.len()),
        Some(9),
        "重跑后画面数应不变: {body}"
    );

    stop_services(&config, None, &mut |_| {}).expect("stop");
    let status = system_status(&config).unwrap();
    assert!(status.iter().all(|item| !item.alive), "{status:?}");
}
