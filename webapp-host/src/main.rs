//! webapp-host 入口：读 `console.toml` 的 `[host]` 段 → 构建路由 → serve。
use webapp_host::{build_router, read_entries, resolve_config_path, HostState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // 支持 `--config <path>`（catalog.host 的启动形态）、位置参数与 `DESKTOP_HOST_CONFIG`
    //（旧名 RSIOT_HOST_CONFIG 兼容）；缺省 cwd 下 `console.toml`。
    let env_config = std::env::var("DESKTOP_HOST_CONFIG")
        .ok()
        .or_else(|| std::env::var("RSIOT_HOST_CONFIG").ok());
    let Some(cfg_path) = resolve_config_path(std::env::args().skip(1), env_config)? else {
        println!("用法: webapp-host [--config] <console.toml>（或设 DESKTOP_HOST_CONFIG）");
        return Ok(());
    };
    let entries = read_entries(&cfg_path).entries;
    let state = HostState::from_config_path(&cfg_path)?;
    let listen = state.listen.clone();
    // 配置单一事实源：路由表、/__ctl/* 与 web_entries 都读同一份 console.toml。
    let app = build_router(state, entries, cfg_path.clone());

    let listener = tokio::net::TcpListener::bind(&listen).await?;
    tracing::info!(listen = %listen, config = %cfg_path.display(), "webapp-host started");
    axum::serve(listener, app).await?;
    Ok(())
}
