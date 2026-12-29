#!/usr/bin/env bash
# 组装便携包：壳（可选）+ rsiotctl + webapp-host + bin/{rs-iot,simulator} + web/ + console.toml。
#
# 用法：packaging/build-package.sh [--platform linux|windows] [--out <dir>] [--zip]
# 输入（缺省取本机各仓 release 产物）：
#   RSIOT_BIN      rs-iot 二进制（Linux 缺省 ../rs-iot/target/release/rs-iot）
#   SIMULATOR_BIN  simulator 二进制（缺省 ../simulator-v2/target/release/simulator；缺失则不打包，
#                  console.toml 中 simulator 条目仍保留，doctor 会标 missing）
#   SHELL_BIN      Tauri 壳二进制（可选；Linux 由 build-tauri-linux.sh、Windows 由 build-tauri-windows.sh 产出）
# 本仓 rsiotctl / webapp-host 用 cargo build --release 现编（JOBS 可调）。
#
# 产物：<out>/rsiot-desktop/ 目录（含 buildinfo.txt：每文件 sha256 + 来源 commit），
#       --zip 时再打 <out>/rsiot-desktop-<platform>-<date>.zip。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
PLATFORM="linux"
OUT=""
ZIP=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --platform) PLATFORM="$2"; shift 2 ;;
    --out) OUT="$2"; shift 2 ;;
    --zip) ZIP=1; shift ;;
    *) echo "未知参数 $1" >&2; exit 2 ;;
  esac
done
case "$PLATFORM" in
  linux) EXT="" ;;
  windows) EXT=".exe" ;;
  *) echo "不支持 PLATFORM=$PLATFORM" >&2; exit 2 ;;
esac
OUT="${OUT:-$ROOT/dist/$PLATFORM}"
PKG="$OUT/rsiot-desktop"
JOBS="${JOBS:-2}"
RSIOT_BIN="${RSIOT_BIN:-$WORKSPACE/rs-iot/target/release/rs-iot$EXT}"
SIMULATOR_BIN="${SIMULATOR_BIN:-$WORKSPACE/simulator-v2/target/release/simulator$EXT}"
SHELL_BIN="${SHELL_BIN:-}"

for required in "$RSIOT_BIN"; do
  [[ -f "$required" ]] || { echo "缺少输入二进制：$required（可用 RSIOT_BIN 指定）" >&2; exit 1; }
done
[[ -f "$SIMULATOR_BIN" ]] || { echo "提示：未找到 simulator（$SIMULATOR_BIN），包内不含仿真器" >&2; SIMULATOR_BIN=""; }
[[ -n "$SHELL_BIN" && -f "$SHELL_BIN" ]] || { [[ -n "$SHELL_BIN" ]] && echo "提示：SHELL_BIN 不存在，包内不含桌面壳" >&2; SHELL_BIN=""; }

echo "[package] cargo build --release rsiotctl + webapp-host"
(cd "$ROOT" && cargo build -j "$JOBS" --release -p rsiot-desktop-core -p webapp-host)
HOST_BIN="$ROOT/target/release/webapp-host$EXT"
CTL_BIN="$ROOT/target/release/rsiotctl$EXT"

python3 - "$PKG" <<'PY'
import shutil, sys
shutil.rmtree(sys.argv[1], ignore_errors=True)
PY
mkdir -p "$PKG/bin" "$PKG/web"

