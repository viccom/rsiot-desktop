//! rsiot-desktop Tauri shell (generic orchestration shell).
//!
//! The shell owns **no** process-management logic: every button calls
//! [`rsiot_desktop_core`] (the same code the `rsiotctl` binary uses) and
//! then switches the web entry. All `#[tauri::command]`s are `async fn`; blocking
//! work (config reads, process probes, health checks, child reaping) runs
//! inside `tauri::async_runtime::spawn_blocking`.
//!
//! 单窗口（TCA-T7 / D16）：`main` 窗口 = 外壳页（顶栏 + 单 iframe + 服务抽屉）。
//! `open_web_entry` 校验服务就绪后以 `web-entry` 事件回发，外壳页只改 iframe src
//! （三套前端同源 → 共享登录 cookie 与 SSE）；不再为新入口叠第二个 WebView 窗口。
//! 首启凭据：`<data_dir>/credentials.json`（由适配钩子写入）由 `initial_credentials` 读出、
//! 外壳页展示，`dismiss_credentials` 在用户勾选「已改密」后删除；文件不存在即不弹口令框。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rsiot_desktop_core::credentials;
use rsiot_desktop_core::web_origin::same_web_origin;
use rsiot_desktop_core::{
    exit_request_path, load_config, resolve_config_path, start_services, stop_services,
    switch_profile, system_status, ui_snapshot, CloseBehavior, ProfileSwitchReport, Progress,
    ServiceStatus, UiSnapshot, WebEntryView,
};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::NewWindowResponse;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// Set once the close button has started the shutdown sequence so repeated
/// clicks cannot enqueue a second stop.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// Read once at startup. Re-reading the file on every exit event would let a
/// config edited while running make the UI text and the real behaviour
/// disagree.
static CLOSE_BEHAVIOR: OnceLock<CloseBehavior> = OnceLock::new();

/// Every web entry shares one window: clicking another entry navigates the
/// existing window instead of stacking a second popup.
const WEB_WINDOW_LABEL: &str = "web";

#[derive(Default)]
pub struct AppState(pub Arc<Mutex<Task>>);

#[derive(Clone, Default, Serialize)]
pub struct Task {
    pub running: bool,
    pub kind: String,
    pub step: String,
    pub message: String,
    pub outcome: String,
    /// Start of the *current step*, so the UI can show per-step elapsed time.
    pub step_since: u64,
    /// A service is already listening: the web entries may be opened before
    /// the whole task finishes.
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

    fn step(&mut self, step: &str, message: &str) {
        if self.step != step {
            self.step_since = now_secs();
        }
        self.step = step.to_string();
        self.message = message.to_string();
    }

