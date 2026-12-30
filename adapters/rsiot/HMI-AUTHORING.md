# HMI 画面创作指南（Agent 版）

> 读者：通过 MCP / REST 操作本便携包的 Agent。目标：**不看前端源码**（包内是压缩 JS，考古低效）
> 也能一次生成结构合法、文案准确、2D/3D 同步的 HMI 画面文档。
> 操作通道：MCP `rsiot_list_hmi_docs` / `rsiot_get_hmi_doc` / `rsiot_put_hmi_doc` / `rsiot_delete_hmi_doc`
> / `rsiot_list_hmi_doc_versions` / `rsiot_rollback_hmi_doc`，或 REST `PUT /api/v1/screens/{id}?if_version=N`
>（等价，见 AGENT.md §2.1）。

---

## 1. 画面文档结构（信封）

`rsiot_put_hmi_doc(resource="screen", id=…, doc=…)` 的 `doc` 是**完整画面文档**，顶层字段：

| 字段 | 类型 | 说明 |
|---|---|---|
| `name` | string | 画面名（列表页显示） |
| `group` | string | 分组名（列表页分组；九屏用「行业场景演示」） |
| `canvasCfg` | object | 画布配置——**照抄范例**（`rsiot_get_hmi_doc("screen","solar-pv")` 的同名段） |
| `gridCfg` | object | 网格配置——照抄范例 |
| `json` | array | **图元列表**（画面本体，见 §2） |
| `eventList` / `eventFlow` | array | 事件；不使用就给 `[]` |

单文档上限 **128 KiB**（超限 413）。九屏范例做过「剥离冗余默认」才塞进 120 KiB——新画面控制在
**≤80 个图元**一般不会超限；真超了就拆两张画面。

**版本与幂等**：PUT 带 `if_version=<当前版本>` 做乐观锁（不匹配 409）；首建不带。每次 PUT 版本 +1。
改坏了用 `rsiot_list_hmi_doc_versions` + `rsiot_rollback_hmi_doc` 回滚。

## 2. 图元（`json[]` 的每一项）

```json
{
  "active": false, "hide": false, "lock": false, "resize": true, "rotate": true,
  "id": "zone-arrays",            // 画面内唯一；设备图元惯例 = devid（故障徽标靠 `${id}.__prio`）
  "title": "区域框",               // 图元类名（不是点位语义！）
  "type": "svg",                  // svg | vue | text | line …（照范例同类图元抄）
  "tag": "ah-zone-frame",         // 图元类 id（见 §3 目录）
  "binfo": { "angle": 0, "width": 1376, "height": 600, "left": 16, "top": 104 },
  "props": { },                   // 按图元类给（见 §3）
  "binds": [ ]                    // 数据绑定（见 §4）
}
```

- 1080P 可读性基线：正文文字 12–14px（范例 `solar-pv` 的字号常量按设计画布 ×0.9）。
- 三个**角色属性**驱动动画：`props.animation.val`（运行位，>0.5 转/开）、`props.h.val`（液位 0–100）、
  `props.text.val`（读数）。
- 连线用 `sys-line`（`type: 'sys-line'`），`props.medium: 'electricity' | 'water' | 'gas'` 控制流动介质，
  两端 `bind_anchors` 绑**本画面已投影的设备图元 id**。

## 3. 图元目录（包内 57 类；完整清单见 `web/hmi` 运行页左侧面板）

高频类（九屏在用，props 已从范例归纳）：

| 图元 id | 用途 | 关键 props |
|---|---|---|
| `ah-kpi-card` | KPI 读数卡 | `label / value / unit / precision / prio / quality / fill` |
| `ah-gauge-pressure` | 压力表盘 | `value / min / max / alarm`（指针角=f(value)） |
| `ah-trend-chart` | 趋势图 | `points`（JSON 数组：field/ln/color） |
| `ah-alarm-badge` | 报警徽标 | 绑 bool/告警点位 |
| `ah-push-button` | 操作按钮 | 默认事件 `$rsiot.send(devid,tag,value)` |
| `ah-zone-frame` | 区域框 | `fill / title` |
| `ah-pump / ah-fan / ah-motor / ah-agitator` | 旋转设备 | `animation.val` 转速驱动 |
| `ah-tank` / `ah-level-gauge` | 罐/液位 | `h.val` 0–100 |
| `ah-valve-*`（ball/butterfly/gate/check/safety/solenoid） | 阀门 | `fill` 状态色 / `open` |
| `ah-status-badge / ah-digital-display / ah-value-block` | 状态/读数 | 绑点位直写 |
| `sys-line` | 管线（流动动画） | `medium` + `bind_anchors` |
| `text-vue`（type） | 文本 | `text.val` |
| 行业包：`pi-pump-metering / pi-valve-ball / ah-inverter / ah-solar-array / ah-transformer / ah-conveyor / ah-gravity-filter / ah-air-blower / ah-power-meter…` | 行业件 | 见运行页面板 |

## 4. 数据绑定（`binds[]`）

