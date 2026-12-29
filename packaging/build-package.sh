#!/usr/bin/env bash
# 组装便携包：包根只留壳 rsiot-desktop.exe（可选）+ console.toml；其余可执行全在 bin/
# （rsiotctl / webapp-host / rs-iot / simulator，未来托管后台程序同置）；仿真器配置在 simulator/。
#
# 用法：packaging/build-package.sh [--platform linux|windows] [--out <dir>] [--zip]
# 输入（缺省取本机各仓 release 产物）：
#   RSIOT_BIN      rs-iot 二进制（Linux 缺省 ../rs-iot/target/release/rs-iot）
#   SIMULATOR_BIN  simulator 二进制（缺省 ../simulator-v2/target/release/simulator；缺失则不打包，
#                  console.toml 中 simulator 条目仍保留，doctor 会标 missing）
#   SHELL_BIN      Tauri 壳二进制（可选；Linux 由 build-tauri-linux.sh、Windows 由 build-tauri-windows.sh 产出）
#   WINDOWS_TARGET 交叉目标（缺省 x86_64-pc-windows-msvc，需 cargo-xwin + llvm-rc）
# 本仓 rsiotctl / webapp-host 现编：linux 用 cargo build，windows 用 cargo xwin（避免把 ELF 打进 .exe 包）；
# 所有输入/产出二进制按 `file` 校验平台格式，不符即失败。
#
# 产物：<out>/rsiot-desktop/ 目录（含 buildinfo.txt：每文件 sha256 + 来源 commit），
#       --zip 时再打 <out>/rsiot-desktop-<platform>-<date>.zip。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE="${RSIOT_WORKSPACE:-$(cd "$ROOT/.." && pwd)}"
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
# 归一化为绝对路径：zip 步骤会 cd 进 $OUT，相对路径在那之后会失效（2026-12-29 实测踩到）
OUT="$(realpath -m "$OUT")"
PKG="$OUT/rsiot-desktop"
JOBS="${JOBS:-2}"
WINDOWS_TARGET="${WINDOWS_TARGET:-x86_64-pc-windows-msvc}"
RSIOT_BIN="${RSIOT_BIN:-$WORKSPACE/rs-iot/target/release/rs-iot$EXT}"
SIMULATOR_BIN="${SIMULATOR_BIN:-$WORKSPACE/simulator-v2/target/release/simulator$EXT}"
# 二进制来源仓（记录 commit 用）：主检出有未提交改动时，可指向干净的 worktree，
# 避免 buildinfo 把"别人未提交的字节"记成已提交版本。
SIM_REPO="${SIMULATOR_REPO:-$WORKSPACE/simulator-v2}"
# 打进包里的 simulator 是按哪个 feature 面编的（逗号/空格分隔；default = simulator crate 的 default）。
# 打包期用它静态核对 plant.demo.yaml 需要的协议/能力是否都编进去了（见下方门禁）。
SIMULATOR_FEATURES="${SIMULATOR_FEATURES:-default}"
SHELL_BIN="${SHELL_BIN:-}"

for required in "$RSIOT_BIN"; do
  [[ -f "$required" ]] || { echo "缺少输入二进制：$required（可用 RSIOT_BIN 指定）" >&2; exit 1; }
done
[[ -f "$SIMULATOR_BIN" ]] || { echo "提示：未找到 simulator（$SIMULATOR_BIN），包内不含仿真器" >&2; SIMULATOR_BIN=""; }
[[ -n "$SHELL_BIN" && -f "$SHELL_BIN" ]] || { [[ -n "$SHELL_BIN" ]] && echo "提示：SHELL_BIN 不存在，包内不含桌面壳" >&2; SHELL_BIN=""; }

# 本仓两个可执行文件必须与目标平台一致：windows 档用 cargo-xwin 交叉编译，
# 否则会把 Linux ELF 打进 .exe 包里（2026-12-29 实测踩到）。
if [[ "$PLATFORM" == windows ]]; then
  BUILD_CMD="cargo xwin build --release --target $WINDOWS_TARGET -p rsiot-desktop-core -p webapp-host"
  echo "[package] $BUILD_CMD"
  (cd "$ROOT" && cargo xwin build --release --target "$WINDOWS_TARGET" -j "$JOBS" \
    --target-dir "$ROOT/target/tauri-windows" -p rsiot-desktop-core -p webapp-host)
  BUILD_DIR="$ROOT/target/tauri-windows/$WINDOWS_TARGET/release"
