#!/usr/bin/env python3
"""读取 PE 的图标资源并与 .ico 比对（只读，标准库）。

用途：
- 打包期门禁：适配包声明了 `exe_icon` 时，核对包里壳 exe 内嵌的图标就是它
  （`verify-package-shape.sh` 调用 `--check`）；
- 人工核对：`--list` 列出 exe 里的图标组与各尺寸哈希。

为什么按包重建壳而不是打包后改 PE：本机没有 pefile/wrestool/rcedit 一类的 PE 写入工具，
用 tauri-build 的 `TAURI_CONFIG`（覆盖 `bundle.icon`）在构建期换图标是官方支持的路径
（`tauri-build/src/lib.rs:808-826`：取 `bundle.icon` 里第一个 `.ico` 交给 tauri-winres）。
本工具只读，用来证明「交付字节里的图标 == 适配包声明的 .ico」。

用法：
  pe-icon.py --list  <exe>
  pe-icon.py --check <exe> <icon.ico>
退出码：0 通过；1 不符；2 用法/解析错误。
"""

from __future__ import annotations

import hashlib
import struct
import sys
from pathlib import Path

RT_ICON = 3
RT_GROUP_ICON = 14

# 一张图：(宽, 高, 位深, 字节数) + 图片字节 sha256
ImageMeta = tuple[tuple[int, int, int, int], str]
# exe 里的一张图：ImageMeta + RT_ICON 资源 id
ExeImage = tuple[tuple[int, int, int, int], str, int]


# ---------------------------------------------------------------- PE 解析
class Pe:
    def __init__(self, data: bytes):
        self.data = data
        if data[:2] != b"MZ":
            raise ValueError("不是 PE：缺 MZ")
        e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
        if data[e_lfanew : e_lfanew + 4] != b"PE\0\0":
            raise ValueError("不是 PE：缺 PE 签名")
        coff = e_lfanew + 4
        self.number_of_sections = struct.unpack_from("<H", data, coff + 2)[0]
        size_of_optional = struct.unpack_from("<H", data, coff + 16)[0]
        optional = coff + 20
        magic = struct.unpack_from("<H", data, optional)[0]
        if magic == 0x10B:      # PE32
            dirs = optional + 96
        elif magic == 0x20B:    # PE32+
            dirs = optional + 112
        else:
            raise ValueError(f"未知 PE 可选头 magic 0x{magic:x}")
        self.resource_rva, self.resource_size = struct.unpack_from("<II", data, dirs + 2 * 8)
        self.sections = []
        table = optional + size_of_optional
        for index in range(self.number_of_sections):
            off = table + 40 * index
            name = data[off : off + 8].rstrip(b"\0").decode("ascii", "replace")
            virtual_size, virtual_addr, raw_size, raw_ptr = struct.unpack_from("<IIII", data, off + 8)
            self.sections.append((name, virtual_addr, max(virtual_size, raw_size), raw_ptr, raw_size))

    def offset(self, rva: int) -> int:
        for _name, virtual_addr, virtual_size, raw_ptr, raw_size in self.sections:
            if virtual_addr <= rva < virtual_addr + virtual_size:
                delta = rva - virtual_addr
                if delta >= raw_size:
                    raise ValueError(f"RVA 0x{rva:x} 落在节的未初始化区")
                return raw_ptr + delta
        raise ValueError(f"RVA 0x{rva:x} 不在任何节里")

    def resource_bytes(self, rva: int, size: int) -> bytes:
        off = self.offset(rva)
        return self.data[off : off + size]


def _resource_entries(pe: Pe, base_rva: int, dir_offset: int):
    """遍历一层资源目录，产出 (id 或 None, 名称偏移, 是否子目录, 偏移/数据项偏移)。"""
    data = pe.data
    base = pe.offset(base_rva)
    named, ids = struct.unpack_from("<HH", data, base + dir_offset + 12)
    for index in range(named + ids):
        entry = base + dir_offset + 16 + 8 * index
        name, target = struct.unpack_from("<II", data, entry)
        yield name, bool(name & 0x80000000), bool(target & 0x80000000), target & 0x7FFFFFFF