cp "$CTL_BIN" "$PKG/rsiotctl$EXT"
cp "$HOST_BIN" "$PKG/webapp-host$EXT"
cp "$RSIOT_BIN" "$PKG/bin/rs-iot$EXT"
[[ -n "$SIMULATOR_BIN" ]] && cp "$SIMULATOR_BIN" "$PKG/bin/simulator$EXT"
[[ -n "$SHELL_BIN" ]] && cp "$SHELL_BIN" "$PKG/rsiot-desktop$EXT"
# 前端副本（与仓库同步后的 web/ 一致；需要刷新先跑 packaging/sync-web.sh）
rsync -a --delete "$ROOT/web/" "$PKG/web/"
cp "$ROOT/packaging/console.toml" "$PKG/console.toml"
# 仿真器演示模型：HMI 因果演示画面（净水/光伏）依赖这份 plant + Lua 脚本；
# 端口按 D2 改写为 21030（与 console.toml 的 simulator_base 一致）。
SIM_EXAMPLES="$WORKSPACE/simulator-v2/examples"
if [[ -n "$SIMULATOR_BIN" ]]; then
  [[ -f "$SIM_EXAMPLES/plant-demo.yaml" ]] || { echo "缺少 $SIM_EXAMPLES/plant-demo.yaml" >&2; exit 1; }
  mkdir -p "$PKG/scripts"
  sed -E 's/^(\s*bind:\s*)"127\.0\.0\.1:[0-9]+"/\1"127.0.0.1:21030"/' \
    "$SIM_EXAMPLES/plant-demo.yaml" > "$PKG/plant.demo.yaml"
  grep -q 'bind: "127.0.0.1:21030"' "$PKG/plant.demo.yaml" \
    || { echo "plant.demo.yaml 端口改写失败（未找到 rest.bind）" >&2; exit 1; }
  cp "$SIM_EXAMPLES"/scripts/plant_demo.lua "$SIM_EXAMPLES"/scripts/pv_model.lua "$PKG/scripts/"
fi
cp "$ROOT/README.md" "$PKG/README.md"
cp "$ROOT/NOTICE.md" "$PKG/NOTICE.md"
: > "$PKG/portable.marker"   # 便携模式：数据落包根 ./data

git_of() { git -C "$1" rev-parse --short HEAD 2>/dev/null || echo unknown; }
{
  echo "rsiot-desktop portable package ($PLATFORM) built $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "rsiot-desktop commit: $(git_of "$ROOT")"
  echo "rs-iot commit:        $(git_of "$WORKSPACE/rs-iot")"
  echo "simulator-v2 commit:  $(git_of "$WORKSPACE/simulator-v2")"
  echo "hmi-studio-v2 commit: $(git_of "$WORKSPACE/hmi-studio-v2")"
  echo "build: cargo build --release -p rsiot-desktop-core -p webapp-host (rustc $(rustc --version | cut -d' ' -f2))"
  echo "inputs: RSIOT_BIN=$RSIOT_BIN SIMULATOR_BIN=${SIMULATOR_BIN:-<none>} SHELL_BIN=${SHELL_BIN:-<none>}"
  echo "simulator demo: plant.demo.yaml <- simulator-v2/examples/plant-demo.yaml (rest.bind → 21030) + scripts/{plant_demo,pv_model}.lua"
  echo "web/: admin=$(git_of "$WORKSPACE/rs-iot") hmi=$(git_of "$WORKSPACE/hmi-studio-v2") sim=$(git_of "$WORKSPACE/simulator-v2") (sync $(date -r "$ROOT/web/sim/index.html" +%Y-%m-%d))"
  echo
  echo "sha256:"
  (cd "$PKG" && find . -type f ! -name buildinfo.txt | sort | xargs sha256sum)
} > "$PKG/buildinfo.txt"

echo "[package] 便携包：$PKG（$(du -sh "$PKG" | cut -f1)）"
if [[ "$ZIP" == 1 ]]; then
  mkdir -p "$OUT"
  ZIP_FILE="$OUT/rsiot-desktop-$PLATFORM-$(date +%Y%m%d).zip"
  rm -f "$ZIP_FILE"
  (cd "$OUT" && zip -qr "$ZIP_FILE" rsiot-desktop)
  echo "[package] zip：$ZIP_FILE（$(du -h "$ZIP_FILE" | cut -f1)）"
fi

# 交付字节 = 测过字节：包内 rsiotctl doctor 必须通过（缺程序/端口/可写性）
echo "[package] doctor（包内）"
if [[ "$PLATFORM" == linux ]]; then
  (cd "$PKG" && ./rsiotctl doctor || { echo "包内 doctor 失败" >&2; exit 1; })
else
  echo "windows 包需在 Windows 上运行 rsiotctl doctor 验证"
fi
