//! Generic desktop console orchestrator core.
//!
//! The Tauri shell never manages processes itself: it calls this crate (and the
//! standalone `rsiotctl` binary calls the same functions). Configuration is a
//! single TOML file; all paths are relative to that file.

pub mod credentials;
pub mod first_run;
pub mod hooks;
pub mod loopback_http;
pub mod net;
pub mod paths;
pub mod provision;
pub mod web_origin;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
#[cfg(unix)]
use sysinfo::Signal;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
/// 关窗行为（`[app] close_behavior`）。三档语义都要在外壳页底部写明，不要硬编码其一。
#[serde(rename_all = "lowercase")]
pub enum CloseBehavior {
    /// 关窗 = 壳退出，服务继续跑（下次开壳认出它们已在运行）。
    #[default]
    Keep,
    /// 关窗 = 停止全部服务（含 Web 宿主）并退出。
    Stop,
    /// 关窗 = 隐藏到系统托盘，服务继续跑；托盘左键切换显示/隐藏，右键菜单「完全退出」才全停
    ///（2026-12-29 用户裁决：桌面程序应像常驻工具，× 不是退出）。
    Tray,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default)]
    pub auto_open: bool,
    #[serde(default)]
    pub close_behavior: CloseBehavior,
    #[serde(default)]
    pub state_dir: Option<String>,
    #[serde(default)]
    pub log_dir: Option<String>,
    /// 默认 profile（local/remote）。桌面版用于本地/远程核心切换。
    #[serde(default)]
    pub default_profile: Option<String>,
    /// 应用标识：per-user 数据目录名与缺省状态目录名派生（缺省 "desktop-console"）。
    #[serde(default)]
    pub id: Option<String>,
    /// 数据目录（`{data_dir}` 占位符的值）；空 = 自动（portable.marker → ./data；否则 per-user）。
    #[serde(default)]
    pub data_dir: Option<String>,
    /// 首启生成核心/宿主配置与凭据（TCA-T2）：开启后 `start`/`init` 调用
    /// [`first_run::ensure`]，服务 `args`/`env` 支持 `{data_dir}` 占位符。
    /// 仅 rs-iot 打包形态开启；通用编排配置保持 false，不写用户目录。
    #[serde(default)]
    pub first_run: bool,
    /// 固定管理员口令（演示/便携包，2026-12-29 用户裁决「演示系统默认 admin/admin，其他不要」）：
    /// 设置后首启**不生成随机口令、不写 credentials.json、不弹口令框**；`start` 确保
    /// 核心 admin 口令等于它（上一版包轮换出的随机口令若 credentials.json 还在则改回），
    /// 演示工程播种用它登录。留空 = 原随机口令流程。
    #[serde(default)]
    pub admin_password: Option<String>,
    /// 演示工程播种（`seed/*/manifest.json`）是否为**必需**步骤。
    /// 缺省 false = 原行为：播种失败只告警，不影响核心链启动与退出码（通用编排形态本就没有
    /// 种子，不该因此起不来）。rs-iot 演示便携包设 true：九屏画面/设备/实例就是这个包的
    /// 「工程数据」，静默失败会让用户看到「页面能开但取不到数」，因此必须让 `start` 以失败
    /// 收尾，把原因显示在引导页/CLI 退出码上。
    #[serde(default)]
    pub seed_required: Option<bool>,
    /// 可选图标（PNG/ICO，相对配置目录或绝对路径）：运行时替换窗口 + 托盘图标。
    #[serde(default)]
    pub icon: Option<String>,
    /// 窗口尺寸（`[app.window]`）。
    #[serde(default)]
    pub window: WindowConfig,
}

/// 窗口尺寸配置（`[app.window]`）：未配置项回落现值。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct WindowConfig {
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub min_width: Option<f64>,
    #[serde(default)]
    pub min_height: Option<f64>,
}

impl WindowConfig {
    fn or(value: Option<f64>, default: f64) -> f64 {
        value.filter(|value| value.is_finite() && *value > 0.0).unwrap_or(default)
    }
    pub fn width(&self) -> f64 {
        Self::or(self.width, 900.0)
    }
    pub fn height(&self) -> f64 {
        Self::or(self.height, 900.0)
    }
    pub fn min_width(&self) -> f64 {
        Self::or(self.min_width, 640.0)
    }
    pub fn min_height(&self) -> f64 {
        Self::or(self.min_height, 560.0)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    #[serde(default)]
    pub id: String,
    /// 引用的服务目录模板（D9）：`[catalog.<name>]`；实例的非空字段覆盖模板。
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// 可省略：由 `template` 继承；合并后仍为空 → 校验失败。
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub health: Option<String>,
    #[serde(default)]
    pub log: Option<String>,
    #[serde(default)]
    pub start_timeout_ms: Option<u64>,
    #[serde(default)]
    pub stop_timeout_ms: Option<u64>,
    /// 是否核心链（required）：核心链随壳自动启；可选程序（如 simulator）默认不启。
    #[serde(default)]
    pub required: Option<bool>,
    /// 常驻控制台（见 [`is_resident`]）：不进服务列表、不参与「停止全部」。
    /// 未声明时回落旧启发式（program 文件名以 `webapp-host` 起头）。
    #[serde(default)]
    pub resident: Option<bool>,
    /// profile 切换时若在运行则重启。未声明时回落旧启发式（args 含 `host.toml`）。
    #[serde(default)]
    pub reload_on_profile: Option<bool>,
}

/// 服务目录模板（D9）：随包内置的 program/args/health/timeout/required 默认值，
/// 供 `[[services]].template` 引用；`enabled = false` 时不可被引用（部署期裁剪模板）。
/// 字段语义与 [`ServiceConfig`] 一致（无 id/template）。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    #[serde(default)]
    pub name: Option<String>,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub health: Option<String>,
    #[serde(default)]
    pub log: Option<String>,
    #[serde(default)]
    pub start_timeout_ms: Option<u64>,
    #[serde(default)]
    pub stop_timeout_ms: Option<u64>,
    #[serde(default)]
    pub required: Option<bool>,
    #[serde(default)]
    pub resident: Option<bool>,
    #[serde(default)]
    pub reload_on_profile: Option<bool>,
    /// 模板开关（默认 true）；false = 禁用，引用它的实例会在加载时报错。
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WebEntryConfig {
    pub id: String,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub default: bool,
}

/// 反代匹配方式：`prefix`（默认，按路径段边界前缀）或 `exact`（精确路径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMatch {
    #[default]
    Prefix,
    Exact,
}

fn default_index() -> String {
    "index.html".to_string()
}

/// 静态挂载（`[[host.static]]`）：`mount` 最长前缀 → 目录。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StaticMount {
    pub mount: String,
    pub dir: String,
    #[serde(default)]
    pub spa: bool,
    #[serde(default = "default_index")]
    pub index: String,
}

/// 反代规则（`[[host.proxy]]`）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyRule {
    pub mount: String,
    /// `prefix`（缺省）或 `exact`。
    #[serde(rename = "match", default)]
    pub match_kind: ProxyMatch,
    pub upstream: String,
    /// 仅 prefix：从匹配路径剥掉的前缀（缺省 = mount；必须是 mount 的边界前缀）。
    #[serde(default)]
    pub strip: Option<String>,
    /// 仅 prefix：剥前缀后补回的前缀（缺省空）。
    #[serde(default)]
    pub add_prefix: Option<String>,
    /// 仅 exact：精确转发的上游路径（必填）。
    #[serde(default)]
    pub target: Option<String>,
    /// 预留：WebSocket 代理（尚未实现）。
    #[serde(default)]
    pub websocket: Option<bool>,
}

/// 单口同源宿主（webapp-host）配置。
///
/// v2：`upstreams` / `[[static]]` / `[[proxy]]` / `api_prefixes` 为声明式路由表。
/// 旧字段（`rsiot_base` / `simulator_base` / `mounts`）仍在结构里做加载期兼容翻译
/// （[`normalize_legacy_host`]），路由引擎只认 v2 字段。
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct HostConfig {
    #[serde(default)]
    pub listen: Option<String>,
    // ---- 旧字段（兼容翻译用，P5 清理） ----
    #[serde(default)]
    pub rsiot_base: Option<String>,
    #[serde(default)]
    pub simulator_base: Option<String>,
    /// 旧挂载点：admin/hmi/sim/shell 等逻辑名 → 目录（相对本配置文件）。
    #[serde(default)]
    pub mounts: BTreeMap<String, String>,
    // ---- v2 ----
    /// 未命中反代的 API 命名空间前缀（缺省 `["/api"]`）→ 404，不回落 SPA。
    #[serde(default)]
    pub api_prefixes: Vec<String>,
    /// 命名上游表：名字 → http(s):// 基址。
    #[serde(default)]
    pub upstreams: BTreeMap<String, String>,
    /// 静态挂载（TOML 段名 `[[host.static]]`）。
    #[serde(rename = "static", default)]
    pub static_mounts: Vec<StaticMount>,
    /// 反代规则（TOML 段名 `[[host.proxy]]`）。
    #[serde(rename = "proxy", default)]
    pub proxies: Vec<ProxyRule>,
}

/// profile：本地/远程核心切换（D6）。
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ProfileConfig {
    /// 旧字段：该 profile 下宿主反代的核心基址（兼容翻译为 `upstreams.core`）。
    #[serde(default)]
    pub rsiot_base: Option<String>,
    /// 该 profile 下跳过的服务 id（如 remote 跳过本地核心 `rsiot`）。
    #[serde(default)]
    pub skip: Vec<String>,
    /// 该 profile 下对 `[host.upstreams]` 的覆盖（只能覆盖已定义的名字）。
    #[serde(default)]
    pub upstreams: BTreeMap<String, String>,
}

