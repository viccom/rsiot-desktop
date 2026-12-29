# Generic Desktop Base Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use executing-plans to implement this plan task-by-task.

**Goal:** 把 rsiot-desktop 改造为通用桌面编排基座：core 用外部 `[[hooks]]` 取代 rs-iot 内置初始化、webapp-host 路由完全声明式、桌面壳界面可配置；rs-iot 演示包作为第一个适配包（Go `rsiot-init`）等价迁移。

**Architecture:** 分五期实施（P1 路由引擎 → P2 core 通用化 → P3 Go 适配程序与打包 → P4 壳参数化 → P5 清理）。每期独立可回滚、测试全绿后再进入下一期。完整规格见 `docs/2026-12-29-generic-desktop-base-design.md`（下称"设计文档"），本计划给出逐任务步骤、文件、测试与提交点。

**Tech Stack:** Rust（core / webapp-host / Tauri 2.13.1）、Go 1.27（`adapters/rsiot/rsiot-init`，仅标准库）、TOML、axum 0.8。

---

## 约定

- 测试命令统一：`cargo test -j 2 -p rsiot-desktop-core -p webapp-host`；clippy：`cargo clippy -j 2 -p webapp-host -p rsiot-desktop-core --all-targets -- -D warnings`。
- 新增/改写测试一律先失败（TDD）再实现；每个 Task 末尾提交，提交信息用中文、说明"改了什么、为什么"。
- 基线分支 `main@07292aa`（设计文档已提交）；本分支 `feat/generic-desktop-base`。
- 设计文档中的章节编号在任务里以「设计 §X」引用。

---

# Phase 1 — webapp-host 声明式路由（行为保持）

### Task 1.1: core 增加 v2 宿主配置类型与旧字段翻译

**Files:**
- Modify: `core/src/lib.rs`（`HostConfig` 在 `:163-176`；`validate_config` `:635-733`；`load_config` `:330-338`）
- Test: `core/tests/host_config_v2.rs`（新建）

**Step 1: 写失败测试**

```rust
// core/tests/host_config_v2.rs
use std::fs;
use std::path::{Path, PathBuf};
use rsiot_desktop_core::load_config;

fn write(dir: &Path, text: &str) -> PathBuf {
    fs::write(dir.join("console.toml"), text).unwrap();
    dir.join("console.toml")
}

#[test]
fn parses_declarative_host_sections() {
    let dir = temp_test_dir("v2");
    let path = write(&dir, r#"
[host]
listen = "127.0.0.1:21010"
api_prefixes = ["/api"]
[host.upstreams]
core = "http://127.0.0.1:21000"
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
upstream = "core"
strip = "/api/sim"
add_prefix = "/api/v1"
"#);
    let c = load_config(&path).expect("v2 host config must load");
    assert_eq!(c.host.upstreams.get("core").map(String::as_str), Some("http://127.0.0.1:21000"));
    assert_eq!(c.host.static_mounts.len(), 2);
    assert!(c.host.static_mounts[0].spa);
    assert_eq!(c.host.proxies.len(), 3);
    assert_eq!(c.host.proxies[1].match_kind, ProxyMatch::Exact);
    assert_eq!(c.host.proxies[2].add_prefix.as_deref(), Some("/api/v1"));
}

#[test]
fn translates_legacy_host_fields_into_v2_shape() {
    let dir = temp_test_dir("legacy");
    let path = write(&dir, r#"
[host]
listen = "127.0.0.1:21010"
rsiot_base = "http://127.0.0.1:21000"
simulator_base = "http://127.0.0.1:21030"
[host.mounts]
admin = "web/admin"
hmi = "web/hmi"
sim = "web/sim"
shell = "shell"
"#);
    let c = load_config(&path).unwrap();
    // 加载后被翻译为 v2 内部模型（路由引擎只认 v2）：
    assert_eq!(c.host.upstreams.get("core").unwrap(), "http://127.0.0.1:21000");
    assert_eq!(c.host.upstreams.get("sim").unwrap(), "http://127.0.0.1:21030");
    assert_eq!(c.host.proxies.len(), 3);
    let mounts: Vec<&str> = c.host.static_mounts.iter().map(|m| m.mount.as_str()).collect();
    assert_eq!(mounts, vec!["/", "/hmi", "/sim"]);
    assert_eq!(c.shell.dir.as_deref(), Some("shell"));
}

#[test]
fn rejects_proxy_with_unknown_upstream_and_bad_strip() {
    // [[host.proxy]] upstream 不存在 → 加载报错；strip 不是 mount 的边界前缀 → 报错；exact 缺 target → 报错
}
```

（测试辅助 `temp_test_dir` 照 `core/tests/catalog.rs:8-20` 的写法。）

**Step 2: 跑测试确认失败**

Run: `cargo test -j 2 -p rsiot-desktop-core --test host_config_v2`
Expected: 编译失败（`ProxyMatch`、`static_mounts`、`proxies` 等不存在）或断言失败。

