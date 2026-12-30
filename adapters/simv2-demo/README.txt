simulator-v2 + HMI 演示包（Windows x64）
========================================

这是什么
--------
工业协议仿真器 simulator-v2 + 组态 HMI（hmi-studio-v2）的演示包。它和「rs-iot 演示包」用的是同一套
桌面基座 rsiot-desktop（壳 / 命令行编排 rsiotctl / 单口 Web 宿主 webapp-host 是同一个二进制），
两个包的差别只在 console.toml 与随包载荷。
- 两个因果演示画面：净水工艺 plant-demo、光伏光储 solar-pv。
- 仿真器已编入 Lua 客户端通讯（ctx.io：TCP/UDP/串口），默认关闭；在 simulator\plant.yaml 的
  lua.io.enable 打开后，scripts\*.lua 可用 ctx.io 发起客户端通讯（用法见 demo-agent-guide.md）。
- 仅用于演示：没有真实认证、没有持久化数据库、没有 AI 助手服务。画面/场景由演示后端放在内存里，
  改动在重启演示后端后恢复。

一键运行
--------
1. 解压本目录到任意位置（无需管理员权限；路径建议不要含中文，避免个别 WebView2 场景问题）。
2. 双击 simv2-desktop.exe：壳按依赖顺序拉起 协议仿真器 → 演示后端 → Web 宿主，就绪后直接打开 HMI 画面；
   顶栏可切换「Simulator 控制台」。
3. HMI 演示登录：用户名任意、口令任意非空。
4. 也可以只用命令行（在包根开一个 cmd：Shift+右键包根目录 →「在此处打开终端」）：
       bin\rsiotctl doctor        检查配置/程序/端口/可写性
       bin\rsiotctl start         启动（仿真器 → 演示后端 → Web 宿主）
       bin\rsiotctl status        查看三个服务的状态
       bin\rsiotctl stop          停止全部（含 Web 宿主）

停止与退出（三个动作，语义不同）
--------------------------------
- 面板「服务」抽屉的「停止全部」：只停**后台进程**（协议仿真器、演示后端）。Web 宿主是常驻控制台，
  不在列表里、也不会被停——页面始终活着，停完可直接再点「启动演示」。面板右上角 × 或 Esc 关闭面板。
- 面板「完全退出」 / 托盘右键「完全退出」：停止全部后台服务（含 Web 宿主）并关闭桌面程序。
- 关闭窗口（×）：**最小化到系统托盘**，后台继续运行（console.toml 的 close_behavior = "tray"）。
  托盘左键：切换窗口显示/隐藏；再次双击 simv2-desktop.exe 也会把窗口拉回。
  - 想让 × 直接全停并退出：console.toml 的 close_behavior 改成 "stop"。
  - 想让 × 直接退出、服务留在后台（无托盘）：改成 "keep"。
- 命令行 bin\rsiotctl stop：停全部后台服务（含 Web 宿主），壳窗口不关。

系统要求
--------
- Windows 10/11 x64
- Microsoft Edge WebView2 Runtime（Win11 自带；Win10 若无请安装 Evergreen Runtime）
- 本包仅依赖系统 DLL

目录说明（包根只有一个可执行文件：壳）
--------------------------------------
simv2-desktop.exe      桌面壳（单窗口：顶栏切换 + iframe + 服务抽屉）——包根唯一的 exe
                       （与 rs-iot 演示包同一份壳源码；本包改名并嵌入自己的文件图标，任务栏/资源管理器可区分）
bin/                   所有可执行文件都在这里
  rsiotctl.exe         命令行编排（status/start/stop/snapshot/doctor…）
  webapp-host.exe      单口同源 Web 宿主（:21040）——常驻控制台
  demo-host.exe        演示后端（:21060）：统一入口 + HMI 演示 API + 演示登录
  simulator.exe        协议仿真器（REST :21050）
simulator/             仿真器自己的配置（工作目录）
  plant.yaml           演示模型：两台因果设备（净水工艺 / 光伏光储）
  scripts/*.lua        两台设备的 Lua 因果脚本
web/hmi/               HMI 前端静态产物（替换该目录即可更新页面，不需要重新编译）
seed/screens/          演示画面数据（demo-host 启动时读入）
shell/                 壳的同源外壳页、启动引导页、窗口图标
console.toml           唯一编排配置（服务目录 + 宿主路由 + 导航入口 + 窗口与顶栏文案）
demo-agent-guide.md    二次开发指南（plant / Lua / seed / 演示 API 的用法与边界；按原演示包写成）
AGENTS.md              本包与原演示包的差异对照 + 可改/不可改的边界（Agent 与开发者都先读它）
logs/                  后台服务日志

端口（可在 console.toml 改）
--------------------------
21050 simulator REST    21060 demo-host    21040 webapp-host（浏览器入口 http://127.0.0.1:21040/）
改仿真器端口要同步四处：simulator\plant.yaml 的 rest.bind、console.toml 里 [catalog.simulator] 的
health、[catalog.demohost] 的 --sim、以及 demo-host 自己的 --bind 与上游（见 AGENTS.md）。
与 rs-iot 演示包的端口互不重叠，两个包可以同时运行。

常见问题
--------
- 双击 exe 闪退：先在 cmd 里运行 bin\rsiotctl doctor 看输出；多半是 WebView2 Runtime 缺失或端口被占。
- 点 × 后窗口不见了：它最小化到托盘了（右下角托盘图标：左键显示/隐藏，右键「完全退出」）。
  不想要托盘、希望 × 直接全停退出：console.toml 改 close_behavior = "stop" 后重开。
- HMI 打不开或接口 502：bin\rsiotctl status 看 simulator 与 demohost 是否 healthy。
- 改了 seed 里的画面想生效：bin\rsiotctl stop demohost 后 bin\rsiotctl start demohost（演示后端重启时重新读入）。

buildinfo.txt 记录了每个文件的 sha256 与来源 commit（交付字节 = 测过字节）。
