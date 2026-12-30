# rsiot-desktop 便携包构建指南（适配包 / 钩子 / 门禁）

> 适用对象：要把「一个前后端分离的自托管程序」打成一个 Windows 便携演示包的人/Agent。
> 本文以两个现成适配包为参照：`adapters/rsiot`（rs-iot 九屏演示，有 rs-iot 核心 + 初始化钩子）
> 与 `adapters/simv2-demo`（simulator-v2 + HMI 演示，无核心、后端自带统一入口）。
> 代码引用以仓库当前 main（2026-12-30，`f06e69d` 之后）为准。

---

## 1. 它能做什么

一句话：**用一个桌面壳（Tauri）+ 一个单口同源 Web 宿主（webapp-host）+ 一个进程编排内核（rsiotctl/core），
把「若干后台可执行程序 + 若干 Web 前端」装进一个可搬移的桌面应用**。

| 能力 | 说明 |
|---|---|
| 托管后台程序 | `[[services]]` 声明任意可执行文件：`program/args/cwd/env/depends_on/health/timeout`，按拓扑顺序启动，PID 归属校验（绝对路径），每服务一份日志 |
| 服务目录模板 | `[catalog.<名字>]` 定义可复用的 program/args/health 等，实例只写 `id/name/template/depends_on` 与覆盖项 |
| 外部生命周期钩子 | `[[hooks]]` 在 pre/post start/stop 调用任意语言的外部程序（见 §7）：初始化配置、设口令、灌演示数据、清理…… |
| 单口同源宿主 | `[[host.static]]` 任意多个静态挂载（SPA 开关）、`[[host.proxy]]` 任意多条 HTTP/SSE 反代（prefix/exact、strip/add_prefix）、`/__shell` 外壳页 + `/__ctl/*` 控制面 |
| 多前端 | 外壳页顶栏 + iframe 切换（`[[web_entries]]`）；同源共享登录 cookie 与 SSE，无跨站问题 |
| 桌面壳 | 单实例（按包）、单窗口、托盘（`close_behavior = tray`）、三种关窗语义、标题/图标/窗口尺寸/顶栏文案全部配置化 |
| 便携 | `portable.marker` → 数据落包内 `data/`；整包可搬移；`state_dir`/`log_dir` 相对包根 |
| 多包并存 | 应用标识按 `[app].id` 派生（`net.iotgit.<id>`）：单实例互斥、WebView2 用户数据目录、窗口状态按包分开，**同机可同时跑多个包** |

### 1.1 明确不做的（先看这里，避免选错工具）

| 约束 | 事实 |
|---|---|
| 健康检查 | 只有 `tcp://host:port`（能连上）与 `http://host[:port][/path]`（GET 返回 **200–399** 算健康）。没有自定义命令探针（`core/src/lib.rs:1186`） |
| 进程监督 | **没有崩溃自动重启/退避**。只有 start/stop、PID 归属、日志；需要自愈的适配包应自带看门狗 |
| 反代协议 | 只支持 HTTP 与 SSE。**WebSocket 未实现**（`[[host.proxy]].websocket` 是预留字段，`upgrade`/`connection` 按 hop-by-hop 头被丢弃，`webapp-host/src/lib.rs:523,537`） |
| 体积/超时上限 | 反代请求体上限 **64 MiB**、上游响应头超时 **30s**，写死（`webapp-host/src/lib.rs:454,31`） |
| 前端形态 | 只能托管 **Web 前端**（静态 dist + iframe）。非 Web 的 GUI 程序不能嵌进窗口，只能当后台服务 |
| 平台 | Windows（WebView2 Runtime）与 Linux（壳需 WebKitGTK 4.1；无显示器的服务器用 `rsiotctl`）；无 macOS 产物 |
| 资源隔离 | 无 cgroup/Job object、无 CPU/内存限额、日志无轮转 |
| 单实例 | 每个包一个实例（二次双击聚焦自己的窗口）；不同包靠 `[app].id` 区分（见 §10） |

---

## 2. 名词与目录

```
rsiot-desktop/                     ← 本仓（基座）
  core/ webapp-host/ src-tauri/     ← 编排内核 / Web 宿主 / 桌面壳（不含任何业务）
  adapters/                         ← 适配包：一个系统一个目录
    rsiot/                          ←   参考实现 1：rsiot-init（Go 单二进制）+ console.toml + 钩子
    simv2-demo/                     ←   参考实现 2：无钩子；后端自带统一入口（demo-host）
  packaging/                        ← 打包器与门禁（通用，不含业务）
    build-package.sh                ←   组装便携包（读 adapter.toml）
    verify-package-shape.sh         ←   交付门禁
    smoke-package.sh / smoke-lib.sh ←   Linux 运行冒烟
    adapter.py                      ←   适配包清单解析（唯一 TOML 解析点）
    check-sim-features.py / check-sim-port.py ← 包内 simulator 的两条静态门禁
    pe-icon.py                      ←   只读解析 PE 图标资源（exe 图标门禁）
    tests/                          ←   清单解析单测 + 门禁自测（对包副本制造缺陷）
  docs/guide-portable-packages.md   ← 本文
```