/// 桌面壳网页顶栏（外壳页）配置（`[shell]`）。
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ShellConfig {
    /// 外壳页资产目录（相对 console.toml 或绝对路径；缺省 `shell`）。
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub show_title: Option<bool>,
    #[serde(default)]
    pub show_nav: Option<bool>,
    #[serde(default)]
    pub show_profile: Option<bool>,
    #[serde(default)]
    pub show_services: Option<bool>,
    #[serde(default)]
    pub show_exit: Option<bool>,
    /// 顶栏/托盘文案覆盖（key 见设计 §6.3）。
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct LauncherConfig {
    #[serde(default)]
    pub app: AppConfig,
    /// 服务目录模板（D9）：`[catalog.<name>]`。
    #[serde(default)]
    pub catalog: BTreeMap<String, CatalogEntry>,
    #[serde(default)]
    pub services: Vec<ServiceConfig>,
    /// 生命周期钩子（`[[hooks]]`）：外部命令，pre/post start/stop 时执行。
    #[serde(default)]
    pub hooks: Vec<hooks::HookConfig>,
    #[serde(default)]
    pub web_entries: Vec<WebEntryConfig>,
    /// 单口同源宿主配置（webapp-host 读取）。
    #[serde(default)]
    pub host: HostConfig,
    /// 桌面壳网页顶栏配置（外壳页开关与文案）。
    #[serde(default)]
    pub shell: ShellConfig,
    /// 命名 profile（local/remote 等）。
    #[serde(default)]
    pub profile: BTreeMap<String, ProfileConfig>,
    /// `[rsiot]`：透传进首启生成的 `rs-iot.toml` 的核心配置（Hub 目录源 / 验证公钥 /
    /// DMP 目录源与投影）。演示便携包用它让云端市场（Hub/DMP）开箱可用。
    #[serde(default)]
    pub rsiot: RsiotPassthrough,
    /// `[vars]`：对 core 不透明的扩展配置表；原样进入钩子上下文 JSON，取代旧 `[rsiot]` 透传段。
    #[serde(default)]
    pub vars: toml::Table,
}

/// `[rsiot]` 透传段（见 [`LauncherConfig::rsiot`]）。全 `Option`：缺省不写。
/// 字段名 = rs-iot 配置键名（`rs-iot/src/config.rs`）。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RsiotPassthrough {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua_package_catalog_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua_package_verify_keys: Option<Vec<String>>,
    /// DMP 平台基址；`None` 时若设置了 `devmodel_catalog_token` 走打包期注入的默认基址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devmodel_catalog_url: Option<String>,
    /// DMP Bearer token（**不提交公开仓**：由打包期环境变量 `RSIOT_DEVmodel...` 注入 console.toml）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devmodel_catalog_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devmodel_projection: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceView {
    pub id: String,
    pub name: String,
    /// 引用的 catalog 模板（D9），无则 None。
    pub template: Option<String>,
    pub program: String,
    pub args: Vec<String>,
    pub depends_on: Vec<String>,
    pub health: Option<String>,
    pub log: String,
    /// 当前 profile 下被跳过（D6）。
    pub skipped: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebEntryView {
    pub id: String,
    pub title: String,
    pub url: String,
    pub service: Option<String>,
    pub default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UiSnapshot {
    pub config_path: String,
    pub title: String,
    pub auto_start: bool,
    pub auto_open: bool,
    pub close_behavior: CloseBehavior,
    /// 活动 profile 名（无 profile 段时为空串）。
    pub profile: String,
    /// 可切换的 profile 名（排序）。
    pub profiles: Vec<String>,
    /// 活动核心是否为远端（非回环 `rsiot_base`）。
    pub profile_remote: bool,
    /// 活动核心基址（profile 覆盖 `[host].rsiot_base` 后的生效值）。
    pub rsiot_base: String,
    pub services: Vec<ServiceView>,
    pub web_entries: Vec<WebEntryView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceStatus {
    pub id: String,
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub depends_on: Vec<String>,
    pub health: Option<String>,
    pub alive: bool,
    pub healthy: bool,
    /// True when this console owns the process (a live PID recorded in
    /// `state.json`). False means it was started outside this console, e.g. by
    /// `run.sh`/`run.cmd`, and was detected through its health endpoint.
    pub managed: bool,
    pub pid: Option<u32>,
    pub log: String,
    pub log_tail: Vec<String>,
    /// 当前 profile 下被跳过（D6）：不启动、视为未运行。
    pub skipped: bool,
    /// 是否属于核心链（`required !== false`，D14）。引导页据此决定「进外壳前必须就绪」
    /// 的服务集合：可选程序（如手工裁剪的 simulator）不随 start 拉起，不能把它们当门槛。
    pub required: bool,
    /// 是否「常驻控制台」服务（见 [`is_resident`]）。外壳页的服务列表不渲染它，
    /// 面板「停止全部」也不停它；全停只有关窗（`close_behavior = "stop"`）或 CLI `rsiotctl stop`。
    pub resident: bool,
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub step: String,
    pub message: String,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StateFile {
    #[serde(default)]
    services: BTreeMap<String, ServiceState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ServiceState {
    pid: u32,
    program: String,
    started_at: u64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub fn load_config(path: &Path) -> Result<LauncherConfig, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("读取配置 {} 失败：{error}", path.display()))?;
    let mut config: LauncherConfig = toml::from_str(&text)
        .map_err(|error| format!("解析配置 {} 失败：{error}", path.display()))?;
    normalize_legacy_host(&mut config);
    resolve_catalog(&mut config)?;
    validate_config(&config)?;
    Ok(config)
}

/// 旧宿主配置（`rsiot_base` / `simulator_base` / `mounts` / `profile.*.rsiot_base`）
/// 在加载期翻译成 v2 路由表（`upstreams` / `static` / `proxy`），让旧 `console.toml`
/// 与首启生成的 `host.toml` 继续可用；路由引擎只认 v2 字段。
fn normalize_legacy_host(config: &mut LauncherConfig) {
    let host = &mut config.host;
    let legacy = host.upstreams.is_empty()
        && host.static_mounts.is_empty()
        && host.proxies.is_empty()
        && (host.rsiot_base.is_some()
            || host.simulator_base.is_some()
            || !host.mounts.is_empty());
    if legacy {
        let core_base = host
            .rsiot_base
            .clone()
            .filter(|base| !base.trim().is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:21000".to_string());
        let sim_base = host
            .simulator_base
            .clone()
            .filter(|base| !base.trim().is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:21030".to_string());
        host.upstreams.insert("core".to_string(), core_base);
        host.upstreams.insert("sim".to_string(), sim_base);
        let mounts = host.mounts.clone();
        for (key, mount) in [("admin", "/"), ("hmi", "/hmi"), ("sim", "/sim")] {
            if let Some(dir) = mounts.get(key).filter(|dir| !dir.trim().is_empty()) {
                host.static_mounts.push(StaticMount {
                    mount: mount.to_string(),
                    dir: dir.clone(),
                    spa: true,
                    index: default_index(),
                });
            }
        }
        if let Some(shell) = mounts.get("shell").filter(|dir| !dir.trim().is_empty()) {
            if config.shell.dir.is_none() {
                config.shell.dir = Some(shell.clone());
            }
        }
        host.proxies = vec![
            ProxyRule {
                mount: "/api/rsiot".to_string(),
                match_kind: ProxyMatch::Prefix,
                upstream: "core".to_string(),
                strip: Some("/api/rsiot".to_string()),
                add_prefix: None,
                target: None,
                websocket: None,
            },
            ProxyRule {
                mount: "/api/gw/login".to_string(),
                match_kind: ProxyMatch::Exact,
                upstream: "core".to_string(),
                strip: None,
                add_prefix: None,
                target: Some("/api/v1/user/login".to_string()),
                websocket: None,
            },
            ProxyRule {
                mount: "/api/sim".to_string(),
                match_kind: ProxyMatch::Prefix,
                upstream: "sim".to_string(),
                strip: Some("/api/sim".to_string()),
                add_prefix: Some("/api/v1".to_string()),
                target: None,
                websocket: None,
            },
        ];
    }
    if host.api_prefixes.is_empty() {
        host.api_prefixes.push("/api".to_string());
    }
    // profile 的旧 `rsiot_base` 只有在宿主确实定义了 `core` 上游时才翻译为覆盖项
    // （无 `[host]` 的最小配置仍由 `effective_rsiot_base` 的旧路径处理）。
    if config.host.upstreams.contains_key("core") {
        for profile in config.profile.values_mut() {
            if let Some(base) = profile
                .rsiot_base
                .clone()
                .filter(|base| !base.trim().is_empty())
            {
                profile.upstreams.entry("core".to_string()).or_insert(base);
            }
        }
    }
}

/// 把 `[[services]].template` 引用的 catalog 模板合并进实例（D9）。
///
/// 合并规则：实例的**非空**字段（非空字符串/非空 Vec/Some）覆盖模板，其余继承；
/// 引用不存在或 `enabled = false` 的模板一律在加载期报错（fail-fast）。
fn resolve_catalog(config: &mut LauncherConfig) -> Result<(), String> {
    let mut names: Vec<&String> = config.catalog.keys().collect();
    names.sort();
    for name in &names {
        validate_id("catalog", name)?;
        let entry = &config.catalog[*name];
        if entry.program.trim().is_empty() {
            return Err(format!("catalog 模板 {name} 的 program 不能为空"));
        }
        if let Some(health) = &entry.health {
            validate_health_spec(health)
                .map_err(|error| format!("catalog 模板 {name} 的 health：{error}"))?;
        }
        if entry.start_timeout_ms == Some(0) || entry.stop_timeout_ms == Some(0) {
            return Err(format!("catalog 模板 {name} 的 timeout 必须大于 0"));
        }
    }
    let available = if names.is_empty() {
        "<无>".to_string()
    } else {
        names
            .iter()
            .map(|n| n.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    for service in &mut config.services {
        let Some(template) = service.template.clone() else {
            continue;
        };
        let Some(entry) = config.catalog.get(&template) else {
            return Err(format!(
                "服务 {} 引用了不存在的 catalog 模板 {template:?}（可用：{available}）",
                service.id
            ));
        };
        if !entry.enabled {
            return Err(format!(
                "服务 {} 引用了已禁用的 catalog 模板 {template:?}（enabled = false）",
                service.id
            ));
        }
        apply_template(service, entry);
    }
    Ok(())
}

/// 实例非空字段覆盖模板（空值视为“未设置、继承模板”）。
fn apply_template(service: &mut ServiceConfig, entry: &CatalogEntry) {
    if service.name.is_none() {
        service.name = entry.name.clone();
    }
    if service.program.trim().is_empty() {
        service.program = entry.program.clone();
    }
    if service.args.is_empty() {
        service.args = entry.args.clone();
    }
    if service.cwd.is_none() {
        service.cwd = entry.cwd.clone();
    }
    if service.env.is_empty() {
        service.env = entry.env.clone();
    }
    if service.depends_on.is_empty() {
        service.depends_on = entry.depends_on.clone();
    }
    if service.health.is_none() {
        service.health = entry.health.clone();
    }
    if service.log.is_none() {
        service.log = entry.log.clone();
    }
    if service.start_timeout_ms.is_none() {
        service.start_timeout_ms = entry.start_timeout_ms;
    }
    if service.stop_timeout_ms.is_none() {
        service.stop_timeout_ms = entry.stop_timeout_ms;
    }
    if service.required.is_none() {
        service.required = entry.required;
    }
    if service.resident.is_none() {
        service.resident = entry.resident;
    }
    if service.reload_on_profile.is_none() {
        service.reload_on_profile = entry.reload_on_profile;
    }
}

/// `catalog` 命令/诊断用视图：模板名、是否启用、程序、引用它的实例。
#[derive(Debug, Clone, Serialize)]
pub struct CatalogView {
    pub name: String,
    pub enabled: bool,
    pub program: String,
    pub used_by: Vec<String>,
}

/// 覆盖活动 profile 的环境变量（最高优先级）。
pub const PROFILE_ENV: &str = "RSIOT_DESKTOP_PROFILE";
/// 未显式配置时的缺省 profile 名（存在才生效）。
pub const DEFAULT_PROFILE: &str = "local";

/// 活动 profile 的持久化文件：`<state_dir>/profile`（内容为 profile 名）。
pub fn profile_state_path(config_path: &Path, config: &LauncherConfig) -> PathBuf {
    state_dir(config_path, config).join("profile")
}

/// 解析活动 profile：env > 状态文件 > `[app].default_profile` > `local`（存在时）。
/// 显式指定的名字必须是已声明的 profile，否则报错并列出可用项。
pub fn active_profile_with(
    config: &LauncherConfig,
    env: Option<&str>,
    state: Option<&str>,
) -> Result<Option<String>, String> {
    let resolve = |name: &str| -> Result<String, String> {
        if config.profile.contains_key(name) {
            Ok(name.to_string())
        } else {
            let mut available: Vec<&str> = config.profile.keys().map(String::as_str).collect();
            available.sort_unstable();
            Err(format!(
                "未知 profile {name:?}（可用：{}）",
                if available.is_empty() {
                    "<无>".to_string()
                } else {
                    available.join(", ")
                }
            ))
        }
    };
    if let Some(name) = env.map(str::trim).filter(|name| !name.is_empty()) {
        return Ok(Some(resolve(name)?));
    }
    if let Some(name) = state.map(str::trim).filter(|name| !name.is_empty()) {
        return Ok(Some(resolve(name)?));
    }
    if let Some(name) = config
        .app
        .default_profile
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return Ok(Some(resolve(name)?));
    }
    Ok(config
        .profile
        .contains_key(DEFAULT_PROFILE)
        .then(|| DEFAULT_PROFILE.to_string()))
}

/// 按当前进程环境与状态文件解析活动 profile。
pub fn active_profile(
    config_path: &Path,
    config: &LauncherConfig,
) -> Result<Option<String>, String> {
    let state = fs::read_to_string(profile_state_path(config_path, config)).ok();
    // 新名 DESKTOP_PROFILE 优先，旧名 RSIOT_DESKTOP_PROFILE 兼容一个周期。
    let env = std::env::var("DESKTOP_PROFILE")
        .or_else(|_| std::env::var(PROFILE_ENV))
        .ok();
    active_profile_with(config, env.as_deref(), state.as_deref())
}

fn profile_config<'a>(
    config: &'a LauncherConfig,
    profile: Option<&str>,
) -> Option<&'a ProfileConfig> {
    profile.and_then(|name| config.profile.get(name))
}

/// 活动 profile 下跳过的服务 id 集合。
pub fn skipped_services(config: &LauncherConfig, profile: Option<&str>) -> BTreeSet<String> {
    profile_config(config, profile)
        .map(|profile| profile.skip.iter().cloned().collect())
        .unwrap_or_default()
}

/// 生效上游表：`[host.upstreams]` 叠加活动 profile 的 `upstreams` 覆盖。
pub fn effective_upstreams(
    config: &LauncherConfig,
    profile: Option<&str>,
) -> BTreeMap<String, String> {
    let mut map = config.host.upstreams.clone();
    if let Some(overrides) = profile_config(config, profile).map(|profile| &profile.upstreams) {
        for (name, base) in overrides {
            map.insert(name.clone(), base.clone());
        }
    }
    map
}

/// 生效的核心基址（兼容旧调用）：profile 覆盖 > `[host].rsiot_base` > 内置默认；
/// v2 配置回落 `upstreams["core"]`（含 profile 覆盖）。
pub fn effective_rsiot_base(config: &LauncherConfig, profile: Option<&str>) -> String {
    profile_config(config, profile)
        .and_then(|profile| {
            profile
                .rsiot_base
                .clone()
                .or_else(|| profile.upstreams.get("core").cloned())
        })
        .or_else(|| config.host.rsiot_base.clone())
        .or_else(|| {
            effective_upstreams(config, profile)
                .get("core")
                .cloned()
        })
        .unwrap_or_else(|| "http://127.0.0.1:21000".to_string())
}

/// `profile <name>` 切换报告。
#[derive(Debug, Clone, Serialize)]
pub struct ProfileSwitchReport {
    pub profile: String,
    pub skipped: Vec<String>,
    /// `host.toml` 的 `rsiot_base` 是否因 profile 变化被重写。
    pub host_rewritten: bool,
    /// 被重启的宿主实例（消费 `host.toml` 的服务）。
    pub restarted: Vec<String>,
}

/// 切换 profile（D6）：写状态文件 → 停掉新 profile 跳过且在跑的服务 → 停掉宿主 →
/// 按 profile 重写 `host.toml` → 若切换前有服务在跑则拉起新 profile 的核心链（宿主重启）。
pub fn switch_profile(config_path: &Path, name: &str) -> Result<ProfileSwitchReport, String> {
    let config = load_config(config_path)?;
    let Some(name) = active_profile_with(&config, Some(name), None)? else {
        return Err("profile 名称为空".into());
    };
    let before = system_status(config_path)?;
    let any_alive_before = before.iter().any(|item| item.alive);
    let skipped = skipped_services(&config, Some(&name));

    let state = profile_state_path(config_path, &config);
    if let Some(parent) = state.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建状态目录 {} 失败：{error}", parent.display()))?;
    }
    fs::write(&state, format!("{name}\n"))
        .map_err(|error| format!("写入 {} 失败：{error}", state.display()))?;

    // 新 profile 跳过、但此刻仍在运行的服务（如切 remote 时的本地核心）必须停掉
    let running_skipped: Vec<String> = before
        .iter()
        .filter(|item| item.alive && skipped.contains(&item.id))
        .map(|item| item.id.clone())
        .collect();
    if !running_skipped.is_empty() {
        stop_services(config_path, Some(&running_skipped), &mut |_| {})?;
    }
    // 宿主（消费 host.toml）需重启才能加载新的 rsiot_base
    let host_consumers: Vec<String> = config
        .services
        .iter()
        .filter(|service| service.args.iter().any(|arg| arg.contains("host.toml")))
        .map(|service| service.id.clone())
        .collect();
    let running_hosts: Vec<String> = before
        .iter()
        .filter(|item| item.alive && host_consumers.contains(&item.id))
        .map(|item| item.id.clone())
        .collect();
    if !running_hosts.is_empty() {
        stop_services(config_path, Some(&running_hosts), &mut |_| {})?;
    }
    // 按新 profile 重写 host.toml（rsiot_base 变化时才写）
    let host_rewritten = if config.app.first_run {
        first_run::ensure(config_path, &config)?.host_toml_rewritten
    } else {
        false
    };
    // 切换前有服务在跑 → 拉起新 profile 的核心链（已运行的报“已在运行”，宿主重启）
    let restarted = if any_alive_before {
        start_services(config_path, None, &mut |_| {})?;
        running_hosts
    } else {
        Vec::new()
    };
    Ok(ProfileSwitchReport {
        profile: name,
        skipped: skipped.into_iter().collect(),
        host_rewritten,
        restarted,
    })
}

/// 列出 catalog 模板（按名称排序）及引用实例。
pub fn catalog_list(config: &LauncherConfig) -> Vec<CatalogView> {
    config
        .catalog
        .iter()
        .map(|(name, entry)| CatalogView {
            name: name.clone(),
            enabled: entry.enabled,
            program: entry.program.clone(),
            used_by: config
                .services
                .iter()
                .filter(|service| service.template.as_deref() == Some(name.as_str()))
                .map(|service| service.id.clone())
                .collect(),
        })
        .collect()
}

/// ids become log file names and (for web entries) window labels, so they must
/// stay portable and must not be able to escape the package directory.
fn validate_id(kind: &str, id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 48 {
        return Err(format!("{kind} id 长度必须为 1..=48：{id:?}"));
    }
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(format!("{kind} id 只能包含字母、数字、`-`、`_`：{id:?}"));
    }
    Ok(())
}

pub fn validate_config(config: &LauncherConfig) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    for service in &config.services {
        validate_id("服务", &service.id)?;
        if !ids.insert(service.id.clone()) {
            return Err(format!("服务 id 重复：{}", service.id));
        }
        if service.program.trim().is_empty() {
            return Err(format!("服务 {} 的 program 不能为空", service.id));
        }
        if let Some(health) = &service.health {
            validate_health_spec(health)
                .map_err(|error| format!("服务 {} 的 health：{error}", service.id))?;
        }
        if service.start_timeout_ms == Some(0) || service.stop_timeout_ms == Some(0) {
            return Err(format!("服务 {} 的 timeout 必须大于 0", service.id));
        }
    }
    for service in &config.services {
        for dependency in &service.depends_on {
            if dependency == &service.id {
                return Err(format!("服务 {} 不能依赖自己", service.id));
            }
            if !ids.contains(dependency) {
                return Err(format!(
                    "服务 {} 依赖不存在的服务 {}",
                    service.id, dependency
                ));
            }
        }
    }
    let _ = topo_order(config)?;

    let mut hook_ids = BTreeSet::new();
    for hook in &config.hooks {
        validate_id("hook", &hook.id)?;
        if !hook_ids.insert(hook.id.clone()) {
            return Err(format!("hook id 重复：{}", hook.id));
        }
        if hook.program.trim().is_empty() {
            return Err(format!("hook {} 的 program 不能为空", hook.id));
        }
        if hook.timeout_ms == Some(0) {
            return Err(format!("hook {} 的 timeout_ms 必须大于 0", hook.id));
        }
    }

    for (name, profile) in &config.profile {
        validate_id("profile", name)?;
        if let Some(base) = profile
            .rsiot_base
            .as_deref()
            .filter(|b| !b.trim().is_empty())
        {
            validate_http_url(base)
                .map_err(|error| format!("profile {name} 的 rsiot_base：{error}"))?;
        }
        for id in &profile.skip {
            if !ids.contains(id) {
                return Err(format!("profile {name} 跳过不存在的服务 {id}"));
            }
        }
        for (upstream, base) in &profile.upstreams {
            if !config.host.upstreams.contains_key(upstream) {
                return Err(format!(
                    "profile {name} 的 upstreams 引用了未定义的 upstream {upstream:?}"
                ));
            }
            validate_http_url(base)
                .map_err(|error| format!("profile {name} 的 upstream {upstream}：{error}"))?;
        }
    }
    validate_host_config(config)?;
    if let Some(default) = config
        .app
        .default_profile
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        if !config.profile.contains_key(default) {
            let mut available: Vec<&str> = config.profile.keys().map(String::as_str).collect();
            available.sort();
            return Err(format!(
                "default_profile {default:?} 不存在（可用：{}）",
                available.join(", ")
            ));
        }
    }

    let mut web_ids = BTreeSet::new();
    let mut defaults = 0;
    for entry in &config.web_entries {
        validate_id("web entry", &entry.id)?;
        if entry.title.trim().is_empty() {
            return Err("web_entries[].title 不能为空".to_string());
        }
        if !web_ids.insert(entry.id.clone()) {
            return Err(format!("web entry id 重复：{}", entry.id));
        }
        if !entry.url.starts_with("http://") && !entry.url.starts_with("https://") {
            return Err(format!(
                "web entry {} 的 url 必须是 http:// 或 https:// 开头",
                entry.id
            ));
        }
        if let Some(service) = &entry.service {
            if !ids.contains(service) {
                return Err(format!(
                    "web entry {} 引用了不存在的服务 {}",
                    entry.id, service
                ));
            }
        }
        if entry.default {
            defaults += 1;
        }
    }
    if defaults > 1 {
        return Err("web_entries 最多只能有一个 default = true".to_string());
    }
    Ok(())
}

fn validate_mount_boundary(kind: &str, mount: &str) -> Result<(), String> {
    if mount.is_empty() || !mount.starts_with('/') {
        return Err(format!("host.{kind} 的 mount 必须以 / 开头：{mount:?}"));
    }
    if mount.len() > 1 && mount.ends_with('/') {
        return Err(format!("host.{kind} 的 mount 不能以 / 结尾：{mount:?}"));
    }
    if mount.starts_with("/__") {
        return Err(format!(
            "host.{kind} 的 mount 不能占用保留路径 /__：{mount:?}"
        ));
    }
    Ok(())
}

/// 宿主路由表校验（v2）：上游表、静态挂载、反代规则、API 命名空间、shell.dir。
fn validate_host_config(config: &LauncherConfig) -> Result<(), String> {
    let host = &config.host;
    for prefix in &host.api_prefixes {
        if !prefix.starts_with('/') {
            return Err(format!("host.api_prefixes 每项必须以 / 开头：{prefix:?}"));
        }
    }
    for (name, base) in &host.upstreams {
        validate_id("upstream", name)?;
        validate_http_url(base).map_err(|error| format!("host.upstreams.{name}：{error}"))?;
    }
    let mut static_mounts = BTreeSet::new();
    for entry in &host.static_mounts {
        validate_mount_boundary("static", &entry.mount)?;
        if entry.dir.trim().is_empty() {
            return Err(format!("host.static {} 的 dir 不能为空", entry.mount));
        }
        if entry.index.trim().is_empty() {
            return Err(format!("host.static {} 的 index 不能为空", entry.mount));
        }
        if !static_mounts.insert(entry.mount.clone()) {
            return Err(format!("host.static mount 重复：{}", entry.mount));
        }
    }
    for rule in &host.proxies {
        validate_mount_boundary("proxy", &rule.mount)?;
        if !host.upstreams.contains_key(&rule.upstream) {
            return Err(format!(
                "host.proxy {} 的 upstream {:?} 未在 [host.upstreams] 中定义",
                rule.mount, rule.upstream
            ));
        }
        match rule.match_kind {
            ProxyMatch::Exact => {
                let Some(target) = rule.target.as_deref() else {
                    return Err(format!(
                        "host.proxy {} 使用 match = \"exact\" 时必须有 target",
                        rule.mount
                    ));
                };
                if !target.starts_with('/') {
                    return Err(format!(
                        "host.proxy {} 的 target 必须以 / 开头：{target:?}",
                        rule.mount
                    ));
                }
                if rule.strip.is_some() || rule.add_prefix.is_some() {
                    return Err(format!(
                        "host.proxy {} 使用 match = \"exact\" 时不能同时设 strip/add_prefix",
                        rule.mount
                    ));
                }
            }
            ProxyMatch::Prefix => {
                if rule.target.is_some() {
                    return Err(format!(
                        "host.proxy {} 的 target 仅用于 match = \"exact\"",
                        rule.mount
                    ));
                }
                if let Some(strip) = rule.strip.as_deref() {
                    if !strip.starts_with('/') {
                        return Err(format!(
                            "host.proxy {} 的 strip 必须以 / 开头：{strip:?}",
                            rule.mount
                        ));
                    }
                    let boundary =
                        rule.mount == strip || rule.mount.starts_with(&format!("{strip}/"));
                    if !boundary {
                        return Err(format!(
                            "host.proxy {} 的 strip {strip:?} 不是 mount 的边界前缀",
                            rule.mount
                        ));
                    }
                }
                if let Some(add) = rule.add_prefix.as_deref() {
                    if !add.starts_with('/') || add.ends_with('/') {
                        return Err(format!(
                            "host.proxy {} 的 add_prefix 必须以 / 开头且不以 / 结尾：{add:?}",
                            rule.mount
                        ));
                    }
                }
            }
        }
    }
    if let Some(dir) = &config.shell.dir {
        if dir.trim().is_empty() {
            return Err("shell.dir 不能为空".to_string());
        }
    }
    Ok(())
}

fn validate_health_spec(spec: &str) -> Result<(), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("不能为空".to_string());
    }
    if spec.starts_with("https://") {
        return Err("只支持 tcp:// 或 http://（HTTPS 请交给上一层反向代理）".to_string());
    }
    if let Some(rest) = spec.strip_prefix("http://") {
        let host = rest.split('/').next().unwrap_or("");
        if host.is_empty() {
            return Err("http host 为空".to_string());
        }
        return Ok(());
    }
    let addr = spec.strip_prefix("tcp://").unwrap_or(spec);
    if !addr.contains(':') {
        return Err("TCP 地址必须包含端口，例如 tcp://127.0.0.1:18080".to_string());
    }
    Ok(())
}

