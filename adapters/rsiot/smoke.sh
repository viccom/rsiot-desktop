#!/usr/bin/env bash
# rs-iot 适配包的运行探针：全部经单口宿主访问（浏览器看到的就是这些 URL）。
# Linux 冒烟（smoke-package.sh 注入 BASE_URL / PKG / SMOKE_LIB）与 Windows 真机清单共用本文件。
source "${SMOKE_LIB:?需要 SMOKE_LIB（由 smoke-package.sh 注入）}"

echo "[rs-iot] 外壳页与三套前端"
http GET /__shell
body_has '<title>'
http GET /
body_has 'rs-iot 管理台'                                    "管理台 SPA 入口"
http GET /hmi/
body_has '/hmi/assets/'                                     "HMI 入口（base=/hmi/）"
http GET /sim/
body_has 'simulator-v2 console'                             "协议仿真台入口"

echo "[rs-iot] 登录与鉴权（rs-iot 核心，经 /api/rsiot 与 /api/gw/login 反代）"
http GET /api/rsiot/api/v1/screens 401                      "未登录访问受保护接口"
http POST /api/gw/login 200 '{"user_id":"admin","pass":"admin"}'
body_has '"token"'                                          "固定口令 admin/admin 换到 token"
header_has 'set-cookie: token='                             "会话 cookie（同源共享）"
TOKEN="$(json_get 'd["token"]')"
AUTH=(-H "Authorization: Bearer $TOKEN")

echo "[rs-iot] 演示工程已播种（post_start 钩子 rsiot-init seed）"
http GET /api/rsiot/api/v1/screens 200 "" "${AUTH[@]}"
for screen in plant-demo solar-pv genset energy-meters pump-vsd packaging-line wtp-overview wtp-filtration wtp-highlift; do
  body_has "\"$screen\"" "九屏画面之一"
done
http GET /api/rsiot/api/v1/rtdatas 200 "" "${AUTH[@]}"

echo "[rs-iot] 仿真器（经 /api/sim 反代，strip + add_prefix /api/v1）"
http GET /api/sim/model 200                              # strip /api/sim → 补 /api/v1 → 仿真器 /api/v1/model
body_has '"devices"'                                         "仿真器模型"
http GET /api/sim/values 200
sse '/api/sim/values/stream?interval=200' 3 6        "实时值 SSE 逐帧透传"

echo "[rs-iot] Agent 接入面（MCP / REST / accesskey）"
check "agent 钩子写出 agent-access.json" test -f "$PKG/data/agent-access.json"
check "rsiot-init agent 子命令存在" grep -q -a "agent-access.json" "$PKG/bin/rsiot-init"
AK="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["access_key"])' "$PKG/data/agent-access.json" 2>/dev/null)"
if [[ -n "$AK" ]]; then
  http GET /api/rsiot/api/v1/sysinfo 200 "" -H "X-Access-Key: $AK"    # accesskey 已生效（免登录只读）
  http GET /api/rsiot/api/v1/sysinfo 401                              # 无凭据仍被拒（鉴权面未被破坏）
fi

echo "[rs-iot] 未知 API 命名空间不回落 SPA"
http GET /api/nope/thing 404