else
  BUILD_CMD="cargo build --release -p rsiot-desktop-core -p webapp-host"
  echo "[package] $BUILD_CMD"
  (cd "$ROOT" && cargo build -j "$JOBS" --release -p rsiot-desktop-core -p webapp-host)
  BUILD_DIR="$ROOT/target/release"
fi
HOST_BIN="$BUILD_DIR/webapp-host$EXT"
CTL_BIN="$BUILD_DIR/rsiotctl$EXT"

# rsiot-init：rs-iot 适配包的初始化工具（Go 单二进制、仅标准库；CGO 关闭可静态交叉）。
GO_BIN="${GO_BIN:-go}"
GOOS_TARGET=linux
[[ "$PLATFORM" == windows ]] && GOOS_TARGET=windows
INIT_BIN="$ROOT/target/go/rsiot-init$EXT"
mkdir -p "$ROOT/target/go"
echo "[package] go build rsiot-init ($GOOS_TARGET/amd64)"
(cd "$ROOT/adapters/rsiot/rsiot-init" && CGO_ENABLED=0 GOOS="$GOOS_TARGET" GOARCH=amd64 \
  "$GO_BIN" build -trimpath -o "$INIT_BIN" .)

# 交付字节 = 测过字节：每个输入/产出二进制都得是目标平台的格式。
verify_platform() {
  local kind="$1" path="$2"
  [[ -f "$path" ]] || return 0
  local info
  info="$(file -b "$path")"
  case "$PLATFORM" in
    windows)
      [[ "$info" == PE32* || "$info" == *"(DLL)"* ]] \
        || { echo "$kind 不是 Windows 可执行文件：$path → $info" >&2; exit 1; }
      ;;
    linux)
      [[ "$info" == ELF* ]] \
        || { echo "$kind 不是 Linux 可执行文件：$path → $info" >&2; exit 1; }
      ;;
  esac
  echo "[package] $kind: $(basename "$path") ($info)" | head -c 160; echo
}
verify_platform "rsiotctl" "$CTL_BIN"
verify_platform "webapp-host" "$HOST_BIN"
verify_platform "rsiot-init" "$INIT_BIN"
verify_platform "rs-iot" "$RSIOT_BIN"
verify_platform "simulator" "$SIMULATOR_BIN"
verify_platform "shell" "$SHELL_BIN"

python3 - "$PKG" <<'PY'
import shutil, sys
shutil.rmtree(sys.argv[1], ignore_errors=True)
PY
mkdir -p "$PKG/bin" "$PKG/web"

# 包根唯一可执行文件 = 壳；其余可执行一律 bin/（2026-12-29 用户裁决，verify-package-shape.sh 锁定）
cp "$CTL_BIN" "$PKG/bin/rsiotctl$EXT"
cp "$HOST_BIN" "$PKG/bin/webapp-host$EXT"
cp "$INIT_BIN" "$PKG/bin/rsiot-init$EXT"
cp "$RSIOT_BIN" "$PKG/bin/rs-iot$EXT"
[[ -n "$SIMULATOR_BIN" ]] && cp "$SIMULATOR_BIN" "$PKG/bin/simulator$EXT"
[[ -n "$SHELL_BIN" ]] && cp "$SHELL_BIN" "$PKG/rsiot-desktop$EXT"
# 前端副本（与仓库同步后的 web/ 一致；需要刷新先跑 packaging/sync-web.sh）
rsync -a --delete "$ROOT/web/" "$PKG/web/"
cp "$ROOT/packaging/console.toml" "$PKG/console.toml"
# 宿主同源外壳页（顶层直载；与 HMI/管理台同源 → 无跨站 cookie 问题）
mkdir -p "$PKG/shell"
cp "$ROOT/webapp-host/assets/shell/"{index.html,app.js,app.css,bootstrap.html,bootstrap.js,bootstrap.css} "$PKG/shell/"
# DMP token：环境变量注入（不提交公开仓）；未设则删除占位行（DMP 回落「未配置」）。
if [[ -n "${RSIOT_DMP_TOKEN:-}" ]]; then
  python3 - "$PKG/console.toml" "$RSIOT_DMP_TOKEN" <<'PY'