**适配包 = 一个目录**，里面可以有：

| 文件 | 必需 | 作用 |
|---|---|---|
| `adapter.toml` | 是 | 清单：可执行、载荷、来源、图标、核对项（§6） |
| `console.toml` | 是 | 该系统的 v2 配置（§5）；路径由清单的 `console_toml` 指向 |
| `build.sh` | 可选 | 构建适配包自带的可执行 → `$STAGE/bin/`（§6.4） |
| `verify.sh` | 可选 | 只属于该适配包的打包期静态门禁；可向 `$STAGE/buildinfo.txt` 追加说明行 |
| `smoke.sh` | 可选 | 运行探针（Linux 冒烟与 Windows 真机清单共用；§8.3） |
| `icon.ico` 等资产 | 可选 | 壳 exe 文件图标（`exe_icon`）、窗口/托盘图标（`[app].icon`）、载荷源等 |

---

## 3. 10 分钟接一个新系统

以「一个后端 + 一个前端」为例（照抄 `adapters/simv2-demo` 最快）：

1. **建目录**：`mkdir adapters/<id>`（`<id>` 只用小写字母/数字/`-`）。
2. **写 `console.toml`**（§5）：至少 `[app]`（`id`/`title`/`close_behavior`）、若干 `[catalog.*]` +
   `[[services]]`、`[host]`（`listen` + 路由）、`[[web_entries]]`（导航）。
   本地先跑通：`bin/rsiotctl --config adapters/<id>/console.toml doctor`（用本仓目标编出的 rsiotctl）。
3. **写 `adapter.toml`**（§6）：`id`（= 目录名）、`title`、`variant`、`package_dir`、`root_exe`、
   `console_toml`、`repos`；`[[binaries]]`（哪些可执行、从哪来或由 `build.sh` 产出）；
   `[[payload]]`（前端 dist、配置、种子）；可选 `exe_icon`、`[[secrets]]`、`[simulator]`。
4. **需要构建时写 `build.sh`**（§6.4）：把产物放到 `$STAGE/bin/<name>$EXT`。
5. **写 `verify.sh` / `smoke.sh`**（可选但强烈建议）：专属静态门禁 + 运行探针（§8）。
6. **打包与验证**（§8）：
   ```bash
   packaging/build-package.sh --adapter <id> --platform linux --out /tmp/pkg   # 解包目录，可直接运行
   packaging/smoke-package.sh --adapter <id> /tmp/pkg/<package_dir>            # doctor→启动→探针→停止→再启动→全停
   packaging/build-package.sh --adapter <id> --platform windows --zip --out dist/<日期>-<commit>-<variant>
   ```
   契约测试 `cargo test -p webapp-host --test adapter_configs` 会自动发现新适配包（§9.1）。

---

## 4. 请求与启动链路（理解这个就不容易配错）

```
浏览器 ──> webapp-host（[host].listen，如 127.0.0.1:21040）
             ├─ /__shell           外壳页（顶栏 + iframe + 服务抽屉）
             ├─ /__ctl/*           控制面（状态/启动/停止/退出）
             ├─ [[host.static]]    静态前端（可 SPA 兜底）
             └─ [[host.proxy]]     反代到 [host.upstreams] 命名的上游（HTTP/SSE）
                        │
                        └──> 你的后端（[[services]] 托管的进程）
```

启动时序（`rsiotctl start` 或壳/面板启动都一样）：

```
pre_start 钩子（按声明顺序；required 失败 → 不启动任何服务）
  → 按 depends_on 拓扑启动服务（每个服务等到 health 通过或超时）
  → post_start 钩子（服务全部就绪之后；required 失败 → start 返回错误，但已启动的服务保持运行）
停止：
pre_stop 钩子 → 按拓扑逆序终止服务 → post_stop 钩子
```

`close_behavior`：`tray`（× = 最小化到托盘；托盘/面板「完全退出」或 `rsiotctl stop` 全停）、
`stop`（关窗 = 全停并退出）、`keep`（关窗 = 壳退出、服务继续跑）。面板「停止全部」**只停非常驻服务**；
`resident = true` 的宿主不进列表、不停（它提供页面本身）。

---

## 5. `console.toml` 参考（配置 v2，唯一事实源）

所有段 `deny_unknown_fields`（未知键加载期报错）。相对路径相对**本文件所在目录**解析。

