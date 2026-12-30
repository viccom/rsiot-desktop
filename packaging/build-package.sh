#!/usr/bin/env bash
# 组装便携包 —— 通用组装器。一个「适配包」把「某个前后端系统如何变成便携包」写成数据：
#   adapters/<id>/adapter.toml   清单：哪些可执行、哪些载荷、从哪来、如何核对（唯一事实源）
#   adapters/<id>/build.sh       可选：构建适配包自带的可执行 → $STAGE/bin/
#   adapters/<id>/verify.sh      可选：只属于这个适配包的打包期静态门禁；可向 $STAGE/buildinfo.txt 追加说明行
# 基座这里只做与具体系统无关的事：编 CLI/宿主、落壳与 console.toml、拷载荷、通用门禁、出交付物。
# 新接一个系统 = 新增一个 adapters/<id>/ 目录，不改本脚本。
#
# 用法：packaging/build-package.sh [--adapter <id>] [--platform linux|windows] [--out <dir>] [--zip]
#   --adapter  适配包 id（adapters/ 下的目录名；缺省 rsiot = rs-iot 演示包）。列出全部：ls adapters
#   --out      不带 --zip：解包目录落在 <out>/<package_dir>/（缺省 dist/<platform>/<id>/），可直接运行/冒烟
#              带 --zip   ：交付物落 <out>/：zip + ZIP.sha256 + buildinfo.txt + package-manifest.txt
#   --zip      出交付包（zip 内顶层目录 = <package_dir>；zip 名 rsiot-desktop-<platform>-<日期>-<档位>.zip）
# 环境变量：RSIOT_WORKSPACE（多仓工作区根，缺省本仓上一级）、JOBS（缺省 2，本机内存约束）、
#   WINDOWS_TARGET（交叉目标）、SHELL_BIN（壳可执行；缺省自动取 packaging/build-tauri-*.sh 的产物）、
#   以及清单里各二进制 / 命名根声明的覆盖变量（如 RSIOT_BIN / SIMULATOR_BIN / SIMULATOR_REPO）。
#
# 包布局（2026-12-29 用户裁决，verify-package-shape.sh 锁形状）：包根只留壳一个可执行文件 + console.toml；
# 其余可执行一律在 bin/；壳的外壳页在 shell/；载荷按清单落位。
#
# 「交付字节 = 测过字节」：所有输入/产出二进制按 `file` 校验平台格式，不符即失败；组装后再过
# verify-package-shape.sh（新鲜度 / 源码标记 / 形状 / 配置可被当前内核加载）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=packaging/common.sh
source "$ROOT/packaging/common.sh"
WORKSPACE="${RSIOT_WORKSPACE:-$(desktop_workspace_root "$ROOT")}"
ADAPTER="rsiot"
PLATFORM="linux"
OUT=""
ZIP=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --adapter) ADAPTER="$2"; shift 2 ;;
    --platform) PLATFORM="$2"; shift 2 ;;
    --out) OUT="$2"; shift 2 ;;
    --zip) ZIP=1; shift ;;
    -h|--help) sed -n '2,25p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "未知参数 $1（--help 看用法）" >&2; exit 2 ;;
  esac
done
case "$PLATFORM" in
  linux) EXT="" ;;
  windows) EXT=".exe" ;;
  *) echo "不支持 PLATFORM=$PLATFORM" >&2; exit 2 ;;
esac

die() { echo "[package] $*" >&2; exit 1; }

# ---- 适配包清单 → shell 变量（唯一 TOML 解析点；清单写错在这里 fail-fast）----
ADAPTER_DIR="$ROOT/adapters/$ADAPTER"
[[ -f "$ADAPTER_DIR/adapter.toml" ]] || {
  echo "未知适配包 '$ADAPTER'（已有：$(cd "$ROOT/adapters" && ls -d */ 2>/dev/null | tr -d / | tr '\n' ' ')）" >&2
  exit 2
}
ADAPTER_SH="$(python3 "$ROOT/packaging/adapter.py" "$ADAPTER_DIR/adapter.toml" \
  --platform "$PLATFORM" --root "$ROOT" --workspace "$WORKSPACE")" || exit 2
eval "$ADAPTER_SH"

JOBS="${JOBS:-2}"
WINDOWS_TARGET="${WINDOWS_TARGET:-x86_64-pc-windows-msvc}"
STAGE="$ROOT/target/package/$ADAPTER_ID-$PLATFORM"      # 适配包构建产物的暂存目录（依赖缓存跨次保留）
STAMP="$(date +%Y%m%d)"

