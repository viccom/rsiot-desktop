#!/usr/bin/env bash
# 冒烟探针工具（被 packaging/smoke-package.sh 与 adapters/<id>/smoke.sh source）。
#
# 约定：调用方先设好 BASE_URL（宿主基址）与 PKG（包目录）。断言函数只累计计数、不中断；
# 进程退出时打印「探针：N 通过 / M 失败」，并以 M > 0 作为非零退出码。

[[ -n "${BASE_URL:-}" && -n "${PKG:-}" ]] || {
  echo "smoke-lib.sh 需要 BASE_URL / PKG 环境变量（由 smoke-package.sh 注入）" >&2
  exit 2
}
SMOKE_TMP="$(mktemp -d)"
SMOKE_PASS=0
SMOKE_FAIL=0
SMOKE_BODY="$SMOKE_TMP/body"
SMOKE_HEAD="$SMOKE_TMP/head"
finish() {
  rm -rf "$SMOKE_TMP"
  echo "探针：$SMOKE_PASS 通过 / $SMOKE_FAIL 失败"
  [[ "$SMOKE_FAIL" -eq 0 ]]
}
# 退出时：先让调用方清理（定义了 smoke_cleanup 的话，例如停掉起的服务），再汇总并以失败数定退出码。
# 调用方不要再设 EXIT trap——会覆盖掉这里，汇总与退出码就都没了（2026-12-30 冒烟首跑踩到）。
trap 'rc=$?; if declare -F smoke_cleanup >/dev/null; then smoke_cleanup; fi; finish || rc=1; exit $rc' EXIT

smoke_ok() { echo "ok   $*"; SMOKE_PASS=$((SMOKE_PASS + 1)); }
smoke_bad() { echo "FAIL $*" >&2; SMOKE_FAIL=$((SMOKE_FAIL + 1)); }
# peek [字节数=160]：上一次响应体的开头（单行），拼进断言文案
peek() { head -c "${1:-160}" "$SMOKE_BODY" 2>/dev/null | tr '\n' ' '; }

# http <方法> <路径> [期望状态码=200] [JSON 请求体] [curl 额外参数…]
http() {
  local method="$1" path="$2" expect="${3:-200}" body="${4:-}"
  if [[ $# -gt 4 ]]; then shift 4; else shift $#; fi
  local args=(-s -o "$SMOKE_BODY" -D "$SMOKE_HEAD" -w '%{http_code}' -X "$method" --max-time 30) rc=0
  if [[ -n "$body" ]]; then args+=(-H 'content-type: application/json' --data "$body"); fi
  args+=("$@")
  SMOKE_CODE="$(curl "${args[@]}" "$BASE_URL$path")" || rc=$?
  [[ "$rc" -ne 0 ]] && SMOKE_CODE="curl-error($rc)"
  if [[ "$SMOKE_CODE" == "$expect" ]]; then
    smoke_ok "$method $path → $SMOKE_CODE"
  else
    smoke_bad "$method $path → $SMOKE_CODE（期望 $expect）：$(peek)"
  fi
}
# body_has <字面量> [说明]：上一次 http 的响应体包含
body_has() {
  if grep -q -F -- "$1" "$SMOKE_BODY" 2>/dev/null; then
    smoke_ok "响应含「$1」${2:+（$2）}"
  else
    smoke_bad "响应不含「$1」${2:+（$2）}：$(peek 220)"
  fi
}
# header_has <字面量>：上一次 http 的响应头包含（不分大小写）
header_has() {
  if grep -qi -F -- "$1" "$SMOKE_HEAD" 2>/dev/null; then smoke_ok "响应头含「$1」"
  else smoke_bad "响应头不含「$1」"; fi
}
# json_get <表达式，d 为响应体解析结果>：从上一次响应体取值写到 stdout（失败输出空串）
json_get() {
  python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$SMOKE_BODY" "$1" 2>/dev/null || true
}
# sse <路径> <秒数> [至少几条 data 行=2] [curl 额外参数…]：SSE 在限时内有数据帧（验证宿主不缓冲、逐帧透传）
sse() {
  local path="$1" secs="$2" min="${3:-2}"
  if [[ $# -gt 3 ]]; then shift 3; else shift $#; fi
  local out lines
  out="$(curl -s -N --max-time "$secs" "$@" "$BASE_URL$path" 2>/dev/null || true)"
  lines="$(printf '%s\n' "$out" | grep -c '^data:' || true)"
  if [[ "$lines" -ge "$min" ]]; then
    smoke_ok "SSE $path：${secs}s 内收到 $lines 帧"
  else
    smoke_bad "SSE $path：${secs}s 内只收到 $lines 帧（期望 ≥ $min）：$(printf '%s' "$out" | head -c 220 | tr '\n' ' ')"
  fi
}
# check <描述> <命令…>：命令退出码为 0 即通过
check() {
  local what="$1"; shift
  if "$@" >/dev/null 2>&1; then smoke_ok "$what"; else smoke_bad "$what（命令失败：$*）"; fi
}
