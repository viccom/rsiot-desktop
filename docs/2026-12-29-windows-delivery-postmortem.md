# rsiot-desktop Windows 便携包交付复盘（2026-12-29）

> 状态：已落盘（复盘）。范围：九屏演示工程进 Windows 便携包 → 用户真机连续反馈 4 轮 → 修复。
> 关联：规划 `rs-iot/docs/designs/2026-12-28-thin-client-a-plan.md`（TCA）；规范 `~/.agents/skills/tauri-thin-client/SKILL.md`。
> 第二轮（同日下午）：按用户要求根治跨站（P0）→ 连环暴露 4 个回归/死锁 → 全部修复并经用户 Windows 真机复测「之前的问题都解决」。见 §七。

## 摘要

一个在 Windows 上「双击→解压即可用」的便携包，**本机（Linux）自测反复全绿，但用户一到 Windows 真机就立刻看到问题**。
根因不是单点 bug，而是**三个系统性缺口**：
1. **一个平台专属机制缺陷（设计遗留）**：壳窗口是「声明式 `main`(origin `tauri.localhost`) + iframe 内容(origin `127.0.0.1`)」的双 origin，**跨站**；与 rs-iot 的 `SameSite=Lax` cookie 会话模型不兼容 → SSE 401、数据/报文不刷新。这是**设计层面**该避免、却留到了真机才暴露的。
2. **交付口径 ≠ 测试口径**：Windows 包里的二进制是 Windows 构建、且**复用了过期产物**；而自测跑的是 Linux 二进制（平台 feature 面不同）+ 只覆盖 core/host、**没覆盖壳**。于是「测过字节 ≠ 交付字节」。
3. **纯平台行为未计入门禁**：Tauri 新窗口策略、WebView2 origin、跨站 cookie——只在 Windows 出现，而 Tauri 壳在本机根本**无法运行**（无 GTK/WebKit），设计文档也明确「真机验收仅 Windows」，却**连续 4 个迭代都没做那次真机冒烟**。

自然的追问——**「为什么之前的自测完全没发现？Linux 上测不出来？」**——答案分三类，见 §二；
**「是不是 rsiot-desktop 的机制设计有问题？」**——有一个真缺陷（跨站双 origin）+ 一个流程缺陷（复用产物无门禁），见 §三。

---

## 一、事故清单（4 轮真机反馈，逐坑）

| # | 现象（用户真机） | 根因 | 修复 | 本可早发现的检测 |
|---|---|---|---|---|
| 1 | 仿真器报 `driver iec104_server is not compiled in: iec104 over tcp` | 包内 `bin/simulator.exe` 复用了上一版 `--no-default-features --features rest,lua` 裁剪档（modbus/opcua/iec104 全没编入） | 按 TCP 从站全量重编 `--features "opcua,modbus,iec104,pmu,s7,eip,melsec,fins,dlms,rest,lua"` | 打包期按 plant 的 `drivers.*.protocol` 核对 feature 面（**已加** `SIMULATOR_FEATURES` 门禁） |
| 2 | `solar-pv` 画面落库 413 | 226 图元文档 144.8 KiB > rs-iot `screens` 族 128 KiB 上限；该屏此前**只在无上限的 sim-backend 跑过**，首次对真后端落库即超限 | 种子生成时剥离运行时会重建的冗余默认 → 120 KiB | 种子里对每屏按 128 KiB 断言（**已加** `seed_manifest.rs`） |
| 3 | HMI 九屏无画面（旧包） | `web/hmi` dist 是 12-22 构建，早于九屏提交 12-28，缺九屏图元 | 重编 hmi dist + `sync-web.sh` | 前端 dist 的 mtime/commit 与源仓比对（**已加**新鲜度门禁） |
| 4 | `console.toml` 解析失败 `unknown field admin_password` | 包内 `rsiot-desktop.exe`（壳）复用了 **09:41 旧构建**，内嵌 core 早于 `admin_password` 字段；`rsiotctl.exe` 是新构建 | 用含该字段的源码重编壳 | 交付 exe 与源码新鲜度/标记比对（**已加** `verify-package-shape.sh`） |
| 5 | 九屏全空：无实例/无设备/无画面 | 旧包仍是「随机口令 + `credentials.json` + 首启弹窗」链：壳弹窗给随机口令，用户勾选「已改密」后壳**删除凭据文件** → 此后每次 `start` 播种因无凭据被跳过，核心始终空库 | 按用户裁决**固定 admin/admin**（无随机口令/凭据文件/弹窗）；`start` 确保核心口令==admin | 演示系统本就不该引入这条脆弱链（**已删**） |
| 6 | 云端市场「Hub 不可达」「DMP 未配置」 | `rs-iot.toml` 由便携包首启生成，**缺 rs-iot 的目录源顶层键**（`lua_package_catalog_url` / `devmodel_catalog_url`…） | `console.toml` 加 `[rsiot]` 透传段 → 渲染进 `rs-iot.toml` **顶层键**（DMP token 打包期注入，不落公开仓） | 生成配置的键完整性（**已加**单测） |
| 7 | HMI 标签页打开画面（viewer）不可用 | HMI 用 `window.open('_blank')`，**Tauri 默认拒绝新窗口** | `main` 窗口挂 `on_new_window`：同源 `window.open` 改在既有 iframe 内导航（同 simulator-v2 `91462a4`） | 真机断言「三系统丝滑切换/新标签」（§六断言集，**未自动化**） |
| 8 | 实时数据/报文不刷新（「实时中断」徽标） | 桌面壳 **iframe 跨站**（外壳 `tauri.localhost` ↔ iframe `127.0.0.1`）；login 的 `Set-Cookie` 是跨站响应，`SameSite=Lax` 下被浏览器丢弃 → iframe 同源 SSE 也无 cookie → 401；改后靠自愈重试才偶发可用 | HMI rtdata 订阅 / HMI alarm-screen 事件流 / admin `/events` 三处 URL 追加 `?token=<镜像token>`（宿主 proxy 转 `Authorization`，核心认 Bearer；同浏览器直连忽略） | **本机可复现**：跨站 origin 模型（父 `127.0.0.1`、iframe `localhost`）→ 401；见 §二.2 |