    fn finish(&mut self, ok: bool, message: impl Into<String>) {
        self.running = false;
        self.outcome = if ok { "ok" } else { "failed" }.to_string();
        self.message = message.into();
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn task_state(app: &tauri::AppHandle) -> Task {
    app.state::<AppState>()
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn update_task(app: &tauri::AppHandle, update: impl FnOnce(&mut Task)) {
    let state = app.state::<AppState>();
    let mut task = state
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    update(&mut task);
}

/// Check-and-set in a single lock.
///
/// Two separate locks (read `running`, then write `begin`) let two concurrent
/// invokes both pass the guard and start two orchestrations.
fn try_begin(app: &tauri::AppHandle, kind: &str, message: impl Into<String>) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut task = state
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if task.running {
        return Err("已有任务在执行".to_string());
    }
    task.begin(kind, message);
    Ok(())
}

fn config_path() -> Result<PathBuf, String> {
    resolve_config_path(None, false)
}

/// 关窗全停（`close_behavior = stop`）。
///
/// 内核的编排锁是 fail-fast 的：用户刚在面板点过「启动核心链」/「停止全部」时，宿主进程正持锁
/// 跑任务，这时 `stop_services` 会立刻报「另一个编排器正在运行」。旧代码 `let _ =` 吞掉这个错
/// 再 `exit(0)`，结果是**窗口没了、后台还在跑**（2026-12-29 复审发现）。对这一个瞬时错误做有界
/// 重试等锁释放；其它错误原样返回，由调用方记录（仍退出，但不再静默）。
fn stop_all_before_exit(path: &Path, mut progress: impl FnMut(Progress)) -> Result<(), String> {
    const LOCK_BUSY: &str = "另一个编排器正在运行";
    const RETRY_EVERY: Duration = Duration::from_millis(500);
    // 上限取最坏情况：一条核心链 start 的超时之和（30+30+20s）再留余量。
    const RETRY_DEADLINE: Duration = Duration::from_secs(120);
    let deadline = Instant::now() + RETRY_DEADLINE;
    loop {
        match stop_services(path, None, &mut progress) {
            Ok(()) => return Ok(()),
            Err(error) if error.contains(LOCK_BUSY) && Instant::now() < deadline => {
                std::thread::sleep(RETRY_EVERY);
            }
            Err(error) => return Err(error),
        }
    }
}

/// 宿主基址（host.toml 的 [host].listen）——同源判断基准，也是引导页就绪后
/// 顶层窗口要导航到的宿主外壳页 origin（`http://<listen>/__shell`）。
fn desktop_host_base() -> String {
    resolve_config_path(None, false)
        .ok()
        .and_then(|path| load_config(&path).ok())
        .and_then(|config| config.host.listen.clone())
        .map(|listen| format!("http://{listen}"))
        .unwrap_or_else(|| "http://127.0.0.1:21010".to_string())
}

/// 「完全退出」= 停止全部后台服务（含 Web 宿主）并退出壳。三个入口共用这一条路：
/// 关窗（`close_behavior = stop`）、托盘右键「完全退出」、面板按钮（宿主落标记 → 壳轮询消费）。
/// `STOPPING` 保证连点只排一次。
fn exit_app(app: &tauri::AppHandle) {
    if STOPPING.swap(true, Ordering::SeqCst) {
        return;
    }
    update_task(app, |task| task.begin("stop", "正在停止全部后台服务…"));
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let outcome = match config_path() {
            Ok(path) => {
                let handle = handle.clone();
                stop_all_before_exit(&path, move |progress| report(&handle, &progress, false))
            }
            Err(error) => Err(error),
        };
        match outcome {
            Ok(()) => update_task(&handle, |task| task.finish(true, "服务已停止，正在退出")),
            Err(error) => update_task(&handle, |task| {
                task.finish(false, format!("停止后台服务失败（仍将退出）：{error}"))
            }),
        }
        handle.exit(0);
    });
}

/// 托盘左键 / 菜单「显示/隐藏」：可见 → 隐藏；隐藏或最小化 → 显示并聚焦。
fn toggle_main_window(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
    } else {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 面板「完全退出」的消费端：外壳页是远程页、不能 invoke 自定义命令，按钮只让宿主落
/// `<state_dir>/exit.requested`；这里每 500ms 看一眼，见到就删掉并走 `exit_app`。
/// 启动时先清陈旧标记——上次壳被强杀没消费掉的话，不能让这次一开即退。
fn spawn_exit_watcher(handle: tauri::AppHandle) {
    std::thread::spawn(move || {
        let Ok(path) = config_path() else {
            return;
        };
        let Ok(marker) = exit_request_path(&path) else {
            return;
        };
        let _ = std::fs::remove_file(&marker);
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if !marker.exists() {
                continue;
            }
            let _ = std::fs::remove_file(&marker);
            exit_app(&handle);
            return;
        }
    });
}

/// 启动时从 console.toml 读取的界面配置（解析失败一律回落缺省值，不阻止启动）。
struct StartupUi {
    title: String,
    icon: Option<tauri::image::Image<'static>>,
    window: rsiot_desktop_core::WindowConfig,
    tray_show: String,
    tray_quit: String,
}

impl Default for StartupUi {
    fn default() -> Self {
        Self {
            title: "Desktop Console".to_string(),
            icon: None,
            window: rsiot_desktop_core::WindowConfig::default(),
            tray_show: "显示/隐藏".to_string(),
            tray_quit: "完全退出".to_string(),
        }
    }
}

fn startup_ui() -> StartupUi {
    let mut ui = StartupUi::default();
    let Ok(path) = resolve_config_path(None, false) else {
        return ui;
    };
    let Ok(config) = load_config(&path) else {
        return ui;
    };
    if let Some(title) = config
        .app
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        ui.title = title.to_string();
    }
    let shell = rsiot_desktop_core::shell_view(&config);
    if let Some(label) = shell.labels.get("tray_show") {
        ui.tray_show = label.clone();
    }
    if let Some(label) = shell.labels.get("tray_quit") {
        ui.tray_quit = label.clone();
    }
    if let Some(rel) = config
        .app
        .icon
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let base = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let icon_path = {
            let candidate = PathBuf::from(rel);
            if candidate.is_absolute() {
                candidate
            } else {
                base.join(candidate)
            }
        };
        match tauri::image::Image::from_path(&icon_path) {
            Ok(image) => ui.icon = Some(image),
            Err(error) => eprintln!(
                "[rsiot-desktop] 加载图标 {} 失败（回落内嵌图标）：{error}",
                icon_path.display()
            ),
        }
    }
    ui.window = config.app.window;
    ui
}

