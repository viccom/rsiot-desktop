//! 首启配置生成（rs-iot 适配；TCA-T2）。
//!
//! 首次启动时在数据目录生成三份文件（幂等：已存在的绝不覆盖，用户手改保留）：
//! - `rs-iot.toml`：核心配置——强随机 `jwt_secret`（CSPRNG 32B hex，绝不等于核心内置弱常量）、
//!   loopback 绑定、`[lux]`/`[log]` 指向数据目录、`mqtt.host=""`（默认不出网）；
//! - `host.toml`：单口同源宿主配置——`[host]` 原样 + 挂载点解析为绝对路径
//!   （宿主以 `host.toml` 所在目录为基准，故必须是绝对路径）；
//! - `credentials.json`：随机 admin 初始口令（0600；桌面壳首启展示，勾选已改密后自删）。
//!
//! 数据目录（D4）：包根存在 `portable.marker` → `./data`（便携模式）；否则 per-user
//! （Linux `$XDG_DATA_HOME|~/.local/share/rsiot-desktop`，Windows `%LOCALAPPDATA%\rsiot-desktop`）。
//!
//! 服务 `args`/`env` 支持 `{data_dir}` 占位符，由 [`expand_placeholders`] 在启动前替换。
//!
//! **随机口令必须真正落到核心**：核心首启硬编码幂等建 `admin/admin`（无可配置的初始口令，
//! §8 外周遗留），因此 `start` 在核心 ready 后用默认口令登录并 `changepass` 为随机口令
//! （[`rotate_admin_password`]，仅 loopback http、无新依赖）；幂等、非致命，失败由
//! `doctor` 可见并可用 `rsiotctl secure-admin` 重试。

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rand::RngCore;

use crate::LauncherConfig;

/// 核心内置弱密钥常量（`rs-iot/src/config.rs`）——生成值必须与之不同。
pub const CORE_DEFAULT_WEAK_JWT_SECRET: &str = "qwerty1234567890asdfgh1234567890";

/// 便携模式标记（放在 console.toml 同目录）：数据目录改为 `<包根>/data`。
pub const PORTABLE_MARKER: &str = "portable.marker";

/// 服务参数中的数据目录占位符。
pub const DATA_DIR_PLACEHOLDER: &str = "{data_dir}";

/// 一轮首启生成的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Created {
    pub rsiot_toml: bool,
    pub host_toml: bool,
    pub credentials: bool,
}

impl Created {
    pub fn any(&self) -> bool {
        self.rsiot_toml || self.host_toml || self.credentials
    }
}

/// 首启结果：数据目录、三份文件路径与本轮是否新建。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstRunOutcome {
    pub data_dir: PathBuf,
    pub rsiot_toml: PathBuf,
    pub host_toml: PathBuf,
    pub credentials: PathBuf,
    pub created: Created,
    /// 已存在的 `host.toml` 因 profile 的 `rsiot_base` 变化被重写（D6）。
    pub host_toml_rewritten: bool,
}

/// 平台默认的用户数据目录（不拼 `rsiot-desktop` 子目录）。
pub fn user_data_home() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            let path = PathBuf::from(xdg);
            if path.is_absolute() {
                return Some(path);
            }
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| PathBuf::from(home).join(".local/share"))
    }
}

/// 解析数据目录：`portable.marker` 优先；否则 `<user_data_home>/rsiot-desktop`；
/// 两者都没有 → 明确报错（提示便携模式或用户目录环境变量）。
pub fn data_dir_in(
    config_path: &Path,
    _config: &LauncherConfig,
    user_data_home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let base = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if base.join(PORTABLE_MARKER).is_file() {
        return Ok(base.join("data"));
    }
    match user_data_home {
        Some(home) => Ok(home.join("rsiot-desktop")),
        None => Err(format!(
            "无法确定数据目录：{base:?} 下无 {PORTABLE_MARKER}，且无法解析用户数据目录\
             （需要 XDG_DATA_HOME/HOME 或 LOCALAPPDATA）；便携使用请在包根放置 {PORTABLE_MARKER}"
        )),
    }
}