另有两处「审查发现、未触发」：打包脚本对全文 `bind` 的 `sed` **会误改 Modbus 从站端口**（已改为断言）；`[catalog.simulator]` 改动漏同步 `catalog.rs`（已修）。

---

## 二、为什么自测没发现 / Linux 测不出来

把「没发现」拆成三类，**只有第一类是物理不可测，后两类是自测缺口**：

### 1. 真·平台独占行为（Linux 物理测不出）

- **Tauri 壳在本机跑不起来**：设计文档 C-10 明确「无 GTK/WebKit，原生 Linux Tauri 编不过」，只能用 Docker `cargo check`/`clippy`——**从不运行**。于是 #7（新窗口策略）、#8 的一半（WebView2 origin）只有 Windows 才现形。
- 设计文档也**早已写明**：D13「**真机验收仅 Windows**」、T8「**Windows 真机断言待做**」、§六「真机验收断言集（Windows）」。即**流程上知道要真机跑**，但**连续 4 个迭代都没做那次真机冒烟**，反而在没跑过的平台上**持续叠加新特性**（九屏、固定口令、Hub/DMP），每叠一个就多一个只有 Windows 才犯的错。

### 2. 本机其实可测、但自测口径错了（**这才是主要缺口**）

- **#8 跨站**：#8 一开始被我判成「不可测」。其实用一个**跨站 origin 模型**（Playwright：父页 `127.0.0.1`、iframe `localhost`，模拟壳的 `tauri.localhost`↔`127.0.0.1`）在 Linux 上就复现了——`/events` 与 `subscribe` 首轮 **401**。我是在第 4 轮才想到做这个实验；**第一天就能做**。
- **#1 / #4 交付字节**：Linux e2e 用的是**Linux 全量二进制**，交付包用的是 **Windows 裁剪/过期二进制**。即使不能执行 `.exe`，也能用 `strings`/`grep -a` 与 **mtime 新鲜度**核对——`verify-package-shape.sh` 就是这么做的，也是第 4 轮才补上；对含旧壳的包运行它立刻 `FAIL`。
- **#6 配置键**：Linux 镜像即可验；我第一遍镜像跑出的核心 `/api/v1/config` 显示 `None`，却是因为**端口上跑着我更早测试的残留核心**（带旧 config）——**残留进程掩盖了真结果**，我误判「没生效」。干净重来后立刻通过。
- **#2 超限**：#2 的屏此前**只在 sim-backend（无 128 KiB 上限）跑过**；把「真后端落库」提前一步即可暴露。

### 3. 复用陈旧产物（流程缺口）

- #1（复用旧 simulator.exe）、#4（复用旧壳）、#3（复用旧 hmi dist）本质是同一件事：**为省编译时间复用了过期产物，但当时没有任何门禁核对「产物 vs 源码」**。本机的通过进一步制造了「已验证」的假象。

> **一句话**：不是 Linux 测不出来，而是**（a）该在真机跑的那次一直没跑，（b）本机能测的几项没有对「交付口径」测**。前者是设计文档早已列明的待办被无限推迟，后者是自测口径的系统性错误。

---

## 三、机制设计是不是有问题？

**有一个真缺陷 + 一个流程缺陷 + 一个过度设计**：

### 3.1 真缺陷：壳的「双 origin」与 cookie 会话模型不兼容（应根治）

- 现状：壳 `main` 窗口是**声明式窗口**，origin = `tauri.localhost`；真正的 Web 内容在**同窗口的 iframe** 里，origin = `http://127.0.0.1:21010`。两者**跨站**。
- 后果：登录的 `Set-Cookie` 是**跨站响应**，`SameSite=Lax` 下被浏览器**直接丢弃**——iframe 同源 SSE 也拿不到 cookie → 401。`SameSite=None` 跨站需 `Secure`，在 **loopback http 上被浏览器拒存**，此路不通。
- 现在的修法 `?token=` 是**兜底**（把镜像 token 进 URL，宿主 proxy 转 `Authorization`）。**根治方案是消除跨站**：让壳顶层**直接加载宿主同源页面**（`webapp-host` 已有 `/__shell`），即 `WebviewUrl::External("http://127.0.0.1:21010/__shell")`，iframe 与顶层**同源**，cookie/SSE 全通，`?token=` 兜底可撤。simulator-v2 的 desktop-console 正是这么做的（`web` 窗口顶层直载宿主 URL），所以它没这个问题。
- **结论：这是设计选型遗留，不应拖到真机才发现。**

### 3.2 流程缺陷：没有「交付物 vs 源码」与「交付口径=测试口径」的门禁

- 允许复用陈旧 exe/dist 而**无任何核对**；Windows 包用 Windows 二进制、自测用 Linux 二进制而**未声明平台 feature 面**。
- 已补：`verify-package-shape.sh`（平台格式 + **新鲜度** exe≥源码 + 源码标记）与 `SIMULATOR_FEATURES`（plant 所需 feature ⊆ 声明面），两者都接进 `build-package.sh`，不符即**拒绝交付**。

### 3.3 过度设计：演示系统不该有「随机口令 + 凭据文件 + 首启弹窗」链

- 这条链本身没错（安全形态），但**演示便携包**用它只会增加失败面（#5）。按用户裁决改固定 `admin/admin`，一并去掉脆弱点。

---

## 四、已落地改进（本轮）

- `packaging/verify-package-shape.sh`：平台格式 + **新鲜度**（exe mtime ≥ 对应源码 mtime）+ 源码标记（如 core 的 `admin_password`、rs-iot 的 `iec104Client`）。组装后强制运行，不符即拒绝交付。
- `SIMULATOR_FEATURES` 静态门禁：解析 `plant.demo.yaml` 的 `drivers.*.protocol` → 所需 feature ⊆ 声明面。
- 种子契约测试 `core/tests/seed_manifest.rs`：每屏 ≤128 KiB、与 simulator plant 点表**逐点一致**（防改 plant 忘重生成）。
- 端到端 `core/tests/seed_provision.rs`（门控真栈）：`start` 自动播种 → 7/7/3/9 → 三协议数据落 rtdata → 二次 start 零写入。
- 固定 `admin/admin`（`console.toml [app] admin_password`），删除随机口令链。
- `console.toml [rsiot]` 透传段 → 渲染进 `rs-iot.toml` **顶层键**（单测锁定键位，抓到 `toml_basic_string` 少引号、以及追加在 `[mqtt]` 之后变段内键两个真 bug）。
- SSE `?token=` 兜底（HMI rtdata / HMI alarm-screen / admin events），跨站镜像模型复测 200。

