rsiot-desktop 便携包（Windows x64）
====================================

一键运行
--------
1. 解压本目录到任意位置（无需管理员权限；路径建议不要含中文，避免个别 WebView2 场景问题）。
2. 双击 rsiot-desktop.exe 即可：壳会自动启动后台核心链（rs-iot + webapp-host + 仿真器），
   就绪后自动打开管理台（单窗口内可切 HMI 组态 / 协议仿真台）。
   **登录：admin / admin**（演示形态固定口令，无随机口令、无凭据文件、无首启弹窗）。
3. 也可以只用命令行（在包根开一个 cmd：Shift+右键包根目录 →「在此处打开终端」）：
       bin\rsiotctl doctor        检查配置/程序/端口/钩子程序（演示工程问题看 bin\rsiot-init seed）
       bin\rsiotctl start         启动核心链（rs-iot + webapp-host + 仿真器），核心就绪后自动播种演示工程
       bin\rsiotctl start simulator   仿真器被停掉后单独拉起
       bin\rsiot-init seed        手动（重）播种演示工程：只补缺不覆盖，核心须在运行
       bin\rsiot-init secure-admin    固定/随机管理员口令就位（start 已自动执行；可手动重试）
       bin\rsiotctl profile remote    切到远端核心（跳过本地 rs-iot；远端不播种）
       bin\rsiotctl stop          **彻底退出**：停止全部（含 Web 宿主）
   停止、退出与托盘（三个动作，语义不同）：
   - 壳上「服务」抽屉的「停止全部」：只停**后台进程**（rs-iot 核心、仿真器）。Web 宿主是常驻控制台，
     不在列表里、也不会被停——页面始终活着，停完可直接再点「启动核心链」。面板右上角 × 或 Esc 关闭面板。
   - 面板「完全退出」 / 托盘右键「完全退出」：停止全部后台服务（含 Web 宿主）并关闭桌面程序。
   - 关闭窗口（×）：**最小化到系统托盘**，后台继续运行（console.toml 的 close_behavior = "tray"）。
     托盘左键：切换窗口显示/隐藏；再次双击 rsiot-desktop.exe 也会把窗口拉回。
   - 命令行 bin\rsiotctl stop：停全部后台服务（含 Web 宿主），壳窗口不关。

系统要求
--------
- Windows 10/11 x64
- Microsoft Edge WebView2 Runtime（Win11 自带；Win10 若无请安装 Evergreen Runtime）
- 本包仅依赖系统 DLL（无 WebView2Loader.dll 等随包 DLL）

目录说明（包根只有一个可执行文件：壳）
--------
rsiot-desktop.exe      桌面壳（单窗口：顶栏切换 + iframe + 服务抽屉）——包根唯一的 exe
bin/                   所有可执行文件都在这里（将来新增的托管后台程序也一样）
  rsiotctl.exe         命令行编排（status/start/stop/hooks/hook/profile/catalog/doctor）
  rsiot-init.exe       rs-iot 适配包初始化（init/secure-admin/seed；由 console.toml 的 [[hooks]] 调用）
  webapp-host.exe      单口同源 Web 宿主（:21010，托管三套前端 + 反代）——常驻控制台
  rs-iot.exe           rs-iot 核心（:21000，REST）
  simulator.exe        协议仿真器（REST :21030；从站 Modbus :25020 / OPC UA :24840 / IEC104 :24104）
