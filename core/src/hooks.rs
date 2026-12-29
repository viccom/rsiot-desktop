//! 外部生命周期钩子（`[[hooks]]`，P2-T2.4）：语言无关的外部命令。
//!
//! 契约（设计 §4.2）：
//! - 上下文：env（`DESKTOP_CONFIG_PATH/DATA_DIR/STATE_DIR/LOG_DIR/PROFILE/HOST_BASE/HOOK_ID/HOOK_STAGE/CONTEXT_FILE`）
//!   + `<state_dir>/hook-context.json`（含 `upstreams` 生效上游与 `vars`）；
//! - 输出：stdout/stderr 逐行 → 日志 `<log_dir>/hooks/<id>.log` + `Progress { step: "hook:<id>" }`；
//! - 退出码 0 成功；非 0/超时/启动失败 → 失败（`required = false` 只告警继续，缺省 true 阻断）。

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{paths, LauncherConfig, Progress};

const DEFAULT_TIMEOUT_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookStage {
    PreStart,
    PostStart,
    PreStop,
    PostStop,
}

impl HookStage {
    pub fn as_str(self) -> &'static str {
        match self {
            HookStage::PreStart => "pre_start",
            HookStage::PostStart => "post_start",
            HookStage::PreStop => "pre_stop",
            HookStage::PostStop => "post_stop",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookConfig {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub stage: HookStage,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub required: Option<bool>,
}

impl HookConfig {
    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.id)
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS))
    }

    pub fn is_required(&self) -> bool {
        self.required.unwrap_or(true)
    }
}

/// 钩子上下文：配置路径、数据/状态/日志目录、活动 profile、宿主基址、生效上游与 vars。
struct HookContext {
    config_path: PathBuf,
    data_dir: Option<PathBuf>,
    state_dir: PathBuf,
    log_dir: PathBuf,
    profile: Option<String>,
    host_base: String,
    upstreams: BTreeMap<String, String>,
    vars: serde_json::Value,
}

