rsiot-desktop 便携包（Windows x64）
====================================

一键运行
--------
1. 解压本目录到任意位置（无需管理员权限；路径建议不要含中文，避免个别 WebView2 场景问题）。
2. 双击 rsiot-desktop.exe 即可：壳会自动启动后台核心链（rs-iot + webapp-host），
   就绪后自动打开管理台（单窗口内可切 HMI 组态 / 协议仿真台）。
   首次启动生成 data/rs-iot.toml、data/host.toml、data/credentials.json（0600），
   壳会弹窗展示随机管理员初始口令——请保存，登录管理台后尽快改密并勾选确认（凭据文件会删除）。
3. 也可以只用命令行：双击同目录的 cmd 运行窗口，或开个 cmd 执行：
       rsiotctl doctor        检查配置/程序/端口
       rsiotctl start         启动核心链（不含仿真器）
       rsiotctl start simulator   额外启动协议仿真器
       rsiotctl profile remote    切到远端核心（跳过本地 rs-iot）
       rsiotctl stop          停止全部
   关闭壳窗口默认不停后台服务（keep）；要退出时请点壳上的「停止全部」或 rsiotctl stop。

系统要求
--------
- Windows 10/11 x64
- Microsoft Edge WebView2 Runtime（Win11 自带；Win10 若无请安装 Evergreen Runtime）
- 本包仅依赖系统 DLL（无 WebView2Loader.dll 等随包 DLL）

目录说明
--------
rsiot-desktop.exe      桌面壳（单窗口：顶栏切换 + iframe + 服务抽屉）
webapp-host.exe        单口同源 Web 宿主（:21010，托管三套前端 + 反代）
rsiotctl.exe           命令行编排（status/start/stop/init/secure-admin/profile/catalog/doctor）
bin/rs-iot.exe         rs-iot 核心（:21000，REST）
bin/simulator.exe      协议仿真器（:21030，可选）
web/admin|hmi|sim      三套外置前端（改页面无需重编 Rust）
plant.demo.yaml        仿真器演示模型（净水/光伏因果）
scripts/*.lua          演示模型的 Lua 脚本
console.toml           唯一编排配置（服务目录 + host 挂载 + profile）
data/                  首次运行生成（配置与凭据；删除后下次启动重新生成）

端口（可在 console.toml 改）
--------------------------
21000 rs-iot REST    21001 lux    21010 webapp-host    21030 simulator

常见问题
--------
- 双击 exe 闪退：先在 cmd 里运行 rsiotctl doctor 看输出；多半是 WebView2 Runtime 缺失或端口被占。
- 端口被占：改 console.toml 里对应端口（同时改 [host] 与 [catalog.*] 的 health）。
- 登录口令在哪：首次启动生成的随机管理员口令保存在 data/credentials.json 的 password 字段
  （0600 权限；壳首启弹窗显示的就是它）。删除/关闭该弹窗里的凭据文件后，本机就不再留有明文口令。
- 忘记口令：口令只在 data/credentials.json 里，删掉该文件后 rsiotctl init 重新生成的新口令
  **登不上核心**（核心库里存的是上一次的随机口令）。若确实需要重置演示环境，可整机重置：
  先 rsiotctl stop，再删除整个 data/ 目录（会清空本机采集配置/实例/点表/告警等核心数据），
  下次启动重新首启并给出新口令。生产环境请勿这样操作，应在管理台内改密。
- 仿真台打不开：simulator 是可选程序，需 rsiotctl start simulator 或壳上手动启动。

buildinfo.txt 记录了每个文件的 sha256 与来源 commit（交付字节 = 测过字节）。