/// 按当前进程环境解析数据目录。
pub fn data_dir(config_path: &Path, config: &LauncherConfig) -> Result<PathBuf, String> {
    data_dir_in(config_path, config, user_data_home())
}

/// 首启生成（显式注入用户数据目录；幂等）。
pub fn ensure_in(
    config_path: &Path,
    config: &LauncherConfig,
    user_data_home: Option<PathBuf>,
) -> Result<FirstRunOutcome, String> {
    let data_dir = data_dir_in(config_path, config, user_data_home)?;
    create_dir(&data_dir)?;
    let rsiot_toml = data_dir.join("rs-iot.toml");
    let host_toml = data_dir.join("host.toml");
    let credentials = data_dir.join("credentials.json");

    // 活动 profile 决定宿主反代的核心基址（D6）；profile 切换后 host.toml 需随之重写。
    let profile = crate::active_profile(config_path, config)?;
    let expected_base = crate::effective_rsiot_base(config, profile.as_deref());

    let mut created = Created::default();
    let mut host_toml_rewritten = false;
    if !rsiot_toml.is_file() {
        let (api_port, lux_port) = core_ports(config);
        let text = render_rsiot_toml(&random_jwt_secret(), api_port, lux_port, &data_dir);
        write_new(&rsiot_toml, text.as_bytes())?;
        created.rsiot_toml = true;
    }
    if !host_toml.is_file() {
        let text = render_host_toml_with(config_path, config, &expected_base);
        write_new(&host_toml, text.as_bytes())?;
        created.host_toml = true;
    } else if host_toml_base(&host_toml).as_deref() != Some(expected_base.as_str()) {
        // host.toml 是本工具生成的运行配置（非用户手改面），profile 变化时整体重写。
        let text = render_host_toml_with(config_path, config, &expected_base);
        write_replacing(&host_toml, text.as_bytes())?;
        host_toml_rewritten = true;
    }
    if !credentials.is_file() {
        let text = render_credentials(&random_admin_password(), now_secs());
        write_private(&credentials, text.as_bytes())?;
        created.credentials = true;
    }
    Ok(FirstRunOutcome {
        data_dir,
        rsiot_toml,
        host_toml,
        credentials,
        created,
        host_toml_rewritten,
    })
}

/// 首启生成（按当前进程环境；幂等）。
pub fn ensure(config_path: &Path, config: &LauncherConfig) -> Result<FirstRunOutcome, String> {
    ensure_in(config_path, config, user_data_home())
}

/// 读取首启凭据（桌面壳展示用）：`(username, password)`；文件不存在 → None。
pub fn read_credentials(path: &Path) -> Result<Option<(String, String)>, String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| format!("解析 {} 失败：{error}", path.display()))?;
    Ok(Some((
        value["username"].as_str().unwrap_or("admin").to_string(),
        value["password"].as_str().unwrap_or_default().to_string(),
    )))
}

/// 核心端口：REST 取 `[host].rsiot_base` 的端口（缺省 21000），lux = REST + 1（21001）。
pub fn core_ports(config: &LauncherConfig) -> (u16, u16) {
    let api_port = config
        .host
        .rsiot_base
        .as_deref()
        .and_then(|base| base.trim().trim_end_matches('/').rsplit(':').next())
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or(21000);
    (api_port, api_port.saturating_add(1))
}

/// 生成 32 字节（64 hex）随机 jwt_secret。
pub fn random_jwt_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 生成随机 admin 初始口令（20 位，无歧义字符集）。
pub fn random_admin_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 20];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect()
}