## 五、未落地 / 建议（下一轮）

1. ~~**根治跨站**：壳顶层改 `WebviewUrl::External("http://127.0.0.1:21010/__shell")`，消除双 origin；`?token=` 兜底随之可撤。~~ **已完成（8fc5b31 + 后续，见 §七）**。
2. **真机验收自动化**：把 §六断言集（至少：三入口可渲染 + 数据/SSE 不断 + 新标签打开画面 + 关窗行为）写成 Windows UIA 脚本，**纳入发布门禁**；发布前必跑一次真机冒烟。
3. **把「跨站 origin 模型」固化为本机 e2e**：现在能复现 #8，应常驻 CI，别只在关键节点临时做。**已补** `webapp-host/tests/e2e/{shell_nav,bootstrap}.mjs`（见 §七）。
4. **发布清单**：解压 → 双击 → 断言三入口 + 数据，作为交付定义的一部分。

## 六、残留风险

- 本机仍**无法执行 `.exe`**（无 Wine）：Windows 运行期行为只能靠 真机 UIA 或 二进制静态核对；后者我已加门禁，前者仍未自动化。
- `?token=` 兜底把镜像 token 放进了 URL（宿主/核心日志/历史可能记录）。**根治跨站后应移除**。已确认核心忽略该参数、宿主把它转 `Authorization`，且同浏览器直连被上游忽略，但仍是权宜。
- 演示形态固定 `admin/admin` 仅适用于**测试/演示**；对外发布需换强口令（删 `[app] admin_password` 即回落安全流程）。

---

## 七、第二轮：根治跨站（P0）与连锁暴露（2026-12-29 下午）

> 触发：用户要求「根治跨站」P0（壳顶层直载宿主页面），并追问「云端市场 Hub 不可达」。
> 结果：用户 Windows 真机复测「之前的问题都解决」。本轮共 6 个提交（`8fc5b31` → `3bb12d5`）。

### 7.1 做了什么

| 提交 | 改动 | 性质 |
|---|---|---|
| `8fc5b31` | 外壳页改由 `webapp-host` **同源托管** `/__shell`（包内 `shell/`）+ 控制面 `/__ctl/*`（`webapp-host/src/control.rs`，直调 `rsiot-desktop-core`）；Tauri `main` 顶层 `WebviewUrl::External("http://<host.listen>/__shell")`；`capabilities` 加 `remote.urls`；`{config_path}` 占位符 → `RSIOT_DESKTOP_CONFIG`；`[host.mounts].shell`；外壳页 `fetch('/__ctl/*')` 取代 Tauri `invoke`。同提交修 Hub/DMP：`[rsiot]` 透传顶层键 + **已存在的 `rs-iot.toml` 也幂等合并补齐** | 根治 + 修复 |
| `39e045a` | HMI 运行页几秒后被弹回画面列表：外壳页 5s 状态轮询 `renderEntries()` 无条件 `showEntry(cur)` 改 `iframe.src` → 拆 `loadEntry` / `renderEntries` | 回归修复 |
| `08f62f0` | `loadEntry` 补「同 URL 不重设 src」（点当前 tab 不重载，避免丢 HMI 编辑器未保存状态） | 回归修复 |
| `b0cd2b3` | 冷启动「127.0.0.1 拒绝连接」：窗口先载**内嵌引导页** `bootstrap.html`（`tauri.localhost`）→ invoke 拉起核心链 → 宿主健康后 `enter_shell` 顶层导航到 `/__shell?booted=1`（外壳页识别后不重复 start） | 回归修复 |
| `c4d9902` | 外壳页「停止全部」不再自停 `webapp-host`（否则页面所在服务被停 → 界面失联、无法再启动）；改停其余服务，彻底停止走 `rsiotctl stop` / 关窗 | 回归修复 |
| `3bb12d5` | `README-WINDOWS.txt` 同步「停止全部」语义 | 文档 |

### 7.2 本轮踩的坑（都是「修一个、带出下一个」）

1. **冷启动鸡生蛋死锁（最典型）**：把顶层改成直载 `http://127.0.0.1:21010/__shell`，但 21010 的 `webapp-host` 正是壳要启动的服务——窗口先加载必失败，页面加载不了又无法触发启动。**教训：把 UI 搬到「由自己启动的服务」上时，必须保留一个不依赖该服务的引导面**（本机内嵌页），由它起服务、服务健康后再导航到同源页面。
2. **状态刷新误伤导航**：5s 轮询重建 tab 时顺手重设了 `iframe.src`，把 `window.open` 深链（viewer）打回入口根。**教训：轮询/状态刷新只许改「展示」，绝不许改「导航」；导航是用户动作的专属职责。**
3. **自依赖的「停止全部」**：停止列表包含承载页面自身的 `webapp-host`，点下去界面就失联。**教训：控制面所在进程不能被它自己的「停止」操作包含。**
4. **配置读错文件**：`webapp-host` 的 `--config` 是 `host.toml`，而 `/__ctl/*` 需要 `console.toml`（`web_entries` / `app`）→ 用 `RSIOT_DESKTOP_CONFIG`（`{config_path}` 展开）区分两份配置。**教训：一个进程读两份配置时，入口必须显式命名，不能靠「同一个 --config」猜。**
5. **打包门禁误判**：`webapp-host/assets/shell/*` 是运行时从磁盘读的纯资产、不入 exe，按整目录比新鲜度会误判；改为比 `src/` + 新增「包内 shell 资产 == 源码」字节核对，且壳 exe 新鲜度也对照内嵌外壳资产。
6. **旧版残留**：`dist/` 里叠了 4 个版本（含 2 个有问题），用户明确要求「有问题的版本无需保留，直接删除」。**教训：交付区只留当前可测版本；被取代的版本删掉，避免误用。**

