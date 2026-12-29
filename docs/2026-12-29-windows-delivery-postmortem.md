# rsiot-desktop Windows 便携包交付复盘（2026-12-29）

> 状态：已落盘（复盘）。范围：九屏演示工程进 Windows 便携包 → 用户真机连续反馈 4 轮 → 修复。
> 关联：规划 `rs-iot/docs/designs/2026-12-28-thin-client-a-plan.md`（TCA）；规范 `~/.agents/skills/tauri-thin-client/SKILL.md`。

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

1. **根治跨站**：壳顶层改 `WebviewUrl::External("http://127.0.0.1:21010/__shell")`，消除双 origin；`?token=` 兜底随之可撤。**优先级最高**。
2. **真机验收自动化**：把 §六断言集（至少：三入口可渲染 + 数据/SSE 不断 + 新标签打开画面 + 关窗行为）写成 Windows UIA 脚本，**纳入发布门禁**；发布前必跑一次真机冒烟。
3. **把「跨站 origin 模型」固化为本机 e2e**：现在能复现 #8，应常驻 CI，别只在关键节点临时做。
4. **发布清单**：解压 → 双击 → 断言三入口 + 数据，作为交付定义的一部分。

## 六、残留风险

- 本机仍**无法执行 `.exe`**（无 Wine）：Windows 运行期行为只能靠 真机 UIA 或 二进制静态核对；后者我已加门禁，前者仍未自动化。
- `?token=` 兜底把镜像 token 放进了 URL（宿主/核心日志/历史可能记录）。**根治跨站后应移除**。已确认核心忽略该参数、宿主把它转 `Authorization`，且同浏览器直连被上游忽略，但仍是权宜。
- 演示形态固定 `admin/admin` 仅适用于**测试/演示**；对外发布需换强口令（删 `[app] admin_password` 即回落安全流程）。