simulator/             仿真器自己的配置（工作目录）
  plant.demo.yaml      演示模型：九屏行业场景（7 因果设备，覆盖 HMI 9 张画面）
  scripts/*.lua        演示模型的 Lua 因果脚本（plant_demo/pv_model/genset_model/meters_model/vsd_model/packaging_model/wtp）
web/admin|hmi|sim      三套外置前端（改页面无需重编 Rust）
shell/                 壳的同源外壳页 + 启动引导页
seed/ninescreen/       演示工程种子：manifest.json（7 模型/7 设备/3 采集实例）+ screens/（HMI 九屏画面）
console.toml           唯一编排配置（v2：服务 + [[hooks]] + 声明式 host 挂载/反代 + profile + [vars.rsiot]）
data/                  首次运行生成（rs-iot.toml / 凭据；删除后下次启动重新生成）
logs/                  后台服务日志

演示工程（首启自动）
--------------------
首次 start 在核心就绪、管理员口令轮换之后，console.toml 的 post_start 钩子调用
bin\rsiot-init seed，把 seed/ninescreen 灌进核心：7 个设备模型、7 台设备、3 个采集实例
（demo-modbus / demo-opcua / demo-iec104，自动启动并连仿真器从站）、HMI 九屏画面
（行业场景演示分组：plant-demo / solar-pv / genset / energy-meters / pump-vsd /
packaging-line / wtp-overview / wtp-filtration / wtp-highlift）。全部「只补缺不覆盖」：
在管理台/组态里改过的设备、实例、画面不会被种子冲掉；删掉某个对象后重跑 bin\rsiot-init seed 可补回。
播种钩子 required=true：失败会让 start 收尾失败并在引导页显示原因（不会静默进空工程）。
凭据：播种用固定的 admin/admin（[vars.rsiot] admin_password）。若你已在管理台把口令改掉，
手动播种前设 RSIOT_DEMO_PASS=<当前口令>。

端口（可在 console.toml 改）
--------------------------
21000 rs-iot REST    21001 lux    21010 webapp-host    21030 simulator REST
25020 Modbus TCP 从站    24840 OPC UA 从站    24104 IEC 60870-5-104 从站（仿真器；与 seed 实例 endpoint 对应）

常见问题
--------
- 双击 exe 闪退：先在 cmd 里运行 bin\rsiotctl doctor 看输出；多半是 WebView2 Runtime 缺失或端口被占。
- 端口被占：改 console.toml 里对应端口（同时改 [host] 与 [catalog.*] 的 health）。
- 登录口令是什么：**admin / admin**（演示形态固定口令）。data/credentials.json 不再生成，
  也不会弹口令框。`start` 每次都会确保核心 admin 口令等于 admin（上一版包轮换出的随机口令
  若 data/credentials.json 还在，会被自动改回 admin——见 bin\rsiot-init secure-admin）。
- 我改了 admin 口令又想回到 admin：在管理台改回即可；或若核心已是别的口令、你已忘记，
  bin\rsiotctl stop → 删除整个 data/ 目录（清空本机采集配置/实例/点表/告警）→ 下次启动回到 admin/admin。
- 需要更安全的口令（非演示）：把 console.toml 的 `[vars.rsiot] admin_password` 删掉/改成强口令；
  删掉后回落到「随机口令 + credentials.json + 首启弹窗」的安全流程。
- 仿真台打不开：bin\rsiotctl start simulator 或壳上手动启动。
- HMI 九屏没数：bin\rsiotctl status 看 simulator 是否 healthy；bin\rsiot-init seed 看播种报告；
- 「停止全部」后 Web 宿主还在跑（端口 21010 仍监听）：这是设计——它是常驻控制台，停了页面就没了。
  要全部停掉请用面板/托盘的「完全退出」，或 bin\rsiotctl stop。
- 点 × 后窗口不见了：它最小化到托盘了（右下角托盘图标：左键显示/隐藏，右键「完全退出」）。
  不想要托盘、希望 × 直接全停退出：console.toml 改 close_behavior = "stop" 后重开。
  管理台「实例」页看 demo-modbus/demo-opcua/demo-iec104 是否 running。
- 仿真器报「driver xxx is not compiled in: <协议> over tcp (feature <f>) is not compiled in」：
  包内 simulator.exe 的编译面不含该协议从站（裁剪档）。本包 simulator 按 TCP 从站全量编译
  （opcua/modbus/iec104/pmu/s7/eip/melsec/fins/dlms + rest/lua；不含串口系 rtu/101/ppi/dlt645），
  九屏 plant 只需 opcua/modbus/iec104。自己换 plant 后先在包根自检一次（不启服务、只校验 plant 与二进制能力）：
      bin\simulator.exe check simulator\plant.demo.yaml
  换了 plant 又换回裁剪版 simulator 时，这一步会直接报出缺哪个 feature。

Agent 接入（workbuddy / 豆包 / Claude Desktop 等）
------------------------------------------------
本包的 rs-iot 核心自带 MCP server（92 个工具，覆盖设备/实例/模型/标签/告警/历史/Lua/HMI 文档的增删改查）：
- MCP 配置：命令 <包根>\bin\rs-iot.exe mcp，env RSIOT_BASE=http://127.0.0.1:21000 与
  RSIOT_ACCESS_KEY=rsiot-demo-agent-key（首启自动就位；见 data\agent-access.json）。
- 不支持 MCP 的 Agent 走 REST：登录 admin/admin 换 JWT，或恒带 X-Access-Key。
- 详细配置、工具清单与 REST 对照：读包内 AGENT.md。
- simulator 与 HMI 前端没有 MCP，Agent 经宿主同源 REST 操作（同 AGENT.md §2）。

buildinfo.txt 记录了每个文件的 sha256 与来源 commit（交付字节 = 测过字节）。