### 7.3 收获（可复用的资产）

- **回归测试**：`webapp-host/tests/e2e/shell_nav.mjs`（真实外壳资产：深链 6.5s 不被轮询打回、切 tab 仍工作）、`webapp-host/tests/e2e/bootstrap.mjs`（stub `__TAURI__`：冷启动 / 已就绪 / `?booted=1` 不重复 start）；`control.rs` 单测锁定「stop 目标不含 webapp-host」。
- **打包门禁增强**：壳 exe 新鲜度对照 `webapp-host/assets/shell`；`shell/` 资产与源码字节一致；`SIMULATOR_FEATURES` 静态门禁。
- **可复用的设计结论**：
  - 桌面壳要同源，就必须让**顶层页面**与 iframe 同源（宿主托管），而不是靠 iframe 跨站 + token 兜底。
  - 同源外壳页的控制面走 HTTP（`/__ctl/*`）比 Tauri `invoke` 更简单，但**引导阶段**仍需内嵌页 + `invoke`，两者分工要清晰。
  - 「启动 → 健康 → 导航」是一个显式状态机，不能隐含在页面加载顺序里。

### 7.4 最终验证

- 用户 Windows 真机复测：冷启动、三入口、HMI 九屏、viewer 深链、SSE 实时数据、云端市场均正常，「之前的问题都解决」。
- 本机门禁：`cargo test -p rsiot-desktop-core -p webapp-host` 18 套件全绿、`clippy -D warnings` 干净、两个 e2e PASS、`verify-package-shape.sh` 全 ok。
- 本轮归档 `dist/rsiot-desktop/20261229-3bb12d5-bootfix-ninescreen/` 已被同日晚些的 `20261229-a7406e0-dirty-bootfix-ordering` 取代并按工作区规则删除（见 §八）——**本版真机复测通过的结论仅适用于当时的字节**。

---

## 八、第三轮：「有时后台进程并未都启动」（2026-12-29 晚）

用户复测后仍反馈：**多次重启 `rsiot-desktop.exe`，有时后台进程没全起，前端取不到数**。§七那轮修的是「起不来」，这一轮修的是「**起来了但没人负责把它起全**」。

三条根因（都不是编排内核的问题——两套薄客户端的 `start_services` 基本同源）：

1. **引导页的放行条件是错的（真正主因）**。`bootstrap.js` 只要 `webapp-host` 健康就 `enter_shell`，而外壳页带 `?booted=1` 会跳过 `auto_start`。外壳抽屉的「停止全部」为免界面失联**刻意保留宿主**（§七 教训 3），于是「宿主活着、rs-iot 与仿真器已死」是个**稳定可达**的状态：重开 exe → 直接进页面 → 没人再编排 → `/api/*` 全 502。
   修法：每次必调 `start`（内核幂等：健康的附着、缺失的补起），**全部 required 且未 skipped 的服务健康**才放行；任务失败停在引导页显示原因。simulator-v2 的壳正是「进来就无条件 start」，这也是它显得更稳的原因。
2. **服务顺序**。旧顺序 `rsiot → host → simulator` 下，核心一起来就 `auto_start` 采集实例，`demo-iec104` 连的 24104 从站还没监听 → 首拍 `ConnectionRefused → Failed`，只能靠播种阶段 `/startinst` 救回。改为 `simulator → rsiot → host` 后，稳态重启的补起数由 **1/1/1 → 0/0/0**（负对照实测）。
3. **播种失败是静默的**。九屏工程就是这个包的「数据」，但 seed 失败只发一行告警、`start` 仍返回成功 → 引导页照样放行到空工程。新增 `[app] seed_required`（演示包 = true）让它以失败收尾。

**流程缺陷（本轮又抓到一个门禁漏洞）**：`verify-package-shape.sh` 逐字节核对 shell 资产时只点名了 `app.js` 与 `index.html`，**漏了 `bootstrap.js`**——正是本轮 P0 修复所在文件。改为遍历 `assets/shell/*` 全量核对，并新增「壳 exe 内嵌 core 的 `seed_required` 字面量」核对（旧壳遇新 `console.toml` 会解析失败，即事故 #4 的形态）。

**教训**：
- **控制面进程「被保留」= 它健康不代表后端健康**。凡是让某个服务在「停止全部」中幸存，就必须让**重启路径以整条必需服务链**为就绪判据，而不是以那个幸存者为判据。
- **就绪门槛要用「需要的东西全绿」表达，不要用「第一个绿的东西」表达**。用宿主当门槛，等于把「页面能打开」误当成「系统可用」。
- **门禁清单要由枚举目录生成，不要手写文件名**。手写清单会随新增资产静默失效（本轮的 bootstrap.js 就是例子）。
- **本机测不了 GUI ≠ 测不了这条链路**：用同字节的 Linux 包跑「冷启动 + 半存活重启」5 轮，配合新旧拓扑负对照，足以在交付前定位到根因。

**验证**：`cargo test` 115 通过 / clippy `-D warnings` / fmt 干净；bootstrap e2e 扩到 7 场景 18 断言（**对旧 bootstrap.js 会 FAIL 4 条**，证明非空断言）；shell_nav 6 断言（§七 的导航回归未破）；Linux 同字节包 5 轮 × (冷启动 + 半存活重启) = 10/10 rc=0，7 台演示设备数据龄期 0.4–1.4s，9 画面，端口全释放。**Windows 真机仍未复测**（本机无 Wine、缺 webkit2gtk-4.1）。

---

## 九、第四轮：「服务面板停不掉 Web 宿主」→ 改坏 → 回退（2026-12-29 晚）

用户在 §八 那版上复测：**面板里点「停止全部」，Web 宿主仍显示「运行中 · 健康 · PID」**。

### 9.1 根因：一个没被回头删的「例外」

