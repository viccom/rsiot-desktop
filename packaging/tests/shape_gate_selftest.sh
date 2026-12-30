#!/usr/bin/env bash
# 交付门禁的自测：拿一个**已通过门禁**的包，在临时副本上逐个制造缺陷，断言门禁对每种缺陷都拒绝。
# 门禁本身也是代码，会悄悄失效（2026-12-30 发现「新鲜度」自引入起比的是拷贝时间，对拷入的二进制空转）；
# 这里每一种缺陷对应一次真实事故或一类可能的事故。
#
# 用法：packaging/tests/shape_gate_selftest.sh --adapter <id> --platform <linux|windows> <包目录>
#   <包目录>：build-package.sh 不带 --zip 产出的解包目录（两种平台都行）
# 退出码：0 全部符合预期；1 有用例不符（门禁漏放或误拒）。
set -euo pipefail

ADAPTER=""
PLATFORM=""
PKG=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --adapter) ADAPTER="$2"; shift 2 ;;
    --platform) PLATFORM="$2"; shift 2 ;;
    -h|--help) sed -n '2,12p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "未知参数 $1" >&2; exit 2 ;;
    *) PKG="$1"; shift ;;
  esac
done
[[ -n "$ADAPTER" && -n "$PLATFORM" && -n "$PKG" ]] || { sed -n '2,12p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }
PKG="$(cd "$PKG" && pwd)"
TESTS="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$TESTS/../.." && pwd)"
# shellcheck source=../common.sh
source "$ROOT/packaging/common.sh"
WORKSPACE="$(desktop_workspace_root "$ROOT")"
MANIFEST="$ROOT/adapters/$ADAPTER/adapter.toml"
GATE="$ROOT/packaging/verify-package-shape.sh"
case "$PLATFORM" in linux) EXT="" ;; windows) EXT=".exe" ;; *) echo "不支持 PLATFORM=$PLATFORM" >&2; exit 2 ;; esac
[[ -x "$ROOT/target/release/rsiotctl" ]] && HOST_CTL="$ROOT/target/release/rsiotctl" || HOST_CTL=""

eval "$(python3 "$ROOT/packaging/adapter.py" "$MANIFEST" --platform "$PLATFORM" --root "$ROOT" --workspace "$WORKSPACE")"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
PASS=0
FAILED=0

gate() {  # 对 $TMP/copy 跑门禁，输出进 $TMP/out；返回门禁退出码
  HOST_CTL="$HOST_CTL" bash "$GATE" --platform "$PLATFORM" --manifest "$MANIFEST" "$TMP/copy" >"$TMP/out" 2>&1
}
copy_pkg() { rm -rf "$TMP/copy"; cp -a "$PKG" "$TMP/copy"; }
expect_reject() {  # $1 用例名  $2 缺陷说明  $3 门禁输出里应出现的片段（ERE）
  local name="$1" what="$2" needle="$3" rc=0
  gate || rc=$?
  if [[ "$rc" -ne 0 ]] && grep -qE -- "$needle" "$TMP/out"; then
    echo "ok   $name：门禁拒绝（$what）"; PASS=$((PASS + 1))
  else
    echo "FAIL $name：门禁没有拒绝「$what」（rc=$rc；期望输出含 /$needle/）" >&2
    grep -E 'FAIL|门禁' "$TMP/out" | head -5 >&2
    FAILED=$((FAILED + 1))
  fi
}
expect_accept() {  # $1 用例名
  local name="$1" rc=0
  gate || rc=$?
  if [[ "$rc" -eq 0 ]]; then echo "ok   $name：门禁放行"; PASS=$((PASS + 1))
  else echo "FAIL $name：门禁误拒（rc=$rc）" >&2; grep FAIL "$TMP/out" | head -8 >&2; FAILED=$((FAILED + 1)); fi
}

# 第一个「非可选、带源码标记」的适配包可执行：拿它做标记与过期用例
MARKER_BIN=""; MARKER=""
for ((i = 0; i < BIN_COUNT; i++)); do
  if [[ -f "$PKG/bin/${BIN_NAME[$i]}$EXT" && "${BIN_OPTIONAL[$i]}" == 0 && -n "${BIN_MARKERS[$i]}" ]]; then
    MARKER_BIN="bin/${BIN_NAME[$i]}$EXT"; MARKER="${BIN_MARKERS[$i]%% *}"; break
  fi
