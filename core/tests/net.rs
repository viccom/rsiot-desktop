//! P2-T2.3：`net::is_loopback_base` 严格回环判定（从 first_run 迁出，不依赖 loopback_http）。
//! 2026-12-29 审查教训：旧实现 `host.starts_with("127.")` 会把 `127.evil.com` 当回环。

use rsiot_desktop_core::net::is_loopback_base;

#[test]
fn loopback_spellings_are_accepted() {
    assert!(is_loopback_base("http://127.0.0.1:21000"));
    assert!(is_loopback_base("http://localhost:21000"));
    assert!(is_loopback_base("http://[::1]:21000"));
    assert!(is_loopback_base("http://127.0.0.1"));
    assert!(is_loopback_base("http://127.0.0.1:21000/"));
    assert!(is_loopback_base("http://127.0.0.1:21000/api?x=1"));
    assert!(is_loopback_base("http://127.0.0.2:1"));
}

#[test]
fn non_loopback_and_malformed_are_rejected() {
    assert!(!is_loopback_base("http://10.0.0.1:20200"));
    assert!(!is_loopback_base("http://127.evil.com:21000"));
    assert!(!is_loopback_base("http://localhost.evil.com:21000"));
    assert!(!is_loopback_base("https://127.0.0.1:21000"));
    assert!(!is_loopback_base("http://127.0.0.1:notaport"));
    assert!(!is_loopback_base("http://"));
    assert!(!is_loopback_base("http://[::1:21000"));
    assert!(!is_loopback_base("garbage"));
    assert!(!is_loopback_base(""));
}
