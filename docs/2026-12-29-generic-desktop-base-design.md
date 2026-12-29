# rsiot-desktop 通用桌面基座改造设计

- 日期：2026-12-29
- 基线：`main` @ `33a3345`（rsiot-desktop）
- 关联：`rs-iot/docs/designs/2026-12-28-thin-client-a-plan.md`（TCA）、`docs/2026-12-29-windows-delivery-postmortem.md`
- 状态：设计稿（待评审）

### 用户决策（2026-12-29 确认）

| # | 决策 |
|---|---|
| D1 | 桌面壳的「菜单栏」= 外壳页的**网页顶栏**（不做窗口原生菜单）。 |
| D2 | rs-iot 初始化逻辑外置为 **Go 单二进制** `rsiot-init`（不依赖 Python/Node 运行时）。 |
| D3 | 初始化 / 生命周期扩展 = **外部脚本钩子**（语言无关），core 不内置任何业务初始化。 |
| D4 | `webapp-host` 定位 = 托管前端静态文件 + 反代 API；路由 / 上游 / 静态挂载全部**声明式**。 |
| D5 | 通用层（core / host / shell）不出现 rs-iot 业务词；rs-iot 只作为**适配包**（配置 + 外部程序 + 资产）接入。 |

---

## 0. 摘要

当前 `rsiot-desktop` 的**编排内核**已经是业务无关的（服务声明、拓扑、健康门、PID 归属、锁、状态），但三处把它绑成了 rs-iot 专用：

1. `core` 内置了 rs-iot 的**首启配置生成 + 口令轮换 + 演示工程播种**（`first_run.rs` 971 行、`provision.rs` 990 行），并通过 `[app].first_run/admin_password/seed_required` 与 `[rsiot]` 透传段生效。
2. `webapp-host` 的路由写死为「三前端两后端」（`route()`，`webapp-host/src/lib.rs:349-378`）。
3. `rsiot-desktop` 壳的标题 / 托盘文案硬编码，图标编译期固定，网页顶栏内容与文案不可配置。

本设计把三者分别改为：**外部生命周期钩子**（core 只负责跑外部命令）、**声明式路由表**（`[[host.static]]` / `[[host.proxy]]` / `[host.upstreams]`）、**参数化外壳**（标题 / 窗口 / 图标 / 顶栏开关与文案）。rs-iot 演示包改为该基座的第一个配置化实例，初始化逻辑由 Go 单二进制 `rsiot-init` 经钩子执行。

**不改**：各前端 dist 的构建与产物、rs-iot / lux / simulator 核心、`/__shell` 与 `/__ctl` 协议、webapp-host 已修的安全闸（Host 白名单、CSRF、路径穿越、`is_loopback` 严格判定）、现有服务编排语义（拓扑 / 健康 / PID / 锁 / 状态 / profile / 关窗三态）。

---

## 1. 现状事实（as-is，以基线代码为准）

### 1.1 仓库与二进制

| 产物 | 源 | 规模（基线） | 现状职责 |
|---|---|---|---|
| `rsiotctl` | `core/src/bin/rsiotctl.rs:1-11` → `core/src/lib.rs:2608` | 11 行入口 | 编排 CLI：`status/start/stop/init/secure-admin/demo/profile/catalog/doctor/snapshot`（`core/src/lib.rs:2187`） |
| `webapp-host` | `webapp-host/src/main.rs`（47 行）、`lib.rs`（806 行）、`control.rs`（392 行） | 约 1245 行 | 单口同源宿主：三套静态挂载 + 三条 API 反代 + `/__shell` 外壳页 + `/__ctl/*` 控制面 |
| `rsiot-desktop`（Tauri 壳） | `src-tauri/src/lib.rs`（620 行） | 620 行 | 单实例 / 单窗口 / 托盘 / 关窗三态 / 引导页 → 宿主 `/__shell` / 首启凭据弹框 / profile 切换 |
| （包内程序）`rs-iot`、`simulator` | 各仓 | — | 由 `console.toml` 声明的被托管服务 |

`core` 内部：`lib.rs` 3547 行（含测试）、`first_run.rs` 971 行、`provision.rs` 990 行、`loopback_http.rs` 280 行、`web_origin.rs` 86 行。

### 1.2 当前配置模型（`core/src/lib.rs`）

所有结构体 `#[serde(deny_unknown_fields)]`，未知键加载期 fail-fast（`load_config` `core/src/lib.rs:330-338`）。

| 段 / 结构 | 字段 | 现状语义 | 位置 |
|---|---|---|---|
| `[app]` `AppConfig` | `title`、`auto_start`、`auto_open`、`close_behavior`（keep/stop/tray）、`state_dir`（缺省 `.rsiot-desktop`）、`log_dir`、`default_profile`、`first_run`、`admin_password`、`seed_required` | 前 7 项通用；后 3 项 rs-iot 专用（`first_run` 触发 `first_run::ensure`） | `core/src/lib.rs:47-83` |
| `[catalog.<name>]` `CatalogEntry` | `program/args/cwd/env/depends_on/health/log/start_timeout_ms/stop_timeout_ms/required/enabled` | 随包模板；实例非空字段覆盖 | `:119-149`、`:392-426` |
| `[[services]]` `ServiceConfig` | `id/template/name/program/args/cwd/env/depends_on/health/log/start_timeout_ms/stop_timeout_ms/required` | 被托管进程 | `:85-117` |
| `[[web_entries]]` `WebEntryConfig` | `id/title/url/service/default` | 外壳页导航；`url` 必须是 `http(s)://`（`:711-716`）；`service` 指定就绪门槛 | `:151-161` |
| `[host]` `HostConfig` | `listen`、`rsiot_base`、`simulator_base`、`mounts`（`admin/hmi/sim/shell → 目录`） | 只有两个上游、挂载键名写死 | `:163-176` |
| `[profile.<name>]` `ProfileConfig` | `rsiot_base`（覆盖宿主反代核心基址）、`skip`（不启动的服务 id） | 本地/远端核心切换 | `:178-188` |
| `[rsiot]` `RsiotPassthrough` | `lua_package_catalog_url/verify_keys/devmodel_catalog_url/token/projection` | 透传进首启生成的 `rs-iot.toml` 顶层 | `:214-231` |

校验（`validate_config` `core/src/lib.rs:635-733`）：服务 id 唯一且 `[A-Za-z0-9_-]{1,48}`（`:622-633`）；依赖存在且无环（`topo_order` `:1119-1155`）；health 仅 `tcp://` / `http://`（`:735-755`）；profile 的 `skip` 必须引用已有服务；web entry `url` 必须 http(s)、最多一个 `default`。

### 1.3 当前通用能力（保留并沿用）

- **配置定位**（`resolve_config_path` `:777-814`）：`--config` > env `RSIOT_DESKTOP_CONFIG` > cwd / exe 上级 3 层的 `console.toml` 或 `rsiot-desktop.toml`。
- **程序解析**（`service_program` `:882-944`）：相对路径相对配置目录；裸名先查配置目录（含 `.exe` 跨平台互补）；否则 PATH。
- **状态目录**（`:840-846`）：`[app].state_dir` 缺省 `.rsiot-desktop`；`state.json` 原子写（临时文件 + rename，`:1019-1033`）；`orchestrator.lock` 跨进程互斥（`:1040-1117`，死锁回收 `reclaim_stale_lock` `:1098`）。
- **PID 归属**（`process_snapshot`/`process_matches` `:1162-1281`）：exe 路径优先、cmd 参数次之、裸名按映像名；Linux 去 ` (deleted)`、Windows 忽略大小写。
- **健康检查**（`check_health` `:1297-1349`）：`tcp://host:port` / `http://host:port/path`（GET 判 2xx/3xx）。
- **启动/停止**（`start_services` `:1658-1827`、`stop_services` `:2013-2060`）：锁 → 活动 profile → 选集合（不点名只起 `required != false` 的核心链，`:1610-1617`）→ 拓扑序启动（`start_one` `:1400-1515`，写日志、`CREATE_NO_WINDOW`、探测可写、落 PID、等健康 `wait_healthy` `:1565-1607`）→ 逆拓扑停止（`terminate` `:1947-2011`，Windows `taskkill /T` 回退 `TerminateProcess`）。
- **常驻控制台**（`is_resident` `:946-958`）：当前按程序文件名以 `webapp-host` 开头判定；常驻服务不进「停止全部」。
- **profile**（`profile_state_path` `:443`、`active_profile_with` `:449-490`、`switch_profile` `:539-600`）：env `RSIOT_DESKTOP_PROFILE` > `<state_dir>/profile` > `[app].default_profile` > `local`；切换时停掉新 profile 跳过的运行中服务、重启宿主、按新 `rsiot_base` 重写 `host.toml`，若切换前有服务在跑则重新 `start`。
- **退出标记**（`:966-980`）：`<state_dir>/exit.requested`；壳每 500ms 轮询消费（`src-tauri/src/lib.rs:213-232`）。
- **快照/状态**（`ui_snapshot` `:2062-2119`、`system_status` `:2121-2180`）：`rsiot_base`、`profile_remote`、`services[].resident/required/skipped` 等。
- **doctor**（`:2289-2489`）：配置 / profile / 数据目录 / 程序存在性 / 端口占用 / 可写性；退出码 `0/2/3`（`:2182-2185`）。

### 1.4 rs-iot 耦合清单（本次要移除/外移的债）

