//! `packaging/console.toml` 是契约（v2）：内核与壳都必须能加载并校验它，
//! 且依赖图必须是「数据源 → 核心 → 宿主」（simulator → rsiot → host）。
//!
//! 顺序是实测结论，不是风格偏好（2026-12-29）：
//! - simulator 必须先于 rsiot：核心一起来就 auto_start 采集实例，`demo-iec104` 连仿真器
//!   24104 从站；从站未监听 → 实例首拍 `ConnectionRefused → Failed`，IEC104 画面取不到数。
//! - host 必须排在最后并依赖前两者：引导页以「必需服务全绿」为进入外壳的门槛，把整条链
//!   挂在宿主之前，进页面时两个反代目标都已就绪，不会再出现「页面能开、接口 502」。

use std::path::PathBuf;

use rsiot_desktop_core::{load_config, ui_snapshot, validate_config};

fn demo_config() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../packaging/console.toml")
}

#[test]
fn console_config_parses_and_validates() {
    let path = demo_config();
    let config = load_config(&path).expect("packaging/console.toml must load");
    validate_config(&config).expect("packaging/console.toml must validate");

    assert_eq!(config.app.title.as_deref(), Some("rs-iot 桌面"));
    assert_eq!(config.app.id.as_deref(), Some("rsiot-desktop"));
    assert_eq!(config.app.state_dir.as_deref(), Some(".rsiot-desktop"));
    assert!(config.app.auto_start, "桌面演示须自启核心链");
    assert!(config.app.auto_open, "就绪后须自动打开默认入口");
    assert_eq!(
        config.app.default_profile.as_deref(),
        Some("local"),
        "默认 profile = local"
    );
}

#[test]
fn service_topology_puts_data_source_before_core_and_host_last() {
    let config = load_config(&demo_config()).unwrap();
    let ids: Vec<&str> = config.services.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["simulator", "rsiot", "host"]);

    let sim = config
        .services
        .iter()
        .find(|s| s.id == "simulator")
        .expect("simulator service");
    assert_eq!(
        sim.required,
        Some(true),
        "仿真器默认随核心链启动（提供 9 台演示设备数据）；按需可在 console.toml 改回 false"
    );
    assert!(
        ids.iter().position(|id| *id == "simulator") < ids.iter().position(|id| *id == "rsiot"),
        "仿真器必须先于核心：否则 demo-iec104 首拍连不上 24104 从站 → Failed"
    );

    let host = config
        .services
        .iter()
        .find(|s| s.id == "host")
        .expect("host service");
    assert_eq!(
        host.depends_on,
        vec!["simulator".to_string(), "rsiot".to_string()],
        "宿主必须依赖整条链：引导页放行时两个反代目标都得在线"
    );
    assert_eq!(host.health.as_deref(), Some("http://127.0.0.1:21010/"));
    assert_eq!(
        ids.last().copied(),
        Some("host"),
        "宿主排在最后（topo_order 按 depends_on 解析，声明顺序同样固化意图）"
    );
}

#[test]
fn host_routes_and_profile_are_declared() {
    let config = load_config(&demo_config()).unwrap();
    assert_eq!(config.host.listen.as_deref(), Some("127.0.0.1:21010"));
    assert_eq!(config.host.api_prefixes, vec!["/api".to_string()]);
    assert_eq!(
        config.host.upstreams.get("core").map(String::as_str),
        Some("http://127.0.0.1:21000")
    );
    assert_eq!(
        config.host.upstreams.get("sim").map(String::as_str),
        Some("http://127.0.0.1:21030")
    );
    let mounts: Vec<(&str, &str, bool)> = config
        .host
        .static_mounts
        .iter()
        .map(|m| (m.mount.as_str(), m.dir.as_str(), m.spa))
        .collect();
    assert_eq!(
        mounts,
        vec![
            ("/", "web/admin", true),
            ("/hmi", "web/hmi", true),
            ("/sim", "web/sim", true)
        ]
    );
    assert_eq!(config.host.proxies.len(), 3);
    assert_eq!(config.host.proxies[0].mount, "/api/rsiot");
    assert_eq!(config.host.proxies[1].match_kind, rsiot_desktop_core::ProxyMatch::Exact);
    assert_eq!(config.host.proxies[1].mount, "/api/gw/login");
    assert_eq!(config.host.proxies[2].mount, "/api/sim");

    // 外部初始化钩子（取代 first_run / 口令 / 播种）：rsiot-agent（Agent 接入面）
    // 排在 seed 之前——accesskey 就位与演示工程灌库相互独立，agent 失败不拖累 seed
    let hooks: Vec<(&str, &str, bool)> = config
        .hooks
        .iter()
        .map(|h| (h.id.as_str(), h.stage.as_str(), h.is_required()))
        .collect();
    assert_eq!(
        hooks,
        vec![
            ("rsiot-init", "pre_start", true),
            ("rsiot-secure-admin", "post_start", false),
            ("rsiot-agent", "post_start", false),
            ("rsiot-seed", "post_start", true),
        ]
    );
    assert_eq!(config.vars["rsiot"]["admin_password"].as_str(), Some("admin"));
    assert!(config.profile.contains_key("local"));
    // [profile.remote] 默认屏蔽（保留为注释示例）；启用远端核心时再取消注释。
    assert!(
        !config.profile.contains_key("remote"),
        "remote profile 默认应屏蔽"
    );
}

