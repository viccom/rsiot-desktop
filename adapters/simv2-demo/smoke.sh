#!/usr/bin/env bash
# simulator-v2 演示适配包的运行探针：全部经单口宿主访问（浏览器看到的就是这些 URL）。
# Linux 冒烟（smoke-package.sh 注入 BASE_URL / PKG / SMOKE_LIB）与 Windows 真机清单共用本文件。
source "${SMOKE_LIB:?需要 SMOKE_LIB（由 smoke-package.sh 注入）}"

echo "[simv2-demo] 外壳页与统一入口（整站反代到 demo-host）"
http GET /__shell
body_has '<title>'
http GET /
body_has 'simulator-v2 + HMI'                             "demo-host 首页（不在顶栏导航，HTTP 上仍可达）"
http GET /hmi/
body_has 'name="simulator-console-url" content="/simulator/"'   "HMI 入口（demo-host 注入的导航 meta）"
http GET /hmi/assets/app.js 404                           "带扩展名却不存在的文件不回落 SPA"
http GET /simulator/
body_has 'simulator-v2 console'                           "仿真器控制台（demo-host 反代）"

echo "[simv2-demo] 演示登录与 HMI 演示 API（demo-host 的内存实现；任意非空口令）"
http POST /api/gw/login 200 '{"user_id":"admin","pass":"demo"}'
body_has '"token":"demo-token"'
header_has 'set-cookie: webhmi_session=demo-token'         "演示会话 cookie"
http POST /api/gw/login 401 '{"user_id":"admin","pass":""}'   # 空口令被拒
http GET /api/rsiot/api/v1/screens 200
body_has '"plant-demo"'                                     "演示画面：净水工艺"
body_has '"solar-pv"'                                       "演示画面：光伏光储"
http GET /api/rsiot/api/v1/screens/plant-demo 200
http GET /api/rsiot/api/v1/screens/no-such-screen 404

echo "[simv2-demo] 仿真器（demo-host 转发到 simulator）"
http GET /api/v1/model
body_has '"devices"'
http POST /api/v1/user/login 200 '{"user_id":"admin","pass":"demo"}'   # 仿真器自己的演示登录
sse '/api/v1/values/stream?interval=200' 3 6              "实时值 SSE 两跳透传"

echo "[simv2-demo] 宿主保留路径与 API 命名空间"
http GET /__ctl/snapshot 200
body_has 'simulator-v2 + HMI 演示'                         "外壳页读到的标题来自 console.toml 的 [app].title"
http GET /api/nope/thing 404                              "未知 API 不回落页面"