| # | 耦合点 | 位置（基线） | 内容 | 目标处置 |
|---|---|---|---|---|
| C1 | 首启配置生成 | `core/src/first_run.rs:120-178`（`ensure_in`）、`:291-325`（`render_rsiot_toml`）、`:391-434`（`render_host_toml_with`）；调用 `core/src/lib.rs:1689-1704`、`:581-597`、`:2521-2605` | `first_run` 生成 `rs-iot.toml`（JWT secret / 端口 / lux / mqtt）、`host.toml`、`credentials.json` | **外移 Go**：`rsiot-init init`（pre_start 钩子）；`host.toml` 消除（host 直读 console.toml） |
| C2 | 管理员口令轮换 / 固定口令 | `first_run.rs:548-661`（`ensure_fixed_admin_password` / `ensure_admin_rotated` / `rotate_admin_password` / `login`）；调用 `core/src/lib.rs:1767-1804`、`:2778-2802`；shell `src-tauri/src/lib.rs:452-511`；host `webapp-host/src/control.rs:105-160`、`:236-...` | 登录核心、`/api/v1/user/changepass`、`credentials.json` 的 `applied` 状态 | **外移 Go**：`rsiot-init secure-admin`（post_start 钩子，required=false）；core 只保留**通用凭据文件读取/展示/删除** |
| C3 | 演示工程播种 | `core/src/provision.rs:228-427`（`provision`）、`:147-196`（`load_seed`）、`:120-135`（`seed_dirs`）；调用 `core/src/lib.rs:1805-1827`（start 内）、`:2803-2870`（CLI demo）、`:2325-2351`（doctor） | 读 `seed/<name>/manifest.json`，按 rs-iot REST `/api/v1/devmodel/set`、`/devreg/set`、`/inst/set`、`/startinst`、`/screens/<slug>` 幂等灌库 | **外移 Go**：`rsiot-init seed`（post_start 钩子，required 取代 `seed_required`） |
| C4 | `[rsiot]` 透传段 | `core/src/lib.rs:208-231`、`first_run.rs:247-289` | 写入 `rs-iot.toml` 顶层的 Hub/DMP 配置 | 改为通用 `[vars]`（core 不解释），适配脚本从钩子上下文读取 |
| C5 | 宿主路由硬编码 | `webapp-host/src/lib.rs:349-378`（`route`）、`:37-47`（`HostConfig` 只有 `rsiot_base`/`simulator_base`）、`:371-377`（按字面取 `hmi`/`sim`/`admin`） | 三条反代 + 三个静态前缀写死，加第 4 个前端需改代码 | **声明式路由表**（`[[host.static]]` / `[[host.proxy]]` / `[host.upstreams]`） |
| C6 | 常驻判定靠文件名 | `core/src/lib.rs:946-958` | `program` 文件名以 `webapp-host` 开头即常驻 | 新增显式字段 `resident`（保留旧启发式兼容） |
| C7 | profile 重写 `host.toml` | `core/src/lib.rs:539-600`（`host_consumers` 靠 args 含 `host.toml` 判定，`:566-572`；重写 `:581-597`） | 宿主重启靠文本匹配 | 新增 `reload_on_profile` 字段；上游覆盖在宿主启动时解析，不再写文件 |
| C8 | 壳文案 / 品牌硬编码 | `src-tauri/src/lib.rs:241`（托盘 tooltip）、`:563`（窗口标题）；`webapp-host/assets/shell/index.html:6,11,24,34-35`、`app.js:193,196`、`bootstrap.html:6,11`、`bootstrap.js:70,76,109` | `"rs-iot 桌面"`、「rs-iot 核心、仿真器」文案 | `[app].title` 贯穿窗口/托盘/顶栏；`[shell]` 开关与 `[shell.labels]` 文案 |
| C9 | 首启凭据弹框门控 | `src-tauri/src/lib.rs:453-480`、`webapp-host/src/control.rs:105-160`、`core/src/lib.rs:2114`（`profile_remote` 用 `is_loopback_base(rsiot_base)`） | 依赖 `first_run` / `admin_password` / 回环判定 | 通用化：`<data_dir>/credentials.json` 存在即展示；`profile_remote` = 生效上游中存在非回环基址 |
| C10 | 配置名 / 环境变量 / 目录名 | `core/src/lib.rs:778-783`（`console.toml`/`rsiot-desktop.toml`、`RSIOT_DESKTOP_CONFIG`）、`:438`（`RSIOT_DESKTOP_PROFILE`）、`:840-846`（`.rsiot-desktop`）、`first_run.rs:106`（用户目录 `rsiot-desktop`）、`webapp-host/src/main.rs:36-38`（`RSIOT_HOST_CONFIG`/`RSIOT_DESKTOP_CONFIG`） | rs-iot 品牌命名 | 新名为主、旧名别名兼容一个周期；缺省目录名改通用值，rs-iot 适配包显式固定旧值 |
| C11 | doctor 的 rs-iot 项 | `core/src/lib.rs:2325-2439`（seed / `rs-iot.toml` / `host.toml` / `credentials.json applied`） | 检查 rs-iot 生成物 | 移除；改为检查钩子程序存在性等通用项 |
| C12 | 首启凭据/播种路径依赖 `loopback_http` | `core/src/loopback_http.rs`（280 行，仅被 `first_run`/`provision` 使用） | 自写 HTTP/1.1 客户端 | 随 C1-C3 一起删除 |

### 1.5 当前测试盘点（`cargo test` 85 通过）

| 文件 | 数量 | 性质 | 处置 |
|---|---|---|---|
| `core/tests/catalog.rs` | 6 | 通用（catalog/unknown 字段；其中 `packaging_console_declares_templates_for_every_service` 锁定当前 console.toml） | 保留；适配 v2 console.toml |
| `core/tests/cli_lifecycle.rs` | 12 | 通用（拓扑/日志 tail/强杀/锁/只读目录/原子状态） | 保留 |
| `core/tests/cli.rs` | 7 | 混：status/start/stop/doctor/退出码通用；`first_run_config`、`doctor_reports_pending_then_ok_after_init_and_init_is_idempotent` 专用 | 通用保留；专用改写为 `[[hooks]]` 等价用例 |
| `core/tests/config_schema.rs` | 5 | 锁定 `packaging/console.toml` 旧 schema（`host.mounts`/`rsiot_base`/`seed_required`） | 改为锁定 v2 schema 字段与拓扑 |
| `core/tests/profile.rs` | 4 | 混：profile 解析通用；`effective_rsiot_base`、`switch_profile` 重写 host.toml 专用 | 改为 `effective_upstreams` / 重启宿主语义 |
| `core/tests/first_run.rs` | 7 | rs-iot 专用（生成三文件 / 幂等 / portable / 占位符） | 占位符与数据目录用例移入新 `paths` 测试；生成物用例移 Go |
| `core/tests/admin_rotate.rs` | 4 | rs-iot 专用（mock 核心轮换口令） | 移 Go 单测（httptest） |
| `core/tests/seed_manifest.rs` | 4 | 种子数据一致性（与 plant/端口锁定） | 保留为纯 JSON/数据测试（去 core 模块依赖）或移 Go |
| `core/tests/seed_provision.rs` | 1 | 门控真栈（`rsiotctl demo`） | 改为 Go `rsiot-init seed` 的门控 e2e |
| `core/tests/seed_required.rs` | 2 | `seed_required` 失败语义 | 改写为 `[[hooks]] required = true` 失败语义 |
| `core/tests/rsiot_stack.rs` | 1 | 门控真栈（三服务 + 反代 + stop 无孤儿） | 更新为新 console.toml + `rsiot-init` |
| `webapp-host/tests/host.rs` | 20 | 通用安全/静态/反代 + 旧路由断言 | 改写 fixture 为 v2 路由表；新增表驱动匹配用例；安全用例不动 |
| `webapp-host/tests/external_dists.rs` | 3 | 真实 dist 契约（admin/hmi/sim） | 保留（配置改为 v2，断言不变） |
| `webapp-host/tests/e2e/{shell_nav,bootstrap}.mjs` | — | 真实外壳页 + 真实 `app.js`/`bootstrap.js` 的 Playwright 回归 | 更新 mock snapshot 字段（`shell` 取代 `rsiot_base` 等）与文案断言 |

---

## 2. 目标架构

### 2.1 分层

```
┌──────────────────── rsiot-desktop（通用桌面壳，Tauri）────────────────────┐
│ 单实例 / 单窗口（bootstrap → 宿主 /__shell）/ 托盘 / 关窗三态 / exit 标记消费 │
│ 窗口标题·图标·尺寸 = [app]；顶栏开关·文案 = [shell]（经 snapshot 下发）      │
└───────────────┬──────────────────────────────────────┬───────────────────┘
                │ IPC（仅内嵌引导页：start/enter_shell）  │ 网页 /__ctl/*（外壳页同源）
┌───────────────▼────────────────┐       ┌───────────────▼───────────────────┐
│ webapp-host（通用单口 Web 宿主） │       │ core（通用编排内核）               │
│ 声明式 static / proxy / upstream│──────▶│ 服务/拓扑/健康/PID/锁/状态/profile │
│ /__shell 外壳页  /__ctl 控制面   │ 委托  │ [[hooks]] 外部钩子  [vars] 透传    │
│ 安全闸（Host 白名单/CSRF/穿越）  │       │ 数据目录 / 占位符 / 凭据文件(通用)  │
└───────────────┬────────────────┘       └───────────────┬───────────────────┘
                │ 读                                        │ 读
                └──────────────┬───────────────────────────┘
                               ▼
                  console.toml（单一配置事实源）
                               ▲
        ┌──────────────────────┴───────────────────────────┐
        │ rs-iot 适配包（非 Rust）：bin/rsiot-init(Go) +     │
        │ seed/ + web/{admin,hmi,sim}/ + shell/ + 打包配方   │
        └──────────────────────────────────────────────────┘
```

### 2.2 边界规则

1. **通用层零业务词**：`core`、`webapp-host`、`src-tauri` 的源码与二进制中不得出现 `rs-iot` / `simulator` / `hmi` 等业务标识（测试 fixture 与被锁定示例除外）。业务差异只能通过 `console.toml` + 外部程序（服务 / 钩子）表达。
2. **两套协议保持稳定**：`/__shell` + `/__ctl/*` 是壳 ↔ 宿主的契约，保留既有路径与语义（`webapp-host/src/control.rs:271-283`），只做通用化扩展。
3. **配置单一事实源**：`console.toml` 是唯一事实源；删除首启生成的 `host.toml` 中间文件（见 §5.6）。
4. **外部程序契约化**：钩子的输入（env + 上下文 JSON）、输出（stdout 行 → 进度）、退出码、幂等要求写入本文档 §4.4，任何语言都可实现。
5. **兼容层有期限**：旧字段/旧环境变量/旧目录名的兼容翻译只保留一个发布周期，在 P5 统一清理（见 §8）。

### 2.3 二进制职责

| 二进制 | 通用化后职责 | 不负责 |
|---|---|---|
| `rsiotctl` | 通用编排 CLI：`status/start/stop/hooks/hook/profile/catalog/doctor/snapshot` | 任何 rs-iot 业务初始化 |
| `webapp-host` | 通用同源宿主：声明式静态挂载 + 声明式反代 + 外壳页 + `/__ctl` 控制面 + 安全闸 | 业务 API 逻辑；业务口令/播种 |
| `rsiot-desktop` | 通用桌面壳：窗口/托盘/引导/外壳页容器，全部界面属性来自配置 | 进程管理（全委托 core） |
| `rsiot-init`（新，适配包） | rs-iot 初始化：`init` / `secure-admin` / `seed`（Go 单二进制） | 通用编排 |

---

## 3. 配置 Schema v2 总览

完整示例见 §7.3。顶层结构：

```toml
[app]                 # 应用属性（标题、图标、窗口、关窗、目录）
[catalog.<name>]      # 服务模板（不变 + resident/reload_on_profile）
[[services]]          # 服务实例（不变）
[[hooks]]             # 生命周期钩子（新）
[[web_entries]]       # 外壳页导航（url 可为相对路径）
[host]                # 监听、API 命名空间、上游
[host.upstreams]      # 命名上游表（新）
[[host.static]]       # 静态挂载（新）
[[host.proxy]]        # 反代规则（新）
[profile.<name>]      # 跳过服务 + 上游覆盖（泛化）
[shell]               # 网页顶栏开关（新）
[shell.labels]        # 顶栏/托盘文案（新）
[vars]                # 对 core 不透明的扩展配置表（新）
```

### 3.1 `[app]`（`core/src/lib.rs:47-83` 演化）

