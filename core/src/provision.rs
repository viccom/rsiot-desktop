//! 演示工程播种（D-DEMO，2026-12-29）：把包内 `seed/<name>/manifest.json` 描述的
//! 模型 / 设备 / 实例 / 画面**幂等**灌进核心（REST），让便携包「解压即有九屏演示」。
//!
//! 执行时机：`start` 在核心 ready 且首启口令轮换之后（仅回环核心），或 `rsiotctl demo` 手动。
//! **非致命**：任何一步失败只进报告（`ProvisionReport::errors`），不影响核心链启动与退出码
//!（`rsiotctl demo` 手动跑时失败退出码 3）。
//!
//! 幂等语义——全部「只补缺、不覆盖」，用户改过的东西绝不被种子冲掉：
//! - 模型：`GET /devmodels` 已有 → 跳过；否则 `POST /devmodel/set`（200 新建 / 409 视为已有）。
//! - 设备：`GET /devreg` 已有 → 跳过（绑定/覆盖以库为准）。
//! - 实例：`GET /insts` 已有 → 跳过；未运行（`GET /inststatus`）→ `POST /startinst`。
//! - 画面：`GET /screens` 已有 → 跳过；否则 `PUT /screens/<slug>`。
//!
//! 画面文件在装载期就按 rs-iot `screens` 族单文档上限（`MAX_DOC_BYTES` = 128 KiB，
//! `rs-iot/src/api/routes_meta.rs`）校验：超限的种子 PUT 必 413，提前报错而不是灌一半。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::first_run::login;
use crate::loopback_http::request_json;

/// 包内种子目录（相对 console.toml 所在目录）：`seed/<name>/manifest.json`。
pub const SEED_DIR: &str = "seed";
/// rs-iot `screens` 族单文档上限（128 KiB 契约，`routes_meta.rs::MAX_DOC_BYTES`）。
pub const MAX_SCREEN_DOC_BYTES: usize = 131_072;

/// `seed/<name>/manifest.json`：一份演示工程的全部建库对象（生成物，见 packaging/gen-seed.sh）。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedManifest {
    pub name: String,
    #[serde(default)]
    pub title: String,
    /// `POST /api/v1/devmodel/set` 的 body（DeviceModel）。
    #[serde(default)]
    pub models: Vec<Value>,
    /// `POST /api/v1/devreg/set` 的 body（DeviceEntry）。
    #[serde(default)]
    pub devices: Vec<Value>,
    #[serde(default)]
    pub instances: Vec<SeedInstance>,
    #[serde(default)]
    pub screens: Vec<SeedScreen>,
}

/// `POST /api/v1/inst/set` 的 body：`{inst_id, object}`（object = InstConfig）。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedInstance {
    pub inst_id: String,
    pub object: Value,
}

/// 画面：slug + 相对 manifest 所在目录的文件路径。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedScreen {
    pub slug: String,
    pub file: String,
}

/// 装载完成的种子（manifest + 已读到内存并校验过的画面文档）。
#[derive(Debug, Clone)]
pub struct LoadedSeed {
    pub dir: PathBuf,
    pub manifest: SeedManifest,
    /// (slug, PUT body)——按 manifest 顺序。
    pub screens: Vec<(String, Value)>,
}

/// 一轮播种的结果（计数 + 失败明细）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ProvisionReport {
    pub name: String,
    pub models_created: usize,
    pub models_present: usize,
    pub devices_created: usize,
    pub devices_present: usize,
    pub instances_created: usize,
    pub instances_present: usize,
    pub instances_started: usize,
    pub screens_put: usize,
    pub screens_present: usize,
    pub errors: Vec<String>,
}

impl ProvisionReport {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// 一行人话摘要（start 进度行 / rsiotctl demo 输出 / doctor）。
    pub fn summary(&self) -> String {
        let tail = if self.errors.is_empty() {
            String::new()
        } else {
            format!("；{} 项失败", self.errors.len())
        };
        format!(
            "模型 {} 新建/{} 已有，设备 {} 新建/{} 已有，实例 {} 新建/{} 已有/{} 启动，画面 {} 落库/{} 已有{tail}",
            self.models_created,
            self.models_present,
            self.devices_created,
            self.devices_present,
            self.instances_created,
            self.instances_present,
            self.instances_started,
            self.screens_put,
            self.screens_present,
        )
    }
}