def resource_types(pe: Pe) -> dict[int, list[tuple[int, int, int]]]:
    """{资源类型 id: [(资源 id, 语言 id, 数据 RVA/大小)]}（只收数字 id；字符串名跳过）。"""
    if pe.resource_rva == 0:
        return {}
    out: dict[int, list[tuple[int, int, int]]] = {}
    for type_name, is_string, is_dir, target in _resource_entries(pe, pe.resource_rva, 0):
        if is_string or not is_dir:
            continue
        type_id = type_name & 0x7FFFFFFF
        base = pe.offset(pe.resource_rva)
        for res_name, res_is_string, res_is_dir, res_target in _resource_entries(pe, pe.resource_rva, target):
            if res_is_string or not res_is_dir:
                continue
            res_id = res_name & 0x7FFFFFFF
            for _lang, lang_is_string, lang_is_dir, lang_target in _resource_entries(pe, pe.resource_rva, res_target):
                if lang_is_string or lang_is_dir:
                    continue
                entry = base + lang_target
                rva, size = struct.unpack_from("<II", pe.data, entry)
                out.setdefault(type_id, []).append((res_id, _lang & 0x7FFFFFFF, rva, size))
    return out


# ---------------------------------------------------------------- 图标结构
def ico_images(data: bytes) -> list[ImageMeta]:
    """解析 .ico：[((宽,高,位深,字节数), sha256), …]。宽高 0 表示 256。"""
    if len(data) < 6:
        raise ValueError("ICO 太短")
    reserved, kind, count = struct.unpack_from("<HHH", data, 0)
    if reserved != 0 or kind != 1:
        raise ValueError("不是 ICO")
    images = []
    for index in range(count):
        w, h, _colors, _res, _planes, bits, size, offset = struct.unpack_from("<BBBBHHII", data, 6 + 16 * index)
        blob = data[offset : offset + size]
        if len(blob) != size:
            raise ValueError(f"ICO 第 {index} 张图片越界")
        images.append(((w or 256, h or 256, bits, size), hashlib.sha256(blob).hexdigest()))
    return images


def exe_icon_groups(pe: Pe) -> list[tuple[int, list[ExeImage]]]:
    """返回 [(组 id, [(尺寸, sha256), …]), …]。"""
    resources = resource_types(pe)
    icons = {res_id: pe.resource_bytes(rva, size) for res_id, _lang, rva, size in resources.get(RT_ICON, [])}
    groups = []
    for group_id, _lang, rva, size in resources.get(RT_GROUP_ICON, []):
        blob = pe.resource_bytes(rva, size)
        if len(blob) < 6:
            continue
        _reserved, kind, count = struct.unpack_from("<HHH", blob, 0)
        if kind != 1:
            continue
        images = []
        for index in range(count):
            w, h, _colors, _res, _planes, bits, bytes_in_res, icon_id = struct.unpack_from("<BBBBHHIH", blob, 6 + 14 * index)
            image = icons.get(icon_id, b"")
            images.append(((w or 256, h or 256, bits, bytes_in_res), hashlib.sha256(image).hexdigest(), icon_id))
        groups.append((group_id, images))
    return groups


# ---------------------------------------------------------------- CLI
def main(argv: list[str]) -> int:
    if len(argv) == 3 and argv[1] == "--list":
        pe = Pe(Path(argv[2]).read_bytes())
        groups = exe_icon_groups(pe)
        if not groups:
            print(f"{argv[2]}：没有图标资源", file=sys.stderr)
            return 1
        for group_id, images in groups:
            print(f"组 {group_id}：{len(images)} 张 = " + ", ".join(f"{w}x{h}@{bpp}bpp id={i}" for (w, h, bpp, _s), _h, i in images))
        return 0
    if len(argv) == 4 and argv[1] == "--check":
        exe, ico = argv[2], argv[3]
        try:
            pe = Pe(Path(exe).read_bytes())
            want = ico_images(Path(ico).read_bytes())
            groups = exe_icon_groups(pe)
        except (OSError, ValueError, struct.error) as error:
            print(f"图标核对失败：{error}", file=sys.stderr)
            return 2
        want_hashes = sorted(hash for _size, hash in want)
        for group_id, images in groups:
            got = sorted(entry[1] for entry in images)
            if got == want_hashes:
                print(f"exe 图标与 {Path(ico).name} 一致（组 {group_id}，{len(images)} 张：{', '.join(f'{w}x{h}' for (w, h, _b, _s), _h, _i in images)}）")
                return 0
        def sizes(items: list[ImageMeta] | list[ExeImage]) -> str:
            return ", ".join(f"{entry[0][0]}x{entry[0][1]}@{entry[0][2]}" for entry in items)

        found = sizes(groups[0][1]) if groups else "无"
        print(
            f"exe 图标与 {Path(ico).name} 不一致：exe 里是 [{found}]，应为 [{sizes(want)}]（{len(groups)} 个图标组）",
            file=sys.stderr,
        )
        return 1
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