# commit + 工作树是否干净：包里的字节可能来自未提交改动，必须标出来
git_of() {
  local head dirty
  head="$(git -C "$1" rev-parse --short HEAD 2>/dev/null || { echo unknown; return; })"
  dirty="$(git -C "$1" status --porcelain 2>/dev/null | head -1)"
  [[ -n "$dirty" ]] && head="$head-dirty"
  printf '%s' "$head"
}
# 目录下（排除 target/.git/node_modules）最新 mtime 的 epoch 秒
newest_mtime() {
  find "$1" \( -path '*/target' -o -path '*/.git' -o -path '*/node_modules' \) -prune -o -type f -printf '%T@\n' 2>/dev/null \
    | sort -n | tail -1 | cut -d. -f1
}
is_fresh() {  # $1 产物  $2 源码目录：产物不早于源码最新改动
  local a b
  b="$(newest_mtime "$2")"
  [[ -z "$b" ]] && return 0
  a="$(stat -c %Y "$1")"
  [[ "$a" -ge "$b" ]]
}

# ---- 基座可执行：rsiotctl / webapp-host 现编（linux 用 cargo build，windows 用 cargo xwin，
# 避免把 ELF 打进 .exe 包——2026-12-29 实测踩到）----
if [[ "$PLATFORM" == windows ]]; then
  BUILD_CMD="cargo xwin build --release --target $WINDOWS_TARGET -p rsiot-desktop-core -p webapp-host"
  BUILD_DIR="$ROOT/target/tauri-windows/$WINDOWS_TARGET/release"
  echo "[package] $BUILD_CMD"
  (cd "$ROOT" && cargo xwin build --release --target "$WINDOWS_TARGET" -j "$JOBS" \
    --target-dir "$ROOT/target/tauri-windows" -p rsiot-desktop-core -p webapp-host)
else
  BUILD_CMD="cargo build --release -p rsiot-desktop-core -p webapp-host"
  BUILD_DIR="$ROOT/target/release"
  echo "[package] $BUILD_CMD"
  (cd "$ROOT" && cargo build -j "$JOBS" --release -p rsiot-desktop-core -p webapp-host)
fi
CTL_BIN="$BUILD_DIR/rsiotctl$EXT"
HOST_BIN="$BUILD_DIR/webapp-host$EXT"

# 本机版 rsiotctl：交叉打包时 exe 跑不了，配置门禁（console.toml 必须能被**当前源码的**内核加载）
# 只能由同一份源码编出的本机版来把关。
HOST_CTL="$ROOT/target/release/rsiotctl"
if [[ ! -x "$HOST_CTL" ]] || ! is_fresh "$HOST_CTL" "$ROOT/core/src"; then
  echo "[package] 构建本机版 rsiotctl（配置门禁用）"
  (cd "$ROOT" && cargo build -j "$JOBS" --release -p rsiot-desktop-core --bin rsiotctl)
fi

# ---- 壳：Tauri 可执行（Windows 交付包必须带）----
# Windows 缺省**每次现建**，而不是复用 target 里的旧 exe：适配包声明了 exe_icon 时经 SHELL_ICON
# 把该图标嵌进 exe；没声明的包也要重建一次，否则会复用上一个包留下的图标（两个包的 exe 图标会串）。
# 外部传入 SHELL_BIN 时按原样使用——此时 exe 图标由调用方负责，交付门禁仍会核对。
if [[ -n "$ADAPTER_EXE_ICON" && ! -f "$ADAPTER_EXE_ICON" ]]; then
  die "适配包声明的 exe_icon 不存在：$ADAPTER_EXE_ICON"
fi
detect_shell() {
  if [[ "$PLATFORM" == windows ]]; then
    echo "$ROOT/target/tauri-windows/$WINDOWS_TARGET/release/rsiot-desktop.exe"
  else
    echo "$ROOT/target/tauri-linux/release/rsiot-desktop"
  fi
}
if [[ "$PLATFORM" == windows ]]; then
  if [[ -n "${SHELL_BIN:-}" ]]; then
    echo "提示：使用外部 SHELL_BIN=$SHELL_BIN（不重建壳；exe 图标由交付门禁核对）" >&2
  else
    icon_note=""
    [[ -n "$ADAPTER_EXE_ICON" ]] && icon_note="，exe 图标 $ADAPTER_EXE_ICON"
    echo "[package] 构建壳（packaging/build-tauri-windows.sh${icon_note}）"
    SHELL_ICON="$ADAPTER_EXE_ICON" bash "$ROOT/packaging/build-tauri-windows.sh"
    SHELL_BIN="$(detect_shell)"
  fi