```toml
[app]
id = "my-demo-desktop"        # 应用标识 → Tauri identifier = net.iotgit.<id>（见 §10）
title = "My Demo"             # 窗口标题 / 托盘 tooltip / 外壳页标题同源
icon = "shell/icon.ico"       # 窗口 + 托盘图标（PNG/ICO，可选；缺省用壳内嵌图标）
auto_start = true             # 壳启动后自动拉起核心链
auto_open = true              # 就绪后自动打开默认入口
close_behavior = "tray"       # tray | stop | keep
state_dir = ".my-demo"        # 编排状态（锁/state.json/hook-context.json）；缺省 .<id>
log_dir = "logs"
default_profile = "local"     # 可选

[app.window]                  # 可选；缺省 900×900，最小 640×560
width = 1280
height = 860

[shell]                       # 外壳页顶栏开关
show_title = true
show_nav = true
show_profile = false          # 没有 [profile.*] 时建议关
show_services = true
show_exit = true
[shell.labels]                # 可选：文案覆盖（缺省有通用文案）
start = "启动演示"
stop = "停止全部"

[shell.splash]                # 可选：冷启动引导页品牌化（见 §9.4）
accent = "#16a394"            # 主色（CSS 颜色）：进度条 / 就绪点 / 按钮
# background = "#0f141a"      # 背景（CSS background 简写，可渐变）；缺省用内置深色主题

[catalog.mybackend]           # 服务模板（D9）
program = "bin/mybackend"     # 相对 console.toml；Windows 上 .exe 自动互补
args = ["--port", "21200"]
cwd = "backend"               # 可选；缺省 = console.toml 所在目录
health = "http://127.0.0.1:21200/"   # 或 tcp://127.0.0.1:21200
required = true               # 核心链：裸 start 会启动它，并作为引导页「必须就绪」门槛
start_timeout_ms = 30_000
stop_timeout_ms = 5_000

[catalog.host]
program = "bin/webapp-host.exe"
args = ["--config", "{config_path}"]   # 占位符：{config_path}/{data_dir}/{state_dir}/{log_dir}
health = "http://127.0.0.1:21210/"
resident = true               # 常驻控制台：不进服务列表、不参与「停止全部」
reload_on_profile = true

[[services]]
id = "backend"
name = "我的后端"
template = "mybackend"

[[services]]
id = "host"
name = "Web 宿主"
template = "host"
depends_on = ["backend"]      # 宿主必须（直接或传递）依赖整条链：引导页放行时后端已就绪

[[hooks]]                     # 见 §7；按声明顺序执行
id = "init-config"
name = "生成后端配置"
stage = "pre_start"
program = "bin/my-init"
args = ["init"]
required = true
timeout_ms = 60_000

[host]
listen = "127.0.0.1:21210"
api_prefixes = ["/api"]       # 未命中反代的 /api/* → 404（不回落 SPA）

[host.upstreams]
backend = "http://127.0.0.1:21200"

[[host.static]]               # 任意多个；最长前缀命中；spa=true 时未知路径回落 index.html
mount = "/"
dir = "web/admin"
spa = true

[[host.proxy]]                # 任意多条；按声明顺序首个命中生效
mount = "/api/backend"        # prefix（缺省）
upstream = "backend"
strip = "/api/backend"        # 剥前缀（必须是 mount 的边界前缀）
add_prefix = ""               # 剥完补回（缺省空）

[[host.proxy]]
match = "exact"               # 精确路径（必须写 target）
mount = "/api/login"
upstream = "backend"
target = "/api/v1/user/login"

[[web_entries]]               # 外壳页导航；恰有一个 default = true
id = "main"
title = "管理台"
url = "/"                     # 相对路径（以 [host].listen 补全）或绝对 http(s) URL
service = "host"              # 可选：该入口依赖的服务（面板显示用）
default = true

[profile.remote]              # 可选：切远端
skip = ["backend"]
[profile.remote.upstreams]
backend = "http://10.0.0.1:21200"

[vars.mybackend]              # 对 core 不透明；原样进钩子上下文（hook-context.json 的 vars）
port = 21200
```

校验规则（`core/src/lib.rs:validate_config`）：服务 id 唯一、依赖存在且无环、`program` 非空、
health 形式合法、profile 引用的服务/上游存在、`web_entries` 恰一个 default、
`[[host.static]]` mount 不重复、`[[host.proxy]]` 的 upstream 必须已定义、exact 必须有 target 且不能带
strip/add_prefix、mount 不能以 `/` 结尾（根 `/` 除外）、不能占用 `/__`；
`[app].first_run/admin_password/seed_required` 已移除（加载会报迁移错误）。

---

## 6. `adapter.toml` 参考（打包清单）

路径写法：`<根>:<相对路径>`。根 = `repo`（本仓）/ `workspace`（多仓工作区根，缺省由 git 公共目录定位）/
`[roots]` 里声明并在需要时用环境变量覆盖的名字。裸相对路径 = 相对工作区根。