/// 仅接受绝对的 http(s) URL（profile 的 rsiot_base 必须能被宿主直接反代）。
fn validate_http_url(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(format!("必须是 http:// 或 https:// 开头，得到 {raw:?}"));
    }
    let (_, rest) = trimmed.split_once("://").expect("scheme checked");
    let host = rest.split(['/', '?']).next().unwrap_or("");
    if host.is_empty() {
        return Err(format!("缺少主机名：{raw:?}"));
    }
    Ok(())
}

/// Resolves the configuration file.
///
/// `prefer_cwd` selects the CLI convention (`./console.toml` first) or the GUI
/// convention (the directory containing the executable first). Without this
/// split, `bin/rsiotctl` would silently operate on the package config no
/// matter which directory the user ran it from.
pub fn resolve_config_path(explicit: Option<&Path>, prefer_cwd: bool) -> Result<PathBuf, String> {
    const NAMES: [&str; 2] = ["console.toml", "rsiot-desktop.toml"];

    if let Some(path) = explicit {
        return absolute_existing(path);
    }
    // 新名 DESKTOP_CONSOLE_CONFIG 优先，旧名 RSIOT_DESKTOP_CONFIG 兼容一个周期。
    let from_env = ["DESKTOP_CONSOLE_CONFIG", "RSIOT_DESKTOP_CONFIG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok())
        .filter(|value| !value.trim().is_empty());
    if let Some(value) = from_env {
        return absolute_existing(Path::new(value.trim()));
    }
    if prefer_cwd {
        if let Ok(cwd) = std::env::current_dir() {
            for name in NAMES {
                let candidate = cwd.join(name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    let exe = std::env::current_exe().map_err(|error| format!("无法获取当前 exe 路径：{error}"))?;
    let mut dir = exe.parent().map(Path::to_path_buf);
    for _ in 0..3 {
        let Some(current) = dir else { break };
        for name in NAMES {
            let candidate = current.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    Err(
        "未找到 console.toml（放在当前目录或 exe 同目录/上级目录，或设置 DESKTOP_CONSOLE_CONFIG）"
            .to_string(),
    )
}

fn absolute_existing(path: &Path) -> Result<PathBuf, String> {
    if !path.is_file() {
        return Err(format!("配置文件不存在：{}", path.display()));
    }
    path.canonicalize()
        .map_err(|error| format!("解析配置文件路径 {} 失败：{error}", path.display()))
}

pub(crate) fn config_dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_relative(base: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

fn state_dir(config_path: &Path, config: &LauncherConfig) -> PathBuf {
    paths::state_dir(config_path, config)
}

fn log_dir(config_path: &Path, config: &LauncherConfig) -> PathBuf {
    paths::log_dir(config_path, config)
}

fn state_path(config_path: &Path, config: &LauncherConfig) -> PathBuf {
    state_dir(config_path, config).join("state.json")
}

fn service_log_path(
    config_path: &Path,
    config: &LauncherConfig,
    service: &ServiceConfig,
) -> PathBuf {
    match &service.log {
        Some(value) if !value.trim().is_empty() => {
            resolve_relative(&config_dir(config_path), value)
        }
        _ => log_dir(config_path, config).join(format!("{}.log", service.id)),
    }
}

fn service_cwd(config_path: &Path, service: &ServiceConfig) -> PathBuf {
    match &service.cwd {
        Some(value) if !value.trim().is_empty() => {
            resolve_relative(&config_dir(config_path), value)
        }
        _ => config_dir(config_path),
    }
}

fn service_program(config_path: &Path, service: &ServiceConfig) -> PathBuf {
    resolve_program(config_path, &service.program)
}

/// 程序解析（服务与钩子共用）：路径形态相对配置目录；裸名先查配置目录（含跨平台
/// `.exe` 互补），否则交给 PATH。
pub(crate) fn resolve_program(config_path: &Path, raw: &str) -> PathBuf {
    let raw = raw.trim();
    let looks_like_path = raw.starts_with('.')
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.contains('/')
        || raw.contains('\\');
    if !looks_like_path {
        // 裸程序名（便携包把 webapp-host.exe 放在 console.toml 同目录）：先找包根同名文件，
        // 再按平台互补扩展名（Linux 配置写 `x.exe` 而磁盘是 `x`；Windows 反之），
        // 都没有才交给 PATH 解析。
        let base = config_dir(config_path);
        let local = base.join(raw);
        if local.is_file() {
            return local;
        }
        #[cfg(not(windows))]
        if let Some(stem) = raw.strip_suffix(".exe") {
            let plain = base.join(stem);
            if plain.is_file() {
                return plain;
            }
        }
        #[cfg(windows)]
        if local.extension().is_none() {
            let with_exe = local.with_extension("exe");
            if with_exe.is_file() {
                return with_exe;
            }
        }
        return PathBuf::from(raw);
    }
    let resolved = resolve_relative(&config_dir(config_path), raw);
    // Windows: a config shared with Linux may name `bin/simulator` while the
    // shipped image is `bin\simulator.exe`. Prefer the file that exists so the
    // same console.toml works on both platforms.
    #[cfg(windows)]
    {
        if resolved.extension().is_none() && !resolved.is_file() {
            let with_exe = resolved.with_extension("exe");
            if with_exe.is_file() {
                return with_exe;
            }
        }
    }
    // The mirror case: the packaged config names `webapp-host.exe` while a
    // Linux/macOS image ships as `webapp-host`. Strip the suffix only when the
    // suffixed file is absent and the plain one exists.
    #[cfg(not(windows))]
    {
        if !resolved.is_file()
            && resolved
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            let plain = resolved.with_extension("");
            if plain.is_file() {
                return plain;
            }
        }
    }
    resolved
}

/// 是否「常驻控制台」服务：program 的文件名以 `webapp-host` 起头（`.exe` 由 file_stem 去掉，
/// 同一份 console.toml 两端可用）。
///
/// 方案 2（2026-12-29 用户裁决）：外壳页正是 webapp-host 用 HTTP 提供的，宿主一停页面即成僵尸
/// ——每个按钮都 connection refused，用户「既不能启动也不能停止」（真机事故见复盘 §九）。
/// 所以宿主是常驻控制台：不进服务列表、不参与「停止全部」。要全部停止只有两条路：
/// 关窗（`[app] close_behavior = "stop"`，壳按拓扑逆序停完再 exit）或 CLI `rsiotctl stop`。
pub fn is_resident(service: &ServiceConfig) -> bool {
    service.resident.unwrap_or_else(|| {
        Path::new(service.program.trim())
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.starts_with("webapp-host"))
    })
}

/// profile 切换时是否需要重启该服务（它消费随 profile 变化的配置，如宿主的上游覆盖）。
/// 显式 `reload_on_profile` 优先；未声明时回落旧启发式（args 含 `host.toml`）。
pub fn reloads_on_profile(service: &ServiceConfig) -> bool {
    service
        .reload_on_profile
        .unwrap_or_else(|| service.args.iter().any(|arg| arg.contains("host.toml")))
}

/// 「完全退出」信号文件（`<state_dir>/exit.requested`）。
///
/// 外壳页是远程页，不能 invoke 自定义命令（复盘 §九/§十），所以面板「完全退出」按钮走：
/// 按钮 → 宿主 `POST /__ctl/exit` 写本标记 → 壳后台线程每 500ms 看一眼 → 删标记并走与关窗全停
/// **同一条** `stop_services(None)` + exit 路径（含编排锁争用重试）。用文件而不是内存标志：
/// 宿主写完意图就死也不丢；壳启动时先清一次，避免上次没消费掉的陈旧标记让本次一开即退。
pub fn exit_request_path(config_path: &Path) -> Result<PathBuf, String> {
    let config = load_config(config_path)?;
    Ok(state_dir(config_path, &config).join("exit.requested"))
}

/// 宿主侧：写「完全退出」标记（幂等；内容写 PID 只为排障）。
pub fn request_exit(config_path: &Path) -> Result<(), String> {
    let path = exit_request_path(config_path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建状态目录 {} 失败：{error}", parent.display()))?;
    }
    fs::write(&path, format!("{}\n", std::process::id()))
        .map_err(|error| format!("写入退出标记 {} 失败：{error}", path.display()))
}

fn service_name(service: &ServiceConfig) -> String {
    service
        .name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| service.id.clone())
}

fn load_state(path: &Path) -> StateFile {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Drops entries whose recorded PID no longer belongs to the configured
/// program. Returns true when anything was removed.
fn prune_dead_services(state: &mut StateFile) -> bool {
    let before = state.services.len();
    state.services.retain(|_, entry| process_alive(entry));
    state.services.len() != before
}

/// True while another operation owns the orchestration lock (or this process
/// does). `system_status` is read-only apart from pruning dead entries, and it
/// must not rewrite `state.json` while a start/stop is updating it.
fn orchestration_in_progress(config_path: &Path, config: &LauncherConfig) -> bool {
    let path = state_dir(config_path, config).join("orchestrator.lock");
    let Some(owner) = fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
    else {
        return false;
    };
    owner == std::process::id() || pid_alive(owner)
}

fn save_state(path: &Path, state: &StateFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建状态目录 {} 失败：{error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
    // Write-then-rename: a crash in the middle of a plain `fs::write` leaves a
    // truncated state file, `load_state` then silently falls back to "nothing
    // is running", and the next start spawns a second copy of every service.
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, text)
        .map_err(|error| format!("写入状态文件 {} 失败：{error}", temp.display()))?;
    fs::rename(&temp, path)
        .map_err(|error| format!("替换状态文件 {} 失败：{error}", path.display()))
}

/// Cross-process mutual exclusion for start/stop.
///
/// The Tauri shell has an in-process guard, but `rsiotctl` can be invoked
/// from two terminals at once. Two concurrent starts used to spawn two copies
/// of every service, and `stop` could only reap the copy recorded last.
pub struct OrchestratorLock {
    path: PathBuf,
}

impl OrchestratorLock {
    pub fn acquire(config_path: &Path, config: &LauncherConfig) -> Result<Self, String> {
        let dir = state_dir(config_path, config);
        fs::create_dir_all(&dir)
            .map_err(|error| format!("创建状态目录 {} 失败：{error}", dir.display()))?;
        let path = dir.join("orchestrator.lock");
        let me = std::process::id();
        for _ in 0..3 {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let _ = writeln!(file, "{me}");
                    return Ok(Self { path });
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    let owner = fs::read_to_string(&path)
                        .ok()
                        .and_then(|text| text.trim().parse::<u32>().ok());
                    match owner {
                        Some(pid) if pid != me && pid_alive(pid) => {
                            return Err(format!(
                                "另一个编排器正在运行（PID {pid}），请等它结束或用 --config 指定另一份配置"
                            ));
                        }
                        _ => match reclaim_stale_lock(&dir, &path, me) {
                            // 已回收（或别的进程先一步回收了）：重试 create_new
                            Ok(true) | Err(_) => {}
                            // 改名后复核发现是**活锁**（别的进程刚建好的）：已原样还回去，按「忙」处理
                            Ok(false) => {
                                return Err(
                                    "另一个编排器正在运行，请等它结束或用 --config 指定另一份配置"
                                        .to_string(),
                                );
                            }
                        },
                    }
                }
                Err(error) => {
                    return Err(format!("获取编排锁 {} 失败：{error}", path.display()));
                }
            }
        }
        Err(format!("获取编排锁 {} 失败：重试次数用尽", path.display()))
    }
}

/// 回收陈旧锁：把 `path` 改名到 `stale`，**再复核被改名的文件**。
///
/// 2026-12-29 审查发现的竞态：在「读到死 PID」与「rename」之间，另一个进程可能已经回收了旧锁
/// 并建好了**自己的活锁**；这时被我们改名的正是那把活锁——旧实现直接删掉，双方都以为自己持锁，
/// 后果就是两份服务树 + `stop` 只认最后一次写入的 PID。所以改名后必须重读：若记录的是一个活着的、
/// 不是自己的 PID，就把文件**原样改名回去**并报告「不是陈旧锁」。
///
/// 返回 `Ok(true)` = 确系陈旧锁、已清掉，可重试 `create_new`；`Ok(false)` = 实为活锁、已还原，
/// 调用方按「忙」处理；`Err` = 改名失败（别人先一步回收了），直接重试 `create_new` 即可。
fn reclaim_stale_lock(dir: &Path, path: &Path, me: u32) -> Result<bool, String> {
    let stale = dir.join(format!("orchestrator.lock.stale.{}-{me}", now_secs()));
    fs::rename(path, &stale).map_err(|error| format!("改名陈旧锁失败：{error}"))?;
    let stolen_live = fs::read_to_string(&stale)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .is_some_and(|pid| pid != me && pid_alive(pid));
    if stolen_live {
        let _ = fs::rename(&stale, path);
        return Ok(false);
    }
    let _ = fs::remove_file(&stale);
    Ok(true)
}

impl Drop for OrchestratorLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn topo_order(config: &LauncherConfig) -> Result<Vec<ServiceConfig>, String> {
    let by_id: BTreeMap<&str, &ServiceConfig> = config
        .services
        .iter()
        .map(|service| (service.id.as_str(), service))
        .collect();
    let mut marks: BTreeMap<&str, u8> = BTreeMap::new();
    let mut order = Vec::with_capacity(config.services.len());

    fn visit<'a>(
        id: &'a str,
        by_id: &BTreeMap<&'a str, &'a ServiceConfig>,
        marks: &mut BTreeMap<&'a str, u8>,
        order: &mut Vec<ServiceConfig>,
    ) -> Result<(), String> {
        match marks.get(id).copied().unwrap_or(0) {
            2 => return Ok(()),
            1 => return Err(format!("服务依赖存在环：{id}")),
            _ => {}
        }
        marks.insert(id, 1);
        let service = by_id
            .get(id)
            .ok_or_else(|| format!("依赖不存在的服务 {id}"))?;
        for dependency in &service.depends_on {
            visit(dependency.as_str(), by_id, marks, order)?;
        }
        marks.insert(id, 2);
        order.push((*service).clone());
        Ok(())
    }

    for service in &config.services {
        visit(service.id.as_str(), &by_id, &mut marks, &mut order)?;
    }
    Ok(order)
}

/// A single process read.
///
/// `System::new_all()` enumerates every process on the machine; the
/// orchestrator polls liveness every 180 ms during startup and every 5 s from
/// the UI, so it refreshes exactly one PID instead.
struct ProcessSnapshot {
    exe: Option<PathBuf>,
    cmd: Vec<OsString>,
}

fn process_snapshot(pid: u32) -> Option<ProcessSnapshot> {
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::new()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet),
    );
    let process = system.process(pid)?;
    if matches!(
        process.status(),
        sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead
    ) {
        return None;
    }
    Some(ProcessSnapshot {
        exe: process.exe().map(Path::to_path_buf),
        cmd: process.cmd().to_vec(),
    })
}

/// Normalises a path for comparison: separators, the Linux `(deleted)` suffix
/// of a replaced binary, and case on Windows.
fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let raw = raw
        .strip_suffix(" (deleted)")
        .unwrap_or(raw.as_str())
        .to_string();
    #[cfg(windows)]
    {
        raw.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    normalize_path(left) == normalize_path(right)
}

/// PID ownership check.
///
/// Path comparison comes first: the state file stores the absolute program
/// path and the process image must agree with it. Comparing only the image
/// name would let a recycled PID that happens to run another copy of the same
/// binary be killed by mistake.
fn process_matches(snapshot: &ProcessSnapshot, state: &ServiceState) -> bool {
    let expected = Path::new(&state.program);
    if expected.as_os_str().is_empty() {
        return false;
    }
    if let Some(exe) = &snapshot.exe {
        if same_path(exe, expected) {
            return true;
        }
    }
    if snapshot
        .cmd
        .iter()
        .any(|arg| same_path(Path::new(arg), expected))
    {
        return true;
    }
    // A bare program name (no path separator) cannot be compared by path, so
    // the image name is the only signal left.
    if expected.components().count() == 1 {
        let name = expected.to_string_lossy();
        return snapshot
            .exe
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|value| value.to_str())
            .is_some_and(|actual| name_matches(actual, &name));
    }
    false
}