| 字段 | 类型 | 缺省 | 说明 |
|---|---|---|---|
| `id` | string | `desktop-console` | 应用标识：per-user 数据目录名、缺省状态目录名派生 |
| `title` | string | `Desktop Console` | 窗口标题、托盘 tooltip、外壳页顶栏标题（三处同源） |
| `auto_start` | bool | `false` | 引导页自动 `start` |
| `auto_open` | bool | `false` | 就绪后自动打开默认 web entry |
| `close_behavior` | `keep`\|`stop`\|`tray` | `keep` | 关窗语义（不变） |
| `state_dir` | string | 见 §3.2 | 相对配置目录；运行期状态（state.json / profile / lock / exit.requested / hook-context.json） |
| `log_dir` | string | `<state_dir>/logs` | 服务与钩子日志 |
| `default_profile` | string | 无 | 缺省 profile（不变） |
| `data_dir` | string | 空 = 自动 | 显式数据目录（相对配置目录或绝对路径）；`{data_dir}` 占位符的值 |
| `icon` | string | 无 | 可选 PNG/ICO 路径（相对配置目录）：运行时替换**窗口图标 + 托盘图标**；缺失/解析失败回落内嵌图标并告警 |
| `window` | table | 900×900 / 最小 640×560 | `[app.window]`：`width/height/min_width/min_height`（f64） |
| `first_run` / `admin_password` / `seed_required` | — | — | **已移除**：仅保留解析以给出明确的迁移错误（§8.1），不再有行为 |

### 3.2 数据目录与状态目录解析（通用化）

- **数据目录 `data_dir`**（原 `first_run::data_dir_in` `core/src/first_run.rs:92-112` 泛化）：
  1. `[app].data_dir` 非空 → 相对配置目录或绝对路径；
  2. 配置目录存在 `portable.marker` → `<config_dir>/data`（便携模式，不变）；
  3. 否则 per-user：`$XDG_DATA_HOME|~/.local/share/<app.id>`（Linux）/ `%LOCALAPPDATA%\<app.id>`（Windows）。
- **惰性解析**：仅当「配置了 `[app].data_dir` 或存在 `portable.marker` 或存在任何 `[[hooks]]` 或某服务 `args`/`env` 使用了 `{data_dir}`」时才要求解析成功并 `create_dir_all`；否则不触碰用户目录（最小通用配置不强制写盘）。
- **状态目录 `state_dir`**：显式值 > 若 `<config_dir>/.rsiot-desktop` 已存在则沿用（旧包升级兼容） > `<config_dir>/.<app.id>`（缺省 `.desktop-console`）。
- **占位符**（`args` / `env` 均展开，services 与 hooks 同一套）：
  - `{data_dir}`、`{config_path}`（已存在于 `core/src/lib.rs:1429-1449`）
  - 新增 `{state_dir}`、`{log_dir}`
  - 规则保持字面替换：未识别的花括号原样保留（`first_run.rs:663-672` 的语义）。
- **旧目录名兼容**：若 `[app].id` 未配置且旧目录 `<user_data_home>/rsiot-desktop` 存在 → 使用旧目录名；rs-iot 适配包显式写 `id = "rsiot-desktop"`、`state_dir = ".rsiot-desktop"`（§7.3）。

### 3.3 `[[services]]` / `[catalog.<name>]` 增量

仅增两个可选字段（模板与实例同名，`apply_template` `core/src/lib.rs:392-426` 增加对应继承）：

| 字段 | 类型 | 缺省 | 说明 |
|---|---|---|---|
| `resident` | bool | `None`（回落旧启发式：程序文件名以 `webapp-host` 开头 → 常驻） | 常驻控制台：不进服务列表、不参与「停止全部」（`status.resident`、`stop_managed_ids` `webapp-host/src/control.rs:261-269`） |
| `reload_on_profile` | bool | `None`（回落旧启发式：args 含 `host.toml` → 重启） | profile 切换时若该服务在运行则重启（`switch_profile` `core/src/lib.rs:539-600`） |

其余字段语义与校验完全不变（`required` 中心链、`depends_on` 拓扑、`health`、`log`、超时等）。

### 3.4 `[[web_entries]]`

- 结构不变（`core/src/lib.rs:151-161`）。
- `url` 允许**相对路径**（以 `/` 开头）：`ui_snapshot` 以 `[host].listen`（缺省 `127.0.0.1:21010`）补全为绝对 URL 下发（外壳页现有逻辑直接可用）；绝对 `http(s)://` 仍支持。校验相应放宽（`:711-716`）。
- 这样 `web_entries` 不再重复写死端口，`[host].listen` 改为自定义端口时无需同步改三处 URL。

### 3.5 `[vars]`（对 core 不透明的扩展配置表）

```toml
[vars.rsiot]
admin_password = "admin"
api_port = 21000
...
```

- 类型：任意 TOML 表（`toml::Table`）；core **不解释、不校验**其内容，只做两件事：① 原样写进钩子上下文 JSON 的 `vars` 字段；② 随 `doctor` 原样列出键名（不打印值，避免 token 泄漏）。
- 用途：适配脚本 / 外部服务读取自己的配置，无需再加专用字段（取代旧 `[rsiot]` 透传段）。
- 兼容：旧 `[rsiot]` 段加载时自动移入 `vars.rsiot`（§8.1）。

---

## 4. 详细设计 A：外部钩子（core）

### 4.1 `[[hooks]]` 配置

```toml
[[hooks]]
id = "rsiot-init"               # 必填，唯一；[A-Za-z0-9_-]{1,48}
name = "初始化 rs-iot 配置"      # 可选，进度显示名（缺省 = id）
stage = "pre_start"             # pre_start | post_start | pre_stop | post_stop
program = "bin/rsiot-init"      # 解析规则同 services.program（§1.3）
args = ["init"]                 # 支持 {data_dir}/{config_path}/{state_dir}/{log_dir}
cwd = ""                        # 可选；相对配置目录；缺省 = 配置目录
env = { }                       # 可选；覆盖/追加环境变量（值同样展开占位符）
timeout_ms = 60000              # 可选；缺省 60000；>0
required = true                 # 可选；缺省 true
```

校验（加载期，随 `validate_config`）：
- `id` 合法且唯一；`stage` 枚举内；`program` 非空；
- `timeout_ms` 若给必须 > 0；
- 同一 stage 内按**声明顺序**执行；不同 stage 固定「pre_start → 服务 → post_start」「pre_stop → 服务 → post_stop」。
- 钩子数量/名称进入 `rsiotctl hooks` 与 doctor。

### 4.2 钩子执行契约（语言无关）

**输入：**

| 通道 | 内容 |
|---|---|
| 环境变量 | `DESKTOP_CONFIG_PATH`（绝对路径）、`DESKTOP_DATA_DIR`、`DESKTOP_STATE_DIR`、`DESKTOP_LOG_DIR`、`DESKTOP_PROFILE`（活动 profile，空串表示无）、`DESKTOP_HOST_BASE`（`http://<host.listen>`）、`DESKTOP_HOOK_ID`、`DESKTOP_HOOK_STAGE`、`DESKTOP_CONTEXT_FILE` |
| 上下文文件 | `<state_dir>/hook-context.json`（每次 start/stop/hook 运行前原子写入，unix 0600）：<br>`{ "config_path", "data_dir", "state_dir", "log_dir", "profile", "host_base", "upstreams": {name→base}, "vars": {…} }`<br>`upstreams` 为**合并活动 profile 后的生效值**；`vars` 即 `[vars]` 的 JSON 化 |
| 工作目录 | hook.cwd（相对配置目录）或配置目录 |
| stdin | `/dev/null` |
| 进程环境 | 继承当前进程环境 + 上述上下文 env + `hook.env`（hook.env 优先级最高） |

**输出与结果：**

- stdout / stderr 逐行读取（UTF-8 lossy 解码），**每行**：
  1. 追加到 `<log_dir>/hooks/<id>.log`（含时间戳前缀可选）；
  2. 作为 `Progress { step: "hook:<id>", message: "<行>", ready: false }` 上报（CLI 打印；外壳页 `task.message` 显示；引导页显示）。
- 退出码 `0` → 成功。
- 退出码非 0 / 启动失败 / 超时 → 失败：
  - `required != false`：返回 `Err`（`start` / `stop` 以失败收尾，错误含最后 ≤5 行输出与日志路径）；
  - `required = false`：发一条进度告警并继续。
- 超时：按进程树终止（Windows 复用 `taskkill /PID <pid> /T /F`，`core/src/lib.rs:1517-1563`；Unix 终止进程组），报超时失败。
- 并发：钩子在 `OrchestratorLock` 内运行（与 `start`/`stop` 互斥）；`rsiotctl hook <id>` 单跑也先取锁。

**幂等要求**：`start` / `stop` 每次调用都会执行对应 stage 的钩子（即使服务已在运行、或点名子集），所以**钩子必须幂等**（rs-iot 三个子命令天然幂等，与旧行为一致）。

### 4.3 生命周期时序

`start_services(config_path, requested, progress)` 新流程（替代 `core/src/lib.rs:1658-1827` 中段）：

1. 加载配置、取编排锁、解析活动 profile / skipped / selected（**不变**）。
2. 按 §3.2 解析 data_dir（需要时）并展开占位符。
3. 按声明顺序执行 **`pre_start`** 钩子（任一条 `required` 失败 → 立即返回 `Err`，不启动任何服务）。
4. 拓扑序启动 selected 服务（**不变**：`start_one` / `wait_healthy` / 状态落盘）。
5. 按声明顺序执行 **`post_start`** 钩子（`required` 失败 → 返回 `Err`；已启动的服务保持运行，与旧 `seed_required` 行为一致，重试 `start` 可续跑）。
6. 返回 `Ok`。

`stop_services(config_path, requested, progress)`（`core/src/lib.rs:2013-2060` 扩展）：

1. 加载配置、取锁、选集合（**不变**）。
2. 执行 **`pre_stop`** 钩子（`required` 失败 → 中止停止，返回 `Err`；清理型钩子应设 `required = false`）。
3. 逆拓扑停止（**不变**）。
4. 执行 **`post_stop`** 钩子（失败语义同上）。
5. 返回。

> 注：`switch_profile`（`core/src/lib.rs:539-600`）内部调用 `stop_services`/`start_services`，因此 profile 切换也会触发钩子（与「任何编排操作都跑钩子」一致）。

**移除的旧流程**：`first_run::ensure` 调用（`core/src/lib.rs:1689-1704`）、口令轮换/固定口令（`:1767-1804`）、`seed_demo_projects`（`:1805-1827`）、`demo_credentials`（`:1828-1836`）全部删除。

### 4.4 凭据文件通用契约（`credentials.json`）

- 位置：`<data_dir>/credentials.json`；由**适配钩子**写入（core 不写），权限 0600（unix）。
- 结构（向后兼容旧格式）：
  ```json
  { "username": "admin", "password": "…", "created_at": 1798500000, "applied": false }
  ```
  `applied` 为 `true` / `false` / `"manual"`，语义由适配脚本拥有；core 不解释。