else
  SHELL_BIN="${SHELL_BIN:-$(detect_shell)}"
fi
if [[ -n "$SHELL_BIN" && ! -f "$SHELL_BIN" ]]; then
  echo "提示：SHELL_BIN 不存在（$SHELL_BIN）→ 包内不含桌面壳" >&2
  SHELL_BIN=""
fi
if [[ "$PLATFORM" == windows && -z "$SHELL_BIN" ]]; then
  die "Windows 交付包必须带壳：先跑 packaging/build-tauri-windows.sh（或用 SHELL_BIN 指定）"
fi

# ---- 适配包可执行：有输入路径的取现成产物，没有的由 build.sh 产出 ----
declare -a SRC=()          # 下标同 BIN_*：进包时的来源路径（"" = 该可执行不进包）
NEED_BUILD=0
for ((i = 0; i < BIN_COUNT; i++)); do
  name="${BIN_NAME[$i]}"
  path="${BIN_PATH[$i]}"
  if [[ -n "$path" ]]; then
    if [[ -f "$path" ]]; then
      SRC[i]="$path"
    elif [[ "${BIN_OPTIONAL[$i]}" == 1 ]]; then
      echo "提示：未找到 $name（$path）→ 不打包（${BIN_ENV[$i]:-无} 可指定）" >&2
      SRC[i]=""
    else
      die "缺少输入二进制：$path（${BIN_ENV[$i]:-该适配包未声明覆盖变量} 可指定）"
    fi
  else
    SRC[i]=""            # build.sh 产出，稍后回填
    NEED_BUILD=1
  fi
done
# 清单里声明的命名根（[roots]…，如 demo 包输出的位置）导出给钩子：ADAPTER_ROOT_<名字>（大写，- 换成 _）
for var in "${!ADAPTER_ROOT_@}"; do export "$var"; done
if [[ "$NEED_BUILD" == 1 ]]; then
  [[ -n "$ADAPTER_BUILD_HOOK" ]] || die "适配包 $ADAPTER_ID 有二进制没有输入路径，却没有 build.sh"
  rm -rf "$STAGE/bin" "$STAGE/buildinfo.txt"
  mkdir -p "$STAGE/bin"
  echo "[package] $(basename "$ADAPTER_BUILD_HOOK")"
  ADAPTER_ID="$ADAPTER_ID" ADAPTER_DIR="$ADAPTER_DIR" ROOT="$ROOT" WORKSPACE="$WORKSPACE" \
    PLATFORM="$PLATFORM" EXT="$EXT" STAGE="$STAGE" JOBS="$JOBS" ADAPTER_SIM_FEATURES="$ADAPTER_SIM_FEATURES" \
    bash "$ADAPTER_BUILD_HOOK"
  for ((i = 0; i < BIN_COUNT; i++)); do
    if [[ -z "${BIN_PATH[$i]}" ]]; then
      built="$STAGE/bin/${BIN_NAME[$i]}$EXT"
      [[ -f "$built" ]] || die "build.sh 没有产出 $built（[[binaries]] name = ${BIN_NAME[$i]}）"
      SRC[i]="$built"
    fi
  done
fi

# ---- 交付字节 = 测过字节：每个输入/产出二进制都得是目标平台的格式 ----
verify_platform() {
  local kind="$1" path="$2"
  [[ -f "$path" ]] || return 0
  local info
  info="$(file -b "$path")"
  case "$PLATFORM" in
    windows)
      [[ "$info" == PE32* ]] || die "$kind 不是 Windows 可执行文件：$path → $info" ;;
    linux)
      [[ "$info" == ELF* ]] || die "$kind 不是 Linux 可执行文件：$path → $info" ;;
  esac
  echo "[package] $kind: $(basename "$path")（$(echo "$info" | cut -c1-70)）"
}
verify_platform "rsiotctl" "$CTL_BIN"
verify_platform "webapp-host" "$HOST_BIN"
verify_platform "shell" "$SHELL_BIN"
for ((i = 0; i < BIN_COUNT; i++)); do [[ -n "${SRC[i]}" ]] && verify_platform "${BIN_NAME[$i]}" "${SRC[i]}"; done