/// Compares a process image name with the configured program name.
///
/// A shared `console.toml` names `bin/simulator`; on Windows the running image
/// is `simulator.exe`. Comparing the stem keeps PID ownership detection working
/// on both platforms without duplicating the config.
fn name_matches(actual: &str, expected: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    if actual.eq_ignore_ascii_case(expected) {
        return true;
    }
    let actual_path = Path::new(actual);
    let expected_path = Path::new(expected);
    match (
        actual_path.extension().and_then(|value| value.to_str()),
        expected_path.extension(),
    ) {
        (Some(extension), None) if extension.eq_ignore_ascii_case("exe") => actual_path
            .file_stem()
            .and_then(|value| value.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case(expected)),
        _ => false,
    }
}

fn process_alive(state: &ServiceState) -> bool {
    process_snapshot(state.pid).is_some_and(|snapshot| process_matches(&snapshot, state))
}

fn pid_alive(pid: u32) -> bool {
    process_snapshot(pid).is_some()
}

fn connect_addr(host_port: &str, timeout: Duration) -> Result<TcpStream, String> {
    let mut last = format!("无法解析地址 {host_port}");
    for addr in host_port
        .to_socket_addrs()
        .map_err(|error| format!("解析 {host_port} 失败：{error}"))?
    {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = format!("连接 {addr} 失败：{error}"),
        }
    }
    Err(last)
}

pub fn check_health(spec: &str) -> bool {
    let spec = spec.trim();
    if spec.is_empty() {
        return true;
    }
    if let Some(rest) = spec.strip_prefix("http://") {
        let (host, path) = match rest.split_once('/') {
            Some((host, path)) => (host, format!("/{path}")),
            None => (rest, "/".to_string()),
        };
        let host = if host.contains(':') {
            host.to_string()
        } else {
            format!("{host}:80")
        };
        let Ok(mut stream) = connect_addr(&host, Duration::from_millis(700)) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(700)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(700)));
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nUser-Agent: rsiot-desktop-health\r\n\r\n"
        );
        if stream.write_all(request.as_bytes()).is_err() {
            return false;
        }
        // The status line can arrive split across TCP segments; a single read
        // of 64 bytes would occasionally see a partial line and report a
        // healthy service as down.
        let mut buf = Vec::with_capacity(256);
        let mut chunk = [0u8; 256];
        let deadline = Instant::now() + Duration::from_millis(700);
        loop {
            if buf.windows(2).any(|window| window == b"\r\n") || Instant::now() > deadline {
                break;
            }
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(size) => buf.extend_from_slice(&chunk[..size]),
            }
        }
        let head = String::from_utf8_lossy(&buf);
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(0);
        return (200..400).contains(&status);
    }
    let addr = spec.strip_prefix("tcp://").unwrap_or(spec);
    connect_addr(addr, Duration::from_millis(500)).is_ok()
}

fn log_tail(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(metadata) = file.metadata() else {
        return Vec::new();
    };
    if metadata.len() > 32 * 1024 {
        let _ = file.seek(SeekFrom::End(-(32 * 1024)));
    }
    // Read bytes and decode lossily: seeking to a fixed offset can land in the
    // middle of a multi-byte character, and `read_to_string` then fails and
    // leaves the buffer empty — exactly when a large CJK log needs reading.
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .rev()
        .take(max_lines)
        .rev()
        .map(|line| line.to_string())
        .collect()
}

/// Appends the last log lines to a startup failure so "port already in use"
/// and similar causes are visible without hunting for the log file.
fn failure_with_log(log: &Path, reason: String) -> String {
    let tail = log_tail(log, 6);
    if tail.is_empty() {
        reason
    } else {
        format!(
            "{reason}\n最近日志（{}）：\n{}",
            log.display(),
            tail.join("\n")
        )
    }
}

fn emit(progress: &mut dyn FnMut(Progress), step: &str, message: impl Into<String>, ready: bool) {
    progress(Progress {
        step: step.to_string(),
        message: message.into(),
        ready,
    });
}

fn start_one(
    config_path: &Path,
    config: &LauncherConfig,
    service: &ServiceConfig,
    state_path: &Path,
    state: &mut StateFile,
    data_dir: Option<&Path>,
) -> Result<u32, String> {
    if let Some(existing) = state.services.get(&service.id) {
        if process_alive(existing) {
            return Ok(existing.pid);
        }
    }
    let program = service_program(config_path, service);
    let cwd = service_cwd(config_path, service);
    let log = service_log_path(config_path, config, service);
    if let Some(parent) = log.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建日志目录 {} 失败：{error}", parent.display()))?;
    }
    let stdout = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|error| format!("打开日志 {} 失败：{error}", log.display()))?;
    let stderr = stdout
        .try_clone()
        .map_err(|error| format!("复制日志句柄失败：{error}"))?;

    let args: Vec<String> = match data_dir {
        Some(dir) => service
            .args
            .iter()
            .map(|value| first_run::expand_placeholders(value, dir))
            .collect(),
        None => service.args.clone(),
    };
    let envs: BTreeMap<String, String> = service
        .env
        .iter()
        .map(|(key, value)| {
            let value = data_dir
                .map(|dir| first_run::expand_placeholders(value, dir))
                .unwrap_or_else(|| value.clone());
            (
                key.clone(),
                first_run::expand_config_path_placeholder(&value, config_path),
            )
        })
        .collect();
    let mut command = Command::new(&program);
    command
        .args(&args)
        .current_dir(&cwd)
        .envs(&envs)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    // Probe writability before spawning: a read-only package must fail before
    // the service starts, not after it is already running and untracked.
    if let Some(parent) = state_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建状态目录 {} 失败：{error}", parent.display()))?;
        let probe = parent.join(".write-probe");
        fs::write(&probe, b"ok")
            .map_err(|error| format!("状态目录 {} 不可写：{error}", parent.display()))?;
        let _ = fs::remove_file(&probe);
    }

    let mut child = command.spawn().map_err(|error| {
        format!(
            "启动 {} 失败（{}）：{error}",
            service_name(service),
            program.display()
        )
    })?;
    let pid = child.id();
    state.services.insert(
        service.id.clone(),
        ServiceState {
            pid,
            program: program.to_string_lossy().to_string(),
            started_at: now_secs(),
        },
    );
    // Persist before handing the child to the reaper thread. If this write
    // fails, the process is killed and reaped inline; otherwise it would keep
    // running while `status` reports it as stopped.
    if let Err(error) = save_state(state_path, state) {
        let _ = child.kill();
        let _ = child.wait();
        state.services.remove(&service.id);
        return Err(error);
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    let timeout = Duration::from_millis(service.start_timeout_ms.unwrap_or(30_000));
    match wait_healthy(service, pid, &log, timeout) {
        Ok(()) => Ok(pid),
        Err(error) => {
            if !pid_alive(pid) {
                state.services.remove(&service.id);
                let _ = save_state(state_path, state);
            }
            Err(error)
        }
    }
}

