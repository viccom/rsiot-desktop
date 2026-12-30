#!/usr/bin/env bash
# 交付字节 = 测过字节：组装包后核对（通用门禁，按适配包清单 adapters/<id>/adapter.toml 逐项核对）
#   A) 平台格式：包根壳与 bin/ 下每个文件都是目标平台的可执行文件；
#   B) **新鲜度**：可执行不得早于对应源码目录最新改动时间（抓「复用过期产物」——本机不能执行 .exe，
#      但能比 mtime；2026-12-29 事故即复用 09:41 的旧壳，新 console.toml 的 admin_password 被拒）；
#   C) 与源码绑定：源码里的唯一字面量必须出现在对应 exe（旧 exe 不会有）；外壳资产逐文件相等；
#   D) **形状**（2026-12-29 用户裁决）：包根只留一个可执行文件（壳），其余可执行一律 bin/；载荷齐全；
#   E) 配置可加载：console.toml 能被**当前源码构建的**本机版 rsiotctl 加载并校验（抓「新配置 + 旧内核」）。
#      交叉打包时 exe 跑不了，这一步是唯一能在打包期核对「配置 ↔ 内核」是否匹配的手段。
#
# 用法：HOST_CTL=<本机版 rsiotctl> packaging/verify-package-shape.sh --platform <linux|windows> \
#         --manifest adapters/<id>/adapter.toml <包目录>
# 退出码：0 全部通过；1 有 FAIL（拒绝交付）。
set -euo pipefail

PLATFORM=""
MANIFEST=""
PKG=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --platform) PLATFORM="$2"; shift 2 ;;
    --manifest) MANIFEST="$2"; shift 2 ;;
    -h|--help) sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "未知参数 $1（--help 看用法）" >&2; exit 2 ;;
    *) [[ -z "$PKG" ]] || { echo "多余的参数 $1" >&2; exit 2; }; PKG="$1"; shift ;;
  esac
done
[[ -n "$PLATFORM" && -n "$MANIFEST" && -n "$PKG" ]] || { sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }
case "$PLATFORM" in linux) EXT="" ;; windows) EXT=".exe" ;; *) echo "不支持 PLATFORM=$PLATFORM" >&2; exit 2 ;; esac
[[ -d "$PKG" ]] || { echo "包目录不存在：$PKG" >&2; exit 2; }
PKG="$(cd "$PKG" && pwd)"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=packaging/common.sh
source "$ROOT/packaging/common.sh"
WORKSPACE="${RSIOT_WORKSPACE:-$(desktop_workspace_root "$ROOT")}"
HOST_CTL="${HOST_CTL:-}"
ADAPTER_SH="$(python3 "$ROOT/packaging/adapter.py" "$MANIFEST" --platform "$PLATFORM" --root "$ROOT" --workspace "$WORKSPACE")" || exit 2
eval "$ADAPTER_SH"

fail=0
ok() { echo "ok   $*"; }
skip() { echo "skip $*"; }
bad() { echo "FAIL $*" >&2; fail=1; }