```json
{ "id": "bd-…", "pel_id": "<图元id>", "bind_id": "plant_demo.tank_level",
  "bind_name": "tank_level", "bind_attr": "props.text.val", "bind_mapping": [], "triggers": [] }
```

- `bind_id` = `<devid>.<tag>`；`bind_attr` = 要驱动的 props 路径（`props.value.val` / `props.text.val` /
  `props.animation.val` / `props.h.val`…）。
- 可用点位查询：MCP `rsiot_list_effective_tags`（**返回 desc/unit/量程——生成文案直接用**，见 §5）、
  `rsiot_list_devreg`（有哪些设备）、`rsiot_read_tags`（当前值）；仿真器侧 `GET /api/sim/model`。

## 5. 点位语义（中文名 / 单位 / 量程）——**先查再写**

本包首启灌库时已把 **206/383 个点位**写入了 `desc`（中文名，来自 HMI 生成器与画面文档的权威文案）
与 `unit`（工程单位）：

- 查询：`rsiot_list_effective_tags`（MCP）或 `GET /api/v1/tags`（REST）→ 每条含
  `desc / unit / history / deadband / _source`。
- `desc` 为空的点位（剩余 ~177 个低频点）：语义去**同设备的画面范例**找——`rsiot_get_hmi_doc` 打开
  同设备的九屏画面，看绑定该点的图元文案；**不要臆造**，留空 label 或复用 devid+tag。
- 典型样例：`plant_demo.tank_level → "TK-101 液位"`、`pv_model.inv1_kw → "1# 逆变器 AC 功率" (kW)`。

## 6. 3D 同步（twin3d）

在**设备图元**（id = devid）上加顶层 `twin3d` 字段，运行页即并排渲染 3D：

```json
"twin3d": { "label": "1# 逆变器", "model": "pv-inverter", "orientation": 0, "yawDeg": 0,
            "offset": [0,0,0], "extents": 2.0, "hidden": false }
```

模型键目录（包内内置；`dedicated` = 专属形状，`family` = 通用近似形）：

| 类别 | 键 |
|---|---|
| 阀（dedicated） | `valve:ball / valve:butterfly / valve:safety / valve:solenoid / valve:gate / valve:check` |
| 旋转机械（family） | `pump`（离心泵）/ `fan` / `motor` / `agitator` / `compressor` |
| 容器/仪表（family） | `tank`（立式容器，液位 0–100）/ `instrument`（立柱式仪表） |
| 电力（dedicated） | `power-meter` / `pv-transformer` / `pv-breaker` / `pv-busbar` |
| 新能源（dedicated） | `pv-array` / `pv-inverter` / `pv-battery` / `wt-turbine`（三叶风机，随 `animation.val` 旋转） |
| 水务（dedicated） | `tank-horizontal`（卧式罐）/ `gravity-filter`（重力滤池）/ `air-blower`（罗茨鼓风机）/ `flow-meter` |
| 其他 | `cabinet`（电气柜 GLB）/ `forma-bracket`（GLB 支架）/ `valve:control`（控制阀通用） |

映射优先级（运行页自动判定）：图元 `twin3d.model`（覆写）> 图元类映射 > `tag` 兜底。
**没有专用模型时的组合配方**见 §7。

## 7. 场景配方：无专用模型时怎么搭（例：离心式冷水机组）

冷站没有专用 chiller 模型（内置目录无此键）。两种可行路径：

1. **组合近似**（当前包即可）：主机 = `cabinet`（GLB 电气柜，铰链门），冷媒/冷却水管 = `sys-line`
   （`medium: 'water'`，流动动画由泵运行位驱动），冷冻/冷却泵 = `ah-pump`+`pump`，冷却塔风机 =
   `ah-fan`+`fan`，补水箱 = `ah-tank`+`tank`（液位绑定），进出水温度 = `instrument`（挂 2 个）。
   2D 侧配 `ah-kpi-card`（COP/负荷）+ `ah-trend-chart`（供回水温度）+ `ah-alarm-badge`。
   参考范例：`wtp-overview`（同为「多设备 + 管线流动 + 液位」的组合场景）。
2. **提专用模型**（要改 hmi-studio-v2 仓并重编前端，超出便携包配置能力）：走 `wt-turbine` /
   pv 系列同款 img2threejs 管线，产物进 `public/models/`，`MODEL_CATALOG` 加 `chiller` 条目。
   向仓库维护者提出需求即可。

## 8. 自查清单（PUT 之前）

- [ ] 文档 ≤128 KiB；`json[]` 图元 id 唯一
- [ ] 每个设备图元 id = devid；连线 `bind_anchors` 指向本画面已有图元
- [ ] 文案来自 `rsiot_list_effective_tags` 的 `desc`（或画面范例对照），没有臆造
- [ ] `bind_attr` 指向的 props 路径在该图元类上存在（对照 §3 表或范例同类图元）
- [ ] 修改已有画面带了 `if_version`
- [ ] PUT 后用 `rsiot_get_hmi_doc` 回读，抽 2 个绑定核对 `bind_id` 拼写