#[cfg(windows)]
fn taskkill_path() -> PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(root).join("System32").join("taskkill.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("taskkill.exe")
}

#[cfg(windows)]
fn run_taskkill(pid: u32, tree: bool) -> bool {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(taskkill_path());
    command
        .arg("/PID")
        .arg(pid.to_string())
        .arg("/F")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    if tree {
        command.arg("/T");
    }
    command
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn terminate_process_direct(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let terminated = unsafe { TerminateProcess(handle, 1) != 0 };
    unsafe {
        CloseHandle(handle);
    }
    terminated
}

/// 终止整棵进程树（钩子超时用）：Windows `taskkill /T /F`（回退直接 kill）；Unix 先 TERM。
pub(crate) fn kill_pid_tree(pid: u32) {
    #[cfg(windows)]
    {
        if !run_taskkill(pid, true) {
            let _ = run_taskkill(pid, false);
            let _ = terminate_process_direct(pid);
        }
    }
    #[cfg(not(windows))]
    {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
            true,
            ProcessRefreshKind::new(),
        );
        if let Some(process) = system.process(Pid::from_u32(pid)) {
            let _ = process.kill_with(Signal::Term);
        }
    }
}

fn wait_healthy(
    service: &ServiceConfig,
    pid: u32,
    log: &Path,
    timeout: Duration,
) -> Result<(), String> {
    let Some(health) = &service.health else {
        std::thread::sleep(Duration::from_millis(150));
        if !pid_alive(pid) {
            return Err(failure_with_log(
                log,
                format!(
                    "{} 启动后提前退出（端口被占用时会在这里出现）",
                    service_name(service)
                ),
            ));
        }
        return Ok(());
    };
    let deadline = Instant::now() + timeout;
    loop {
        if check_health(health) {
            return Ok(());
        }
        if !pid_alive(pid) {
            return Err(format!(
                "{} 启动后提前退出（日志：{}）",
                service_name(service),
                log.display()
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{} 健康检查超时（{}，{} ms）；进程仍在运行，请看日志 {}",
                service_name(service),
                health,
                timeout.as_millis(),
                log.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(180));
    }
}

/// 核心链集合：`required` 未显式设为 false 的服务（可选程序不随 `start` 拉起，D14）。
fn required_ids(config: &LauncherConfig) -> BTreeSet<String> {
    config
        .services
        .iter()
        .filter(|service| service.required != Some(false))
        .map(|service| service.id.clone())
        .collect()
}

fn selected_ids(
    config: &LauncherConfig,
    requested: Option<&[String]>,
    with_dependencies: bool,
) -> Result<BTreeSet<String>, String> {
    let mut selected = BTreeSet::new();
    let Some(requested) = requested else {
        selected.extend(config.services.iter().map(|service| service.id.clone()));
        return Ok(selected);
    };
    if requested.is_empty() {
        selected.extend(config.services.iter().map(|service| service.id.clone()));
        return Ok(selected);
    }
    let by_id: BTreeMap<&str, &ServiceConfig> = config
        .services
        .iter()
        .map(|service| (service.id.as_str(), service))
        .collect();
    let mut stack: Vec<String> = Vec::new();
    for id in requested {
        if !by_id.contains_key(id.as_str()) {
            return Err(format!("未知服务 id：{id}"));
        }
        stack.push(id.clone());
    }
    while let Some(id) = stack.pop() {
        if !selected.insert(id.clone()) {
            continue;
        }
        if with_dependencies {
            if let Some(service) = by_id.get(id.as_str()) {
                stack.extend(service.depends_on.iter().cloned());
            }
        }
    }
    Ok(selected)
}

pub fn start_services(
    config_path: &Path,
    requested: Option<&[String]>,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let config = load_config(config_path)?;
    let _lock = OrchestratorLock::acquire(config_path, &config)?;
    let profile = active_profile(config_path, &config)?;
    let skipped = skipped_services(&config, profile.as_deref());
    let profile_label = profile.clone().unwrap_or_else(|| "<default>".to_string());
    // 未点名 id 时只起核心链（required != false）；可选程序须显式 `start <id>`（D14）。
    // 当前 profile 的 skip 服务一律不启动；显式点名 → 明确报错（D6）。
    let selected: BTreeSet<String> = match requested {
        None => required_ids(&config)
            .difference(&skipped)
            .cloned()
            .collect(),
        Some(ids) => {
            for id in ids {
                if skipped.contains(id) {
                    return Err(format!(
                        "服务 {id} 在当前 profile {profile_label} 下已跳过（skip）"
                    ));
                }
            }
            selected_ids(&config, Some(ids), true)?
                .difference(&skipped)
                .cloned()
                .collect()
        }
    };
    // 首启生成（T2）：核心/宿主配置与凭据幂等落盘，并把 `{data_dir}` 展开进服务参数。
    let data_dir = if config.app.first_run {
        let outcome = first_run::ensure(config_path, &config)?;
        let mut message = if outcome.created.any() {
            format!("首启配置已生成：{}", outcome.data_dir.display())
        } else {
            format!("首启配置就绪：{}", outcome.data_dir.display())
        };
        if outcome.host_toml_rewritten {
            message.push_str(&format!("（host.toml 已按 profile {profile_label} 重写）"));
        }
        emit(progress, "init", message, false);
        Some(outcome.data_dir)
    } else if paths::needs_data_dir(config_path, &config) {
        // 通用形态：有钩子或 `{data_dir}` 占位符时解析并创建数据目录（惰性，不强制写用户目录）。
        let dir = paths::data_dir(config_path, &config)?;
        fs::create_dir_all(&dir)
            .map_err(|error| format!("创建数据目录 {} 失败：{error}", dir.display()))?;
        Some(dir)
    } else {
        None
    };
    // 外部钩子：pre_start（required 失败 → 不启动任何服务）。
    hooks::run_stage(
        config_path,
        &config,
        hooks::HookStage::PreStart,
        data_dir.as_deref(),
        progress,
    )?;
    let order = topo_order(&config)?;
    let state_path = state_path(config_path, &config);
    let mut state = load_state(&state_path);
    // A crashed service leaves its PID in state.json; clear those before
    // deciding whether anything needs to be started.
    if prune_dead_services(&mut state) {
        save_state(&state_path, &state)?;
    }
    for service in order {
        if !selected.contains(&service.id) {
            continue;
        }
        if let Some(existing) = state.services.get(&service.id).cloned() {
            if process_alive(&existing) {
                if let Some(health) = &service.health {
                    if !check_health(health) {
                        emit(
                            progress,
                            "starting",
                            format!("等待 {} 健康检查 {}…", service_name(&service), health),
                            false,
                        );
                        let log = service_log_path(config_path, &config, &service);
                        let timeout =
                            Duration::from_millis(service.start_timeout_ms.unwrap_or(30_000));
                        wait_healthy(&service, existing.pid, &log, timeout)?;
                    }
                }
                emit(
                    progress,
                    "ready",
                    format!(
                        "{} 已在运行（PID {}）",
                        service_name(&service),
                        existing.pid
                    ),
                    true,
                );
                continue;
            }
        }
        emit(
            progress,
            "starting",
            format!("启动 {}…", service_name(&service)),
            false,
        );
        let pid = start_one(
            config_path,
            &config,
            &service,
            &state_path,
            &mut state,
            data_dir.as_deref(),
        )?;
        emit(
            progress,
            "ready",
            format!("{} 已就绪（PID {pid}）", service_name(&service)),
            true,
        );
    }
    // 首启随机 admin 口令落到核心（T2）：核心首启只认 admin/admin，这里在核心 ready 后
    // 用默认口令换成本地生成的随机口令。幂等、非致命：失败只告警（doctor 可见，可重试）。
    if let Some(data_dir) = &data_dir {
        let base = effective_rsiot_base(&config, profile.as_deref());
        if !first_run::is_loopback_base(&base) {
            // 远端核心的凭据不属于本机首启；只对回环核心做口令轮换。
            emit(
                progress,
                "init",
                format!("当前 profile {profile_label} 指向远端核心 {base}：跳过首启口令轮换"),
                false,
            );
        } else if let Some(password) = config.app.admin_password.as_deref() {
            // 演示形态：固定 admin/admin（不生成随机口令）。非致命：失败只告警。
            match first_run::ensure_fixed_admin_password(&base, data_dir, "admin", password) {
                Ok(outcome) => emit(progress, "init", outcome.describe(), false),
                Err(error) => emit(
                    progress,
                    "init",
                    format!("管理员口令校验未完成（非致命）：{error}"),
                    false,
                ),
            }
        } else {
            match first_run::ensure_admin_rotated(data_dir, &base) {
                Ok(None) => {}
                Ok(Some(outcome)) => emit(progress, "init", outcome.describe(), false),
                Err(error) => emit(
                    progress,
                    "init",
                    format!(
                        "管理员口令轮换未完成（非致命）：{error}；核心就绪后可运行 rsiotctl secure-admin 重试"
                    ),
                    false,
                ),
            }
        }
    }
    // 演示工程播种（D-DEMO）：包内 seed/*/manifest.json → 回环核心（在口令就位之后）。
    // 远端核心不播（远端有它自己的工程；且本机凭据对远端无意义）。
    // 只补缺不覆盖。失败处置由 [app] seed_required 决定：缺省只告警（通用编排形态无种子，
    // 不该因此起不来）；演示便携包设 true → 以 Err 收尾，让引导页/CLI 显式报错，
    // 而不是放行进一个「页面能开但取不到数」的空工程（2026-12-29 实测的一类根因）。
    if let Some(data_dir) = &data_dir {
        let base = effective_rsiot_base(&config, profile.as_deref());
        if first_run::is_loopback_base(&base) {
            seed_demo_projects(
                config_path,
                &config,
                data_dir,
                &base,
                config.app.seed_required.unwrap_or(false),
                progress,
            )?;
        }
    }
    // 外部钩子：post_start（服务全部就绪后；required 失败 → Err，已启动的服务保持运行）。
    hooks::run_stage(
        config_path,
        &config,
        hooks::HookStage::PostStart,
        data_dir.as_deref(),
        progress,
    )?;
    Ok(())
}

/// 演示工程播种用的核心凭据：固定口令模式直接用 `[app] admin_password`；
/// 随机口令模式取 credentials.json（见 [`first_run::seed_credentials`]）。
pub fn demo_credentials(
    config: &LauncherConfig,
    data_dir: &Path,
) -> Result<Option<(String, String)>, String> {
    if let Some(password) = config.app.admin_password.as_deref() {
        return Ok(Some(("admin".to_string(), password.to_string())));
    }
    first_run::seed_credentials(data_dir)
}

/// 对 `seed/*/manifest.json` 逐个播种（`start` 自动路径）。
///
/// `required = false`（缺省）：任何失败只发一行告警进度并返回 Ok —— 与旧行为一致。
/// `required = true`：装载失败 / 凭据不可用 / 播种未完成都汇总成 Err 返回，由调用方
/// （`start_services`）以失败收尾。凭据不可用与「无种子」都算失败：演示包要么完整可用，
/// 要么明确报错，不能静默进空工程。
fn seed_demo_projects(
    config_path: &Path,
    config: &LauncherConfig,
    data_dir: &Path,
    base: &str,
    required: bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let seeds = provision::seed_dirs(config_path);
    if seeds.is_empty() {
        return if required {
            Err("演示工程播种失败：包内未发现种子（seed/*/manifest.json）".to_string())
        } else {
            Ok(())
        };
    }
    let credentials = match demo_credentials(config, data_dir) {
        Ok(Some(credentials)) => credentials,
        Ok(None) => {
            let message = "无可用核心凭据（credentials.json 已删或口令已手改）；可设 RSIOT_DEMO_PASS 后运行 rsiotctl demo";
            emit(
                progress,
                "demo",
                if required {
                    format!("演示工程播种失败：{message}")
                } else {
                    format!("跳过演示工程播种：{message}")
                },
                false,
            );
            return if required {
                Err(message.to_string())
            } else {
                Ok(())
            };
        }
        Err(error) => {
            emit(
                progress,
                "demo",
                format!("跳过演示工程播种（读取凭据失败）：{error}"),
                false,
            );
            return if required {
                Err(format!("读取核心凭据失败：{error}"))
            } else {
                Ok(())
            };
        }
    };
    let (username, password) = credentials;
    let mut failures: Vec<String> = Vec::new();
    for dir in seeds {
        let seed = match provision::load_seed(&dir) {
            Ok(seed) => seed,
            Err(error) => {
                failures.push(format!("{} 装载失败：{error}", dir.display()));
                emit(
                    progress,
                    "demo",
                    format!("演示工程 {} 装载失败：{error}", dir.display()),
                    false,
                );
                continue;
            }
        };
        let name = seed.manifest.name.clone();
        let mut forward = |line: String| emit(progress, "demo", format!("{name}：{line}"), false);
        match provision::provision(base, &username, &password, &seed, &mut forward) {
            Ok(report) => {
                emit(
                    progress,
                    "demo",
                    format!("演示工程 {name}：{}", report.summary()),
                    false,
                );
                // 幂等播种「部分失败」也算没播完：报告里带 errors（画面 413、实例启动失败等）。
                if !report.ok() {
                    failures.push(format!("{name} 播种未完成：{}", report.errors.join("；")));
                }
            }
            Err(error) => {
                failures.push(format!("{name} 播种未完成：{error}"));
                emit(
                    progress,
                    "demo",
                    format!(
                        "演示工程 {name} 播种未完成：{error}；核心就绪后可运行 rsiotctl demo 重试"
                    ),
                    false,
                );
            }
        }
    }
    if required && !failures.is_empty() {
        return Err(format!(
            "演示工程播种失败：{}；核心就绪后可运行 rsiotctl demo 重试",
            failures.join(" / ")
        ));
    }
    Ok(())
}

fn terminate(service: &ServiceConfig, state: &ServiceState) -> Result<(), String> {
    let pid = state.pid;
    if !process_alive(state) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        // `taskkill /T` is the normal path. If the command itself fails or
        // returns a non-zero status (for example because a child process
        // cannot be enumerated), retry the target without `/T` and only then
        // fall back to sysinfo. Do not rely on `status.is_err()` alone: a
        // launched taskkill that exits 1 would otherwise skip termination.
        if !run_taskkill(pid, true) {
            let _ = run_taskkill(pid, false);
            let _ = terminate_process_direct(pid);
            let system = System::new_all();
            if let Some(process) = system.process(Pid::from_u32(pid)) {
                let _ = process.kill();
            }
        }
    }
    #[cfg(not(windows))]
    {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
            true,
            ProcessRefreshKind::new(),
        );
        if let Some(process) = system.process(Pid::from_u32(pid)) {
            let _ = process.kill_with(Signal::Term);
        }
    }
    let timeout = Duration::from_millis(service.stop_timeout_ms.unwrap_or(5_000));
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline && pid_alive(pid) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if pid_alive(pid) {
        #[cfg(windows)]
        {
            // A stale tree/child can make the first `/T` attempt fail; try a
            // direct force kill again after the configured stop timeout.
            let _ = run_taskkill(pid, false);
            let _ = terminate_process_direct(pid);
        }
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
            true,
            ProcessRefreshKind::new(),
        );
        if let Some(process) = system.process(Pid::from_u32(pid)) {
            let _ = process.kill();
        }
    }
    std::thread::sleep(Duration::from_millis(120));
    if pid_alive(pid) {
        return Err(format!(
            "{}（PID {pid}）在停止超时后仍然存活，请手工检查",
            service_name(service)
        ));
    }
    Ok(())
}

