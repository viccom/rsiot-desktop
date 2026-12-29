#!/usr/bin/env bash
# 用 cargo-xwin 交叉编译 Windows Tauri 壳（本机已装 cargo xwin + x86_64-pc-windows-msvc）。
#
# 用法：packaging/build-tauri-windows.sh [额外 cargo 参数…]
# 产物：target/tauri-windows/x86_64-pc-windows-msvc/release/rsiot-desktop.exe
# 说明：Tauri 2 的资源编译（tauri-build → embed-resource）需要 llvm-rc/rc；若环境缺少，
#       脚本会在日志中给出明确错误（不静默降级）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_DIR="${TAURI_TARGET_DIR:-$ROOT/target/tauri-windows}"
JOBS="${JOBS:-2}"
TARGET="${TAURI_WINDOWS_TARGET:-x86_64-pc-windows-msvc}"

cd "$ROOT/src-tauri"
exec cargo xwin build --release --target "$TARGET" -j "$JOBS" --target-dir "$TARGET_DIR" "$@"