# 目录下「源码」的最新 mtime（epoch 秒）：git 已跟踪 + 未跟踪但未被忽略的文件。
# 被忽略的生成物不算源码——如 src-tauri/gen/ 的 schema 每次构建都会刷新，算进去壳就永远「过期」。
# 不在 git 仓里的目录退回 find（排除 target/.git/node_modules）。
newest() {
  local dir="$1"
  if git -C "$dir" rev-parse --git-dir >/dev/null 2>&1; then
    git -C "$dir" ls-files -z --cached --others --exclude-standard -- . \
      | while IFS= read -r -d '' f; do stat -c %Y "$dir/$f" 2>/dev/null; done | sort -n | tail -1
  else
    find "$dir" \( -path '*/target' -o -path '*/.git' -o -path '*/node_modules' \) -prune -o -type f -printf '%T@\n' 2>/dev/null \
      | sort -n | tail -1 | cut -d. -f1
  fi
}
check_fresh() {
  local art="$1" src="$2" what="$3"
  [[ -f "$PKG/$art" ]] || { bad "缺文件 $art"; return; }
  [[ -d "$src" ]] || { skip "$what（源码目录不在 $src）"; return; }
  local a s
  a="$(stat -c %Y "$PKG/$art")"; s="$(newest "$src")"
  if [[ -n "$s" && "$a" -lt "$s" ]]; then
    bad "$what：$art（$(date -d @$a +%m-%d\ %H:%M)）早于源码最新改动（$(date -d @$s +%m-%d\ %H:%M)）→ 复用过期产物？重编"
  else
    ok "$what：$art（$(date -d @$a +%m-%d\ %H:%M)）≥ 源码（$(date -d @${s:-0} +%m-%d\ %H:%M)）"
  fi
}
check_marker() {
  local file="$1" marker="$2" what="$3"
  [[ -f "$PKG/$file" ]] || { bad "缺文件 $file"; return; }
  if grep -q -a -F -- "$marker" "$PKG/$file"; then ok "$file ← $what"
  else bad "$file 缺标记 $what（$marker）——与源码不一致（复用过期产物？）"; fi
}
check_content() {
  local art="$1" src="$2" what="$3"
  [[ -f "$PKG/$art" ]] || { bad "缺文件 $art"; return; }
  [[ -f "$src" ]] || { skip "$what（源不在 $src）"; return; }
  if cmp -s "$PKG/$art" "$src"; then ok "$art == $what"
  else bad "$art 与源码 $src 不一致（交付字节 ≠ 源码字节）"; fi
}
check_platform() {
  local art="$1" info
  [[ -f "$PKG/$art" ]] || { bad "缺文件 $art"; return; }
  info="$(file -b "$PKG/$art")"
  case "$PLATFORM" in
    windows) [[ "$info" == PE32* ]] ;;
    *) [[ "$info" == ELF* ]] ;;
  esac && ok "平台格式 $art（${info:0:44}）" || bad "$art 不是 $PLATFORM 可执行文件：$info"
}

