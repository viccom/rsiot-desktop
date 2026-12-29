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
    switch_profile, system_status, ui_snapshot, LauncherConfig, Progress, ServiceConfig,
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
            // 退路（外壳页拿不到 Tauri IPC 时才会走到，正常路径是壳的 stop_all）：
            // 宿主自己把**全部**服务停掉，含本进程。分两批停，顺序要紧 ——
            // 内核 stop_services 按拓扑逆序遍历（host → rsiot → simulator），一批里把自己
            // 也放进去会先自杀，剩下的 rs-iot/仿真器就成了占端口的孤儿。
            // 停完自己后页面必然失联：窗口重开 exe 会由内嵌引导页重新拉起（b0cd2b3 之后
            // 不再需要「保留宿主才不失联」那个前提）。
            match load_config(&cfg) {
                Ok(config) => {
                    let others = stop_other_ids(&config);
                    let mine = stop_self_ids(&config);
                    let first = if others.is_empty() {
                        Ok(())
                    } else {
                        stop_services(&cfg, Some(&others), &mut progress)
                    };
                    match first {
                        Ok(()) => {
                            if mine.is_empty() {
                                Ok(())
                            } else {
                                stop_services(&cfg, Some(&mine), &mut progress)
                            }
                        }
                        Err(error) => Err(error),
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

/// 本进程（宿主）在服务表里的判定：program 名以 `webapp-host` 起头（`.exe` 由 file_stem 去掉）。
fn is_self(service: &ServiceConfig) -> bool {
    Path::new(&service.program)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .starts_with("webapp-host")
}

/// 「停止全部」第一批：除宿主自己以外的全部服务。
fn stop_other_ids(config: &LauncherConfig) -> Vec<String> {
    config
        .services
        .iter()
        .filter(|service| !is_self(service))
        .map(|service| service.id.clone())
        .collect()
}

/// 「停止全部」第二批（最后一刀）：宿主自己。
fn stop_self_ids(config: &LauncherConfig) -> Vec<String> {
    config
        .services
        .iter()
        .filter(|service| is_self(service))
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

    fn sample_config() -> LauncherConfig {
        LauncherConfig {
            services: vec![
                ServiceConfig {
                    id: "simulator".into(),
                    program: "bin/simulator".into(),
                    ..Default::default()
                },
                ServiceConfig {
                    id: "rsiot".into(),
                    program: "bin/rs-iot".into(),
                    ..Default::default()
                },
                ServiceConfig {
                    id: "host".into(),
                    program: "webapp-host.exe".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    /// 「停止全部」必须覆盖宿主自己（2026-12-29 用户复测：面板停不掉宿主，
    /// 它一直显示「运行中 · 健康 PID …」）。旧实现把宿主整条排除。
    #[test]
    fn stop_all_covers_every_service_including_the_host_itself() {
        let config = sample_config();
        let mut all = stop_other_ids(&config);
        all.extend(stop_self_ids(&config));
        all.sort();
        assert_eq!(
            all,
            vec![
                "host".to_string(),
                "rsiot".to_string(),
                "simulator".to_string()
            ],
            "三个服务都要被停"
        );
    }

    /// 但必须分两批、且宿主在最后一批：内核 `stop_services` 按拓扑逆序遍历，
    /// 同一批里含自己时宿主会第一个死，剩下的 rs-iot / 仿真器漏停成占端口的孤儿。
    #[test]
    fn host_is_stopped_last_never_in_the_first_batch() {
        let config = sample_config();
        let others = stop_other_ids(&config);
        assert!(
            !others.iter().any(|id| id == "host"),
            "第一批不能含宿主：{others:?}"
        );
        assert_eq!(others, vec!["simulator".to_string(), "rsiot".to_string()]);
        assert_eq!(stop_self_ids(&config), vec!["host".to_string()]);
    }

    /// 「自己」的判定要跨平台成立（同一份 console.toml 两端可用：Windows 写
    /// `webapp-host.exe`、Linux 解析成裸名 `webapp-host`）。
    #[test]
    fn self_detection_covers_platform_program_spellings() {
        for program in ["webapp-host", "webapp-host.exe", "./webapp-host.exe"] {
            let service = ServiceConfig {
                id: "h".into(),
                program: program.into(),
                ..Default::default()
            };
            assert!(is_self(&service), "{program} 应识别为宿主");
        }
        for program in ["bin/rs-iot", "bin/simulator.exe", "rsiotctl.exe"] {
            let service = ServiceConfig {
                id: "x".into(),
                program: program.into(),
                ..Default::default()
            };
            assert!(!is_self(&service), "{program} 不该被当成宿主");
        }
    }
}
