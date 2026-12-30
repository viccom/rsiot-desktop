# rsiot-desktop —— 通用桌面编排基座

Tauri 2 桌面壳 + 通用编排内核 `rsiot-desktop-core`/`rsiotctl` + 单口同源 Web 宿主
`webapp-host`。**面向「多前后端分离」的自托管程序**：一个桌面窗口内托管多套外置 Web
前端（iframe 切换、同源共享登录 cookie 与 SSE），同时编排多个本地后端进程（声明式服务
目录 + 依赖拓扑 + 健康检查 + PID 归属 + 日志），API 反代与静态挂载全部由 `console.toml`
声明。

rs-iot 演示包是本基座的第一个**适配包**（不是内核的一部分）：初始化/口令/演示工程播种由
外部 Go 单二进制 `rsiot-init` 经 `[[hooks]]` 执行；三套前端与九屏种子只是随包资产。
第二个适配包是 `simv2-demo`（simulator-v2 + HMI 演示）：没有 rs-iot、没有钩子、后端自带统一入口——
两个结构不同的系统共用同一套壳 / 内核 / 宿主，差别只在各自的适配包目录里（见「适配包」一节）。

## 结构

- `core/`：业务无关的编排内核（生命周期/健康/原子状态/PID 归属/日志 tail/服务目录/
  `[[hooks]]`/profile/`[vars]` 透传）。
  - `rsiotctl`：`status|start|stop|hooks|hook|profile|catalog|doctor|snapshot`。
- `webapp-host/`：单口同源宿主：声明式静态挂载 + 声明式反代 + `/__shell` 外壳页 +
  `/__ctl/*` 控制面 + 本机安全闸。
- `src-tauri/`：Tauri 壳（单实例/单窗口/托盘/三种关窗语义），标题、图标、窗口尺寸、
  网页顶栏开关与文案全部来自配置。
- `adapters/<id>/`：**适配包**——把「某个前后端系统如何变成便携包」写成数据：
  - `adapter.toml`：清单（可执行、载荷、来源、如何核对）；
  - `console.toml`：该系统的 v2 配置；
  - `build.sh` / `verify.sh` / `smoke.sh`（均可选）：构建自带可执行 / 专属打包门禁 / 运行探针；
  - `adapters/rsiot/rsiot-init/`：rs-iot 适配包的初始化程序（Go，标准库，静态单二进制）。
- `packaging/`：通用组装器 `build-package.sh`、交付门禁 `verify-package-shape.sh`、运行冒烟
  `smoke-package.sh`、Tauri 壳构建、外置前端同步。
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
[shell.splash]                # 冷启动引导页品牌化（引导页行为/清单/真进度见 docs/guide-portable-packages.md §9.4）
accent = "#3b82f6"            # 主色：进度条/就绪点/按钮
# background = "#0f141a"      # 可选：页面背景（CSS background 简写）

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

完整示例（两个适配包各一份）：`packaging/console.toml`（rs-iot）、`adapters/simv2-demo/console.toml`。
所有配置段 `deny_unknown_fields`，未知键加载期 fail-fast。每个适配包的配置都自动进入契约测试
`webapp-host/tests/adapter_configs.rs`（可加载、可校验、可执行都在 `bin/`、恰有一个常驻宿主、
宿主依赖整条链、导航入口在路由表里有落点）。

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

## 适配包（把一个前后端系统变成便携包）

> **完整指南**：`docs/guide-portable-packages.md` —— 能力与明确约束、`console.toml` / `adapter.toml` 全字段、
> 钩子契约与「像 rsiot-init 这样的数据初始化程序怎么写」、打包/门禁/冒烟命令、图标与改名、多包并存、常见坑。

适配包 = `adapters/<id>/` 一个目录；组装器与门禁只认清单，不含任何具体系统的逻辑。
两个现成的例子结构不同，可对照着看：

| | `adapters/rsiot`（rs-iot 演示） | `adapters/simv2-demo`（simulator-v2 + HMI 演示） |
|---|---|---|
| 后台服务 | 仿真器 + rs-iot 核心 | 仿真器 + demo-host（后端自带统一入口） |
| `[[hooks]]` | 3 个（`rsiot-init`：生成配置 / 口令 / 播种） | 无 |
| 宿主路由 | 3 条静态挂载 + 3 条反代 | 1 条：整站反代到 demo-host |
| 自带可执行 | `rsiot-init`（`build.sh` 用 Go 构建） | `simulator` + `demo-host`（`build.sh` 用 cargo 构建） |
| 包根壳 exe / 文件图标 | `rsiot-desktop.exe` / 基座默认图标 | `simv2-desktop.exe` / 自己的 `icon.ico`（构建期经 `TAURI_CONFIG` 覆盖 `bundle.icon` 嵌入，门禁用 `packaging/pe-icon.py` 核对） |
| 外部输入 | `rs-iot`、`simulator` 取各仓现成产物 | 载荷取 simulator-v2 的演示包输出 |
| 关窗 | `tray` | `tray` |

