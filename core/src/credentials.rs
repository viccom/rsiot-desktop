//! 通用凭据文件契约（`<data_dir>/credentials.json`，P2-T2.2）。
//!
//! 文件由**适配钩子**写入（0600），core 只负责读取（供外壳页首启弹框展示）与删除
//! （用户确认已改密后 dismiss）。结构向后兼容旧格式：
//! `{ "username": "admin", "password": "…", "created_at": 0, "applied": false }`。
//! `applied` 语义归适配脚本所有，core 不解释。

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{paths, LauncherConfig};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
    pub path: String,
}

/// 凭据文件路径：`<data_dir>/credentials.json`。
pub fn path(config_path: &Path, config: &LauncherConfig) -> Result<PathBuf, String> {
    Ok(paths::data_dir(config_path, config)?.join("credentials.json"))
}

/// 读取凭据：数据目录无法解析或文件不存在 → `Ok(None)`；JSON 非法 → `Err`。
pub fn read(
    config_path: &Path,
    config: &LauncherConfig,
) -> Result<Option<Credentials>, String> {
    let Ok(data_dir) = paths::data_dir(config_path, config) else {
        return Ok(None);
    };
    read_file(&data_dir.join("credentials.json"))
}

fn read_file(creds_path: &Path) -> Result<Option<Credentials>, String> {
    let Ok(text) = fs::read_to_string(creds_path) else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| format!("解析 {} 失败：{error}", creds_path.display()))?;
    Ok(Some(Credentials {
        username: value["username"].as_str().unwrap_or("admin").to_string(),
        password: value["password"].as_str().unwrap_or_default().to_string(),
        path: creds_path.display().to_string(),
    }))
}

/// 删除凭据文件（幂等：不存在即成功）。
pub fn dismiss(config_path: &Path, config: &LauncherConfig) -> Result<(), String> {
    let Ok(data_dir) = paths::data_dir(config_path, config) else {
        return Ok(());
    };
    let creds_path = data_dir.join("credentials.json");
    match fs::remove_file(&creds_path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("删除 {} 失败：{error}", creds_path.display())),
    }
}
