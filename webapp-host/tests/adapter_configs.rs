//! 每个适配包的 `console.toml` 都是内核与宿主的**契约**：必须能被加载并校验，且满足所有便携包共有的
//! 结构约束。适配包目录是自动发现的（`packaging/console.toml` + `adapters/*/console.toml`）——
//! 新增一个适配包，它的配置自动进入这里，不用改本文件。
//!
//! 结构约束逐条有出处：
//! - 可执行文件一律在 `bin/`（2026-12-29 用户裁决：包根只留壳一个可执行文件）；
//! - 恰有一个常驻控制台（webapp-host），且它直读 `console.toml`（`{config_path}`）——外壳页就是它提供的，
//!   「停止全部」停了它页面即成僵尸（复盘 §九）；
//! - `[host].listen` 显式声明在回环地址上：导航入口的相对 url 靠它补全，本机安全闸也以它为准；
//! - 每个导航入口的相对 url 必须能被宿主路由表命中，否则外壳页顶栏点进去是 404（配置里两条路各写一份，
//!   新接一个系统时最容易漏）。
//!
//! 这里的「有落点」只保证宿主不会 404，**不保证落到正确的前端**：有根挂载 `/`（SPA 兜底）的包里，
//! 删掉 `/hmi` 静态挂载后入口仍会被根挂载接住，只是打开的是别的应用。那一层由运行冒烟
//! （`packaging/smoke-package.sh`，断言响应内容）负责。

use std::path::PathBuf;

use rsiot_desktop_core::{is_resident, load_config, validate_config};
use webapp_host::routes::{RouteDecision, RouteTable};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repo root")
}

/// 全部适配包配置：`packaging/console.toml`（rs-iot 演示包）+ `adapters/<id>/console.toml`。
fn adapter_configs() -> Vec<PathBuf> {
    let root = repo_root();
    let mut paths = vec![root.join("packaging/console.toml")];
    let adapters = root.join("adapters");
    let mut entries: Vec<_> = std::fs::read_dir(&adapters)
        .unwrap_or_else(|error| panic!("读不到 {}: {error}", adapters.display()))
        .map(|entry| entry.expect("adapters/ 条目").path().join("console.toml"))
        .filter(|path| path.is_file())
        .collect();
    entries.sort();
    paths.extend(entries);
    paths
}

#[test]
fn at_least_two_adapters_are_discovered() {
    // 本仓用「两个结构不同的系统」证明基座通用：rs-iot 演示（核心 + 钩子 + 三前端）与
    // simulator-v2 演示（无钩子、后端自带统一入口）。少了一个，下面的契约测试就只覆盖了一种形态。
    let paths = adapter_configs();
    assert!(
        paths.len() >= 2,
        "应至少发现 rs-iot 与 simv2-demo 两个适配包的 console.toml，实际：{paths:?}"
    );
}

#[test]
fn every_adapter_config_loads_and_validates() {
    for path in adapter_configs() {
        let config = load_config(&path)
            .unwrap_or_else(|error| panic!("{} 必须能被内核加载：{error}", path.display()));
        validate_config(&config)
            .unwrap_or_else(|error| panic!("{} 必须通过校验：{error}", path.display()));
        assert!(
            config.app.auto_start && config.app.auto_open,
            "{}：便携演示包须自启并自动打开默认入口",
            path.display()
        );
    }
}

#[test]
fn executables_live_in_bin_and_hooks_are_declared() {
    for path in adapter_configs() {
        let config = load_config(&path).unwrap();
        for service in &config.services {
            assert!(
                service.program.starts_with("bin/"),
                "{}：服务 {} 的 program 须在 bin/ 下：{}",
                path.display(),
                service.id,
                service.program
            );
        }
        for hook in &config.hooks {
            assert!(
                hook.program.starts_with("bin/"),
                "{}：钩子 {} 的 program 须在 bin/ 下：{}",
                path.display(),
                hook.id,
                hook.program
            );
        }
    }
}

#[test]
fn exactly_one_resident_host_reading_console_toml() {
    for path in adapter_configs() {
        let config = load_config(&path).unwrap();
        let residents: Vec<_> = config.services.iter().filter(|s| is_resident(s)).collect();
        assert_eq!(
            residents.len(),
            1,
            "{}：恰有一个常驻控制台（webapp-host），实际 {:?}",
            path.display(),
            residents.iter().map(|s| s.id.as_str()).collect::<Vec<_>>()
        );
        let host = residents[0];
        assert!(
            host.args.iter().any(|arg| arg == "{config_path}"),
            "{}：宿主须直读 console.toml（args 含 {{config_path}}），实际 {:?}",
            path.display(),
            host.args
        );
        // 宿主排在最后并依赖整条链：引导页以「全部 required 服务健康」为进入外壳的门槛。
        assert_eq!(
            config.services.last().map(|s| s.id.as_str()),
            Some(host.id.as_str()),
            "{}：宿主应排在服务列表最后",
            path.display()
        );
        // 宿主必须（直接或经传递）依赖每个非常驻服务：否则某个后端可能排在宿主之后启动，
        // 引导页放行时它还没监听，进页面就是 502。rs-iot 包直接列全，simv2 包经 demo-host 传递。
        let mut reachable = std::collections::BTreeSet::new();
        let mut queue = host.depends_on.clone();
        while let Some(id) = queue.pop() {
            if reachable.insert(id.clone()) {
                if let Some(service) = config.services.iter().find(|s| s.id == id) {
                    queue.extend(service.depends_on.iter().cloned());
                }
            }
        }
        for service in config.services.iter().filter(|s| !is_resident(s)) {
            assert!(
                reachable.contains(&service.id),
                "{}：宿主的依赖链（直接或传递）没覆盖服务 {}（depends_on = {:?}）",
                path.display(),
                service.id,
                host.depends_on
            );
        }
        assert!(
            !config.web_entries.is_empty(),
            "{}：至少一个导航入口",
            path.display()
        );
        assert_eq!(
            config.web_entries.iter().filter(|e| e.default).count(),
            1,
            "{}：恰有一个默认入口",
            path.display()
        );
    }
}

