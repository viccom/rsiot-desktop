#!/usr/bin/env bash
# 在 Ubuntu 24.04 容器里构建 Linux Tauri 壳（宿主机无需 WebKitGTK/GTK）。
#
# 用法：packaging/build-tauri-linux.sh [cargo build 参数…]（缺省 build --release）
# 产物：target/tauri-linux/release/rsiot-desktop（独立 target 目录，不污染内核/宿主）
# 镜像：TAURI_LINUX_IMAGE（缺省 simulator-v2-tauri-linux:latest，需含 libwebkit2gtk-4.1-dev
#       等 Tauri 2 Linux 依赖；Dockerfile 见 simulator-v2/scripts/docker/tauri-linux.Dockerfile）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${TAURI_LINUX_IMAGE:-simulator-v2-tauri-linux:latest}"
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
TARGET_DIR="${TAURI_TARGET_DIR:-$ROOT/target/tauri-linux}"
JOBS="${JOBS:-2}"

if [[ $# -eq 0 ]]; then set -- build --release; fi
if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  echo "镜像不存在：$IMAGE（先构建 simulator-v2/scripts/docker/tauri-linux.Dockerfile，或设 TAURI_LINUX_IMAGE）" >&2
  exit 1
fi

mkdir -p "$TARGET_DIR"
exec docker run --rm --user "$(id -u):$(id -g)" \
  -e HOME="$HOME" -e CARGO_HOME="$CARGO_HOME" -e RUSTUP_HOME="$RUSTUP_HOME" \
  -e PATH="$CARGO_HOME/bin:/usr/local/bin:/usr/bin:/bin" \
  -v "$ROOT:$ROOT" -v "$CARGO_HOME:$CARGO_HOME" -v "$RUSTUP_HOME:$RUSTUP_HOME" \
  -w "$ROOT/src-tauri" \
  "$IMAGE" "$CARGO_HOME/bin/cargo" "$@" -j "$JOBS" --target-dir "$TARGET_DIR"
