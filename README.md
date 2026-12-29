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
- `src-tauri/`：Tauri 壳（单实例/单窗口/关窗行为/托盘）。
- `packaging/console.toml`：唯一配置（服务目录 + host 挂载 + profile + web_entries）；
  `[app] admin_password = "admin"` = 演示形态固定口令（无随机口令/凭据文件/首启弹窗；删掉则回落到随机口令流程）。
- `packaging/sync-web.sh`：从各源仓 dist 同步三套外置前端（幂等）。
- `seed/ninescreen/`：演示工程种子（提交物）：`manifest.json`（7 模型/7 设备/3 实例）+ `screens/`（HMI 九屏画面）。
  首启 `start` 在核心就绪后由 `rsiotctl` 回放灌库（只补缺不覆盖）；`packaging/gen-seed.sh` 从
  `simulator-v2/examples/plant-demo-ninescreen.yaml` 与 `hmi-studio-v2/src/screen-assets/*.ts` 重新生成。
- 便携包布局（2026-12-29 用户裁决）：包根**只留壳** `rsiot-desktop.exe`；`rsiotctl`/`webapp-host`/`rs-iot`/`simulator`
  全在 `bin/`（将来托管的后台程序同置）；仿真器配置 `simulator/{plant.demo.yaml,scripts/}`（不放 `data/`——那是首启
  生成目录，删它即重置）；`packaging/verify-package-shape.sh` 锁定该形状。
- 停止/退出语义（方案 2「常驻控制台」+ 托盘）：面板「停止全部」只停后台进程（rs-iot/仿真器），`webapp-host`
  常驻不列不停；× = 最小化到托盘（`close_behavior = "tray"`；托盘左键显示/隐藏，右键【显示/隐藏，完全退出】）；
  面板「完全退出」/ 托盘「完全退出」/ `rsiotctl stop` 才全停。面板按钮走 `POST /__ctl/exit` → 宿主落
  `<state_dir>/exit.requested` → 壳 500ms 轮询消费 → 与关窗全停同一条 `stop_services(None)` + exit 路径
  （远程页不能 invoke 自定义命令，不走 Tauri IPC）。内核 `is_resident()` + `status.resident` 是同一判定源。
- 宿主安全闸（2026-12-29 审查后）：`Host` 白名单防 DNS rebinding；`/__ctl` 变更请求要求同源 `Origin` + JSON 内容类型
  防 CSRF；`/__shell/*` 与静态挂载同过 `is_safe_rel`；`is_loopback_base` 严格按 `IpAddr::is_loopback` 判定。
- `packaging/build-package.sh`：组装便携包（可选壳 + `bin/{rsiotctl,webapp-host,rs-iot,simulator}` +
  打包期门禁：`SIMULATOR_FEATURES`（缺省 `default`）静态核对 `plant.demo.yaml` 的 `drivers.*.protocol` 所需 feature ⊆ 声明面——
  本机跑不了 .exe，运行期「driver … is not compiled in」只能靠这条提前拦（2026-12-29 Windows 实测踩到）；
  `web/` + `console.toml` + `portable.marker` + `simulator/`（九屏演示模型 + Lua）+ `seed/` + `buildinfo.txt` 逐文件 sha256；可选 `--zip`；
  包内 `rsiotctl doctor` 门禁）。
- `packaging/build-tauri-linux.sh` / `build-tauri-windows.sh`：Docker / cargo-xwin 构建壳。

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

## 首启、数据目录与 CLI

```bash
rsiotctl init [--show-password]   # 首启生成（幂等）：rs-iot.toml / host.toml / credentials.json(0600)
rsiotctl doctor [--json]          # 自检：配置 / profile / 数据目录 / 程序 / 端口 / 可写性（问题 → 退出码 3）
rsiotctl start [id...]            # 不点名只起核心链；可选程序（required=false）与 profile skip 的服务须显式点名（skip 者报错）
rsiotctl stop [id...]             # 不点名停止全部
rsiotctl profile [name]           # 查看 / 切换 profile：重写 host.toml 的 rsiot_base、停掉 skip 的服务并重启宿主
rsiotctl catalog [--json]         # 列出 [catalog] 服务模板、启用状态与引用实例
rsiotctl status [--json] | snapshot
```

