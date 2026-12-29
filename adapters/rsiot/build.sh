#!/usr/bin/env bash
# rs-iot 适配包：构建本适配包自带的可执行文件。
#
# 契约（由 packaging/build-package.sh 调用并注入环境变量）：
#   PLATFORM linux|windows   EXT ""|.exe   STAGE 暂存目录   ROOT 本仓根   WORKSPACE 多仓工作区根   JOBS 并行度
#   产出：$STAGE/bin/<name>$EXT（name = adapter.toml 的 [[binaries]].name）
set -euo pipefail
: "${PLATFORM:?}" "${STAGE:?}" "${ROOT:?}"
[[ -n "${EXT+set}" ]] || { echo "EXT 未注入（空值请用 EXT=）" >&2; exit 1; }   # Linux 的 EXT 是空串，只拦「未注入」

GO_BIN="${GO_BIN:-go}"
command -v "$GO_BIN" >/dev/null 2>&1 || { echo "缺少 go（rsiot-init 是 Go 程序）：$GO_BIN" >&2; exit 1; }

# rs-iot 适配包的初始化工具：Go 单二进制、仅标准库；CGO 关闭可静态交叉。
GOOS_TARGET=linux
[[ "$PLATFORM" == windows ]] && GOOS_TARGET=windows

mkdir -p "$STAGE/bin"
echo "[adapter:rsiot] go build rsiot-init ($GOOS_TARGET/amd64)"
(cd "$ROOT/adapters/rsiot/rsiot-init" && CGO_ENABLED=0 GOOS="$GOOS_TARGET" GOARCH=amd64 \
  "$GO_BIN" build -trimpath -o "$STAGE/bin/rsiot-init$EXT" .)
echo "[adapter:rsiot] go: $("$GO_BIN" version)"