/// console.toml 同级的全部种子目录（`seed/*/manifest.json`，按名排序；无 seed/ → 空）。
pub fn seed_dirs(config_path: &Path) -> Vec<PathBuf> {
    let root = config_path
        .parent()
        .map(|base| base.join(SEED_DIR))
        .unwrap_or_else(|| PathBuf::from(SEED_DIR));
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && path.join("manifest.json").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// rs-iot 画面 id 词法（`routes_meta.rs`：`^[a-z0-9][a-z0-9-]{0,63}$`）。
fn screen_slug_valid(slug: &str) -> bool {
    let mut chars = slug.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && slug.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// 装载并校验种子：manifest 可解析、画面文件在种子目录内（拒绝 `..` 逃逸）、是合法 JSON、
/// 不超 screens 族上限、slug 合法。任何一项不满足整份拒绝（不灌半份）。
pub fn load_seed(dir: &Path) -> Result<LoadedSeed, String> {
    let manifest_path = dir.join("manifest.json");
    let text = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("读取 {} 失败：{error}", manifest_path.display()))?;
    let manifest: SeedManifest = serde_json::from_str(&text)
        .map_err(|error| format!("解析 {} 失败：{error}", manifest_path.display()))?;
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut screens = Vec::with_capacity(manifest.screens.len());
    let mut seen = BTreeSet::new();
    for screen in &manifest.screens {
        if !screen_slug_valid(&screen.slug) {
            return Err(format!(
                "画面 slug 不符合 rs-iot 词法（小写字母/数字开头，小写字母/数字/-，≤64）：{:?}",
                screen.slug
            ));
        }
        if !seen.insert(&screen.slug) {
            return Err(format!("画面 slug 重复：{:?}", screen.slug));
        }
        // `Path::starts_with` 按分量比较但不折叠 `..`：`dir/../../x` 仍「以 dir 开头」。
        // 直接拒绝任何非 Normal 分量（..、绝对路径、Windows 盘符前缀），join 结果必在 dir 内。
        if !Path::new(&screen.file)
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        {
            return Err(format!(
                "画面文件越出种子目录：{:?}（seed dir {:?}）",
                screen.file, dir
            ));
        }
        let path = dir.join(&screen.file);
        let bytes = fs::read(&path)
            .map_err(|error| format!("读取画面 {} 失败：{error}", path.display()))?;
        if bytes.len() > MAX_SCREEN_DOC_BYTES {
            return Err(format!(
                "画面 {} {} 字节超过 screens 族上限 {MAX_SCREEN_DOC_BYTES}（PUT 必 413）",
                screen.slug,
                bytes.len()
            ));
        }
        let doc: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("画面 {} 不是合法 JSON：{error}", screen.slug))?;
        screens.push((screen.slug.clone(), doc));
    }
    Ok(LoadedSeed {
        dir,
        manifest,
        screens,
    })
}

/// rs-iot 列表端点的 body 都是 `{id: object}`——取键集。
fn object_keys(body: &str, what: &str) -> Result<BTreeSet<String>, String> {
    let value: Value =
        serde_json::from_str(body).map_err(|error| format!("{what} 响应非 JSON：{error}"))?;
    Ok(value
        .as_object()
        .ok_or_else(|| format!("{what} 响应不是对象：{}", body.trim()))?
        .keys()
        .cloned()
        .collect())
}

fn http_error(what: &str, status: u16, body: &str, id: &str) -> String {
    let hint = if status == 413 {
        "（超 screens 族 128 KiB 上限）"
    } else {
        ""
    };
    format!("{what} {id}：HTTP {status}{hint} {}", body.trim())
}

fn id_of(value: &Value, key: &str, what: &str) -> Result<String, String> {
    value[key]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("{what} 缺少 {key} 字段"))
}

