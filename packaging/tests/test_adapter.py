"""`packaging/adapter.py` 的单元测试（仅标准库）。

运行：python3 -m unittest discover -s packaging/tests -p 'test_*.py'

覆盖三件事：
1. 清单 → shell 赋值的**转义无损**（标题/路径含空格、中文、引号、$、反引号）；
2. 平台选择与环境变量覆盖（二进制输入路径、命名根）；
3. 清单写错时 fail-fast（未知键、越界 dst、悬空根前缀/引用、缺 build.sh）。
"""

from __future__ import annotations

import json
import os
import shlex
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ADAPTER_PY = HERE.parent / "adapter.py"


def run_adapter(manifest: Path, platform: str = "linux", env: dict | None = None):
    proc = subprocess.run(
        [
            sys.executable,
            str(ADAPTER_PY),
            str(manifest),
            "--platform",
            platform,
            "--root",
            str(manifest.parents[2]),
            "--workspace",
            str(manifest.parents[3]),
        ],
        capture_output=True,
        text=True,
        env={**os.environ, **(env or {})},
    )
    return proc


def eval_in_bash(shell_assignments: str, names: list[str]) -> dict[str, str]:
    """把 adapter.py 的输出交给 bash eval，再按名取值（证明 eval 后拿到的就是清单里的值）。

    用 nameref 取值：标量得到值本身，数组得到全部元素（${ref[*]} 以单个空格连接，空元素保留占位）。
    """
    script = (
        "set -euo pipefail\n"
        + shell_assignments
        + "\nfor name in "
        + " ".join(shlex.quote(n) for n in names)
        + '; do declare -n ref="$name"; printf "%s\\x1f%s\\n" "$name" "${ref[*]}"; unset -n ref; done\n'
    )
    proc = subprocess.run(["bash", "-c", script], capture_output=True, text=True)
    if proc.returncode != 0:
        raise AssertionError(f"bash eval 失败 rc={proc.returncode}: {proc.stderr}")
    out = {}
    for line in proc.stdout.splitlines():
        name, _, value = line.partition("\x1f")
        out[name] = value
    return out


MANIFEST = """
id = "demo"
title = __TITLE__
variant = "demo"
package_dir = "demo-desktop"
root_exe = "demo-desktop"
console_toml = "adapters/demo/console.toml"
repos = ["rs-iot"]

[roots]
sim = { path = "simulator-v2", env = "SIMULATOR_REPO" }
demo = { path = "demo output/dir with spaces", env = "DEMO_DIR" }

[[binaries]]
name = "core"
env = "CORE_BIN"
linux = "rs-iot/target/release/rs-iot"
windows = "rs-iot/target/x86_64-pc-windows-msvc/release/rs-iot.exe"
fresh = "rs-iot/src"
markers = ["iec104Client"]

[[binaries]]
name = "helper"
fresh = "repo:adapters/demo/helper"
markers = []

[[binaries]]
name = "simulator"
optional = true
linux = "simulator-v2/target/release/simulator"
windows = "simulator-v2/target/x86_64-pc-windows-msvc/release/simulator.exe"
fresh = "simulator-v2/crates"

[[payload]]
src = "repo:web/"
dst = "web/"

[[payload]]
src = "demo:plant.yaml"
dst = "simulator/plant.yaml"
replace = { "127.0.0.1:28080" = "127.0.0.1:21050" }
requires = "simulator"
platforms = ["windows"]

[[secrets]]
placeholder = "__DEMO_TOKEN__"
env = "DEMO_TOKEN"

[simulator]
bin = "simulator"
plant = "simulator/plant.yaml"
features = "rest,lua"
"""


def manifest(title: str = "'t'") -> str:
    """清单模板：`__TITLE__` 处填 TOML 字符串字面量（模板里有花括号，不能用 str.format）。"""
    return MANIFEST.replace("__TITLE__", title)

class AdapterManifestTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.base = Path(self._tmp.name)
        adapter = self.base / "repo" / "adapters" / "demo"
        adapter.mkdir(parents=True)
        (adapter / "console.toml").write_text("[app]\ntitle = 'x'\n")
        (adapter / "build.sh").write_text("#!/usr/bin/env bash\n")
        self.adapter = adapter
        self.manifest = adapter / "adapter.toml"
        self.manifest.write_text(manifest(title="'演示 包'"))

    def tearDown(self):
        self._tmp.cleanup()

    def shell(self, **kwargs) -> str:
        proc = run_adapter(self.manifest, **kwargs)
        self.assertEqual(proc.returncode, 0, f"adapter.py 失败：{proc.stderr}")
        return proc.stdout

    def test_shell_assignments_round_trip_special_characters(self) -> None:
        title = "演示 包 with 'single' \"double\" $HOME `tick` (paren)\\slash; semi"
        self.manifest.write_text(manifest(title=json.dumps(title, ensure_ascii=False)))
        values = eval_in_bash(
            self.shell(),
            ["ADAPTER_ID", "ADAPTER_TITLE", "ADAPTER_VARIANT", "ADAPTER_PACKAGE_DIR", "ADAPTER_ROOT_EXE"],
        )
        self.assertEqual(values["ADAPTER_ID"], "demo")
        self.assertEqual(values["ADAPTER_TITLE"], title)
        self.assertEqual(values["ADAPTER_VARIANT"], "demo")
        self.assertEqual(values["ADAPTER_PACKAGE_DIR"], "demo-desktop")

    def test_arrays_are_emitted_with_counts(self) -> None:
        out = eval_in_bash(
            self.shell(),
            [
                "BIN_COUNT", "BIN_NAME", "BIN_PATH", "BIN_ENV", "BIN_OPTIONAL", "BIN_FRESH", "BIN_MARKERS",
                "PAYLOAD_COUNT", "PAYLOAD_SRC", "PAYLOAD_DST", "PAYLOAD_PLATFORMS", "PAYLOAD_REPLACE", "PAYLOAD_REQUIRES",
                "SECRET_COUNT", "SECRET_PLACEHOLDER", "SECRET_ENV",
            ],
        )
        self.assertEqual(out["BIN_COUNT"], "3")
        self.assertEqual(out["BIN_NAME"], "core helper simulator")
        # linux 平台：取 linux 路径；helper 无路径（由 build.sh 产出）→ 空
        self.assertEqual(
            out["BIN_PATH"].split(" "),
            [
                str(self.base / "rs-iot/target/release/rs-iot"),
                "",
                str(self.base / "simulator-v2/target/release/simulator"),
            ],
        )
        self.assertEqual(out["BIN_ENV"], "CORE_BIN  ")
        self.assertEqual(out["BIN_OPTIONAL"], "0 0 1")
        self.assertEqual(out["BIN_FRESH"].split(" "), [
            str(self.base / "rs-iot/src"),
            str(self.base / "repo/adapters/demo/helper"),
            str(self.base / "simulator-v2/crates"),
        ])
        self.assertEqual(out["BIN_MARKERS"], "iec104Client  ")
        self.assertEqual(out["PAYLOAD_COUNT"], "2")
        self.assertEqual(out["PAYLOAD_DST"], "web/ simulator/plant.yaml")
        self.assertEqual(out["PAYLOAD_PLATFORMS"], " windows")
        self.assertEqual(out["PAYLOAD_REQUIRES"], " simulator")
        self.assertEqual(json.loads(out["PAYLOAD_REPLACE"].split(" ", 1)[1]), [["127.0.0.1:28080", "127.0.0.1:21050"]])

    def test_windows_platform_selects_windows_paths(self) -> None:
        out = eval_in_bash(self.shell(platform="windows"), ["BIN_PATH"])
        self.assertEqual(
            out["BIN_PATH"].split(" "),
            [
                str(self.base / "rs-iot/target/x86_64-pc-windows-msvc/release/rs-iot.exe"),
                "",
                str(self.base / "simulator-v2/target/x86_64-pc-windows-msvc/release/simulator.exe"),
            ],
        )

    def test_env_overrides_binary_path_and_named_root(self) -> None:
        env = {
            "CORE_BIN": "/opt/else where/rs-iot",
            "SIMULATOR_REPO": "/opt/sim worktree",
            "DEMO_DIR": "/opt/demo dir",
        }
        out = eval_in_bash(
            self.shell(env=env),
            ["BIN_PATH", "BIN_FRESH", "PAYLOAD_SRC"],
        )
        self.assertTrue(
            out["BIN_PATH"].startswith("/opt/else where/rs-iot "),
            f"二进制输入路径应取 CORE_BIN：{out['BIN_PATH']}",
        )
        # 无 env 时命名根 = $WORKSPACE/<path>；SIMULATOR_REPO 未设 → simulator-v2/crates
        fresh = out["BIN_FRESH"].split(" ")
        self.assertEqual(fresh[2], str(self.base / "simulator-v2/crates"))
        self.assertEqual(
            out["PAYLOAD_SRC"],
            f"{self.base}/repo/web/ /opt/demo dir/plant.yaml",
            "载荷源：repo 根不受环境影响，demo 根取 DEMO_DIR",
        )

    def test_simulator_section_is_exported(self) -> None:
        out = eval_in_bash(self.shell(), ["ADAPTER_SIM_BIN", "ADAPTER_SIM_PLANT", "ADAPTER_SIM_FEATURES", "ADAPTER_REPOS"])
        self.assertEqual(out["ADAPTER_SIM_BIN"], "simulator")
        self.assertEqual(out["ADAPTER_SIM_PLANT"], "simulator/plant.yaml")
        self.assertEqual(out["ADAPTER_SIM_FEATURES"], "rest,lua")
        self.assertEqual(out["ADAPTER_REPOS"], "rs-iot")

    def test_exe_icon_is_resolved(self) -> None:
        self.manifest.write_text(manifest().replace('repos = ["rs-iot"]', 'repos = ["rs-iot"]\nexe_icon = "repo:brand/icon.ico"'))
        out = eval_in_bash(self.shell(), ["ADAPTER_EXE_ICON"])
        self.assertEqual(out["ADAPTER_EXE_ICON"], str(self.base / "repo/brand/icon.ico"))

    def test_exe_icon_defaults_to_empty(self) -> None:
        out = eval_in_bash(self.shell(), ["ADAPTER_EXE_ICON"])
        self.assertEqual(out["ADAPTER_EXE_ICON"], "")

    def test_without_simulator_section_fields_are_empty(self) -> None:
        text = manifest().split("[simulator]")[0]
        self.manifest.write_text(text)
        out = eval_in_bash(self.shell(), ["ADAPTER_SIM_BIN", "ADAPTER_REPOS"])
        self.assertEqual(out["ADAPTER_SIM_BIN"], "")
        self.assertEqual(out["ADAPTER_REPOS"], "rs-iot")

    def test_hooks_are_reported_when_present(self) -> None:
        for hook in ("build.sh", "verify.sh", "smoke.sh"):
            (self.adapter / hook).write_text("#!/usr/bin/env bash\n")
        out = eval_in_bash(self.shell(), ["ADAPTER_BUILD_HOOK", "ADAPTER_VERIFY_HOOK", "ADAPTER_SMOKE_HOOK"])
        self.assertEqual(out["ADAPTER_BUILD_HOOK"], str(self.adapter / "build.sh"))
        self.assertEqual(out["ADAPTER_VERIFY_HOOK"], str(self.adapter / "verify.sh"))
        self.assertEqual(out["ADAPTER_SMOKE_HOOK"], str(self.adapter / "smoke.sh"))


class AdapterManifestRejectTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.base = Path(self._tmp.name)
        adapter = self.base / "repo" / "adapters" / "demo"
        adapter.mkdir(parents=True)
        (adapter / "console.toml").write_text("[app]\ntitle = 'x'\n")
        (adapter / "build.sh").write_text("#!/usr/bin/env bash\n")
        self.adapter = adapter
        self.manifest = adapter / "adapter.toml"
        self.manifest.write_text(manifest())

    def tearDown(self):
        self._tmp.cleanup()

    def assert_rejected(self, needle: str, **kwargs) -> None:
        proc = run_adapter(self.manifest, **kwargs)
        self.assertEqual(proc.returncode, 2, f"应拒绝（exit 2），实际 rc={proc.returncode}\n{proc.stderr}")
        self.assertEqual(proc.stdout, "", "拒绝时不得输出任何 shell 赋值")
        self.assertIn(needle, proc.stderr)

    def test_unknown_top_level_key(self) -> None:
        self.manifest.write_text(manifest() + "\nbogus = 1\n")
        self.assert_rejected("bogus")

    def test_unknown_binary_key(self) -> None:
        self.manifest.write_text(manifest().replace("name = \"core\"", "name = \"core\"\nwindws = \"x\""))
        self.assert_rejected("windws")

    def test_unknown_root_prefix(self) -> None:
        self.manifest.write_text(manifest().replace('src = "repo:web/"', 'src = "nope:web/"'))
        self.assert_rejected("nope:")

    def test_payload_dst_must_stay_inside_package(self) -> None:
        self.manifest.write_text(manifest().replace('dst = "web/"', 'dst = "../web/"'))
        self.assert_rejected("web/")

    def test_bare_relative_source_is_workspace_relative(self) -> None:
        self.manifest.write_text(manifest().replace('src = "demo:plant.yaml"', 'src = "simulator-v2/examples/plant.yaml"'))
        proc = run_adapter(self.manifest)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        out = eval_in_bash(proc.stdout, ["PAYLOAD_SRC"])
        self.assertEqual(
            out["PAYLOAD_SRC"].split(" ")[-1],
            str(self.base / "simulator-v2/examples/plant.yaml"),
        )

    def test_payload_dst_may_not_be_absolute(self) -> None:
        self.manifest.write_text(manifest().replace('dst = "web/"', 'dst = "/etc/web/"'))
        self.assert_rejected("/etc/web/")

    def test_payload_may_not_write_into_bin(self) -> None:
        self.manifest.write_text(manifest().replace('dst = "web/"', 'dst = "bin/extra/"'))
        self.assert_rejected("bin/extra/")

    def test_payload_requires_unknown_binary(self) -> None:
        self.manifest.write_text(manifest().replace('requires = "simulator"', 'requires = "ghost"'))
        self.assert_rejected("ghost")

    def test_replace_on_directory_is_rejected(self) -> None:
        self.manifest.write_text(
            manifest().replace(
                '[[payload]]\nsrc = "repo:web/"\ndst = "web/"',
                '[[payload]]\nsrc = "repo:web/"\ndst = "web/"\nreplace = { "a" = "b" }',
            )
        )
        self.assert_rejected("replace")

    def test_built_binary_without_build_hook_is_rejected(self) -> None:
        (self.adapter / "build.sh").unlink()
        self.assert_rejected("build.sh")

    def test_id_must_match_directory(self) -> None:
        self.manifest.write_text(manifest().replace('id = "demo"', 'id = "other"', 1))
        self.assert_rejected("other")

    def test_missing_console_toml_is_rejected(self) -> None:
        (self.adapter / "console.toml").unlink()
        self.assert_rejected("console.toml")

    def test_exe_icon_must_be_ico(self) -> None:
        self.manifest.write_text(manifest().replace('repos = ["rs-iot"]', 'repos = ["rs-iot"]\nexe_icon = "repo:brand/icon.png"'))
        self.assert_rejected(".ico")

    def test_exe_icon_unknown_root(self) -> None:
        self.manifest.write_text(manifest().replace('repos = ["rs-iot"]', 'repos = ["rs-iot"]\nexe_icon = "nope:brand/icon.ico"'))
        self.assert_rejected("nope")

    def test_simulator_bin_must_reference_a_binary(self) -> None:
        self.manifest.write_text(manifest().replace('bin = "simulator"', 'bin = "ghost"'))
        self.assert_rejected("ghost")


if __name__ == "__main__":
    unittest.main()