/// 托盘（仅 `close_behavior = tray`）：图标取 `[app].icon`（缺省内嵌图标）；右键菜单
/// 【显示/隐藏，完全退出】（文案取 `[shell.labels].tray_show/tray_quit`）；左键切换显示/隐藏。
fn setup_tray(app: &tauri::App, ui: &StartupUi) -> tauri::Result<()> {
    let show_hide = MenuItem::with_id(app, "toggle", ui.tray_show.as_str(), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", ui.tray_quit.as_str(), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_hide, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip(format!("{}：左键显示/隐藏，右键菜单", ui.title))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "toggle" => toggle_main_window(app),
            "quit" => exit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = ui.icon.clone() {
        builder = builder.icon(icon);
    } else if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn service_ready(entry: &WebEntryView) -> Result<(), String> {
    let Some(service) = &entry.service else {
        return Ok(());
    };
    let status = system_status(&config_path()?)?;
    let Some(item) = status.iter().find(|item| item.id == *service) else {
        return Err(format!("web entry {} 引用了未知服务 {service}", entry.id));
    };
    if !item.alive {
        return Err(format!("服务 {} 未运行：请先点「启动」", item.name));
    }
    if !item.healthy {
        return Err(format!(
            "服务 {} 已启动但健康检查未通过（{}）",
            item.name,
            item.health.as_deref().unwrap_or("-")
        ));
    }
    Ok(())
}

/// Forwards orchestrator progress into the shared task state.
fn report(app: &tauri::AppHandle, progress: &Progress, track_ready: bool) {
    update_task(app, |task| {
        task.step(&progress.step, &progress.message);
        if track_ready && progress.ready {
            task.ready = true;
        }
    });
}

#[tauri::command]
async fn snapshot() -> Result<UiSnapshot, String> {
    tauri::async_runtime::spawn_blocking(|| ui_snapshot(&config_path()?))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn services_status() -> Result<Vec<ServiceStatus>, String> {
    tauri::async_runtime::spawn_blocking(|| system_status(&config_path()?))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn task_state_cmd(app: tauri::AppHandle) -> Result<Task, String> {
    Ok(task_state(&app))
}

#[tauri::command]
async fn start(app: tauri::AppHandle, ids: Option<Vec<String>>) -> Result<(), String> {
    try_begin(&app, "start", "启动服务…（首次可能需要数十秒）")?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = match config_path() {
            Ok(path) => start_services(&path, ids.as_deref(), &mut |progress| {
                report(&handle, &progress, true);
            }),
            Err(error) => Err(error),
        };
        update_task(&handle, |task| match &result {
            Ok(()) => {
                // 保留最后一条进度（核心链就绪后还有「管理员口令…」「演示工程…」两条），
                // 别用一句笼统的「全部服务已就绪」把它盖掉——演示播种失败要在界面上看得见。
                let detail = task.message.trim().to_string();
                let message = if detail.is_empty() {
                    "全部服务已就绪".to_string()
                } else {
                    format!("全部服务已就绪 · {detail}")
                };
                task.finish(true, message);
            }
            Err(error) => task.finish(false, error.clone()),
        });
    });
    Ok(())
}

#[tauri::command]
async fn stop(app: tauri::AppHandle, ids: Option<Vec<String>>) -> Result<(), String> {
    try_begin(&app, "stop", "停止服务…")?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = match config_path() {
            Ok(path) => stop_services(&path, ids.as_deref(), &mut |progress| {
                report(&handle, &progress, false);
            }),
            Err(error) => Err(error),
        };
        update_task(&handle, |task| match &result {
            Ok(()) => task.finish(true, "全部服务已停止"),
            Err(error) => task.finish(false, error.clone()),
        });
    });
    Ok(())
}

/// 引导页在宿主就绪后调用：把**顶层窗口**导航到宿主同源外壳页 `/__shell`。
/// 冷启动时窗口先加载内嵌引导页（tauri.localhost，不依赖宿主），因此不会出现
/// 「127.0.0.1 拒绝连接」；到这一步宿主 21010 已在监听，导航后页面与 iframe 同源。
#[tauri::command]
async fn enter_shell(app: tauri::AppHandle) -> Result<(), String> {
    let url: tauri::Url = format!("{}/__shell?booted=1", desktop_host_base())
        .parse()
        .map_err(|e| format!("外壳页地址非法：{e}"))?;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main 窗口不存在".to_string())?;
    window.navigate(url).map_err(|error| error.to_string())
}