import sys, pathlib
path, token = sys.argv[1], sys.argv[2]
p = pathlib.Path(path); t = p.read_text()
assert "__RSIOT_DMP_TOKEN__" in t, "console.toml 缺 DMP token 占位符"
p.write_text(t.replace("__RSIOT_DMP_TOKEN__", token))
PY
else
  python3 - "$PKG/console.toml" <<'PY'
import sys, pathlib
p = pathlib.Path(sys.argv[1]); t = p.read_text()
# 删除整行 devmodel_catalog_token = "__RSIOT_DMP_TOKEN__"
out = [ln for ln in t.splitlines() if "__RSIOT_DMP_TOKEN__" not in ln]
p.write_text("\n".join(out) + "\n")
PY
  echo "[package] 提示：未设 RSIOT_DMP_TOKEN，包内 console.toml 不带 DMP token（云端市场 DMP 显示未配置）" >&2
fi
# 仿真器演示模型：九屏行业场景（7 因果设备 / Modbus+OPC UA+IEC104 从站）——HMI 九屏画面的数据源。
# 归 simulator/ 子目录（plant + scripts 同住；console.toml 的 simulator cwd 指向它）。
# 原样拷贝（rest.bind 已是 21030 = console.toml 的 host.upstreams.sim；从站端口 25020/24840/24104 与
# seed/ninescreen 的实例 endpoint 逐点对齐）。**不要**对全文 bind 做端口改写——那会把 Modbus
# 从站也改成 21030 与 REST 撞车（2026-12-29 审查发现）；端口漂移在这里断言失败。
SIM_EXAMPLES="$SIM_REPO/examples"
DEMO_PLANT="$SIM_EXAMPLES/plant-demo-ninescreen.yaml"
DEMO_SCRIPTS=(plant_demo pv_model genset_model meters_model vsd_model packaging_model wtp)
if [[ -n "$SIMULATOR_BIN" ]]; then
  [[ -f "$DEMO_PLANT" ]] || { echo "缺少 $DEMO_PLANT" >&2; exit 1; }
  mkdir -p "$PKG/simulator/scripts"
  cp "$DEMO_PLANT" "$PKG/simulator/plant.demo.yaml"
  grep -q 'rest: { enabled: true, bind: "127.0.0.1:21030"' "$PKG/simulator/plant.demo.yaml" \
    || { echo "simulator/plant.demo.yaml 的 rest.bind 不是 127.0.0.1:21030（与 console.toml host.upstreams.sim 不一致）" >&2; exit 1; }
  for lua in "${DEMO_SCRIPTS[@]}"; do
    [[ -f "$SIM_EXAMPLES/scripts/$lua.lua" ]] || { echo "缺少演示脚本 $SIM_EXAMPLES/scripts/$lua.lua" >&2; exit 1; }
    cp "$SIM_EXAMPLES/scripts/$lua.lua" "$PKG/simulator/scripts/"
  done
  # 门禁：包内 plant 需要的协议/能力 feature 必须 ⊆ 声明的 simulator feature 面。
  # 背景（2026-12-29 Windows 实测）：包内 simulator.exe 曾按 rest,lua 裁剪，九屏 plant 的
  # iec104_server 一启动就报「driver iec104_server is not compiled in: iec104 over tcp (feature iec104)」。
  # 本机跑不了 .exe，无法运行时核对，只能在打包期按声明静态核对（映射同 simulator capability.rs）。
  # 运行期自检（Windows）：bin\simulator.exe check simulator\plant.demo.yaml。
  python3 - "$PKG/simulator/plant.demo.yaml" "$SIMULATOR_FEATURES" <<'PY' || exit 1
import re, sys
plant, declared = open(sys.argv[1], encoding="utf-8").read(), sys.argv[2]
DEFAULT = {"opcua", "modbus", "iec104", "rest", "lua"}
FULL = DEFAULT | {"modbus-rtu", "iec101", "pmu", "s7", "s7-ppi", "eip", "melsec", "fins", "dlms", "dlt645", "lua-io-serial"}
have = set()
for token in re.split(r"[,\s+]+", declared.strip()):
    if not token:
        continue
    if token == "default":
        have |= DEFAULT
    elif token == "full":
        have |= FULL
    else:
        have.add(token)