/// 渲染核心 `rs-iot.toml`（端口/绑定/密钥/mqtt 按桌面口径）。
pub fn render_rsiot_toml(
    jwt_secret: &str,
    api_port: u16,
    lux_port: u16,
    data_dir: &Path,
) -> String {
    let data = toml_basic_string(&data_dir.display().to_string());
    format!(
        "# 由 rsiot-desktop 首启生成（勿手工改回弱密钥；删除本文件可在下次启动重新生成）\n\
         api_port = {api_port}\n\
         api_bind_host = \"127.0.0.1\"\n\
         jwt_secret = \"{jwt_secret}\"\n\
         \n\
         [lux]\n\
         port = {lux_port}\n\
         bind_host = \"127.0.0.1\"\n\
         data_dir = \"{data}/lux\"\n\
         \n\
         [log]\n\
         dir = \"{data}/logs\"\n\
         \n\
         [mqtt]\n\
         host = \"\"\n"
    )
}

/// 渲染宿主 `host.toml`：`[host]` 原样 + 挂载点解析为绝对路径（相对 console.toml）。
/// 渲染宿主 `host.toml`：核心基址取活动 profile 的生效值（D6）。
pub fn render_host_toml(config_path: &Path, config: &LauncherConfig) -> Result<String, String> {
    let profile = crate::active_profile(config_path, config)?;
    let rsiot_base = crate::effective_rsiot_base(config, profile.as_deref());
    Ok(render_host_toml_with(config_path, config, &rsiot_base))
}

/// 渲染 `host.toml`（给定核心基址）：`[host]` 原样 + `rsiot_base` + 挂载点绝对化。
pub fn render_host_toml_with(
    config_path: &Path,
    config: &LauncherConfig,
    rsiot_base: &str,
) -> String {
    let base = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut out = String::from(
        "# 由 rsiot-desktop 首启生成（挂载点已解析为绝对路径；rsiot_base 随 profile）\n[host]\n",
    );
    if let Some(listen) = &config.host.listen {
        out.push_str(&format!("listen = \"{}\"\n", toml_basic_string(listen)));
    }
    out.push_str(&format!(
        "rsiot_base = \"{}\"\n",
        toml_basic_string(rsiot_base)
    ));
    if let Some(base_url) = &config.host.simulator_base {
        out.push_str(&format!(
            "simulator_base = \"{}\"\n",
            toml_basic_string(base_url)
        ));
    }
    if !config.host.mounts.is_empty() {
        out.push_str("\n[host.mounts]\n");
        for (key, value) in &config.host.mounts {
            let path = PathBuf::from(value);
            let absolute = if path.is_absolute() {
                path
            } else {
                base.join(value.trim_start_matches('/'))
            };
            out.push_str(&format!(
                "{} = \"{}\"\n",
                key,
                toml_basic_string(&absolute.display().to_string())
            ));
        }
    }
    out
}

/// 读取已生成 `host.toml` 的 `host.rsiot_base`（缺失/解析失败 → None）。
pub fn host_toml_base(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let value: toml::Value = toml::from_str(&text).ok()?;
    value
        .get("host")?
        .get("rsiot_base")?
        .as_str()
        .map(str::to_string)
}

/// 核心基址是否指向本机回环（只有回环核心才做首启口令轮换）。
pub fn is_loopback_base(base: &str) -> bool {
    parse_http_base(base)
        .is_ok_and(|(host, _)| host == "localhost" || host == "::1" || host.starts_with("127."))
}

/// 覆盖写（临时文件 + 替换），用于按 profile 重写已存在的生成文件。
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes).map_err(|error| format!("写入 {} 失败：{error}", temp.display()))?;
    // Windows 的 rename 不覆盖已存在目标：先删再换（生成文件，可重建）。
    let _ = fs::remove_file(path);
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("替换 {} 失败：{error}", path.display())
    })
}

/// 渲染 `credentials.json`（用户名/口令/生成时间/是否已落到核心）。
pub fn render_credentials(password: &str, created_at: u64) -> String {
    serde_json::json!({
        "username": "admin",
        "password": password,
        "created_at": created_at,
        "applied": false,
    })
    .to_string()
}

