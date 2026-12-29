#!/usr/bin/env bash
# 生成演示工程种子 seed/<name>/（提交入仓；便携包原样拷贝，首启由 rsiotctl 回放灌库）。
#
# 用法：packaging/gen-seed.sh [name=ninescreen]
# 输入：
#   ../simulator-v2/examples/plant-demo-ninescreen.yaml   → 建库计划（scripts/provision-rsiot-ninescreen.py --emit）
#   ../hmi-studio-v2/src/screen-assets/*.ts               → 九屏画面文档（该仓 esbuild 打包后执行）
# 改了 plant 点表 / 画面生成器后重跑本脚本并提交产物；便携包构建不再依赖 node/python。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
NAME="${1:-ninescreen}"
SIM_REPO="${SIMULATOR_REPO:-$WORKSPACE/simulator-v2}"
HMI_REPO="${HMI_REPO:-$WORKSPACE/hmi-studio-v2}"
OUT="$ROOT/seed/$NAME"

[[ -f "$SIM_REPO/examples/plant-demo-ninescreen.yaml" ]] || { echo "缺少 $SIM_REPO/examples/plant-demo-ninescreen.yaml" >&2; exit 1; }
[[ -f "$HMI_REPO/src/screen-assets/solar-pv.ts" ]] || { echo "缺少 $HMI_REPO/src/screen-assets/solar-pv.ts" >&2; exit 1; }
[[ -d "$HMI_REPO/node_modules/esbuild" ]] || { echo "缺少 $HMI_REPO/node_modules/esbuild（先在 hmi-studio-v2 装依赖）" >&2; exit 1; }

mkdir -p "$OUT"
PLAN="$(mktemp -t rsiot-seed-plan.XXXXXX.json)"
trap 'rm -f "$PLAN"' EXIT
python3 "$SIM_REPO/scripts/provision-rsiot-ninescreen.py" --emit "$PLAN"
# 只保留本次生成的画面文件（生成器集合变化时旧 slug 不残留）
find "$OUT/screens" -type f -name '*.json' -delete 2>/dev/null || true
node "$ROOT/packaging/gen-seed.mjs" "$OUT" "$PLAN" "$HMI_REPO"
echo "gen-seed: 完成 → $OUT"
