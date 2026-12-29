#!/usr/bin/env bash
# Linux 运行冒烟——交付前的行为验证（交叉打包的 exe 在本机跑不了，所以用同一份源码编出的 Linux 包
# 把「编排 + 钩子 + 宿主路由 + 停止语义」整条链跑一遍）：
#   doctor → start → 适配包探针（adapters/<id>/smoke.sh）→ 面板「停止全部 / 再启动」→ 全停 → 无残留
# 适配包探针与平台无关：Windows 真机按同一份 smoke.sh 的清单逐条验即可。
#
# 用法：packaging/smoke-package.sh [--adapter <id>] <解包的 Linux 便携包目录>
# 退出码：0 全部通过；1 有失败（含停止后有残留进程/端口）；2 用法/环境错误。
set -euo pipefail

ADAPTER="rsiot"
PKG=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --adapter) ADAPTER="$2"; shift 2 ;;
    -h|--help) sed -n '2,12p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "未知参数 $1（--help 看用法）" >&2; exit 2 ;;
    *) PKG="$1"; shift ;;
  esac
done
[[ -n "$PKG" ]] || { sed -n '2,12p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }
PKG="$(cd "$PKG" && pwd)"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=packaging/common.sh
source "$ROOT/packaging/common.sh"
WORKSPACE="$(desktop_workspace_root "$ROOT")"
CTL="$PKG/bin/rsiotctl"
CFG="$PKG/console.toml"
[[ -x "$CTL" && -f "$CFG" ]] || { echo "只能冒烟 Linux 包：需要解包目录里有可执行的 bin/rsiotctl 与 console.toml（$PKG）" >&2; exit 2; }

eval "$(python3 "$ROOT/packaging/adapter.py" "$ROOT/adapters/$ADAPTER/adapter.toml" \
  --platform linux --root "$ROOT" --workspace "$WORKSPACE")" || exit 2
[[ -n "$ADAPTER_SMOKE_HOOK" ]] || { echo "适配包 $ADAPTER 没有 smoke.sh（运行探针）" >&2; exit 2; }

BASE_URL="$(python3 -c 'import sys,tomllib; print("http://" + tomllib.load(open(sys.argv[1], "rb"))["host"]["listen"])' "$CFG")"
# 编排锁：<state_dir>/orchestrator.lock 记着持有者 PID，start/stop（含钩子）做完才删。
# 面板的启动/停止是异步的：服务健康 ≠ 操作结束（post_start 钩子还在跑），此时 rsiotctl 会报「另一个编排器正在运行」。
LOCK_FILE="$PKG/$(python3 -c 'import sys,tomllib; a=tomllib.load(open(sys.argv[1], "rb")).get("app", {}); print(a.get("state_dir") or "." + a.get("id", "desktop-console"))' "$CFG")/orchestrator.lock"
lock_held() {
  local pid
  [[ -f "$LOCK_FILE" ]] || return 1        # 没有锁文件 = 没有操作在进行
  pid="$(tr -d '[:space:]' < "$LOCK_FILE" 2>/dev/null)" || return 1
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}
wait_lock_free() {  # $1 说明  $2 限时秒=90
  local what="$1" deadline=$((SECONDS + ${2:-90}))
  while lock_held; do
    if [[ "$SECONDS" -ge "$deadline" ]]; then
      echo "等待超时：$what 之后编排锁仍被持有（$LOCK_FILE → $(tr -d '[:space:]' < "$LOCK_FILE" 2>/dev/null)）" >&2
      return 1
    fi
    sleep 0.5
  done
}

export PKG BASE_URL
smoke_cleanup() { ctl stop >/dev/null 2>&1 || true; }   # smoke-lib.sh 的 EXIT trap 会调用它
# shellcheck source=packaging/smoke-lib.sh
source "$ROOT/packaging/smoke-lib.sh"

ctl() { "$CTL" --config "$CFG" "$@"; }
# 服务状态筛选：status_where <python 布尔表达式，s 为单个服务> → 打印满足条件的服务 id
status_where() {
  ctl status --json | python3 -c '
import json, sys
pred = sys.argv[1]
for s in json.load(sys.stdin):
    if eval(pred):
        print(s["id"])
' "$1"
}
# wait_until <描述> <python 布尔表达式> [秒=60]：直到没有服务违反该条件
wait_until() {
  local what="$1" pred="$2" deadline=$((SECONDS + ${3:-60})) bad
  while :; do
    bad="$(status_where "$pred")"
    [[ -z "$bad" ]] && return 0
    [[ "$SECONDS" -lt "$deadline" ]] || { echo "等待超时：$what（仍不满足：$(echo "$bad" | tr '\n' ' ')）" >&2; return 1; }
    sleep 1
  done
}
# 本包会用到的端口：console.toml 与仿真器 plant 里出现的 <回环或任意地址>:<port>
package_ports() {
  cat "$CFG" "$PKG"/simulator/*.yaml 2>/dev/null \
    | grep -oE '(127\.0\.0\.1|0\.0\.0\.0|localhost):[0-9]{2,5}' | cut -d: -f2 | sort -un
}
listening() { [[ -n "$(ss -ltnH 2>/dev/null | awk '{print $4}' | grep -E "[:.]$1\$")" ]]; }

echo "== 冒烟：$ADAPTER_ID（Linux 包）$PKG =="
echo "宿主：$BASE_URL"

before_busy=" $(for p in $(package_ports); do
  if listening "$p"; then printf '%s ' "$p"; fi
done
true)"   # 末尾 true：循环以「端口空闲」结尾时状态非零，别让 set -e 在这里退出
[[ -z "${before_busy// /}" ]] || echo "提示：启动前已被占用的端口（不算本包残留）：$before_busy"

echo "-- doctor"
if ctl doctor >/dev/null; then smoke_ok "包内 doctor 通过"; else smoke_bad "包内 doctor 未通过"; fi

echo "-- start"
ctl start || smoke_bad "rsiotctl start 失败"
wait_until "全部服务就绪" 'not (s["skipped"] or (s["alive"] and s["healthy"]))' && smoke_ok "start 后全部服务 alive + healthy" || smoke_bad "start 后有服务未就绪"
ctl status

echo "-- 适配包探针（$(basename "$ADAPTER_SMOKE_HOOK")）"
if SMOKE_LIB="$ROOT/packaging/smoke-lib.sh" bash "$ADAPTER_SMOKE_HOOK"; then
  smoke_ok "适配包探针全部通过"
else
  smoke_bad "适配包探针有失败（见上）"
fi

echo "-- 面板「停止全部」：只停后台，宿主常驻"
http POST /__ctl/stop 200 '{}' -H "Origin: $BASE_URL"
wait_lock_free "面板停止" 60 && smoke_ok "面板停止操作结束（编排锁释放）" || smoke_bad "面板停止后编排锁未释放"
wait_until "后台服务停止、宿主仍在" 'not (s["resident"] or (not s["alive"]))' 30 \
  && smoke_ok "停止全部后：后台全停、常驻宿主存活（$(status_where 's["alive"]' | tr '\n' ' ')）" \
  || smoke_bad "停止全部后的状态不符合「只停后台」"
http GET /__shell 200

echo "-- 面板重新启动"
http POST /__ctl/start 200 '{}' -H "Origin: $BASE_URL"
wait_lock_free "面板启动" 120 && smoke_ok "面板启动操作结束（含 post_start 钩子，编排锁释放）" || smoke_bad "面板启动后编排锁未释放"
wait_until "全部服务再次就绪" 'not (s["skipped"] or (s["alive"] and s["healthy"]))' && smoke_ok "重新 start 后全部服务 alive + healthy" || smoke_bad "重新 start 后有服务未就绪"

echo "-- 全停（rsiotctl stop）"
ctl stop >/dev/null || smoke_bad "rsiotctl stop 失败"
wait_until "全部服务停止" 's["alive"]' 30 && smoke_ok "全停后无存活服务" || smoke_bad "全停后仍有存活服务"
leftover_procs="$(pgrep -af "$PKG/bin/" | grep -v pgrep | cut -c1-160 || true)"
if [[ -z "$leftover_procs" ]]; then smoke_ok "无残留进程"; else smoke_bad "残留进程：$leftover_procs"; fi
leftover_ports=""
for p in $(package_ports); do
  [[ "$before_busy" == *" $p "* ]] && continue
  listening "$p" >/dev/null && leftover_ports+=" $p"
done
if [[ -z "$leftover_ports" ]]; then smoke_ok "无残留端口监听（本包端口：$(package_ports | tr '\n' ' ')）"
else smoke_bad "停止后仍在监听：$leftover_ports"; fi