/// 首启口令轮换结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateOutcome {
    /// 已用默认口令登录并把核心口令改为随机口令。
    Rotated,
    /// 随机口令已能登录（之前已轮换）。
    AlreadyApplied,
    /// 默认口令与随机口令都登不上：用户已手动改密，凭据文件不再有效。
    ManualChange,
}

impl RotateOutcome {
    pub fn describe(self) -> &'static str {
        match self {
            RotateOutcome::Rotated => "管理员初始口令已应用到核心",
            RotateOutcome::AlreadyApplied => "管理员初始口令此前已应用到核心",
            RotateOutcome::ManualChange => {
                "核心管理员口令已被手动修改，credentials.json 不再有效（可删除）"
            }
        }
    }
}

/// 把 `credentials.json` 的 `applied` 置为 true（保留口令与 0600）；返回是否发生了改写。
pub fn mark_credentials_applied(path: &Path) -> Result<bool, String> {
    let mut value = read_credentials_value(path)?;
    if value["applied"] == serde_json::Value::Bool(true) {
        return Ok(false);
    }
    value["applied"] = serde_json::Value::Bool(true);
    write_private(path, value.to_string().as_bytes())?;
    Ok(true)
}

fn read_credentials_value(path: &Path) -> Result<serde_json::Value, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("解析 {} 失败：{error}", path.display()))
}

/// 若 `credentials.json` 存在且尚未 `applied`，则执行口令轮换并标记；否则返回 None。
pub fn ensure_admin_rotated(
    data_dir: &Path,
    base_url: &str,
) -> Result<Option<RotateOutcome>, String> {
    let path = data_dir.join("credentials.json");
    if !path.is_file() {
        return Ok(None);
    }
    let value = read_credentials_value(&path)?;
    if value["applied"] == serde_json::Value::Bool(true) || value["applied"].is_string() {
        return Ok(None);
    }
    let username = value["username"].as_str().unwrap_or("admin").to_string();
    let password = value["password"].as_str().unwrap_or_default().to_string();
    if password.is_empty() {
        return Err(format!("{} 缺少 password", path.display()));
    }
    let outcome = rotate_admin_password(base_url, &username, &password)?;
    let mut value = read_credentials_value(&path)?;
    value["applied"] = match outcome {
        RotateOutcome::ManualChange => serde_json::Value::String("manual".into()),
        _ => serde_json::Value::Bool(true),
    };
    write_private(&path, value.to_string().as_bytes())?;
    Ok(Some(outcome))
}

/// 核心首启口令轮换（幂等）：
/// 1. 默认口令 `admin` 能登录 → `changepass` 为随机口令 → [`RotateOutcome::Rotated`]；
/// 2. 默认口令 401、随机口令能登录 → [`RotateOutcome::AlreadyApplied`]；
/// 3. 两者都 401 → [`RotateOutcome::ManualChange`]。
///
/// 连接失败/5xx/非 http 基址 → `Err`（调用方决定告警或重试）。
pub fn rotate_admin_password(
    base_url: &str,
    username: &str,
    new_password: &str,
) -> Result<RotateOutcome, String> {
    const DEFAULT_PASS: &str = "admin";
    if let Some(token) = login(base_url, username, DEFAULT_PASS)? {
        let (status, body) = post_json(
            base_url,
            "/api/v1/user/changepass",
            &serde_json::json!({"user_id": username, "pass": DEFAULT_PASS, "new_pass": new_password}),
            Some(&format!("Bearer {token}")),
        )?;
        if status != 200 {
            return Err(format!("changepass 返回 {status}：{}", body.trim()));
        }
        return Ok(RotateOutcome::Rotated);
    }
    if login(base_url, username, new_password)?.is_some() {
        return Ok(RotateOutcome::AlreadyApplied);
    }
    Ok(RotateOutcome::ManualChange)
}

