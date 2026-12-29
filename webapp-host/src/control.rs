//! 宿主同源控制面（`/__ctl/*`）：把桌面壳需要的进程编排暴露成 HTTP，供**宿主托管的外壳页**
//!（`/__shell`）调用。这样外壳页与 HMI/管理台内容**同源**——彻底消除「Tauri 内嵌壳(tauri.localhost)
//! + iframe(127.0.0.1)」的跨站问题（跨站导致 SameSite=Lax 会话 cookie 不发送 → SSE 401）。
//!
//! 逻辑与 Tauri 命令同源：全部委托 `rsiot-desktop-core`（与 `rsiotctl` 同一套函数），宿主只做
//! JSON 包装 + 一个 UI 任务态（start/stop 的进度）。仅监听回环（宿主本就 127.0.0.1:21010）。
//!
//! 「停止全部」= **常驻控制台**语义（方案 2，2026-12-29 用户裁决）：只停除宿主以外的后台服务，
//! 宿主自己不停——外壳页正是它提供的，停了页面即成僵尸。全停靠关窗（`close_behavior = "stop"`）
//! 或 CLI `rsiotctl stop`。
//!
//! 「完全退出」（面板按钮）= 宿主只写一个标记文件（[`request_exit`]），由壳的后台线程消费后
//! 走关窗全停同一条路径——远程页不能 invoke 自定义命令，文件是本机能测、真机不依赖 IPC 的通道。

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
    active_profile, effective_rsiot_base, is_resident, load_config, request_exit, start_services,
    stop_services, switch_profile, system_status, ui_snapshot, LauncherConfig, Progress,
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

/// 面板「完全退出」：只落标记，不停任何服务、不返回任务——真正的全停与退出由壳执行
///（壳看到标记后 `stop_services(None)` + exit，页面随宿主一起消失是预期）。
async fn exit_handler(State(ctl): State<Ctl>) -> Response {
    let cfg = ctl.config_path.clone();
    match tokio::task::spawn_blocking(move || request_exit(&cfg)).await {
        Ok(Ok(())) => Json(json!({"status": "accepted"})).into_response(),
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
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
            // 只停**非常驻**服务（rs-iot / 仿真器…），宿主自己留着——外壳页就是本进程提供的。
            // 内核 `stop_services` 按拓扑逆序遍历，宿主不在名单里就不会有「先自杀、漏停别人」
            // 的问题，也不需要分两批。
            match load_config(&cfg) {
                Ok(config) => {
                    let ids = stop_managed_ids(&config);
                    // 内核把空名单当「全部」（含宿主）：没有可停的后台服务时必须跳过。
                    if ids.is_empty() {
                        Ok(())
                    } else {
                        stop_services(&cfg, Some(&ids), &mut progress)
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

/// 「停止全部」要停的服务：除常驻控制台（webapp-host）以外的全部。
/// 常驻判定用内核的 [`is_resident`]（program 文件名以 `webapp-host` 起头），与 `status.resident`
/// 同一来源——列表里不显示谁，就不停谁。
fn stop_managed_ids(config: &LauncherConfig) -> Vec<String> {
    config
        .services
        .iter()
        .filter(|service| !is_resident(service))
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
        .route("/exit", post(exit_handler))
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
                    program: "bin/webapp-host.exe".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    /// 方案 2（2026-12-29 用户裁决）：「停止全部」只停后台进程（rs-iot / 仿真器），
    /// 常驻控制台（webapp-host）**永不在停止名单里**——它一停外壳页就成僵尸
    /// （真机事故：用户「既不能启动也不能停止」，复盘 §九）。
    #[test]
    fn stop_all_never_includes_the_resident_console() {
        let ids = stop_managed_ids(&sample_config());
        assert!(
            !ids.iter().any(|id| id == "host"),
            "常驻控制台不能被停：{ids:?}"
        );
        assert_eq!(ids, vec!["simulator".to_string(), "rsiot".to_string()]);
    }

    /// 但除宿主外的每一个后台服务都要停——不能因为「保留宿主」把别人也漏掉。
    #[test]
    fn stop_all_covers_every_non_resident_service() {
        let mut config = sample_config();
        config.services.push(ServiceConfig {
            id: "extra".into(),
            program: "bin/other-daemon".into(),
            ..Default::default()
        });
        let mut ids = stop_managed_ids(&config);
        ids.sort();
        assert_eq!(
            ids,
            vec![
                "extra".to_string(),
                "rsiot".to_string(),
                "simulator".to_string()
            ]
        );
    }

    /// 只有宿主时名单为空——调用方据此跳过（内核把空名单当「全部」，会把宿主也停掉）。
    #[test]
    fn resident_only_config_yields_an_empty_stop_list() {
        let config = LauncherConfig {
            services: vec![ServiceConfig {
                id: "host".into(),
                program: "bin/webapp-host.exe".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(stop_managed_ids(&config).is_empty());
    }

    /// 常驻判定要跨平台成立（同一份 console.toml 两端可用：Windows 写 `webapp-host.exe`、
    /// Linux 解析成裸名 `webapp-host`），且不被 bin/ 里其他可执行文件误伤。
    #[test]
    fn resident_detection_covers_platform_program_spellings() {
        for program in [
            "webapp-host",
            "webapp-host.exe",
            "bin/webapp-host.exe",
            "bin/webapp-host",
        ] {
            let service = ServiceConfig {
                id: "h".into(),
                program: program.into(),
                ..Default::default()
            };
            assert!(is_resident(&service), "{program} 应识别为常驻控制台");
        }
        for program in [
            "bin/rs-iot",
            "bin/simulator.exe",
            "bin/rsiotctl.exe",
            "rsiotctl.exe",
        ] {
            let service = ServiceConfig {
                id: "x".into(),
                program: program.into(),
                ..Default::default()
            };
            assert!(!is_resident(&service), "{program} 不该被当成常驻控制台");
        }
    }
}
