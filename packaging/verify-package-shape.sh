#!/usr/bin/env bash
# 交付字节 = 测过字节：组装包后核对
#   A) 每个 exe 的平台格式；
#   B) **新鲜度**：exe 不得早于对应源码最新改动时间（抓"复用过期产物"——本机不能执行 .exe，
#      但能比 mtime；2026-12-29 事故即复用 09:41 的旧壳，新 console.toml 的 admin_password 被拒）；
#   C) 与源码绑定：新源码里的唯一字面量必须出现在对应 exe（旧 exe 不会有）；
#   D) **形状**（2026-12-29 用户裁决）：包根只留一个可执行文件（壳 rsiot-desktop），其余可执行
#      一律 bin/；仿真器配置在 simulator/。防止将来有人把 rsiotctl/webapp-host 又拷回包根。
#
# 用法：WS=<workspace 根> packaging/verify-package-shape.sh <包目录>
set -euo pipefail
PKG="${1:?用法: WS=<workspace> verify-package-shape.sh <包目录>}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WS="${WS:-$(cd "$ROOT/.." && pwd)}"
# 平台按 bin/ 里的核心可执行文件推断（壳可选：Linux 构建机没有 WebView，不出壳）。
EXT=""; [[ -f "$PKG/bin/rs-iot.exe" ]] && EXT=".exe"
fail=0

# 目录下（排除 target/.git/node_modules）最新 mtime 的 epoch 秒
newest() {
  find "$1" \( -path '*/target' -o -path '*/.git' -o -path '*/node_modules' -o -path '*/dist/target' \) -prune -o -type f -printf '%T@\n' 2>/dev/null \
    | sort -n | tail -1 | cut -d. -f1
}
check_fresh() {
  local art="$1" src="$2" what="$3"
  [[ -f "$PKG/$art" ]] || { echo "缺文件 $art" >&2; fail=1; return; }
  [[ -d "$src" ]] || { echo "skip $what（源不在 $src）"; return; }
  local a s
  a="$(stat -c %Y "$PKG/$art")"; s="$(newest "$src")"
  if [[ -n "$s" && "$a" -lt "$s" ]]; then
    echo "FAIL $what：$art（$(date -d @$a +%H:%M)）早于源码最新改动（$(date -d @$s +%H:%M)）→ 复用过期产物？重编" >&2
    fail=1
  else
    echo "ok   $what：$art（$(date -d @$a +%H:%M)）≥ 源码（$(date -d @${s:-0} +%H:%M)）"
  fi
}
check_marker() {
  local file="$1" marker="$2" what="$3"
  [[ -f "$PKG/$file" ]] || { echo "缺文件 $file" >&2; fail=1; return; }
  if grep -q -a -F -- "$marker" "$PKG/$file"; then echo "ok   $file ← $what"
  else echo "FAIL $file 缺标记 $what（$marker）——与源码不一致（复用过期产物？）" >&2; fail=1; fi
}

if [[ -f "$PKG/rsiot-desktop$EXT" ]]; then
  check_fresh "rsiot-desktop$EXT" "$ROOT/src-tauri" "壳"
  # 壳内嵌 frontendDist（../webapp-host/assets/shell，含引导页/外壳页）：资产改动也要重编壳，
  # 否则 exe 内嵌的是旧 shell（8fc5b31 起该目录是 tauri.conf frontendDist）。
  check_fresh "rsiot-desktop$EXT" "$ROOT/webapp-host/assets/shell" "壳内嵌外壳资产"
else
  # Windows 交付包必须带壳；Linux 测试包可无壳（本机无 webkit2gtk-4.1，壳只能交叉编到 Windows）
  if [[ -n "$EXT" ]]; then
    echo "FAIL Windows 包缺壳 rsiot-desktop.exe（SHELL_BIN 未传或不存在？）" >&2; fail=1
  else
    echo "skip 壳：Linux 包未带 rsiot-desktop（本机无 WebView，属预期）"
  fi
fi
check_fresh "bin/rsiotctl$EXT" "$ROOT/core" "rsiotctl"
# 新鲜度只比 **Rust 源码**：webapp-host 的 assets/shell/* 是运行时从磁盘 shell/ 目录读的
# 纯资产（无 include_str/include_bytes，不入 exe），拿它比 exe mtime 会误判"复用过期产物"。
# 资产的"字节 = 源码"由下方 check_content 单独锁定。
check_fresh "bin/webapp-host$EXT" "$ROOT/webapp-host/src" "webapp-host"
check_fresh "bin/rs-iot$EXT" "$WS/rs-iot/src" "rs-iot 核心"
check_fresh "bin/simulator$EXT" "$WS/simulator-v2/crates" "simulator"
check_content() {
  local art="$1" src="$2" what="$3"
  [[ -f "$PKG/$art" ]] || { echo "缺文件 $art" >&2; fail=1; return; }
  [[ -f "$src" ]] || { echo "skip $what（源不在 $src）"; return; }
  if cmp -s "$PKG/$art" "$src"; then echo "ok   $art == $what"
  else echo "FAIL $art 与源码 $src 不一致（交付字节 ≠ 源码字节）" >&2; fail=1; fi
}