```toml
id = "simv2-demo"                 # 必须 = 目录名
title = "simulator-v2 + HMI 演示"  # 人读标题（buildinfo）
variant = "simv2-lua-io"          # 档位：zip 名与 dist 目录名的一部分（[a-z0-9._-]）
package_dir = "simv2-demo"        # 解压后的顶层目录（单段名字）
root_exe = "simv2-desktop"        # 包根唯一可执行（壳）的文件名，不含扩展名；按包可改名
exe_icon = "repo:adapters/simv2-demo/icon.ico"   # 可选：Windows 壳 exe 的文件图标（§9.2）
console_toml = "adapters/simv2-demo/console.toml"
repos = ["simulator-v2", "hmi-studio-v2"]        # buildinfo 记录这些仓的 commit

[roots]                           # 载荷/二进制的命名根；env = 可用环境变量覆盖
sim = { path = "simulator-v2", env = "SIMULATOR_REPO" }
demo = { path = "simulator-v2/demo-output/simulator-demo-windows-lua-io", env = "SIMV2_DEMO_DIR" }

[[binaries]]                      # 进 bin/ 的可执行
name = "simulator"                # 包内文件名（bin/<name><.exe>）
env = "SIMULATOR_BIN"             # 可选：输入路径的覆盖环境变量
optional = true                   # 可选：缺输入→不打包（对应载荷/门禁跳过）
linux = "simulator-v2/target/release/simulator"                                  # 输入路径（linux）
windows = "simulator-v2/target/x86_64-pc-windows-msvc/release/simulator.exe"     # 输入路径（windows）
# 两个平台都不写 = 由 build.sh 产出（此时必须有 build.sh）
fresh = "simulator-v2/crates"     # 新鲜度对照：exe 不得早于该目录（git 跟踪文件）最新改动
markers = ["iec104Client"]        # 必须出现在 exe 字节里的源码字面量（抓错档位/过期产物）

[[payload]]                       # 载荷（目录以 / 结尾；src 与 dst 同为目录或同为文件）
src = "demo:web/hmi/"
dst = "web/hmi/"
# replace = { "127.0.0.1:28080" = "127.0.0.1:21050" }   # 可选：单文件字面替换（命中 0 次即失败）
# requires = "simulator"          # 可选：该可执行没进包则跳过本载荷
# platforms = ["windows"]         # 可选：限定平台（缺省两个平台都要）

[[secrets]]                       # 可选：console.toml 占位符注入（未设环境变量 → 删除该行）
placeholder = "__DEMO_TOKEN__"
env = "DEMO_TOKEN"

[simulator]                       # 可选：包内随带 simulator 时的静态门禁
bin = "simulator"
plant = "simulator/plant.yaml"
features = "rest,lua,lua-io-serial"   # 声明编译面；打包期核对 plant 所需 ⊆ 声明
```

`dst` 约束：包内相对路径、不允许 `..`、不允许落在 `bin/` 或与 `root_exe` 同名。

### 6.4 `build.sh` 契约

由 `build-package.sh` 在「有二进制没有输入路径」时调用（无参数，环境变量传参）：

| 变量 | 含义 |
|---|---|
| `PLATFORM` | `linux` / `windows` |
| `EXT` | 目标平台扩展名（linux 为空串；用 `${EXT+set}` 判断是否注入，别用 `-z`） |
| `STAGE` | 暂存目录；产物放 `$STAGE/bin/<name>$EXT` |
| `ROOT` / `WORKSPACE` / `JOBS` | 本仓根 / 工作区根 / 并行度 |
| `ADAPTER_*` | 清单字段（`ADAPTER_ID`/`ADAPTER_SIM_FEATURES`/`ADAPTER_ROOT_<根名大写>`…） |

参考：`adapters/rsiot/build.sh`（`go build` 出 `rsiot-init`）、`adapters/simv2-demo/build.sh`
（`cargo xwin/build --locked` 出 `simulator` + `demo-host`，编译产物落 `$STAGE/cargo`，不写别人的 `target/`）。

### 6.5 `verify.sh` 契约

在载荷落位之后、通用门禁之前调用。环境：`PKG`（包目录）、`STAGE`（可向 `$STAGE/buildinfo.txt`
追加说明行）、`PLATFORM/EXT/ROOT/WORKSPACE/ADAPTER_*`。非零退出 = 拒绝交付。
适合放「这个系统专属」的静态检查：例如 simv2 的 `verify.sh` 核对 `console.toml` 里
demo-host 的 `--bind`/`--sim`、各 `health`、`[host.upstreams]` 是否同一组端口。

---

## 7. 钩子与「数据初始化程序」怎么写（以 rsiot-init 为范式）

### 7.1 契约（`core/src/hooks.rs`）

- 阶段：`pre_start` / `post_start` / `pre_stop` / `post_stop`，同阶段按**声明顺序**执行；
  start/stop（CLI、壳、面板、`rsiotctl hook <id>`）都会走同一套实现。
- 输入：
  - 环境变量：`DESKTOP_CONFIG_PATH`、`DESKTOP_DATA_DIR`（无数据目录时为空）、`DESKTOP_STATE_DIR`、
    `DESKTOP_LOG_DIR`、`DESKTOP_PROFILE`、`DESKTOP_HOST_BASE`（`http://<[host].listen>`）、
    `DESKTOP_HOOK_ID`、`DESKTOP_HOOK_STAGE`、`DESKTOP_CONTEXT_FILE`；
    另加 `[[hooks]].env`（值支持 `{data_dir}/{config_path}/{state_dir}/{log_dir}` 占位符）。
  - 上下文文件 `<state_dir>/hook-context.json`（0600）：`config_path`、`data_dir`、`state_dir`、
    `log_dir`、`profile`、`host_base`、`upstreams`（**含 profile 覆盖后的生效上游**）、`vars`。
    适配包自己的参数放 `[vars.<name>]`，**core 不解释**。
  - stdin 为 null。
- 输出：stdout/stderr **逐行**写入 `<log_dir>/hooks/<id>.log`，并作为进度行
  （`hook:<id>`）出现在 `rsiotctl start` 输出与面板「服务」抽屉里。行内容直接给用户看——写人话。