`webapp-host/src/control.rs` 的 `stop_target_ids()` 明确把 program 名以 `webapp-host` 起头的服务过滤掉，理由是
「外壳页由这个宿主用 HTTP 提供，停掉它 = 页面失联 = 没法再点启动」（`c4d9902`）。这个前提在三小时前的
`b0cd2b3` 就消失了（加了不依赖宿主的内嵌引导页），但排除逻辑没人回头删。

> **教训**：为绕开某个限制写的「例外清单」，一旦那个限制在别处被修掉，例外就变成 bug。
> 修根因时要回查：哪些代码是「因为当时 A 不行」才写的？A 现在行了吗？

### 9.2 第一次修法（`…-bootfix-startstop`）——**在真机上改坏了**

我设计了「外壳页 → Tauri IPC `stop_all` → 窗口跳回内嵌引导页 `?stopped=1` → 引导页再 IPC `perform_stop` →
壳进程停全部」。理由是让壳来停（内核按拓扑逆序，宿主自杀会把 rs-iot/仿真器漏成孤儿）且页面不失联。

**真机结果（用户原话）：「完全无法停止任何后台服务，既不能启动，也不能停止。」**

故障链：远程页面（`http://127.0.0.1:21010`）对**自定义命令**的 IPC 调用被拒 → `app.js` 的 catch 回落到
HTTP `/__ctl/stop` → 宿主按两批把自己也停掉 → **页面成了僵尸**：静态 HTML 还在，但此后每个按钮的请求都
connection refused。用户面对一个看起来正常、实际全死的界面。

我在本机能验证的只有「curl 打 `/__ctl/stop` → 端口全释放」——这一步确实通过。我**没**验证、也无法验证的
是「外壳页自己发这个请求之后页面会怎样」。这就是漏洞所在。

> **教训（比 9.1 更贵）**：当用户的机器是唯一能跑 GUI 的环境时，**每多一个未验证的假设就是多一轮真机往返**。
> 我把三个未验证假设（远程 origin 能 invoke 自定义命令、自定义协议 URL 带查询串能被资产处理器接受、
> `on_page_load` 能记到首次 URL）叠在一条链上，还让它成为主路径。
> **正确做法**：主路径只用本机测过的东西；未验证的只能做增强，且它的失败必须退回到一个**已验证**的路径，
> 而不是退回到「把宿主杀了然后页面变僵尸」。

### 9.3 回退修正（`…-bootfix-stophttp`，本版）

- `src-tauri/src/lib.rs` **整段 `git checkout` 回退**（字节 = bootfix-ordering 版）：删掉 `stop_all` / `perform_stop` /
  `BOOTSTRAP_URL` / `on_page_load`。壳只重编以同步内嵌的 `app.js`。
- `bootstrap.js` 删掉 `?stopped=1` 分支与 `reportStop`，**sha256 回到 5 轮复测那版**（`e31cbd84…`）。
- `app.js` 停止改为纯 HTTP，且**先把 `<body>` 替换成终态说明再 `POST /__ctl/stop`**，之后不再发任何请求。
  终态说明写明：「包含 Web 宿主，本页面随后会断开，这是预期行为；要重启请关窗重开 exe」。
- 宿主 `/__ctl/stop` 两批停止（先别人、后自己）保留——这是 Linux 上实测闭环的。
- **重启契约**就是「关窗重开 exe → 引导页 auto_start」。不再追求「停完还能从原页一键重启」——
  那需要页面在宿主死后仍能起作用，而唯一能做到这点的 IPC 路径未验证。

### 9.4 验证

- **停止闭环（Linux 同字节包）**：`POST /__ctl/stop` → 200 → 5s 后 7 端口全释放、`status` 三服务均 stopped、无残留
  → `rsiotctl start` → rc=0、7/7 端口、3/3 alive。
- **e2e 模拟真机故障**：`shell_nav` 的停止场景把 `__TAURI__.core.invoke` 桩成**直接抛错**（= 真机行为），
  断言页面仍走 HTTP、切到终态、**之后不再轮询任何 `/__ctl/*`**。这条测试在上一版 `app.js` 上会 FAIL。
- 5 轮复测 10/10、117 Rust tests、fmt/clippy 干净、打包门禁 18 项 ok。
- **真机仍待验**。但本版的风险面已压到最小：壳 = 之前真机跑过的字节；改动全在 HTTP 控制面与包内 `shell/*.js`
  （这两者 Linux 都能逐字节核对并端到端驱动）。

## 十、第五轮：方案 2「常驻控制台」+ 便携包目录重构（2026-12-29 晚）

### 10.1 为什么选方案 2，不选方案 1（壳 IPC）

- **方案 1**（外壳页 → Tauri invoke → 壳停全部 → 窗口跳回引导页）的硬门槛在 Tauri 源码里：
  `tauri-2.13.1/src/webview/mod.rs:2232` —— 远程页（`!is_local`）调自定义命令要求 `plugin || has_app_acl`，
  且 `acl.is_none()` 即拒绝。本仓 `src-tauri/capabilities/default.json` 只有 `core:default`，
  `gen/schemas/acl-manifests.json` 没有 `__app__` manifest → **远程页 invoke 自定义命令必然被拒**。
  这就是 §9.2 真机「既不能启动也不能停止」的机制根因。要打通需加 `remote.urls` + 应用级 ACL，
  每一步都只能在真机验，风险面与收益不匹配。
- **方案 2**：宿主不自杀。「停止全部」只停后台进程；「退出」= 关窗全停（`close_behavior = "stop"`）。
  关窗路径（`CloseRequested` → `prevent_close` → `stop_services(None)` → `exit(0)`）早就在壳里、与
  tauri-thin-client 规范 §1 铁律 6 一致，**无需改 Rust**。UX：页面永不断，停完可直接再点「启动核心链」。
  主路径全是本机测过的 HTTP。

### 10.2 改动

- **内核** `core/src/lib.rs`：`pub fn is_resident()`（program 文件名以 `webapp-host` 起头）；
  `ServiceStatus.resident`。`rsiotctl stop` 与关窗仍是 `stop_services(None)` = 全停（含宿主）。
