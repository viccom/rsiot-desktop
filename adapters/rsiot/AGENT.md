# rs-iot 便携包 —— Agent 接入指南（MCP / REST）

本包里的 **rs-iot 核心自带 MCP server**（feature `mcp` 默认编入，92 个工具），以 **stdio** 形态运行；
simulator 与 HMI 前端没有 MCP，但其全部能力可经 **REST** 操作（无鉴权/演示登录）。本文给出
Agent（workbuddy、豆包、Claude Desktop 等支持 MCP stdio 的客户端，或任何能发 HTTP 的 Agent）
接入本包的完整配置。

首启（`start`）后，`bin\rsiot-init agent` 钩子会自动：
1. 把演示 accesskey 设进核心（`[vars.rsiot].agent_access_key`，本包为 `rsiot-demo-agent-key`）；
2. 把接入凭据写进 **`data\agent-access.json`**（0600）——本文件可由程序读取后直接生成客户端配置。

---

## 1. MCP 接入（rs-iot 核心：增删改查全覆盖）

> **要做 HMI 画面 / 3D 场景**：先读包内 **`HMI-AUTHORING.md`**（画面文档结构、图元目录、数据绑定、
> 3D 模型键目录、点位中文名/单位的查询方式与无专用模型时的组合配方）。

### 1.1 客户端配置（stdio MCP，通用形态）

```json
{
  "mcpServers": {
    "rsiot": {
      "command": "<包根>\\bin\\rs-iot.exe",
      "args": ["mcp"],
      "env": {
        "RSIOT_BASE": "http://127.0.0.1:21000",
        "RSIOT_ACCESS_KEY": "rsiot-demo-agent-key"
      }
    }
  }
}
```

- `RSIOT_BASE`：核心 REST 基址。便携包里是 `http://127.0.0.1:21000`（**不是**缺省的 8790——不配必 401/连不上）。
- 凭据二选一（env 传入）：`RSIOT_ACCESS_KEY`（长期有效，推荐）或 `RSIOT_JWT`（`POST /api/v1/user/login`
  用 `admin/admin` 换，会过期）。两者也可同时给。
- 同机才有意义：MCP 子进程连的是 `RSIOT_BASE`，远程 Agent 请直连 REST（§2）或在目标机上跑 MCP。

### 1.2 工具面（92 个，风险三档）

| 风险 | 语义 | 代表工具 |
|---|---|---|
| ReadOnly（42） | agent 自动放行 | `rsiot_list_devices` / `rsiot_read_tags` / `rsiot_get_rtdata_summary` / `rsiot_query_history` / `rsiot_batch_history` / `rsiot_list_devmodels` / `rsiot_list_devreg` / `rsiot_list_hmi_docs` / `rsiot_get_hmi_doc` / `rsiot_list_alarms` / `rsiot_get_sysinfo` / `rsiot_list_lua_scripts` / `rsiot_get_lua_capabilities` … |
| Write（18） | 工具描述声明 "Requires approval"，由客户端审批层确认后执行 | `rsiot_start_instance` / `rsiot_stop_instance` / `rsiot_send_device_command` / `rsiot_save_lua_script` / `rsiot_set_tag` / `rsiot_batch_tags` / `rsiot_put_hmi_doc` / `rsiot_ack_alarms` / `rsiot_start_packet_trace` … |
| CriticalWrite（31） | 高危写（删/迁移/同步/purge），默认放行、可硬拦 | `rsiot_set_devmodel` / `rsiot_delete_devmodel` / `rsiot_delete_device` / `rsiot_delete_instance` / `rsiot_delete_devreg` / `rsiot_purge` / `rsiot_import_lua_packages` / `rsiot_delete_hmi_doc` / `rsiot_rollback_hmi_doc` / `rsiot_sync_*` … |

- 演示包**默认放行 CriticalWrite**。要硬拦：在 MCP 配置 env 加
  `RSIOT_MCP_DENY_CRITICAL_WRITES=1`（工具会返回明确错误）。
- HMI 的画面/主题/符号/场景经 MCP 全可操作：`rsiot_list_hmi_docs`、`rsiot_get_hmi_doc`、
  `rsiot_put_hmi_doc`（版本化 + `if_version` 乐观锁）、`rsiot_delete_hmi_doc`、
  `rsiot_list_hmi_doc_versions` / `rsiot_get_hmi_doc_version` / `rsiot_rollback_hmi_doc`。