# ---- 组装 ----
OUT="${OUT:-$ROOT/dist/$PLATFORM/$ADAPTER_ID}"
OUT="$(realpath -m "$OUT")"
if [[ "$ZIP" == 1 ]]; then
  STAGE_ROOT="$STAGE/stage"       # 交付物只有四个文件，解包目录不出现在交付目录里
  PKG="$STAGE_ROOT/$ADAPTER_PACKAGE_DIR"
else
  STAGE_ROOT="$OUT"
  PKG="$OUT/$ADAPTER_PACKAGE_DIR"
fi
# rm -rf 之前把目标钉死：包目录 = <out>/<单段目录名>，绝不可能是根 / 仓根 / 工作区根
[[ "$ADAPTER_PACKAGE_DIR" != */* && "$PKG" != "/" && "$PKG" != "$ROOT" && "$PKG" != "$WORKSPACE" \
  && "$PKG" != "$OUT" && -n "$ADAPTER_PACKAGE_DIR" ]] || die "拒绝清理异常的包目录：$PKG"
rm -rf "$PKG"
mkdir -p "$PKG/bin" "$PKG/shell"

# 可执行一律**保留 mtime** 拷贝：交付门禁的「新鲜度」比的是包内文件的 mtime 与源码最新改动。
# 普通 cp 会把时间刷成拷贝时刻，过期产物一进包就「变新」，那条门禁等于不存在
#（2026-12-30 门禁自测发现：上一版交付包里所有二进制的 mtime 都是打包时刻）。
copy_bin() {
  local src="$1" dst="$2"
  cp -p "$src" "$dst"
  [[ "$(stat -c %Y "$src")" == "$(stat -c %Y "$dst")" ]] \
    || die "拷贝未保留 mtime：$src → $dst（新鲜度门禁会失效）"
}

# 包根唯一可执行文件 = 壳；其余可执行一律 bin/
copy_bin "$CTL_BIN" "$PKG/bin/rsiotctl$EXT"
copy_bin "$HOST_BIN" "$PKG/bin/webapp-host$EXT"
for ((i = 0; i < BIN_COUNT; i++)); do
  [[ -n "${SRC[i]}" ]] && copy_bin "${SRC[i]}" "$PKG/bin/${BIN_NAME[$i]}$EXT"
done
[[ -n "$SHELL_BIN" ]] && copy_bin "$SHELL_BIN" "$PKG/$ADAPTER_ROOT_EXE$EXT"

# 外壳页 + 启动引导页（宿主运行时从磁盘 shell/ 直读；Tauri 另按 frontendDist 把同一目录嵌进壳）
find "$ROOT/webapp-host/assets/shell" -maxdepth 1 -type f -exec cp {} "$PKG/shell/" \;

bin_present() {  # $1 = [[binaries]].name：该可执行是否进包
  local i
  for ((i = 0; i < BIN_COUNT; i++)); do
    [[ "${BIN_NAME[$i]}" == "$1" ]] && [[ -n "${SRC[i]}" ]] && return 0
  done
  return 1
}

# console.toml + 机密注入：占位符由环境变量在打包时替换；未设则删除所在行（不把 token 提交进仓）
cp "$ADAPTER_CONSOLE_TOML" "$PKG/console.toml"
for ((i = 0; i < SECRET_COUNT; i++)); do
  placeholder="${SECRET_PLACEHOLDER[$i]}"
  env_name="${SECRET_ENV[$i]}"
  if [[ -n "${!env_name:-}" ]]; then
    python3 - "$PKG/console.toml" "$placeholder" "${!env_name}" <<'PY'
import sys, pathlib
path, placeholder, value = sys.argv[1], sys.argv[2], sys.argv[3]
p = pathlib.Path(path); t = p.read_text()
assert placeholder in t, f"console.toml 缺占位符 {placeholder}"
p.write_text(t.replace(placeholder, value))
PY
  else
    python3 - "$PKG/console.toml" "$placeholder" <<'PY'
import sys, pathlib
p = pathlib.Path(sys.argv[1]); t = p.read_text()
out = [ln for ln in t.splitlines() if sys.argv[2] not in ln]
p.write_text("\n".join(out) + "\n")
PY
    echo "提示：未设 $env_name，console.toml 去掉含 $placeholder 的行（对应功能显示未配置）" >&2
  fi
done

# 载荷：目录 → rsync 目录内容；单文件 → 拷贝（可带字面替换）；requires / platforms 不满足则跳过
for ((i = 0; i < PAYLOAD_COUNT; i++)); do
  src="${PAYLOAD_SRC[$i]}"
  dst="${PAYLOAD_DST[$i]}"
  requires="${PAYLOAD_REQUIRES[$i]}"
  platforms="${PAYLOAD_PLATFORMS[$i]}"
  if [[ -n "$requires" ]] && ! bin_present "$requires"; then continue; fi
  if [[ -n "$platforms" && " $platforms " != *" $PLATFORM "* ]]; then continue; fi
  if [[ "$dst" == */ ]]; then
    [[ -d "$src" ]] || die "载荷源目录不存在：$src"
    mkdir -p "$PKG/$dst"
    rsync -a --delete "$src" "$PKG/$dst"
  else
    [[ -f "$src" ]] || die "载荷源文件不存在：$src"
    mkdir -p "$PKG/$(dirname "$dst")"
    if [[ "${PAYLOAD_REPLACE[$i]}" != "[]" ]]; then
      python3 - "$src" "$PKG/$dst" "${PAYLOAD_REPLACE[$i]}" <<'PY'
