"""`packaging/pe-icon.py` 的单元测试：用**合成的最小 PE**（只含一个 .rsrc 节与一份图标资源）
验证只读解析与比对逻辑，不依赖任何 Windows 工具或现成 exe。"""

from __future__ import annotations

import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOL = HERE.parent / "pe-icon.py"

SECTION_RVA = 0x1000
SECTION_FILE_OFFSET = 0x400


def build_ico(images: list[bytes]) -> bytes:
    """单张或多张图片的 ICO（16x16, 32bpp 标记；内容任意）。"""
    header = struct.pack("<HHH", 0, 1, len(images))
    entries = b""
    offset = 6 + 16 * len(images)
    for blob in images:
        entries += struct.pack("<BBBBHHII", 16, 16, 0, 0, 1, 32, len(blob), offset)
        offset += len(blob)
    return header + entries + b"".join(images)


def build_group(images: list[bytes]) -> bytes:
    """GRPICONDIR：第 i 张图片指向 RT_ICON id = i+1。"""
    out = struct.pack("<HHH", 0, 1, len(images))
    for index, blob in enumerate(images):
        out += struct.pack("<BBBBHHIH", 16, 16, 0, 0, 1, 32, len(blob), index + 1)
    return out


def build_pe_with_icons(images: list[bytes]) -> bytes:
    """最小 PE32+：一个 .rsrc 节，含 RT_ICON(3) × N 与 RT_GROUP_ICON(14) × 1。"""
    n = len(images)
    offset = 0
    root = offset; offset += 16 + 2 * 8                 # 类型：3 与 14
    dir_icon = offset; offset += 16 + n * 8
    lang_icon = offset; offset += (16 + 8) * n          # 每张图一个语言目录
    data_icon = offset; offset += 16 * n
    dir_group = offset; offset += 16 + 8
    lang_group = offset; offset += 16 + 8
    data_group = offset; offset += 16
    icon_offsets = []
    for blob in images:
        icon_offsets.append(offset)
        offset += len(blob)
    group_blob = build_group(images)
    group_offset = offset
    offset += len(group_blob)
    total = offset

    res = bytearray(total)

    def directory(at: int, entries: list[tuple[int, int]]) -> None:
        struct.pack_into("<IIHHHH", res, at, 0, 0, 0, 0, 0, len(entries))
        for index, (name, target) in enumerate(entries):
            struct.pack_into("<II", res, at + 16 + 8 * index, name, target)

    def data_entry(at: int, rva_offset: int, size: int) -> None:
        struct.pack_into("<IIII", res, at, SECTION_RVA + rva_offset, size, 0, 0)

    directory(root, [(3, 0x80000000 | dir_icon), (14, 0x80000000 | dir_group)])
    directory(dir_icon, [(index + 1, 0x80000000 | (lang_icon + (16 + 8) * index)) for index in range(n)])
    for index, blob in enumerate(images):
        lang_at = lang_icon + (16 + 8) * index
        directory(lang_at, [(0x409, data_icon + 16 * index)])
        data_entry(data_icon + 16 * index, icon_offsets[index], len(blob))
        res[icon_offsets[index] : icon_offsets[index] + len(blob)] = blob
    directory(dir_group, [(32512, 0x80000000 | lang_group)])
    directory(lang_group, [(0x409, data_group)])
    data_entry(data_group, group_offset, len(group_blob))
    res[group_offset : group_offset + len(group_blob)] = group_blob

    headers = bytearray(0x400)
    headers[0:2] = b"MZ"
    struct.pack_into("<I", headers, 0x3C, 0x40)
    headers[0x40:0x44] = b"PE\0\0"
    coff = 0x44
    struct.pack_into("<HHIIIHH", headers, coff, 0x8664, 1, 0, 0, 0, 0xF0, 0x22)
    optional = coff + 20
    struct.pack_into("<H", headers, optional, 0x20B)                       # PE32+
    struct.pack_into("<I", headers, optional + 56, SECTION_RVA + 0x1000)   # SizeOfImage
    struct.pack_into("<I", headers, optional + 60, 0x400)                  # SizeOfHeaders
    struct.pack_into("<I", headers, optional + 108, 16)                    # NumberOfRvaAndSizes
    struct.pack_into("<II", headers, optional + 112 + 2 * 8, SECTION_RVA, total)  # 资源目录
    section = optional + 0xF0
    raw_size = (total + 0x1FF) & ~0x1FF
    struct.pack_into(
        "<8sIIIIIIHHI",
        headers,
        section,
        b".rsrc\0\0\0",
        total,
        SECTION_RVA,
        raw_size,
        SECTION_FILE_OFFSET,
        0,
        0,
        0,
        0,
        0x40000040,
    )
    body = bytes(res).ljust(raw_size, b"\0")
    return bytes(headers) + body


def run(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run([sys.executable, str(TOOL), *args], capture_output=True, text=True)


class PeIconTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self._tmp.name)

    def tearDown(self):
        self._tmp.cleanup()

    def write(self, name: str, data: bytes) -> Path:
        path = self.dir / name
        path.write_bytes(data)
        return path

    def test_matching_icon_passes_and_lists(self) -> None:
        images = [b"\x01" * 120, b"\x02" * 300]
        exe = self.write("a.exe", build_pe_with_icons(images))
        ico = self.write("a.ico", build_ico(images))
        proc = run("--check", str(exe), str(ico))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("一致", proc.stdout)
        self.assertIn("2 张", proc.stdout)
        listing = run("--list", str(exe))
        self.assertEqual(listing.returncode, 0, listing.stderr)
        self.assertIn("组 32512", listing.stdout)

    def test_different_icon_fails(self) -> None:
        exe = self.write("b.exe", build_pe_with_icons([b"\x01" * 120]))
        other = self.write("b.ico", build_ico([b"\x09" * 120]))
        proc = run("--check", str(exe), str(other))
        self.assertEqual(proc.returncode, 1, proc.stdout)
        self.assertIn("不一致", proc.stderr)

    def test_size_mismatch_fails(self) -> None:
        exe = self.write("c.exe", build_pe_with_icons([b"\x01" * 120]))
        other = self.write("c.ico", build_ico([b"\x01" * 120, b"\x02" * 120]))
        proc = run("--check", str(exe), str(other))
        self.assertEqual(proc.returncode, 1, proc.stdout)

    def test_non_pe_is_rejected(self) -> None:
        not_pe = self.write("d.bin", b"not a pe")
        ico = self.write("d.ico", build_ico([b"\x01" * 10]))
        proc = run("--check", str(not_pe), str(ico))
        self.assertEqual(proc.returncode, 2, proc.stdout)
        self.assertIn("不是 PE", proc.stderr)

    def test_usage_error(self) -> None:
        self.assertEqual(run().returncode, 2)
        self.assertEqual(run("--check", "only-one-arg").returncode, 2)


if __name__ == "__main__":
    unittest.main()