### 1.3 验证 MCP 已通

命令行冒烟（发一次 initialize + tools/list）：

```cmd
cd /d <包根>
echo {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"probe","version":"0"}}}| bin\rs-iot.exe mcp
```

返回含 `"serverInfo"` 即 stdio MCP 正常。更简单的方式：直接在 workbuddy/豆包里配好后看工具列表
（应出现 92 个 `rsiot_*` 工具）。

---

## 2. REST 接入（HMI 前端与 simulator 数据面）

Agent 不用 MCP 也可以全部走 REST。两个后端、两种鉴权：

### 2.1 rs-iot 核心（经宿主同源反代：`http://127.0.0.1:21010/api/rsiot/api/v1/...`）

```
登录：  POST /api/gw/login   {"user_id":"admin","pass":"admin"}     → {"token": "..."}（JWT）
        之后带 Authorization: Bearer <token>（或 cookie token=...）
        或恒用 X-Access-Key: rsiot-demo-agent-key（免登录）
```

| 操作 | 方法与路径 |
|---|---|
| 画面列表/读写/删 | `GET/PUT/DELETE /api/v1/screens[/{id}]`（PUT 支持 `?if_version=` 乐观锁） |
| 主题/符号/场景 | 同形：`/api/v1/themes|symbols|scenes`（符号无版本） |
| 版本/回滚 | `GET /api/v1/screens/{id}/versions`、`GET .../versions/{seq}`、`POST /api/v1/screens/{id}/rollback` |
| 设备模型 | `/api/v1/devmodel/*`（列表/整包替换/克隆/删除） |
| 设备注册/实例/标签 | `/api/v1/devices`、`/api/v1/inst/...`、`/api/v1/tag/...` |
| 实时/历史/告警 | `/api/v1/rtdatas`、`/api/v1/history/...`、`/api/v1/alarms[...]` |
| 设置 accesskey | `POST /api/v1/accesskey/set {"key":"..."}` |

### 2.2 simulator 仿真器（经宿主：`http://127.0.0.1:21010/api/sim/...` → 仿真器 `/api/v1/...`）

**无鉴权**（演示形态）。增删改查全部可用：

| 操作 | 方法与路径（宿主同源前缀） |
|---|---|
| 模型总览 | `GET /api/sim/model` |
| 设备 CRUD | `GET/POST/PUT/DELETE /api/sim/devices[/{id}]` |
| 实时值 / SSE | `GET /api/sim/values`、`GET /api/sim/values/stream` |
| 配置 CRUD（M7） | `GET/POST/PUT/DELETE /api/sim/config/...` |
| 事件流 | `GET /api/sim/events/stream` |

- 直接连仿真器（不经宿主）：`http://127.0.0.1:21030/api/v1/...`，能力相同。
- **仅回环**：`logs` / `observability` / `trace` 类端点只接受本机连接（宿主侧同样拦截）。
  本机 Agent 可用；远程 Agent 拿不到日志/报文 trace（数据面不受影响）。

### 2.3 HMI 前端

没有独立 API——它的全部读写就是 §2.1 的 rs-iot REST（画面/主题/符号/场景）。
注意「AI 助手」聊天面板在便携包里不可用：`/api/agent/*` 属于 reasonix 网关链路，本包不内置
（demo-host/宿主返回 503/404 属预期）。

---

## 3. 凭据文件与安全边界

- `data\agent-access.json`：`access_key` / `mcp_command` / `mcp_env` / `rsiot_base` /
  `username` / `password` / `note`。0600，仅供本机用户读取。
- 本包是**演示形态**：固定口令 `admin/admin` + 固定 accesskey `rsiot-demo-agent-key`。
  生产用法：改 `[vars.rsiot]` 的 `admin_password` 与 `agent_access_key` → 删 `data\` 重建
  → 重跑 `bin\rsiot-init agent`；或手动改密后 `bin\rsiotctl stop` 再逐项重置。
- 手动重跑 provision：`bin\rsiot-init agent`（幂等：key 已生效则跳过）。
