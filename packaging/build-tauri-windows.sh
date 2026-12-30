#!/usr/bin/env bash
# 用 cargo-xwin 交叉编译 Windows Tauri 壳（本机已装 cargo xwin + x86_64-pc-windows-msvc）。
#
# 用法：packaging/build-tauri-windows.sh [额外 cargo 参数…]
# 产物：target/tauri-windows/x86_64-pc-windows-msvc/release/rsiot-desktop.exe
# 环境：SHELL_ICON=<x.ico>  用该 .ico 作为壳 exe 的文件图标（同时成为缺省窗口/托盘图标）：
#         经 TAURI_CONFIG 覆盖 bundle.icon（tauri-build 取 bundle.icon 里第一个 .ico 交给 tauri-winres），
#         build script 因 TAURI_CONFIG 变化重跑 → 重新嵌入图标资源。
#         不设 = 沿用 src-tauri/tauri.conf.json 的 bundle.icon（基座图标）。
# 说明：Tauri 2 的资源编译（tauri-build → embed-resource）需要 llvm-rc/rc；若环境缺少，
#       脚本会在日志中给出明确错误（不静默降级）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_DIR="${TAURI_TARGET_DIR:-$ROOT/target/tauri-windows}"
JOBS="${JOBS:-2}"
TARGET="${TAURI_WINDOWS_TARGET:-x86_64-pc-windows-msvc}"

# 前置检查（缺失时给出可执行的修复指引，而不是让 rustc 在 embed-resource 阶段报晦涩错误）
command -v cargo-xwin >/dev/null 2>&1 || command -v cargo-xwin-xwin >/dev/null 2>&1 \
  || { echo "缺少 cargo-xwin（cargo install cargo-xwin）" >&2; exit 1; }
if [[ -z "${RC_OVERRIDE:-}" ]] && ! command -v llvm-rc >/dev/null 2>&1 && ! command -v rc.exe >/dev/null 2>&1; then
  echo "缺少资源编译器 llvm-rc/rc.exe：Tauri 的 tauri-build→embed-resource 需要它" >&2
  echo "（Linux 可 apt install lld-18 并把 llvm-rc-18 链成 llvm-rc，或装 mingw-w64 的 windres 替代方案）" >&2
  exit 1
fi
if ! rustup target list --installed | grep -qx "$TARGET"; then
  echo "rustup 未安装目标 $TARGET（rustup target add $TARGET）" >&2
  exit 1
fi

if [[ -n "${SHELL_ICON:-}" ]]; then
  [[ -f "$SHELL_ICON" ]] || { echo "SHELL_ICON 不存在：$SHELL_ICON" >&2; exit 1; }
  icon_abs="$(realpath "$SHELL_ICON")"
  # 与调用方已有的 TAURI_CONFIG 合并（只覆盖 bundle.icon），避免把别处的覆盖项静默丢掉
  export TAURI_CONFIG="$(python3 - "$icon_abs" <<'PYICON'
import json, os, sys
cfg = json.loads(os.environ.get("TAURI_CONFIG") or "{}")
cfg.setdefault("bundle", {})["icon"] = [sys.argv[1]]
print(json.dumps(cfg))
PYICON
)"
  echo "[tauri] 壳图标：$icon_abs（TAURI_CONFIG 覆盖 bundle.icon）"
fi

cd "$ROOT/src-tauri"
exec cargo xwin build --release --target "$TARGET" -j "$JOBS" --target-dir "$TARGET_DIR" "$@"