import json, sys
src, dst, pairs = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
data = open(src, "rb").read()
for old, new in pairs:
    hits = data.count(old.encode())
    if not hits:
        sys.exit(f"载荷 {dst}：替换目标 {old!r} 未出现（源文件变了？核对 adapter.toml 的 replace）")
    data = data.replace(old.encode(), new.encode())
    print(f"[package] {dst}: {old!r} → {new!r} ×{hits}")
open(dst, "wb").write(data)
PY
    else
      cp "$src" "$PKG/$dst"
    fi
  fi
done
: > "$PKG/portable.marker"   # 便携模式：数据落包根 ./data

# ---- 仿真器门禁（包内随带 simulator 的适配包共用）：plant 所需 feature ⊆ 声明；rest.bind 与 health 一致 ----
SIM_FEATURES_LINE=""
if [[ -n "$ADAPTER_SIM_BIN" ]] && bin_present "$ADAPTER_SIM_BIN"; then
  features="${SIMULATOR_FEATURES:-$ADAPTER_SIM_FEATURES}"
  python3 "$ROOT/packaging/check-sim-features.py" "$PKG/$ADAPTER_SIM_PLANT" "$features"
  python3 "$ROOT/packaging/check-sim-port.py" "$PKG/console.toml" "$PKG/$ADAPTER_SIM_PLANT" "$ADAPTER_SIM_BIN"
  SIM_FEATURES_LINE="$features（打包期已静态核对 ⊇ $ADAPTER_SIM_PLANT 所需；Windows 运行期自检：bin\\${ADAPTER_SIM_BIN}.exe check $(echo "$ADAPTER_SIM_PLANT" | tr '/' '\\')）"
fi

# ---- 适配包专属静态门禁（在通用门禁之前）----
if [[ -n "$ADAPTER_VERIFY_HOOK" ]]; then
  echo "[package] $(basename "$ADAPTER_VERIFY_HOOK")"
  PKG="$PKG" STAGE="$STAGE" PLATFORM="$PLATFORM" EXT="$EXT" ROOT="$ROOT" WORKSPACE="$WORKSPACE" \
    ADAPTER_ID="$ADAPTER_ID" ADAPTER_DIR="$ADAPTER_DIR" ADAPTER_SIM_FEATURES="$ADAPTER_SIM_FEATURES" \
    bash "$ADAPTER_VERIFY_HOOK"
fi

# ---- buildinfo：来源 commit + 每文件 sha256 ----
inputs="SHELL_BIN=${SHELL_BIN:-<none>}"
for ((i = 0; i < BIN_COUNT; i++)); do
  [[ -n "${SRC[i]}" ]] || continue
  label="${BIN_ENV[$i]}"; [[ -z "$label" ]] && label="${BIN_NAME[$i]}"
  inputs+=" $label=${BIN_PATH[$i]:-<built by ${ADAPTER_BUILD_HOOK#"$ROOT"/}>}"
done
repo_lines=""
for repo in $ADAPTER_REPOS; do
  repo_lines+="$(printf '%-20s %s' "$repo commit:" "$(git_of "$WORKSPACE/$repo")")"$'\n'