- core 新模块 `credentials`：
  - `read(config_path, config) -> Result<Option<Credentials>, String>`：解析 data_dir（失败 → `Ok(None)`），文件不存在 → `Ok(None)`，存在但 JSON 非法 → `Err`。
  - `dismiss(config_path, config) -> Result<(), String>`：删除文件（NotFound 幂等成功）。
- 壳命令 `initial_credentials`（`src-tauri/src/lib.rs:452-480`）与宿主 `/__ctl/snapshot` 的 `credentials` 字段（`webapp-host/src/control.rs:95-160`）改为直接调用 `credentials::read`；**移除** `first_run` / `admin_password` / 回环门控（适配包决定是否写文件：固定口令模式不写 → 不弹框）。
- 壳命令 `dismiss_credentials`（`:493-511`）与宿主 `/__ctl/credentials/dismiss`（`control.rs:236-...`）改为调用 `credentials::dismiss`。

### 4.5 core 模块增删

| 动作 | 模块/符号 | 说明 |
|---|---|---|
| 新增 | `core/src/paths.rs` | `PORTABLE_MARKER`、`user_data_home`、`data_dir` 解析（§3.2）、`state_dir/log_dir` 默认值、占位符展开（`{data_dir}/{config_path}/{state_dir}/{log_dir}`） |
| 新增 | `core/src/credentials.rs` | §4.4 |
| 新增 | `core/src/hooks.rs` | `HookStage`/`HookConfig`、`run_stage(...)`、上下文 JSON 构建写入、子进程执行（超时/进程树终止/逐行输出） |
| 新增 | `core/src/net.rs`（或并入 lib） | `is_loopback_base` 从 `first_run.rs:452-459` 迁出（保留严格判定：仅 `localhost` 或能 parse 成 `IpAddr` 且 `is_loopback()` 的主机名） |
| 删除 | `core/src/first_run.rs`（971 行） | 通用部分拆入 `paths.rs`/`credentials.rs`/`net.rs`；rs-iot 部分移 Go（§7.2） |
| 删除 | `core/src/provision.rs`（990 行） | 移 Go（`rsiot-init seed`） |
| 删除 | `core/src/loopback_http.rs`（280 行） | 仅被 first_run/provision 使用；Go 用标准库 `net/http` |
| 修改 | `core/src/lib.rs` | 去 `RsiotPassthrough`/`first_run`/`provision`/`admin_password`/`seed_required`/`first_run`；加 `hooks`/`vars`/`shell`/新 `AppConfig`/新 `HostConfig`/新 `ProfileConfig`；`ui_snapshot`/`system_status`/`doctor`/`switch_profile`/`run_cli` 按 §4-§5 调整 |

### 4.6 CLI 变化（`core/src/lib.rs:2608-2916`）

| 命令 | 变化 |
|---|---|
| `status` / `snapshot` / `start` / `stop` / `profile` / `catalog` / `doctor` | 保留；`start`/`stop` 内部触发钩子；`profile`/`snapshot` 字段泛化（§5.5、§6.3） |
| `hooks [--json]`（新） | 列出钩子（id/stage/program/required） |
| `hook <id>`（新） | 单独执行一个钩子：取锁 → 构建上下文 → 运行 → 输出逐行打印；退出码 0/3 |
| `init` / `secure-admin` / `demo` | **移除**；调用时返回用法错误（退出码 2）并提示迁移路径（`rsiot-init init|secure-admin|seed` 或 `rsiotctl hook <id>`） |
| 退出码 | 契约不变：0 成功 / 2 用法或配置错误 / 3 运行失败或 doctor 有问题 |

### 4.7 doctor 变化（`core/src/lib.rs:2289-2489`）

保留：config、profile（改为展示生效上游与 skip）、服务 program 存在性 + health 端口状态、状态目录可写性。

新增：每个钩子 `hook:<id>` 检查 `program` 可解析存在（缺失 = problem）；`data` 项仅在数据目录需要时报告（`ok`/`fail`），否则 `unused`。

移除：`seed` 装载检查（`:2325-2351`）、`rs-iot.toml`/`host.toml` 存在性（`:2378-2390`）、`credentials.json` 的 `applied` 语义检查（`:2392-2428`）——这些属于适配层，`rsiot-init` 自己负责或由钩子输出暴露。

---

## 5. 详细设计 B：`webapp-host` 声明式宿主

### 5.1 `[host]` v2 配置

```toml
[host]
listen = "127.0.0.1:21010"      # 缺省不变
api_prefixes = ["/api"]         # 未命中反代的 API 路径 → 404（不回落 SPA）；缺省 ["/api"]

[host.upstreams]                # 命名上游（任意个）；值必须 http(s):// 绝对 URL
core = "http://127.0.0.1:21000"
sim  = "http://127.0.0.1:21030"

[[host.static]]                 # 静态挂载：按 mount 最长前缀匹配
mount = "/"      dir = "web/admin"  spa = true
[[host.static]]
mount = "/hmi"   dir = "web/hmi"    spa = true
[[host.static]]
mount = "/sim"   dir = "web/sim"    spa = true

[[host.proxy]]                  # 反代：先于静态；按声明顺序首个命中生效
mount = "/api/rsiot"   upstream = "core"   strip = "/api/rsiot"
[[host.proxy]]
match = "exact"                 # exact | prefix（缺省 prefix）
mount = "/api/gw/login"  upstream = "core"  target = "/api/v1/user/login"
[[host.proxy]]
mount = "/api/sim"     upstream = "sim"    strip = "/api/sim"   add_prefix = "/api/v1"
```

字段定义：

| 结构 | 字段 | 缺省 | 校验 |
|---|---|---|---|
| `HostConfig` | `listen` | `127.0.0.1:21010` | 不变 |
| | `api_prefixes` | `["/api"]` | 每项以 `/` 开头；与静态/反代 mount 不冲突可任意 |
| | `upstreams` | 空 | 名字 `validate_id`；值为 `http(s)://`（复用 `validate_http_url` `core/src/lib.rs:758-769`） |
| `StaticMount`（`[[host.static]]`） | `mount` | — | 必填，以 `/` 开头，非根时不得以 `/` 结尾；不得以 `/__` 开头（保留路径）；同 mount 不得重复 |
| | `dir` | — | 必填；相对配置目录或绝对路径 |
| | `spa` | `false` | true = 非文件路径回落 `index.html` |
| | `index` | `index.html` | 可选 |
| `ProxyRule`（`[[host.proxy]]`） | `mount` | — | 必填，以 `/` 开头；不得 `/__` 开头 |
| | `match` | `"prefix"` | `prefix` \| `exact` |
| | `upstream` | — | 必须存在于 `[host.upstreams]`（合并 profile 后仍必须存在） |
| | `strip` | `mount` | 仅 prefix；以 `/` 开头，且必须是 `mount` 的边界前缀（`strip == mount` 或 `mount` 以 `strip + "/"` 开头） |
| | `add_prefix` | `""` | 仅 prefix；空或以 `/` 开头且不以 `/` 结尾 |
| | `target` | — | 仅 exact，必填，以 `/` 开头；prefix 模式出现则报错 |
| | `websocket` | `false` | 保留字段（P5 实现，见 §11.2） |

### 5.2 匹配与改写算法（精确语义）

请求先经保留路由（`/__shell`、`/__shell/*`、`/__ctl/*`，`webapp-host/src/lib.rs:163-198` 不变），其余进入 `route()` 新实现：

```
1) 反代：按声明顺序遍历 [[host.proxy]]
   - match=exact  : path == mount → 转发到 target
   - match=prefix : boundary_match(path, mount)
         rest = boundary_strip(path, strip)      # strip 必为 mount 的边界前缀，必然命中
         target = if rest 为空 { add_prefix 或 "/" } else { add_prefix + rest }
2) API 命名空间：任一 api_prefix 命中 boundary_match(path, p) → 404 "unknown api prefix"
3) 静态：在 [[host.static]] 中取「命中且 mount 最长」的一条
         root "/" 命中所有路径（rest = path 原样）；其余按边界剥前缀
         文件存在 → 静态响应（ETag/304/no-cache/HEAD/405，复用 lib.rs:380-470）
         不存在且末段含 '.' → 404
         不存在且 spa=true → 该挂载 dir/index.html；否则 404
4) 其余 → 404
```

`boundary_match(path, prefix)`：`prefix == "/"` 恒真；否则 `path == prefix || path.starts_with(prefix + "/")`（沿用 `strip_prefix_boundary` `webapp-host/src/lib.rs:341-347` 的语义，避免 `/hmi` 命中 `/hmix`）。

**与现行为逐条等价**（旧 `route()` `webapp-host/src/lib.rs:349-378`）：

| 旧规则（代码） | 新配置 |
|---|---|
| `path == "/api/gw/login"` → `/api/v1/user/login`（`:351-354`） | `[[host.proxy]] match="exact" mount="/api/gw/login" target="/api/v1/user/login" upstream="core"` |
| `/api/rsiot` 前缀剥前缀原样透传（`:357-361`） | `mount="/api/rsiot" upstream="core" strip="/api/rsiot"`（`strip` 默认 = mount） |
| `/api/sim` 前缀剥前缀后补 `/api/v1`（`:363-367`） | `mount="/api/sim" upstream="sim" strip="/api/sim" add_prefix="/api/v1"` |
| `/api` 及 `/api/*` 未命中 → 404（`:368-370`） | `api_prefixes = ["/api"]` |
| `/hmi` → `mounts["hmi"]`；`/sim` → `mounts["sim"]`；其余 → `mounts["admin"]` SPA 回落（`:371-377`） | 三条 `[[host.static]]`（mount `"/hmi"`、`"/sim"`、`"/"`，均 `spa=true`） |

**保留的通用反代能力**（`webapp-host/src/lib.rs:479-595` 原样保留）：流式响应（SSE 检测 `text/event-stream` + `x-accel-buffering: no`）、`?token=` → `Authorization: Bearer` 并摘除、hop-by-hop 摘头、请求体上限 64 MiB、上游连接超时 2s / 响应头超时 30s、502/504 映射。
**保留的安全闸**（`:203-266`）：Host 白名单（防 DNS rebinding）、`/__ctl` 变更请求的 `Origin` 同源 + JSON 内容类型（防 CSRF）、`is_safe_rel` 路径穿越（`:423-430`）；`local_only_guard` 逻辑不变。

### 5.3 生效上游与 profile