# 逐文件核对包内 shell/ == 源码 assets/shell/：这些字节既被复制进包（宿主运行时直读），
# 又被 Tauri 按 frontendDist 嵌进壳 exe。只点名两三个文件会漏（曾漏 bootstrap.js ——
# 冷启动引导逻辑就在里面，改了源码却发旧字节，本机门禁照样全绿）。列目录，不写死清单。
for asset in "$ROOT"/webapp-host/assets/shell/*; do
  name="$(basename "$asset")"
  [[ -f "$asset" ]] || continue
  check_content "shell/$name" "$asset" "外壳资产 $name"
done
# v2 内核（外部钩子 + 声明式宿主）：用只在 v2 源码出现的唯一字面量绑定，
# 旧 rsiotctl/壳遇到新 console.toml 的 [[hooks]]/[[host.proxy]] 会解析失败。
check_marker "bin/rsiotctl$EXT" "DESKTOP_CONTEXT_FILE" "core 钩子上下文（v2）"
check_marker "bin/rsiotctl$EXT" "hook-context.json" "core 钩子上下文文件（v2）"
# 本轮内核（方案 2 常驻控制台 + bin/ 布局）：用只在本轮源码出现的唯一字面量绑定，
# 旧 rsiotctl 没有 resident 字段 → 外壳页会把宿主行重新列出来、「停止全部」会把宿主杀掉。
check_marker "bin/rsiotctl$EXT" "exe 同目录/上级目录" "core 本轮（resident + bin/ 布局）"
# 壳同样内嵌 core：旧壳遇到新 console.toml 会直接解析失败，所以壳 exe 也要带 v2 标记。
[[ -f "$PKG/rsiot-desktop$EXT" ]] && check_marker "rsiot-desktop$EXT" "DESKTOP_CONTEXT_FILE" "壳内嵌 core 钩子上下文（v2）"
# rsiot-init（Go 单二进制）：新鲜度对 Go 源码 + 子命令字面量
check_fresh "bin/rsiot-init$EXT" "$ROOT/adapters/rsiot/rsiot-init" "rsiot-init"
check_marker "bin/rsiot-init$EXT" "rs-iot.toml" "rsiot-init 子命令"
check_marker "bin/rs-iot$EXT" "iec104Client" "rs-iot iec104 插件（全采集档才编入）"

# ---- D) 形状：根目录只留一个可执行文件；其余可执行在 bin/；仿真器配置在 simulator/ ----
shape_ok() { echo "ok   形状：$*"; }
shape_fail() { echo "FAIL 形状：$*" >&2; fail=1; }
for exe in "bin/rsiotctl$EXT" "bin/webapp-host$EXT" "bin/rsiot-init$EXT"; do
  [[ -f "$PKG/$exe" ]] && shape_ok "$exe 在 bin/" || shape_fail "缺 $exe（可执行文件须在 bin/）"
done
# 包根（maxdepth 1，仅文件）除壳外不得有任何可执行：Windows 看 *.exe，Linux 看可执行位
root_exes="$(find "$PKG" -maxdepth 1 -type f \( -name '*.exe' -o -perm -u+x \) ! -name "rsiot-desktop$EXT" -printf '%f ' 2>/dev/null)"
if [[ -z "$root_exes" ]]; then
  if [[ -f "$PKG/rsiot-desktop$EXT" ]]; then shape_ok "包根唯一可执行 = rsiot-desktop$EXT"; else shape_ok "包根无可执行（无壳测试包）"; fi
else
  shape_fail "包根多了可执行文件 {$root_exes}——只许 rsiot-desktop$EXT，其余放 bin/"
fi
# 只认旧布局的**特征文件**：rs-iot 核心运行期会在包根建 scripts/_lib/（Lua 共享库，rs-iot 自身约定），
# 裸目录名 scripts 会误报。
for stray in "rsiotctl$EXT" "webapp-host$EXT" "plant.demo.yaml" "scripts/plant_demo.lua"; do
  [[ -e "$PKG/$stray" ]] && shape_fail "包根残留旧布局 $stray（应在 bin/ 或 simulator/）" || true
done
grep -q "hmi-nine-screen-demo" "$PKG/simulator/plant.demo.yaml" \
  && shape_ok "simulator/plant.demo.yaml ← 九屏" || shape_fail "simulator/plant.demo.yaml 缺失或非九屏"
[[ -f "$PKG/simulator/scripts/plant_demo.lua" ]] \
  && shape_ok "simulator/scripts/plant_demo.lua" || shape_fail "缺 simulator/scripts/*.lua"
[[ -f "$PKG/seed/ninescreen/manifest.json" ]] && shape_ok "seed/ninescreen/manifest.json" || shape_fail "缺种子"
exit $fail
