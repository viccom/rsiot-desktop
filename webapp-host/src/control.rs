//! 宿主同源控制面（`/__ctl/*`）：把桌面壳需要的进程编排暴露成 HTTP，供**宿主托管的外壳页**
//!（`/__shell`）调用。这样外壳页与 HMI/管理台内容**同源**——彻底消除「Tauri 内嵌壳(tauri.localhost)
//! + iframe(127.0.0.1)」的跨站问题（跨站导致 SameSite=Lax 会话 cookie 不发送 → SSE 401）。
//!
//! 逻辑与 Tauri 命令同源：全部委托 `rsiot-desktop-core`（与 `rsiotctl` 同一套函数），宿主只做
//! JSON 包装 + 一个 UI 任务态（start/stop 的进度）。仅监听回环（宿主本就 127.0.0.1:21010）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rsiot_desktop_core::first_run;
use rsiot_desktop_core::{
    active_profile, effective_rsiot_base, load_config, start_services, stop_services,
    switch_profile, system_status, ui_snapshot, LauncherConfig, Progress,
};
use serde::Serialize;
use serde_json::json;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// UI 任务态（与 Tauri 壳的 Task 同形；外壳页轮询它显示「启动中 · 第 N 步」）。
#[derive(Debug, Clone, Serialize, Default)]
pub struct Task {
    pub running: bool,
    pub kind: String,
    pub step: String,
    pub message: String,
    pub outcome: String,
    pub step_since: u64,
    pub ready: bool,
}

impl Task {
    fn begin(&mut self, kind: &str, message: impl Into<String>) {
        self.running = true;
        self.kind = kind.to_string();
        self.step = kind.to_string();
        self.message = message.into();
        self.outcome.clear();
        self.ready = false;
        self.step_since = now_secs();
    }
    fn step(&mut self, step: &str, message: &str, ready: bool) {
        if self.step != step {
            self.step = step.to_string();
            self.step_since = now_secs();
        }
        self.message = message.to_string();
        if ready {
            self.ready = true;
        }
    }
    fn finish(&mut self, ok: bool, message: impl Into<String>) {
        self.running = false;
        self.outcome = if ok { "ok".into() } else { "err".into() };
        self.message = message.into();
    }
}

/// 控制面状态：配置文件路径 + 单一 UI 任务态。
pub struct ControlState {
    pub config_path: PathBuf,
    pub task: Mutex<Task>,
}

impl ControlState {
    pub fn new(config_path: PathBuf) -> Self {
        Self {
            config_path,
            task: Mutex::new(Task::default()),
        }
    }
}

type Ctl = Arc<ControlState>;

fn snapshot(cfg: &Path) -> Result<serde_json::Value, String> {
    let snap = ui_snapshot(cfg)?;
    let mut value = serde_json::to_value(&snap).map_err(|e| e.to_string())?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("credentials".into(), initial_credentials(cfg)?);
    }
    Ok(value)
}

/// 首启凭据（随机口令形态、回环核心才有；固定口令形态 [app] admin_password → null）。
fn initial_credentials(cfg: &Path) -> Result<serde_json::Value, String> {
    let config = load_config(cfg)?;
    if !config.app.first_run || config.app.admin_password.is_some() {
        return Ok(serde_json::Value::Null);
    }
    let profile = active_profile(cfg, &config)?;
    if !first_run::is_loopback_base(&effective_rsiot_base(&config, profile.as_deref())) {
        return Ok(serde_json::Value::Null);
    }
    let creds_path = first_run::data_dir(cfg, &config)?.join("credentials.json");
    match first_run::read_credentials(&creds_path)? {
        Some((username, password)) => Ok(json!({
            "username": username,
            "password": password,
            "path": creds_path.display().to_string(),
        })),
        None => Ok(serde_json::Value::Null),
    }
}

