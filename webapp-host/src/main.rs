//! webapp-host 入口：读 `console.toml` 的 `[host]` 段 → 构建路由 → serve。
use std::path::PathBuf;

use webapp_host::{build_router, read_entries, resolve_config_path, HostConfig, HostState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // 支持 `--config <path>`（packaging/console.toml 的启动形态）、位置参数与
    // `RSIOT_HOST_CONFIG`；缺省 cwd 下 `console.toml`。
    let Some(cfg_path) = resolve_config_path(
        std::env::args().skip(1),
        std::env::var("RSIOT_HOST_CONFIG").ok(),
    )?
    else {
        println!("用法: webapp-host [--config] <console.toml>（或设 RSIOT_HOST_CONFIG）");
        return Ok(());
    };
    let config = HostConfig::load(&cfg_path)?;
    let base_dir = cfg_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let listen = config.listen();
    let entries = read_entries(&cfg_path).entries;
    let state = HostState::new(&config, base_dir)?;
    // `/__ctl/*` 与顶层外壳页要读 **console.toml**（web_entries/app），不是 --config 那份 host.toml。
    // console.toml 的 [catalog.host] env 把它的绝对路径经 RSIOT_DESKTOP_CONFIG 传进来。
    let control_cfg = std::env::var("RSIOT_DESKTOP_CONFIG")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .unwrap_or_else(|| cfg_path.clone());
    let app = build_router(state, entries, control_cfg);

    let listener = tokio::net::TcpListener::bind(&listen).await?;
    tracing::info!(listen = %listen, config = %cfg_path.display(), "webapp-host started");
    axum::serve(listener, app).await?;
    Ok(())
}