pub fn stop_services(
    config_path: &Path,
    requested: Option<&[String]>,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let config = load_config(config_path)?;
    let _lock = OrchestratorLock::acquire(config_path, &config)?;
    let selected = selected_ids(&config, requested, false)?;
    // 外部钩子：pre_stop（required 失败 → 中止停止）。有钩子才解析数据目录。
    let data_dir = if config.hooks.is_empty() {
        None
    } else {
        paths::data_dir(config_path, &config).ok()
    };
    hooks::run_stage(
        config_path,
        &config,
        hooks::HookStage::PreStop,
        data_dir.as_deref(),
        progress,
    )?;
    let mut order = topo_order(&config)?;
    order.reverse();
    let state_path = state_path(config_path, &config);
    let mut state = load_state(&state_path);
    if prune_dead_services(&mut state) {
        save_state(&state_path, &state)?;
    }
    for service in order {
        if !selected.contains(&service.id) {
            continue;
        }
        let Some(existing) = state.services.get(&service.id).cloned() else {
            emit(
                progress,
                "stopped",
                format!("{} 未在运行", service_name(&service)),
                false,
            );
            continue;
        };
        if process_alive(&existing) {
            emit(
                progress,
                "stopping",
                format!("停止 {}（PID {}）…", service_name(&service), existing.pid),
                false,
            );
            terminate(&service, &existing)?;
        }
        state.services.remove(&service.id);
        save_state(&state_path, &state)?;
        emit(
            progress,
            "stopped",
            format!("{} 已停止", service_name(&service)),
            false,
        );
    }
    // 外部钩子：post_stop（服务全部停止后）。
    hooks::run_stage(
        config_path,
        &config,
        hooks::HookStage::PostStop,
        data_dir.as_deref(),
        progress,
    )?;
    Ok(())
}

pub fn ui_snapshot(config_path: &Path) -> Result<UiSnapshot, String> {
    let config = load_config(config_path)?;
    let base = config_dir(config_path);
    let profile = active_profile(config_path, &config)?;
    let skipped = skipped_services(&config, profile.as_deref());
    let rsiot_base = effective_rsiot_base(&config, profile.as_deref());
    let services = config
        .services
        .iter()
        .map(|service| ServiceView {
            id: service.id.clone(),
            name: service_name(service),
            template: service.template.clone(),
            program: service.program.clone(),
            args: service.args.clone(),
            depends_on: service.depends_on.clone(),
            health: service.health.clone(),
            skipped: skipped.contains(&service.id),
            log: service_log_path(config_path, &config, service)
                .strip_prefix(&base)
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| {
                    service_log_path(config_path, &config, service)
                        .display()
                        .to_string()
                }),
        })
        .collect();
    let web_entries = config
        .web_entries
        .iter()
        .map(|entry| WebEntryView {
            id: entry.id.clone(),
            title: entry.title.clone(),
            url: entry.url.clone(),
            service: entry.service.clone(),
            default: entry.default,
        })
        .collect();
    Ok(UiSnapshot {
        config_path: config_path.display().to_string(),
        title: config
            .app
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Desktop Console".to_string()),
        auto_start: config.app.auto_start,
        auto_open: config.app.auto_open,
        close_behavior: config.app.close_behavior,
        profile: profile.clone().unwrap_or_default(),
        profiles: config.profile.keys().cloned().collect(),
        profile_remote: !first_run::is_loopback_base(&rsiot_base),
        rsiot_base,
        services,
        web_entries,
    })
}

pub fn system_status(config_path: &Path) -> Result<Vec<ServiceStatus>, String> {
    let config = load_config(config_path)?;
    let profile = active_profile(config_path, &config)?;
    let skipped = skipped_services(&config, profile.as_deref());
    let state_path = state_path(config_path, &config);
    let mut state = load_state(&state_path);
    // `status` is the natural place for an operator to notice a crash. Remove
    // dead records so the file stops claiming a process that is gone, but do
    // not write while a start/stop owns the lock.
    if prune_dead_services(&mut state) && !orchestration_in_progress(config_path, &config) {
        let _ = save_state(&state_path, &state);
    }
    let mut out = Vec::with_capacity(config.services.len());
    for service in &config.services {
        // 当前 profile 跳过的服务：不启动、视为未运行（即使健康端口可达也不认）。
        let is_skipped = skipped.contains(&service.id);
        let entry = state.services.get(&service.id);
        let managed = !is_skipped && entry.is_some_and(process_alive);
        let health = service
            .health
            .as_deref()
            .filter(|spec| !spec.trim().is_empty());
        let (alive, healthy, pid) = if is_skipped {
            (false, false, None)
        } else if managed {
            (
                true,
                health.map(check_health).unwrap_or(true),
                entry.map(|existing| existing.pid),
            )
        } else {
            // The PID may be missing because the service was started outside
            // this console (run.sh/run.cmd). A reachable health endpoint is
            // then the only evidence that it is up; report it as alive but
            // unmanaged rather than claiming the service is stopped.
            let reachable = health.is_some_and(check_health);
            (reachable, reachable, None)
        };
        let log = service_log_path(config_path, &config, service);
        out.push(ServiceStatus {
            id: service.id.clone(),
            name: service_name(service),
            program: service.program.clone(),
            args: service.args.clone(),
            depends_on: service.depends_on.clone(),
            health: service.health.clone(),
            alive,
            healthy,
            managed,
            pid,
            log: log.display().to_string(),
            log_tail: log_tail(&log, 12),
            skipped: is_skipped,
            // 与 `required_ids`（start 的核心链集合）同一判定，避免两处语义漂移。
            required: service.required != Some(false),
            resident: is_resident(service),
        });
    }
    Ok(out)
}

/// CLI 退出码契约（TCA-T6）：0 成功；2 用法/配置错误；3 运行失败或 doctor 发现问题。
pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_RUNTIME: i32 = 3;

