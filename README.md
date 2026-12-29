# rsiot-desktop —— 通用桌面编排基座

Tauri 2 桌面壳 + 通用编排内核 `rsiot-desktop-core`/`rsiotctl` + 单口同源 Web 宿主
`webapp-host`。**面向「多前后端分离」的自托管程序**：一个桌面窗口内托管多套外置 Web
前端（iframe 切换、同源共享登录 cookie 与 SSE），同时编排多个本地后端进程（声明式服务
目录 + 依赖拓扑 + 健康检查 + PID 归属 + 日志），API 反代与静态挂载全部由 `console.toml`
声明。

rs-iot 演示包是本基座的第一个**适配包**（不是内核的一部分）：初始化/口令/演示工程播种由
外部 Go 单二进制 `rsiot-init` 经 `[[hooks]]` 执行；三套前端与九屏种子只是随包资产。

## 结构

- `core/`：业务无关的编排内核（生命周期/健康/原子状态/PID 归属/日志 tail/服务目录/
  `[[hooks]]`/profile/`[vars]` 透传）。
  - `rsiotctl`：`status|start|stop|hooks|hook|profile|catalog|doctor|snapshot`。
- `webapp-host/`：单口同源宿主：声明式静态挂载 + 声明式反代 + `/__shell` 外壳页 +
  `/__ctl/*` 控制面 + 本机安全闸。
- `src-tauri/`：Tauri 壳（单实例/单窗口/托盘/三种关窗语义），标题、图标、窗口尺寸、
  网页顶栏开关与文案全部来自配置。
- `adapters/rsiot/rsiot-init/`：rs-iot 适配包的初始化程序（Go，标准库，静态单二进制）。
- `packaging/`：rs-iot 便携包组装、Tauri 壳构建、外置前端同步、交付字节门禁。
- `seed/ninescreen/`：演示工程种子（7 模型 / 7 设备 / 3 采集实例 / 9 张 HMI 画面）。

## 配置 v2（唯一事实源：`console.toml`）

```toml
[app]
title = "My Console"          # 窗口标题 / 托盘 tooltip / 网页顶栏同源
icon = "brand/icon.png"       # 可选：窗口 + 托盘图标（PNG/ICO）
close_behavior = "tray"       # keep | stop | tray
[app.window]                  # 可选：窗口尺寸（缺省 900×900 / 最小 640×560）
width = 1200
height = 800

[shell]                       # 网页顶栏（菜单栏）开关
show_title = true
show_nav = true
show_profile = true
show_services = true
show_exit = true
[shell.labels]                # 顶栏/托盘文案覆盖（缺省有通用文案）
start = "启动"
stop = "停止全部"

[[services]]                  # 任意被托管进程：program/args/cwd/env/depends_on/health/...
id = "backend"
program = "bin/backend"
health = "tcp://127.0.0.1:21100"

[[hooks]]                     # 外部生命周期钩子（语言无关）：pre/post start/stop
id = "init"
stage = "pre_start"
program = "bin/init"
args = ["init"]
required = true

[host]
listen = "127.0.0.1:21010"
api_prefixes = ["/api"]
[host.upstreams]              # 任意命名上游
backend = "http://127.0.0.1:21100"

[[host.static]]               # 任意多个静态挂载（最长前缀 + SPA 开关）
mount = "/"
dir = "web/admin"
spa = true

[[host.proxy]]                # 任意多条反代（顺序匹配；prefix/exact + strip/add_prefix）
mount = "/api"
upstream = "backend"
strip = "/api"

[[web_entries]]               # 外壳页导航（相对 url 以 [host].listen 补全）
id = "main"
title = "控制台"
url = "/"
service = "backend"
default = true

[profile.remote]              # 本地/远端上游切换（可覆盖 [host.upstreams] 并 skip 服务）
skip = ["backend"]
[profile.remote.upstreams]
backend = "http://10.0.0.1:21100"

[vars]                        # 对 core 不透明的扩展配置（适配脚本从钩子上下文读取）
```

完整示例（rs-iot 适配包）见 `packaging/console.toml`。所有配置段 `deny_unknown_fields`，
未知键加载期 fail-fast。

## 钩子契约（外部初始化/清理）

`[[hooks]]` 在 start/stop 的对应阶段按声明顺序执行，输入为 env + `<state_dir>/hook-context.json`
（`config_path/data_dir/state_dir/log_dir/profile/host_base/upstreams/vars`），
输出按行进入进度与 `<log_dir>/hooks/<id>.log`；`required = true`（缺省）失败会阻断/收尾失败，
`required = false` 只告警。钩子可用任意语言/程序（示例：Go `rsiot-init`）。