- `effective_upstreams(config, profile) -> BTreeMap<String,String>` = `[host].upstreams` 叠加 `[profile.<name>].upstreams`（profile 只能覆盖已存在的名字，校验期检查）。
- `[profile.<name>]` 变化：`rsiot_base` → `upstreams: BTreeMap<String,String>`（例：`[profile.remote.upstreams] core = "http://10.0.0.1:20000"`）。
- 旧 `[profile.<name>].rsiot_base` 兼容翻译为 `upstreams.core`（§8.1）。
- `webapp-host` 启动时（或重载时）通过 core 的 `load_config` + `active_profile` 计算生效上游；**不再生成/改写 `host.toml`**。
- `profile_remote`（`ui_snapshot` `core/src/lib.rs:2114`）= 生效上游中存在非回环基址（用 `is_loopback_base`，`first_run.rs:452-459` 迁出）。
- `switch_profile`（`core/src/lib.rs:539-600`）新逻辑：
  1. 写 `<state_dir>/profile`；
  2. 停掉新 profile `skip` 且在跑的服务（不变）；
  3. 停掉在跑且 `reload_on_profile`（或旧启发式 args 含 `host.toml`）的服务（取代旧的 `host_consumers` 文本匹配 `:566-572`）；
  4. **不再重写 host.toml**；
  5. 若切换前有服务在跑 → `start_services` 重新拉起（宿主随启动读到新 profile 的上游）。
  - `ProfileSwitchReport` 去掉 `host_rewritten`；`profile` 命令文本相应更新。

### 5.4 配置来源统一（删除 `host.toml`）

现状（`webapp-host/src/main.rs`）：
- 宿主读 `--config {data_dir}/host.toml`（`first_run` 生成：`first_run.rs:391-434`，只含 `listen/rsiot_base/simulator_base/mounts`）；
- `/__ctl` 与 `web_entries` 又从 env `RSIOT_DESKTOP_CONFIG` 读 `console.toml`——两份配置、一次 profile 重写、一次宿主重启。

目标：
- 宿主直接读 **`console.toml`**（`--config <path>`；无参数时用 core 的 `resolve_config_path`：cwd / exe 上级 3 层 / env `DESKTOP_CONSOLE_CONFIG`）。
- 主机侧 `HostConfig` 去重：删除 `webapp-host/src/lib.rs:37-58` 的副本，改用 `rsiot_desktop_core::LauncherConfig` 与 `load_config`（host 已依赖 core：`webapp-host/Cargo.toml`）。
- `[catalog.host]` 的 args 改为 `["--config", "{config_path}"]`（`{config_path}` 在 args 中展开，§3.2）；删除 `env = { RSIOT_DESKTOP_CONFIG = ... }`。
- 控制面（`control.rs`）与 `read_entries` 都从同一 `config_path` 读 `LauncherConfig`；`webapp-host/src/main.rs:36-38` 的 `RSIOT_HOST_CONFIG`/`RSIOT_DESKTOP_CONFIG` 双路径删除（旧 env 名做兼容别名）。
- 宿主相对路径基准 = `console.toml` 所在目录（与现 `HostState::dir` `lib.rs:106-114` 一致）。

### 5.5 控制面 `/__ctl/*` 与外壳页

- 保留路由与语义：`/snapshot`、`/status`、`/task`、`/start`、`/stop`、`/exit`、`/profile`、`/credentials/dismiss`（`control.rs:271-283`）。
- `snapshot` 的 `credentials` 改为通用 `credentials::read`（§4.4）。
- `stop_managed_ids`（`control.rs:261-269`）改读 `ServiceConfig.resident`（回落旧启发式）。
- 外壳页目录：`[shell].dir`（缺省 `shell`）；`/__shell`、`/__shell/*` 由 `shell_page` 现读磁盘（`webapp-host/src/lib.rs:303-338` 不变）；`/__shell_embedded` 退路页（`shell_html` `:117-149`）文案去掉 `rs-iot`。
- `/__ctl` 的控制面动作（start/stop）现在会连带执行钩子——外壳页显示任务进度（`task.step = hook:<id>` 等）无需改动。

### 5.6 旧配置兼容翻译（加载期自动）

若 `[host].static` / `[host].proxy` / `[host].upstreams` 三段全空且存在旧字段（`rsiot_base` / `simulator_base` / `mounts`），`load_config` 将其翻译为新结构（不报错，doctor 提示可迁移）：

| 旧字段 | 翻译 |
|---|---|
| `host.rsiot_base`（缺省 `http://127.0.0.1:21000`） | `upstreams.core` |
| `host.simulator_base`（缺省 `http://127.0.0.1:21030`） | `upstreams.sim` |
| `mounts.admin/hmi/sim` | `[[host.static]]`：`mount="/" dir=<admin> spa=true`、`mount="/hmi" dir=<hmi> spa=true`、`mount="/sim" dir=<sim> spa=true`（仅存在于 mounts 的键才生成） |
| `mounts.shell` | `shell.dir`（缺省即 `shell`） |
| （合成）`/api/gw/login`、`/api/rsiot`、`/api/sim` | 与 §5.2 等价表相同的三条 `[[host.proxy]]` |
| `profile.*.rsiot_base` | `profile.*.upstreams.core` |

翻译后的内部模型与 v2 完全一致，路由引擎只认 v2。P5 移除该兼容层。

---

## 6. 详细设计 C：桌面壳参数化（`src-tauri` + 外壳页）

### 6.1 启动读取（`src-tauri/src/lib.rs:513-619`）

- `run()` 启动时在现有 `resolve_config_path` + `ui_snapshot`（只为 `close_behavior`，`:514-519`）之外，加载 `LauncherConfig` 得到：`app.title`、`app.icon`、`app.window`、`shell.labels`（托盘用）。解析失败一律回落缺省值（不阻止启动）。
- 新增 `StartupUi { title, icon: Option<PathBuf>, window: WindowConfig, tray: TrayLabels }` 传入 `.setup(...)`。

### 6.2 窗口 / 标题 / 图标

| 项 | 现状 | 目标 |
|---|---|---|
| 窗口标题 | 硬编码 `"rs-iot 桌面"`（`:563`） | `[app].title`（缺省 `"Desktop Console"`），贯穿原生标题 + 网页顶栏 + 托盘 tooltip（`:241` 的 `"rs-iot 桌面：左键显示/隐藏，右键菜单"` → `"<title>：左键显示/隐藏，右键菜单"`） |
| 窗口尺寸 | 硬编码 900×900 / 最小 640×560（`:564-565`） | `[app.window]`（`width/height/min_width/min_height`，缺省同现值） |
| 图标 | 编译期 `default_window_icon`（`:259-261`） | `[app].icon` 存在且可解码时运行时替换窗口 + 托盘：`tauri::image::Image::from_path`（需在 `src-tauri/Cargo.toml` 给 `tauri` 打开 `image-png` / `image-ico` feature）→ `WebviewWindowBuilder::icon(img)` / `TrayIconBuilder::icon(img)`；失败回落 `default_window_icon` 并 `eprintln` 告警 |
| 引导页标题 | `bootstrap.html:6,11` 硬编码；`bootstrap.js:107` 用 `snap.title` 覆盖 | 保留 `snap.title` 覆盖；HTML 内占位改为 `Desktop Console`（无配置时的缺省） |

### 6.3 网页顶栏（「菜单栏」，D1）与 `[shell]`

```toml
[shell]
dir = "shell"             # 外壳页资产目录（相对 console.toml；缺省内置 shell）
show_title = true         # 顶栏左侧标题（[app].title）
show_nav = true           # 顶栏 [[web_entries]] 导航按钮
show_profile = true       # 顶栏 profile 下拉
show_services = true      # 顶栏「服务」按钮（服务抽屉）
show_exit = true          # 服务抽屉「完全退出」按钮
[shell.labels]
start = "启动服务"         # 缺省为通用文案；rs-iot 包覆盖为原文案
stop = "停止全部"
exit = "完全退出"
services = "服务"
refresh = "刷新"
close_note = "…"          # 可选；缺省由 close_behavior 生成通用说明
tray_show = "显示/隐藏"
tray_quit = "完全退出"
```

- 解析结果（`ShellView`：`show_*` 布尔 + 合并缺省后的 `labels` map）由 core 放入 `UiSnapshot`（`ui_snapshot` `core/src/lib.rs:2062-2119` 增加 `shell` 字段，取代 `rsiot_base` 字段——改为 `upstreams` 映射）。
- 外壳页 `app.js`（`webapp-host/assets/shell/app.js`）改动：
  - 依据 `snapshot.shell.show_*` 隐藏对应控件（`:10-19` 顶栏、`:31-36` 抽屉按钮、`:154-169` profile 下拉）；
  - 文案取 `snapshot.shell.labels.*`（`:34-35` 按钮 title、`:80`「启动中」、`:193` 标题回落、`:196-199` close_note、`:176` 刷新等）；移除所有 `rs-iot` 字样；
  - 标题 `snapshot.title`（已存在 `:193`）。
- 引导页 `bootstrap.js` 改动：重试按钮与文案取 `snapshot.shell.labels.start` 等；`snapshot` 失败时回落通用文案；`missingServices` 逻辑不变（`:47-55`）。
- 自定义外壳页：把 `[shell].dir` 指向自有资产目录（实现 `/__ctl/*` 契约即可），无需重编 Rust；内置页作为缺省。

### 6.4 `UiSnapshot` 新形状（`core/src/lib.rs:257-274`）

```rust
pub struct UiSnapshot {
    pub config_path: String,
    pub title: String,
    pub auto_start: bool,
    pub auto_open: bool,
    pub close_behavior: CloseBehavior,
    pub profile: String,
    pub profiles: Vec<String>,
    pub profile_remote: bool,                    // 生效上游存在非回环
    pub upstreams: BTreeMap<String, String>,     // 生效上游（取代 rsiot_base）
    pub services: Vec<ServiceView>,
    pub web_entries: Vec<WebEntryView>,
    pub shell: ShellView,                        // 新：show_* + labels
}
```

`ServiceView` 保留现有字段；`ServiceStatus` 保留 `resident/required/skipped` 等不变。`webapp-host/src/control.rs` 的 `snapshot` 继续附加 `credentials` 字段。

### 6.5 不变项与能力声明

- 单实例、单窗口、`bootstrap → enter_shell`、`on_new_window` 同源导航（`:567-577`）、关窗三态（`:588-619`）、`exit.requested` 轮询（`:213-232`）、任务态（`:50-129`）全部不变。
- `[host].listen` 端口可自定义后，`src-tauri/capabilities/default.json` 的 `remote.urls` 目前写死 `http://127.0.0.1:21010` / `http://localhost:21010` —— 改为 URLPattern 通配 `http://127.0.0.1:*`、`http://localhost:*`（Tauri 2 capability `remote.urls` 使用 URLPattern 标准，见 `tauri-utils` `CapabilityRemote` 文档）。**实施时需验证端口通配可用**；不可用则退路：保持 21010 约束并在 doctor 告警，或把 `shell-open-url` 桥改为纯同源 postMessage（读取 `window.parent`）。
- CSP（`src-tauri/tauri.conf.json`）已是 `frame-src 'self' http://127.0.0.1:* http://localhost:*`（通配端口），不需改。

---

## 7. rs-iot 适配包（第一个消费者）

### 7.1 包布局（便携包）

```
rsiot-desktop.exe              包根唯一可执行（壳）
console.toml                   v2 schema（§7.3）
bin/
  rsiotctl / webapp-host       Rust 通用层
  rs-iot / simulator           被托管服务
  rsiot-init                   Go 单二进制（新；适配包初始化）
web/{admin,hmi,sim}/           外置前端 dist（不变）
shell/                         外壳页资产（缺省）
seed/ninescreen/               演示工程种子（不变）
simulator/                     plant.demo.yaml + scripts/（不变）
data/ logs/ .rsiot-desktop/    运行期生成（不变）
```