- **宿主** `webapp-host/src/control.rs`：`/__ctl/stop` 只停 `!is_resident` 的服务；删掉「先停别人、再自杀」
  两批逻辑。空名单跳过——内核 `selected_ids` 把空 Vec 当「全部」，直接传会把宿主也停掉。
- **外壳页** `app.js`：删 `<body>` 终态替换；`begin('stop')` 与 start 同路（POST → 轮询 `/__ctl/task`
  → 刷新 `/__ctl/status`）；`renderServices()` 过滤 `resident`（status 数组仍保留宿主——admin/hmi 入口的
  `service = "host"`，`readyMap()` 靠它判就绪）；fine print 从 `snapshot.close_behavior` 派生。
- **包布局**（用户裁决，`verify-package-shape.sh` 锁形状）：包根只留 `rsiot-desktop.exe`；
  `bin/{rsiotctl,webapp-host,rs-iot,simulator}.exe`（将来托管后台程序同置）；`simulator/{plant.demo.yaml,scripts/*.lua}`
  （`[catalog.simulator] cwd = "simulator"`）。`scripts_root` 相对 **plant 文件**解析
  （`simulator-v2/crates/sim-core/src/validate.rs:864`），plant 与 scripts 同搬、plant 内容零改。
  `webapp-host` 的 mounts 在首启生成 host.toml 时已绝对化（`core/src/first_run.rs:417`），exe 搬进 `bin/`
  不影响；`rsiotctl` 的 config 查找从 exe 目录向上 ≤3 级（`core/src/lib.rs` `resolve_config_path`），
  `bin/` → 包根能找到 `console.toml`。
- **没按用户举例放 `data/`**：`data/` 是首启生成目录，README 约定「删 data/ 可重置」；把仿真器配置塞进去，
  用户一次重置就把仿真器搞坏。改放 `simulator/`，归属也 clearer。
- **壳** `src-tauri/src/lib.rs`：关窗全停加 `stop_all_before_exit()`。复审发现的竞态——内核编排锁是
  fail-fast（`OrchestratorLock::acquire`：锁被活进程持有 → 立即 `Err("另一个编排器正在运行…")`），
  用户刚在面板点过「启动核心链」/「停止全部」就关窗时，宿主正持锁跑任务；旧代码 `let _ = stop_services(..)`
  吞错后 `exit(0)` → **窗口没了、后台还在跑**，直接违背「退出 = 全停」。现对这一个瞬时错误有界重试
  （每 500ms、上限 120s = 核心链 start 超时之和 + 余量），其它错误写入任务态再退出（不再静默）。
- **门禁** `verify-package-shape.sh`：加 6 项形状断言（根唯一可执行 / `bin/` 两件 / `simulator/` 两件 /
  无旧布局特征文件）；平台改按 `bin/rs-iot.exe` 推断，Linux 无壳测试包不再被当成 Windows 包误拒。

### 10.3 验证（Linux 同字节 + 交叉编译）

- `cargo test -j 2 -p rsiot-desktop-core -p webapp-host`：**120 passed / 0 failed**（基线 117 + 本轮 3：
  `resident_console_is_detected_by_program_stem`、`resident_console_layout_is_pinned`、
  `stop_all_never_includes_the_resident_console` 等）；`cargo fmt --check` / `clippy -D warnings` 干净。
- e2e：`bootstrap.mjs` 18 断言不变；`shell_nav.mjs` 场景 ⑧ 改写为方案 2 契约——点「停止全部」后
  `POST /__ctl/stop` → **继续轮询** `/__ctl/task` → 刷新 `/__ctl/status`，宿主行不渲染，页面无终态替换，
  启停控件仍在。该场景在上一版 `app.js` 上会 FAIL。
- 真栈 `seed_provision`（真 rs-iot + 真 simulator，夹具改 `simulator/` 子目录 + cwd）：通过。
- Linux 包门禁 **22 ok + 1 skip（无壳）**；包内 `bin/rsiotctl doctor` 全 ok。
- **停止专项 21/21**：`POST /__ctl/stop` → 200 → task 终态 ok → rsiot/simulator 停、**宿主 alive+healthy、
  21010 仍监听**、外壳页与 `/__ctl/status` 仍 200 → `rsiotctl start` rc=0 → 7/7 设备 5s 内新鲜数据 →
  CLI `rsiotctl stop` 三服务全停、7 端口全释放。
- **5 轮复测 10/10**（每轮冷启动 + 「面板停止 → 半存活 → 重启」）：rc=0、三服务健康、7/7 设备有数、
  9 画面、IEC104 设备数据龄 0.2–0.8s；半存活态 host=(True,True) rsiot/sim=(False,False)，重启后整链回来。
- Windows 壳：`src-tauri` 只改关窗全停的重试（见 10.2）+ 内嵌 `app.js` 变化；Windows 目标
  `cargo xwin clippy --release -- -D warnings` 干净；`build-tauri-windows.sh` 重编通过。内嵌证据：lib crate
  dep-info 列出 `app.js` 为依赖、lib 重编时刻晚于 `app.js`（Tauri 资产 brotli 压缩，明文 grep 不可用）。
- Windows 包（`--platform windows --zip`，全采集档 simulator，DMP token 注入）：门禁 **23 ok / 0 FAIL**，
  含「包根唯一可执行 = rsiot-desktop.exe」；zip 36M、`unzip -t` 无错。交付
  `dist/rsiot-desktop/20261229-eceae55-resident-console/`，旧版 `…-7484598-bootfix-stophttp` 已按约定删除。
  真机待验项见 10.5。

### 10.4 顺手修的三个预存在缺陷（披露，均非本轮引入）

- `packaging/build-package.sh` 未设 `RSIOT_DMP_TOKEN` 分支的内嵌 Python 写成真实换行而非 `\n`
  → `SyntaxError`。之前每次打包都带 token，分支从未被执行；本轮 Linux 测试包触发并修复。
- `core/tests/seed_provision.rs` 断言 `pv_model.station_kw > 0`：pv_model 按**本机时钟**算辐照
  （`pv_model.lua` 日出 06:00 / 日落 18:00），天黑后合法地为 0 → 测试只在白天能过（18:44 实测）。
  改为 `>= 0 && < 2000`（「有数且在量程内」语义不变）。