async fn snapshot_handler(State(ctl): State<Ctl>) -> Response {
    let cfg = ctl.config_path.clone();
    match tokio::task::spawn_blocking(move || snapshot(&cfg)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn status_handler(State(ctl): State<Ctl>) -> Response {
    let cfg = ctl.config_path.clone();
    match tokio::task::spawn_blocking(move || system_status(&cfg)).await {
        Ok(Ok(items)) => Json(json!({ "services": items })).into_response(),
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn task_handler(State(ctl): State<Ctl>) -> Response {
    let task = ctl.task.lock().map(|t| t.clone()).unwrap_or_default();
    Json(task).into_response()
}

async fn start_handler(State(ctl): State<Ctl>) -> Response {
    spawn_task(ctl, "start")
}

async fn stop_handler(State(ctl): State<Ctl>) -> Response {
    spawn_task(ctl, "stop")
}

/// start/stop：互斥（已在跑 → 409），后台 spawn_blocking 跑核心 fn，进度写回 task。
fn spawn_task(ctl: Ctl, kind: &'static str) -> Response {
    {
        let mut task = ctl.task.lock().unwrap();
        if task.running {
            return (StatusCode::CONFLICT, "已有任务在进行").into_response();
        }
        task.begin(
            kind,
            if kind == "stop" {
                "停止服务…"
            } else {
                "启动服务…"
            },
        );
    }
    let cfg = ctl.config_path.clone();
    let ctl2 = ctl.clone();
    tokio::task::spawn_blocking(move || {
        let mut progress = |p: Progress| {
            if let Ok(mut task) = ctl2.task.lock() {
                task.step(&p.step, &p.message, p.ready);
            }
        };
        let result = if kind == "stop" {
            // 宿主托管的外壳页里点「停止全部」：**保留 webapp-host 自身**，否则页面所在的
            // HTTP 服务被停掉，界面立刻失联、也无法再点「启动」（死锁）。彻底停止（含宿主）
            // 走 `rsiotctl stop` 或关闭窗口（close_behavior = stop）。
            match load_config(&cfg) {
                Ok(config) => {
                    let targets = stop_target_ids(&config);
                    if targets.is_empty() {
                        Ok(())
                    } else {
                        stop_services(&cfg, Some(&targets), &mut progress)
                    }
                }
                Err(error) => Err(error),
            }
        } else {
            start_services(&cfg, None, &mut progress)
        };
        if let Ok(mut task) = ctl2.task.lock() {
            match result {
                Ok(()) => task.finish(true, "完成"),
                Err(error) => task.finish(false, error),
            }
        }
    });
    Json(json!({"status": "accepted"})).into_response()
}

#[derive(serde::Deserialize)]
struct ProfileReq {
    name: String,
}

async fn profile_handler(State(ctl): State<Ctl>, Json(req): Json<ProfileReq>) -> Response {
    let cfg = ctl.config_path.clone();
    match tokio::task::spawn_blocking(move || switch_profile(&cfg, &req.name)).await {
        Ok(Ok(report)) => {
            Json(serde_json::to_value(&report).unwrap_or(serde_json::Value::Null)).into_response()
        }
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn dismiss_credentials_handler(State(ctl): State<Ctl>) -> Response {
    let path = ctl.config_path.clone();
    match tokio::task::spawn_blocking(move || -> Result<(), String> {
        let config = load_config(&path)?;
        if !config.app.first_run {
            return Ok(());
        }
        let creds_path = first_run::data_dir(&path, &config)?.join("credentials.json");
        match std::fs::remove_file(&creds_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("删除 {} 失败：{e}", creds_path.display())),
        }
    })
    .await
    {
        Ok(Ok(())) => Json(json!({"status": "ok"})).into_response(),
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

/// 「停止全部」的目标服务：除 webapp-host 自身之外的全部服务。
fn stop_target_ids(config: &LauncherConfig) -> Vec<String> {
    config
        .services
        .iter()
        .filter(|service| {
            let stem = Path::new(&service.program)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("");
            !stem.starts_with("webapp-host")
        })
        .map(|service| service.id.clone())
        .collect()
}

/// 控制面路由（宿主挂到 `/__ctl`）。
pub fn router(cfg: PathBuf) -> Router {
    let ctl: Ctl = Arc::new(ControlState::new(cfg));
    Router::new()
        .route("/snapshot", get(snapshot_handler))
        .route("/status", get(status_handler))
        .route("/task", get(task_handler))
        .route("/start", post(start_handler))
        .route("/stop", post(stop_handler))
        .route("/profile", post(profile_handler))
        .route("/credentials/dismiss", post(dismiss_credentials_handler))
        .with_state(ctl)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsiot_desktop_core::ServiceConfig;

    #[test]
    fn stop_targets_never_include_webapp_host_itself() {
        let config = LauncherConfig {
            services: vec![
                ServiceConfig { id: "rsiot".into(), program: "bin/rs-iot".into(), ..Default::default() },
                ServiceConfig { id: "host".into(), program: "webapp-host.exe".into(), ..Default::default() },
                ServiceConfig { id: "simulator".into(), program: "bin/simulator".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let targets = stop_target_ids(&config);
        assert_eq!(targets, vec!["rsiot".to_string(), "simulator".to_string()]);
        assert!(!targets.iter().any(|id| id == "host"));
    }
}