源码位置：`adapters/rsiot/rsiot-init/`（Go module，零第三方依赖，见 §7.2）；`packaging/console.toml` 更新为 v2；`packaging/gen-seed.sh`、`seed/` 不变。

### 7.2 `rsiot-init`（Go 单二进制）规格

**语言/构建**：Go（本机实测 `go1.27.3`）；仅标准库（`encoding/json`、`net/http`、`crypto/rand`、`os`、`path/filepath`、`strings`、`regexp` 等），无第三方依赖 → 可离线构建、`CGO_ENABLED=0` 静态产物，可交叉 `GOOS=windows`。

**输入**：
- 环境变量（由钩子注入，§4.2）：`DESKTOP_CONTEXT_FILE`（首选，读 JSON）、`DESKTOP_DATA_DIR`、`DESKTOP_CONFIG_PATH`、`DESKTOP_PROFILE`；可选 CLI 覆盖 `--context <file>` `--data-dir <dir>` `--upstream <name>`。
- 上下文 JSON 的 `vars.rsiot` 字段（缺省值见下）；`upstreams` 用于取核心基址（`vars.rsiot.upstream` 指定名字，缺省 `core`）。
- `vars.rsiot` 键（全部可选）：

| 键 | 缺省 | 用途 |
|---|---|---|
| `api_port` | `21000` | 写入 `rs-iot.toml` 的 `api_port`（须与 console.toml 的 health/上游一致） |
| `lux_port` | `api_port + 1` | `[lux].port` |
| `username` | `admin` | 管理员用户名 |
| `admin_password` | 空 | 非空 = **固定口令模式**（演示包 `admin`）：不写 `credentials.json`、不弹口令框；空 = 随机口令模式 |
| `lua_package_catalog_url` / `lua_package_verify_keys` / `devmodel_catalog_url` / `devmodel_catalog_token` / `devmodel_projection` | 无 | 透传进 `rs-iot.toml` 顶层（旧 `[rsiot]` 同名字段） |
| `seed_dir` | `seed` | 种子根目录（相对配置目录） |
| `upstream` | `core` | 取 `upstreams[<name>]` 作为核心 REST 基址 |

**子命令**：

1. `rsiot-init init`（pre_start 钩子）
   - 幂等：
     - `{data_dir}/rs-iot.toml` 不存在 → 生成：`api_port`、`api_bind_host="127.0.0.1"`、`jwt_secret`（32 字节 CSPRNG hex，不等于核心默认弱常量 `qwerty1234567890asdfgh1234567890`）、透传键（置于首个 `[section]` 之前）、`[lux] port/bind_host="127.0.0.1"/data_dir="{data_dir}/lux"`、`[log] dir="{data_dir}/logs"`、`[mqtt] host=""`（模板与 `first_run.rs:291-325` 逐字节等价，文件头注释改为 `由 rsiot-init 生成`）；已存在 → 不覆盖（保留用户改动与 jwt_secret），仅把缺失的透传键按旧 `ensure_rsiot_passthrough`（`first_run.rs:332-380`）的规则插入首个 `[section]` 之前。
     - 凭据：固定口令模式 → 不写 `credentials.json`；随机口令模式且 `credentials.json` 不存在 → 生成 20 位随机口令（无歧义字母表 `abcdefghjkmnpqrstuvwxyzABCDEFGHJKMNPQRSTUVWXYZ23456789`）写 `{username,password,created_at,applied:false}`，unix 0600（临时文件 + rename）。已存在 → 不动。
   - 输出：进度行（`rs-iot.toml 已生成/已存在`、`credentials.json 已生成/已存在`；**绝不打印口令**，除非手动 `--show-password`）。
   - 退出码 0 成功；任何写失败 → 非 0 + 原因。

2. `rsiot-init secure-admin`（post_start 钩子，必需性由 console.toml 的 `required` 决定，见 §7.3）
   - 解析核心基址 = 上下文 `upstreams[upstream]`；**非回环（用严格回环判定）→ 打印「远端核心，跳过」并退出 0**（等价旧行为 `core/src/lib.rs:1771-1778`）。
   - 固定口令模式：目标口令能登录 → 已验证；否则 `credentials.json` 旧口令能登录 → `POST /api/v1/user/changepass`（`{user_id, pass, new_pass}`）改为目标口令；都不行 → 非 0 错误（与 `first_run.rs:548-579` 等价）。
   - 随机口令模式：`credentials.json` 不存在或 `applied == true` / 字符串 → 无操作；否则：默认口令 `admin` 能登录 → `POST /api/v1/user/login` + `changepass` 改为凭据口令 → 标 `applied: true`；否则凭据口令能登录 → 标 `applied: true`；否则标 `applied: "manual"`。HTTP 连接失败/5xx → 非 0（与 `first_run.rs:582-640` 等价）。
   - 登录契约：`POST /api/v1/user/login` `{user_id, pass}` → 200 响应 JSON 取 `token`；401 = 口令不对（`first_run.rs:644-661`）。

3. `rsiot-init seed`（post_start 钩子；手动 `demo` 为同义）
   - 解析基址（同上）；**远端 → 跳过并退出 0**（旧行为 `core/src/lib.rs:1812-1817`）。
   - 凭据：固定口令模式用 `username/admin_password`；随机模式读 `credentials.json`（`applied == "manual"` 或口令为空 → 无凭据）；环境变量 `RSIOT_DEMO_PASS` 仍支持作为手动口令覆盖（旧 `core/src/lib.rs:2824-2833`）。
   - 种子：`{config_dir}/{seed_dir}` 下按名排序所有 `*/manifest.json` 目录（旧 `provision.rs:120-135`）。manifest 结构与校验**1:1 移植**：`name`、`title`、`models[]`、`devices[]`、`instances[{inst_id,object}]`、`screens[{slug,file}]`；`slug` 词法 `^[a-z0-9][a-z0-9-]{0,63}$`（`provision.rs:138-143`）；画面文件不得越出种子目录、≤ 131072 字节、合法 JSON（`:147-196`）。
   - 每份种子按旧 `provision()`（`:228-427`）的**相同顺序与幂等语义**回放：
     1. `GET /api/v1/devmodels` 取键集；缺失的模型 `POST /api/v1/devmodel/set`（409 视为已有），id 取 `model_id`；
     2. `GET /api/v1/devreg` 取键集；缺失设备 `POST /api/v1/devreg/set`，id 取 `devid`；
     3. `GET /api/v1/insts` 取键集；缺失实例 `POST /api/v1/inst/set` body `{inst_id, object}`；`GET /api/v1/inststatus` 中非 `running` 的 `POST /api/v1/startinst` `{inst_id}`；
     4. `GET /api/v1/screens`（响应 `{"screens":[...]}`）取已有 slug；缺失的 `PUT /api/v1/screens/<slug>`；
     5. 每阶段 stdout 打印一行进度（如 `模型 0 新建 / 7 已有`），与旧 `summary()` 语义同。
   - 登录失败（401）→ 非 0；其余单步失败记入报告并继续（最终若有错 → 非 0，由钩子 `required` 决定是否阻断 start）。
   - `--json` 可选手动输出报告。

4. 退出码：`0` 成功；非 0 失败（`rsiotctl hook` 统一为 3）。

**Go 单测（需实现）**：模板生成与幂等合并（含透传键插入）；随机 secret/口令（长度/字符集/≠弱常量）；凭据读写 0600；`secure-admin` 固定/随机/手动改密/已应用 四路径（`httptest`）；`seed` 幂等、409、inststatus、screen 超限/越界/path 校验、失败汇总；回环判定（`localhost` / IP 回环 / 伪回环域名拒绝）。

### 7.3 rs-iot 适配包 `console.toml`（v2 完整示例）

```toml
[app]
id = "rsiot-desktop"
title = "rs-iot 桌面"
auto_start = true
auto_open = true
close_behavior = "tray"
state_dir = ".rsiot-desktop"       # 显式：保持旧包状态目录
log_dir = "logs"
default_profile = "local"

[app.window]
width = 900
height = 900
min_width = 640
min_height = 560

[shell]
dir = "shell"
show_title = true
show_nav = true
show_profile = true
show_services = true
show_exit = true

[shell.labels]
start = "启动核心链"
stop = "停止全部"
exit = "完全退出"
services = "服务"
refresh = "刷新"
close_note = "「停止全部」只停后台服务（rs-iot 核心、仿真器）；Web 宿主是常驻控制台，不在此列表、也不参与停止。"

[catalog.rsiot]
program = "bin/rs-iot"
args = ["run", "--config", "{data_dir}/rs-iot.toml"]
health = "tcp://127.0.0.1:21000"
start_timeout_ms = 30_000
stop_timeout_ms = 8_000

[catalog.host]
program = "bin/webapp-host.exe"
args = ["--config", "{config_path}"]
health = "http://127.0.0.1:21010/"
start_timeout_ms = 20_000
stop_timeout_ms = 5_000
resident = true
reload_on_profile = true

[catalog.simulator]
program = "bin/simulator"
args = ["run", "plant.demo.yaml"]
cwd = "simulator"
health = "http://127.0.0.1:21030/"
required = true
start_timeout_ms = 30_000
stop_timeout_ms = 5_000

[[services]]
id = "simulator"
name = "协议仿真器"
template = "simulator"

[[services]]
id = "rsiot"
name = "rs-iot 核心"
template = "rsiot"

[[services]]
id = "host"
name = "Web 宿主（管理台 + HMI + 仿真台）"
template = "host"
depends_on = ["simulator", "rsiot"]

# ---- 外部初始化钩子（取代 first_run / 口令轮换 / 演示播种）----
[[hooks]]
id = "rsiot-init"
name = "生成 rs-iot 配置"
stage = "pre_start"
program = "bin/rsiot-init"
args = ["init"]

[[hooks]]
id = "rsiot-secure-admin"
name = "管理员口令"
stage = "post_start"
program = "bin/rsiot-init"
args = ["secure-admin"]
required = false                     # 非致命（与旧行为一致）；seed 会再判定

[[hooks]]
id = "rsiot-seed"
name = "演示工程"
stage = "post_start"
program = "bin/rsiot-init"
args = ["seed"]
required = true                      # 取代 [app] seed_required = true

# ---- 单口同源宿主（声明式）----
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

[[host.static]]
mount = "/sim"
dir = "web/sim"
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

[[web_entries]]
id = "admin"
title = "管理台"
url = "/"
service = "host"
default = true

[[web_entries]]
id = "hmi"
title = "HMI 组态"
url = "/hmi/"
service = "host"

[[web_entries]]
id = "simulator"
title = "协议仿真台"
url = "/sim/"
service = "simulator"

[profile.local]
skip = []

# [profile.remote]
# skip = ["rsiot"]
# [profile.remote.upstreams]
# core = "http://10.0.0.1:20000"

# ---- 适配包专用配置（core 不解释；rsiot-init 读取）----
[vars.rsiot]
api_port = 21000
lux_port = 21001
admin_password = "admin"             # 演示固定口令；留空 = 随机口令 + credentials.json
seed_dir = "seed"
lua_package_catalog_url = "https://luascr.px.metme.top/catalog"
lua_package_verify_keys = ["748846d5147e52dba4ae520a28d8315c8b5227a7bb9bca2f0238d93d2b229890"]
devmodel_catalog_url = "https://models.px.metme.top"
devmodel_projection = "rs-iot-edge@3"
devmodel_catalog_token = "__RSIOT_DMP_TOKEN__"   # 打包期注入（规则同旧 build-package.sh）
```