const HELP: &str = "用法: rsiotctl [--config console.toml] <status [--json] | start [id...] | stop [id...] | init [--show-password] | secure-admin | demo [--json] | profile [name] | catalog [--json] | doctor [--json] | snapshot>

  status   服务状态（默认命令）
  start    启动服务；不点名只起核心链，可选程序须 start <id>；核心就绪后自动播种 seed/ 演示工程
  stop     停止服务；不点名停止全部
  init     首启生成 rsiot.toml / host.toml / credentials.json（幂等）
  secure-admin  把 credentials.json 的随机口令应用到核心（start 后自动执行；失败可重试）
  demo [--json]  把 seed/*/manifest.json 的模型/设备/实例/画面幂等灌进核心（只补缺不覆盖；
             核心须在运行；口令取 credentials.json，不可用时读环境变量 RSIOT_DEMO_PASS）
  profile [name]  查看/切换 profile（local|remote…）：重写 host.toml 并重启宿主，远端跳过本地核心
  catalog [--json]  列出 [catalog] 服务模板、是否启用与引用实例
  doctor   自检：配置 / profile / 数据目录 / 程序 / 端口 / 可写性（发现问题退出码 3）
  snapshot UI 快照（JSON）

退出码：0 成功；2 用法或配置错误；3 运行失败或 doctor 发现问题。";

/// 带退出码的 CLI 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    pub code: i32,
    pub message: String,
}

impl CliError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: EXIT_USAGE,
            message: message.into(),
        }
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self {
            code: EXIT_RUNTIME,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// `doctor` 单项检查结果。
#[derive(Debug, Clone, Serialize)]
pub struct DoctorItem {
    pub kind: String,
    /// ok | pending | missing | fail | free | listening | disabled
    pub status: String,
    pub target: String,
    pub detail: String,
}

/// `doctor` 报告：`problems` = missing/fail 项数；`ok = problems == 0`。
#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub problems: usize,
    pub items: Vec<DoctorItem>,
}

impl DoctorReport {
    fn push(
        &mut self,
        kind: &str,
        status: &str,
        target: impl std::fmt::Display,
        detail: impl std::fmt::Display,
    ) {
        if status == "missing" || status == "fail" {
            self.problems += 1;
        }
        self.items.push(DoctorItem {
            kind: kind.to_string(),
            status: status.to_string(),
            target: target.to_string(),
            detail: detail.to_string(),
        });
    }

    fn print_text(&self) {
        for item in &self.items {
            println!(
                "{:<20} {:<9} {}{}",
                item.kind,
                item.status,
                item.target,
                if item.detail.is_empty() {
                    String::new()
                } else {
                    format!("\t{}", item.detail)
                }
            );
        }
    }
}

/// 自检：配置、数据目录与首启文件、各服务程序是否可定位、健康端口占用、目录可写性。
///
/// 只读探测（创建数据目录与写一个探针文件后即删）；配置错误以 `Err` 返回（退出码 2）。
pub fn doctor(config_path: &Path) -> Result<DoctorReport, String> {
    let config = load_config(config_path)?;
    let mut report = DoctorReport {
        ok: true,
        problems: 0,
        items: Vec::new(),
    };
    report.push(
        "config",
        "ok",
        config_path.display(),
        format!("{} 个服务", config.services.len()),
    );
    match active_profile(config_path, &config) {
        Ok(profile) => {
            let skipped = skipped_services(&config, profile.as_deref());
            let base = effective_rsiot_base(&config, profile.as_deref());
            let mut detail = base.clone();
            if !first_run::is_loopback_base(&base) {
                detail.push_str("（远端核心）");
            }
            if !skipped.is_empty() {
                let mut names: Vec<String> = skipped.into_iter().collect();
                names.sort();
                detail.push_str(&format!("；skip: {}", names.join(",")));
            }
            report.push(
                "profile",
                "ok",
                profile.unwrap_or_else(|| "<default>".to_string()),
                detail,
            );
        }
        Err(error) => report.push("profile", "fail", "-", error),
    }

    // 演示工程种子：缺席不是问题（通用编排形态）；存在则必须可装载（manifest 可解析、画面文件齐、
    // ≤128 KiB）——否则 start 时播种必失败，提前在 doctor 可见。
    let seeds = provision::seed_dirs(config_path);
    if seeds.is_empty() {
        report.push("seed", "absent", "-", "无演示工程（seed/ 下无 manifest）");
    }
    for dir in seeds {
        let name = dir
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| dir.display().to_string());
        match provision::load_seed(&dir) {
            Ok(seed) => report.push(
                "seed",
                "ok",
                name,
                format!(
                    "模型 {} 设备 {} 实例 {} 画面 {}",
                    seed.manifest.models.len(),
                    seed.manifest.devices.len(),
                    seed.manifest.instances.len(),
                    seed.screens.len()
                ),
            ),
            Err(error) => report.push("seed", "fail", name, error),
        }
    }

    let portable = config_path
        .parent()
        .is_some_and(|base| base.join(first_run::PORTABLE_MARKER).is_file());
    let data_dir = if config.app.first_run {
        match first_run::data_dir(config_path, &config) {
            Ok(dir) => {
                report.push(
                    "data",
                    "ok",
                    dir.display(),
                    if portable { "portable" } else { "per-user" },
                );
                Some(dir)
            }
            Err(error) => {
                report.push("data", "fail", "-", error);
                None
            }
        }
    } else {
        report.push("data", "disabled", "-", "未开启 [app] first_run");
        None
    };
    match &data_dir {
        Some(dir) => {
            for file in ["rs-iot.toml", "host.toml"] {
                let path = dir.join(file);
                if path.is_file() {
                    report.push(file, "ok", path.display(), "");
                } else {
                    report.push(
                        file,
                        "pending",
                        path.display(),
                        "运行 rsiotctl init（或 start）生成",
                    );
                }
            }
            // 凭据文件：不仅看存在，还要看随机口令是否已真正应用到核心。
            let creds = dir.join("credentials.json");
            match first_run::read_credentials(&creds) {
                Err(error) => report.push("credentials.json", "fail", creds.display(), error),
                Ok(None) => report.push(
                    "credentials.json",
                    "pending",
                    creds.display(),
                    "运行 rsiotctl init（或 start）生成",
                ),
                Ok(Some((username, _))) => {
                    let applied = std::fs::read_to_string(&creds)
                        .ok()
                        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                        .map(|value| value["applied"].clone())
                        .unwrap_or(serde_json::Value::Null);
                    match applied {
                        serde_json::Value::Bool(true) => report.push(
                            "credentials.json",
                            "ok",
                            creds.display(),
                            format!("{username} 口令已应用到核心"),
                        ),
                        serde_json::Value::String(_) => report.push(
                            "credentials.json",
                            "ok",
                            creds.display(),
                            "核心口令已手动修改；凭据文件可删除",
                        ),
                        _ => report.push(
                            "credentials.json",
                            "pending",
                            creds.display(),
                            "尚未应用到核心：start 后自动轮换，或运行 rsiotctl secure-admin",
                        ),
                    }
                }
            }
            probe_writable(dir)
                .map(|_| report.push("writable", "ok", dir.display(), ""))
                .unwrap_or_else(|error| report.push("writable", "fail", dir.display(), error));
        }
        None => {
            let dir = state_dir(config_path, &config);
            probe_writable(&dir)
                .map(|_| report.push("writable", "ok", dir.display(), "状态目录"))
                .unwrap_or_else(|error| report.push("writable", "fail", dir.display(), error));
        }
    }

    for service in &config.services {
        let program = service_program(config_path, service);
        let raw = service.program.trim();
        let looks_like_path = raw.starts_with('.')
            || raw.starts_with('/')
            || raw.starts_with('\\')
            || raw.contains('/')
            || raw.contains('\\');
        let found = program.is_file() || (!looks_like_path && found_in_path(raw));
        let kind = format!("bin:{}", service.id);
        if found {
            report.push(&kind, "ok", program.display(), "");
        } else {
            report.push(
                &kind,
                "missing",
                program.display(),
                format!("program = {raw:?}"),
            );
        }
        if let Some(health) = service
            .health
            .as_deref()
            .map(str::trim)
            .filter(|spec| !spec.is_empty())
        {
            match health_endpoint(health) {
                Some(addr) => {
                    let listening =
                        TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok();
                    report.push(
                        &format!("port:{}", service.id),
                        if listening { "listening" } else { "free" },
                        addr,
                        health,
                    );
                }
                None => report.push(
                    &format!("port:{}", service.id),
                    "fail",
                    health,
                    "无法解析 host:port",
                ),
            }
        }
    }
    report.ok = report.problems == 0;
    Ok(report)
}

fn found_in_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let candidate = dir.join(name);
        let direct = candidate.is_file();
        #[cfg(windows)]
        let direct = direct
            || (candidate.extension().is_none() && candidate.with_extension("exe").is_file());
        direct
    })
}

/// 从健康探针 `tcp://host:port` / `http://host:port/path` 取出 socket 地址。
fn health_endpoint(spec: &str) -> Option<std::net::SocketAddr> {
    let (_, rest) = spec.split_once("://")?;
    let authority = rest.split(['/', '?']).next()?;
    authority.parse().ok()
}

fn probe_writable(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("创建失败：{error}"))?;
    let probe = dir.join(".write-probe");
    fs::write(&probe, b"ok").map_err(|error| format!("不可写：{error}"))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// `init`：首启生成（幂等）；`--json` 机器可读；`--show-password` 才把口令打到 stdout。
fn init(
    config_path: &Path,
    config: &LauncherConfig,
    json: bool,
    show_password: bool,
) -> Result<(), String> {
    let outcome = first_run::ensure(config_path, config)?;
    let portable = config_path
        .parent()
        .is_some_and(|base| base.join(first_run::PORTABLE_MARKER).is_file());
    let mode = if portable { "portable" } else { "per-user" };
    let fixed = config.app.admin_password.clone();
    let credentials = if fixed.is_some() {
        None // 固定口令形态：无凭据文件
    } else {
        first_run::read_credentials(&outcome.credentials)?
    };
    let label = |created: bool| if created { "已生成" } else { "已存在" };
    if let Some(password) = fixed {
        if json {
            let value = serde_json::json!({
                "data_dir": outcome.data_dir,
                "mode": mode,
                "admin_password": password,
                "rsiot_toml": {"path": outcome.rsiot_toml, "created": outcome.created.rsiot_toml},
                "host_toml": {"path": outcome.host_toml, "created": outcome.created.host_toml},
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
            );
        } else {
            println!("数据目录：{}（{mode}）", outcome.data_dir.display());
            println!(
                "rs-iot.toml	{}	{}",
                label(outcome.created.rsiot_toml),
                outcome.rsiot_toml.display()
            );
            println!(
                "host.toml	{}	{}",
                label(outcome.created.host_toml),
                outcome.host_toml.display()
            );
            println!("管理员口令：{password}（[app] admin_password 固定，无凭据文件/首启弹框）");
        }
        return Ok(());
    }
    if json {
        let value = serde_json::json!({
            "data_dir": outcome.data_dir,
            "mode": mode,
            "rsiot_toml": {"path": outcome.rsiot_toml, "created": outcome.created.rsiot_toml},
            "host_toml": {"path": outcome.host_toml, "created": outcome.created.host_toml},
            "credentials": {"path": outcome.credentials, "created": outcome.created.credentials},
            "password": if show_password { credentials.as_ref().map(|(_, p)| p) } else { None },
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
        );
    } else {
        println!("数据目录：{}（{mode}）", outcome.data_dir.display());
        println!(
            "rs-iot.toml\t{}\t{}",
            label(outcome.created.rsiot_toml),
            outcome.rsiot_toml.display()
        );
        println!(
            "host.toml\t{}\t{}",
            label(outcome.created.host_toml),
            outcome.host_toml.display()
        );
        println!(
            "credentials.json\t{}\t{}（0600；桌面壳首启展示，勾选已改密后自删）",
            label(outcome.created.credentials),
            outcome.credentials.display()
        );
        if show_password {
            if let Some((user, password)) = credentials {
                println!("{user} 初始口令：{password}");
            }
        }
    }
    Ok(())
}

/// CLI 入口：返回进程退出码（见 [`EXIT_OK`] / [`EXIT_USAGE`] / [`EXIT_RUNTIME`]）。
pub fn run_cli(args: &[String]) -> Result<i32, CliError> {
    let mut config_arg: Option<PathBuf> = None;
    let mut json = false;
    let mut show_password = false;
    let mut positional = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--config" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| CliError::usage("--config 需要参数"))?;
                if value.starts_with("--") {
                    return Err(CliError::usage(format!(
                        "--config 需要文件路径，收到 {value}"
                    )));
                }
                config_arg = Some(PathBuf::from(value));
            }
            "--json" => json = true,
            "--show-password" => show_password = true,
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(EXIT_OK);
            }
            other if other.starts_with("--") => {
                return Err(CliError::usage(format!("未知选项 {other}")))
            }
            other => positional.push(other.to_string()),
        }
        index += 1;
    }
    let command = positional.first().map(String::as_str).unwrap_or("status");
    let ids: Vec<String> = positional.iter().skip(1).cloned().collect();
    let config_path = resolve_config_path(config_arg.as_deref(), true).map_err(CliError::usage)?;
    // 配置错误一律归类为「用法错误」（退出码 2），与运行期失败（3）区分。
    let config = load_config(&config_path).map_err(CliError::usage)?;
    // 点名的服务 id 在启动前校验：未知 id 属用法错误（2），不是运行失败（3）。
    if matches!(command, "start" | "stop") {
        for id in &ids {
            if !config.services.iter().any(|service| &service.id == id) {
                return Err(CliError::usage(format!("未知服务 id：{id}")));
            }
        }
    }
    match command {
        "status" => {
            let status = system_status(&config_path).map_err(CliError::runtime)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status)
                        .map_err(|error| CliError::runtime(error.to_string()))?
                );
            } else {
                for item in status {
                    println!(
                        "{}\t{}\t{}\t{}",
                        item.id,
                        if item.alive { "alive" } else { "stopped" },
                        if item.healthy { "healthy" } else { "unhealthy" },
                        item.pid
                            .map(|pid| pid.to_string())
                            .unwrap_or_else(|| "-".to_string())
                    );
                }
            }
            Ok(EXIT_OK)
        }
        "snapshot" => {
            let snapshot = ui_snapshot(&config_path).map_err(CliError::runtime)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&snapshot)
                    .map_err(|error| CliError::runtime(error.to_string()))?
            );
            Ok(EXIT_OK)
        }
        "init" => {
            init(&config_path, &config, json, show_password).map_err(CliError::runtime)?;
            Ok(EXIT_OK)
        }
        "profile" => {
            match ids.first() {
                None => {
                    let profile = active_profile(&config_path, &config).map_err(CliError::runtime)?;
                    let skipped = skipped_services(&config, profile.as_deref());
                    let base = effective_rsiot_base(&config, profile.as_deref());
                    println!("活动 profile：{}", profile.as_deref().unwrap_or("<default>"));
                    println!(
                        "  rsiot_base：{base}{}",
                        if first_run::is_loopback_base(&base) {
                            ""
                        } else {
                            "（远端核心）"
                        }
                    );
                    let mut names: Vec<String> = skipped.into_iter().collect();
                    names.sort();
                    println!("  跳过服务：{}", if names.is_empty() { "-".to_string() } else { names.join(", ") });
                    let mut available: Vec<&str> = config.profile.keys().map(String::as_str).collect();
                    available.sort_unstable();
                    println!("  可切换：{}", if available.is_empty() { "-".to_string() } else { available.join(", ") });
                }
                Some(name) => {
                    if !config.profile.contains_key(name) {
                        let mut available: Vec<&str> = config.profile.keys().map(String::as_str).collect();
                        available.sort_unstable();
                        return Err(CliError::usage(format!(
                            "未知 profile {name:?}（可用：{}）",
                            available.join(", ")
                        )));
                    }
                    let report = switch_profile(&config_path, name).map_err(CliError::runtime)?;
                    println!("已切换到 profile：{}", report.profile);
                    println!(
                        "  跳过服务：{}",
                        if report.skipped.is_empty() {
                            "-".to_string()
                        } else {
                            report.skipped.join(", ")
                        }
                    );
                    println!(
                        "  host.toml：{}",
                        if report.host_rewritten {
                            "已按 profile 重写 rsiot_base"
                        } else {
                            "无需改写"
                        }
                    );
                    println!(
                        "  重启宿主：{}",
                        if report.restarted.is_empty() {
                            "-（切换前无服务在运行）".to_string()
                        } else {
                            report.restarted.join(", ")
                        }
                    );
                }
            }
            Ok(EXIT_OK)
        }
        "catalog" => {
            let list = catalog_list(&config);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&list)
                        .map_err(|error| CliError::runtime(error.to_string()))?
                );
            } else {
                println!("{:<16} {:<8} {:<28} used_by", "template", "enabled", "program");
                for item in &list {
                    println!(
                        "{:<16} {:<8} {:<28} {}",
                        item.name,
                        if item.enabled { "yes" } else { "no" },
                        item.program,
                        if item.used_by.is_empty() {
                            "-".to_string()
                        } else {
                            item.used_by.join(",")
                        }
                    );
                }
            }
            Ok(EXIT_OK)
        }
        "secure-admin" => {
            if !config.app.first_run {
                return Err(CliError::usage(
                    "console.toml 未开启 [app] first_run：无需首启口令轮换",
                ));
            }
            let data_dir = first_run::data_dir(&config_path, &config).map_err(CliError::runtime)?;
            let base = config
                .host
                .rsiot_base
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:21000".to_string());
            if let Some(password) = config.app.admin_password.as_deref() {
                let outcome =
                    first_run::ensure_fixed_admin_password(&base, &data_dir, "admin", password)
                        .map_err(CliError::runtime)?;
                println!("{}", outcome.describe());
                return Ok(EXIT_OK);
            }
            match first_run::ensure_admin_rotated(&data_dir, &base).map_err(CliError::runtime)? {
                None => println!("无需轮换：凭据文件不存在或口令已应用"),
                Some(outcome) => println!("{}", outcome.describe()),
            }
            Ok(EXIT_OK)
        }
        "demo" => {
            // 演示工程播种（手动/重试路径；start 已自动跑过一次）。只对回环核心。
            let base = effective_rsiot_base(&config, active_profile(&config_path, &config).ok().flatten().as_deref());
            if !first_run::is_loopback_base(&base) {
                return Err(CliError::usage(format!(
                    "demo 只对回环核心（当前 {base} 指向远端；远端工程请在其本机播种）"
                )));
            }
            let seeds = provision::seed_dirs(&config_path);
            if seeds.is_empty() {
                return Err(CliError::usage(format!(
                    "未发现演示工程种子（{} 下无 seed/<name>/manifest.json）",
                    config_path.parent().unwrap_or(Path::new(".")).display()
                )));
            }
            let data_dir = first_run::data_dir(&config_path, &config).map_err(CliError::runtime)?;
            let credentials = match demo_credentials(&config, &data_dir) {
                Ok(Some(credentials)) => Some(credentials),
                Ok(None) => None,
                Err(error) => return Err(CliError::runtime(error)),
            }
            .or_else(|| {
                std::env::var("RSIOT_DEMO_PASS")
                    .ok()
                    .filter(|pass| !pass.is_empty())
                    .map(|pass| ("admin".to_string(), pass))
            });
            let Some((username, password)) = credentials else {
                return Err(CliError::usage(
                    "无可用核心凭据：credentials.json 不存在或口令已手改；请设 RSIOT_DEMO_PASS=<核心 admin 口令> 后重试",
                ));
            };
            let mut reports = Vec::new();
            let mut load_errors = Vec::new();
            for dir in seeds {
                match provision::load_seed(&dir) {
                    Ok(seed) => {
                        let report = provision::provision(&base, &username, &password, &seed, &mut |_| {})
                            .map_err(CliError::runtime)?;
                        reports.push(report);
                    }
                    Err(error) => load_errors.push(format!("{}：{error}", dir.display())),
                }
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "base": base,
                        "reports": reports,
                        "load_errors": load_errors,
                    }))
                    .map_err(|error| CliError::runtime(error.to_string()))?
                );
            } else {
                for report in &reports {
                    println!("{}（{}）：{}", report.name, base, report.summary());
                    for error in &report.errors {
                        println!("  失败：{error}");
                    }
                }
                for error in &load_errors {
                    println!("装载失败：{error}");
                }
            }
            let failed = load_errors.len() + reports.iter().map(|report| report.errors.len()).sum::<usize>();
            Ok(if failed == 0 { EXIT_OK } else { EXIT_RUNTIME })
        }
        "doctor" => {
            let report = doctor(&config_path).map_err(CliError::runtime)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report)
                        .map_err(|error| CliError::runtime(error.to_string()))?
                );
            } else {
                report.print_text();
                if !report.ok {
                    println!();
                    println!("发现 {} 个问题（missing/fail）", report.problems);
                }
            }
            Ok(if report.ok { EXIT_OK } else { EXIT_RUNTIME })
        }
        "start" => {
            let requested = if ids.is_empty() {
                None
            } else {
                Some(ids.as_slice())
            };
            start_services(&config_path, requested, &mut |progress| {
                println!("{}\t{}", progress.step, progress.message);
            })
            .map_err(CliError::runtime)?;
            Ok(EXIT_OK)
        }
        "stop" => {
            let requested = if ids.is_empty() {
                None
            } else {
                Some(ids.as_slice())
            };
            stop_services(&config_path, requested, &mut |progress| {
                println!("{}\t{}", progress.step, progress.message);
            })
            .map_err(CliError::runtime)?;
            Ok(EXIT_OK)
        }
        other => Err(CliError::usage(format!(
            "未知命令 {other}（可用：status/start/stop/init/secure-admin/demo/profile/catalog/doctor/snapshot）"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rsiot-desktop-core-{}-{name}-{}",
            std::process::id(),
            now_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validates_unique_ids_dependencies_and_web_entries() {
        let config: LauncherConfig = toml::from_str(
            r#"
[app]
title = "Test"

[[services]]
id = "a"
program = "bin/a"

[[services]]
id = "b"
program = "bin/b"
depends_on = ["a"]

[[web_entries]]
id = "web"
title = "Web"
url = "http://127.0.0.1:8080/"
service = "b"
"#,
        )
        .unwrap();
        validate_config(&config).unwrap();
        let order = topo_order(&config).unwrap();
        assert_eq!(order[0].id, "a");
        assert_eq!(order[1].id, "b");

        let duplicate: LauncherConfig = toml::from_str(
            r#"
[[services]]
id = "a"
program = "bin/a"
[[services]]
id = "a"
program = "bin/b"
"#,
        )
        .unwrap();
        assert!(validate_config(&duplicate).unwrap_err().contains("重复"));

        let missing: LauncherConfig = toml::from_str(
            r#"
[[services]]
id = "a"
program = "bin/a"
depends_on = ["ghost"]
"#,
        )
        .unwrap();
        assert!(validate_config(&missing).unwrap_err().contains("不存在"));

        let cycle: LauncherConfig = toml::from_str(
            r#"
[[services]]
id = "a"
program = "bin/a"
depends_on = ["b"]
[[services]]
id = "b"
program = "bin/b"
depends_on = ["a"]
"#,
        )
        .unwrap();
        assert!(validate_config(&cycle).unwrap_err().contains("环"));

        let bad_web: LauncherConfig = toml::from_str(
            r#"
[[services]]
id = "a"
program = "bin/a"
[[web_entries]]
id = "web"
title = "Web"
url = "ftp://example.test/"
service = "a"
"#,
        )
        .unwrap();
        assert!(validate_config(&bad_web).unwrap_err().contains("http://"));
    }

    #[test]
    fn program_resolution_prefers_the_image_that_exists() {
        let dir = temp_dir("program");
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/tool"), b"").unwrap();
        fs::write(dir.join("bin/app.exe"), b"").unwrap();
        let config_path = dir.join("console.toml");
        let service = |program: &str| ServiceConfig {
            id: "x".into(),
            program: program.into(),
            ..Default::default()
        };
        #[cfg(windows)]
        {
            // 磁盘无 tool.exe → 按配置原样返回 bin/tool
            assert_eq!(
                service_program(&config_path, &service("bin/tool")),
                dir.join("bin/tool")
            );
        }
        #[cfg(not(windows))]
        {
            // 配置写 `tool.exe`、磁盘只有 `tool` → 解析到 `tool`
            assert_eq!(
                service_program(&config_path, &service("bin/tool.exe")),
                dir.join("bin/tool")
            );
            // 两者都存在时按配置原样
            assert_eq!(
                service_program(&config_path, &service("bin/app.exe")),
                dir.join("bin/app.exe")
            );
        }
        // 裸程序名：包根无同名文件 → 交给 PATH
        assert_eq!(
            service_program(&config_path, &service("sh")),
            PathBuf::from("sh")
        );
        // 裸程序名在包根（便携包形态：宿主程序与 console.toml 同目录）
        #[cfg(not(windows))]
        fs::write(dir.join("webapp-host"), b"").unwrap();
        #[cfg(windows)]
        fs::write(dir.join("webapp-host.exe"), b"").unwrap();
        #[cfg(not(windows))]
        assert_eq!(
            service_program(&config_path, &service("webapp-host.exe")),
            dir.join("webapp-host"),
            "Linux：裸名 x.exe 回落包根 x"
        );
        #[cfg(windows)]
        assert_eq!(
            service_program(&config_path, &service("webapp-host")),
            dir.join("webapp-host.exe"),
            "Windows：裸名 x 补 .exe"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn spawn_sleeper() -> std::process::Child {
        #[cfg(windows)]
        {
            Command::new("cmd")
                .args(["/C", "ping", "-n", "30", "127.0.0.1"])
                .spawn()
                .unwrap()
        }
        #[cfg(not(windows))]
        {
            Command::new("sleep").arg("30").spawn().unwrap()
        }
    }

    fn spawn_and_exit() -> u32 {
        #[cfg(windows)]
        let mut child = Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .unwrap();
        #[cfg(not(windows))]
        let mut child = Command::new("true").spawn().unwrap();
        let pid = child.id();
        let _ = child.wait();
        pid
    }

    /// 2026-12-29 审查：陈旧锁回收改名后若发现是别的进程刚建好的**活锁**，必须原样还回去，
    /// 不能删（否则双方都持锁 → 两份服务树）。
    #[test]
    fn reclaim_restores_a_live_lock_it_may_have_stolen() {
        let dir = temp_dir("lock-reclaim-live");
        let path = dir.join("orchestrator.lock");
        let mut sleeper = spawn_sleeper();
        fs::write(&path, format!("{}\n", sleeper.id())).unwrap();
        let reclaimed = reclaim_stale_lock(&dir, &path, std::process::id()).unwrap();
        assert!(!reclaimed, "活锁不得被当成陈旧锁回收");
        assert_eq!(
            fs::read_to_string(&path).unwrap().trim(),
            sleeper.id().to_string(),
            "活锁须原样还在原位"
        );
        let _ = sleeper.kill();
        let _ = sleeper.wait();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reclaim_removes_a_lock_whose_owner_is_dead() {
        let dir = temp_dir("lock-reclaim-dead");
        let path = dir.join("orchestrator.lock");
        fs::write(&path, format!("{}\n", spawn_and_exit())).unwrap();
        assert!(reclaim_stale_lock(&dir, &path, std::process::id()).unwrap());
        assert!(!path.exists(), "死 PID 的锁应被清掉");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 常驻控制台判定跨平台、且不被同目录的其他可执行文件误伤（方案 2：只有 webapp-host 常驻）。
    #[test]
    fn resident_console_is_detected_by_program_stem() {
        let service = |program: &str| ServiceConfig {
            id: "x".into(),
            program: program.into(),
            ..Default::default()
        };
        for program in [
            "webapp-host",
            "webapp-host.exe",
            "bin/webapp-host.exe",
            "bin/webapp-host",
        ] {
            assert!(
                is_resident(&service(program)),
                "{program} 应识别为常驻控制台"
            );
        }
        for program in [
            "bin/rs-iot",
            "bin/rs-iot.exe",
            "bin/simulator",
            "bin/rsiotctl.exe",
            "sh",
        ] {
            assert!(
                !is_resident(&service(program)),
                "{program} 不该被当成常驻控制台"
            );
        }
    }

    /// 「完全退出」标记：宿主写在 state_dir 下、壳能按同一配置找到；重复写幂等。
    #[test]
    fn exit_request_marker_lives_in_state_dir_and_is_idempotent() {
        let dir = temp_dir("exit-marker");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            "[app]\ntitle = \"t\"\nstate_dir = \".state\"\n\n[[services]]\nid = \"a\"\nprogram = \"sh\"\n",
        )
        .unwrap();
        request_exit(&config_path).unwrap();
        request_exit(&config_path).unwrap();
        let marker = exit_request_path(&config_path).unwrap();
        assert_eq!(marker, dir.join(".state").join("exit.requested"));
        assert!(marker.is_file(), "标记须落盘：{}", marker.display());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn checks_tcp_and_http_health() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        assert!(check_health(&format!("tcp://{addr}")));
        assert!(check_health(&format!("http://{addr}/ready")));
        assert!(!check_health("http://127.0.0.1:1/ready"));
        assert!(!check_health("tcp://127.0.0.1:1"));
    }

    #[test]
    fn health_probe_reports_an_unmanaged_service_as_alive() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });

        // A PID that cannot exist, as if the service had been started by
        // run.sh/run.cmd and never recorded (or has since been reaped).
        let dead_pid = u32::MAX;

        let dir = temp_dir("unmanaged");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            format!(
                r#"
[app]
title = "Unmanaged"
state_dir = ".state"
log_dir = "logs"

[[services]]
id = "external"
program = "bin/external"
health = "http://{addr}/ready"

[[services]]
id = "down"
program = "bin/down"
health = "tcp://127.0.0.1:1"
"#
            ),
        )
        .unwrap();
        fs::create_dir_all(dir.join(".state")).unwrap();
        fs::write(
            dir.join(".state").join("state.json"),
            format!(
                r#"{{"services":{{"external":{{"pid":{dead_pid},"program":"bin/external","started_at":0}},"down":{{"pid":{dead_pid},"program":"bin/down","started_at":0}}}}}}"#
            ),
        )
        .unwrap();

        let status = system_status(&config_path).unwrap();
        let external = status.iter().find(|item| item.id == "external").unwrap();
        assert!(external.alive, "a reachable health endpoint means alive");
        assert!(external.healthy);
        assert!(external.pid.is_none(), "there is no live PID to report");
        assert!(!external.managed, "run.sh-started services are unmanaged");

        let down = status.iter().find(|item| item.id == "down").unwrap();
        assert!(!down.alive, "an unreachable health endpoint is not alive");
        assert!(!down.healthy);
        assert!(down.pid.is_none());
        assert!(!down.managed);

        let saved = fs::read_to_string(dir.join(".state").join("state.json")).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            saved["services"].as_object().unwrap().len(),
            0,
            "status must prune dead PID records: {saved}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn starts_reports_and_stops_a_process() {
        let dir = temp_dir("lifecycle");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            r#"
[app]
title = "Lifecycle"
state_dir = ".state"
log_dir = "logs"

[[services]]
id = "sleeper"
name = "Sleeper"
program = "sh"
args = ["-c", "sleep 30"]
start_timeout_ms = 3000
stop_timeout_ms = 3000
"#,
        )
        .unwrap();

        start_services(&config_path, None, &mut |_| {}).unwrap();
        let status = system_status(&config_path).unwrap();
        assert_eq!(status.len(), 1);
        assert!(status[0].alive);
        let pid = status[0].pid.unwrap();

        stop_services(&config_path, None, &mut |_| {}).unwrap();
        let status = system_status(&config_path).unwrap();
        assert!(!status[0].alive, "pid {pid} should be stopped");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rsiot-desktop-cli-{}-{name}-{}",
            std::process::id(),
            now_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run(config: &Path, args: &[&str]) -> Result<(), String> {
        let mut argv: Vec<String> = vec!["--config".into(), config.display().to_string()];
        argv.extend(args.iter().map(|value| value.to_string()));
        run_cli(&argv).map(|_| ()).map_err(|error| error.message)
    }

    fn status_by_id(config: &Path) -> BTreeMap<String, ServiceStatus> {
        system_status(config)
            .unwrap()
            .into_iter()
            .map(|item| (item.id.clone(), item))
            .collect()
    }

    /// 不启动任何进程也要能出状态——这是壳首屏与 Windows 上的最小可用路径，
    /// 同时保证本模块的帮助函数在非 unix 目标下不是死代码。
    #[test]
    fn status_works_without_spawning_anything() {
        let dir = temp_dir("status-only");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            r#"
[[services]]
id = "ghost"
program = "definitely-not-installed"
"#,
        )
        .unwrap();
        run(&config_path, &["status"]).expect("status must not require a live process");
        run(&config_path, &["snapshot"]).expect("snapshot must not require a live process");
        let status = status_by_id(&config_path);
        assert!(!status["ghost"].alive, "未启动的服务不得报告存活");
        assert!(!status["ghost"].managed, "无 PID 记录即非本控制台托管");
        assert!(status["ghost"].pid.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn start_stops_at_the_first_failing_service_and_keeps_earlier_ones() {
        let dir = temp_dir("deps");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            r#"
[app]
title = "Deps"
state_dir = ".state"
log_dir = "logs"

[[services]]
id = "base"
program = "sh"
args = ["-c", "sleep 30"]
start_timeout_ms = 3000
stop_timeout_ms = 3000

[[services]]
id = "dependent"
program = "sh"
args = ["-c", "exit 7"]
depends_on = ["base"]
start_timeout_ms = 3000
stop_timeout_ms = 3000

[[services]]
id = "never_reached"
program = "sh"
args = ["-c", "sleep 30"]
depends_on = ["dependent"]
start_timeout_ms = 3000
stop_timeout_ms = 3000
"#,
        )
        .unwrap();

        let error = run(&config_path, &["start"]).unwrap_err();
        assert!(error.contains("dependent"), "unexpected error: {error}");
        let status = status_by_id(&config_path);
        assert!(status["base"].alive && status["base"].healthy);
        assert!(
            !status["dependent"].alive,
            "exit 7 must not be reported alive"
        );
        assert!(
            !status["never_reached"].alive,
            "topology order must not start a service behind a failed dependency"
        );
        run(&config_path, &["stop"]).unwrap();
        assert!(status_by_id(&config_path).values().all(|item| !item.alive));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn health_timeout_keeps_the_process_and_reports_unhealthy() {
        let dir = temp_dir("timeout");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            r#"
[app]
title = "Timeout"
state_dir = ".state"
log_dir = "logs"

[[services]]
id = "no_port"
program = "sh"
args = ["-c", "sleep 30"]
health = "tcp://127.0.0.1:1"
start_timeout_ms = 600
stop_timeout_ms = 3000
"#,
        )
        .unwrap();

        let error = run(&config_path, &["start"]).unwrap_err();
        assert!(error.contains("健康检查超时"), "unexpected error: {error}");
        let status = status_by_id(&config_path);
        assert!(
            status["no_port"].alive,
            "a timeout is not a crash; the operator decides whether to stop it"
        );
        assert!(!status["no_port"].healthy);
        run(&config_path, &["stop"]).unwrap();
        assert!(!status_by_id(&config_path)["no_port"].alive);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stopping_one_service_leaves_its_dependencies_running() {
        let dir = temp_dir("partial");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            r#"
[app]
title = "Partial"
state_dir = ".state"
log_dir = "logs"

[[services]]
id = "a"
program = "sh"
args = ["-c", "sleep 30"]
stop_timeout_ms = 3000

[[services]]
id = "b"
program = "sh"
args = ["-c", "sleep 30"]
depends_on = ["a"]
stop_timeout_ms = 3000
"#,
        )
        .unwrap();

        run(&config_path, &["start"]).unwrap();
        run(&config_path, &["stop", "b"]).unwrap();
        let status = status_by_id(&config_path);
        assert!(
            status["a"].alive,
            "stopping b must not stop its dependency a"
        );
        assert!(!status["b"].alive);
        run(&config_path, &["stop"]).unwrap();
        assert!(status_by_id(&config_path).values().all(|item| !item.alive));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_crashed_service_is_not_reported_alive_on_the_next_start() {
        let dir = temp_dir("stale");
        let config_path = dir.join("console.toml");
        fs::write(
            &config_path,
            r#"
[app]
title = "Stale"
state_dir = ".state"
log_dir = "logs"

[[services]]
id = "flaky"
program = "sh"
args = ["-c", "exit 3"]
stop_timeout_ms = 3000
"#,
        )
        .unwrap();

        assert!(run(&config_path, &["start"]).is_err());
        assert!(!status_by_id(&config_path)["flaky"].alive);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod name_match_tests {
    use super::name_matches;

    #[test]
    fn matches_exact_and_exe_suffixed_image_names() {
        assert!(name_matches("simulator", "simulator"));
        assert!(name_matches("SIMULATOR", "simulator"));
        assert!(name_matches("simulator.exe", "simulator"));
        assert!(name_matches("demo-host.EXE", "demo-host"));
        assert!(!name_matches("simulator.exe", "sim"));
        assert!(!name_matches("simulator.exe", "simulator.exe.bak"));
        assert!(!name_matches("simulator", ""));
        assert!(!name_matches("simulator.exe", "demo-host"));
    }
}