- 失败：退出码非 0 / 超时 / 启动失败。`required`（缺省 `true`）失败 → 阻断（pre_start 不启动任何服务；
  post_start 返回错误但已启动的服务保持运行）；`required = false` → 只告警继续。
- 超时：`timeout_ms`（缺省 60000），超时杀**进程树**（Windows `taskkill /T`，Unix 进程组）。

### 7.2 写一个初始化程序（模式）

以 `adapters/rsiot/rsiot-init`（Go、仅标准库、单二进制）为例，它有三个子命令，全部幂等：

| 子命令 | 何时跑 | 做什么 | 关键点 |
|---|---|---|---|
| `init` | `pre_start` | 读 `hook-context.json` 的 `vars.rsiot`，生成 `<data_dir>/rs-iot.toml`（JWT 强随机、loopback、lux/log/mqtt 段） | 已存在则不覆盖（除非显式要求）；口令模式：`vars` 里配了固定口令就不写 `credentials.json`，否则生成随机口令 + `credentials.json`（0600） |
| `secure-admin` | `post_start`（`required = false`） | 核心就绪后把管理员口令设成 `vars` 的固定值 / 轮换随机口令 | 只对本机回环核心做；远端 profile 跳过并退出 0 |
| `seed` | `post_start`（`required = true`） | 读 `seed/<name>/manifest.json`，经 HTTP 把模型/设备/实例/画面灌进核心 | **只补缺不覆盖**（幂等，可重跑）；每类对象打一行进度；失败退出非 0 让 start 收尾失败 |

写自己的初始化程序时，照这个骨架：

1. **定位输入**：优先读 `DESKTOP_CONTEXT_FILE`（JSON），不要自己拼路径；`data_dir` 可能为空
   （适配包没声明数据目录时）。
2. **只做幂等动作**：文件存在且内容等价 → 跳过并打印「已就绪」；灌数据 → 先查后建、只补缺。
3. **不写秘密到日志**：口令/token 只进文件（0600）或内存；stdout 是给人看的进度，会被写进日志与面板。
4. **进度行要短**：「模型 7 新建 / 0 已有」这种粒度；一行一件事。
5. **失败要可诊断**：非 0 退出 + stderr 写清「缺什么/连不上谁/期望什么」；`required` 会让它阻断启动。
6. **别假设 CWD**：用 env/上下文里的绝对路径（或按 `DESKTOP_CONFIG_PATH` 的目录解析）。
7. **语言随意**：Go/Python/Node/Shell 都行；Windows 交付包要么静态单文件（如 Go `CGO_ENABLED=0`），
   要么确保目标机有解释器。构建由 `build.sh` 完成，产物放 `$STAGE/bin/`。

最小 Python 钩子示例（`my-init`）：

```python
#!/usr/bin/env python3
import json, os, pathlib, sys

ctx = json.loads(pathlib.Path(os.environ["DESKTOP_CONTEXT_FILE"]).read_text())
data_dir = pathlib.Path(ctx["data_dir"] or pathlib.Path(ctx["config_path"]).parent / "data")
cfg = data_dir / "backend.toml"
if cfg.exists():
    print(f"配置已存在：{cfg.name}（跳过）")
    sys.exit(0)
cfg.parent.mkdir(parents=True, exist_ok=True)
cfg.write_text('# generated\nport = %d\n' % int(ctx["vars"].get("backend", {}).get("port", 21200)))
print(f"已生成 {cfg}")
```

Go 打包要点（与 rsiot-init 一致）：`CGO_ENABLED=0 GOOS=<linux|windows> GOARCH=amd64 go build -trimpath -o "$STAGE/bin/my-init$EXT" .`。

### 7.3 测试钩子

- 单跑一个钩子：`bin/rsiotctl --config console.toml hook <id>`（取编排锁，失败非 0）。
- 真栈 e2e：`core/tests/rsiot_stack.rs`、`core/tests/seed_provision.rs` 是**门控测试**——
  设 `RSIOT_DESKTOP_STACK_RSIOT` / `RSIOT_DESKTOP_STACK_HOST` / `RSIOT_DESKTOP_STACK_INIT`
  （可选 `..._SIM`、端口 `..._PORT_CORE/HOST/SIM`）才会真跑：起临时栈 → 断言钩子生成配置、
  口令就位、种子灌入（7 模型/7 设备/3 实例/9 画面）→ 停止无孤儿。照着它为你的系统写一份。

---

## 8. 打包、门禁与冒烟

### 8.1 命令