> 说明：`catalog.host.args` 用 `{config_path}`（不是 `{data_dir}/host.toml`）——`host.toml` 不再生成。`[vars.rsiot]` 同时保留旧打包期 DMP token 注入的 `__RSIOT_DMP_TOKEN__` 占位符做法。

### 7.4 旧行为 → 新实现逐项对照

| 旧行为（基线） | 新实现 | 等价性验证 |
|---|---|---|
| `start` 时 `first_run::ensure` 生成 `rs-iot.toml`/`host.toml`/`credentials.json`（`core/src/lib.rs:1689-1704`） | pre_start 钩子 `rsiot-init init`；`host.toml` 消除 | 新 e2e：`rs-iot.toml` 逐键断言（含 jwt_secret 强度、`[lux]`/`[log]`/`[mqtt] host=""`）；凭据文件 0600 |
| 随机口令轮换 / 固定口令（`:1767-1804`） | post_start 钩子 `rsiot-init secure-admin`（`required=false`） | Go 单测四路径 + 真栈 e2e 断言 admin 口令可登录 |
| `seed_demo_projects`（`:1805-1827`） | post_start 钩子 `rsiot-init seed`（`required=true`，取代 `seed_required`） | 更新 `rsiot_stack`/`seed_provision` 门控 e2e：7 模型 / 7 设备 / 3 实例 running / 9 画面 |
| `rsiotctl init/secure-admin/demo` | `rsiot-init init/secure-admin/seed`；`rsiotctl hook <id>` 通用跑钩子 | CLI 测试 + README |
| `[rsiot]` 透传段 | `[vars.rsiot]` 同名字段，`rsiot-init` 读取写进 `rs-iot.toml` | Go 单测：透传键渲染 + 已存在文件合并补齐 |
| `[host] rsiot_base/simulator_base/mounts` | `[host.upstreams]` + `[[host.static]]` + `[[host.proxy]]` | 兼容翻译单测 + host 路由等价测试 |
| `profile.*.rsiot_base` + 重写 `host.toml` | `profile.*.upstreams.core` + 宿主重启时解析 | 更新 `profile.rs`；e2e 切 remote 断言 |
| `host.toml` 绝对挂载点 | host 读 `console.toml`，相对配置目录解析 | host 测试：相对/绝对 dir |
| `is_resident` 按文件名 | `resident = true` 显式字段（旧启发式兼容） | `config_schema` 断言 `resident == true` |
| 壳首启弹框门控（first_run/口令/回环） | 凭据文件存在即弹 | 更新 `src-tauri` 命令/外壳页测试 |
| 硬编码标题/图标/尺寸/顶栏文案 | `[app].title/icon/window` + `[shell]` | 单测 + Windows 真机清单 |

### 7.5 打包与门禁改动

- `packaging/build-package.sh`：
  - 新增构建 `rsiot-init`：`CGO_ENABLED=0 GOOS=<linux|windows> GOARCH=amd64 go build -trimpath -o "$PKG/bin/rsiot-init$EXT" ./adapters/rsiot/rsiot-init`（源码在 `adapters/rsiot/rsiot-init`；`verify_platform` 校验 ELF/PE；`buildinfo.txt` 记 `go version`）；
  - `console.toml` 的 DMP token 注入逻辑不变（仍在 console.toml，现位于 `[vars.rsiot]`）；
  - 包布局不变（根只留壳；新可执行放 `bin/`）。
- `packaging/verify-package-shape.sh`：
  - 移除已删字段的标记检查（`admin_password` / `seed_required` 在 `core/src/lib.rs` 中已不存在，`check_marker "bin/rsiotctl*" "admin_password"`、`"seed_required"` 与壳上的 `"seed_required"` 会失败）；
  - 换成新唯一字面量（实施时定，如 `DESKTOP_CONTEXT_FILE` / `pre_start` / `reload_on_profile` 中的稳定者）；
  - 新增 `rsiot-init` 新鲜度检查（Go 源码目录 `adapters/rsiot/rsiot-init`）与平台格式检查；
  - `bin/` 形状检查加入 `rsiot-init$EXT`。
- `packaging/sync-web.sh`：不变（前端 dist 与重定规则不变）。
- `packaging/gen-seed.sh`、`seed/`：不变。
- `README.md` / `packaging/README-WINDOWS.txt`：更新命令与行为说明（P5）。

---

## 8. 兼容性与迁移

### 8.1 配置兼容矩阵

| 旧配置 | 新行为 |
|---|---|
| `[host].rsiot_base` / `simulator_base` / `mounts`（且未用 v2 字段） | **自动翻译**为 `upstreams`/`static`/`proxy`（§5.6），可继续加载 |
| `[profile.<n>].rsiot_base` | 自动翻译为 `profile.<n>.upstreams.core` |
| `[rsiot]` 段 | 自动移入 `vars.rsiot`（同名字段），旧 `console.toml` 可直接被新 `rsiot-init` 读取 |
| `[app].first_run = true` | **加载报错**：`[app].first_run 已移除；请用 [[hooks]] 声明初始化脚本`（无法自动合成，因钩子程序由适配包提供） |
| `[app].admin_password` / `seed_required` | **加载报错**：提示迁到 `[vars.rsiot].admin_password` 与 `[[hooks]].required` |
| 缺省 `state_dir` / per-user 数据目录 | 新缺省 `.desktop-console` / `desktop-console`；若旧目录（`.rsiot-desktop` / `rsiot-desktop`）已存在则沿用；rs-iot 包显式写旧名 |
| 旧 `console.toml` 文件名 / `rsiot-desktop.toml` | 两者都继续识别 |
| env `RSIOT_DESKTOP_CONFIG` / `RSIOT_DESKTOP_PROFILE` / `RSIOT_HOST_CONFIG` | 继续识别；主名改为 `DESKTOP_CONSOLE_CONFIG` / `DESKTOP_PROFILE` / `DESKTOP_HOST_CONFIG`（按优先级新 > 旧） |
| `web_entries[].url` 绝对 URL | 继续支持；新增相对路径 `/…` |

### 8.2 行为兼容注意点

- **首启排序**：旧 `start` 在 `host` 健康前不播种？旧流程是全部 selected 服务起来（含 host）后才轮换/播种；新流程 `post_start` 同样在全部 selected 服务启动之后（含 host）。`host` 的 `depends_on = ["simulator","rsiot"]` 保持，引导页仍以全部 required 健康为门槛（`bootstrap.js:47-55`）。
- **`secure-admin` 非致命**：保持 `required = false`，与旧「口令轮换失败只告警」一致；`seed` 的 `required = true` 保持旧 `seed_required = true` 的失败收尾。
- **远端 profile**：`secure-admin` / `seed` 对非回环上游跳过并退出 0（等价旧 `core/src/lib.rs:1771-1778`、`:1812-1817`）。
- **凭据弹框**：固定口令模式不写 `credentials.json` → 不弹（等价旧 `admin_password` 形态）；随机模式写 → 弹（等价旧 `first_run` 形态）。旧「远端不弹」门控去除；远端 profile 下若本地存在历史 credentials.json 仍会展示（可勾选删除）——可接受的行为差异，写入变更说明。
- **状态文件格式**：`state.json` 结构不变；`exit.requested`、`orchestrator.lock` 不变。

### 8.3 破坏性变更清单（需在提交信息/README 标注）

1. `[app] first_run` / `admin_password` / `seed_required` 移除（旧值报迁移错误）。
2. `rsiotctl init/secure-admin/demo` 移除（改由 `rsiot-init` / `rsiotctl hook`）。
3. `[host] rsiot_base/simulator_base/mounts` 与 `[rsiot]` 下个版本移除（当前自动翻译）。
4. `ProfileSwitchReport.host_rewritten` 字段移除；`UiSnapshot.rsiot_base` → `upstreams`（外壳页同步更新，不对外承诺 JSON 稳定）。
5. 默认 `state_dir` / per-user 目录名改为通用值（旧目录存在则沿用）。

### 8.4 回滚

改动按 P1..P5 独立提交；P1（host 引擎）与 P2/P3（core+hooks+Go）可分别回退。配置 v2 与旧字段兼容翻译在 P1-P4 内并存，回滚 P3 只需恢复旧 `packaging/console.toml` 与旧 `rsiotctl`（兼容层在时旧配置仍可加载，除 `first_run` 报错路径）。P5 删除兼容层前确保新配置已发布一个周期。

---

## 9. 安全设计

| 面 | 设计 |
|---|---|
| 钩子信任模型 | `[[hooks]]` 与 `[[services]]` 同级：`console.toml` 是受信配置；钩子可执行任意本机程序（与现有服务声明同等信任）。文档明确「不要把不可信 console.toml 放进包/目录」。 |
| 钩子程序解析 | 复用 `service_program`（相对配置目录 / 裸名查配置目录 / PATH），不放宽路径规则。 |
| 上下文文件 | `<state_dir>/hook-context.json` 含 `vars`（可能含 token）；unix 0600 原子写；不写日志、不进进度消息；`doctor` 只列 `[vars]` 键名不列值。 |
| 凭据 | 由适配脚本写 0600；core/host/shell 仅在内存中返回给弹框命令与 `/__ctl/snapshot`（仅回环 Host 白名单放行）；`?token=` 摘除逻辑不变。 |
| 路由安全 | 新路由引擎沿用：静态根内路径 `is_safe_rel`（`webapp-host/src/lib.rs:423-430`，拒绝 `..`/绝对/反斜杠/NUL）；`mount`/`strip`/`add_prefix`/`target` 前缀边界匹配防前缀混淆；保留 `/__shell`、`/__ctl` 不得被 static/proxy 覆盖（校验拒绝 `/__` 开头的 mount）；Host 白名单 + `/__ctl` CSRF 闸不动（`:203-266`）。 |
| 上游 | `upstreams` 仅允许 `http(s)://`；profile 只允许覆盖已有名字。 |
| 图标/外壳页资产 | `[app].icon`、`[shell].dir` 相对配置目录（受信本地文件）；`/__shell/*` 沿用路径安全与 405。 |
| 已知非目标 | 不做远程/多用户安全模型；WebSocket 代理留待 P5 评估。 |

---

## 10. 测试与验收

### 10.1 单元 / 集成测试（新增/改写）

