#!/usr/bin/env bash
# 交付字节 = 测过字节：组装包后核对
#   A) 每个 exe 的平台格式；
#   B) **新鲜度**：exe 不得早于对应源码最新改动时间（抓"复用过期产物"——本机不能执行 .exe，
#      但能比 mtime；2026-12-29 事故即复用 09:41 的旧壳，新 console.toml 的 admin_password 被拒）；
#   C) 与源码绑定：新源码里的唯一字面量必须出现在对应 exe（旧 exe 不会有）。
#
# 用法：WS=<workspace 根> packaging/verify-package-shape.sh <包目录>
set -euo pipefail
PKG="${1:?用法: WS=<workspace> verify-package-shape.sh <包目录>}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WS="${WS:-$(cd "$ROOT/.." && pwd)}"
EXT=".exe"; [[ -f "$PKG/rsiot-desktop" ]] && EXT=""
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

check_fresh "rsiot-desktop$EXT" "$ROOT/src-tauri" "壳"
# 壳内嵌 frontendDist（../webapp-host/assets/shell，含引导页/外壳页）：资产改动也要重编壳，
# 否则 exe 内嵌的是旧 shell（8fc5b31 起该目录是 tauri.conf frontendDist）。
check_fresh "rsiot-desktop$EXT" "$ROOT/webapp-host/assets/shell" "壳内嵌外壳资产"
check_fresh "rsiotctl$EXT" "$ROOT/core" "rsiotctl"
# 新鲜度只比 **Rust 源码**：webapp-host 的 assets/shell/* 是运行时从磁盘 shell/ 目录读的
# 纯资产（无 include_str/include_bytes，不入 exe），拿它比 exe mtime 会误判"复用过期产物"。
# 资产的"字节 = 源码"由下方 check_content 单独锁定。
check_fresh "webapp-host$EXT" "$ROOT/webapp-host/src" "webapp-host"
check_fresh "bin/rs-iot$EXT" "$WS/rs-iot/src" "rs-iot 核心"
check_fresh "bin/simulator$EXT" "$WS/simulator-v2/crates" "simulator"
check_content() {
  local art="$1" src="$2" what="$3"
  [[ -f "$PKG/$art" ]] || { echo "缺文件 $art" >&2; fail=1; return; }
  [[ -f "$src" ]] || { echo "skip $what（源不在 $src）"; return; }
  if cmp -s "$PKG/$art" "$src"; then echo "ok   $art == $what"
  else echo "FAIL $art 与源码 $src 不一致（交付字节 ≠ 源码字节）" >&2; fail=1; fi
}

check_content "shell/app.js" "$ROOT/webapp-host/assets/shell/app.js" "外壳页 app.js"
check_content "shell/index.html" "$ROOT/webapp-host/assets/shell/index.html" "外壳页 index.html"
check_marker "rsiotctl$EXT" "admin_password" "core admin_password 字段"
check_marker "bin/rs-iot$EXT" "iec104Client" "rs-iot iec104 插件（全采集档才编入）"
grep -q "hmi-nine-screen-demo" "$PKG/plant.demo.yaml" && echo "ok   plant.demo.yaml ← 九屏" || { echo "FAIL plant.demo.yaml 非九屏" >&2; fail=1; }
[[ -f "$PKG/seed/ninescreen/manifest.json" ]] && echo "ok   seed/ninescreen/manifest.json" || { echo "FAIL 缺种子" >&2; fail=1; }
exit $fail