- 复测脚本「新鲜数据」把 rtdatas 的秒级时间戳当毫秒（`v[0]/1000`），实际退化为「有点」；本轮改为
  真实秒龄 < 5s，7/7 仍是 7/7（数据确实新鲜）。

### 10.5 未覆盖 / 真机待验

- 关窗全停（`close_behavior = "stop"` 的 `CloseRequested` 路径，含锁争用重试）——本机无 WebView，
  只能真机验；建议真机顺手测一次「点启动核心链后立刻关窗」。
- 残留：关窗时若宿主持锁超过 120s（极端，远超正常 start 的 1–2s），壳仍会退出而后台留存；
  `bin\rsiotctl stop` 可收尾，下次开壳也会认出它们（state.json 未丢）。
- 面板「停止全部」后页面继续可操作、可直接再启动——e2e 用桩宿主验了页面逻辑，真机验真宿主。
- 包根 cmd 里运行 `bin\rsiotctl.exe`（config 向上查找）——Linux 同布局已验，Windows 待验。
- 运行期 rs-iot 会在包根自建 `scripts/_lib/`（Lua 共享库，rs-iot 自身约定）与 `pki/`——属运行期目录，
  不在交付布局内；门禁只认旧布局特征文件 `scripts/plant_demo.lua`，不会误报。

## 十一、第六轮：托盘常驻 + 面板「完全退出」+ 面板可关闭（2026-12-29 晚）

### 11.1 需求（用户真机验收方案 2 通过后追加）

① 服务面板加关闭按钮；② 面板加「完全退出」（停后台进程 + 关桌面程序）；③ 窗口 × 改为最小化到托盘；
④ 托盘右键菜单【显示/隐藏，完全退出】，左键切换窗口显示/隐藏。

### 11.2 设计

- **`CloseBehavior::Tray`（第三档）**：× → `prevent_close()` + `hide()`，进程与服务都留着；托盘只在 `tray`
  档创建（`keep`/`stop` 不出现托盘，语义不混）。单实例回调本就 `unminimize + show + set_focus`，隐藏后
  再双击 exe 能把窗口拉回。三档文案都从 `snapshot.close_behavior` 派生写进面板 fine print。
- **「完全退出」的通道——为什么是文件**：外壳页是远程页、不能 invoke 自定义命令（§十.1 已证），面板按钮
  不能直接叫壳退出。走：按钮 → `POST /__ctl/exit` → 宿主**只写** `<state_dir>/exit.requested`（不停任何
  服务、不自杀）→ 壳后台线程每 500ms 看一眼 → 见到即删并走 `exit_app`（与关窗全停同一条
  `stop_all_before_exit` + `exit(0)`）。选文件而不是内存标志/Tauri 事件：宿主写完意图就死也不丢；壳启动
  先清陈旧标记（上次被强杀没消费掉）；Linux 上能端到端验到「POST → 标记落盘」，真机不依赖任何未验证的
  IPC 假设——这是 §9.2 教训的直接应用。
- **`exit_app` 三入口共用**（关窗 `stop` 档 / 托盘「完全退出」/ 面板标记），`STOPPING` 原子去重，连点只排一次。
- **面板**：标题栏 `×` 与 Esc 关闭；「完全退出」先 `confirm`（破坏性操作），请求发出后按钮禁用、显示
  「正在退出…」；8s 内壳没动（浏览器直开本页 / 壳异常）给回落提示「用托盘右键或关窗」，不留死按钮。
- **托盘**：`TrayIconBuilder` + `MenuItem`【显示/隐藏，完全退出】；`show_menu_on_left_click(false)`，
  左键 `MouseButtonState::Up` 切换（可见 → 隐藏；隐藏/最小化 → 显示 + 聚焦）；图标复用
  `app.default_window_icon()`（bundle.icon 的 32x32.png），不引入 `image-png` feature。
- **依赖**：tauri 加 `tray-icon` feature（tray-icon 0.27 / muda 0.19 已在 registry 与 Cargo.lock，锁文件无变化）。

### 11.3 验证

- Rust **122 passed / 0 failed**（+2：退出标记落盘幂等且在 state_dir、`POST /__ctl/exit` 落标记）；
  fmt 干净（workspace 与 `src-tauri` 分开跑——后者被 workspace exclude，`cargo fmt --all` 不覆盖它）；
  clippy 干净（core/host Linux；壳 Windows 目标 `cargo xwin clippy -D warnings`）。
  **顺手修**：上一轮改 `pv` 断言后没重跑 clippy，带进 `manual_range_contains`；本轮三处范围断言统一为
  `(a..b).contains(&x)`。
- e2e：`bootstrap` 18 断言不变；`shell_nav` **27 断言**（⑨ 新增 9 条：tray 文案、× 关面板、Esc 关面板、
  完全退出 → `POST /__ctl/exit` 且不是 `/stop`、显示「正在退出…」、按钮禁用、取消不发请求、取消后按钮可用）。
- 真栈 `seed_provision` 通过；Linux 包门禁 **22 ok + 1 skip（无壳）**、doctor ok。
- **停止专项 26/26**（上一版 21 条 + `/__ctl/exit` 落标记、落标记后宿主仍活、CLI 收尾端口释放）。
- 5 轮复测与 Windows 包门禁：见下方「11.5 结果」。
- 壳：`build-tauri-windows.sh` 2m36s 通过（tray-icon/muda 的 Windows 目标首次编译），exe 12.27MB（+284KB）；
  五个托盘/退出字面量（显示/隐藏、完全退出、tooltip、exit.requested、正在停止全部后台服务）均在 exe 内。

### 11.4 真机待验（本机无 WebView / 托盘，一条都测不了）

- × 后窗口消失、托盘图标出现；左键切换显示/隐藏；右键菜单两项可用；隐藏状态下服务仍在跑。
- 托盘「完全退出」与面板「完全退出」：全停 + 壳进程退出 + 端口释放 + **托盘图标即时消失**（Windows 上
  壳若被硬杀会留「幽灵图标」直到鼠标划过；`app.exit(0)` 走正常退出路径应会清理，需真机确认）。
