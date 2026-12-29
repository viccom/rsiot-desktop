//! P2-T2.2：通用凭据文件契约（`<data_dir>/credentials.json`）读取/删除。
//! 凭据文件由适配钩子写入，core 只读（展示）与删除（dismiss），不再有 first_run 门控。

use std::fs;
use std::path::{Path, PathBuf};

use rsiot_desktop_core::credentials;
use rsiot_desktop_core::LauncherConfig;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rsiot-desktop-creds-{}-{name}-{}",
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

/// 便携模式：console.toml + portable.marker → data_dir = <dir>/data
fn console(dir: &Path) -> (PathBuf, LauncherConfig) {
    let cfg = dir.join("console.toml");
    fs::write(&cfg, "[app]\n").unwrap();
    fs::write(dir.join("portable.marker"), b"").unwrap();
    (cfg, LauncherConfig::default())
}

#[test]
fn read_returns_none_when_file_missing() {
    let dir = temp_dir("missing");
    let (cfg, config) = console(&dir);
    assert_eq!(credentials::read(&cfg, &config).unwrap(), None);
    assert_eq!(
        credentials::path(&cfg, &config).unwrap(),
        dir.join("data/credentials.json")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn read_parses_legacy_shape_and_rejects_invalid_json() {
    let dir = temp_dir("parse");
    let (cfg, config) = console(&dir);
    let data = dir.join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(
        data.join("credentials.json"),
        r#"{"username":"admin","password":"p@ss","created_at":1,"applied":false}"#,
    )
    .unwrap();
    let cred = credentials::read(&cfg, &config).unwrap().expect("credentials");
    assert_eq!(cred.username, "admin");
    assert_eq!(cred.password, "p@ss");
    assert!(cred.path.ends_with("credentials.json"));

    // 缺 username → 回落 admin；缺 password → 空串（与旧 read_credentials 一致）
    fs::write(data.join("credentials.json"), r#"{"password":"x"}"#).unwrap();
    let cred = credentials::read(&cfg, &config).unwrap().unwrap();
    assert_eq!(cred.username, "admin");
    assert_eq!(cred.password, "x");

    // 非法 JSON → Err
    fs::write(data.join("credentials.json"), "not json").unwrap();
    assert!(credentials::read(&cfg, &config).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dismiss_deletes_file_and_is_idempotent() {
    let dir = temp_dir("dismiss");
    let (cfg, config) = console(&dir);
    let data = dir.join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("credentials.json"), r#"{"password":"x"}"#).unwrap();
    credentials::dismiss(&cfg, &config).unwrap();
    assert!(!data.join("credentials.json").exists());
    // 再删一次仍成功（NotFound 幂等）
    credentials::dismiss(&cfg, &config).unwrap();
    let _ = fs::remove_dir_all(&dir);
}