# ---- A) 平台格式：壳 + bin/ 下每个文件 ----
[[ -f "$PKG/$ADAPTER_ROOT_EXE$EXT" ]] && check_platform "$ADAPTER_ROOT_EXE$EXT"
for file in "$PKG"/bin/*; do
  [[ -f "$file" ]] && check_platform "bin/$(basename "$file")"
done

# ---- B/C) 壳 + 基座两个可执行 ----
if [[ -f "$PKG/$ADAPTER_ROOT_EXE$EXT" ]]; then
  check_fresh "$ADAPTER_ROOT_EXE$EXT" "$ROOT/src-tauri" "壳"
  # 壳内嵌 frontendDist（../webapp-host/assets/shell，含引导页/外壳页）：资产改动也要重编壳，
  # 否则 exe 内嵌的是旧 shell（8fc5b31 起该目录是 tauri.conf frontendDist）。
  check_fresh "$ADAPTER_ROOT_EXE$EXT" "$ROOT/webapp-host/assets/shell" "壳内嵌外壳资产"
  # 壳内嵌 core：旧壳遇到新 console.toml 会直接解析失败，所以壳 exe 也要带 v2 标记。
  check_marker "$ADAPTER_ROOT_EXE$EXT" "DESKTOP_CONTEXT_FILE" "壳内嵌 core 钩子上下文（v2）"
  # exe 文件图标（适配包声明 exe_icon 时）：只读解析 PE 资源，比对内嵌图标与声明的 .ico。
  # Windows 才有意义（ELF 无图标资源）；构建期经 SHELL_ICON → TAURI_CONFIG 覆盖 bundle.icon 嵌入。
  if [[ -n "$ADAPTER_EXE_ICON" ]]; then
    if [[ -n "$EXT" ]]; then
      if icon_out="$(python3 "$ROOT/packaging/pe-icon.py" --check "$PKG/$ADAPTER_ROOT_EXE$EXT" "$ADAPTER_EXE_ICON" 2>&1)"; then
        ok "exe 图标：$icon_out"
      else
        bad "exe 文件图标与适配包声明的 .ico 不一致：$icon_out"
      fi
    else
      skip "exe 图标：Linux ELF 无图标资源（exe_icon 只作用于 Windows 包）"
    fi
  fi
else
  # Windows 交付包必须带壳；Linux 测试包可无壳（本机无 webkit2gtk-4.1，壳只能交叉编到 Windows）
  if [[ -n "$EXT" ]]; then bad "Windows 包缺壳 $ADAPTER_ROOT_EXE$EXT（SHELL_BIN 未传或不存在？）"
  else skip "壳：Linux 包未带 $ADAPTER_ROOT_EXE（本机无 WebView，属预期）"; fi
fi
# 新鲜度基准 = core/src（运行字节只来自 lib+bin；core/tests 的改动不进 rsiotctl，
# 算进去会让「只改测试」也触发假阳性重编——2026-12-30 实测 config_schema.rs 改动被误判过期）
check_fresh "bin/rsiotctl$EXT" "$ROOT/core/src" "rsiotctl"
# 新鲜度只比 **Rust 源码**：webapp-host 的 assets/shell/* 是运行时从磁盘 shell/ 目录读的
# 纯资产（无 include_str/include_bytes，不入 exe），拿它比 exe mtime 会误判"复用过期产物"。
# 资产的"字节 = 源码"由下方 check_content 单独锁定。
check_fresh "bin/webapp-host$EXT" "$ROOT/webapp-host/src" "webapp-host"
# v2 内核（外部钩子 + 声明式宿主）：用只在 v2 源码出现的唯一字面量绑定，
# 旧 rsiotctl/壳遇到新 console.toml 的 [[hooks]]/[[host.proxy]] 会解析失败。
check_marker "bin/rsiotctl$EXT" "DESKTOP_CONTEXT_FILE" "core 钩子上下文（v2）"
check_marker "bin/rsiotctl$EXT" "hook-context.json" "core 钩子上下文文件（v2）"
# 方案 2 常驻控制台 + bin/ 布局：旧 rsiotctl 没有 resident 字段 → 外壳页会把宿主行重新列出来、
# 「停止全部」会把宿主杀掉。
check_marker "bin/rsiotctl$EXT" "exe 同目录/上级目录" "core（resident + bin/ 布局）"

# 逐文件核对包内 shell/ == 源码 assets/shell/：这些字节既被复制进包（宿主运行时直读），
# 又被 Tauri 按 frontendDist 嵌进壳 exe。只点名两三个文件会漏（曾漏 bootstrap.js ——
# 冷启动引导逻辑就在里面，改了源码却发旧字节，本机门禁照样全绿）。列目录，不写死清单。
for asset in "$ROOT"/webapp-host/assets/shell/*; do
  name="$(basename "$asset")"
  [[ -f "$asset" ]] || continue
  check_content "shell/$name" "$asset" "外壳资产 $name"
done

# ---- B/C) 适配包可执行（清单 [[binaries]]：可选的未进包则跳过）----
declare -a IN_PKG=()
for ((i = 0; i < BIN_COUNT; i++)); do
  name="${BIN_NAME[$i]}"
  art="bin/$name$EXT"
  IN_PKG[i]=0
  if [[ ! -f "$PKG/$art" ]]; then
    if [[ "${BIN_OPTIONAL[$i]}" == 1 ]]; then skip "$art（可选，本包未带）"; else bad "缺 $art（[[binaries]] name = $name）"; fi
    continue
  fi
  IN_PKG[i]=1
  [[ -n "${BIN_FRESH[$i]}" ]] && check_fresh "$art" "${BIN_FRESH[$i]}" "$name"
  for marker in ${BIN_MARKERS[$i]}; do check_marker "$art" "$marker" "$name 源码标记"; done
done
bin_in_pkg() {
  local i
  for ((i = 0; i < BIN_COUNT; i++)); do [[ "${BIN_NAME[$i]}" == "$1" ]] && [[ "${IN_PKG[i]}" == 1 ]] && return 0; done
  return 1
}

# ---- D) 形状 ----
shape_ok() { ok "形状：$*"; }
shape_bad() { bad "形状：$*"; }
for exe in "bin/rsiotctl$EXT" "bin/webapp-host$EXT"; do
  [[ -f "$PKG/$exe" ]] && shape_ok "$exe 在 bin/" || shape_bad "缺 $exe（可执行文件须在 bin/）"
done
# 包根（maxdepth 1，仅文件）除壳外不得有任何可执行：Windows 看 *.exe，Linux 看可执行位
root_exes="$(find "$PKG" -maxdepth 1 -type f \( -name '*.exe' -o -perm -u+x \) ! -name "$ADAPTER_ROOT_EXE$EXT" -printf '%f ' 2>/dev/null)"
if [[ -z "$root_exes" ]]; then
  if [[ -f "$PKG/$ADAPTER_ROOT_EXE$EXT" ]]; then shape_ok "包根唯一可执行 = $ADAPTER_ROOT_EXE$EXT"
  else shape_ok "包根无可执行（无壳测试包）"; fi
else
  shape_bad "包根多了可执行文件 {$root_exes}——只许 $ADAPTER_ROOT_EXE$EXT，其余放 bin/"
fi
# 更深层同样不许有可执行文件（防止将来有人把托管程序拷进 web/ 或 simulator/）
deep_exes="$(find "$PKG" -mindepth 2 -type f \( -name '*.exe' -o -perm -u+x \) -not -path "$PKG/bin/*" -printf '%P ' 2>/dev/null)"
[[ -z "$deep_exes" ]] || shape_bad "bin/ 之外还有可执行文件 {$deep_exes}——可执行文件一律放 bin/"
for stray in "rsiotctl$EXT" "webapp-host$EXT"; do
  [[ -e "$PKG/$stray" ]] && shape_bad "包根残留旧布局 $stray（应在 bin/）"
done
[[ -f "$PKG/console.toml" ]] && shape_ok "console.toml" || shape_bad "缺 console.toml"
[[ -f "$PKG/portable.marker" ]] && shape_ok "portable.marker（便携模式）" || shape_bad "缺 portable.marker"

# 载荷（清单 [[payload]]：requires / platforms 不满足的条目本就不进包）
for ((i = 0; i < PAYLOAD_COUNT; i++)); do
  dst="${PAYLOAD_DST[$i]}"
  requires="${PAYLOAD_REQUIRES[$i]}"
  platforms="${PAYLOAD_PLATFORMS[$i]}"
  [[ -n "$requires" ]] && ! bin_in_pkg "$requires" && continue
  [[ -n "$platforms" && " $platforms " != *" $PLATFORM "* ]] && continue
  if [[ "$dst" == */ ]]; then
    if [[ -d "$PKG/$dst" ]] && [[ -n "$(ls -A "$PKG/$dst" 2>/dev/null)" ]]; then ok "载荷 $dst"; else bad "载荷 $dst 缺失或为空"; fi
  else
    [[ -f "$PKG/$dst" ]] && ok "载荷 $dst" || bad "载荷 $dst 缺失"
  fi
done

# ---- E) 配置可加载 ----
if [[ -n "$HOST_CTL" && -x "$HOST_CTL" ]]; then
  err="$(mktemp)"
  if "$HOST_CTL" --config "$PKG/console.toml" catalog >/dev/null 2>"$err"; then
    ok "console.toml 可被当前内核加载并校验（$(basename "$HOST_CTL")）"
  else
    bad "console.toml 无法被当前内核加载：$(head -c 300 "$err" | tr '\n' ' ')"
  fi
  rm -f "$err"
else
  skip "配置门禁：未提供本机版 rsiotctl（HOST_CTL）"
fi

if [[ "$fail" -eq 0 ]]; then echo "门禁通过：$PKG"; else echo "门禁未通过（见上方 FAIL）" >&2; fi
exit "$fail"
