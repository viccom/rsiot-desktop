#!/usr/bin/env python3
"""simulator 的打包期静态门禁（两个适配包共用）：plant 的 `rest.bind` 必须与 console.toml 里
simulator 服务的 health 端口一致。

两边各写一份端口，改了一边忘另一边是常见事故（宿主反代/健康检查打到别的端口 → 502 或永不就绪）。
这里不写死端口号，只要求两处相等；端口号本身由各适配包的 console.toml 决定。

用法：check-sim-port.py <console.toml> <plant.yaml> <simulator 二进制名，如 simulator>
退出码：0 通过；1 不一致；2 用法/文件错误。
"""

from __future__ import annotations

import re
import sys
import tomllib
from pathlib import Path

INLINE = re.compile(r"^rest:\s*\{[^}]*\bbind:\s*[\"']([^\"']+)[\"']", re.M)
BLOCK = re.compile(r"^rest:\s*\n(?:[^\n]*\n)*?\s{2,}bind:\s*[\"']([^\"']+)[\"']", re.M)


def plant_rest_bind(plant: str) -> str:
    match = INLINE.search(plant) or BLOCK.search(plant)
    if not match:
        raise ValueError("plant 里找不到 rest.bind（行内 `rest: { … bind: \"…\" }` 或块形式均可）")
    return match.group(1)


def console_simulator_health(console: dict, binary: str) -> str:
    """合并 [catalog.<template>] 与 [[services]] 覆盖后，program 文件名（去扩展名）等于 binary 的服务的 health。"""
    catalog = console.get("catalog", {})
    wanted = {binary.lower(), f"{binary.lower()}.exe"}
    for service in console.get("services", []):
        merged = {**catalog.get(service.get("template", ""), {}), **service}
        program = str(merged.get("program", ""))
        if Path(program).name.lower() in wanted:
            health = str(merged.get("health", ""))
            if health:
                return health
    raise ValueError(f"console.toml 里找不到 program 为 {binary!r} 的服务（或它没有 health）")


def host_port(url: str) -> str:
    match = re.search(r"://([^/?#]+)", url)
    if not match:
        raise ValueError(f"不是带主机的 URL：{url!r}")
    return match.group(1)


def main(argv: list[str]) -> int:
    if len(argv) != 4:
        print(__doc__, file=sys.stderr)
        return 2
    console_path, plant_path, binary = argv[1], argv[2], argv[3]
    try:
        with open(console_path, "rb") as handle:
            console = tomllib.load(handle)
        plant = Path(plant_path).read_text(encoding="utf-8")
        bind = plant_rest_bind(plant)
        health_host = host_port(console_simulator_health(console, binary))
    except (OSError, ValueError, tomllib.TOMLDecodeError) as error:
        print(f"simulator 端口一致性门禁无法判定：{error}", file=sys.stderr)
        return 2
    if bind != health_host:
        print(
            f"simulator 端口不一致：plant 的 rest.bind = {bind!r}，console.toml 的 health = {health_host!r}\n"
            f"→ 两处改成同一个地址（改 plant 后同步改 console.toml 的 health / 反代上游 / 下游 --sim）",
            file=sys.stderr,
        )
        return 1
    print(f"simulator 端口一致性门禁通过：rest.bind = health = {bind}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