done
uncommitted_all="$(git -C "$ROOT" status --porcelain 2>/dev/null | cut -c4-)"
uncommitted_count="$(printf '%s\n' "$uncommitted_all" | grep -c . || true)"
# 未提交路径：不超过 20 个就全列，超过只列前 20 个并注明总数（包里的字节可能来自这些改动，必须可追溯）
uncommitted="$(printf '%s\n' "$uncommitted_all" | head -20 | paste -sd ',' -)"
[[ "$uncommitted_count" -gt 20 ]] && uncommitted+=" …（共 $uncommitted_count 个）"
{
  echo "rsiot-desktop portable package ($PLATFORM) built $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "adapter: $ADAPTER_ID — $ADAPTER_TITLE（variant $ADAPTER_VARIANT）"
  echo "rsiot-desktop commit: $(git_of "$ROOT")"
  if [[ -n "$uncommitted" ]]; then
    echo "rsiot-desktop uncommitted: $uncommitted_count 个未提交路径（${uncommitted}）"
  fi
  printf '%s' "$repo_lines"
  echo "build: $BUILD_CMD (rustc $(rustc --version | cut -d' ' -f2))"
  echo "inputs: $inputs"
  [[ -n "$SIM_FEATURES_LINE" ]] && echo "simulator features: $SIM_FEATURES_LINE"
  [[ -n "$ADAPTER_EXE_ICON" ]] && echo "exe icon: $ADAPTER_EXE_ICON（构建期经 SHELL_ICON → TAURI_CONFIG 覆盖 bundle.icon 嵌入壳 exe；门禁 packaging/pe-icon.py 核对）"
  echo "layout: root exe = $ADAPTER_ROOT_EXE$EXT only; bin/ = $(ls "$PKG/bin" | sed 's/\.exe$//' | tr '\n' ' ' | sed 's/ $//'); close_behavior = $(python3 -c 'import sys,tomllib; print(tomllib.load(open(sys.argv[1],"rb")).get("app",{}).get("close_behavior","<default>"))' "$PKG/console.toml")"
  [[ -f "$STAGE/buildinfo.txt" ]] && cat "$STAGE/buildinfo.txt"
  echo
  echo "sha256:"
  (cd "$PKG" && find . -type f ! -name buildinfo.txt | sort | xargs sha256sum)
} > "$PKG/buildinfo.txt"

# ---- 组装后核对交付字节（平台格式 + 新鲜度 + 源码标记 + 形状 + 配置可加载）----
echo "[package] 交付字节核对"
HOST_CTL="$HOST_CTL" bash "$ROOT/packaging/verify-package-shape.sh" \
  --platform "$PLATFORM" --manifest "$ADAPTER_DIR/adapter.toml" "$PKG" \
  || die "包内二进制与源码不一致，拒绝交付"

if [[ "$ZIP" == 1 ]]; then
  mkdir -p "$OUT"
  ZIP_FILE="$OUT/rsiot-desktop-$PLATFORM-$STAMP-$ADAPTER_VARIANT.zip"
  rm -f "$ZIP_FILE"       # zip 默认是「追加/更新」，留着上一次的包会把过期条目混进来
  (cd "$STAGE_ROOT" && zip -qr "$ZIP_FILE" "$ADAPTER_PACKAGE_DIR")
  (cd "$OUT" && sha256sum "$(basename "$ZIP_FILE")") > "$OUT/ZIP.sha256"
  (cd "$PKG" && find . -type f | sort | xargs sha256sum) > "$OUT/package-manifest.txt"
  cp "$PKG/buildinfo.txt" "$OUT/buildinfo.txt"
  rm -rf "$STAGE_ROOT"
  unzip -tq "$ZIP_FILE" >/dev/null || die "zip 自检失败：$ZIP_FILE"
  echo "[package] 交付物：$OUT（$(du -sh "$OUT" | cut -f1)；zip 内 $(unzip -Z1 "$ZIP_FILE" | grep -vc '/$') 个文件）"
  echo "[package] dist 目录名建议：$STAMP-$(git_of "$ROOT")-$ADAPTER_VARIANT"
else
  echo "[package] 便携包：$PKG（$(du -sh "$PKG" | cut -f1)）"
  # 交付字节 = 测过字节：包内 rsiotctl doctor 必须通过（缺程序/端口/可写性）
  if [[ "$PLATFORM" == linux ]]; then
    echo "[package] doctor（包内）"
    (cd "$PKG" && ./bin/rsiotctl doctor) || die "包内 doctor 失败"
  else
    echo "[package] windows 包：rsiotctl doctor 需在 Windows 上运行验证（本机无法执行 .exe）"
  fi
fi