- 隐藏到托盘后再次双击 exe → 窗口回来（单实例回调）。
- 托盘 tooltip / 菜单中文显示（muda 走 Win32 Unicode，未验）。

### 11.5 结果

- 5 轮复测 **10/10、问题数 0**（每轮冷启动 rc=0、三服务健康、7/7 设备 5s 内新鲜数据、9 画面、IEC104 数据龄
  0.7–1.1s；面板 `POST /__ctl/stop` 后 host=(True,True) rsiot/sim=(False,False)，再 start 整链回来）。
- Windows 包（全采集档 simulator、DMP token 注入）：门禁 **23 ok / 0 FAIL**；zip 36M `unzip -t` 无错；
  包内 `console.toml` `close_behavior = "tray"`；壳字节 = 构建产物。交付
  `dist/rsiot-desktop/20261229-c0cee5c-tray-exit/`，旧版 `…-b3bfd48-resident-console` 已按约定删除。
- 本版真机待验清单见 11.4；上一版（b3bfd48）的「停止全部 / 关窗全停」已由用户真机验收通过并推送 GitHub。

## 十二、后端深度审查：1 高危 + 4 中危，全部修复（2026-12-29 晚）

通读后端 7,460 行（`core/` 6 文件、`webapp-host/` 3 文件、`src-tauri/lib.rs`），两条先用真实包复现再修。

| # | 等级 | 问题 | 位置 | 复现 |
|---|---|---|---|---|
| 1 | 高 | `/__shell/{*rest}` 直接 `dir.join(rest)`，未过 `is_safe_rel` → 路径穿越读任意文件（console.toml 含 DMP token / admin 口令）；宿主不校验 `Host`，恶意网页可借 DNS rebinding 远程读 | `webapp-host/src/lib.rs` `shell_page` | oneshot：`GET /__shell/../console.toml → 200，leaked=true`；`/hmi/../` 因 `serve_dir` 有检查 → 404 |
| 2 | 中 | `/__ctl/stop|start|exit|credentials/dismiss` 不看 `Origin`、不要求 JSON 内容类型 → 任意网页 CSRF 停后台 / 关桌面程序 | `webapp-host/src/control.rs` handlers | 真实包：`curl -X POST -H 'Origin: http://evil.example' -H 'Content-Type: text/plain' …/__ctl/stop → 200`，随后 rsiot/simulator stopped |
| 3 | 中 | `is_loopback_base` 用 `host.starts_with("127.")` 前缀匹配 → `http://127.evil.com` 被当回环，`start` 把 admin 口令 POST 到攻击者 DNS | `core/src/first_run.rs` | 代码推理（单测锁定） |
| 4 | 中 | `dechunk` 对 `&str` 按 chunk 长度字节切片 → 边界落在多字节 UTF-8 中间 panic（画面 JSON 含中文） | `core/src/loopback_http.rs` | 单测：`你`(E4 BD A0) 切成 2+1 字节两块，旧实现 `&tail[..2]` 必 panic |
| 5 | 中 | 编排锁陈旧回收：读到死 PID 后 `rename(path→stale)` 再删；两进程同时回收时后者会把前者**刚建好的活锁**改名删掉 → 双持锁 → 两份服务树 | `core/src/lib.rs` `OrchestratorLock::acquire` | 单测：`reclaim_stale_lock` 对活 PID 锁改名后复核、原样还回 |

### 12.1 修法

- **宿主安全闸 `local_only_guard`**（一条 axum 中间件，整站生效）：① `Host` 白名单 = {listen, `127.0.0.1:port`,
  `localhost:port`, `[::1]:port`}（通配监听只核对端口；缺 `Host` 视为非浏览器客户端放行——浏览器发不出无 Host 的请求）；
  ② `/__ctl` 非 GET/HEAD：`Origin` 若存在必须同源（`http://` + Host 规则；`Origin: null` 拒绝），且 `Content-Type` 必须
  `application/json`——简单请求（`text/plain`/表单）天然过不了，这是独立于 Origin 的第二道。`HostState` 新增 `listen`。
- `shell_page` 复用 `is_safe_rel`（空路径 → `index.html`）。
- `is_loopback_base`：主机名只认精确 `localhost`，其余须解析为 `IpAddr` 且 `is_loopback()`。
- `request_json` 头/体切分与 chunk 解包全在字节上做（`decode_chunked(&[u8])`），最后 lossy 解码。
- `reclaim_stale_lock(dir, path, me)`：改名后**重读**，若记录的是活着的非自身 PID → 改名回去并返回「不是陈旧锁」→
  `acquire` 按「忙」处理。

### 12.2 验证

- Rust **131 passed / 0 failed**（+9：3 条宿主回归——穿越拒绝 / 外域 Host / CSRF 三态；2 条闸门单测；回环严格判定；
  多字节 chunk 边界；2 条锁回收）；`fmt`（workspace + `src-tauri`）/ `clippy -D warnings` 干净；e2e bootstrap 18、shell_nav 27 不变。
- 真实 Linux 包上复跑三条攻击：`GET /__shell/../console.toml → 400`（无泄漏）；外域 Origin + `text/plain` POST `/__ctl/stop → 403`
  且服务仍 alive；`Host: evil.example` 取 `/__ctl/snapshot → 403`；合法同源 JSON `/__ctl/stop → 200` 照常。
- 真栈 `seed_provision` 通过；Linux 包门禁 20 ok + 1 skip；停止专项 0 问题；5 轮复测 10/10。
- 未修（低危，另见审查清单）：`switch_profile` 三次独立取锁、`secure-admin` 忽略 profile、固定口令错误信息含明文口令、
  Linux `terminate` 不杀进程树、取模偏差、`read_credentials` 吞 IO 错、`write_replacing` 注释失实、内嵌退路页未转义。
- 真机待验：WebView2 同源 `fetch` POST 带 `Origin: http://127.0.0.1:21010`（Chromium 行为，预期无需改 app.js）——
  若真机「停止全部/完全退出」报 403，看响应体是 `cross-origin request rejected` 即可定位。