## CLI

```bash
rsiotctl status [--json] | snapshot
rsiotctl start [id...]        # 不点名只起核心链；可选程序须显式点名
rsiotctl stop [id...]         # 不点名停止全部
rsiotctl hooks [--json]       # 列出钩子
rsiotctl hook <id>            # 单跑一个钩子（取编排锁）
rsiotctl profile [name]       # 查看/切换 profile（重载上游覆盖，重启 reload_on_profile 服务）
rsiotctl doctor [--json]      # 配置/程序/端口/钩子程序/可写性（退出码 3 = 有问题）
rsiotctl catalog [--json]
```

退出码：`0` 成功 · `2` 用法/配置错误 · `3` 运行失败或 doctor 发现问题。

## rs-iot 适配包（本仓当前发布的便携包）

- `packaging/console.toml`：v2 配置实例（三前端 + 两上游 + 三条钩子 + `[vars.rsiot]`）。
- `bin/rsiot-init init`：生成 `data/rs-iot.toml`（强随机 JWT、loopback、lux/log/mqtt）与
  `credentials.json`（0600；`[vars.rsiot].admin_password` 非空时不写凭据，走固定口令模式）。
- `bin/rsiot-init secure-admin`：固定口令就位 / 随机口令轮换（仅回环核心）。
- `bin/rsiot-init seed`：按 `seed/*/manifest.json` 幂等灌入模型/设备/实例/画面（只补缺不覆盖）。
  手动重跑：`bin/rsiot-init seed` 或 `rsiotctl hook rsiot-seed`。

## 破坏性变更（相对上一版 rs-iot 专用形态）

1. `[app] first_run` / `admin_password` / `seed_required` **移除**（加载报错并给出迁移提示）；
   初始化改由 `[[hooks]]` + 适配脚本完成，固定口令迁到 `[vars.rsiot]`。
2. `rsiotctl init|secure-admin|demo` **移除**：改由 `rsiot-init init|secure-admin|seed`
   或 `rsiotctl hook <id>`。
3. `[host] rsiot_base/simulator_base/mounts` 与 `[rsiot]`：**自动翻译**为本版本的
   `[host.upstreams]`/`[[host.static]]`/`[[host.proxy]]`/`[vars.rsiot]`（兼容层保留一个发布
   周期，后续版本移除；新配置请直接使用 v2 键）。
4. `UiSnapshot.rsiot_base` → `upstreams` 映射；`ProfileSwitchReport.host_rewritten` 移除
   （不再生成/改写 `host.toml`，宿主直读 `console.toml`）。
5. 默认状态目录 / per-user 数据目录改为通用名（`.desktop-console` / `desktop-console`）；
   旧目录（`.rsiot-desktop` / `rsiot-desktop`）存在时自动沿用。

## 构建与门禁

```bash
cargo test -j 2 -p rsiot-desktop-core -p webapp-host
cargo clippy -j 2 -p webapp-host -p rsiot-desktop-core --all-targets -- -D warnings
cargo clippy -j 2 -p rsiot-desktop-core --target x86_64-pc-windows-msvc --all-targets -- -D warnings
(cd adapters/rsiot/rsiot-init && go test ./... && go vet ./...)
# 外壳页 e2e（Playwright；缺失则 SKIP）
node webapp-host/tests/e2e/shell_nav.mjs && node webapp-host/tests/e2e/bootstrap.mjs
# 壳（Linux 走 Docker/WebKitGTK；Windows 走 cargo-xwin）
./packaging/build-tauri-linux.sh
./packaging/build-tauri-windows.sh
# 便携包（Linux/Windows）
packaging/build-package.sh --platform linux|windows [--zip]
```

Windows 前置：`cargo install cargo-xwin`、`rustup target add x86_64-pc-windows-msvc`、
`llvm-rc`（`apt install lld-18` 后链名）；目标机需 WebView2 Runtime。产物只依赖系统 DLL。

## 状态（2026-12-29）

- P1（webapp-host 声明式路由）、P2（core 通用化 + hooks）、P3（Go `rsiot-init` + 打包）、
  P4（壳参数化）已落地；P1–P3 已提交在 `feat/generic-desktop-base`，P4 见同分支后续提交。
- 兼容翻译层按设计保留一个发布周期（P5 移除）。
- 设计文档：`docs/2026-12-29-generic-desktop-base-design.md`；实施计划与验收表：
  `docs/plans/2026-12-29-generic-desktop-base.md`。
