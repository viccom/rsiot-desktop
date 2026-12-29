//! P1-T1.1：宿主配置 v2（`[host.upstreams]` / `[[host.static]]` / `[[host.proxy]]`）
//! 与旧字段（`rsiot_base` / `simulator_base` / `mounts`）的加载期兼容翻译。

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::{effective_upstreams, load_config, ProxyMatch};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-hostcfg-{}-{name}-{}",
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

fn write(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("console.toml");
    fs::write(&path, text).unwrap();
    path
}

const V2_HOST: &str = r#"
[host]
listen = "127.0.0.1:21010"
api_prefixes = ["/api"]

[host.upstreams]
core = "http://127.0.0.1:21000"
sim = "http://127.0.0.1:21030"

[[host.static]]
mount = "/"
dir = "web/admin"
spa = true

[[host.static]]
mount = "/hmi"
dir = "web/hmi"
spa = true

[[host.proxy]]
mount = "/api/rsiot"
upstream = "core"
strip = "/api/rsiot"

[[host.proxy]]
match = "exact"
mount = "/api/gw/login"
upstream = "core"
target = "/api/v1/user/login"

[[host.proxy]]
mount = "/api/sim"
upstream = "sim"
strip = "/api/sim"
add_prefix = "/api/v1"
"#;

