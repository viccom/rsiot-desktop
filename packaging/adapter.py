#!/usr/bin/env python3
"""适配包清单（`adapters/<id>/adapter.toml`）→ shell 赋值，供 `packaging/build-package.sh` 与
`packaging/verify-package-shape.sh` `eval`。

这是打包脚本唯一的 TOML 解析点。清单写错（未知键、越界路径、悬空引用）在这里 fail-fast（exit 2）
并指明是哪一项，免得错误带到组装中途才以「缺文件」的形式冒出来。

用法：adapter.py <adapter.toml> --platform linux|windows --root <本仓根> --workspace <工作区根>

路径写法（载荷 src、二进制输入路径、fresh 都一样）：
- `repo:<相对路径>` / `workspace:<相对路径>` / `<[roots] 名字>:<相对路径>` —— 跟着命名根走；
- 裸相对路径 —— 相对工作区根（各仓的 target/ 产物都是这种）；
- 绝对路径 —— 原样。
构建机是 Linux，不支持盘符路径。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import sys
import tomllib
from pathlib import Path

TOP_KEYS = {
    "id",
    "title",
    "variant",
    "package_dir",
    "root_exe",
    "console_toml",
    "exe_icon",
    "repos",
    "roots",
    "secrets",
    "binaries",
    "payload",
    "simulator",
}
ROOT_KEYS = {"path", "env"}
SECRET_KEYS = {"placeholder", "env"}
BIN_KEYS = {"name", "env", "optional", "linux", "windows", "fresh", "markers"}
PAYLOAD_KEYS = {"src", "dst", "replace", "requires", "platforms"}
SIMULATOR_KEYS = {"bin", "plant", "features"}
HOOKS = {"BUILD": "build.sh", "VERIFY": "verify.sh", "SMOKE": "smoke.sh"}
NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")


class ManifestError(Exception):
    """清单本身写错（不是运行环境缺东西）。"""


def reject_unknown(table: dict, allowed: set[str], where: str) -> None:
    unknown = sorted(set(table) - allowed)
    if unknown:
        raise ManifestError(f"{where} 有未知键 {unknown}（可用：{sorted(allowed)}）")


def require_str(table: dict, key: str, where: str) -> str:
    value = table.get(key)
    if not isinstance(value, str) or not value.strip():
        raise ManifestError(f"{where} 缺少非空字符串 {key}")
    return value


def compile_manifest(
    data: dict,
    adapter_dir: Path,
    platform: str,
    root: Path,
    workspace: Path,
) -> list[tuple[str, list[str]]]:
    """把清单编译成 `(变量名, [值…])` 列表；标量是单值列表，数组是多值列表。"""
    out: list[tuple[str, list[str]]] = []

    def scalar(name: str, value: object) -> None:
        out.append((name, [str(value)]))

    reject_unknown(data, TOP_KEYS, "清单顶层")
    adapter_id = require_str(data, "id", "清单")
    if adapter_id != adapter_dir.name:
        raise ManifestError(f"id = {adapter_id!r} 与目录名 {adapter_dir.name!r} 不一致")
    for key in ("title", "variant", "package_dir", "root_exe", "console_toml"):
        require_str(data, key, "清单")
    if not NAME_RE.match(data["variant"]):
        raise ManifestError(f"variant 只能用小写字母/数字/-/_：{data['variant']!r}（它进 zip 名与 dist 目录名）")
    for key in ("package_dir", "root_exe"):
        if "/" in data[key] or "\\" in data[key] or data[key] in (".", ".."):
            raise ManifestError(f"{key} 必须是单段名字（不含路径分隔符）：{data[key]!r}")
    if data["root_exe"].lower().endswith(".exe"):
        raise ManifestError(f"root_exe 不带扩展名（打包时按平台补）：{data['root_exe']!r}")

    console = root / data["console_toml"]
    if not console.is_file():
        raise ManifestError(f"console_toml 指向的文件不存在：{console}")

    # exe_icon（可选）：Windows 包根壳 exe 的文件图标（.ico）。构建期经 SHELL_ICON → TAURI_CONFIG
    # 覆盖 bundle.icon 嵌入（tauri-build/src/lib.rs 的 bundle.icon[.ico] 选取），打包后由
    # packaging/pe-icon.py 核对；Linux ELF 无图标资源，该项只在 Windows 包生效。
    exe_icon_decl = data.get("exe_icon")
    if exe_icon_decl is not None:
        if not isinstance(exe_icon_decl, str) or not exe_icon_decl.strip():
            raise ManifestError("exe_icon 必须是非空字符串（<根>:<相对路径>，指向 .ico）")
        if not exe_icon_decl.lower().endswith(".ico"):
            raise ManifestError(f"exe_icon 必须指向 .ico：{exe_icon_decl!r}")

    roots = data.get("roots", {})
    for name, spec in roots.items():
        if not NAME_RE.match(name) or name in ("repo", "workspace"):
            raise ManifestError(f"[roots] 名字非法或与内置根重名：{name!r}")
        reject_unknown(spec, ROOT_KEYS, f"[roots.{name}]")
        require_str(spec, "path", f"[roots.{name}]")

    def root_base(name: str) -> Path:
        if name == "repo":
            return root
        if name == "workspace":
            return workspace
        spec = roots.get(name)
        if spec is None:
            raise ManifestError(f"用了未定义的根 {name!r}（可用：repo、workspace、{sorted(roots)}）")
        override = spec.get("env")
        if override and os.environ.get(override):
            return Path(os.environ[override])
        path = Path(spec["path"])
        return path if path.is_absolute() else workspace / path

    def resolve_prefixed(value: str, what: str) -> Path:
        """`<根>:<相对路径>` / 裸相对路径（相对工作区根）/ 绝对路径 → 绝对路径。"""
        path = Path(value)
        if path.is_absolute():
            return path
        head, sep, _ = value.partition(":")
        if sep and "/" not in head and NAME_RE.match(head):
            if head in ("repo", "workspace") or head in roots:
                return root_base(head) / value[len(head) + 1 :]
            raise ManifestError(
                f"{what} 用了未定义的根 {head!r}（可用：repo、workspace、{sorted(roots)}）：{value!r}"
            )
        return workspace / path

    exe_icon = resolve_prefixed(exe_icon_decl, "exe_icon") if exe_icon_decl is not None else None

    # ---- [roots] 输出：命名根的生效路径（buildinfo 记录用）----
    for name in sorted(roots):
        scalar(f"ADAPTER_ROOT_{name.upper().replace('-', '_')}", root_base(name))

    # ---- [[binaries]] ----
    binaries = data.get("binaries", [])
    bin_names: list[str] = []
    for index, binary in enumerate(binaries):
        where = f"[[binaries]] 第 {index + 1} 项"
        reject_unknown(binary, BIN_KEYS, where)
        name = require_str(binary, "name", where)
        if not NAME_RE.match(name):
            raise ManifestError(f"{where} 的 name 非法：{name!r}")
        bin_names.append(name)
    if len(set(bin_names)) != len(bin_names):
        raise ManifestError(f"[[binaries]] name 重复：{bin_names}")
    build_hook = adapter_dir / HOOKS["BUILD"]

    bin_rows: dict[str, list[str]] = {k: [] for k in ("NAME", "PATH", "ENV", "OPTIONAL", "FRESH", "MARKERS")}
    for binary in binaries:
        name = binary["name"]
        where = f"二进制 {name}"
        env = binary.get("env", "")
        optional = "1" if binary.get("optional", False) else "0"
        if env and not NAME_RE.match(env):
            raise ManifestError(f"{where} 的 env 不是合法环境变量名：{env!r}")
        path: str = ""
        if env and os.environ.get(env):
            path = os.environ[env]
        elif platform in binary:
            path = str(resolve_prefixed(binary[platform], f"{where} 的 {platform} 输入路径"))
        elif not build_hook.is_file():
            raise ManifestError(f"{where} 没有 {platform} 输入路径，而适配包目录没有 {HOOKS['BUILD']}")
        fresh = str(resolve_prefixed(binary["fresh"], f"{where} 的 fresh")) if binary.get("fresh") else ""
        markers = binary.get("markers", [])
        if not isinstance(markers, list) or not all(isinstance(m, str) and m for m in markers):
            raise ManifestError(f"{where} 的 markers 必须是非空字符串数组")
        bin_rows["NAME"].append(name)
        bin_rows["PATH"].append(path)
        bin_rows["ENV"].append(env)
        bin_rows["OPTIONAL"].append(optional)
        bin_rows["FRESH"].append(fresh)
        bin_rows["MARKERS"].append(" ".join(markers))

    # ---- [[payload]] ----
    payload = data.get("payload", [])
    payload_rows: dict[str, list[str]] = {k: [] for k in ("SRC", "DST", "PLATFORMS", "REPLACE", "REQUIRES")}
    for index, entry in enumerate(payload):
        where = f"[[payload]] 第 {index + 1} 项"
        reject_unknown(entry, PAYLOAD_KEYS, where)
        src = require_str(entry, "src", where)
        dst = require_str(entry, "dst", where)
        if dst.startswith("/") or "\\" in dst:
            raise ManifestError(f"{where} 的 dst 必须是包内相对路径：{dst!r}")
        parts = [p for p in dst.split("/") if p not in ("", ".")]
        if not parts or ".." in parts:
            raise ManifestError(f"{where} 的 dst 越出包根：{dst!r}")
        if parts[0] == "bin" or (len(parts) == 1 and parts[0] == data["root_exe"]):
            raise ManifestError(
                f"{where} 的 dst 不能落在 bin/ 或与壳同名（可执行文件一律经 [[binaries]] 进包）：{dst!r}"
            )
        if src.endswith("/") != dst.endswith("/"):
            raise ManifestError(f"{where} 的 src 与 dst 必须同为目录（都以 / 结尾）或同为文件：{src!r} → {dst!r}")
        replace = entry.get("replace", {})
        if replace:
            if dst.endswith("/"):
                raise ManifestError(f"{where} 是目录载荷，不支持 replace：{dst!r}")
            if not all(isinstance(k, str) and k and isinstance(v, str) for k, v in replace.items()):
                raise ManifestError(f"{where} 的 replace 必须是「非空旧串 = 新串」的表")
        requires = entry.get("requires", "")
        if requires and requires not in bin_names:
            raise ManifestError(f"{where} 的 requires 引用了未声明的二进制 {requires!r}（可用：{bin_names}）")
        platforms = entry.get("platforms", [])
        if not isinstance(platforms, list) or not set(platforms) <= {"linux", "windows"}:
            raise ManifestError(f"{where} 的 platforms 只能是 linux/windows：{platforms!r}")
        # 目录载荷保留结尾 / ：组装器靠它区分「rsync 目录内容」与「拷单文件」（Path 会把它吃掉）。
        payload_rows["SRC"].append(str(resolve_prefixed(src, f"{where} 的 src")) + ("/" if src.endswith("/") else ""))
        payload_rows["DST"].append(dst)
        payload_rows["PLATFORMS"].append(" ".join(platforms))  # 空 = 两个平台都要
        payload_rows["REPLACE"].append(json.dumps(list(replace.items()), ensure_ascii=False))
        payload_rows["REQUIRES"].append(requires)

    # ---- [[secrets]] ----
    secrets = data.get("secrets", [])
    secret_rows: dict[str, list[str]] = {"PLACEHOLDER": [], "ENV": []}
    for index, secret in enumerate(secrets):
        where = f"[[secrets]] 第 {index + 1} 项"
        reject_unknown(secret, SECRET_KEYS, where)
        secret_rows["PLACEHOLDER"].append(require_str(secret, "placeholder", where))
        env = require_str(secret, "env", where)
        if not NAME_RE.match(env):
            raise ManifestError(f"{where} 的 env 不是合法环境变量名：{env!r}")
        secret_rows["ENV"].append(env)

    # ---- [simulator] ----
    simulator = data.get("simulator", {})
    if simulator:
        reject_unknown(simulator, SIMULATOR_KEYS, "[simulator]")
        if simulator.get("bin") not in bin_names:
            raise ManifestError(
                f"[simulator].bin 引用了未声明的二进制 {simulator.get('bin')!r}（可用：{bin_names}）"
            )
        for key in ("plant", "features"):
            require_str(simulator, key, "[simulator]")

    repos = data.get("repos", [])
    if not isinstance(repos, list) or not all(isinstance(r, str) and NAME_RE.match(r) for r in repos):
        raise ManifestError(f"repos 必须是仓库名数组：{repos!r}")

    scalar("ADAPTER_ID", adapter_id)
    for key in ("TITLE", "VARIANT", "PACKAGE_DIR", "ROOT_EXE"):
        scalar(f"ADAPTER_{key}", data[key.lower()])
    scalar("ADAPTER_DIR", adapter_dir)
    scalar("ADAPTER_CONSOLE_TOML", console)
    scalar("ADAPTER_EXE_ICON", exe_icon if exe_icon else "")
    for var, filename in HOOKS.items():
        hook = adapter_dir / filename
        scalar(f"ADAPTER_{var}_HOOK", hook if hook.is_file() else "")
    scalar("ADAPTER_REPOS", " ".join(repos))
    scalar("ADAPTER_SIM_BIN", simulator.get("bin", ""))
    scalar("ADAPTER_SIM_PLANT", simulator.get("plant", ""))
    scalar("ADAPTER_SIM_FEATURES", simulator.get("features", ""))

    def emit_family(family: str, columns: dict[str, list[str]]) -> None:
        """同一组平行数组：<族>_COUNT = 行数，<族>_<列> = 该列的值（下标即行号）。"""
        lengths = {len(values) for values in columns.values()}
        if len(lengths) != 1:
            raise ManifestError(f"内部错误：{family} 各列长度不一致 {lengths}")
        out.append((f"{family}_COUNT", [str(lengths.pop())]))
        for column, values in columns.items():
            out.append((f"{family}_{column}", values))

    emit_family("PAYLOAD", payload_rows)
    emit_family("BIN", bin_rows)
    emit_family("SECRET", secret_rows)
    return out


def to_shell(assignments: list[tuple[str, list[str]]]) -> str:
    lines = []
    for name, values in assignments:
        if len(values) == 1:
            lines.append(f"{name}={shlex.quote(values[0])}")
        else:
            lines.append(f"{name}=({' '.join(shlex.quote(v) for v in values)})")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="适配包清单 → shell 赋值")
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--platform", required=True, choices=["linux", "windows"])
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--workspace", required=True, type=Path)
    args = parser.parse_args(argv)
    try:
        data = tomllib.loads(args.manifest.read_text(encoding="utf-8"))
        assignments = compile_manifest(
            data,
            adapter_dir=args.manifest.parent.resolve(),
            platform=args.platform,
            root=args.root.resolve(),
            workspace=args.workspace.resolve(),
        )
    except ManifestError as error:
        print(f"adapter.toml 错误（{args.manifest}）：{error}", file=sys.stderr)
        return 2
    except (OSError, tomllib.TOMLDecodeError) as error:
        print(f"adapter.toml 无法读取（{args.manifest}）：{error}", file=sys.stderr)
        return 2
    sys.stdout.write(to_shell(assignments))
    return 0


if __name__ == "__main__":
    sys.exit(main())
