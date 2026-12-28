//! 首启配置生成（rs-iot 适配；TCA-T2）。
//!
//! 目录无 `data/rs-iot.toml` 时生成核心配置：强随机 `jwt_secret`（CSPRNG 32B hex，
//! 绝不等于核心内置弱常量）、loopback 绑定、21xxx 端口、`mqtt.host=""`（默认不出网）。
//! 另生成随机 admin 初始口令写入 `credentials.json`（桌面侧展示，勾选已改密后自删）。
//!
//! 说明：完整实现见 §五 T2；此处提供可测的纯函数骨架。

use std::path::Path;

use rand::RngCore;

/// 核心内置弱密钥常量（`rs-iot/src/config.rs:22`）——生成值必须与之不同。
pub const CORE_DEFAULT_WEAK_JWT_SECRET: &str = "qwerty1234567890asdfgh1234567890";

/// 生成 32 字节（64 hex）随机 jwt_secret。
pub fn random_jwt_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 生成随机 admin 初始口令（20 位，无歧义字符集）。
pub fn random_admin_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 20];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect()
}

/// 渲染核心 `rs-iot.toml`（端口/绑定/密钥/mqtt 按桌面口径）。
pub fn render_rsiot_toml(
    jwt_secret: &str,
    api_port: u16,
    lux_port: u16,
    data_dir: &Path,
) -> String {
    format!(
        "# 由 rsiot-desktop 首启生成（勿手工改弱密钥）\n\
         api_port = {api_port}\n\
         api_bind_host = \"127.0.0.1\"\n\
         jwt_secret = \"{jwt_secret}\"\n\
         \n\
         [lux]\n\
         port = {lux_port}\n\
         bind_host = \"127.0.0.1\"\n\
         data_dir = \"{data}\"\n\
         \n\
         [log]\n\
         dir = \"{data}/logs\"\n\
         \n\
         [mqtt]\n\
         host = \"\"\n",
        data = data_dir.display()
    )
}

/// 校验生成密钥满足安全下限（供测试/自检）。
pub fn is_strong_secret(secret: &str) -> bool {
    secret.len() >= 32 && secret != CORE_DEFAULT_WEAK_JWT_SECRET
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_secret_is_strong_and_not_default() {
        let s = random_jwt_secret();
        assert_eq!(s.len(), 64, "32 bytes → 64 hex");
        assert!(is_strong_secret(&s));
        assert_ne!(s, CORE_DEFAULT_WEAK_JWT_SECRET);
        assert_ne!(random_jwt_secret(), s, "两次生成必不同");
    }

    #[test]
    fn generated_password_is_long_and_unambiguous() {
        let p = random_admin_password();
        assert_eq!(p.chars().count(), 20);
        for c in p.chars() {
            assert!(c.is_ascii_alphanumeric(), "no ambiguous/symbol chars: {c}");
        }
    }

    #[test]
    fn rsiot_toml_pins_loopback_and_blank_mqtt() {
        let toml_text = render_rsiot_toml("deadbeef", 21000, 21001, Path::new("/tmp/rd"));
        assert!(toml_text.contains("api_port = 21000"));
        assert!(toml_text.contains("api_bind_host = \"127.0.0.1\""));
        assert!(toml_text.contains("jwt_secret = \"deadbeef\""));
        assert!(
            toml_text.contains("host = \"\""),
            "mqtt 默认关：{toml_text}"
        );
        // 回读校验（生成物必须是合法 TOML）
        let _: toml::Value = toml::from_str(&toml_text).expect("generated toml parses");
    }
}
