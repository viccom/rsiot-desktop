# simulator-v2 + HMI 演示包 —— Agent 指南

本包由 **rsiot-desktop 通用桌面基座**打包：桌面壳是 `simv2-desktop.exe`（与 rs-iot 演示包同一份
壳源码，本包改名并在构建期嵌入自己的文件图标 `icon.ico`），命令行编排是
`bin\rsiotctl.exe`（Linux 包为 `bin/rsiotctl`），单口 Web 宿主是 `bin/webapp-host.exe`。

领域知识（`plant.yaml`、`scripts/*.lua`、`seed/`、演示 API 的用法与能做/不能做的边界）在
**`demo-agent-guide.md`**。那份指南按**原演示包**（自带 desktop-console / consolectl）写成；
下面这些在本包里已经不同，**冲突时以本文件为准**。

## 1. 与原演示包的差异（逐条对照）

| 原演示包（demo-agent-guide.md 里的写法） | 本包 |
|---|---|
| 双击 `desktop-console.exe` | 双击 `simv2-desktop.exe` |
| `./bin/consolectl start \| stop \| status \| snapshot` | `bin\rsiotctl.exe status \| start \| stop \| snapshot \| doctor` |
| 统一入口 `http://127.0.0.1:18080`（demo-host 直连） | `http://127.0.0.1:21040`（webapp-host → demo-host；**URL 路径完全不变**） |
| 仿真器直连 `http://127.0.0.1:28080` | `http://127.0.0.1:21050`；demo-host 自身监听 `127.0.0.1:21060` |
| 演示包输出目录 `simulator-demo-windows-lua-io/` | 解压后的 `simv2-demo/` |
| 仿真器配置在包根（`plant.yaml`、`scripts/`） | 在 `simulator/`（`simulator\plant.yaml`、`simulator\scripts\*.lua`） |
| 包根 `README.txt`、`run.cmd`、`run.sh` | `README.txt`；不再带 `run.cmd` / `run.sh`（要无界面运行用 `bin\rsiotctl start`） |

指南里所有 `B=http://127.0.0.1:18080` 的示例，在本包改成 `B=http://127.0.0.1:21040` 即可照抄。

## 2. 本包的编排（`console.toml`）

三个服务，启动顺序 = 仿真器 → 演示后端 → Web 宿主（后者依赖前者；全部健康后引导页才放进外壳页）：

| 服务 id | 程序 | 端口 | 说明 |
|---|---|---|---|
| `simulator` | `bin/simulator run plant.yaml`（cwd = `simulator/`） | 21050 | 仿真内核 + REST + SSE |
| `demohost` | `bin/demo-host --bind … --sim … --hmi-dir web/hmi --seed-dir seed` | 21060 | 统一入口 + HMI 演示 API + 演示登录 |
| `host` | `bin/webapp-host --config console.toml`（`resident = true`） | 21040 | 浏览器唯一入口；「停止全部」不停它 |

写法与原演示包的 `console.toml` 不同：程序、参数、健康检查写在 `[catalog.<名字>]` 模板里，
`[[services]]` 只写 `id` / `name` / `template` / `depends_on`。宿主路由是声明式的：

```toml
[host]                 # listen = 浏览器入口；upstreams = 命名上游；[[host.proxy]] = 反代规则
listen = "127.0.0.1:21040"
[host.upstreams]
demo = "http://127.0.0.1:21060"
[[host.proxy]]
mount = "/"            # 整站反代到 demo-host
upstream = "demo"
```

窗口标题、图标、尺寸、关窗行为、顶栏开关与文案都在本文件：`[app]` / `[app.window]` / `[shell]` /
`[shell.labels]`。改 `console.toml` 后需重启（`bin\rsiotctl stop` 再 `start`；壳的标题/图标需重开 exe）。

## 3. 改端口要同步的位置

改仿真器 REST 端口（设为 P）：`simulator\plant.yaml` 的 `rest.bind`、`[catalog.simulator].health`、
`[catalog.demohost]` 的 `--sim`。
改演示后端端口（设为 D）：`[catalog.demohost]` 的 `--bind` 与 `health`、`[host.upstreams].demo`。
改浏览器入口端口（设为 H）：`[host].listen`、`[catalog.host].health`；外壳导航里的相对 url 会自动跟着 H 走。

## 4. 可改 / 不可改

- **可改**：`simulator\plant.yaml`、`simulator\scripts\*.lua`、`seed\screens|scenes`、`web\hmi\`
  （整目录替换前端产物）、`console.toml`、`shell\icon.ico`。
- **不要改**：`bin\`、`logs\`、`.simv2-demo-desktop\`（编排状态）、`data\`（如存在）。
- 在共享机上先 `bin\rsiotctl status`，别停掉别人正在用的服务。
- 其余功能边界（不实现历史库、不做完整 61850、Lua 出站通讯需 opt-in 等）以 `demo-agent-guide.md` 为准。
