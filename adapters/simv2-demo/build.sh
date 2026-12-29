#!/usr/bin/env bash
# simulator-v2 演示适配包：构建本适配包自带的两个可执行文件。
#   simulator  协议仿真器（本档位：--no-default-features --features 见清单 [simulator].features）
#   demo-host  统一入口 + HMI 演示 API
#
# 只读使用 simulator-v2 仓：--locked（不动它的 Cargo.lock），编译产物落 $STAGE/cargo（不写它的 target/）。
#
# 契约（由 packaging/build-package.sh 调用并注入环境变量）：
#   PLATFORM linux|windows   EXT ""|.exe   STAGE 暂存目录   WORKSPACE 多仓工作区根   JOBS 并行度
#   ADAPTER_SIM_FEATURES 清单 [simulator].features（既是本脚本的 --features，也是打包期门禁的声明）
#   产出：$STAGE/bin/<name>$EXT（name = adapter.toml 的 [[binaries]].name）
set -euo pipefail
: "${PLATFORM:?}" "${STAGE:?}" "${WORKSPACE:?}" "${JOBS:?}" "${ADAPTER_SIM_FEATURES:?清单缺 [simulator].features}"
[[ -n "${EXT+set}" ]] || { echo "EXT 未注入（空值请用 EXT=）" >&2; exit 1; }   # Linux 的 EXT 是空串，只拦「未注入」

SIM="${SIMULATOR_REPO:-$WORKSPACE/simulator-v2}"
TARGET=x86_64-pc-windows-msvc
[[ -f "$SIM/Cargo.toml" ]] || { echo "找不到 simulator-v2 仓：$SIM（SIMULATOR_REPO 可指定）" >&2; exit 1; }

case "$PLATFORM" in
  linux)
    out="$STAGE/cargo/release"
    build() { (cd "$SIM" && cargo build -j "$JOBS" --locked --release --target-dir "$STAGE/cargo" "$@"); } ;;
  windows)
    command -v cargo-xwin >/dev/null 2>&1 || command -v cargo-xwin-xwin >/dev/null 2>&1 \
      || { echo "缺少 cargo-xwin（cargo install cargo-xwin）" >&2; exit 1; }
    out="$STAGE/cargo/$TARGET/release"
    build() { (cd "$SIM" && cargo xwin build -j "$JOBS" --locked --release --target "$TARGET" --target-dir "$STAGE/cargo" "$@"); } ;;
  *) echo "不支持 PLATFORM=$PLATFORM" >&2; exit 2 ;;
esac

echo "[adapter:simv2-demo] cargo build simulator（--no-default-features --features $ADAPTER_SIM_FEATURES）"
build -p simulator --no-default-features --features "$ADAPTER_SIM_FEATURES"
echo "[adapter:simv2-demo] cargo build demo-host"
build -p demo-host

mkdir -p "$STAGE/bin"
cp -p "$out/simulator$EXT" "$out/demo-host$EXT" "$STAGE/bin/"   # -p：保留构建时间（交付门禁的新鲜度靠它）