**Step 3: 实现最小结构**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMatch { #[default] Prefix, Exact }

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StaticMount {
    pub mount: String,
    pub dir: String,
    #[serde(default)]
    pub spa: bool,
    #[serde(default = "default_index")]
    pub index: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyRule {
    pub mount: String,
    #[serde(rename = "match", default)]
    pub match_kind: ProxyMatch,
    pub upstream: String,
    #[serde(default)]
    pub strip: Option<String>,
    #[serde(default)]
    pub add_prefix: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub websocket: Option<bool>,
}

// HostConfig 新增（旧字段保留，供翻译）：
//   upstreams: BTreeMap<String,String>
//   #[serde(rename = "static", default)] static_mounts: Vec<StaticMount>
//   #[serde(rename = "proxy", default)] proxies: Vec<ProxyRule>
//   api_prefixes: Vec<String>
```

- `load_config` 内新增 `normalize_legacy_host(&mut config)`：当 `static_mounts/proxies/upstreams` 全空且旧字段任一存在时，按设计 §5.6 表翻译；`profile.*.rsiot_base` → `profile.*.upstreams.core`（`ProfileConfig` 同步加 `upstreams`）。
- `validate_config` 增加：upstream 名 `validate_id` + `validate_http_url`；proxy 的 upstream 必须在 `upstreams`；mount 以 `/` 开头、非根不以 `/` 结尾、不以 `/__` 开头；exact 规则必须有 `target` 且不得有 `strip/add_prefix`；prefix 规则 `strip` 必须是 mount 的边界前缀、`target` 必须为 None；`add_prefix` 为空或以 `/` 开头且不以 `/` 结尾；static mount 不重复。
- 同步加 `pub fn effective_upstreams(config, profile) -> BTreeMap<String,String>`（合并 profile 覆盖）并在 `ProfileConfig` 增加 `upstreams: BTreeMap<String,String>` + 校验「profile.upstreams 的键必须存在于 host.upstreams」。

**Step 4: 跑测试确认通过**

Run: `cargo test -j 2 -p rsiot-desktop-core --test host_config_v2`
Expected: PASS（全部 3 个用例）。

**Step 5: 提交**

```bash
git add core/src/lib.rs core/tests/host_config_v2.rs
git commit -m "feat(core): 宿主配置 v2（upstreams/static/proxy）+ 旧字段兼容翻译"
```

---

### Task 1.2: webapp-host 路由引擎表驱动化

**Files:**
- Create: `webapp-host/src/routes.rs`
- Modify: `webapp-host/src/lib.rs:37-115`（HostState）、`:199-206`（fallback）、`:341-378`（route / strip_prefix_boundary 保留为边界工具）
- Test: `webapp-host/tests/routes.rs`（新建）

**Step 1: 写失败测试**

在 `webapp-host/tests/routes.rs` 复用 `host.rs` 的 mock upstream（`spawn_upstream`）与 `get` 辅助，写表驱动用例：

```rust
#[tokio::test]
async fn declarative_table_matches_legacy_behaviour() {
    // 用 v2 config：core→upstream A，sim→upstream B；三静态 + 三代理（与设计 §5.2 等价表同构）
    // 1) /api/gw/login → A /api/v1/user/login（且 query 保留）
    // 2) /api/rsiot/api/v1/rtdatas → A /api/v1/rtdatas
    // 3) /api/sim/config/plant → B /api/v1/config/plant
    // 4) /api/unknown → 404（不回落 SPA）
    // 5) / → admin index；/assets/x → admin 资源；无扩展名未知路径 → admin index（spa）
    // 6) /hmi/ → hmi index；/hmi/x → SPA fallback；/hmix/a → 走 admin（边界）
    // 7) /sim/ → sim index
}

#[tokio::test]
async fn prefix_rules_are_ordered_and_longest_static_wins() {
    // 声明 /api 在 /api/rsiot 前 → 前者先赢（first match wins）
    // 静态 mount "/" 与 "/hmi"：/hmi/a → hmi；"/hmix" → admin
}

#[tokio::test]
async fn exact_proxy_does_not_match_subpath() {
    // mount="/api/gw/login" match="exact": /api/gw/login/x → 不是代理 → /api 404
}
```

**Step 2: 跑测试确认失败**

Run: `cargo test -j 2 -p webapp-host --test routes`
Expected: 编译失败或 404/断言失败（旧 `route()` 忽略新字段）。

**Step 3: 实现**

- `webapp-host/src/routes.rs`：

```rust
pub enum RouteDecision {
    Proxy { base: String, target: String },
    UnknownApi,
    Static { dir: PathBuf, rest: String, spa: bool, index: String },
    NotFound,
}
pub struct RouteTable {
    pub listen: String,
    pub shell_dir: PathBuf,
    pub api_prefixes: Vec<String>,
    pub static_mounts: Vec<(String, PathBuf, bool, String)>, // mount, dir, spa, index
    pub proxies: Vec<ResolvedProxy>, // 已解析 upstream base
}
impl RouteTable {
    pub fn from_config(config_path: &Path, config: &LauncherConfig, profile: Option<&str>) -> Self;
    pub fn decide(&self, path: &str) -> RouteDecision;
}
```

- `HostState` 持 `RouteTable` + 原 `client`；`route()` 改为 `match st.routes.decide(&path)`：
  - `Proxy` → 现有 `proxy(st, req, &target, &base)` 不变；
  - `UnknownApi` → 404 `"unknown api prefix"`；
  - `Static` → 现有 `serve_dir`（改为接收已解析 dir/rest/spa/index，并支持 `spa=false` 时缺失 index → 404）；
  - `NotFound` → 404。
- 保留 `strip_prefix_boundary` 作为 `boundary_match/boundary_strip` 实现基础；`/__shell`、`/__ctl` 路由保持原样（`build_router` 的 nest 与 route 层不动）。
- `HostState` 的 `dir("shell")` 改为 `shell_dir`；`shell_page` 读 `st.shell_dir`。

**Step 4: 跑测试**

Run: `cargo test -j 2 -p webapp-host`
Expected: 新 `routes` 测试通过；旧 `host.rs` 全部通过（`HostState::new` 签名若变，更新 `host.rs` 的 `state_with_bases`/`state` 辅助构造 v2 config）。

**Step 5: 提交**

```bash
git add webapp-host/src/routes.rs webapp-host/src/lib.rs webapp-host/tests/routes.rs webapp-host/tests/host.rs
git commit -m "feat(webapp-host): 声明式路由表（static/proxy/upstreams）取代硬编码 route()"
```

---

### Task 1.3: 旧行为等价回归（host 夹具 + external_dists）

**Files:**
- Modify: `webapp-host/tests/host.rs`（若 Task 1.2 未迁完）、`webapp-host/tests/external_dists.rs`（`real_state` 构造改为读 `packaging/console.toml` 并翻译）

**Step 1:** 在 `external_dists.rs` 把 `real_state()` 改为 `HostState::from_launcher_config(load_config(packaging/console.toml), ...)` 并断言三套 dist 契约不变。
**Step 2:** Run: `cargo test -j 2 -p webapp-host` — Expected: PASS。
**Step 3:** Run: `cargo clippy -j 2 -p webapp-host --all-targets -- -D warnings` — Expected: 0 warning。
**Step 4:** Commit: `test(webapp-host): 路由表改造后既有静态/反代/安全用例全绿`。

---

# Phase 2 — core 通用化（hooks / paths / credentials / vars / 删业务）

### Task 2.1: `paths` 模块（数据目录 / 状态默认 / 占位符）

**Files:**
- Create: `core/src/paths.rs`
- Modify: `core/src/lib.rs`（`pub mod paths;`；`state_dir/log_dir` 默认值使用它）
- Test: `core/tests/paths.rs`（新建；用例从 `core/tests/first_run.rs` 迁：portable/per-user/不可写/占位符）

**Step 1: 写失败测试**

```rust
#[test]
fn data_dir_resolution_order() {
    // 1) [app].data_dir = "custom" → <config_dir>/custom
    // 2) portable.marker 存在 → <config_dir>/data
    // 3) 否则 <user_home>/<app.id>（id 缺省 desktop-console）
    // 4) [app].id 未设且 <user_home>/rsiot-desktop 存在 → 沿用旧目录
}

#[test]
fn placeholders_expand_data_config_state_log() {
    let out = paths::expand("a={data_dir}|b={config_path}|c={state_dir}|d={log_dir}|e={unknown}", ...);
    assert_eq!(out, format!("a={d}|b={c}|c={s}|d={l}|e={{unknown}}"));
}

#[test]
fn data_dir_is_lazy_when_not_needed() {
    // 无 hooks、无 {data_dir} 占位、无显式 data_dir、无 portable.marker → 不要求 HOME 也不建目录
}
```

**Step 2:** Run: `cargo test -j 2 -p rsiot-desktop-core --test paths` — Expected: FAIL。
**Step 3:** 实现 `paths.rs`（设计 §3.2）：`user_data_home()`（复用 `first_run.rs:69-88` 实现）、`data_dir(config_path, config) -> Result<PathBuf>`、`needs_data_dir(config) -> bool`、`state_dir/log_dir`（含旧目录沿用逻辑）、`expand_placeholders(value, ctx)`（ctx 含 data/config/state/log）。`state_dir` / `log_dir` 从 `lib.rs:840-854` 移入并扩展示。
**Step 4:** Run 同上 — Expected: PASS。
**Step 5:** Commit: `feat(core): paths 模块——通用数据/状态目录解析与占位符展开`。

---

### Task 2.2: `credentials` 模块（通用凭据文件契约）

**Files:**
- Create: `core/src/credentials.rs`
- Modify: `core/src/lib.rs`（`pub mod credentials;`）
- Test: `core/tests/credentials.rs`

**Step 1: 写失败测试**

```rust
#[test]
fn read_returns_none_when_file_missing_or_data_dir_unresolvable() { ... }

#[test]
fn read_parses_legacy_shape_and_rejects_invalid_json() {
    // {"username":"admin","password":"p","created_at":1,"applied":false} → Some
    // "not json" → Err
}

#[test]
fn dismiss_deletes_file_and_is_idempotent() {
    // 删除后第二次 dismiss 仍 Ok
}
```

**Step 2:** Run: `cargo test -j 2 -p rsiot-desktop-core --test credentials` — Expected: FAIL。
**Step 3:** 实现 `credentials.rs`（设计 §4.4）：`Credentials { username, password, path }`、`read(config_path, config)`、`dismiss(config_path, config)`；data_dir 解析失败/文件不存在 → `Ok(None)`。
**Step 4:** Run — Expected: PASS。
**Step 5:** Commit: `feat(core): credentials 模块——通用凭据文件读取/删除（取代 first_run 门控）`。

---

### Task 2.3: `net` 模块（`is_loopback_base` 迁出）

**Files:**
- Create: `core/src/net.rs`（或直接并入 `core/src/lib.rs` 顶层）
- Modify: `core/src/lib.rs`（`pub mod net;`）
- Test: `core/tests/net.rs`（从 `first_run.rs:447-459` 的语义与安全用例迁移）

**Step 1:** 写失败测试：`http://127.0.0.1:1` / `http://localhost:1` / `http://[::1]:1` → true；`http://127.evil.com:1`、`https://x`（非回环）、非法 URL → false。
**Step 2:** Run 失败。
**Step 3:** 实现 `net::is_loopback_base`（原 `first_run::is_loopback_base` 实现，去掉对 `loopback_http::parse_http_base` 的依赖，写最小 `host:port` 解析）。
**Step 4:** Run 通过。
**Step 5:** Commit: `refactor(core): is_loopback_base 迁入 net 模块（严格回环判定不变）`。

---

### Task 2.4: `hooks` 模块（配置类型 + 执行器 + 上下文）

**Files:**
- Create: `core/src/hooks.rs`
- Modify: `core/src/lib.rs`（`LauncherConfig.hooks: Vec<HookConfig>`；`validate_config` 校验钩子；CLI 注册稍后）
- Test: `core/tests/hooks.rs`（新建）

**Step 1: 写失败测试**（unix 用 `sh -c`；Windows 用 `cmd /C` 或本测试 `#![cfg(unix)]` + 单测纯逻辑）

```rust
#[test]
fn validation_rejects_unknown_stage_duplicate_id_zero_timeout() { ... }

#[cfg(unix)]
#[test]
fn runs_stages_in_declaration_order_and_forwards_output() {
    // config 含 pre_start 1条、post_start 2条（写文件顺序 + echo 行）
    // 断言：钩子顺序、Progress 收到 step=="hook:<id>" 与 stdout 行
    // 断言：<state_dir>/hook-context.json 是合法 JSON 且含 data_dir/vars/upstreams/profile
}

#[cfg(unix)]
#[test]
fn required_false_warns_and_required_true_fails() {
    // 失败钩子 required=false → start Ok 且进度含告警；required=true → Err
}

#[cfg(unix)]
#[test]
fn timeout_kills_process_tree_and_fails() {
    // sh -c 'sleep 30' timeout_ms=200 → Err（耗时 < 5s）
}

#[cfg(unix)]
#[test]
fn env_and_placeholders_reach_hook() {
    // env 设置 + args 含 {data_dir}/{config_path} → 输出行回显实际值
}
```

**Step 2:** Run: `cargo test -j 2 -p rsiot-desktop-core --test hooks` — Expected: FAIL。
**Step 3:** 实现 `hooks.rs`（设计 §4.1/§4.2）：
- `HookStage`（serde rename_all snake_case）、`HookConfig`（字段见设计 §4.1，`timeout_ms` 缺省 60000，`required` 缺省 true → `Option<bool>`）。
- `pub fn run_stage(config_path, config, stage, data_dir: Option<&Path>, progress) -> Result<(), String>`：构建上下文 JSON（`<state_dir>/hook-context.json`，unix 0600，原子写）、设置 env、解析 program（复用 `service_program` 逻辑，提为 `pub(crate)` 或复制小辅助）、spawn、逐行读 stdout+stderr（两线程 mpsc）、超时杀进程树（Windows 复用 taskkill 逻辑）、写日志 `<log_dir>/hooks/<id>.log`、上报 Progress `step = format!("hook:{}", hook.id)`。
- `run_hook_by_id(config_path, config, id, ...)` 供 CLI。
- 在 `validate_config` 加钩子校验（id 唯一且 `validate_id`、stage 合法、program 非空、timeout != 0）。
**Step 4:** Run — Expected: PASS。
**Step 5:** Commit: `feat(core): [[hooks]] 外部生命周期钩子（上下文 JSON / 逐行进度 / 超时杀树）`。

---

### Task 2.5: 配置 v2 类型（`[vars]`、`[shell]`、`[app]` 新字段、`resident`/`reload_on_profile`、迁移错误）

**Files:**
- Modify: `core/src/lib.rs`（`AppConfig` `:47-83`、`ServiceConfig` `:85-117`、`CatalogEntry` `:119-149`、`LauncherConfig` `:190-212`、`apply_template` `:392-426`、`validate_config`、`resolve_config_path` `:777-814`）
- Test: `core/tests/config_v2.rs`（新建）

**Step 1: 写失败测试**

```rust
#[test]
fn app_v2_fields_and_defaults() {
    // id 缺省 desktop-console；title 缺省 Desktop Console；window 缺省 900/900/640/560
}

#[test]
fn vars_is_opaque_table() {
    // [vars.rsiot] admin_password = "admin" + 数组 → 解析成功，内容原样可序列化为 JSON
}

#[test]
fn shell_config_defaults_and_labels_override() {
    // show_* 缺省 true；labels 合并不丢失缺省键
}

#[test]
fn service_resident_and_reload_on_profile_inherit_from_catalog() { ... }

#[test]
fn legacy_app_fields_fail_with_migration_hint() {
    // [app] first_run = true → Err 含 "[[hooks]]"
    // [app] admin_password / seed_required → Err 含 "[vars.rsiot]" / "required"
}

#[test]
fn legacy_rsiot_section_moves_into_vars_rsiot() {
    // [rsiot] lua_package_catalog_url = "..." → config.vars["rsiot"] 可见
}
```

**Step 2:** Run: `cargo test -j 2 -p rsiot-desktop-core --test config_v2` — Expected: FAIL。
**Step 3:** 实现（设计 §3.1/§3.3/§3.4/§3.5/§6.3/§8.1）：
- `AppConfig`：加 `id/title/window/data_dir/icon`；移除 `first_run/admin_password/seed_required` 行为；为旧字段保留反序列化位（`Option<toml::Value>` 或专用类型）并在 `validate_config` 给出迁移错误。
- `WindowConfig`、`ShellConfig`（`dir/show_*/labels` 合并缺省）、`vars: toml::Table`（`#[serde(default)]`）；`rsiot: Option<toml::Table>` 仅用于翻译到 `vars.rsiot`。
- `ServiceConfig` / `CatalogEntry` 加 `resident: Option<bool>`、`reload_on_profile: Option<bool>`；`apply_template` 继承；`is_resident()` 改为 `service.resident.unwrap_or_else(|| legacy_heuristic(service))`。
- `resolve_config_path`：env 优先 `DESKTOP_CONSOLE_CONFIG`，再兼容 `RSIOT_DESKTOP_CONFIG`；`PROFILE_ENV` 同理新增 `DESKTOP_PROFILE`。
**Step 4:** Run — Expected: PASS。
**Step 5:** Commit: `feat(core): 配置 v2——[vars]/[shell]/[app] 新字段、resident/reload_on_profile、迁移错误`。

---

### Task 2.6: start/stop 接入钩子，删除 first_run/provision 流程

**Files:**
- Modify: `core/src/lib.rs`（`start_services:1658-1827`、`stop_services:2013-2060`、`demo_credentials:1828-1836`、`seed_demo_projects:1844-1945`、`switch_profile:539-600`）
- Delete: `core/src/first_run.rs`、`core/src/provision.rs`、`core/src/loopback_http.rs`（在 Task 2.7/2.8 调用方改完后）
- Test: `core/tests/hooks_lifecycle.rs`（新建）；更新 `core/tests/cli.rs`、`seed_required.rs` → 改写成 hook 语义

**Step 1: 写失败测试**

```rust
#[cfg(unix)]
#[test]
fn start_runs_pre_and_post_hooks_around_services_in_order() {
    // pre_start 写 marker 文件 → 服务启动（sh sleep）→ post_start 写 marker；
    // 断言顺序文件：pre < service-start?（用服务启动脚本写文件） < post
}

#[cfg(unix)]
#[test]
fn pre_start_required_failure_prevents_service_start() { /* Err，服务未起 */ }

#[cfg(unix)]
#[test]
fn post_start_required_failure_returns_err_with_services_running() { /* Err，服务仍活 */ }

#[cfg(unix)]
#[test]
fn stop_runs_pre_stop_and_post_stop_hooks() { ... }

#[cfg(unix)]
#[test]
fn profile_switch_runs_hooks_via_start_stop() { /* 或显式断言不崩溃 */ }
```

**Step 2:** Run — Expected: FAIL。
**Step 3:** 实现：
- `start_services`：`selected` 后解析 `data_dir`（当 `needs_data_dir`；否则 None）；展开占位符（`paths::expand_placeholders` 覆盖 args 与 env，含 `{config_path}`）；`hooks::run_stage(pre_start)` → 循环启动服务 → `hooks::run_stage(post_start)`。删除 `first_run::ensure`、口令轮换、`seed_demo_projects` 调用块。
- `stop_services`：取锁/选择后 `hooks::run_stage(pre_stop)` → 逆拓扑停 → `post_stop`。
- 删除 `demo_credentials` / `seed_demo_projects`。
- `start_one` 的占位符展开改用 `paths`。
**Step 4:** Run `cargo test -j 2 -p rsiot-desktop-core --test hooks_lifecycle` + 既有 `cli_lifecycle` — Expected: PASS。
**Step 5:** Commit: `feat(core): start/stop 接入外部钩子，移除内置首启/口令/播种流程`。

---

### Task 2.7: CLI / doctor / snapshot / profile 通用化

**Files:**
- Modify: `core/src/lib.rs`（`run_cli:2608-2916`、`doctor:2289-2489`、`ui_snapshot:2062-2119`、`system_status:2121-2180`、`switch_profile`、`HELP:2187`）
- Test: `core/tests/cli.rs`、`core/tests/profile.rs`、`core/tests/config_schema.rs`、`core/tests/catalog.rs`（改 v2 断言）

**Step 1: 写/改失败测试**
- `cli.rs`：`init/secure-admin/demo` → exit 2 + stderr 提示；`hooks --json` 输出；`hook <id>` 跑 `sh -c echo`；doctor 对缺失 hook program 报 fail。
- `profile.rs`：`effective_upstreams` 合并；`switch_profile` 不再写 `host.toml`（断言 `host.toml` 不出现）；`reload_on_profile = true` 的服务被重启；`profile_remote` 由上游是否非回环决定。
- `config_schema.rs` / `catalog.rs`：改为 v2 `packaging/console.toml`（本任务需同步 Task 2.9 改 console.toml）。

**Step 2:** Run — Expected: FAIL。
**Step 3:** 实现：
- `UiSnapshot`：去 `rsiot_base`，加 `upstreams: BTreeMap<String,String>`、`shell: ShellView`；`profile_remote` 用 `net::is_loopback_base` 判任一上游。
- `ProfileSwitchReport` 去 `host_rewritten`；`switch_profile` 用 `reload_on_profile`（旧启发式 args 含 `host.toml`）替代 `host_consumers`；不调用 first_run。
- `system_status`：`resident` 由新 `is_resident` 返回。
- `doctor`：移除 seed/rs-iot.toml/host.toml/credentials 检查；加 `hook:<id>` program 存在性；data 项按 `needs_data_dir` 展示。
- CLI：删 `init/secure-admin/demo` 分支（命中时 `CliError::usage("…已移至 rsiot-init / rsiotctl hook")`）；加 `hooks` 与 `hook <id>`；HELP 更新。
- 删除调用 `first_run`/`provision` 的剩余代码；删除三个模块文件与 `pub mod` 声明。
**Step 4:** Run `cargo test -j 2 -p rsiot-desktop-core`（不跑需要真栈的门控测试）— Expected: PASS。
**Step 5:** Commit: `feat(core): CLI/doctor/snapshot/profile 通用化；删除 first_run/provision/loopback_http`。

---

### Task 2.8: webapp-host 改读 console.toml + 控制面通用化

**Files:**
- Modify: `webapp-host/src/main.rs`（`--config` + core `resolve_config_path`；删 `RSIOT_HOST_CONFIG`/`RSIOT_DESKTOP_CONFIG` 双路径）、`webapp-host/src/control.rs`（`snapshot`/`initial_credentials`/`dismiss_credentials` 改 `credentials` 模块；不再用 `first_run`）、`webapp-host/src/lib.rs`（`HostConfig` 副本删除，用 core `LauncherConfig`；`read_entries` 用 core 类型或保持）
- Test: `webapp-host/tests/host.rs`（新增 `snapshot_credentials_from_data_dir`、`host_reads_console_toml_directly`），`external_dists.rs` 更新

**Step 1:** 写失败测试（临时目录建 console.toml + data/credentials.json + `HostState::from_config`，断言 `/__ctl/snapshot` 带 credentials；给旧 env 时仍可解析）。
**Step 2:** Run — Expected: FAIL。
**Step 3:** 实现：
- `main.rs`：`resolve_config_path(arg, true)`（core）→ `load_config` → `active_profile` → `RouteTable::from_config`；控制面用同一 `cfg_path`（删 env 中转）。
- `control.rs`：`initial_credentials` = `credentials::read(&cfg, &config)` 转 JSON；`dismiss` = `credentials::dismiss`；`snapshot` 返回 core `ui_snapshot` + `credentials` 字段。
- `webapp-host/src/lib.rs` 删除自身 `HostConfig`/`HostState::new` 的旧副本逻辑（保留 route table 构造）。
**Step 4:** Run `cargo test -j 2 -p webapp-host` — Expected: PASS。
**Step 5:** Commit: `feat(webapp-host): 直读 console.toml；控制面改用通用凭据模块`。

---

### Task 2.9: 切换 `packaging/console.toml` 到 v2

**Files:**
- Modify: `packaging/console.toml`（按设计 §7.3 完整替换：`[app]` 新字段、`[shell]`、`[catalog.host] args --config {config_path}` + `resident/reload_on_profile`、`[[hooks]]` ×3、`[host]` 表、`[[web_entries]]` 相对 url、`[vars.rsiot]`）
- Modify: `core/tests/config_schema.rs`/`catalog.rs` 断言（Task 2.7 已改）

**Step 1:** Run `cargo test -j 2 -p rsiot-desktop-core --test config_schema --test catalog` — Expected: 先失败（旧 console.toml 缺新字段）。
**Step 2:** 替换 console.toml（设计 §7.3 为准；注意保留 `[shell.labels] close_note` 与原文案一致）。
**Step 3:** Run 同上 — Expected: PASS。
**Step 4:** Commit: `feat(packaging): console.toml 升级 v2（hooks + 声明式宿主 + vars）`。

---

### Task 2.10: src-tauri 最小适配（编译 + 去 first_run）

**Files:**
- Modify: `src-tauri/src/lib.rs`（`:21` import、`:452-511` 凭据命令、`:24` `effective_rsiot_base` 引用、`:266-285` `service_ready` 不变、`set_profile` 报告字段）
- Modify: `src-tauri/Cargo.toml` 如需要（本次不改 feature）

**Step 1:** 改 `initial_credentials` → `rsiot_desktop_core::credentials::read(&path, &config)`；`dismiss_credentials` → `credentials::dismiss`；删 `first_run` import 与 `is_loopback_base(effective_rsiot_base(...))` 门控；`UiSnapshot` 新字段不再引用 `rsiot_base`。
**Step 2:** 构建验证：
```bash
./packaging/build-tauri-windows.sh
# 或（需 Linux GUI 依赖/Docker）：./packaging/build-tauri-linux.sh
```
Expected: 构建成功。若本机无 xwin/docker，至少 `cargo clippy -j 2 -p rsiot-desktop-core --target x86_64-pc-windows-msvc` 全绿（壳交叉构建按 README 前置）。
**Step 3:** Commit: `feat(shell): 适配通用 core（凭据命令去 first_run 门控）`。

---

# Phase 3 — Go `rsiot-init` + 打包 + 门控 e2e

### Task 3.1: Go 模块骨架、上下文读取与 `init`

**Files:**
- Create: `adapters/rsiot/rsiot-init/go.mod`（`module rsiot-init`，go 1.27，无依赖）、`main.go`、`context.go`、`template.go`、`template_test.go`、`init_test.go`

**Step 1: 写失败测试**

```go
func TestRenderRsiotToml_MatchesLegacyShape(t *testing.T) {
    // 断言包含 api_port/api_bind_host/jwt_secret/透传键/ [lux] port+bind_host+data_dir / [log] dir / [mqtt] host=""
    // 断言 jwt_secret 长度 64 hex 且 != 弱常量 qwerty1234567890asdfgh1234567890
}

func TestInit_IdempotentAndMergesPassthrough(t *testing.T) {
    // 首次 init 生成 rs-iot.toml + credentials.json(0600)；
    // 二次 init 不覆盖用户改动；缺透传键时插到首个 [section] 之前
}

func TestInit_FixedPasswordWritesNoCredentials(t *testing.T) { ... }

func TestContextFromEnvAndVars(t *testing.T) {
    // DESKTOP_CONTEXT_FILE JSON → struct（data_dir/upstreams/vars.rsiot/api_port…）
}
```

**Step 2:** Run: `cd adapters/rsiot/rsiot-init && go test ./...` — Expected: FAIL（编译失败）。
**Step 3:** 实现：
- `context.go`：读 `DESKTOP_CONTEXT_FILE`（缺省 `--context`）JSON：`config_path/data_dir/state_dir/log_dir/profile/host_base/upstreams/vars`；`vars.rsiot` 解码为 `RsiotVars { APIPort, LuxPort, Username, AdminPassword, *passthrough, SeedDir, Upstream }`（缺省按设计 §7.2 表）。
- `template.go`：`renderRsiotToml(vars, dataDir, jwtSecret)`、`mergePassthrough(existing string, vars) (string, bool)`（行式合并，规则移植 `first_run.rs:332-380`）、`randomSecret()`、`randomPassword()`、`writePrivate()`（0600，临时文件 + rename）。
- `main.go`：子命令分发 `init | secure-admin | seed`；`init` 实现设计 §7.2.1；输出进度行；`--show-password` 仅手动。
**Step 4:** Run `go test ./...` — Expected: PASS。
**Step 5:** Commit: `feat(rsiot-init): Go 骨架 + 上下文读取 + init 子命令（rs-iot.toml/凭据生成）`。

---

### Task 3.2: `secure-admin` 子命令 + 测试

**Files:**
- Create: `adapters/rsiot/rsiot-init/http.go`、`admin.go`、`admin_test.go`
- Modify: `main.go`

**Step 1: 写失败测试**（`httptest.NewServer` mock 核心：`/api/v1/user/login`、`/api/v1/user/changepass`）
- 固定口令：目标口令可登录 → 无 changepass；旧凭据口令可登录 → changepass 到目标；均不可登录 → 非 0。
- 随机口令：默认 `admin/admin` → changepass 并标 `applied=true`；已应用 → 无操作；`admin` 与凭据口令都 401 → 标 `applied="manual"`。
- 非回环上游 → 打印跳过并退出 0。
**Step 2:** Run `go test ./...` — Expected: FAIL。
**Step 3:** 实现 `http.go`（`login(base,user,pass) (token, ok, err)`、`requestJSON`，错误语义照 `first_run.rs:644-661`）与 `admin.go`。
**Step 4:** Run 通过。
**Step 5:** Commit: `feat(rsiot-init): secure-admin（固定/随机口令轮换，端口见旧 first_run 语义）`。

---

### Task 3.3: `seed`（演示工程播种）+ 测试

**Files:**
- Create: `adapters/rsiot/rsiot-init/seed.go`、`seed_test.go`
- Modify: `main.go`

**Step 1: 写失败测试**（httptest mock 核心按设计 §7.2.3 接口返回状态；用一个临时 seed 目录 + manifest + screen 文件）：
- 首次播种：依次 POST models/devreg/inst/set/startinst，PUT screens；计数与旧 `summary()` 一致。
- 二次播种：GET 已列出全部 → 零写入（幂等）。
- 画面 >128 KiB / slug 非法 / `file` 含 `..` → 装载失败不灌半份。
- 实例 `inststatus` 为 running → 不调 `startinst`；非 running → 调。
- 登录 401 → 返回错误；单步 4xx → 记录错误继续，最终非 0。
**Step 2:** Run — Expected: FAIL。
**Step 3:** 实现 `seed.go`：manifest struct + 校验（`regexp` slug、`filepath` 越界检查、128 KiB）、`loadSeedDirs`、`provision`（严格 1:1 移植 `provision.rs:228-427` 的请求序与幂等）、凭据解析（固定 / credentials.json / `RSIOT_DEMO_PASS`）。
**Step 4:** Run `go test ./...` — Expected: PASS。
**Step 5:** Commit: `feat(rsiot-init): seed 子命令（九屏播种 1:1 移植，幂等/校验/报告）`。

---

### Task 3.4: 打包与门禁更新

**Files:**
- Modify: `packaging/build-package.sh`（Go 构建 + 拷贝 `bin/rsiot-init$EXT` + 平台校验 + buildinfo 记录 go 版本）
- Modify: `packaging/verify-package-shape.sh`（移除 `admin_password`/`seed_required` 标记检查；加新唯一字面量标记；加 `rsiot-init` 新鲜度与形状检查）
- Test: 静态核对（`bash -n`、Linux 打包若有二进制）

**Step 1:** 更新 `build-package.sh`：
```bash
GO_BIN="${GO_BIN:-go}"
$GO_BIN version
(cd "$ROOT/adapters/rsiot/rsiot-init" && CGO_ENABLED=0 GOOS=$GOOS GOARCH=amd64 \
  "$GO_BIN" build -trimpath -o "$PKG/bin/rsiot-init$EXT" .)
verify_platform "rsiot-init" "$PKG/bin/rsiot-init$EXT"
```
（`GOOS` 按 `PLATFORM`：linux→linux，windows→windows；`PKG` 先建 `bin/` 再构建。）
**Step 2:** 更新 `verify-package-shape.sh`：
- 删 `check_marker "bin/rsiotctl$EXT" "admin_password" …`、`"seed_required" …`、壳的 `"seed_required"` 检查；
- 新增：`check_fresh "bin/rsiot-init$EXT" "$ROOT/adapters/rsiot/rsiot-init" "rsiot-init"`；`check_marker` 用新 core 唯一字面量（实现时从新源码挑，建议 `DESKTOP_CONTEXT_FILE`、`reload_on_profile`）；形状检查加 `bin/rsiot-init$EXT`。
**Step 3:** 验证：
```bash
bash -n packaging/build-package.sh packaging/verify-package-shape.sh
# 若本机有 rs-iot/simulator release 产物：
packaging/build-package.sh --platform linux --out /tmp/rsiot-pkg-test
```
Expected: 构建成功、包内 `./bin/rsiotctl doctor` 通过、verify-package-shape 全 ok。若缺外部二进制仅在报告中说明。
**Step 4:** Commit: `build(packaging): 打包 rsiot-init（Go 单二进制）并更新交付字节门禁`。

---

### Task 3.5: 门控 e2e 迁移与旧 Rust 测试清理

**Files:**
- Modify: `core/tests/rsiot_stack.rs`（新 config + `RSIOT_INIT_BIN` 环境变量/默认 `bin/rsiot-init`）、`core/tests/seed_provision.rs`（改跑 `rsiotctl hook rsiot-seed` 或直接 `rsiot-init seed`）
- Delete: `core/tests/first_run.rs`、`core/tests/admin_rotate.rs`、`core/tests/seed_required.rs`、`core/tests/seed_manifest.rs`（其断言由 Go 测试 `template_test.go`/`seed_test.go` 覆盖；数据一致性若仍需保留可改为纯 JSON 检查放 Go）
- Test: 既有 `cargo test` 全绿（门控测试按环境变量跳过）

**Step 1:** 移植断言：`core/tests/seed_required.rs` 的可见性语义改为 `hooks required=true/false` 用例（已由 Task 2.6 的 `hooks_lifecycle.rs` 覆盖，可删除）；`seed_manifest.rs` 的自洽检查迁到 Go `seed_test.go`（读 `seed/ninescreen` 的测试标注相对路径）。
**Step 2:** 更新 `rsiot_stack.rs`：
- config 指向新 schema（用临时 console.toml 写 hooks，`program` 指向 `RSIOT_INIT_BIN`）；`RSIOT_DESKTOP_STACK_RSIOT`/`_SIM`/`_HOST` 环境变量含义不变。
**Step 3:** 运行（无外部二进制时门控跳过）：
```bash
cargo test -j 2 -p rsiot-desktop-core --test rsiot_stack --test seed_provision
```
Expected: 未设环境变量 → SKIP（print skip）；设置了真栈 → PASS。
**Step 4:** Commit: `test(core): rs-iot 真栈 e2e 迁移到 v2 配置 + rsiot-init；删除已外移的单测`。

---

# Phase 4 — 桌面壳参数化

### Task 4.1: `[shell]` / `[app].window` / `[app].icon` 进 `UiSnapshot`

**Files:**
- Modify: `core/src/lib.rs`（`ui_snapshot` 加 `shell: ShellView`；`ShellView` 类型；缺省 labels）
- Test: `core/tests/config_v2.rs` 增断言 / 新 `core/tests/snapshot_shell.rs`

**Step 1:** 写失败测试：默认 labels 合并（`start/stop/exit/services/refresh/close_note/tray_show/tray_quit`）；`show_*` 缺省 true；配置覆盖后 snapshot 反映；`title` 缺省 `Desktop Console`。
**Step 2:** Run 失败。
**Step 3:** 实现 `ShellConfig::resolved()` 与 `UiSnapshot.shell`；默认 `close_note` 通用文案（按 `close_behavior` 拼）；`title` 从 `app.title`。
**Step 4:** Run 通过。
**Step 5:** Commit: `feat(core): UiSnapshot.shell（顶栏开关与文案）+ ShellView 缺省值`。

---

### Task 4.2: src-tauri 标题 / 图标 / 窗口 / 托盘

**Files:**
- Modify: `src-tauri/Cargo.toml`（`tauri` features 加 `image-png`、`image-ico`）
- Modify: `src-tauri/src/lib.rs`（`run()` 加载 `StartupUi`；`:236-264` 托盘 tooltip/菜单文案；`:550-585` 窗口标题/尺寸/图标）
- Modify: `src-tauri/capabilities/default.json`（`remote.urls` → `["http://127.0.0.1:*", "http://localhost:*"]`）

**Step 1:** 实现 `StartupUi { title, icon: Option<Image>, window }`（`run()` 内 `load_config`，失败回落缺省）：
- `.title(&ui.title)`；`inner_size(ui.window.width, height)`；`min_inner_size(...)`（`WindowConfig` 缺省同现值）。
- `let image = ui.icon_path.and_then(|p| Image::from_path(p).ok());` → `WebviewWindowBuilder::icon(image.clone())` / `TrayIconBuilder::icon(image)`；失败回落 `default_window_icon`。
- 托盘 tooltip = `format!("{}：左键显示/隐藏，右键菜单", ui.title)`；托盘菜单项文案来自 `shell.labels.tray_show` / `tray_quit`。
**Step 2:** 构建验证：
```bash
./packaging/build-tauri-windows.sh
./packaging/build-tauri-linux.sh
```
Expected: 成功。检查 `cargo metadata` 中 tauri 已带 image feature。
**Step 3:** Commit: `feat(shell): 窗口标题/图标/尺寸与托盘文案参数化；capabilities 端口通配`。

---

### Task 4.3: 外壳页 / 引导页使用 `shell` 配置

**Files:**
- Modify: `webapp-host/assets/shell/app.js`、`index.html`、`bootstrap.js`、`bootstrap.html`
- Modify: `webapp-host/tests/e2e/shell_nav.mjs`、`bootstrap.mjs`（mock snapshot 增加 `shell`、`upstreams`，删 rs-iot 断言）

**Step 1:** 写/改 e2e：
- `shell_nav.mjs` 的 `/__ctl/snapshot` mock 加 `shell: { show_title: true, show_nav: true, ..., labels: {...} }`；断言按钮文案来自 labels；新增一个 mock 场景 `show_services:false` 断言按钮 hidden。
- `bootstrap.mjs` mock snapshot 加 `shell.labels.start`；断言「启动」按钮文案。
**Step 2:** Run: `node webapp-host/tests/e2e/shell_nav.mjs && node webapp-host/tests/e2e/bootstrap.mjs`（无 playwright 会 SKIP；有则 FAIL）。
**Step 3:** 改资产：
- `app.js`：`renderEntries()` 依 `snapshot.shell.show_nav`；`title` 依 `show_title`；profile 依 `show_profile`；services 按钮依 `show_services`；exit 按钮依 `show_exit`；所有写死中文替换为 `labels.*`（start/stop/exit/services/refresh/close_note/tray_show/tray_quit）；`close-note` 用 `labels.close_note`（缺省用通用说明）；标题回落 `Desktop Console`。
- `index.html`/`bootstrap.html`：`<title>`/`<h1>` 改通用占位（`Desktop Console`）；按钮文案由 JS 覆盖。
- `bootstrap.js`：重试/步骤文案用 `labels.start` 等（snapshot 取不到时用通用缺省）。
**Step 4:** Run e2e（若可用）Expected: PASS。
**Step 5:** Commit: `feat(shell): 外壳页/引导页改用 [shell] 开关与文案，去掉 rs-iot 硬编码文案`。

---

# Phase 5 — 清理与文档

### Task 5.1: 移除兼容翻译层（发布一个周期后）

> **本周期不做**：按设计 §8.4，旧配置/旧 env/旧目录名的兼容翻译需保留一个发布周期；
> 本版继续保留并用测试锁定（见验收表第 799 项），下个版本再移除。

**Files:** `core/src/lib.rs`（删旧 `HostConfig` 字段、`RsiotPassthrough` 兼容、旧 env 别名、旧目录名沿用、`first_run` 迁移错误字段）、`webapp-host/src/main.rs`（旧 env）、对应测试
**Step 1:** 用 `rg -n "rsiot_base|simulator_base|RSIOT_DESKTOP_CONFIG|RSIOT_HOST_CONFIG|first_run|seed_required|admin_password" core/src webapp-host/src src-tauri/src` 列出残留并逐个清除。
**Step 2:** `cargo test` 全绿；**Step 3:** Commit: `refactor: 移除配置/环境变量兼容层（v2 稳定）`。

### Task 5.2: 文档与说明

**Files:** `README.md`、`packaging/README-WINDOWS.txt`、`NOTICE.md`（若引用旧行为）、`packaging/console.toml` 注释
**Step 1:** 更新命令（`rsiotctl hooks/hook`、`rsiot-init init|secure-admin|seed`、`[vars.rsiot]`、`[[hooks]]`、声明式宿主）；说明 `BREAKING` 变更与迁移表（设计 §8）。
**Step 2:** Commit: `docs: 更新 README 与 Windows 说明到通用基座 v2`。

### Task 5.3: 最终门禁与 Windows 真机清单

**Steps:**
```bash
cargo test -j 2 -p rsiot-desktop-core -p webapp-host
cargo clippy -j 2 -p webapp-host -p rsiot-desktop-core --all-targets -- -D warnings
cargo clippy -j 2 -p rsiot-desktop-core --target x86_64-pc-windows-msvc --all-targets -- -D warnings
(cd adapters/rsiot/rsiot-init && go test ./... && go vet ./...)
./packaging/build-tauri-windows.sh
packaging/build-package.sh --platform windows --zip
```
- 真机（Windows）执行设计 §10.3 新增清单：`rsiot-init.exe` 可执行；钩子失败引导页显示并可重试；标题/图标来自配置；`[shell]` 开关与文案生效；自定义 `[host].listen` 端口下同源桥可用。
**Commit:** `chore: 通用基座 P5 门禁与真机清单`。若真机未跑，在交付说明中显式标注「未验证」。

---

## 验收检查表（全部完成才算 Done）

- [x] `core/tests/generic_config.rs`：不含 rs-iot 词的配置能 start/stop/status + 钩子 + 静态/反代（设计 §10.3 G1；路由侧由 `webapp-host/tests/routes.rs` 同构配置覆盖）。
- [x] `rg -i "rsiot|rs-iot|devmodel|ninescreen" core/src webapp-host/src src-tauri/src` 在通用层仅剩 crate/env 名、兼容翻译层与迁移错误文案（设计 §2.2 边界；兼容层按 §8.4 保留一个周期）。
- [x] 新增第 4 个静态挂载 / 第 3 个上游仅改 `console.toml`（`webapp-host/tests/routes.rs::fourth_static_mount_and_third_upstream_are_config_only`）。
- [x] rs-iot 三件套迁移：Go 单测全绿；`rsiot_stack`/`seed_provision` 门控真栈通过（ninescreen 种子 7 模型/7 设备/3 实例/9 画面）。
- [x] 壳参数化：title/icon/window/`[shell]` 生效（core 契约测试 + 外壳页 e2e + Linux/Windows 壳构建通过）；capabilities 端口通配已用 urlpattern 0.6 验证（`http://127.0.0.1:*` 匹配任意端口）；**Windows 真机未验**。
- [x] `verify-package-shape.sh` 更新后交付门禁通过（Windows 便携包：形状/新鲜度/标记/`rsiot-init` 全 ok；Windows 包内 doctor 需真机）。
- [x] 旧配置兼容矩阵（设计 §8.1）有用例覆盖（host/profile/app/rsiot/env 别名）；破坏性变更写入 README 与提交信息。
