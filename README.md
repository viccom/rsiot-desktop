# rsiot-desktop

rs-iot 生态的**通用桌面薄客户端**：Tauri 2 壳 + `rsiotctl` CLI + 单口同源 Web 宿主
`webapp-host`，在桌面内托管三套外置前端（管理台 / HMI / 协议仿真台），以 iframe
壳丝滑切换（同源 ⇒ 共享登录 cookie 与 SSE）。

内核 `core/` **vendored 复制**自 `simulator-v2/apps/desktop-console/core`
（D120/D121/D126，`MIT OR Apache-2.0`，见 `NOTICE.md`），不依赖 simulator-v2 仓库。

## 结构

- `core/`：编排内核（Python 无关；生命周期/健康/原子状态/PID 归属/日志 tail/服务目录/首启配置）。
  - `rsiotctl`：`status|start|stop|snapshot|doctor`。
- `webapp-host/`：单口同源宿主（替代 rsiot-web）。
  - `/`→管理台、`/hmi/`→HMI、`/sim/`→仿真器；`/api/rsiot`+`/api/gw/login`→rs-iot 核心；`/api/sim`→仿真器；`/__shell`→外壳页。
- `web/`：外置前端 dist（`admin/` 管理台、`hmi/` HMI、`sim/` 仿真器副本 + 前缀重定）。
- `src-tauri/`：Tauri 壳（单实例/单窗口/关窗行为）。
- `packaging/console.toml`：唯一配置（服务目录 + host 挂载 + profile + web_entries）。
- `packaging/sync-web.sh`：从各源仓 dist 同步三套外置前端（幂等）。

## 前端外置（T4/T5）

```bash
./packaging/sync-web.sh   # 重打包各前端后重跑；Rust 无需重编
```

| 挂载 | 源（默认） | 宿主内前缀 | API 反代 |
|---|---|---|---|
| `/` → `web/admin` | `rs-iot/frontend-v2/dist` | 原样（构建期已设 `/api/rsiot/api/v1` + `/api/gw/login`） | `/api/rsiot/*` → 核心 `/api/v1/*`；`/api/gw/login` → `/api/v1/user/login` |
| `/hmi/` → `web/hmi` | `hmi-studio-v2/dist` | 原样（`base=/hmi/`，资源 `/hmi/assets`、`/hmi/models`） | 同上 |
| `/sim/` → `web/sim` | `simulator-v2/crates/simulator/web` | 副本重定 `/assets/`→`/sim/assets/`、`/api/v1/`→`/api/sim/`、`/simulator`→`/sim` | `/api/sim/<rest>` → simulator `/api/v1/<rest>` |

`webapp-host` 每次请求现读磁盘（`no-cache` + ETag/304），改 dist 即生效；未知 `/api/*` 404。
独立部署（非桌面）对应能力：`rsiot-web` 支持 `dist` / `RSIOT_WEB_DIST` 外置目录（缺省内嵌
`frontend-v2/dist`）；`simulator-v2` 支持 `rest.console_dir` 外置控制台（缺省内嵌）。

## 构建

```bash
cargo test -j 2 -p rsiot-desktop-core -p webapp-host   # 内核 + 宿主
cargo clippy -j 2 -p webapp-host -p rsiot-desktop-core --all-targets -- -D warnings
# 壳（需 Tauri 依赖）：Windows 用 cargo xwin；Linux 用 Docker（WebKitGTK）
```

## 状态

T1（内核复制+服务目录）、T3（单口宿主 `webapp-host`）、T4（前端外置 + dist 复制重定）、
T5（`rsiot-web` 可选外置 dist）已落地并通过测试；T2 首启模块已落（集成测试待补）、
T6 CLI、T7 壳、T8 打包/真机 见 `rs-iot/docs/designs/2026-12-28-thin-client-a-plan.md`（`TCA`）。