done
FIRST_DIR_PAYLOAD=""
for ((i = 0; i < PAYLOAD_COUNT; i++)); do
  dst="${PAYLOAD_DST[$i]}"
  if [[ "$dst" == */ && -z "${PAYLOAD_REQUIRES[$i]}" && -d "$PKG/$dst" ]]; then FIRST_DIR_PAYLOAD="$dst"; break; fi
done

echo "== 门禁自测：$ADAPTER / $PLATFORM / $PKG =="

copy_pkg; expect_accept "完好包"

# 拷贝保真：包内可执行的 mtime 必须等于来源产物的 mtime，否则「新鲜度」比的是拷贝时间（门禁空转）
copy_pkg
fidelity_bad=""
for ((i = 0; i < BIN_COUNT; i++)); do
  path="${BIN_PATH[$i]}"
  art="bin/${BIN_NAME[$i]}$EXT"
  [[ -n "$path" && -f "$path" && -f "$PKG/$art" ]] || continue
  if [[ "$(stat -c %Y "$path")" != "$(stat -c %Y "$PKG/$art")" ]]; then
    fidelity_bad+=" $art(源 $(date -r "$path" +%m-%d\ %H:%M)，包内 $(date -r "$PKG/$art" +%m-%d\ %H:%M))"
  fi
done
if [[ -z "$fidelity_bad" ]]; then echo "ok   拷贝保留 mtime：外部输入的时间原样进包"; PASS=$((PASS + 1))
else echo "FAIL 拷贝保留 mtime：以下文件进包后变成了拷贝时间，新鲜度门禁对它们形同虚设 →$fidelity_bad" >&2; FAILED=$((FAILED + 1)); fi

copy_pkg; rm -f "$TMP/copy/bin/webapp-host$EXT"
expect_reject "缺基座可执行" "bin/ 里没有 webapp-host" "缺 bin/webapp-host"
copy_pkg
for ((i = 0; i < BIN_COUNT; i++)); do
  art="bin/${BIN_NAME[$i]}$EXT"
  if [[ -f "$TMP/copy/$art" && "${BIN_OPTIONAL[$i]}" == 0 ]]; then rm -f "$TMP/copy/$art"; expect_reject "缺适配包可执行" "$art 缺失" "缺 $art"; break; fi
done
copy_pkg
python3 - "$TMP/copy/bin/webapp-host$EXT" <<'PY'
import sys
with open(sys.argv[1], "r+b") as f:
    f.write(b"NOT\x00AN\x00EXEC")
PY
expect_reject "平台格式不符" "webapp-host 的文件头被破坏" "不是 $PLATFORM 可执行文件"
copy_pkg; touch -d "2000-01-01 00:00:00" "$TMP/copy/bin/webapp-host$EXT"
expect_reject "过期产物（基座）" "webapp-host 早于源码最新改动" "webapp-host.*早于源码最新改动"
# 反向护栏：core/tests 的改动不进 rsiotctl 字节，只改测试不应被判「过期」（新鲜度基准 = core/src）
copy_pkg
touch "$ROOT/core/tests/$(ls "$ROOT/core/tests" | head -1)" 2>/dev/null || true
expect_accept "只改 core/tests 不触发过期"
if [[ -n "$MARKER_BIN" ]]; then
  copy_pkg; touch -d "2000-01-01 00:00:00" "$TMP/copy/$MARKER_BIN"
  expect_reject "过期产物（适配包）" "$MARKER_BIN 早于其源码最新改动" "$(basename "$MARKER_BIN").*早于源码最新改动"
  copy_pkg   # 换成「格式对、但没有源码标记」的字节：过得了格式检查，必须被标记检查拦下
  python3 - "$TMP/copy/$MARKER_BIN" <<'PY'
import sys
with open(sys.argv[1], "rb") as f:
    head = f.read(4096)
with open(sys.argv[1], "wb") as f:
    f.write(head + b"\x00" * 64)
PY
  expect_reject "缺源码标记" "$MARKER_BIN 不是当前源码编出的（缺 $MARKER）" "缺标记.*$MARKER"