/// 登录：200 → Ok(Some(token))；401 → Ok(None)；其他/连接失败 → Err。
fn login(base_url: &str, username: &str, password: &str) -> Result<Option<String>, String> {
    let (status, body) = post_json(
        base_url,
        "/api/v1/user/login",
        &serde_json::json!({"user_id": username, "pass": password}),
        None,
    )?;
    match status {
        200 => {
            let value: serde_json::Value = serde_json::from_str(&body)
                .map_err(|error| format!("login 响应非 JSON：{error}"))?;
            Ok(value["token"].as_str().map(str::to_string))
        }
        401 => Ok(None),
        other => Err(format!("login 返回 {other}：{}", body.trim())),
    }
}

/// 极简 HTTP/1.1 POST（仅 loopback http 场景）：`Connection: close` 一次收完，解 chunked。
fn post_json(
    base_url: &str,
    path: &str,
    body: &serde_json::Value,
    bearer: Option<&str>,
) -> Result<(u16, String), String> {
    let (host, port) = parse_http_base(base_url)?;
    let addr: SocketAddr = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|error| format!("解析 {host}:{port} 失败：{error}"))?
        .next()
        .ok_or_else(|| format!("解析 {host}:{port} 无地址"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|error| format!("连接 {}:{port} 失败：{error}", redact_host(&host)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_read_timeout(Some(Duration::from_secs(8))).ok();
    let payload = body.to_string();
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        payload.len()
    );
    if let Some(bearer) = bearer {
        request.push_str("Authorization: ");
        request.push_str(bearer);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("发送请求失败：{error}"))?;
    stream
        .write_all(payload.as_bytes())
        .map_err(|error| format!("发送请求体失败：{error}"))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| format!("读取响应失败：{error}"))?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").ok_or("响应缺少头部结束标记")?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("响应状态行无法解析")?;
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        dechunk(body)
    } else {
        body.to_string()
    };
    Ok((status, body))
}

/// `http://host[:port][/path]` → (host, port)；拒绝 https（桌面只对 loopback 核心轮换）。
fn parse_http_base(base: &str) -> Result<(String, u16), String> {
    let rest = base.trim().trim_end_matches('/');
    let rest = rest
        .strip_prefix("http://")
        .ok_or("只支持 http:// 核心基址")?;
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() {
        return Err("核心基址缺少主机".into());
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']').ok_or("IPv6 基址缺少 ]")?;
        let port = tail
            .strip_prefix(':')
            .map(|p| p.parse::<u16>())
            .transpose()
            .map_err(|_| "端口非法".to_string())?
            .unwrap_or(80);
        return Ok((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => {
            let port = port
                .parse::<u16>()
                .map_err(|_| format!("端口非法：{port:?}"))?;
            Ok((host.to_string(), port))
        }
        None => Ok((authority.to_string(), 80)),
    }
}

fn redact_host(host: &str) -> &str {
    host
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

/// 服务参数/环境变量占位符替换：仅 `{data_dir}`，其他花括号原样保留。
pub fn expand_placeholders(value: &str, data_dir: &Path) -> String {
    value.replace(DATA_DIR_PLACEHOLDER, &data_dir.display().to_string())
}

/// 校验生成密钥满足安全下限（供测试/自检）。
pub fn is_strong_secret(secret: &str) -> bool {
    secret.len() >= 32 && secret != CORE_DEFAULT_WEAK_JWT_SECRET
}

fn create_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| {
        format!(
            "创建数据目录 {} 失败（只读或无权限；便携使用请确保包根可写，\
             或不要放置 {PORTABLE_MARKER}）：{error}",
            dir.display()
        )
    })
}

/// 只在目标不存在时写入（临时文件 + rename，避免半写文件被当成已生成）。
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes).map_err(|error| format!("写入 {} 失败：{error}", temp.display()))?;
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("落盘 {} 失败：{error}", path.display())
    })
}

