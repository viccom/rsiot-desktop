#!/usr/bin/env bash
# 打包脚本共用的小函数（被 packaging/build-package.sh / verify-package-shape.sh / smoke-package.sh source）。

# 多仓工作区根（各兄弟仓的 target/ 产物都在它下面）。
# 缺省 = 本仓**主检出**的上一级：本仓若是 git worktree（.claude/worktrees/<name> 下），
# `$ROOT/..` 会指到 worktrees/ 而不是工作区——用 git 公共目录定位主检出才对（2026-12-30 实测踩到）。
# 可用 RSIOT_WORKSPACE 覆盖（指向任意一个含各兄弟仓的目录）。
desktop_workspace_root() {
  local root="$1" common
  if common="$(git -C "$root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" && [[ -n "$common" ]]; then
    realpath -m "$(dirname "$common")/.."
  else
    realpath -m "$root/.."
  fi
}