fi
copy_pkg; printf '\n// tampered\n' >> "$TMP/copy/shell/app.js"
expect_reject "外壳资产被改" "shell/app.js 与源码不等" "shell/app.js 与源码 .* 不一致"
copy_pkg; printf '#!/bin/sh\n' > "$TMP/copy/extra-tool$EXT"; chmod +x "$TMP/copy/extra-tool$EXT"
expect_reject "包根多出可执行" "包根出现第二个可执行文件" "包根多了可执行文件"
copy_pkg; printf '#!/bin/sh\n' > "$TMP/copy/web/evil-tool$EXT"; chmod +x "$TMP/copy/web/evil-tool$EXT"
expect_reject "深层藏可执行" "web/ 下藏了一个可执行脚本" "bin/ 之外还有可执行文件"
[[ -n "$FIRST_DIR_PAYLOAD" ]] && { copy_pkg; rm -rf "$TMP/copy/$FIRST_DIR_PAYLOAD"
  expect_reject "载荷目录缺失" "$FIRST_DIR_PAYLOAD 没进包" "载荷 $FIRST_DIR_PAYLOAD 缺失"; }
copy_pkg; rm -f "$TMP/copy/console.toml"
expect_reject "缺配置" "console.toml 缺失" "缺 console.toml"
if [[ -n "$HOST_CTL" ]]; then
  copy_pkg
  printf '\n[[services]]\nid = "ghost"\nprogram = "bin/ghost"\ndepends_on = ["missing"]\n' >> "$TMP/copy/console.toml"
  expect_reject "配置不被内核接受" "console.toml 引用了不存在的依赖" "无法被当前内核加载"
fi
copy_pkg; rm -f "$TMP/copy/portable.marker"
expect_reject "缺便携标记" "portable.marker 缺失" "缺 portable.marker"
# 适配包声明了 exe_icon 时：把门禁换成「基座默认图标」作为期望值，必须因图标不符而拒绝
#（证明「交付字节里的图标 == 适配包声明的 .ico」这条门禁是有效的）
if [[ -n "$ADAPTER_EXE_ICON" && -f "$PKG/$ADAPTER_ROOT_EXE$EXT" && -f "$ROOT/src-tauri/icons/icon.ico" ]]; then
  mkdir -p "$TMP/alt/$ADAPTER_ID"
  sed 's#^exe_icon = .*#exe_icon = "repo:src-tauri/icons/icon.ico"#' "$MANIFEST" > "$TMP/alt/$ADAPTER_ID/adapter.toml"
  # 清单里的二进制可能靠 build.sh 产出，adapter.py 会检查它存在；把适配包目录里的钩子一起带上
  cp "$ROOT/adapters/$ADAPTER_ID/"*.sh "$TMP/alt/$ADAPTER_ID/" 2>/dev/null || true
  if cmp -s "$TMP/alt/$ADAPTER_ID/adapter.toml" "$MANIFEST"; then
    echo "FAIL exe 图标不符：替换 exe_icon 的 sed 未生效" >&2; FAILED=$((FAILED + 1))
  else
    # 这个用例**预期门禁失败**：必须用 `|| rc=$?` 豁免 set -e，否则脚本在预期失败处被终止（2026-12-30 踩到）
    rc=0
    HOST_CTL="$HOST_CTL" bash "$GATE" --platform "$PLATFORM" --manifest "$TMP/alt/$ADAPTER_ID/adapter.toml" "$TMP/copy" >"$TMP/out" 2>&1 || rc=$?
    if [[ "$rc" -ne 0 ]] && grep -qE '图标.*不一致' "$TMP/out"; then
      echo "ok   exe 图标不符：门禁拒绝（期望基座图标、exe 内是适配包图标）"; PASS=$((PASS + 1))
    else
      echo "FAIL exe 图标不符：门禁没有拒绝（rc=$rc）" >&2; grep -E 'FAIL|图标' "$TMP/out" | head -3 >&2; FAILED=$((FAILED + 1))
    fi
  fi
fi
if [[ -n "$EXT" ]]; then
  copy_pkg; rm -f "$TMP/copy/$ADAPTER_ROOT_EXE$EXT"
  expect_reject "Windows 包缺壳" "包根没有壳" "Windows 包缺壳"
fi

echo "== 自测结果：$PASS 项符合预期，$FAILED 项不符 =="
[[ "$FAILED" -eq 0 ]]