#[test]
fn host_listen_is_explicit_and_loopback() {
    for path in adapter_configs() {
        let config = load_config(&path).unwrap();
        let listen = config.host.listen.as_deref().unwrap_or_else(|| {
            panic!(
                "{}：[host].listen 必须显式声明（导航入口的相对 url 靠它补全）",
                path.display()
            )
        });
        assert!(
            listen.starts_with("127.0.0.1:"),
            "{}：[host].listen 应绑在回环地址，实际 {listen:?}",
            path.display()
        );
    }
}

#[test]
fn every_web_entry_is_routable_by_the_host() {
    for path in adapter_configs() {
        let config = load_config(&path).unwrap();
        let table = RouteTable::from_launcher_config(&path, &config, None);
        for entry in &config.web_entries {
            if !entry.url.starts_with('/') {
                continue; // 绝对 URL（外部站点）不经宿主路由
            }
            let (path_part, query) = match entry.url.split_once('?') {
                Some((p, q)) => (p, Some(q)),
                None => (entry.url.as_str(), None),
            };
            assert!(
                query.is_none(),
                "{}：入口 {} 的 url 不应带查询串（iframe 直载会被壳的导航改写丢掉）：{}",
                path.display(),
                entry.id,
                entry.url
            );
            match table.decide(path_part) {
                RouteDecision::NotFound | RouteDecision::UnknownApi => panic!(
                    "{}：入口 {} 的 url {} 在宿主路由表里没有落点（静态挂载 / 反代都没命中）",
                    path.display(),
                    entry.id,
                    entry.url
                ),
                RouteDecision::Proxy { .. } | RouteDecision::Static { .. } => {}
            }
        }
    }
}

/// 多适配包并存的身份约束（2026-12-30：两套系统因共用 Tauri identifier 无法同时运行）：
/// 每个适配包必须显式声明 `[app].id`，且派生的 Tauri 应用标识互不相同——否则两个包共用
/// 单实例互斥量（第二个包启动即被挡掉）、WebView2 用户数据目录与窗口状态文件。
/// rs-iot 演示包的标识必须与 `tauri.conf.json` 的编译期默认值逐字相同（旧包的数据目录 / 身份不变）。
#[test]
fn adapter_app_ids_map_to_distinct_tauri_identifiers() {
    let mut identifiers = std::collections::BTreeMap::new();
    for path in adapter_configs() {
        let config = load_config(&path).unwrap();
        let id = config.app.id.as_deref().unwrap_or_else(|| {
            panic!(
                "{}：适配包须显式声明 [app].id（Tauri 应用标识按它派生）",
                path.display()
            )
        });
        let identifier = rsiot_desktop_core::paths::runtime_app_identifier(Some(id))
            .unwrap_or_else(|| {
                panic!(
                    "{}：[app].id = {id:?} 不能派生 Tauri 应用标识",
                    path.display()
                )
            });
        if let Some(previous) = identifiers.insert(identifier.clone(), path.clone()) {
            panic!(
                "Tauri 应用标识重复：{identifier}（{} 与 {}）——两个包不能同时运行",
                previous.display(),
                path.display()
            );
        }
    }
    assert!(!identifiers.is_empty());
    let tauri_conf = std::fs::read_to_string(repo_root().join("src-tauri/tauri.conf.json"))
        .expect("读 src-tauri/tauri.conf.json");
    let default_identifier = serde_json::from_str::<serde_json::Value>(&tauri_conf).unwrap()
        ["identifier"]
        .as_str()
        .expect("tauri.conf.json 缺 identifier")
        .to_string();
    let rsiot = identifiers.get(&default_identifier).unwrap_or_else(|| {
        panic!("没有适配包派生到编译期默认标识 {default_identifier}（现有：{identifiers:?}）")
    });
    assert!(
        rsiot.ends_with("packaging/console.toml"),
        "编译期默认标识应由 rs-iot 演示包沿用（它的旧数据目录/单实例身份不能变）：{}",
        rsiot.display()
    );
}