/// Iron rule 1: building a window must happen inside an `async` command, and
/// every blocking step (config, process enumeration, health probe) must run in
/// `spawn_blocking`.
#[tauri::command]
async fn open_web_entry(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let entry = tauri::async_runtime::spawn_blocking(move || {
        let snapshot = ui_snapshot(&config_path()?)?;
        let entry = snapshot
            .web_entries
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
            .ok_or_else(|| format!("未知 web entry：{id}"))?;
        service_ready(&entry)?;
        Ok::<WebEntryView, String>(entry)
    })
    .await
    .map_err(|error| error.to_string())??;

    // 单窗口：外壳页（main）用 iframe 承载所有入口，服务就绪后只发事件让它切换 src。
    app.emit("web-entry", entry.clone())
        .map_err(|error| error.to_string())?;
    if app.get_webview_window("main").is_some() {
        return Ok(());
    }
    // 退路：main 窗口不存在（不应发生——壳是唯一窗口）时才另开 WebView 窗口。
    let url: tauri::Url = entry
        .url
        .parse()
        .map_err(|_| format!("地址非法：{}", entry.url))?;
    if let Some(window) = app.get_webview_window(WEB_WINDOW_LABEL) {
        window.navigate(url).map_err(|error| error.to_string())?;
        let _ = window.set_title(&entry.title);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    let entry_url = entry.url.clone();
    let new_window_app = app.clone();
    WebviewWindowBuilder::new(&app, WEB_WINDOW_LABEL, WebviewUrl::External(url))
        .title(&entry.title)
        .inner_size(1440.0, 900.0)
        .min_inner_size(1024.0, 640.0)
        .center()
        // HMI pages use `window.open` for editor previews and list actions.
        // Tauri rejects new windows by default; route same-origin requests
        // through the one existing `web` window instead. External requests
        // stay denied so the shell never opens an untracked WebView.
        .on_new_window(move |requested, _features| {
            if same_web_origin(&entry_url, requested.as_str()) {
                if let Some(window) = new_window_app.get_webview_window(WEB_WINDOW_LABEL) {
                    if let Err(error) = window.navigate(requested) {
                        eprintln!("[rsiot-desktop] navigate new web link failed: {error}");
                    }
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            NewWindowResponse::Deny
        })
        .build()
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// 首启凭据（`<data_dir>/credentials.json` 存在即返回；由适配钩子写入，口令只进内存不写日志）。
#[tauri::command]
async fn initial_credentials() -> Result<Option<credentials::Credentials>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let path = config_path()?;
        let config = load_config(&path)?;
        credentials::read(&path, &config)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 切换 profile（D6）：写活动 profile、停掉被跳过的服务、重启需重载的服务（如宿主）；前端随后重载。
#[tauri::command]
async fn set_profile(name: String) -> Result<ProfileSwitchReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = config_path()?;
        switch_profile(&path, &name)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 用户勾选「已修改管理员密码」后删除凭据文件（幂等：不存在即成功）。
#[tauri::command]
async fn dismiss_credentials() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        let path = config_path()?;
        let config = load_config(&path)?;
        credentials::dismiss(&path, &config)
    })
    .await
    .map_err(|error| error.to_string())?
}

pub fn run() {
    let behavior = resolve_config_path(None, false)
        .ok()
        .and_then(|path| ui_snapshot(&path).ok())
        .map(|snapshot| snapshot.close_behavior)
        .unwrap_or(CloseBehavior::Keep);
    let _ = CLOSE_BEHAVIOR.set(behavior);
    let ui = startup_ui();

    // 一套壳服务多个适配包：应用标识按 console.toml 的 [app].id 派生（net.iotgit.<id>）。
    // Tauri 的单实例互斥量、WebView2 用户数据目录、窗口状态文件都按 identifier 区分——
    // 用编译期写死的值会让第二个包启动即命中第一个包的互斥量（两套系统不能同时运行，2026-12-30 实测）。
    // 必须在 .build(context) 之前改：单实例插件在 setup 阶段才读 app.config().identifier。
    let mut context = tauri::generate_context!();
    if let Some(identifier) = resolve_config_path(None, false)
        .ok()
        .and_then(|path| load_config(&path).ok())
        .and_then(|config| {
            rsiot_desktop_core::paths::runtime_app_identifier(config.app.id.as_deref())
        })
    {
        eprintln!("[rsiot-desktop] 应用标识 {identifier}（按 console.toml 的 [app].id 派生）");
        context.config_mut().identifier = identifier;
    }

    tauri::Builder::default()
        // single-instance must be registered first: a second launch focuses
        // the existing window instead of racing a second orchestrator.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // The launcher window may already be closed while web windows are
            // still open. Focus whichever window survives instead of doing
            // nothing, which looks like a broken second launch.
            let fallback = app.webview_windows().into_values().next();
            let target = app.get_webview_window("main").or(fallback);
            if let Some(window) = target {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .manage(AppState(Arc::new(Mutex::new(Task::default()))))
        .invoke_handler(tauri::generate_handler![
            snapshot,
            services_status,
            task_state_cmd,
            start,
            stop,
            open_web_entry,
            initial_credentials,
            dismiss_credentials,
            set_profile,
            enter_shell
        ])
        .setup(move |app| {
            // main = 单窗口外壳页（顶栏 + 单 iframe）。这里建而非 tauri.conf：
            // 需要 `on_new_window` 钩子——HMI 运行页用 `window.open` 打开画面/预览，
            // Tauri 默认拒绝新窗口；同源请求改在既有 main 窗口内导航（复用外壳页 + iframe）。
            // 参考 simulator-v2 91462a4（keep same-origin links in one web window）。
            let handle = app.handle().clone();
            // 宿主基址（host.toml 的 [host].listen）——同源判断基准（只重定向本机宿主内的链接）。
            let host_base = desktop_host_base();
            // 冷启动不能直接 `WebviewUrl::External("http://<host>/__shell")`：宿主（21010）
            // 正是要由壳来启动的服务，页面先加载会「127.0.0.1 拒绝连接」并形成死锁。
            // 先加载**内嵌引导页**（tauri.localhost，不依赖宿主网络）拉起服务；宿主健康后由
            // `enter_shell` 把顶层窗口导航到宿主同源外壳页 `/__shell`（此后 cookie/SSE 同源）。
            let mut window_builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("bootstrap.html".into()))
                    .title(ui.title.clone())
                    .inner_size(ui.window.width(), ui.window.height())
                    .min_inner_size(ui.window.min_width(), ui.window.min_height())
                    .center()
                    .on_new_window(move |requested, _features| {
                    // 只处理本机宿主内的同源 `window.open`：改在既有 main 窗口的 iframe 内导航
                    // （外壳页监听 shell-open-url）；外部链接一律拒绝，壳不开未跟踪 WebView。
                    if same_web_origin(&host_base, requested.as_str()) {
                        let _ = handle.emit("shell-open-url", requested.as_str().to_string());
                        if let Some(window) = handle.get_webview_window("main") {
                            let _ = window.set_focus();
                        }
                    }
                    NewWindowResponse::Deny
                });
            if let Some(icon) = ui.icon.clone() {
                window_builder = window_builder
                    .icon(icon)
                    .map_err(|error| format!("设置窗口图标失败：{error}"))?;
            }
            window_builder
                .build()
                .map_err(|error| format!("创建 main 窗口失败：{error}"))?;
            if CLOSE_BEHAVIOR.get() == Some(&CloseBehavior::Tray) {
                setup_tray(app, &ui)?;
            }
            spawn_exit_watcher(app.handle().clone());
            Ok(())
        })
        .build(context)
        .expect("failed to build desktop console")
        .run(|app, event| {
            let tauri::RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } = event
            else {
                return;
            };
            if label != "main" {
                return;
            }
            match CLOSE_BEHAVIOR.get() {
                // × = 最小化到托盘：窗口藏起来，进程与服务都留着；托盘左键 / 菜单 / 再次双击 exe 拉回。
                Some(CloseBehavior::Tray) => {
                    api.prevent_close();
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.hide();
                    }
                }
                // A window is destroyed BEFORE `ExitRequested` fires, so that
                // event cannot be used to stop services: by then the window is
                // already gone and `prevent_exit()` would strand a headless
                // process. Intercept the close request instead.
                Some(CloseBehavior::Stop) => {
                    api.prevent_close();
                    exit_app(app);
                }
                // Keep：默认关闭 → 壳退出，服务继续跑（下次开壳认出它们）。
                _ => {}
            }
        });
}