```bash
# 解包目录（Linux，可直接运行；不带 --zip 时落在 <out>/<package_dir>/）
packaging/build-package.sh --adapter <id> --platform linux --out /tmp/pkg
# Windows 交付物（zip 内顶层目录 = <package_dir>；产物 4 件：zip / ZIP.sha256 / buildinfo.txt / package-manifest.txt）
packaging/build-package.sh --adapter <id> --platform windows --zip --out dist/<日期>-<commit>-<variant>
# 交付门禁（build-package 组装后自动跑一次；也可对已解包目录手动跑）
HOST_CTL=target/release/rsiotctl packaging/verify-package-shape.sh --platform windows \
  --manifest adapters/<id>/adapter.toml <包目录>
# 门禁自测（对包副本制造 15–16 类缺陷，断言门禁都拒绝；改了门禁就跑）
packaging/tests/shape_gate_selftest.sh --adapter <id> --platform windows <包目录>
# Linux 运行冒烟（doctor→启动→适配包探针→面板停止全部/再启动→全停→无残留）
packaging/smoke-package.sh --adapter <id> <解包的 Linux 包目录>
# 清单解析器单测
python3 -m unittest discover -s packaging/tests -p 'test_*.py'
```

环境变量：`RSIOT_WORKSPACE`（工作区根；worktree 下会自动定位主检出）、`JOBS`（缺省 2）、
`SHELL_BIN`（外部壳；不设时 Windows 包**每次现建**壳）、`WINDOWS_TARGET`、清单里各二进制的覆盖变量
（如 `RSIOT_BIN`/`SIMULATOR_BIN`/`SIMV2_DEMO_DIR`）、`[[secrets]]` 的注入变量。

### 8.2 交付门禁（`verify-package-shape.sh`）检查什么

1. **平台格式**：包根壳与 `bin/` 下每个文件都是目标平台可执行（PE32/ELF）；
2. **新鲜度**：可执行不能早于其源码（git 跟踪文件）的最新改动——拷贝一律 `cp -p` 保留 mtime
   （普通 `cp` 会把时间刷成拷贝时刻，门禁就形同虚设，2026-12-30 修复并加了自测）；生成物
   （如 `src-tauri/gen/`）不算源码；
3. **源码绑定**：清单 `markers` 里的字面量必须出现在 exe；`shell/` 资产与源码逐文件相等；
4. **形状**：包根只留一个可执行（壳），`bin/` 之外不许有可执行；`console.toml`、`portable.marker`、载荷齐全；
5. **配置可加载**：用**当前源码编的本机版 `rsiotctl`** 加载包内 `console.toml`（交叉打包时唯一能在
   打包期发现「新配置 + 旧内核」不匹配的手段）；
6. **exe 图标**：适配包声明 `exe_icon` 时，`packaging/pe-icon.py` 只读解析 PE 资源，核对内嵌图标 == 声明的 `.ico`。

### 8.3 `smoke.sh` 探针契约

`smoke-package.sh` 注入 `SMOKE_LIB`（`packaging/smoke-lib.sh`）、`BASE_URL`（`http://<[host].listen>`）、
`PKG`；探针里 source 它即可用：

```bash
source "${SMOKE_LIB:?}"
http GET /hmi/                       # 期望状态码缺省 200；还有 POST 与 JSON body、额外 curl 参数
body_has '/hmi/assets/'              # 上一次响应体包含
header_has 'set-cookie: token='      # 上一次响应头包含
http POST /api/gw/login 200 '{"user_id":"admin","pass":"admin"}'
TOKEN="$(json_get 'd["token"]')"     # 从上一次响应体取值（d = 解析后的 JSON）
sse '/api/v1/values/stream?interval=200' 3 6   # 3 秒内至少 6 个 data 帧（验证宿主不缓冲）
check "可执行存在" test -x "$PKG/bin/rsiotctl"
```

断言只累计、不中断；退出时打印「探针：N 通过 / M 失败」并以失败数决定退出码。探针与平台无关：
Windows 真机按同一份 `smoke.sh` 的清单逐条验。

### 8.4 交付物与 dist 约定（工作区级）

`dist/<仓库>/<日期>-<commit>-<档位>/`，含 zip、`ZIP.sha256`、`buildinfo.txt`（每个文件 sha256 + 来源 commit +
构建命令 + 输入路径）、`package-manifest.txt`（包内逐文件 sha256）。**发布即删旧**：同档位新版本发布后
删除旧目录；`buildinfo.txt` 必须能回答「这些字节是谁、用什么命令、从哪个 commit 编的」。

---

## 9. 图标与品牌

### 9.1 窗口 / 托盘图标（运行期）

`[app].icon = "shell/icon.ico"`（PNG/ICO，相对 console.toml）：壳启动时加载，用于主窗口与托盘；
加载失败回落壳内嵌图标。每个包可以不同（simv2-demo 用自己的青绿脉冲图标）。

### 9.2 壳 exe 的文件图标（资源管理器/任务栏静态图标）

`adapter.toml` 的 `exe_icon = "<根>:<path>.ico"`（可选，仅 Windows 生效）：

- 打包时 `build-package.sh` 会**现建**壳，并给 `build-tauri-windows.sh` 传 `SHELL_ICON`；
  后者用 `TAURI_CONFIG` 覆盖 `bundle.icon`，`tauri-build` 取其中第一个 `.ico` 交给 `tauri-winres`
  嵌入 exe 资源（`tauri-build/src/lib.rs:808-826`；环境变量变化会让 build script 重跑）。