/// 对一个核心执行播种（幂等）。登录失败（401）→ `Err`（凭据问题，调用方决定告警/提示）；
/// 其余每一步失败只记入 `errors` 并继续。
pub fn provision(
    base_url: &str,
    username: &str,
    password: &str,
    seed: &LoadedSeed,
    progress: &mut dyn FnMut(String),
) -> Result<ProvisionReport, String> {
    let Some(token) = login(base_url, username, password)? else {
        return Err(format!(
            "登录核心 {base_url} 失败（401）：用户 {username} 口令无效"
        ));
    };
    let bearer = format!("Bearer {token}");
    let mut report = ProvisionReport {
        name: seed.manifest.name.clone(),
        ..Default::default()
    };
    let m = &seed.manifest;

    // 1. 模型
    let existing = match request_json(base_url, "GET", "/api/v1/devmodels", None, Some(&bearer)) {
        Ok((200, body)) => object_keys(&body, "devmodels")?,
        Ok((status, body)) => return Err(http_error("读取模型列表", status, &body, "-")),
        Err(error) => return Err(error),
    };
    for model in &m.models {
        let id = match id_of(model, "model_id", "模型") {
            Ok(id) => id,
            Err(error) => {
                report.errors.push(error);
                continue;
            }
        };
        if existing.contains(&id) {
            report.models_present += 1;
            continue;
        }
        match request_json(
            base_url,
            "POST",
            "/api/v1/devmodel/set",
            Some(model),
            Some(&bearer),
        ) {
            Ok((200, _)) => report.models_created += 1,
            Ok((409, _)) => report.models_present += 1,
            Ok((status, body)) => report.errors.push(http_error("模型", status, &body, &id)),
            Err(error) => report.errors.push(format!("模型 {id}：{error}")),
        }
    }
    progress(format!(
        "模型 {} 新建 / {} 已有",
        report.models_created, report.models_present
    ));

    // 2. 设备
    let existing = match request_json(base_url, "GET", "/api/v1/devreg", None, Some(&bearer)) {
        Ok((200, body)) => object_keys(&body, "devreg")?,
        Ok((status, body)) => return Err(http_error("读取设备列表", status, &body, "-")),
        Err(error) => return Err(error),
    };
    for device in &m.devices {
        let id = match id_of(device, "devid", "设备") {
            Ok(id) => id,
            Err(error) => {
                report.errors.push(error);
                continue;
            }
        };
        if existing.contains(&id) {
            report.devices_present += 1;
            continue;
        }
        match request_json(
            base_url,
            "POST",
            "/api/v1/devreg/set",
            Some(device),
            Some(&bearer),
        ) {
            Ok((200, _)) => report.devices_created += 1,
            Ok((status, body)) => report.errors.push(http_error("设备", status, &body, &id)),
            Err(error) => report.errors.push(format!("设备 {id}：{error}")),
        }
    }
    progress(format!(
        "设备 {} 新建 / {} 已有",
        report.devices_created, report.devices_present
    ));

    // 3. 实例（配置只补缺；运行态只对未运行的 startinst）
    let existing = match request_json(base_url, "GET", "/api/v1/insts", None, Some(&bearer)) {
        Ok((200, body)) => object_keys(&body, "insts")?,
        Ok((status, body)) => return Err(http_error("读取实例列表", status, &body, "-")),
        Err(error) => return Err(error),
    };
    for instance in &m.instances {
        let id = &instance.inst_id;
        if existing.contains(id) {
            report.instances_present += 1;
            continue;
        }
        let body = serde_json::json!({"inst_id": id, "object": instance.object});
        match request_json(
            base_url,
            "POST",
            "/api/v1/inst/set",
            Some(&body),
            Some(&bearer),
        ) {
            Ok((200, _)) => report.instances_created += 1,
            Ok((status, body)) => report.errors.push(http_error("实例", status, &body, id)),
            Err(error) => report.errors.push(format!("实例 {id}：{error}")),
        }
    }
    let running = match request_json(base_url, "GET", "/api/v1/inststatus", None, Some(&bearer)) {
        Ok((200, body)) => serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default(),
        Ok((status, body)) => {
            report
                .errors
                .push(http_error("读取实例状态", status, &body, "-"));
            Default::default()
        }
        Err(error) => {
            report.errors.push(format!("读取实例状态：{error}"));
            Default::default()
        }
    };
    for instance in &m.instances {
        let id = &instance.inst_id;
        if running.get(id).and_then(Value::as_str) == Some("running") {
            continue;
        }
        let body = serde_json::json!({"inst_id": id});
        match request_json(
            base_url,
            "POST",
            "/api/v1/startinst",
            Some(&body),
            Some(&bearer),
        ) {
            Ok((200, _)) => report.instances_started += 1,
            Ok((status, body)) => report
                .errors
                .push(http_error("启动实例", status, &body, id)),
            Err(error) => report.errors.push(format!("启动实例 {id}：{error}")),
        }
    }
    progress(format!(
        "实例 {} 新建 / {} 已有 / {} 启动",
        report.instances_created, report.instances_present, report.instances_started
    ));

    // 4. 画面（只补缺：用户编辑过的画面绝不被种子覆盖）
    let existing: BTreeSet<String> =
        match request_json(base_url, "GET", "/api/v1/screens", None, Some(&bearer)) {
            Ok((200, body)) => serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|value| {
                    value["screens"].as_array().map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                })
                .unwrap_or_default(),
            Ok((status, body)) => {
                report
                    .errors
                    .push(http_error("读取画面列表", status, &body, "-"));
                Default::default()
            }
            Err(error) => {
                report.errors.push(format!("读取画面列表：{error}"));
                Default::default()
            }
        };
    for (slug, doc) in &seed.screens {
        if existing.contains(slug) {
            report.screens_present += 1;
            continue;
        }
        let path = format!("/api/v1/screens/{slug}");
        match request_json(base_url, "PUT", &path, Some(doc), Some(&bearer)) {
            Ok((200, _)) => report.screens_put += 1,
            Ok((status, body)) => report.errors.push(http_error("画面", status, &body, slug)),
            Err(error) => report.errors.push(format!("画面 {slug}：{error}")),
        }
    }
    progress(format!(
        "画面 {} 落库 / {} 已有",
        report.screens_put, report.screens_present
    ));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// 进程内假核心：按 (method, path) 维护最小状态，记录请求日志。
    #[derive(Default)]
    struct FakeCore {
        password: String,
        models: BTreeSet<String>,
        devices: BTreeSet<String>,
        instances: BTreeSet<String>,
        running: BTreeSet<String>,
        screens: BTreeSet<String>,
        /// 画面 PUT 的 body（断言「不覆盖」时比对）
        screen_docs: BTreeMap<String, String>,
        log: Vec<String>,
        /// 对这些 path 前缀返回 500（注入失败）
        fail_path: Option<&'static str>,
    }

    fn serve(state: Arc<Mutex<FakeCore>>) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            listener.set_nonblocking(false).unwrap();
            loop {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).unwrap() == 0 {
                    return;
                }
                let mut content_length = 0usize;
                let mut auth = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    // 头字段名大小写不敏感（RFC 9110 §5.1）：漏读 Content-Length 会让请求体
                    // 留在内核缓冲，关 socket 时变成 RST，客户端读到「Connection reset」。
                    let lower = line.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        content_length = value.trim().parse().unwrap();
                    }
                    if lower.starts_with("authorization:") {
                        // 值取原行（大小写不敏感的只是字段名，Bearer 方案名与 token 本身区分大小写）
                        auth = line["authorization:".len()..].trim().to_string();
                    }
                }
                let mut body = vec![0u8; content_length];
                reader.read_exact(&mut body).unwrap();
                let body = String::from_utf8_lossy(&body).to_string();
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let path = parts.next().unwrap_or("").to_string();
                let (status, payload) = {
                    let mut state = state.lock().unwrap();
                    state.log.push(format!("{method} {path}"));
                    if state
                        .fail_path
                        .is_some_and(|prefix| path.starts_with(prefix))
                    {
                        (500, "{\"error\":\"boom\"}".to_string())
                    } else {
                        respond(&mut state, &method, &path, &body, &auth)
                    }
                };
                let head = if status == 200 {
                    "HTTP/1.1 200 OK"
                } else {
                    match status {
                        401 => "HTTP/1.1 401 Unauthorized",
                        409 => "HTTP/1.1 409 Conflict",
                        _ => "HTTP/1.1 500 Internal Server Error",
                    }
                };
                let response = format!(
                    "{head}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        (base, handle)
    }

    fn respond(
        state: &mut FakeCore,
        method: &str,
        path: &str,
        body: &str,
        auth: &str,
    ) -> (u16, String) {
        match (method, path) {
            ("POST", "/api/v1/user/login") => {
                let value: Value = serde_json::from_str(body).unwrap();
                if value["pass"] == Value::String(state.password.clone()) {
                    (200, "{\"status\":\"ok\",\"token\":\"t-ok\"}".into())
                } else {
                    (401, "invalid user or password".into())
                }
            }
            _ if auth != "Bearer t-ok" => (401, "missing token".into()),
            ("GET", "/api/v1/devmodels") => (
                200,
                serde_json::to_string(&keys_obj(&state.models)).unwrap(),
            ),
            ("POST", "/api/v1/devmodel/set") => {
                let value: Value = serde_json::from_str(body).unwrap();
                let id = value["model_id"].as_str().unwrap().to_string();
                if state.models.insert(id.clone()) {
                    (200, format!("{{\"status\":\"ok\",\"model_id\":\"{id}\"}}"))
                } else {
                    (409, "already exists".into())
                }
            }
            ("GET", "/api/v1/devreg") => (
                200,
                serde_json::to_string(&keys_obj(&state.devices)).unwrap(),
            ),
            ("POST", "/api/v1/devreg/set") => {
                let value: Value = serde_json::from_str(body).unwrap();
                let id = value["devid"].as_str().unwrap().to_string();
                if state.models.contains(value["model"].as_str().unwrap()) {
                    state.devices.insert(id.clone());
                    (200, "{\"status\":\"ok\"}".into())
                } else {
                    (500, "model not found".into())
                }
            }
            ("GET", "/api/v1/insts") => (
                200,
                serde_json::to_string(&keys_obj(&state.instances)).unwrap(),
            ),
            ("POST", "/api/v1/inst/set") => {
                let value: Value = serde_json::from_str(body).unwrap();
                state
                    .instances
                    .insert(value["inst_id"].as_str().unwrap().to_string());
                (200, "{\"status\":\"ok\"}".into())
            }
            ("GET", "/api/v1/inststatus") => {
                let map: BTreeMap<String, String> = state
                    .running
                    .iter()
                    .map(|id| (id.clone(), "running".into()))
                    .collect();
                (200, serde_json::to_string(&map).unwrap())
            }
            ("POST", "/api/v1/startinst") => {
                let value: Value = serde_json::from_str(body).unwrap();
                let id = value["inst_id"].as_str().unwrap().to_string();
                state.running.insert(id);
                (200, "{\"status\":\"ok\"}".into())
            }
            ("GET", "/api/v1/screens") => (
                200,
                format!(
                    "{{\"screens\":{}}}",
                    serde_json::to_string(&state.screens.iter().cloned().collect::<Vec<_>>())
                        .unwrap()
                ),
            ),
            ("PUT", p) if p.starts_with("/api/v1/screens/") => {
                let slug = p.trim_start_matches("/api/v1/screens/").to_string();
                state.screens.insert(slug.clone());
                state.screen_docs.insert(slug, body.to_string());
                (200, "{\"status\":\"ok\",\"version\":1}".into())
            }
            _ => (500, format!("unexpected {method} {path}")),
        }
    }

    fn keys_obj(set: &BTreeSet<String>) -> Value {
        Value::Object(
            set.iter()
                .map(|key| (key.clone(), Value::Object(Default::default())))
                .collect(),
        )
    }

    fn model(id: &str) -> Value {
        serde_json::json!({"model_id": id, "tags": [{"name": "v", "data_type": "float", "addr": "holding:0:f32"}]})
    }
    fn device(id: &str, model_id: &str) -> Value {
        serde_json::json!({"devid": id, "model": model_id, "params": {}, "overrides": {}})
    }
    fn instance(id: &str, devid: &str) -> SeedInstance {
        SeedInstance {
            inst_id: id.into(),
            object: serde_json::json!({
                "inst_name": id, "app_code": "modbusClient", "app_type": "south",
                "auto_start": true, "host_kind": "builtin",
                "app_config": {"kind": "tcp", "endpoint": "127.0.0.1:1", "period": 2},
                "devices": [{"devid": devid, "bind": {}}]
            }),
        }
    }

    fn seed(name: &str) -> LoadedSeed {
        LoadedSeed {
            dir: PathBuf::from("/nonexistent"),
            manifest: SeedManifest {
                name: name.into(),
                title: String::new(),
                models: vec![model("m-a"), model("m-b")],
                devices: vec![device("d-a", "m-a"), device("d-b", "m-b")],
                instances: vec![instance("i-a", "d-a"), instance("i-b", "d-b")],
                screens: vec![
                    SeedScreen {
                        slug: "s-a".into(),
                        file: "screens/s-a.json".into(),
                    },
                    SeedScreen {
                        slug: "s-b".into(),
                        file: "screens/s-b.json".into(),
                    },
                ],
            },
            screens: vec![
                ("s-a".into(), serde_json::json!({"name": "A"})),
                ("s-b".into(), serde_json::json!({"name": "B"})),
            ],
        }
    }

    fn fresh_core() -> (Arc<Mutex<FakeCore>>, String, std::thread::JoinHandle<()>) {
        let state = Arc::new(Mutex::new(FakeCore {
            password: "pw".into(),
            ..Default::default()
        }));
        let (base, handle) = serve(state.clone());
        (state, base, handle)
    }

    /// 整链顺序：登录 → 模型 → 设备 → 实例配置 → 状态 → 启动 → 画面列表 → 画面。
    #[test]
    fn first_run_creates_everything_in_dependency_order() {
        let (state, base, _server) = fresh_core();
        let report = provision(&base, "admin", "pw", &seed("demo"), &mut |_| {}).unwrap();
        assert!(report.ok(), "{report:?}");
        assert_eq!(
            (
                report.models_created,
                report.devices_created,
                report.instances_created,
                report.instances_started,
                report.screens_put
            ),
            (2, 2, 2, 2, 2)
        );
        let state = state.lock().unwrap();
        let log = state.log.clone();
        let position = |needle: &str| {
            log.iter()
                .position(|line| line == needle)
                .unwrap_or_else(|| panic!("{needle} not in {log:?}"))
        };
        assert!(position("POST /api/v1/user/login") < position("GET /api/v1/devmodels"));
        assert!(
            position("POST /api/v1/devmodel/set") < position("GET /api/v1/devreg"),
            "设备依赖模型：{log:?}"
        );
        assert!(
            position("POST /api/v1/devreg/set") < position("POST /api/v1/inst/set"),
            "实例依赖设备：{log:?}"
        );
        assert!(position("GET /api/v1/inststatus") < position("POST /api/v1/startinst"));
        assert!(position("GET /api/v1/screens") < position("PUT /api/v1/screens/s-a"));
        assert_eq!(state.screens.iter().collect::<Vec<_>>(), vec!["s-a", "s-b"]);
        assert_eq!(state.screen_docs["s-a"], "{\"name\":\"A\"}");
        drop(state);
    }

    /// 幂等：第二次全「已有」，零写入、零启动。
    #[test]
    fn second_run_touches_nothing() {
        let (state, base, _server) = fresh_core();
        provision(&base, "admin", "pw", &seed("demo"), &mut |_| {}).unwrap();
        state.lock().unwrap().log.clear();
        let report = provision(&base, "admin", "pw", &seed("demo"), &mut |_| {}).unwrap();
        assert!(report.ok(), "{report:?}");
        assert_eq!(
            (
                report.models_created,
                report.devices_created,
                report.instances_created,
                report.instances_started,
                report.screens_put
            ),
            (0, 0, 0, 0, 0)
        );
        assert_eq!(
            (
                report.models_present,
                report.devices_present,
                report.instances_present,
                report.screens_present
            ),
            (2, 2, 2, 2)
        );
        let writes: Vec<_> = state
            .lock()
            .unwrap()
            .log
            .iter()
            .filter(|line| {
                line.starts_with("POST /api/v1/devmodel")
                    || line.starts_with("POST /api/v1/devreg")
                    || line.starts_with("POST /api/v1/inst/")
                    || line.starts_with("POST /api/v1/startinst")
                    || line.starts_with("PUT ")
            })
            .cloned()
            .collect();
        assert!(writes.is_empty(), "第二次不得有任何写入：{writes:?}");
    }

    /// 已有画面/设备/实例（用户改过）不被覆盖；实例已在运行不重复 start。
    #[test]
    fn existing_objects_are_never_overwritten() {
        let (state, base, _server) = fresh_core();
        {
            let mut state = state.lock().unwrap();
            state.screens.insert("s-a".into());
            state
                .screen_docs
                .insert("s-a".into(), "{\"name\":\"user-edited\"}".into());
            state.devices.insert("d-a".into());
            state.instances.insert("i-a".into());
            state.running.insert("i-a".into());
            state.models.extend(["m-a".to_string(), "m-b".to_string()]);
        }
        let report = provision(&base, "admin", "pw", &seed("demo"), &mut |_| {}).unwrap();
        assert!(report.ok(), "{report:?}");
        assert_eq!(report.screens_put, 1, "只补缺的 s-b");
        assert_eq!(report.screens_present, 1);
        assert_eq!(report.devices_created, 1, "d-a 已有不碰");
        assert_eq!(report.instances_created, 1, "i-a 已有不碰");
        assert_eq!(report.instances_started, 1, "i-a 已运行不重复 start");
        let state = state.lock().unwrap();
        assert_eq!(
            state.screen_docs["s-a"], "{\"name\":\"user-edited\"}",
            "用户画面必须原样"
        );
        let starts: Vec<_> = state
            .log
            .iter()
            .filter(|line| line.starts_with("POST /api/v1/startinst"))
            .cloned()
            .collect();
        assert_eq!(starts, vec!["POST /api/v1/startinst"]);
    }

    /// 口令错 → Err（不是空报告）：调用方据此给出「凭据无效」提示而不是误报成功。
    #[test]
    fn bad_credentials_are_an_error() {
        let (_state, base, _server) = fresh_core();
        let error = provision(&base, "admin", "wrong", &seed("demo"), &mut |_| {}).unwrap_err();
        assert!(error.contains("401"), "{error}");
    }

    /// 单步失败只进报告、不中断：模型 m-a 500 → 设备 d-a 随之失败，但 m-b/d-b/实例/画面照常。
    #[test]
    fn step_failures_are_collected_not_fatal() {
        let (state, base, _server) = fresh_core();
        state.lock().unwrap().fail_path = Some("/api/v1/devmodel/set");
        let report = provision(&base, "admin", "pw", &seed("demo"), &mut |_| {}).unwrap();
        assert!(!report.ok());
        assert_eq!(report.models_created, 0);
        assert_eq!(
            report.errors.len(),
            4,
            "两模型 + 两设备各报一次：{:?}",
            report.errors
        );
        assert!(report.errors[0].contains("HTTP 500"), "{:?}", report.errors);
        assert!(
            report.errors[2].contains("model not found"),
            "设备失败原因可见：{:?}",
            report.errors
        );
        // 模型全失败 → 设备全失败（model not found），但实例与画面步骤仍执行
        assert!(
            report.screens_put == 2,
            "画面不依赖模型，应照常落库：{report:?}"
        );
        assert_eq!(report.instances_created, 2);
        assert_eq!(report.instances_started, 2);
    }

    /// progress 收到四步行级摘要。
    #[test]
    fn progress_reports_one_line_per_step() {
        let (_state, base, _server) = fresh_core();
        let mut lines = Vec::new();
        provision(&base, "admin", "pw", &seed("demo"), &mut |line| {
            lines.push(line)
        })
        .unwrap();
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[0].starts_with("模型 2 新建"), "{lines:?}");
        assert!(lines[3].starts_with("画面 2 落库"), "{lines:?}");
    }

    // ---- load_seed：装载期校验（不碰网络）----

    fn write_seed_dir(name: &str, manifest: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rsiot-desktop-seed-{}-{name}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("screens")).unwrap();
        fs::write(dir.join("manifest.json"), manifest).unwrap();
        for (file, content) in files {
            fs::write(dir.join(file), content).unwrap();
        }
        dir
    }

    const MANIFEST: &str = r#"{"name":"t","title":"T","models":[{"model_id":"m"}],"devices":[],"instances":[],"screens":[{"slug":"a-screen","file":"screens/a.json"}]}"#;

    #[test]
    fn load_seed_reads_manifest_and_screen_docs() {
        let dir = write_seed_dir(
            "ok",
            MANIFEST,
            &[("screens/a.json", r#"{"name":"A","json":[]}"#)],
        );
        let seed = load_seed(&dir).unwrap();
        assert_eq!(seed.manifest.name, "t");
        assert_eq!(seed.screens.len(), 1);
        assert_eq!(seed.screens[0].0, "a-screen");
        assert_eq!(seed.screens[0].1["name"], "A");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_seed_rejects_missing_screen_file() {
        let dir = write_seed_dir("missing", MANIFEST, &[]);
        let error = load_seed(&dir).unwrap_err();
        assert!(error.contains("读取画面"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_seed_rejects_invalid_json_screen() {
        let dir = write_seed_dir("badjson", MANIFEST, &[("screens/a.json", "")]);
        let error = load_seed(&dir).unwrap_err();
        assert!(error.contains("不是合法 JSON"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// `file` 不得越出种子目录（防生成的 manifest 把包外文件灌进核心）。
    #[test]
    fn load_seed_rejects_path_escape() {
        let dir = write_seed_dir(
            "escape",
            r#"{"name":"t","screens":[{"slug":"a","file":"../../etc/passwd"}]}"#,
            &[],
        );
        let error = load_seed(&dir).unwrap_err();
        assert!(error.contains("越出"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_seed_rejects_oversized_screen_like_rs_iot_would_413() {
        let dir = write_seed_dir(
            "big",
            MANIFEST,
            &[(
                "screens/a.json",
                &format!("{{\"pad\":\"{}\"}}", "x".repeat(MAX_SCREEN_DOC_BYTES)),
            )],
        );
        let error = load_seed(&dir).unwrap_err();
        assert!(error.contains("128") || error.contains("131072"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_seed_rejects_bad_slug_and_duplicates() {
        let dir = write_seed_dir(
            "slug",
            r#"{"name":"t","screens":[{"slug":"Bad_Slug","file":"screens/a.json"}]}"#,
            &[("screens/a.json", "{}")],
        );
        assert!(load_seed(&dir).unwrap_err().contains("词法"));
        let _ = fs::remove_dir_all(&dir);
        let dir = write_seed_dir(
            "dup",
            r#"{"name":"t","screens":[{"slug":"a","file":"screens/a.json"},{"slug":"a","file":"screens/a.json"}]}"#,
            &[("screens/a.json", "{}")],
        );
        assert!(load_seed(&dir).unwrap_err().contains("重复"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_seed_rejects_unknown_manifest_fields() {
        let dir = write_seed_dir("unknown", r#"{"name":"t","screens":[],"typo":1}"#, &[]);
        assert!(load_seed(&dir).unwrap_err().contains("解析"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn screen_slug_lexical_matches_rs_iot() {
        for ok in ["a", "solar-pv", "wtp-highlift", "9screens", "a-1"] {
            assert!(screen_slug_valid(ok), "{ok}");
        }
        for bad in ["", "-a", "A", "a_b", "a/b", "a b"] {
            assert!(!screen_slug_valid(bad), "{bad}");
        }
        assert!(screen_slug_valid(&"a".repeat(64)));
        assert!(!screen_slug_valid(&"a".repeat(65)));
    }

    #[test]
    fn seed_dirs_only_counts_directories_with_manifest() {
        let root = std::env::temp_dir().join(format!(
            "rsiot-desktop-seeddirs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("seed/beta")).unwrap();
        fs::create_dir_all(root.join("seed/alpha")).unwrap();
        fs::create_dir_all(root.join("seed/notaseed")).unwrap();
        fs::write(root.join("console.toml"), "").unwrap();
        assert!(
            seed_dirs(&root.join("console.toml")).is_empty(),
            "无 manifest 的目录不算"
        );
        fs::write(root.join("seed/beta/manifest.json"), "{}").unwrap();
        fs::write(root.join("seed/alpha/manifest.json"), "{}").unwrap();
        let dirs = seed_dirs(&root.join("console.toml"));
        assert_eq!(
            dirs.iter()
                .map(|d| d.file_name().unwrap().to_string_lossy().to_string())
                .collect::<Vec<_>>(),
            vec!["alpha", "beta"],
            "按名排序"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
