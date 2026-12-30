#!/usr/bin/env bash
# rs-iot 适配包：只属于本适配包的打包期静态门禁 + buildinfo 附加行。
# 通用门禁（平台格式/新鲜度/标记/形状/配置可加载）在 packaging/verify-package-shape.sh，这里不重复。
#
# 契约（由 packaging/build-package.sh 在载荷落位之后、通用门禁之前调用并注入环境变量）：
#   PKG 包目录   STAGE 暂存目录（本脚本向 $STAGE/buildinfo.txt 追加行）   PLATFORM   ROOT   WORKSPACE
set -euo pipefail
: "${PKG:?}" "${STAGE:?}" "${ROOT:?}" "${WORKSPACE:?}"

[[ -f "$PKG/seed/ninescreen/manifest.json" ]] \
  || { echo "缺 seed/ninescreen/manifest.json（先跑 packaging/gen-seed.sh 并提交产物）" >&2; exit 1; }

grep -q "hmi-nine-screen-demo" "$PKG/simulator/plant.demo.yaml" \
  || { echo "simulator/plant.demo.yaml 缺失或非九屏（rest.bind 应为 127.0.0.1:21030）" >&2; exit 1; }

# 只认旧布局的**特征文件**：rs-iot 核心运行期会在包根建 scripts/_lib/（Lua 共享库，rs-iot 自身约定），
# 裸目录名 scripts 会误报。
for stray in "plant.demo.yaml" "scripts/plant_demo.lua"; do
  [[ -e "$PKG/$stray" ]] && { echo "包根残留旧布局 $stray（应在 simulator/）" >&2; exit 1; }
done

git_of() {
  local head dirty
  head="$(git -C "$1" rev-parse --short HEAD 2>/dev/null || { echo unknown; return; })"
  dirty="$(git -C "$1" status --porcelain 2>/dev/null | head -1)"
  [[ -n "$dirty" ]] && head="$head-dirty"
  printf '%s' "$head"
}

SEED_SUMMARY="$(python3 - "$PKG/seed/ninescreen/manifest.json" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
print(f"{len(m['models'])} models / {len(m['devices'])} devices / {len(m['instances'])} instances / {len(m['screens'])} screens")
PY
)"

{
  echo "simulator demo: simulator/plant.demo.yaml <- simulator-v2/examples/plant-demo-ninescreen.yaml (7 devices; rest 21030; slaves modbus 25020 / opcua 24840 / iec104 24104) + simulator/scripts/{plant_demo,pv_model,genset_model,meters_model,vsd_model,packaging_model,wtp}.lua"
  echo "demo seed: $SEED_SUMMARY <- packaging/gen-seed.sh"
  echo "  点位语义：seed 灌库时写入 desc/unit（gen-seed ← extract-point-meta.py ← hmi-studio-v2 画面源），"
  echo "  Agent 经 rsiot_list_effective_tags / GET /api/v1/tags 查询；画面创作指南在包内 HMI-AUTHORING.md。"
  echo "agent: MCP 已编入 rs-iot（feature mcp，默认开启；92 工具，stdio：bin\\rs-iot.exe mcp）；"
  echo "  agent 钩子（post_start）设演示 accesskey（[vars.rsiot].agent_access_key）并写 data\\agent-access.json；"
  echo "  客户端配置与 REST 对照见包内 AGENT.md。simulator/HMI 无 MCP：经宿主同源 REST（/api/sim、/api/rsiot）。"
  echo "rs-iot features: ${RSIOT_FEATURES:-<未声明；见调用方构建命令>}"
  echo "web/: admin=$(git_of "$WORKSPACE/rs-iot") hmi=$(git_of "$WORKSPACE/hmi-studio-v2") sim=$(git_of "${SIMULATOR_REPO:-$WORKSPACE/simulator-v2}") (sync $(date -r "$ROOT/web/sim/index.html" +%Y-%m-%d))"
} >> "$STAGE/buildinfo.txt"