退出码：`0` 成功 · `2` 用法/配置错误 · `3` 运行失败或 doctor 发现问题。

**服务目录（catalog，D9）**：`[catalog.<name>]` 是随包内置的模板（program/args/health/timeout/required +
`enabled`），`[[services]]` 用 `template = "<name>"` 引用，实例只写 id/name 与覆盖项（非空字段覆盖模板）。
`packaging/console.toml` 的 rsiot/host/simulator 全部走模板；引用不存在或 `enabled = false` 的模板在加载期报错。
所有配置段未知键一律 fail-fast。

**profile（D6）**：`[profile.local|remote]` 各含 `rsiot_base` 与 `skip`（remote 跳过本地核心 `rsiot`）。
活动 profile：env `RSIOT_DESKTOP_PROFILE` > `<state_dir>/profile` 文件 > `[app].default_profile` > `local`。
`rsiotctl profile remote`（或壳顶栏下拉）会停掉被跳过且在跑的本地核心、按新基址重写 `host.toml`、重启宿主；
远端核心不做本机首启口令轮换。切回 local 时核心链自动重新拉起。

- 数据目录（D4）：包根有 `portable.marker` → `./data`；否则 per-user（Linux
  `$XDG_DATA_HOME|~/.local/share/rsiot-desktop`，Windows `%LOCALAPPDATA%\rsiot-desktop`）。
- `console.toml` 开启 `[app] first_run = true` 后，`start` 会先幂等生成核心/宿主配置
  （强随机 `jwt_secret`、loopback、`mqtt.host=""`、随机 admin 口令），服务 `args`/`env`
  中的 `{data_dir}` 在启动前替换为实际目录。
- 便携包放 `portable.marker` 即可整包免安装；桌面壳首次启动弹出初始口令，勾选已改密后删除凭据文件。

## 构建

```bash
cargo test -j 2 -p rsiot-desktop-core -p webapp-host   # 内核 + 宿主
cargo clippy -j 2 -p webapp-host -p rsiot-desktop-core --all-targets -- -D warnings
# 内核/测试的 Windows 目标静态检查（交叉无需 GUI 库）
cargo clippy -j 2 -p rsiot-desktop-core --target x86_64-pc-windows-msvc --all-targets -- -D warnings
# 壳（需 Tauri/GUI 依赖）：
./packaging/build-tauri-windows.sh   # cargo xwin → target/tauri-windows/x86_64-pc-windows-msvc/release/rsiot-desktop.exe
./packaging/build-tauri-linux.sh     # Docker（WebKitGTK）→ target/tauri-linux/release/rsiot-desktop
./packaging/build-package.sh --platform linux|windows [--zip]
```

Windows 侧前置（脚本会逐项检查并给指引）：`cargo install cargo-xwin`、
`rustup target add x86_64-pc-windows-msvc`、`llvm-rc`（`apt install lld-18` 后链名）——
Tauri 的 `embed-resource` 需要资源编译器；`ring`（宿主 reqwest→rustls）也必须走 xwin，
直接用 `cargo clippy --target x86_64-pc-windows-msvc -p webapp-host` 会因
“GNU compiler is not supported for this target” 失败，属预期。
产物只依赖系统 DLL（无 `WebView2Loader.dll`），目标机需安装 WebView2 Runtime。

## 状态

门禁（2026-12-29 实测）：`cargo test` 85 通过 / 0 失败；Windows 目标 clippy 通过；
Windows 壳经 `cargo xwin` 交叉构建成功（`rsiot-desktop.exe`，PE32+，仅依赖系统 DLL）。
T1（内核复制+服务目录 catalog）、T2（首启配置/凭据/占位符/口令轮换）、T3（单口宿主 `webapp-host`）、
T4（前端外置 + dist 复制重定）、T5（`rsiot-web` 可选外置 dist）、T6（CLI 契约 + doctor +
退出码）、T7（单窗口壳：iframe 切换 / 服务抽屉 / 首启凭据弹窗 / profile 下拉；真机断言待做）、
D6（profile 切换）、D9（catalog 模板）、T8（打包脚本 + Linux 真实栈联调；Windows 真机待做）已落地；
见 `rs-iot/docs/designs/2026-12-28-thin-client-a-plan.md`（`TCA`）。