#[test]
fn parses_declarative_host_sections() {
    let dir = temp_dir("v2");
    let path = write(&dir, V2_HOST);
    let c = load_config(&path).expect("v2 host config must load");
    assert_eq!(
        c.host.upstreams.get("core").map(String::as_str),
        Some("http://127.0.0.1:21000")
    );
    assert_eq!(
        c.host.upstreams.get("sim").map(String::as_str),
        Some("http://127.0.0.1:21030")
    );
    assert_eq!(c.host.api_prefixes, vec!["/api".to_string()]);
    assert_eq!(c.host.static_mounts.len(), 2);
    assert_eq!(c.host.static_mounts[0].mount, "/");
    assert_eq!(c.host.static_mounts[0].dir, "web/admin");
    assert!(c.host.static_mounts[0].spa);
    assert_eq!(c.host.static_mounts[0].index, "index.html");
    assert_eq!(c.host.static_mounts[1].mount, "/hmi");
    assert!(c.host.static_mounts[1].spa);

    assert_eq!(c.host.proxies.len(), 3);
    assert_eq!(c.host.proxies[0].match_kind, ProxyMatch::Prefix);
    assert_eq!(c.host.proxies[0].strip.as_deref(), Some("/api/rsiot"));
    assert_eq!(c.host.proxies[1].match_kind, ProxyMatch::Exact);
    assert_eq!(c.host.proxies[1].target.as_deref(), Some("/api/v1/user/login"));
    assert!(c.host.proxies[1].strip.is_none());
    assert_eq!(c.host.proxies[2].add_prefix.as_deref(), Some("/api/v1"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn translates_legacy_host_fields_into_v2_shape() {
    let dir = temp_dir("legacy");
    let path = write(
        &dir,
        r#"
[host]
listen = "127.0.0.1:21010"
rsiot_base = "http://127.0.0.1:21000"
simulator_base = "http://127.0.0.1:21030"

[host.mounts]
admin = "web/admin"
hmi = "web/hmi"
sim = "web/sim"
shell = "shell"
"#,
    );
    let c = load_config(&path).unwrap();
    assert_eq!(
        c.host.upstreams.get("core").map(String::as_str),
        Some("http://127.0.0.1:21000")
    );
    assert_eq!(
        c.host.upstreams.get("sim").map(String::as_str),
        Some("http://127.0.0.1:21030")
    );
    assert_eq!(c.host.api_prefixes, vec!["/api".to_string()]);

    let mounts: Vec<(&str, &str, bool)> = c
        .host
        .static_mounts
        .iter()
        .map(|m| (m.mount.as_str(), m.dir.as_str(), m.spa))
        .collect();
    assert_eq!(
        mounts,
        vec![("/", "web/admin", true), ("/hmi", "web/hmi", true), ("/sim", "web/sim", true)]
    );

    assert_eq!(c.host.proxies.len(), 3);
    assert_eq!(c.host.proxies[0].mount, "/api/rsiot");
    assert_eq!(c.host.proxies[0].upstream, "core");
    assert_eq!(c.host.proxies[0].strip.as_deref(), Some("/api/rsiot"));
    assert_eq!(c.host.proxies[1].match_kind, ProxyMatch::Exact);
    assert_eq!(c.host.proxies[1].mount, "/api/gw/login");
    assert_eq!(c.host.proxies[1].target.as_deref(), Some("/api/v1/user/login"));
    assert_eq!(c.host.proxies[2].mount, "/api/sim");
    assert_eq!(c.host.proxies[2].upstream, "sim");
    assert_eq!(c.host.proxies[2].add_prefix.as_deref(), Some("/api/v1"));

    assert_eq!(c.shell.dir.as_deref(), Some("shell"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn translates_legacy_defaults_when_fields_absent() {
    // 旧 host.toml 只写 listen + mounts（无 rsiot_base/simulator_base）也要拿到默认上游。
    let dir = temp_dir("legacy-defaults");
    let path = write(
        &dir,
        r#"
[host]
listen = "127.0.0.1:21010"

[host.mounts]
admin = "web/admin"
"#,
    );
    let c = load_config(&path).unwrap();
    assert_eq!(
        c.host.upstreams.get("core").map(String::as_str),
        Some("http://127.0.0.1:21000")
    );
    assert_eq!(
        c.host.upstreams.get("sim").map(String::as_str),
        Some("http://127.0.0.1:21030")
    );
    assert_eq!(c.host.static_mounts.len(), 1);
    assert_eq!(c.host.static_mounts[0].mount, "/");
    assert_eq!(c.host.proxies.len(), 3);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn effective_upstreams_merges_profile_override() {
    let dir = temp_dir("profile");
    let path = write(
        &dir,
        r#"
[host.upstreams]
core = "http://127.0.0.1:21000"
sim = "http://127.0.0.1:21030"

[profile.local]
skip = []

[profile.remote]
[profile.remote.upstreams]
core = "http://10.0.0.1:20000"
"#,
    );
    let c = load_config(&path).unwrap();
    let local = effective_upstreams(&c, Some("local"));
    assert_eq!(local.get("core").unwrap(), "http://127.0.0.1:21000");
    let remote = effective_upstreams(&c, Some("remote"));
    assert_eq!(remote.get("core").unwrap(), "http://10.0.0.1:20000");
    assert_eq!(remote.get("sim").unwrap(), "http://127.0.0.1:21030");
    // 无 profile 时原样返回 host.upstreams
    assert_eq!(
        effective_upstreams(&c, None).get("core").unwrap(),
        "http://127.0.0.1:21000"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn translates_legacy_profile_rsiot_base_to_upstreams_core() {
    let dir = temp_dir("legacy-profile");
    let path = write(
        &dir,
        r#"
[host]
rsiot_base = "http://127.0.0.1:21000"

[profile.local]
rsiot_base = "http://127.0.0.1:21000"

[profile.remote]
rsiot_base = "http://10.0.0.1:20000"
"#,
    );
    let c = load_config(&path).unwrap();
    assert_eq!(
        c.profile["remote"].upstreams.get("core").map(String::as_str),
        Some("http://10.0.0.1:20000")
    );
    let remote = effective_upstreams(&c, Some("remote"));
    assert_eq!(remote.get("core").unwrap(), "http://10.0.0.1:20000");
    let _ = fs::remove_dir_all(&dir);
}

fn assert_bad(name: &str, body: &str, needle: &str) {
    let dir = temp_dir(name);
    let path = write(&dir, body);
    let err = load_config(&path).expect_err("config must be rejected");
    assert!(
        err.contains(needle),
        "expected error containing {needle:?}, got: {err}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_invalid_v2_host_config() {
    assert_bad(
        "unknown-upstream",
        r#"
[[host.proxy]]
mount = "/api/x"
upstream = "nope"
"#,
        "upstream",
    );
    assert_bad(
        "exact-no-target",
        r#"
[host.upstreams]
core = "http://127.0.0.1:21000"
[[host.proxy]]
match = "exact"
mount = "/api/login"
upstream = "core"
"#,
        "target",
    );
    assert_bad(
        "bad-strip",
        r#"
[host.upstreams]
core = "http://127.0.0.1:21000"
[[host.proxy]]
mount = "/api/x"
upstream = "core"
strip = "/v1"
"#,
        "strip",
    );
    assert_bad(
        "bad-add-prefix",
        r#"
[host.upstreams]
core = "http://127.0.0.1:21000"
[[host.proxy]]
mount = "/api/x"
upstream = "core"
add_prefix = "api/v1"
"#,
        "add_prefix",
    );
    assert_bad(
        "reserved-mount",
        r#"
[[host.static]]
mount = "/__ctl"
dir = "x"
"#,
        "/__",
    );
    assert_bad(
        "duplicate-static",
        r#"
[[host.static]]
mount = "/hmi"
dir = "a"
[[host.static]]
mount = "/hmi"
dir = "b"
"#,
        "重复",
    );
    assert_bad(
        "bad-upstream-url",
        r#"
[host.upstreams]
core = "not-a-url"
"#,
        "http://",
    );
    assert_bad(
        "profile-unknown-upstream",
        r#"
[host.upstreams]
core = "http://127.0.0.1:21000"
[profile.remote.upstreams]
nope = "http://10.0.0.1:1"
"#,
        "upstream",
    );
}