# 协议键（plant `protocol:`，serde lowercase）→ feature（capability.rs::feature_name）
PROTO = {"opcua": "opcua", "modbus": "modbus", "iec104": "iec104", "iec101": "iec101", "pmu": "pmu",
         "s7": "s7", "s7ppi": "s7-ppi", "eip": "eip", "melsec": "melsec", "fins": "fins", "dlms": "dlms", "dlt645": "dlt645"}
need = {}  # feature → 说明
lines = plant.splitlines()
# drivers 块：`drivers:` 到下一个顶格键
in_drv = False; drv = None; proto = None; serial = False; enabled = True
def flush():
    global drv, proto, serial, enabled
    if drv is not None and enabled and proto in PROTO:
        feat = "modbus-rtu" if (proto == "modbus" and serial) else PROTO[proto]
        need.setdefault(feat, []).append(drv)
    drv, proto, serial, enabled = None, None, False, True
for line in lines:
    if not line.strip() or line.lstrip().startswith("#"):
        continue
    indent = len(line) - len(line.lstrip())
    t = line.strip()
    if indent == 0:
        flush(); in_drv = (t == "drivers:")
        continue
    if in_drv:
        if indent == 2:
            flush(); drv = t.rstrip(":")
        elif indent >= 4 and drv is not None:
            if t.startswith("protocol:"):
                proto = t.split(":", 1)[1].strip().strip('"\'')
            elif t.startswith("enabled:"):
                enabled = t.split(":", 1)[1].strip() != "false"
            elif re.search(r"\btransport:\s*[\"']?rtu", t):
                serial = True
flush()
if re.search(r"^rest:\s*\{[^}]*enabled:\s*true", plant, re.M) or re.search(r"^rest:\s*\n(?:[^\n]*\n)*?\s{2}enabled:\s*true", plant, re.M):
    need.setdefault("rest", []).append("rest")
if re.search(r"^(scripts_root|\s+default_script):", plant, re.M):
    need.setdefault("lua", []).append("lua scripts")
missing = {f: v for f, v in need.items() if f not in have}
if missing:
    detail = "; ".join(f"feature {f} ← {', '.join(v)}" for f, v in sorted(missing.items()))
    sys.exit(f"simulator/plant.demo.yaml 需要的 simulator feature 未编进包（SIMULATOR_FEATURES={declared!r}）：{detail}\n"
             f"→ 用包含这些 feature 的 simulator 二进制重编（cargo xwin build -p simulator --features ...），或在 SIMULATOR_FEATURES 如实声明")
print(f"[package] simulator feature 门禁通过：plant 需要 {sorted(need)} ⊆ 声明 {sorted(have)}")
PY
fi
# 演示工程种子（提交物）：seed/<name>/manifest.json + screens/*.json，首启由 rsiotctl 回放灌库
#（模型/设备/实例/画面只补缺不覆盖）。与 simulator/plant.demo.yaml 的设备/从站端口由 core/tests/seed_manifest.rs 锁定。
SEED_SRC="$ROOT/seed"
[[ -d "$SEED_SRC" ]] || { echo "缺少 $SEED_SRC（先跑 packaging/gen-seed.sh 并提交产物）" >&2; exit 1; }
rsync -a --delete "$SEED_SRC/" "$PKG/seed/"
[[ -f "$PKG/seed/ninescreen/manifest.json" ]] || { echo "seed/ninescreen/manifest.json 缺失" >&2; exit 1; }
cp "$ROOT/README.md" "$PKG/README.md"
cp "$ROOT/NOTICE.md" "$PKG/NOTICE.md"
if [[ "$PLATFORM" == windows ]]; then
  # Windows 一键运行的说明（WebView2 Runtime、双击行为、口令轮换、排障）
  if [[ -f "$ROOT/packaging/README-WINDOWS.txt" ]]; then
    cp "$ROOT/packaging/README-WINDOWS.txt" "$PKG/README-WINDOWS.txt"
  else
    echo "提示：缺 packaging/README-WINDOWS.txt，包内不带 Windows 运行说明" >&2
  fi