/// 凭据文件：0600（unix）创建，再 rename 到位。
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension("tmp");
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|error| format!("写入 {} 失败：{error}", temp.display()))?;
    file.write_all(bytes)
        .map_err(|error| format!("写入 {} 失败：{error}", temp.display()))?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("落盘 {} 失败：{error}", path.display())
    })
}

/// TOML basic string 转义（反斜杠/引号/控制字符）。
fn toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_secret_is_strong_and_not_default() {
        let s = random_jwt_secret();
        assert_eq!(s.len(), 64, "32 bytes → 64 hex");
        assert!(is_strong_secret(&s));
        assert_ne!(s, CORE_DEFAULT_WEAK_JWT_SECRET);
        assert_ne!(random_jwt_secret(), s, "两次生成必不同");
    }

    #[test]
    fn generated_password_is_long_and_unambiguous() {
        let p = random_admin_password();
        assert_eq!(p.chars().count(), 20);
        for c in p.chars() {
            assert!(c.is_ascii_alphanumeric(), "no ambiguous/symbol chars: {c}");
        }
        assert!(
            !p.contains('l')
                && !p.contains('I')
                && !p.contains('O')
                && !p.contains('0')
                && !p.contains('1')
        );
    }

    #[test]
    fn rsiot_toml_pins_loopback_and_blank_mqtt() {
        let toml_text = render_rsiot_toml("deadbeef", 21000, 21001, Path::new("/tmp/rd"));
        assert!(toml_text.contains("api_port = 21000"));
        assert!(toml_text.contains("api_bind_host = \"127.0.0.1\""));
        assert!(toml_text.contains("jwt_secret = \"deadbeef\""));
        assert!(
            toml_text.contains("host = \"\""),
            "mqtt 默认关：{toml_text}"
        );
        let value: toml::Value = toml::from_str(&toml_text).expect("generated toml parses");
        assert_eq!(value["lux"]["data_dir"].as_str(), Some("/tmp/rd/lux"));
        assert_eq!(value["log"]["dir"].as_str(), Some("/tmp/rd/logs"));
    }

    #[test]
    fn core_ports_follow_host_rsiot_base() {
        let config: LauncherConfig =
            toml::from_str("[host]\nrsiot_base = \"http://127.0.0.1:21000/\"\n").unwrap();
        assert_eq!(core_ports(&config), (21000, 21001));
        let config: LauncherConfig = toml::from_str("").unwrap();
        assert_eq!(core_ports(&config), (21000, 21001), "缺省按 D2 固定端口");
    }

    #[test]
    fn http_base_parsing() {
        assert_eq!(
            parse_http_base("http://127.0.0.1:21000").unwrap(),
            ("127.0.0.1".into(), 21000)
        );
        assert_eq!(
            parse_http_base("http://127.0.0.1:21000/").unwrap(),
            ("127.0.0.1".into(), 21000)
        );
        assert_eq!(
            parse_http_base("http://host/api/v1").unwrap(),
            ("host".into(), 80)
        );
        assert_eq!(
            parse_http_base("http://[::1]:8789").unwrap(),
            ("::1".into(), 8789)
        );
        assert!(parse_http_base("https://example.test").is_err());
        assert!(parse_http_base("http://").is_err());
    }

    #[test]
    fn chunked_bodies_are_decoded() {
        let body = "5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(dechunk(body), "hello world");
    }

    #[test]
    fn toml_strings_are_escaped() {
        assert_eq!(
            toml_basic_string("C:\\Users\\a\"b\""),
            "C:\\\\Users\\\\a\\\"b\\\""
        );
        let dir = Path::new("/tmp/x");
        let text = render_host_toml(dir, &Default::default()).unwrap();
        assert!(text.starts_with("#"), "{text}");
    }
}
