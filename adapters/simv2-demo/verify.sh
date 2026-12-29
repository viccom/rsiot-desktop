#!/usr/bin/env bash
# simulator-v2 演示适配包：只属于本适配包的打包期静态门禁 + buildinfo 附加行。
# 通用门禁（平台格式/新鲜度/标记/形状/配置可加载 + 仿真器 feature 与端口）在 packaging/ 那边，这里不重复。
#
# 契约（由 packaging/build-package.sh 在载荷落位之后、通用门禁之前调用并注入环境变量）：
#   PKG 包目录   STAGE 暂存目录（本脚本向 $STAGE/buildinfo.txt 追加行）   PLATFORM   ROOT   WORKSPACE   ADAPTER_ROOT_<名字>
set -euo pipefail
: "${PKG:?}" "${STAGE:?}" "${ROOT:?}" "${WORKSPACE:?}"

# demo-host 的 --bind / --sim、[catalog.*].health、[host] 的 listen 与上游：端口在 console.toml 里写了多处，
# 改一处漏其余是常见事故（健康检查永不就绪 / 反代打到别的端口）。这里不写死端口号，只要求彼此一致。
python3 - "$PKG/console.toml" <<'PY'
import sys, tomllib

c = tomllib.load(open(sys.argv[1], "rb"))
cat = c["catalog"]
missing = [name for name in ("simulator", "demohost", "host") if not cat.get(name, {}).get("health")]
if missing:
    print(f"console.toml 的 [catalog.*] 缺 health：{missing}（没有健康检查 = 进程一起来就算就绪，宿主可能在后端监听前启动）", file=sys.stderr)
    sys.exit(1)
args = cat["demohost"]["args"]
bind, sim_arg = args[args.index("--bind") + 1], args[args.index("--sim") + 1]
problems = []
if sim_arg.replace("http://", "") != cat["simulator"]["health"].replace("http://", "").rstrip("/"):
    problems.append(f"demo-host --sim {sim_arg} ≠ simulator health {cat['simulator']['health']}")
if bind != cat["demohost"]["health"].replace("http://", "").rstrip("/"):
    problems.append(f"demo-host --bind {bind} ≠ demohost health {cat['demohost']['health']}")
if c["host"]["upstreams"].get("demo") != f"http://{bind}":
    problems.append(f"host.upstreams.demo {c['host']['upstreams'].get('demo')} ≠ http://{bind}")
if problems:
    print("console.toml 端口不一致：\n  " + "\n  ".join(problems), file=sys.stderr)
    sys.exit(1)
print(f"console.toml 端口一致：simulator {sim_arg} / demo-host {bind} / webapp-host {c['host']['listen']}")
PY

[[ -f "$PKG/web/hmi/index.html" ]] || { echo "缺 web/hmi/index.html（HMI 前端没进包）" >&2; exit 1; }
screens="$(find "$PKG/seed/screens" -name '*.json' 2>/dev/null | wc -l)"
[[ "$screens" -ge 1 ]] || { echo "seed/screens 里没有画面（演示种子没进包）" >&2; exit 1; }
plant_rest="$(grep -oE 'bind: "[^"]+"' "$PKG/simulator/plant.yaml" | head -1 | cut -d'"' -f2)"
demo_rest="$(grep -oE 'bind: "[^"]+"' "${ADAPTER_ROOT_DEMO:-/nonexistent}/plant.yaml" 2>/dev/null | head -1 | cut -d'"' -f2)"
[[ -n "$plant_rest" ]] || { echo "simulator/plant.yaml 里找不到 rest.bind" >&2; exit 1; }

git_of() {
  local head dirty
  head="$(git -C "$1" rev-parse --short HEAD 2>/dev/null || { echo unknown; return; })"
  dirty="$(git -C "$1" status --porcelain 2>/dev/null | head -1)"
  [[ -n "$dirty" ]] && head="$head-dirty"
  printf '%s' "$head"
}

close_line="$(python3 - "$PKG/console.toml" <<'PY'
import sys, tomllib
behavior = tomllib.load(open(sys.argv[1], "rb"))["app"].get("close_behavior", "<default>")
notes = {
    "tray": "× 最小化到托盘，后台继续运行；托盘/面板「完全退出」或 bin\\rsiotctl stop 全停",
    "keep": "关窗后后台继续运行；面板「完全退出」或 bin\\rsiotctl stop 全停",
    "stop": "关窗即全停并退出",
}
print(f"关窗 = {behavior}（{notes.get(behavior, '按 console.toml 的 [app] close_behavior')}）")
PY
)"

{
  echo "demo payload: ${ADAPTER_ROOT_DEMO:-<demo 根>}（web/hmi、seed、plant.yaml、scripts/*.lua 的来源目录，文件时间 $(find "$PKG/web/hmi" "$PKG/seed" -type f -printf '%TY-%Tm-%Td\n' | sort | tail -1)；plant 的 rest.bind 由 ${demo_rest:-<源>} 改写为 $plant_rest。来源目录是 simulator-v2/demo-output/… 时即 12-21 演示包原样输出；否则按上面各仓 commit 现生成）"
  echo "demo: HMI 画面 $(find "$PKG/seed/screens" -name '*.json' -printf '%f\n' | sed 's/\.json$//' | sort | tr '\n' ' ' | sed 's/ $//')；HMI 前端 $(find "$PKG/web/hmi" -type f | wc -l) 个文件；$close_line"
  echo "lua io: 本档位 simulator 编入 Lua 客户端通讯（ctx.io：TCP/UDP/串口）；运行时由 plant 的 lua.io.enable 门控，默认关闭"
} >> "$STAGE/buildinfo.txt"