fi
: > "$PKG/portable.marker"   # 便携模式：数据落包根 ./data

# commit + 工作树是否干净：包里的字节可能来自未提交改动，必须标出来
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
  echo "rsiot-desktop portable package ($PLATFORM) built $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "rsiot-desktop commit: $(git_of "$ROOT")"
  echo "rs-iot commit:        $(git_of "$WORKSPACE/rs-iot")"
  echo "simulator-v2 commit:  $(git_of "$SIM_REPO")"
  echo "hmi-studio-v2 commit: $(git_of "$WORKSPACE/hmi-studio-v2")"
  echo "build: $BUILD_CMD (rustc $(rustc --version | cut -d' ' -f2))"
  echo "go: $("$GO_BIN" version)"
  echo "inputs: RSIOT_BIN=$RSIOT_BIN SIMULATOR_BIN=${SIMULATOR_BIN:-<none>} SHELL_BIN=${SHELL_BIN:-<none>}"
  echo "simulator features: $SIMULATOR_FEATURES（打包期已静态核对 ⊇ simulator/plant.demo.yaml 所需；Windows 运行期自检：bin\\simulator.exe check simulator\\plant.demo.yaml）"
  echo "simulator demo: simulator/plant.demo.yaml <- simulator-v2/examples/plant-demo-ninescreen.yaml (7 devices; rest 21030; slaves modbus 25020 / opcua 24840 / iec104 24104) + simulator/scripts/{plant_demo,pv_model,genset_model,meters_model,vsd_model,packaging_model,wtp}.lua"
  echo "layout: root exe = rsiot-desktop only; bin/ = rsiotctl webapp-host rsiot-init rs-iot simulator; close_behavior = tray（× 最小化到托盘；全停靠托盘/面板「完全退出」/rsiotctl stop）；面板「停止全部」只停后台（宿主常驻）"
  echo "demo seed: $SEED_SUMMARY <- packaging/gen-seed.sh"
  echo "rs-iot features: ${RSIOT_FEATURES:-<未声明；见调用方构建命令>}"
  echo "web/: admin=$(git_of "$WORKSPACE/rs-iot") hmi=$(git_of "$WORKSPACE/hmi-studio-v2") sim=$(git_of "$SIM_REPO") (sync $(date -r "$ROOT/web/sim/index.html" +%Y-%m-%d))"
  echo
  echo "sha256:"
  (cd "$PKG" && find . -type f ! -name buildinfo.txt | sort | xargs sha256sum)
} > "$PKG/buildinfo.txt"

# 组装后核对交付字节（平台格式 + 新鲜度 + 源码标记）——复用过期产物在这里失败
echo "[package] 交付字节核对"
bash "$ROOT/packaging/verify-package-shape.sh" "$PKG" || { echo "包内二进制与源码不一致，拒绝交付" >&2; exit 1; }

echo "[package] 便携包：$PKG（$(du -sh "$PKG" | cut -f1)）"
if [[ "$ZIP" == 1 ]]; then
  mkdir -p "$OUT"
  ZIP_FILE="$OUT/rsiot-desktop-$PLATFORM-$(date +%Y%m%d).zip"
  # 先删旧包：zip 默认是「追加/更新」，留着上一次的包会把过期条目混进来
  python3 -c "import os,sys; os.path.exists(sys.argv[1]) and os.remove(sys.argv[1])" "$ZIP_FILE"
  (cd "$OUT" && zip -qr "$ZIP_FILE" rsiot-desktop)
  echo "[package] zip：$ZIP_FILE（$(du -h "$ZIP_FILE" | cut -f1)）"
fi

# 交付字节 = 测过字节：包内 rsiotctl doctor 必须通过（缺程序/端口/可写性）
echo "[package] doctor（包内）"
if [[ "$PLATFORM" == linux ]]; then
  (cd "$PKG" && ./bin/rsiotctl doctor || { echo "包内 doctor 失败" >&2; exit 1; })
else
  echo "[package] windows 包：rsiotctl doctor 需在 Windows 上运行验证（本机无法执行 .exe）"
fi