/// 方案 2「常驻控制台」+ 便携包目录重构（2026-12-29 用户裁决）：
/// - `close_behavior = "tray"`：× = 最小化到托盘；面板「停止全部」只停后台。
/// - 包根只留一个可执行文件（壳）；rsiotctl / webapp-host 与未来所有托管后台程序都在 `bin/`。
/// - 仿真器配置归 `simulator/`（不放 `data/`：那是首启生成目录，README 约定删它即重置）。
#[test]
fn resident_console_layout_is_pinned() {
    let config = load_config(&demo_config()).unwrap();
    assert!(
        matches!(
            config.app.close_behavior,
            rsiot_desktop_core::CloseBehavior::Tray
        ),
        "演示包关窗 = 最小化到托盘（2026-12-29 用户裁决；全停靠托盘/面板「完全退出」）"
    );
    let by = |id: &str| config.services.iter().find(|s| s.id == id).unwrap();
    let host = by("host");
    assert_eq!(host.program, "bin/webapp-host.exe", "宿主可执行文件在 bin/");
    assert!(rsiot_desktop_core::is_resident(host), "宿主 = 常驻控制台");
    assert!(
        rsiot_desktop_core::reloads_on_profile(host),
        "宿主需在 profile 切换时重启"
    );
    assert!(
        host.args.iter().any(|arg| arg == "{config_path}"),
        "宿主直读 console.toml（args 用 {{config_path}}）"
    );
    for id in ["rsiot", "simulator"] {
        let service = by(id);
        assert!(
            service.program.starts_with("bin/"),
            "{id} 的 program 须在 bin/ 下：{}",
            service.program
        );
        assert!(
            !rsiot_desktop_core::is_resident(service),
            "{id} 不是常驻控制台"
        );
    }
    let sim = by("simulator");
    assert_eq!(
        sim.cwd.as_deref(),
        Some("simulator"),
        "仿真器工作目录 = simulator/（plant 与 scripts 同住该目录）"
    );
    assert_eq!(
        sim.args,
        vec!["run".to_string(), "plant.demo.yaml".to_string()],
        "plant 相对 cwd 解析 → simulator/plant.demo.yaml"
    );
}

#[test]
fn web_entries_are_single_origin() {
    let config = load_config(&demo_config()).unwrap();
    let ids: Vec<&str> = config.web_entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, vec!["admin", "hmi", "simulator"]);
    assert_eq!(
        config.web_entries.iter().filter(|e| e.default).count(),
        1,
        "恰有一个默认入口"
    );
    for entry in &config.web_entries {
        // 配置里写相对路径（以 [host].listen 补全），不重复写端口
        assert!(
            entry.url.starts_with('/'),
            "入口 {} 应写相对路径：{}",
            entry.id,
            entry.url
        );
    }
    // 快照把相对 url 补全为单口宿主的绝对 URL（三入口同源，iframe 共享登录/SSE）
    let snapshot = ui_snapshot(&demo_config()).unwrap();
    for entry in &snapshot.web_entries {
        assert!(
            entry.url.starts_with("http://127.0.0.1:21010/"),
            "入口 {} 必须指向单口宿主：{}",
            entry.id,
            entry.url
        );
    }
}
