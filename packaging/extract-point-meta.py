#!/usr/bin/env python3
"""从 hmi-studio-v2 画面生成器提取九屏点位的中文语义（label/unit/dec），
生成 `packaging/point-meta.json` —— seed 生成（gen-seed.mjs）把它合进 manifest 的
devmodel tag（desc/unit），Agent 经 MCP `rsiot_list_effective_tags` / REST `GET /api/v1/tags`
即可拿到点位的中文名、单位与小数位，生成 HMI 画面不再从压缩 JS 考古。

提取来源（全部是 hmi-studio-v2 仓内人类可读的硬编码）：
  A. `iot-catalog.ts` 的 TagSpec 段（label/unit/dec/min/max/limits 全套；当前覆盖 pv_model）
  B. 各画面生成器 `*.ts`：`<fn>Field('<tag>')` 绑定点的同行/邻行 label 与 unit（trend 曲线四元组、
     row() 文案等），Field 函数经 `const <FN> = '<DEVID>'` 常量映射到设备；字面量 `'devid.tag'` 同理。
  C. 兜底：devmodel 里 `desc` 缺省时**不猜**——留空比给错的强（AGENT.md 指引 Agent 用
     simulator 的 `/api/v1/model`（设备级 description）与九屏范例对照理解未标注点位）。

输出 schema：`{ "<devid>": { "<tag>": { "label"?, "unit"?, "dec"?, "min"?, "max"?, "bool"?, "srcs": [] } } }`

用法：python3 packaging/extract-point-meta.py --hmi <hmi-studio-v2 仓> --plan <seed plan.json> \
        --out packaging/point-meta.json
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

# 中文开头的短文案（label 候选）；不含纯英文位号/组件 id，避免把 'PV-01' 之类当 label
LABEL_RE = re.compile(r"'([\u4e00-\u9fff][\u4e00-\u9fffA-Za-z0-9 #（）°²%./·＋+\-—]{0,40})'")
UNIT_RE = re.compile(r"unit: '([^']*)'")
DEC_RE = re.compile(r",\s*(\d+)\s*\]")
MINMAX_RE = re.compile(r"min:\s*(-?[\d.]+),\s*max:\s*(-?[\d.]+)")
BOOL_RE = re.compile(r"bool: true")


def _parse_meta(body: str) -> dict:
    meta: dict = {}
    if m := re.search(r"label: '([^']+)'", body):
        meta["label"] = m.group(1)
    elif m := re.search(r"label: `([^`]+)`", body):   # 模板标签：label: `${n}# 逆变器 AC 功率`
        meta["label"] = m.group(1)
    if m := re.search(r"unit: '([^']*)'", body):
        meta["unit"] = m.group(1)
    # 注：rs-iot TagTemplate 只接受 name/data_type/desc/unit/addr/rw/props/x_*；
    # min/max/dec 不是合法键（校验 ^x_ 前缀会拒），提取层保留它们仅供文档展示、不进 manifest。
    if m := DEC_RE.search(body):
        meta["dec"] = int(m.group(1))
    if m := MINMAX_RE.search(body):
        meta["min"] = json.loads(m.group(1))
        meta["max"] = json.loads(m.group(2))
    if BOOL_RE.search(body):
        meta["bool"] = True
    return meta


def catalog_specs(catalog_text: str) -> dict[str, dict]:
    """路 A：TagSpec 段（label/unit/dec/min/max/bool/limits 全套）。返回 tag → meta（不含设备）。"""
    out: dict[str, dict] = {}
    blocks = [m.group(1) for m in re.finditer(r"const \w+:\s*Tag(?:Spec|Meta)\[\] = \[(.*?)\n\]", catalog_text, re.S)]
    # 顶层数组直接赋值 Array.from({length},…) 的模板段（PV_MODEL_INVERTER_TAGS）
    for tf in re.finditer(r"const \w+:\s*TagMeta\[\] = Array\.from\(", catalog_text):
        blocks.append(catalog_text[tf.start(): tf.start() + 2000])
    # DeviceMeta 内联 tags（PV_MODEL_DEVICE.tags：模板串展开的逆变器段在顶层数组里已覆盖，
    # 这里抓内联字面量段——irradiance 等主点位）
    for dm in re.finditer(r"tags:\s*\[(.*?)\n\s*\]", catalog_text, re.S):
        blocks.append(dm.group(1))
    for block in blocks:
        # 模板段：Array.from({length:N},(_,i)=>[[{tag:`inv${n}_${tag}`…]]).flat() —— 按 i+1 展开
        for tpl in re.finditer(
            r"Array\.from\(\{[^}]*\},\s*\(_,\s*(\w+)\)\s*=>\s*\{.*?\[(.*?)\n\s*\]",
            block, re.S,
        ):
            loop_var, body = tpl.group(1), tpl.group(2)
            # 别名声明（const n = i + 1）在函数体非捕获部分（tpl.group(0) 的开头到数组之间）
            probe = block[tpl.start(): tpl.start() + 400]
            names = [loop_var] + [m.group(1) for m in re.finditer(r"const (\w+) = " + re.escape(loop_var) + r"\b", probe)]
            for item in re.finditer(r"\{\s*tag:\s*`(\w+)\$\{(\w+)\}(\w*)`((?:[^`]|`[^`]*`)*?)\}", body, re.S):
                head, tag_var, tail, raw = item.group(1), item.group(2), item.group(3), item.group(4)
                if tag_var not in names:
                    continue
                for i in range(1, 33):  # Array.from 的 length 在外层没捕获；展开到 32 足够演示规模
                    resolved = head + str(i) + tail
                    expanded = raw
                    for name in dict.fromkeys([tag_var, *names]):
                        expanded = expanded.replace("${" + name + "}", str(i))
                    meta = _parse_meta(expanded)
                    if "label" in meta:
                        for name in dict.fromkeys([tag_var, *names]):
                            meta["label"] = meta["label"].replace("${" + name + "}", str(i))
                    if meta:
                        oldm = out.get(resolved)
                        if oldm is None or len(json.dumps(meta)) > len(json.dumps(oldm)):
                            out[resolved] = meta
        for item in re.finditer(r"\{\s*tag:\s*'([a-z0-9_]+)'(.*?)\}", block, re.S):
            tag, body = item.group(1), item.group(2)
            meta = _parse_meta(body)
            if meta:
                # 同 tag 多处出现：取信息最多的一条（label 优先）
                old = out.get(tag)
                if old is None or (len(json.dumps(meta)) > len(json.dumps(old))):
                    out[tag] = meta
    return out


def bind_labels(ts_text: str, devid: str, tags: set[str]) -> dict[str, dict]:
    """路 B：生成器里该设备点位的绑定处语义（label/unit/dec）。"""
    found: dict[str, dict] = {}
    consts = dict(re.findall(r"const ([A-Z_]+) = '([a-z_]+)'", ts_text))
    for fm in re.finditer(r"const (\w+)Field = \(", ts_text):
        cm = re.search(r"\$\{([A-Z_]+)\}", ts_text[fm.start(): fm.start() + 160])
        if not cm or consts.get(cm.group(1)) != devid:
            continue
        fn = fm.group(1)
        for lm in re.finditer(rf"\b{fn}Field\('([a-z0-9_]+)'\)", ts_text):
            tag = lm.group(1)
            if tag not in tags:
                continue
            _merge(found, ts_text, lm, tag, fname(fn, devid))
    # 字面量 'devid.tag'
    for tag in tags:
        for lm in re.finditer(rf"'{re.escape(devid)}\.{re.escape(tag)}'", ts_text):
            _merge(found, ts_text, lm, tag, f"{devid}.* literal")
    return found


def fname(fn: str, devid: str) -> str:
    return f"{fn}Field()@{devid}"


def _merge(found: dict, text: str, lm: re.Match, tag: str, src: str) -> None:
    line_start = text.rfind("\n", 0, lm.start()) + 1
    line_end = text.find("\n", lm.end())
    ctx = text[line_start: line_end if line_end > 0 else len(text)]
    nxt = text[line_end + 1: text.find("\n", line_end + 1)] if line_end > 0 else ""
    e = found.setdefault(tag, {"srcs": []})
    if src not in e["srcs"]:
        e["srcs"].append(src)
    if lab := LABEL_RE.search(ctx):
        e.setdefault("label", lab.group(1))
    if um := UNIT_RE.search(ctx + " " + nxt):
        e.setdefault("unit", um.group(1))
    if dm := DEC_RE.search(ctx + " " + nxt):
        e.setdefault("dec", int(dm.group(1)))


# 组件类标题（画面文档 title 是图元类名，不是点位名——这些不算语义）
GENERIC_TITLES = {
    "KPI 读数卡", "报警徽标", "文字", "状态徽标", "区域框", "文本", "数值", "读数",
    "操作按钮", "趋势图", "趋势图表", "压力表盘", "温度计", "三色警示灯", "数显面板",
    "卧式罐", "发电机", "断路器（开关柜）", "离心泵", "风机", "母线", "变压器", "汇流母线",
}


def screen_labels(screens_dir: Path) -> dict[str, dict[str, list[str]]]:
    """路 C：九屏画面文档——bind_id（devid.tag）与同图元的中文文案（title/props.label/props.text.val，
    排除组件类标题）。运行时画面即这些语义的展示面，来源可靠。"""
    out: dict[str, dict[str, list[str]]] = {}
    label_re = re.compile(r"[\u4e00-\u9fff]")
    for f in sorted(screens_dir.glob("*.json")):
        try:
            doc = json.loads(f.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        for item in doc.get("json", []) or []:
            if not isinstance(item, dict):
                continue
            binds = item.get("binds") or []
            if not binds:
                continue
            props = item.get("props")
            props = props if isinstance(props, dict) else {}
            texts = []
            for candidate in (
                item.get("title"),
                props.get("label"),
                (props.get("text") or {}).get("val") if isinstance(props.get("text"), dict) else None,
            ):
                if (
                isinstance(candidate, str)
                and re.search(r"[\u4e00-\u9fff]", candidate)
                and candidate not in GENERIC_TITLES
                and len(candidate) >= 3   # 「罐」「泵」这类单/双字图元类名不构成点位语义
            ):
                    texts.append(candidate)
            if not texts:
                continue
            for b in binds:
                if not isinstance(b, dict):
                    continue
                key = b.get("bind_id")
                if not isinstance(key, str) or not re.match(r"^[a-z_]+\.[a-z0-9_]+$", key):
                    continue
                devid, _, tag = key.partition(".")
                labels = out.setdefault(devid, {}).setdefault(tag, [])
                for text in texts:
                    if text not in labels:
                        labels.append(text)
    return out


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--hmi", required=True, help="hmi-studio-v2 仓路径")
    ap.add_argument("--plan", required=True, help="seed 建库计划 plan.json（gen-seed 的输入）")
    ap.add_argument("--out", required=True, help="输出 point-meta.json")
    ap.add_argument("--screens", type=Path, default=None,
                    help="九屏画面目录（可选；给了则启用路 C，从画面文档提取同图元文案）")
    args = ap.parse_args(argv[1:])

    hmi = Path(args.hmi)
    catalog = hmi / "src" / "screen-assets" / "iot-catalog.ts"
    if not catalog.is_file():
        print(f"缺少 {catalog}", file=sys.stderr)
        return 2
    plan = json.loads(Path(args.plan).read_text(encoding="utf-8"))
    catalog_text = catalog.read_text(encoding="utf-8")
    spec = catalog_specs(catalog_text)
    generator_files = [f for f in (hmi / "src" / "screen-assets").glob("*.ts") if not f.name.endswith(".test.ts")]

    result: dict[str, dict] = {}
    for model in plan["models"]:
        devid = model["model_id"][len("nine-"):] if model["model_id"].startswith("nine-") else model["model_id"]
        tags = {t["name"] for t in model["tags"]}
        found: dict[str, dict] = {}
        for tag in tags:
            if tag in spec:  # 路 A：目录段信息最全
                found[tag] = {**spec[tag], "srcs": ["iot-catalog.ts"]}
        for f in generator_files:  # 路 B：生成器绑定处
            for tag, meta in bind_labels(f.read_text(encoding="utf-8"), devid, tags).items():
                e = found.setdefault(tag, {"srcs": []})
                for key in ("label", "unit", "dec", "min", "max", "bool"):
                    if key in meta and key not in e:
                        e[key] = meta[key]
                for s in meta["srcs"]:
                    if s not in e["srcs"]:
                        e["srcs"].append(s)
        if found:
            result[devid] = dict(sorted(found.items()))

    # 路 C：画面文档语义（label 优先级低于目录/生成器提取，只补空缺）
    if args.screens and args.screens.is_dir():
        for devid, tags in screen_labels(args.screens).items():
            bucket = result.setdefault(devid, {})
            for tag, labels in tags.items():
                e = bucket.setdefault(tag, {"srcs": ["screens"]})
                if "screens" not in e["srcs"]:
                    e["srcs"].append("screens")
                if not e.get("label") and labels:
                    e["label"] = labels[0]

    labeled = sum(1 for dev in result.values() for t in dev.values() if t.get("label"))
    total = sum(len(dev) for dev in result.values())
    units = sum(1 for dev in result.values() for t in dev.values() if t.get("unit"))
    Path(args.out).write_text(json.dumps(result, ensure_ascii=False, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    print(f"point-meta: {len(result)} 设备 / {total} 点位；label {labeled}、unit {units} → {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
