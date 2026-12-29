//! TCA-T2 补遗：首启随机 admin 口令必须真正落到核心。
//!
//! 核心首启硬编码幂等建 `admin/admin`（无配置项可指定初始口令），所以桌面侧在核心
//! ready 后用默认口令登录并 `changepass` 为随机口令；幂等、非致命（失败只告警）。

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rsiot_desktop_core::first_run::{self, RotateOutcome};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-rotate-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 一次上游请求记录：(method+path, body, bearer)。
type Seen = (String, String, Option<String>);
type SeenLog = Arc<Mutex<Vec<Seen>>>;

/// 极简 mock 核心：按当前有效口令处理 login / changepass，并记录请求。
/// 返回 (base_url, 当前口令句柄, 请求日志)。
fn spawn_mock_core(current_pass: &str) -> (String, Arc<Mutex<String>>, SeenLog) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let current_pass = Arc::new(Mutex::new(current_pass.to_string()));
    let log: SeenLog = Arc::default();
    let (thread_pass, thread_log) = (current_pass.clone(), log.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let pass = thread_pass.clone();
            let log = thread_log.clone();
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // 读到 headers 结束再按 Content-Length 读体
                while let Ok(n) = stream.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = find_header_end(&buf) {
                        let len = content_length(&buf[..pos]);
                        if buf.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let mut lines = head.lines();
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let bearer = lines.find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                        .map(|(_, v)| v.trim().to_string())
                });
                log.lock().unwrap().push((
                    format!("{method} {path}"),
                    body.to_string(),
                    bearer.clone(),
                ));
                let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
                let (status, resp) = match (method, path) {
                    ("POST", "/api/v1/user/login") => {
                        if value["user_id"] == "admin" && value["pass"] == *pass.lock().unwrap() {
                            (200, r#"{"status":"ok","token":"tok-1"}"#.to_string())
                        } else {
                            (401, "invalid user or password".to_string())
                        }
                    }
                    ("POST", "/api/v1/user/changepass") => {
                        if bearer.as_deref() != Some("Bearer tok-1") {
                            (401, "invalid token".to_string())
                        } else if value["pass"] == *pass.lock().unwrap() {
                            *pass.lock().unwrap() =
                                value["new_pass"].as_str().unwrap_or("").to_string();
                            (200, r#"{"status":"ok"}"#.to_string())
                        } else {
                            (401, "旧密码不正确".to_string())
                        }
                    }
                    _ => (404, "not found".to_string()),
                };
                let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp.len()
                    );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });
    (base, current_pass, log)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn content_length(head: &[u8]) -> usize {
    String::from_utf8_lossy(head)
        .lines()
        .find_map(|l| {
            l.split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, v)| v.trim().parse().ok())
        })
        .unwrap_or(0)
}

#[test]
fn rotates_default_admin_password_and_marks_credentials_applied() {
    let (base, current, log) = spawn_mock_core("admin");
    let dir = temp_dir("rotate");
    let creds_path = dir.join("credentials.json");
    std::fs::write(
        &creds_path,
        first_run::render_credentials("RandomPass1234567890", 0),
    )
    .unwrap();

    let outcome = first_run::rotate_admin_password(&base, "admin", "RandomPass1234567890").unwrap();
    assert_eq!(outcome, RotateOutcome::Rotated);
    assert_eq!(
        *current.lock().unwrap(),
        "RandomPass1234567890",
        "核心口令必须已换成随机口令"
    );

    // 请求序列：login(默认口令) → changepass(Bearer)
    let log = log.lock().unwrap().clone();
    assert_eq!(log[0].0, "POST /api/v1/user/login");
    assert!(log[0].1.contains("\"pass\":\"admin\""), "{}", log[0].1);
    assert!(log[0].2.is_none(), "login 不带 Authorization");
    assert_eq!(log[1].0, "POST /api/v1/user/changepass");
    assert_eq!(log[1].2.as_deref(), Some("Bearer tok-1"));
    assert!(
        log[1].1.contains("\"new_pass\":\"RandomPass1234567890\""),
        "{}",
        log[1].1
    );

    let marked = first_run::mark_credentials_applied(&creds_path).unwrap();
    let creds: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&creds_path).unwrap()).unwrap();
    assert_eq!(creds["applied"], true);
    assert_eq!(
        creds["password"], "RandomPass1234567890",
        "标记不得改写口令"
    );
    assert!(marked);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rotation_is_idempotent_when_password_already_rotated() {
    let (base, _current, log) = spawn_mock_core("RandomPass1234567890");
    let outcome = first_run::rotate_admin_password(&base, "admin", "RandomPass1234567890").unwrap();
    assert_eq!(outcome, RotateOutcome::AlreadyApplied);
    // 默认口令 login 401 → 随机口令 login 200；不得再调 changepass
    let log = log.lock().unwrap().clone();
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[1].0, "POST /api/v1/user/login");
    assert!(log[1].1.contains("RandomPass1234567890"));
}

#[test]
fn reports_manual_change_when_neither_password_works() {
    let (base, _current, _log) = spawn_mock_core("user-changed-it");
    let outcome = first_run::rotate_admin_password(&base, "admin", "RandomPass1234567890").unwrap();
    assert_eq!(outcome, RotateOutcome::ManualChange);
}

#[test]
fn unreachable_core_is_an_error_not_a_silent_ok() {
    // 绑定后立刻释放：端口几乎必然无人监听
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let error = first_run::rotate_admin_password(&base, "admin", "x").unwrap_err();
    assert!(!error.is_empty());
    assert!(
        first_run::rotate_admin_password("https://example.test", "admin", "x").is_err(),
        "非 http 基址拒绝"
    );
}
