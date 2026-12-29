//! D-DEMO 端到端（门控）：真 `rs-iot` + 真 `simulator`（九屏 plant，与便携包同构布局）+ 包内
//! `seed/ninescreen/` → `start` 自动播种 → 核心 7 设备 / 9 画面 / 3 实例 running → 仿真器数据经
//! 三种协议落到核心 rtdata（九屏画面绑定的点有数）。再验证幂等（二次 start 零写入、画面版本不变）
//! 与手动 `rsiotctl demo`。
//!
//! 环境变量（缺任一则跳过）：
//! - `RSIOT_DESKTOP_STACK_RSIOT=<rs-iot Linux 二进制>`（须含 modbus/opcua/iec104 插件：default + proto-extra）
//! - `RSIOT_DESKTOP_STACK_SIM=<simulator Linux 二进制>`
//!
//! 端口：核心 `RSIOT_DESKTOP_STACK_PORT_CORE`（缺省 21000，lux = +1）；仿真器 REST 21030、
//! 从站 25020/24840/24104（plant 与 seed 固定，不可改）；任一被占则显式跳过（见 `ports_busy`）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rsiot_desktop_core::{run_cli, start_services, stop_services};
use serde_json::Value;

struct Guard(PathBuf);
impl Drop for Guard {
    fn drop(&mut self) {
        // 正常路径由测试显式 stop 后再删目录；这里只兜 panic。stop 的错误不能吞——
        // 否则孤儿进程占着 21xxx/从站端口，让后续运行静默 skip（2026-12-29 实测踩到）。
        if !self.0.exists() {
            return;
        }
        let mut lines = Vec::new();
        if let Err(error) = stop_services(&self.0, None, &mut |item| {
            lines.push(format!("{} {}", item.step, item.message))
        }) {
            panic!("Guard stop_services 失败：{error}；进度：{lines:?}");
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
        "rsiot-desktop-seede2e-{}-{name}-{}",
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

fn request(
    addr: &str,
    method: &str,
    path: &str,
    body: &str,
    bearer: Option<&str>,
) -> (u16, String) {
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
    let body = if headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        dechunk(body)
    } else {
        body.to_string()
    };
    (status, body)
}

fn dechunk(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some((size_line, tail)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("0"), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        if tail.len() < size {
            out.push_str(tail);
            break;
        }
        out.push_str(&tail[..size]);
        rest = tail[size..].strip_prefix("\r\n").unwrap_or(&tail[size..]);
    }
    out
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

fn wait_until<T>(what: &str, timeout: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < deadline, "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

const NINE_SCREENS: [&str; 9] = [
    "plant-demo",
    "solar-pv",
    "genset",
    "energy-meters",
    "pump-vsd",
    "packaging-line",
    "wtp-overview",
    "wtp-filtration",
    "wtp-highlift",
];
const DEVICES: [&str; 7] = [
    "plant_demo",
    "pv_model",
    "genset_model",
    "meters_model",
    "vsd_model",
    "packaging_model",
    "wtp",
];
const LUA: [&str; 7] = [
    "plant_demo",
    "pv_model",
    "genset_model",
    "meters_model",
    "vsd_model",
    "packaging_model",
    "wtp",
];

#[test]
fn start_seeds_nine_screen_project_and_data_flows_from_simulator() {
    let (Ok(rsiot_bin), Ok(sim_bin)) = (
        std::env::var("RSIOT_DESKTOP_STACK_RSIOT"),
        std::env::var("RSIOT_DESKTOP_STACK_SIM"),
    ) else {
        eprintln!("skip: RSIOT_DESKTOP_STACK_RSIOT / RSIOT_DESKTOP_STACK_SIM not set");
        return;
    };
    let workspace = repo_root().parent().unwrap().to_path_buf();
    let plant = workspace.join("simulator-v2/examples/plant-demo-ninescreen.yaml");
    let lua_dir = workspace.join("simulator-v2/examples/scripts");
    assert!(plant.is_file(), "缺少 {}（非工作区检出）", plant.display());
    assert!(Path::new(&rsiot_bin).is_file() && Path::new(&sim_bin).is_file());
    let core_port: u16 = std::env::var("RSIOT_DESKTOP_STACK_PORT_CORE")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(21000);
    let busy = ports_busy(&[core_port, core_port + 1, 21030, 25020, 24840, 24104]);
    if !busy.is_empty() {
        eprintln!("skip: 端口被占 {busy:?}（九屏 plant 从站端口固定）");
        return;
    }

    // 与便携包同构：console.toml + simulator/{plant.demo.yaml,scripts/*.lua} + seed/ninescreen/
    // 服务顺序同样必须与包一致（simulator → rsiot）：本测试是包配置的**唯一**真栈镜像，
    // 顺序写回旧的 rsiot→simulator 就会让「包已改、测试还测旧拓扑」的漂移重演。
    // 仿真器配置在 simulator/ 子目录、cwd 指向它（与包一致；scripts_root 相对 plant 解析）。
    let dir = temp_dir("pkg");
    fs::write(dir.join("portable.marker"), b"").unwrap();
    let sim_dir = dir.join("simulator");
    fs::create_dir_all(sim_dir.join("scripts")).unwrap();
    fs::copy(&plant, sim_dir.join("plant.demo.yaml")).unwrap();
    for lua in LUA {
        fs::copy(
            lua_dir.join(format!("{lua}.lua")),
            sim_dir.join("scripts").join(format!("{lua}.lua")),
        )
        .unwrap();
    }
    copy_dir(&repo_root().join("seed"), &dir.join("seed"));
    let config = dir.join("console.toml");
    let p = |path: &Path| path.display().to_string();
    fs::write(
        &config,
        format!(
            r#"
[app]
title = "rsiot-desktop 九屏演示 e2e"
first_run = true
auto_start = false
admin_password = "admin"
seed_required = true

[[services]]
id = "simulator"
name = "协议仿真器"
program = "{sim}"
args = ["run", "plant.demo.yaml"]
cwd = "simulator"
health = "http://127.0.0.1:21030/"
start_timeout_ms = 60_000
stop_timeout_ms = 8_000

[[services]]
id = "rsiot"
name = "rs-iot 核心"
program = "{rsiot}"
args = ["run", "--config", "{{data_dir}}/rs-iot.toml"]
health = "tcp://127.0.0.1:{core_port}"
start_timeout_ms = 60_000
stop_timeout_ms = 10_000

[host]
listen = "127.0.0.1:21010"
rsiot_base = "http://127.0.0.1:{core_port}"
"#,
            rsiot = p(Path::new(&rsiot_bin)),
            sim = p(Path::new(&sim_bin)),
            core_port = core_port,
        ),
    )
    .unwrap();
    let _guard = Guard(config.clone());

    // ---- 首启：自动播种 ----
    let mut progress = Vec::new();
    start_services(&config, None, &mut |item| progress.push(item)).expect("start");
    let demo_lines: Vec<String> = progress
        .iter()
        .filter(|item| item.step == "demo")
        .map(|item| item.message.clone())
        .collect();
    assert!(
        !demo_lines.is_empty(),
        "start 应有 demo 进度行：{progress:?}"
    );
    let summary = demo_lines.join("\n");
    assert!(summary.contains("模型 7 新建"), "{summary}");
    assert!(summary.contains("设备 7 新建"), "{summary}");
    assert!(summary.contains("实例 3 新建"), "{summary}");
    assert!(summary.contains("3 启动"), "{summary}");
    assert!(summary.contains("画面 9 落库"), "{summary}");
    assert!(
        !summary.contains("失败") && !summary.contains("未完成"),
        "{summary}"
    );

    // ---- 固定口令形态：无 credentials.json，admin/admin 直接可登录 ----
    assert!(
        !dir.join("data/credentials.json").exists(),
        "固定口令形态不得生成 credentials.json"
    );
    let core = format!("127.0.0.1:{core_port}");
    let core = core.as_str();
    let (status, body) = request(
        core,
        "POST",
        "/api/v1/user/login",
        r#"{"user_id":"admin","pass":"admin"}"#,
        None,
    );
    assert_eq!(status, 200, "admin/admin 应可登录（固定口令形态）：{body}");
    let token = serde_json::from_str::<Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let get = |path: &str| request(core, "GET", path, "", Some(&token));

    let (_, body) = get("/api/v1/devmodels");
    let models: BTreeSet<String> = serde_json::from_str::<Value>(&body)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let nine: BTreeSet<String> = models
        .iter()
        .filter(|m| m.starts_with("nine-"))
        .cloned()
        .collect();
    assert_eq!(nine.len(), 7, "{models:?}");
    for device in DEVICES {
        assert!(models.contains(&format!("nine-{device}")), "{device}");
    }
    let (_, body) = get("/api/v1/devreg");
    // 核心启动会幂等注册自监控设备 `rsiot`（_sys_rsiot 模型），不在种子内——只断言种子设备是子集
    let devices: BTreeSet<String> = serde_json::from_str::<Value>(&body)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    for device in DEVICES {
        assert!(devices.contains(device), "缺设备 {device}：{devices:?}");
    }
    assert!(devices.len() >= DEVICES.len(), "{devices:?}");
    let (_, body) = get("/api/v1/screens");
    let screens: BTreeSet<String> = serde_json::from_str::<Value>(&body).unwrap()["screens"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    assert_eq!(
        screens,
        NINE_SCREENS.iter().map(|s| s.to_string()).collect(),
        "{screens:?}"
    );
    let (_, body) = get("/api/v1/screens/solar-pv");
    let solar_version = serde_json::from_str::<Value>(&body).unwrap()["version"]
        .as_u64()
        .unwrap();
    assert_eq!(solar_version, 1);

    // ---- 数据链：仿真器 Lua → 三种协议从站 → rs-iot 采集 → rtdata ----
    let running = wait_until("3 个采集实例 running", Duration::from_secs(40), || {
        let (_, body) = get("/api/v1/inststatus");
        let status: BTreeMap<String, String> = serde_json::from_str(&body).ok()?;
        let demo: BTreeMap<String, String> = status
            .into_iter()
            .filter(|(id, _)| id.starts_with("demo-"))
            .collect();
        (demo.len() == 3 && demo.values().all(|state| state == "running")).then_some(demo)
    });
    assert!(
        running.contains_key("demo-modbus")
            && running.contains_key("demo-opcua")
            && running.contains_key("demo-iec104")
    );

    // 轮询三协议各一个模拟量；超时时带上最后一次 rtdatas 的设备集与三个点的有无，避免盲猜
    let deadline = Instant::now() + Duration::from_secs(60);
    let (pv, wtp, genset) = loop {
        let (status, body) = get("/api/v1/rtdatas");
        let parsed: Option<BTreeMap<String, BTreeMap<String, Value>>> =
            serde_json::from_str(&body).ok();
        // 契约：`/rtdatas` → `{devid: {"<devid>.<tag>": [ts, "时间", "值"]}}`，内层键是全名
        let number = |dev: &str, tag: &str| -> Option<f64> {
            parsed
                .as_ref()?
                .get(dev)?
                .get(&format!("{dev}.{tag}"))?
                .as_array()?
                .get(2)?
                .as_str()?
                .parse::<f64>()
                .ok()
        };
        // Modbus(pv_model) / OPC UA(wtp) / IEC104(genset_model) 各取一个因果模型的模拟量
        if let (Some(pv), Some(wtp), Some(genset)) = (
            number("pv_model", "station_kw"),
            number("wtp", "intake_flow"),
            number("genset_model", "bus_v"),
        ) {
            break (pv, wtp, genset);
        }
        let seen: Vec<&str> = parsed
            .as_ref()
            .map(|rt| rt.keys().map(String::as_str).collect())
            .unwrap_or_default();
        assert!(
            Instant::now() < deadline,
            "timeout waiting for 三协议各至少一个点有数；HTTP {status}；rtdatas 设备={seen:?}；有数 pv={} wtp={} genset={}",
            number("pv_model", "station_kw").is_some(),
            number("wtp", "intake_flow").is_some(),
            number("genset_model", "bus_v").is_some(),
        );
        std::thread::sleep(Duration::from_millis(250));
    };
    // pv_model 的辐照按**本机时钟**算（pv_model.lua：日出 06:00 / 日落 18:00），天黑后 station_kw
    // 合法地为 0；这里只锁「有数且在量程内」，不锁 >0（否则测试只在白天能过，2026-12-29 晚实测）。
    assert!((0.0..2000.0).contains(&pv), "pv_model.station_kw={pv}");
    assert!((0.0..5000.0).contains(&wtp), "wtp.intake_flow={wtp}");
    assert!(
        (300.0..450.0).contains(&genset),
        "genset_model.bus_v={genset}"
    );

    // ---- 幂等：第二次 start 零写入、画面版本不变 ----
    let mut progress2 = Vec::new();
    start_services(&config, None, &mut |item| progress2.push(item)).expect("second start");
    let summary2: String = progress2
        .iter()
        .filter(|i| i.step == "demo")
        .map(|i| i.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(summary2.contains("模型 0 新建/7 已有"), "{summary2}");
    assert!(summary2.contains("设备 0 新建/7 已有"), "{summary2}");
    assert!(summary2.contains("实例 0 新建/3 已有/0 启动"), "{summary2}");
    assert!(summary2.contains("画面 0 落库/9 已有"), "{summary2}");
    let (_, body) = get("/api/v1/screens/solar-pv");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["version"]
            .as_u64()
            .unwrap(),
        solar_version,
        "种子不得覆盖已有画面"
    );

    // ---- 手动 rsiotctl demo --json：退出码 0、全部「已有」 ----
    let code = run_cli(&[
        "--config".into(),
        config.display().to_string(),
        "demo".into(),
        "--json".into(),
    ])
    .expect("demo cli");
    assert_eq!(code, 0);

    // 先停再删：stop_services 要读 console.toml；顺序反了会留孤儿
    stop_services(&config, None, &mut |_| {}).expect("stop after test");
    let _ = fs::remove_dir_all(&dir);
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let target = dst.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
