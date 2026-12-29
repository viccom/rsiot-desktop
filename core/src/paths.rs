//! 通用路径解析：数据目录 / 状态目录 / 日志目录与占位符展开（P2-T2.1）。
//!
//! 与具体业务无关：适配脚本/外部程序通过钩子上下文（env + hook-context.json）读取
//! 解析结果；`{data_dir}` / `{config_path}` / `{state_dir}` / `{log_dir}` 在服务与
//! 钩子的 args/env 中统一展开。

use std::path::{Path, PathBuf};

use crate::LauncherConfig;

/// 便携模式标记（放在 console.toml 同目录）：数据目录改为 `<包根>/data`。
pub const PORTABLE_MARKER: &str = "portable.marker";
/// 缺省 app id（决定 per-user 数据目录名与缺省状态目录名）。
pub const DEFAULT_APP_ID: &str = "desktop-console";
/// 旧版默认 app id（升级兼容：旧目录已存在时沿用）。
pub const LEGACY_APP_ID: &str = "rsiot-desktop";

pub const DATA_DIR_PLACEHOLDER: &str = "{data_dir}";
pub const CONFIG_PATH_PLACEHOLDER: &str = "{config_path}";
pub const STATE_DIR_PLACEHOLDER: &str = "{state_dir}";
pub const LOG_DIR_PLACEHOLDER: &str = "{log_dir}";

/// 平台默认的用户数据根目录（不拼 app id）。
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