```toml
# adapter.toml 的骨架（完整字段见两个现成清单里的注释）
id = "demo"                      # = 目录名
variant = "demo"                 # zip 名 / dist 目录名里的「档位」
package_dir = "demo-desktop"     # 解压后的顶层目录
root_exe = "rsiot-desktop"       # 包根唯一可执行（壳）的**文件名**（按包可改名，如 simv2-desktop）
exe_icon = "repo:adapters/demo/icon.ico"   # 可选：Windows 壳 exe 的文件图标（构建期嵌入；Linux ELF 无此资源）
console_toml = "adapters/demo/console.toml"
repos = ["demo-backend"]         # buildinfo 记录这些仓的 commit

[roots]                          # 载荷源的命名根（env = 可用环境变量覆盖）
demo = { path = "demo-backend/dist", env = "DEMO_DIR" }

[[binaries]]                     # 进 bin/ 的可执行：有输入路径 = 取现成产物；没有 = 由 build.sh 产出
name = "demo-server"
env = "DEMO_BIN"
linux = "demo-backend/target/release/demo-server"
windows = "demo-backend/target/x86_64-pc-windows-msvc/release/demo-server.exe"
fresh = "demo-backend/src"       # 新鲜度对照目录
markers = ["SomeSourceLiteral"]  # 必须出现在二进制里的源码字面量

[[payload]]                      # 载荷：src（<根>:<相对路径>）→ dst（包内）
src = "demo:web/"
dst = "web/"
```

多个适配包**并存**（2026-12-30）：壳的 Tauri 应用标识由适配包的 `[app].id` 派生
（`net.iotgit.<app.id>`，壳启动时用 `Context::config_mut().identifier` 改写）——于是每个包的
**单实例互斥量、WebView2 用户数据目录、窗口状态文件**各自独立，两套系统可以同时运行；
每个包内部仍是单实例（同一包二次双击只会聚焦自己的窗口）。`[app].id` 缺省时保留
`tauri.conf.json` 的编译期默认值；`rsiot-desktop` 的派生值与默认值逐字相同（旧包身份不变）。
`webapp-host/tests/adapter_configs.rs` 锁定「各适配包 id 不同且可派生」。

新接一个系统（不改基座代码）：

1. `mkdir adapters/<id>`，写 `console.toml`（服务 + 宿主路由 + 导航入口 + 窗口文案）；
2. 写 `adapter.toml`：声明可执行与载荷的来源；
3. 需要构建时加 `build.sh`（把可执行产出到 `$STAGE/bin/`）；有专属检查加 `verify.sh`；
4. 写 `smoke.sh`（运行探针，全部经宿主访问）；
5. `packaging/build-package.sh --adapter <id> --platform linux --out <目录>` 出 Linux 包 →
   `packaging/smoke-package.sh --adapter <id> <包目录>` → 再出 Windows 包（`--platform windows --zip`）。
   配置放在 `adapters/<id>/console.toml` 的适配包会被契约测试自动发现（`cargo test -p webapp-host`）。

## rs-iot 适配包（`adapters/rsiot`）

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
# 打包脚本的清单解析器单测 + 交付门禁的自测（对包的副本逐个制造缺陷，断言门禁都拒绝）
python3 -m unittest discover -s packaging/tests -p 'test_*.py'
packaging/tests/shape_gate_selftest.sh --adapter <id> --platform linux|windows <解包的包目录>
# 便携包（Linux/Windows；--adapter 缺省 rsiot）
packaging/build-package.sh --adapter rsiot|simv2-demo --platform linux --out <目录>   # 解包目录，可直接冒烟
packaging/smoke-package.sh --adapter <id> <解包目录>                                  # doctor/启动/探针/停止/再启动/全停
packaging/build-package.sh --adapter <id> --platform windows --zip --out <交付目录>    # zip + ZIP.sha256 + buildinfo + manifest
```

交付门禁（`verify-package-shape.sh`，组装后自动执行）核对五件事：平台格式、**新鲜度**（可执行不早于
源码，拷贝保留 mtime）、与源码绑定（源码字面量标记、外壳资产逐文件相等）、形状（包根只留壳）、
配置可被当前内核加载。适配包专属的检查放在各自的 `verify.sh`。

Windows 前置：`cargo install cargo-xwin`、`rustup target add x86_64-pc-windows-msvc`、
`llvm-rc`（`apt install lld-18` 后链名）；目标机需 WebView2 Runtime。产物只依赖系统 DLL。

## 状态（2026-12-29）

- P1（webapp-host 声明式路由）、P2（core 通用化 + hooks）、P3（Go `rsiot-init` + 打包）、
  P4（壳参数化）已落地；P1–P3 已提交在 `feat/generic-desktop-base`，P4 见同分支后续提交。
- 第二个适配包 `simv2-demo` 已接入（2026-12-30）：打包改为「清单 + 钩子」的通用组装器，
  基座 Rust 代码零改动即打包了第二个结构不同的系统。**Windows 真机两个包均未验**。
- 兼容翻译层按设计保留一个发布周期（P5 移除）。
- 设计文档：`docs/2026-12-29-generic-desktop-base-design.md`；实施计划与验收表：
  `docs/plans/2026-12-29-generic-desktop-base.md`。
