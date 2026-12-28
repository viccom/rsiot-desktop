#!/usr/bin/env bash
# 同步三套外置前端 dist 到 rsiot-desktop/web/（可重复执行，幂等）。
#
# - web/admin ← rs-iot/frontend-v2/dist        （原样，API 基址已固化 /api/rsiot/api/v1 + /api/gw/login）
# - web/hmi   ← hmi-studio-v2/dist            （原样，base=/hmi/，资源 /hmi/assets|models）
# - web/sim   ← simulator-v2/crates/simulator/web（副本重定：/assets→/sim/assets、/api/v1→/api/sim）
#
# 改完前端只需在各源仓重打包后重跑本脚本；Rust（webapp-host / rs-iot / simulator）无需重编。
# 源路径可用 ADMIN_SRC / HMI_SRC / SIM_SRC 覆盖（例如指向 CI 产物目录）。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"

ADMIN_SRC="${ADMIN_SRC:-$WORKSPACE/rs-iot/frontend-v2/dist}"
HMI_SRC="${HMI_SRC:-$WORKSPACE/hmi-studio-v2/dist}"
SIM_SRC="${SIM_SRC:-$WORKSPACE/simulator-v2/crates/simulator/web}"

for src in "$ADMIN_SRC" "$HMI_SRC" "$SIM_SRC"; do
  [[ -d "$src" ]] || { echo "sync-web: 源目录不存在: $src" >&2; exit 1; }
done
[[ -f "$ADMIN_SRC/index.html" ]] || { echo "sync-web: 缺 $ADMIN_SRC/index.html" >&2; exit 1; }
[[ -f "$HMI_SRC/index.html" ]] || { echo "sync-web: 缺 $HMI_SRC/index.html" >&2; exit 1; }
[[ -f "$SIM_SRC/index.html" ]] || { echo "sync-web: 缺 $SIM_SRC/index.html" >&2; exit 1; }

sync_dir() {
  local src="$1" dst="$2"
  mkdir -p "$dst"
  rsync -a --delete "$src/" "$dst/"
}

sync_dir "$ADMIN_SRC" "$ROOT/web/admin"
sync_dir "$HMI_SRC" "$ROOT/web/hmi"

# 仿真台控制台：只取运行时四件（不含 web/test 的 node 单测），按宿主挂载布局
# 落 web/sim/index.html + web/sim/assets/{app.js,app.css,generation.js}，再重定前缀。
rsync -a --delete --exclude='test/' "$SIM_SRC/" "$ROOT/web/sim/"
python3 - "$ROOT/web/sim" <<'PY'
import sys
from pathlib import Path

root = Path(sys.argv[1])
assets = root / "assets"
assets.mkdir(exist_ok=True)

def rewrite(name: str, text: str) -> str:
    # 1) 根绝对资源 → /sim 前缀（index.html 的 css/js + app.js 的 ES module 导入）
    text = text.replace("/assets/", "/sim/assets/")
    if name in ("app.js", "generation.js", "index.html"):
        # 2) 仿真器 API 前缀 → /api/sim（宿主再映射回 /api/v1，见 webapp-host route()）
        text = text.replace("/api/v1/", "/api/sim/")
    if name == "app.js":
        # 3) 统一宿主判定：原 /simulator/ 前缀 → 桌面宿主的 /sim/，保留「HMI 演示」链接
        text = text.replace("'/simulator/'", "'/sim/'").replace("'/simulator'", "'/sim'")
    return text

keep = {"app.js", "app.css", "generation.js"}
for stale in assets.iterdir():
    if stale.is_file() and stale.name not in keep:
        stale.unlink()
for name in keep:
    src = root / name
    (assets / name).write_text(rewrite(name, src.read_text(encoding="utf-8")), encoding="utf-8")
    src.unlink()
index_src = root / "index.html"
index_path = root / "index.html"
index_path.write_text(rewrite("index.html", index_src.read_text(encoding="utf-8")), encoding="utf-8")

app = (assets / "app.js").read_text(encoding="utf-8")
gen = (assets / "generation.js").read_text(encoding="utf-8")
index = index_path.read_text(encoding="utf-8")
assert "/api/v1/" not in app, "app.js 仍残留 /api/v1/（重定失败）"
assert "/api/v1/" not in gen, "generation.js 仍残留 /api/v1/（重定失败）"
assert '"/assets/' not in index and '"/assets/' not in app, "仍残留根绝对 /assets/"
assert "/sim/assets/app.js" in index and "/sim/assets/app.css" in index
assert "/api/sim/config/plant" in app and "/api/sim/features" in gen
print("sync-web: sim 重定完成（index.html + assets/{app.js,app.css,generation.js}）")
PY

echo "sync-web: 完成 → web/admin, web/hmi, web/sim"