fn config_dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 解析相对配置目录的路径（绝对路径原样使用）。
pub fn resolve_relative(base: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

/// 生效的应用标识（显式 `[app].id` > 缺省 `desktop-console`）。
pub fn app_id(config: &LauncherConfig) -> &str {
    config
        .app
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(DEFAULT_APP_ID)
}

/// 运行时 Tauri 应用标识的命名空间前缀（`net.iotgit.<[app].id>`）。
pub const RUNTIME_IDENTIFIER_PREFIX: &str = "net.iotgit";

/// 由 `[app].id` 派生 Tauri 应用标识（`net.iotgit.<id>`）；缺省或非法 → `None`（保留编译期默认）。
///
/// 为什么要有它（2026-12-30 实测：两个包无法同时运行）：一套壳二进制打包多个适配包
/// （rs-iot 演示 `rsiot-desktop` / simulator-v2 演示 `simv2-demo-desktop`），而 Tauri 的
/// **单实例互斥量**（tauri-plugin-single-instance 的 windows.rs 按 `app.config().identifier`
/// 建命名互斥量与事件窗口）、**WebView2 用户数据目录**（`app_local_data_dir =
/// local_data_dir/<identifier>`）、**窗口状态文件**（`app_config_dir/<identifier>`）全都按
/// `identifier` 区分。`tauri.conf.json` 里写死的 `net.iotgit.rsiot-desktop` 会让第二个包启动即
/// 命中第一个包的互斥量、把参数转过去后自己退出。所以壳在构建 app 之前用
/// `Context::config_mut().identifier` 改成按包的值（单实例插件在 setup 阶段才读它，改在这里来得及）。
///
/// - 兼容：`rsiot-desktop` → `net.iotgit.rsiot-desktop`，与编译期默认值逐字相同（旧包的
///   WebView2 目录 / 窗口状态 / 单实例身份不变）；`[app].id` 缺省/空 → `None`；
/// - 约束（Tauri identifier 字符集 + D-Bus 总线名规则）：`.` 分段、每段以 ASCII 字母开头，
///   段内只允许 ASCII 字母数字与 `-`。
pub fn runtime_app_identifier(app_id: Option<&str>) -> Option<String> {
    let id = app_id?.trim();
    if id.is_empty() {
        return None;
    }
    let valid = id.split('.').all(|segment| {
        let mut chars = segment.chars();
        matches!(chars.next(), Some(first) if first.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    if !valid {
        return None;
    }
    Some(format!("{RUNTIME_IDENTIFIER_PREFIX}.{id}"))
}

/// 解析数据目录（可注入用户数据根目录，便于测试）：
/// 1. `[app].data_dir` 非空 → 相对配置目录或绝对路径；
/// 2. 配置目录存在 `portable.marker` → `<config_dir>/data`；
/// 3. 否则 `<user_data_home>/<app.id>`（旧目录 `rsiot-desktop` 存在且未显式配置 id 时沿用）。
pub fn data_dir_in(
    config_path: &Path,
    config: &LauncherConfig,
    user_data_home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let base = config_dir(config_path);
    if let Some(explicit) = config
        .app
        .data_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok(resolve_relative(&base, explicit));
    }
    if base.join(PORTABLE_MARKER).is_file() {
        return Ok(base.join("data"));
    }
    let Some(home) = user_data_home else {
        return Err(format!(
            "无法确定数据目录：{base:?} 下无 {PORTABLE_MARKER}，且无法解析用户数据目录\
             （需要 XDG_DATA_HOME/HOME 或 LOCALAPPDATA）；便携使用请在包根放置 {PORTABLE_MARKER}"
        ));
    };
    let configured_id = config
        .app
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    if let Some(id) = configured_id {
        return Ok(home.join(id));
    }
    let legacy = home.join(LEGACY_APP_ID);
    if legacy.is_dir() {
        return Ok(legacy);
    }
    Ok(home.join(DEFAULT_APP_ID))
}

/// 按当前进程环境解析数据目录。
pub fn data_dir(config_path: &Path, config: &LauncherConfig) -> Result<PathBuf, String> {
    data_dir_in(config_path, config, user_data_home())
}

/// 状态目录：显式 `[app].state_dir` > 旧 `.rsiot-desktop` 已存在则沿用 > `.<app.id>`。
pub fn state_dir(config_path: &Path, config: &LauncherConfig) -> PathBuf {
    let base = config_dir(config_path);
    if let Some(explicit) = config
        .app
        .state_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return resolve_relative(&base, explicit);
    }
    let legacy = base.join(format!(".{LEGACY_APP_ID}"));
    if legacy.is_dir() {
        return legacy;
    }
    base.join(format!(".{}", app_id(config)))
}

/// 日志目录：显式 `[app].log_dir` > `<state_dir>/logs`。
pub fn log_dir(config_path: &Path, config: &LauncherConfig) -> PathBuf {
    let base = config_dir(config_path);
    if let Some(explicit) = config
        .app
        .log_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return resolve_relative(&base, explicit);
    }
    state_dir(config_path, config).join("logs")
}

/// 是否需要解析/创建数据目录（惰性：最小通用配置不强制触碰用户目录）：
/// 显式 `[app].data_dir` / `portable.marker` / 服务 args 或 env 使用 `{data_dir}` / 存在钩子。
pub fn needs_data_dir(config_path: &Path, config: &LauncherConfig) -> bool {
    if !config.hooks.is_empty() {
        return true;
    }
    if config
        .app
        .data_dir
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        return true;
    }
    let base = config_dir(config_path);
    if base.join(PORTABLE_MARKER).is_file() {
        return true;
    }
    uses_data_placeholder(config)
}

fn uses_data_placeholder(config: &LauncherConfig) -> bool {
    config.services.iter().any(|service| {
        service
            .args
            .iter()
            .any(|arg| arg.contains(DATA_DIR_PLACEHOLDER))
            || service
                .env
                .values()
                .any(|value| value.contains(DATA_DIR_PLACEHOLDER))
    })
}

/// 占位符展开上下文。
pub struct PlaceholderCtx<'a> {
    pub data_dir: Option<&'a Path>,
    pub config_path: &'a Path,
    pub state_dir: &'a Path,
    pub log_dir: &'a Path,
}

/// 字面替换四个占位符；未识别的花括号原样保留；`data_dir = None` 时 `{data_dir}` 原样保留。
pub fn expand(value: &str, ctx: &PlaceholderCtx<'_>) -> String {
    let mut out = value.to_string();
    if let Some(dir) = ctx.data_dir {
        out = out.replace(DATA_DIR_PLACEHOLDER, &dir.display().to_string());
    }
    out = out.replace(
        CONFIG_PATH_PLACEHOLDER,
        &ctx.config_path.display().to_string(),
    );
    out = out.replace(STATE_DIR_PLACEHOLDER, &ctx.state_dir.display().to_string());
    out = out.replace(LOG_DIR_PLACEHOLDER, &ctx.log_dir.display().to_string());
    out
}
