//! P4-T4.1：`[shell]` 开关/文案与 `UiSnapshot.shell`——缺省值、覆盖、标题与 close_note。
//! 外壳页（app.js）与托盘（src-tauri）都消费 `shell_view()` 的结果；这里锁定其契约。

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::{load_config, shell_view, ui_snapshot, CloseBehavior, LauncherConfig};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-snapshot-{}-{name}-{}",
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

fn write(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("console.toml");
    fs::write(&path, body).unwrap();
    path
}

fn labels(shell: &rsiot_desktop_core::ShellView, key: &str) -> String {
    shell.labels.get(key).cloned().unwrap_or_default()
}

#[test]
fn shell_defaults_show_everything_with_generic_labels() {
    let config = LauncherConfig::default();
    let shell = shell_view(&config);
    assert!(shell.show_title && shell.show_nav && shell.show_profile);
    assert!(shell.show_services && shell.show_exit);
    for key in [
        "start", "stop", "exit", "services", "refresh", "close_note", "tray_show", "tray_quit",
    ] {
        assert!(!labels(&shell, key).is_empty(), "缺省文案 {key} 不能为空");
    }
    assert_eq!(labels(&shell, "start"), "启动服务");
    assert_eq!(labels(&shell, "stop"), "停止全部");
    assert_eq!(labels(&shell, "tray_show"), "显示/隐藏");
    assert_eq!(labels(&shell, "tray_quit"), "完全退出");
    // 缺省 close_note 按 close_behavior 生成三档说明
    let keep = labels(&shell, "close_note");
    assert!(keep.contains("不会停止任何服务"), "{keep}");
    let stop = shell_view(&LauncherConfig {
        app: rsiot_desktop_core::AppConfig {
            close_behavior: CloseBehavior::Stop,
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(
        labels(&stop, "close_note").contains("停止全部后台服务并退出"),
        "{}",
        labels(&stop, "close_note")
    );
    let tray = shell_view(&LauncherConfig {
        app: rsiot_desktop_core::AppConfig {
            close_behavior: CloseBehavior::Tray,
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(
        labels(&tray, "close_note").contains("最小化到托盘"),
        "{}",
        labels(&tray, "close_note")
    );
    assert!(labels(&tray, "close_note").contains("完全退出"));
}

#[test]
fn shell_config_overrides_switches_and_labels() {
    let dir = temp_dir("override");
    let cfg = write(
        &dir,
        r#"
[app]
title = "My Console"
close_behavior = "tray"

[shell]
show_title = false
show_nav = false
show_profile = false
show_services = false
show_exit = false

[shell.labels]
start = "Go"
stop = "Halt"
exit = "Quit"
services = "Svc"
refresh = "Reload"
tray_show = "Show"
tray_quit = "Exit"
close_note = "custom note"
"#,
    );
    let config = load_config(&cfg).unwrap();
    let shell = shell_view(&config);
    assert!(!shell.show_title);
    assert!(!shell.show_nav);
    assert!(!shell.show_profile);
    assert!(!shell.show_services);
    assert!(!shell.show_exit);
    for (key, want) in [
        ("start", "Go"),
        ("stop", "Halt"),
        ("exit", "Quit"),
        ("services", "Svc"),
        ("refresh", "Reload"),
        ("tray_show", "Show"),
        ("tray_quit", "Exit"),
        ("close_note", "custom note"),
    ] {
        assert_eq!(labels(&shell, key), want, "{key}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ui_snapshot_carries_title_window_and_shell() {
    let dir = temp_dir("snapshot");
    let cfg = write(
        &dir,
        r#"
[app]
title = "Configurable Console"
icon = "brand/icon.png"

[app.window]
width = 1200
height = 800
min_width = 900
min_height = 600

[shell]
show_services = false

[shell.labels]
stop = "Halt"
"#,
    );
    let snapshot = ui_snapshot(&cfg).unwrap();
    assert_eq!(snapshot.title, "Configurable Console");
    assert_eq!(snapshot.close_behavior, CloseBehavior::Keep);
    assert!(!snapshot.shell.show_services);
    assert!(snapshot.shell.show_title);
    assert_eq!(labels(&snapshot.shell, "stop"), "Halt");
    // 未覆盖的文案保留通用缺省
    assert_eq!(labels(&snapshot.shell, "start"), "启动服务");
    assert!(labels(&snapshot.shell, "close_note").contains("常驻控制台"));

    // 标题缺省回落 Desktop Console
    let cfg = write(&dir, "[app]\n");
    let snapshot = ui_snapshot(&cfg).unwrap();
    assert_eq!(snapshot.title, "Desktop Console");
    let _ = fs::remove_dir_all(&dir);
}

/// `[shell.splash]`（2026-12-30）：引导页品牌化键原样进 ShellView；缺省为 None（内置主题）。
#[test]
fn splash_branding_is_passed_through() {
    let dir = temp_dir("splash");
    let config = LauncherConfig::default();
    let view = shell_view(&config);
    assert_eq!(view.splash_accent, None);
    assert_eq!(view.splash_background, None);

    let path = write(
        &dir,
        r##"
[app]
title = "X"

[shell.splash]
accent = "#16a394"
background = "radial-gradient(120% 120% at 50% 0%, #131b25 0%, #0f141a 60%)"

[host]
listen = "127.0.0.1:21010"
"##,
    );
    let config = load_config(&path).unwrap();
    let view = shell_view(&config);
    assert_eq!(view.splash_accent.as_deref(), Some("#16a394"));
    assert!(view.splash_background.as_deref().unwrap().starts_with("radial-gradient"));
    let _ = fs::remove_dir_all(&dir);
}
