#!/usr/bin/env python3
"""simulator 的打包期静态门禁（两个适配包共用）：plant 需要的协议/能力 feature 必须 ⊆ 声明的 feature 面。

背景（2026-12-29 Windows 实测）：包内 simulator.exe 曾按 rest,lua 裁剪，九屏 plant 的 iec104_server
一启动就报「driver iec104_server is not compiled in: iec104 over tcp (feature iec104)」。
构建机跑不了 .exe，无法运行时核对，只能在打包期按声明静态核对（映射同 simulator 的 capability.rs）。
运行期自检（Windows）：bin\\simulator.exe check simulator\\<plant>。

用法：check-sim-features.py <plant.yaml> <声明的 feature，逗号/空格分隔>
退出码：0 通过；1 未通过（列出缺哪个 feature、被哪个 driver 需要）；2 用法/文件错误。
"""

from __future__ import annotations

import re
import sys

DEFAULT = {"opcua", "modbus", "iec104", "rest", "lua"}
FULL = DEFAULT | {
    "modbus-rtu",
    "iec101",
    "pmu",
    "s7",
    "s7-ppi",
    "eip",
    "melsec",
    "fins",
    "dlms",
    "dlt645",
    "lua-io-serial",
}
# 协议键（plant `protocol:`，serde lowercase）→ feature（capability.rs::feature_name）
PROTO = {
    "opcua": "opcua",
    "modbus": "modbus",
    "iec104": "iec104",
    "iec101": "iec101",
    "pmu": "pmu",
    "s7": "s7",
    "s7ppi": "s7-ppi",
    "eip": "eip",
    "melsec": "melsec",
    "fins": "fins",
    "dlms": "dlms",
    "dlt645": "dlt645",
}


def declared_features(declared: str) -> set[str]:
    have: set[str] = set()
    for token in re.split(r"[,\s+]+", declared.strip()):
        if not token:
            continue
        if token == "default":
            have |= DEFAULT
        elif token == "full":
            have |= FULL
        else:
            have.add(token)
    return have


def required_features(plant: str) -> dict[str, list[str]]:
    """plant 用到的 feature → 说明（driver 名）。只看 drivers: 块与 rest/lua 两个顶格键。"""
    need: dict[str, list[str]] = {}
    in_drivers = False
    driver: str | None = None
    protocol: str | None = None
    serial = False
    enabled = True

    def flush() -> None:
        nonlocal driver, protocol, serial, enabled
        if driver is not None and enabled and protocol in PROTO:
            feature = "modbus-rtu" if (protocol == "modbus" and serial) else PROTO[protocol]
            need.setdefault(feature, []).append(driver)
        driver, protocol, serial, enabled = None, None, False, True

    for line in plant.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        indent = len(line) - len(line.lstrip())
        text = line.strip()
        if indent == 0:
            flush()
            in_drivers = text == "drivers:"
            continue
        if in_drivers:
            if indent == 2:
                flush()
                driver = text.rstrip(":")
            elif indent >= 4 and driver is not None:
                if text.startswith("protocol:"):
                    protocol = text.split(":", 1)[1].strip().strip("\"'")
                elif text.startswith("enabled:"):
                    enabled = text.split(":", 1)[1].strip() != "false"
                elif re.search(r"\btransport:\s*[\"']?rtu", text):
                    serial = True
    flush()
    rest_inline = re.search(r"^rest:\s*\{[^}]*enabled:\s*true", plant, re.M)
    rest_block = re.search(r"^rest:\s*\n(?:[^\n]*\n)*?\s{2}enabled:\s*true", plant, re.M)
    if rest_inline or rest_block:
        need.setdefault("rest", []).append("rest")
    if re.search(r"^(scripts_root|\s+default_script):", plant, re.M):
        need.setdefault("lua", []).append("lua scripts")
    return need


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    plant_path, declared = argv[1], argv[2]
    try:
        plant = open(plant_path, encoding="utf-8").read()
    except OSError as error:
        print(f"读不到 plant：{error}", file=sys.stderr)
        return 2
    have = declared_features(declared)
    need = required_features(plant)
    missing = {f: v for f, v in need.items() if f not in have}
    if missing:
        detail = "; ".join(f"feature {f} ← {', '.join(v)}" for f, v in sorted(missing.items()))
        print(
            f"{plant_path} 需要的 simulator feature 未编进包（声明 {declared!r}）：{detail}\n"
            f"→ 用包含这些 feature 的 simulator 二进制重编，或如实修改 adapter.toml 的 [simulator].features",
            file=sys.stderr,
        )
        return 1
    print(f"simulator feature 门禁通过：plant 需要 {sorted(need)} ⊆ 声明 {sorted(have)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