- 门禁用 `packaging/pe-icon.py` 只读核对「exe 内嵌图标 == 声明的 .ico」（多尺寸逐张比对 sha256）。
- Linux ELF 没有图标资源，该项只在 Windows 包生效。
- 没有现成图标时，可用 `adapters/simv2-demo/gen-icon.mjs` 的思路（Playwright/Chromium 画 canvas →
  六档 PNG → ICO）；它生成的就是 simv2-demo 的图标。
- 注意：基座默认图标（`src-tauri/icons/icon.ico`）与 simulator-v2 桌面控制台图标是**同一份**——
  想区分包，就给其中一个包配自己的 `exe_icon`。

### 9.3 根 exe 改名

`adapter.toml` 的 `root_exe` 就是包根壳的文件名（如 `simv2-desktop` → `simv2-desktop.exe`）。
壳按自身所在目录找 `console.toml`，改名无副作用；同一个壳源码可服务多个包而互相区分。

### 9.4 冷启动引导页（splash）

双击壳后、后台服务还没就绪时显示的页面就是**引导页**（`webapp-host/assets/shell/bootstrap.*`，
Tauri 按 `frontendDist` 编译期内嵌进壳 exe）。它不是装饰：宿主本身要被它拉起来，冷启动必须
有一页不依赖宿主的界面。就绪后由 Rust `enter_shell` 导航到外壳页（§10 之外的 `/__shell`）。

引导页显示什么（数据全部来自壳内 IPC `snapshot` / `services_status` / `task_state_cmd`，
与 `rsiotctl` 同一内核，2026-12-30 版）：

| 元素 | 来源 |
|---|---|
| 标题 + logo | `[app].title`；logo 取**包内** `shell/icon.ico`（相对加载，无则隐藏）——把图标放 `shell/` 载荷里即可换 |
| 服务清单逐项点亮 | `services_status`：每个 `required=true` 服务一行，`starting`（蓝点脉冲）→ `ready`（绿点）→ `failed`（红点），行尾显示该服务**最近一条日志**（`log_tail`） |
| 真百分比进度条 | 就绪数 / 必需数（`required=false` 的可选服务不进清单，也不作为放行门槛） |
| 步骤文字 | 编排任务实时消息（如 `hook:rsiot-seed ninescreen：模型 7 新建…`——钩子进度行会原样上屏） |
| 失败与重试 | 任务失败显示原因 + 「启动服务」按钮；`auto_start = false` 且后端未全绿时同样停在引导页等手点 |

定制空间（全部是 console.toml 配置，改完重启壳即生效）：

```toml
[shell.splash]
accent = "#16a394"       # 品牌主色：进度条、就绪点、按钮（CSS 颜色值）
background = "#0f141a"   # 可选：整页背景（CSS background 简写，支持渐变）
```

- 缺省 = 内置深色主题（蓝 `#3b82f6`）；非法值被浏览器忽略、回落内置——配置写错不会白屏。
- 引导页**结构是共享的**（同一个壳二进制）：每个包不同的只有上面这些值 + `[app].title`
  + 可选 `shell/icon.ico`。要更深的定制（版式变体、启动插画动画）属于改基座资产
  （`bootstrap.*` 三件套 + 重编壳），引导页的状态机（start/轮询/代际/有界重试）是
  2026-12-29 实测修正过的，动视觉别动它——e2e 护栏：`webapp-host/tests/e2e/bootstrap.mjs`。
- 就绪门槛的已知坑（2026-12-29 复盘）：判定 = **全部必需服务健康**，不是只看宿主——
  「host 活着、核心已死」的半存活态必须被拦在引导页补起，否则进页面 502。

---

## 10. 多包并存（同机同时运行）

- 应用标识 = `net.iotgit.<[app].id>`（壳在 app 构建前用 `Context::config_mut().identifier` 改写；
  `core/src/paths.rs::runtime_app_identifier`）。它同时决定：**单实例互斥量**（第二个同包实例只聚焦本包窗口）、
  **WebView2 用户数据目录**（`%LOCALAPPDATA%\<identifier>`）、**窗口状态文件**（`%APPDATA%\<identifier>`）。
- `[app].id` 缺省时保留 `tauri.conf.json` 的编译期标识；`rsiot-desktop` 的派生值与默认值逐字相同（旧包身份不变）。
- 端口、`state_dir`、`data/`、编排锁本来就按包隔离；规划新包时给一组不重叠的端口即可（本仓两个包：
  rsiot 21000/21001/21010/21030（+从站 25020/24840/24104）；simv2 21040/21050/21060）。
- `cargo test -p webapp-host --test adapter_configs` 锁定：各适配包 `[app].id` 派生出的 Tauri 标识互不相同。

---

## 11. Agent 接入（MCP / REST）

适配包的系统若有 MCP（如 rs-iot 的 feature `mcp`，92 个工具，stdio `bin\rs-iot.exe mcp`）：
- 客户端（workbuddy/豆包/Claude Desktop…）配置 command + `RSIOT_BASE` + `RSIOT_ACCESS_KEY`
  （或 `RSIOT_JWT`）；便携包端口与缺省不同，**env 必须显式给**。
- 用 `rsiot-init agent` 这类钩子做 provision：设演示 accesskey（幂等：用 `X-Access-Key` 探一个
  受保护只读端点，200 即跳过）+ 写 `data/agent-access.json`（0600，机器可读的凭据与命令）。