- **core**
  - `config_schema_v2`：新 `console.toml` 解析、校验、catalog/services 拓扑、`hooks` 校验、`host` 表校验、`shell`/`vars`；旧字段兼容翻译（§5.6、§8.1）。
  - `hooks`：pre_start/post_start 执行顺序；`required=false` 继续；`required=true` 阻断/收尾失败；超时杀进程树；stdout 行 → Progress；环境变量与 `hook-context.json` 内容（含 profile 合并后的 upstreams、vars）；`{data_dir}/{config_path}/{state_dir}/{log_dir}` 展开；`rsiotctl hook <id>` 单跑与锁互斥。
  - `paths`：data_dir（显式/portable/per-user/legacy）、state_dir 缺省与旧目录沿用、占位符。
  - `credentials`：读/缺失/非法 JSON/dismiss；0600 不涉及（写由 Go）。
  - `profile_upstreams`：`effective_upstreams` 合并与校验；`switch_profile` 不再写 host.toml，按 `reload_on_profile` 重启；`profile_remote` 判定；`is_loopback_base` 严格用例（含 `127.evil.com` 拒绝）。
  - `generic_config`（**验收 G1 的证明**）：一份不含任何 rs-iot 词的最小 `console.toml`（`sh -c sleep` 服务 + 一个打印行的 pre/post 钩子 + 两个静态挂载 + 一条反代）能 `start/stop/status` 全绿。
  - `rsiot_stack` / `seed_provision`（门控）：新 config + `rsiot-init` 真栈（7 设备 / 9 画面 / 3 实例 / 启动与停止无孤儿）。
- **webapp-host**
  - `routes`：表驱动覆盖旧三条规则等价、精确 vs 前缀、最长前缀、`/api` 404、SPA vs 非 SPA、`/hmi` 不命中 `/hmix`、query 保留、`strip`/`add_prefix` 组合、`target` 路径；
  - 现有 `host.rs` 安全用例（Host 白名单、CSRF、穿越、405、ETag/304、502、SSE）保留不改；
  - `external_dists` 用 v2 配置重跑。
- **Go `rsiot-init`**：§7.2 单测清单。
- **e2e JS**（`shell_nav.mjs`、`bootstrap.mjs`）：mock snapshot 增加 `shell`、`upstreams`；断言顶栏显隐/文案来自 `shell`；导航深链不退化；bootstrap 就绪门槛不变。

### 10.2 验收门禁（每期）

```bash
cargo test -j 2 -p rsiot-desktop-core -p webapp-host
cargo clippy -j 2 -p webapp-host -p rsiot-desktop-core --all-targets -- -D warnings
cargo clippy -j 2 -p rsiot-desktop-core --target x86_64-pc-windows-msvc --all-targets -- -D warnings
(cd adapters/rsiot/rsiot-init && go test ./...)
# 壳（Docker / cargo-xwin）
packaging/build-tauri-linux.sh / build-tauri-windows.sh
# 打包与交付字节
packaging/build-package.sh --platform linux|windows
```

### 10.3 验收谓词（对应 §0 目标）

1. **通用性**：`core/tests/generic_config.rs` 通过——没有 rs-iot 词、没有 `first_run`、没有 rs-iot 程序的 `console.toml` 能完整编排（含钩子）。
2. **外部初始化**：新 rs-iot 包 `start` 只通过 `rsiot-init` 钩子完成 `rs-iot.toml` 生成 / 口令 / 播种；`core` 中 `rg -i "rsiot|rs-iot|devmodel|ninescreen" core/src` 除通用名（crate 名/环境变量兼容别名）外零命中。
3. **宿主灵活**：新增一个第 4 个静态挂载 + 第 3 个上游的反代只改 `console.toml`，不动 Rust（用 `webapp-host` 集成测试证明）。
4. **壳可定制**：改 `[app].title/icon/window`、`[shell].show_* / labels` 即生效（Rust 单测 + Linux 构建 + Windows 真机清单）。
5. **回归**：rs-iot 门控真栈 e2e 通过；`verify-package-shape` 更新后全绿；85 项既有测试（迁移后）全绿。
6. **Windows 真机清单**（在现有清单基础上增补）：`rsiot-init.exe` 可执行（预生成配置/口令/播种成功）；钩子失败时引导页显示原因并可按「重试」；窗口标题/图标来自配置；`[shell]` 开关与文案生效；自定义端口下同源桥仍可用（capabilities 通配验证）。

---

## 11. 实施分期与风险

### 11.1 分期（每期可独立提交/回滚）

| 期 | 内容 | 主要文件 | 退出条件 |
|---|---|---|---|
| **P1** | `webapp-host` 声明式路由表（v2 `HostConfig` 解析 + 加载期旧字段翻译 + 新 `route()` 引擎 + 测试）；宿主仍按旧方式启动（读 `host.toml` 也走翻译） | `webapp-host/src/lib.rs`、`tests/host.rs`、`core/src/lib.rs`（`HostConfig` 类型） | 现有 host 测试等价通过 + 新路由表单测全绿 |
| **P2** | core 通用化：`paths`/`credentials`/`hooks`/`net` 新模块；删除 `first_run.rs`/`provision.rs`/`loopback_http.rs` 与 `[rsiot]`/`[app]` 旧字段；`ui_snapshot`/`system_status`/`doctor`/`profile`/CLI 调整；host 直读 `console.toml`（删 `host.toml` 与 `RSIOT_DESKTOP_CONFIG` 双路径）、`control.rs` 去 `first_run`、壳命令去 `first_run`；`resident`/`reload_on_profile`/`vars`/`shell` 配置 | `core/src/*`、`webapp-host/src/*`、`src-tauri/src/lib.rs`（最小适配） | core/host 通用测试全绿（含 hooks + 通用配置验收用例） |
| **P3** | Go `rsiot-init`（init/secure-admin/seed + 单测）；`packaging/console.toml` v2；`build-package.sh`/`verify-package-shape.sh` 更新；`seed_*`/`rsiot_stack`/`seed_provision` 测试迁移；文档 | `adapters/rsiot/rsiot-init/*`、`packaging/*`、`core/tests/*` | rs-iot 门控真栈 e2e 通过；Linux 打包 + 包内 doctor 通过 |
| **P4** | 壳参数化：`[app].title/icon/window`、`[shell]` 开关/文案、外壳页/引导页资产、`UiSnapshot.shell` 消费、capabilities `remote.urls` 通配（+ 验证/退路） | `src-tauri/*`、`webapp-host/assets/shell/*`、`webapp-host/src/lib.rs`（snapshot 透传） | 壳单测/构建通过；Linux 实测配置生效；Windows 真机清单待验 |
| **P5** | 收尾：移除兼容翻译层（旧 host 字段 / `[rsiot]` / 旧 env / 旧目录名）；更新 README/README-WINDOWS；`verify-package-shape` 最终化；可选：crate/二进制改名、WebSocket 代理 | 全局 | 文档与门禁一致；无遗留兼容代码 |

依赖：P1 可先做（与 P2 仅共享 `HostConfig` 类型）；P2 与 P3 强耦合（hooks 就绪才能迁 rs-iot）；P4 依赖 P2 的 `UiSnapshot.shell` 字段（否则 `shell` 配置无处下发）——可调整为先加字段再做 UI；P5 最后。

### 11.2 风险与缓解

| # | 风险 | 级别 | 缓解 |
|---|---|---|---|
| R1 | Windows 真机行为差异（钩子进程树终止、`rsiot-init.exe`、图标 API、WebView2） | 中 | 复用 `taskkill /T` 既有路径；Go 交叉构建 + 真机清单；图标失败回落内嵌并告警 |
| R2 | Go 与 Rust 双份规则漂移（如 `rs-iot.toml` 模板、口令规则、seed 校验） | 中 | Go 单测逐条钉住旧 Rust 行为（§7.2 清单）；门控真栈 e2e 兜底；旧 Rust 测试用例迁移而非删除 |
| R3 | 配置 v2 破坏性变更伤到已有用户配置 | 中 | §8.1 自动翻译 + 明确迁移错误；在 README/提交信息标注 `BREAKING`；只移除无法自动翻译的 `first_run/admin_password/seed_required` |
| R4 | `capabilities remote.urls` 端口通配不被 URLPattern 接受 | 低-中 | P4 实施时先验证；退路见 §6.5 |
| R5 | 删除 `host.toml` 影响 profile 切换链路（宿主重启、旧状态） | 低 | `reload_on_profile` 显式化 + `switch_profile` 测试 + e2e 切 remote |
| R6 | `verify-package-shape.sh` 标记/新鲜度与新源码不匹配 → 交付过期产物 | 中 | P3 同步更新标记字面量并加入 `rsiot-init` 新鲜度检查；打包脚本仍强制通过该门禁（复盘 §十教训） |
| R7 | 一次改动面大（core + host + shell + Go + 打包） | 中 | 严格按 P1..P5 分期提交，每期测试全绿再进入下一期 |
| R8 | WebSocket 前端（未来通用场景）无法经宿主 | 低 | 明确非本期范围；`[[host.proxy]].websocket` 字段预留，P5 评估实现 |
| R9 | 钩子失败导致关窗/停止被阻 | 低 | `pre_stop/post_stop` 失败语义明确（`required=false` 建议）；`exit_app` 的停止路径保持（`src-tauri/src/lib.rs:141-156`） |

### 11.3 未决问题（实施前需确认或自验）

1. Tauri `capabilities.default.json` 的 `remote.urls` 端口通配（`http://127.0.0.1:*`）能否匹配任意端口（影响 `shell-open-url` 桥）——P4 第一件事验证。
2. `rustc`/`cargo xtask` 无；Go 构建集成到 `build-package.sh` 的固定路径与 Go 版本记录格式。
3. `verify-package-shape.sh` 的新唯一字面量选哪几个（需在新 core 源码中唯一且语义稳定）。
4. P5 是否做 crate/二进制改名（`rsiotctl`→通用名）：默认**不做**，避免破坏包内脚本与文档；如需再做独立设计。

---

## 12. 附：通用最小 `console.toml` 示例（验收 G1 用）

```toml
[app]
title = "Demo Console"
auto_start = true
auto_open = true

[shell]
show_profile = false

[[services]]
id = "backend"
name = "后端"
program = "sh"
args = ["-c", "python3 -m http.server 21100"]
health = "tcp://127.0.0.1:21100"

[[hooks]]
id = "hello"
stage = "post_start"
program = "sh"
args = ["-c", "echo 初始化完成"]

[host]
listen = "127.0.0.1:21010"

[host.upstreams]
api = "http://127.0.0.1:21100"

[[host.static]]
mount = "/"
dir = "web/console"
spa = true

[[host.proxy]]
mount = "/api"
upstream = "api"
strip = "/api"

[[web_entries]]
id = "main"
title = "控制台"
url = "/"
service = "backend"
default = true
```

该配置中没有任何 rs-iot 字段/程序/词；P2 完成后应能 `rsiotctl start` 全绿、`webapp-host` 正常挂载与反代、`rsiotctl hooks` 可见 `hello`。