impl HookContext {
    fn build(config_path: &Path, config: &LauncherConfig, data_dir: Option<&Path>) -> Self {
        let config_path = config_path
            .canonicalize()
            .unwrap_or_else(|_| config_path.to_path_buf());
        let state_dir = paths::state_dir(&config_path, config);
        let log_dir = paths::log_dir(&config_path, config);
        let profile = crate::active_profile(&config_path, config)
            .ok()
            .flatten();
        let listen = config
            .host
            .listen
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "127.0.0.1:21010".to_string());
        let host_base = format!("http://{listen}");
        let upstreams = crate::effective_upstreams(config, profile.as_deref());
        let vars = serde_json::to_value(&config.vars).unwrap_or_else(|_| serde_json::json!({}));
        Self {
            config_path,
            data_dir: data_dir.map(Path::to_path_buf),
            state_dir,
            log_dir,
            profile,
            host_base,
            upstreams,
            vars,
        }
    }

    fn context_file(&self) -> PathBuf {
        self.state_dir.join("hook-context.json")
    }

    fn write_file(&self) -> Result<(), String> {
        fs::create_dir_all(&self.state_dir)
            .map_err(|error| format!("创建状态目录 {} 失败：{error}", self.state_dir.display()))?;
        let payload = serde_json::json!({
            "config_path": self.config_path.display().to_string(),
            "data_dir": self.data_dir.as_ref().map(|p| p.display().to_string()),
            "state_dir": self.state_dir.display().to_string(),
            "log_dir": self.log_dir.display().to_string(),
            "profile": self.profile.clone(),
            "host_base": self.host_base,
            "upstreams": self.upstreams,
            "vars": self.vars,
        });
        let text = serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?;
        let path = self.context_file();
        let temp = path.with_extension("json.tmp");
        write_private(&temp, text.as_bytes())?;
        fs::rename(&temp, &path)
            .map_err(|error| format!("替换 {} 失败：{error}", path.display()))
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| format!("写入 {} 失败：{error}", path.display()))?;
    file.write_all(bytes)
        .map_err(|error| format!("写入 {} 失败：{error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// 执行某一 stage 的全部钩子（按声明顺序）。`required` 失败阻断并返回 Err。
pub fn run_stage(
    config_path: &Path,
    config: &LauncherConfig,
    stage: HookStage,
    data_dir: Option<&Path>,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let stage_hooks: Vec<&HookConfig> = config
        .hooks
        .iter()
        .filter(|hook| hook.stage == stage)
        .collect();
    if stage_hooks.is_empty() {
        return Ok(());
    }
    let ctx = HookContext::build(config_path, config, data_dir);
    ctx.write_file()?;
    for hook in stage_hooks {
        if let Err(error) = run_one(config_path, &ctx, hook, progress) {
            if hook.is_required() {
                return Err(error);
            }
            progress(Progress {
                step: format!("hook:{}", hook.id),
                message: format!("钩子 {} 失败（非致命，继续）：{error}", hook.display_name()),
                ready: false,
            });
        }
    }
    Ok(())
}

/// 单独执行一个钩子（CLI `rsiotctl hook <id>`）：失败一律返回 Err。
pub fn run_hook_by_id(
    config_path: &Path,
    config: &LauncherConfig,
    id: &str,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let hook = config
        .hooks
        .iter()
        .find(|hook| hook.id == id)
        .ok_or_else(|| format!("未知钩子 id：{id}"))?;
    let data_dir = if paths::needs_data_dir(config_path, config) {
        Some(paths::data_dir(config_path, config)?)
    } else {
        None
    };
    let ctx = HookContext::build(config_path, config, data_dir.as_deref());
    ctx.write_file()?;
    run_one(config_path, &ctx, hook, progress)
}

fn run_one(
    config_path: &Path,
    ctx: &HookContext,
    hook: &HookConfig,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let program = crate::resolve_program(config_path, &hook.program);
    let cwd = match hook
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(dir) => paths::resolve_relative(&crate::config_dir(config_path), dir),
        None => crate::config_dir(config_path),
    };
    let placeholders = paths::PlaceholderCtx {
        data_dir: ctx.data_dir.as_deref(),
        config_path: &ctx.config_path,
        state_dir: &ctx.state_dir,
        log_dir: &ctx.log_dir,
    };
    let args: Vec<String> = hook
        .args
        .iter()
        .map(|arg| paths::expand(arg, &placeholders))
        .collect();

    let log_path = ctx.log_dir.join("hooks").join(format!("{}.log", hook.id));
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建钩子日志目录 {} 失败：{error}", parent.display()))?;
    }
    let mut log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| format!("打开钩子日志 {} 失败：{error}", log_path.display()))?;

    let mut command = Command::new(&program);
    command
        .args(&args)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("DESKTOP_CONFIG_PATH", ctx.config_path.display().to_string())
        .env(
            "DESKTOP_DATA_DIR",
            ctx.data_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        )
        .env("DESKTOP_STATE_DIR", ctx.state_dir.display().to_string())
        .env("DESKTOP_LOG_DIR", ctx.log_dir.display().to_string())
        .env("DESKTOP_PROFILE", ctx.profile.clone().unwrap_or_default())
        .env("DESKTOP_HOST_BASE", &ctx.host_base)
        .env("DESKTOP_HOOK_ID", &hook.id)
        .env("DESKTOP_HOOK_STAGE", hook.stage.as_str())
        .env(
            "DESKTOP_CONTEXT_FILE",
            ctx.context_file().display().to_string(),
        );
    for (key, value) in &hook.env {
        command.env(key, paths::expand(value, &placeholders));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command.spawn().map_err(|error| {
        format!(
            "启动钩子 {} 失败（{}）：{error}",
            hook.display_name(),
            program.display()
        )
    })?;
    let pid = child.id();
    let (tx, rx) = mpsc::channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        spawn_pump(stdout, tx.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_pump(stderr, tx.clone());
    }
    drop(tx);

    let step = format!("hook:{}", hook.id);
    let deadline = Instant::now() + hook.timeout();
    let mut tail: VecDeque<String> = VecDeque::new();
    let mut timed_out = false;
    let status = loop {
        drain_lines(&rx, &step, &mut log_file, &mut tail, progress);
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    crate::kill_pid_tree(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(30));
            }
            Err(error) => {
                return Err(format!("等待钩子 {} 失败：{error}", hook.display_name()))
            }
        }
    };

    // 子进程退出后把管道里剩余的行读完（有界，防孙进程持有管道导致挂死）。
    let drain_deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(line) => handle_line(&line, &step, &mut log_file, &mut tail, progress),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if Instant::now() >= drain_deadline {
            break;
        }
    }

    if timed_out {
        return Err(format!(
            "钩子 {} 执行超时（{} ms），已终止；日志：{}",
            hook.display_name(),
            hook.timeout().as_millis(),
            log_path.display()
        ));
    }
    let Some(status) = status else {
        return Err(format!("钩子 {} 未返回退出状态", hook.display_name()));
    };
    if status.success() {
        return Ok(());
    }
    let code = status
        .code()
        .map(|code| code.to_string())
        .unwrap_or_else(|| "signal".to_string());
    let tail_text = tail.iter().cloned().collect::<Vec<_>>().join(" | ");
    Err(format!(
        "钩子 {} 失败（退出码 {code}）；日志：{}；输出：{tail_text}",
        hook.display_name(),
        log_path.display()
    ))
}

fn spawn_pump<R: Read + Send + 'static>(reader: R, tx: Sender<String>) {
    thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            match line {
                Ok(line) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn handle_line(
    line: &str,
    step: &str,
    log_file: &mut fs::File,
    tail: &mut VecDeque<String>,
    progress: &mut dyn FnMut(Progress),
) {
    let _ = writeln!(log_file, "{line}");
    tail.push_back(line.to_string());
    if tail.len() > 5 {
        tail.pop_front();
    }
    progress(Progress {
        step: step.to_string(),
        message: line.to_string(),
        ready: false,
    });
}

fn drain_lines(
    rx: &Receiver<String>,
    step: &str,
    log_file: &mut fs::File,
    tail: &mut VecDeque<String>,
    progress: &mut dyn FnMut(Progress),
) {
    while let Ok(line) = rx.try_recv() {
        handle_line(&line, step, log_file, tail, progress);
    }
}