- 风险分级：工具描述声明 "requires approval"（Write）由客户端审批；高危写可
  `RSIOT_MCP_DENY_CRITICAL_WRITES=1` 硬拦。

没有 MCP 的系统（simulator、多数 Web 服务）：REST 即 Agent 面——在 `smoke.sh` 里把
「登录 → 增删改查 → 删除」各探一条，包内写一页 REST 对照（参见 `adapters/rsiot/AGENT.md` §2）。

已知缺口（记录，未排期）：rs-iot MCP 目前只有 stdio 传输；远程 SaaS Agent 免本地进程需
streamable HTTP 传输——属于 rs-iot 仓库的 feature 开发（要编译），便携包侧无法仅用配置解决。

## 12. 常见坑

| 现象 | 原因 | 处理 |
|---|---|---|
| 打包后运行提示配置字段不认 | 包内 `console.toml` 用了新键，而壳/内核是旧的 | 门禁第 5 项会拒绝；重编壳与 `bin/rsiotctl`（`build-package.sh` 每次现建 Windows 壳） |
| 改了 Rust 却发出旧字节 | 复用过期产物；普通 `cp` 刷掉 mtime 让「新鲜度」失效 | 门禁已用 `cp -p` + git 源码基准；别手工搬 `target/` 里的 exe |
| 面板「停止全部」后页面变僵尸 | 把宿主（`webapp-host`）配成了非常驻 | 宿主必须 `resident = true`；全停走面板/托盘「完全退出」或 `rsiotctl stop` |
| 引导页一直不放行 | 某 `required = true` 服务不健康 | `rsiotctl status --json` 看 health；`required = false` 的可选服务用 `start <id>` 手动拉起 |
| 进入外壳后接口 502 | 宿主比后端先就绪 | 宿主 `depends_on` 必须覆盖整条链（直接或传递）；后端必须有 `health` |
| 采集/演示数据在核心启动瞬间失败 | 数据源晚于核心启动 | `depends_on`：数据源（如 simulator）→ 核心 → 宿主；post_start 钩子里的灌数据也要等核心健康 |
| 改端口后 502 / 永不就绪 | console.toml 里端口写了多处 | 用系统的 `verify.sh` 做一致性门禁（参见 simv2 的端口检查） |
| 包内 simulator 报 `feature not compiled in` | 二进制裁剪档不含 plant 需要的协议 | 清单 `[simulator].features` 如实声明；`check-sim-features.py` 在打包期核对 |
| 前端 WebSocket 连不上 | 宿主不代理 WebSocket | 用 SSE，或把 WS 服务放在宿主之外直连（记录为已知约束） |
| 两个包互相顶掉/只能开一个 | `[app].id` 相同或缺失 → 同一 Tauri 标识 | 每个适配包显式 `[app].id`，且互不相同（契约测试会拦） |
| 资源管理器里两个包图标一样 | 没配 `exe_icon`，都用了基座图标 | 给其中一个（或各自）配 `exe_icon`，并保证 `.ico` 与基座那份不同 |
| 钩子失败但启动继续了 | `required = false` | 要阻断就设 `required = true`（缺省即 true） |
| `rsiotctl stop` 报「另一个编排器正在运行」 | 面板的启动/停止是异步的，服务健康 ≠ 操作结束（post_start 钩子还在跑） | 等锁文件消失（`<state_dir>/orchestrator.lock`），或用 `rsiotctl status` 轮询；冒烟脚本已有 `wait_lock_free` 实现 |
| 控制台里出现 `rsiot-desktop` 旧名 | crate/二进制名尚未改（P5 可选项） | 不影响功能；改名见设计文档 §11 P5 |

---

## 13. 参考实现索引

- `adapters/rsiot/adapter.toml`：有钩子、有 Go 初始化程序、有 secrets、有 simulator 门禁的完整清单。
- `adapters/rsiot/build.sh`：Go 交叉构建（`CGO_ENABLED=0`）示例。
- `adapters/rsiot/verify.sh`：专属门禁 + 向 buildinfo 追加说明的示例。
- `adapters/rsiot/smoke.sh`：登录/鉴权/九屏/仿真器/SSE 的运行探针示例。
- `adapters/rsiot/rsiot-init/`：`init` / `secure-admin` / `seed` 三个子命令与单测（Go）。
- `adapters/simv2-demo/`：无钩子、后端自带统一入口、`exe_icon`、`root_exe` 改名、载荷端口改写的示例。
- `packaging/tests/shape_gate_selftest.sh`：门禁自测（新增门禁规则时照它加用例）。
- `packaging/tests/test_adapter.py` / `test_pe_icon.py`：清单解析与 PE 图标解析的单元测试。
- `adapters/rsiot/AGENT.md`：Agent 接入指南（MCP 配置 JSON、92 工具三档表、REST 对照、凭据文件）——打包时随包分发。
- 内核/宿主行为与设计：`docs/2026-12-29-generic-desktop-base-design.md`、`docs/plans/2026-12-29-generic-desktop-base.md`。
