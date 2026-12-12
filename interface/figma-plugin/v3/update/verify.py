"""Check a local v3.15 export against the component sources and semantic tokens."""
from pathlib import Path
import json
import struct
import xml.etree.ElementTree as ET

from build import DESIGN, EXPORTS


def read(directory, filename):
    return json.loads((directory / filename).read_text())


def verify():
    dest = EXPORTS / "v3/3.15"
    manifest = read(dest, "manifest.json")
    index = read(dest, "index.json")
    assert manifest["version"] == "3.15" and index["revision"] == manifest["revision"]
    keys = set(index["files"])
    assert len(keys) == len(index["files"]), "Repeated export path"
    for filename in keys:
        p = dest / filename
        assert p.is_relative_to(dest) and p.is_file() and p.stat().st_size, p
        if p.suffix == ".png":
            with p.open("rb") as f:
                header = f.read(24)
            assert header[:8] == b"\x89PNG\r\n\x1a\n" and min(struct.unpack(">II", header[16:])) > 0, p
        else:
            assert p.suffix == ".svg" and ET.parse(p).getroot().tag.endswith("svg"), p
    for theme, value in read(DESIGN / "tokens", "editor-colors.json").items():
        assert manifest["variables"][theme] == value, theme
    for name, sizes in {"height/bottom-dock": [300] * 3, "pad/menu": [4, 3, 3],
                        "radius/check": [4, 3, 2], "size/control": [28, 24, 20],
                        "size/row": [26, 22, 18], "size/check": [16, 14, 13],
                        "size/tool": [32, 28, 24], "size/icon-tool": [20, 20, 18],
                        "size/layer-row": [24, 20, 18], "size/timeline-ruler": [26, 22, 20]}.items():
        assert manifest["variables"][name] == sizes, name
    for category in ("icons", "cursors"):
        root = EXPORTS / category
        assets = {str(p.relative_to(root).with_suffix("")) for p in root.rglob("*.svg")}
        assert assets == set(manifest[category]), category
        for key in assets:
            rel = f"{category}/{key}.svg"
            assert rel in keys, rel
            size = 24 if category == "cursors" else int(key.split("/")[0])
            svg = ET.parse(dest / rel).getroot()
            assert [float(v) for v in svg.attrib["viewBox"].split()] == [0, 0, size, size], rel
            assert len(svg), rel
    pages = {p["name"]: p for p in manifest["pages"]}
    assert len(pages) == 14
    reference = pages["v3.15 · Normal · Light"]["boards"]
    titles = {b["name"] for b in reference}
    assert len(titles) == len(reference) == 97
    for density in ("Normal", "Compact", "Classic Flash"):
        for theme in ("Light", "Dark", "Mid Neutral Gray", "Dark Graphite"):
            page = pages[f"v3.15 · {density} · {theme}"]
            assert {b["name"] for b in page["boards"]} == titles, page["name"]
    samples = manifest["density"]["matrix"]
    assert len(samples) == len({row["name"] for row in samples}) == 12
    for row in samples:
        mode = ["Normal", "Compact", "Classic Flash"].index(row["name"].split(" · ")[-1])
        for target, key in {"button": "control", "field": "control", "list": "row",
                            "menu": "row", "check": "check", "tool": "tool",
                            "glyph": "icon-tool", "glyphHeight": "icon-tool"}.items():
            assert abs(row[target] - manifest["variables"]["size/" + key][mode]) < .1, row
    tools = manifest["density"]["tools"]
    assert len(tools) == 13 and all(group["count"] > 0 for group in tools)
    assert {group["page"] for group in tools} == {p["id"] for p in manifest["pages"][1:]}
    assert len(manifest["icons"]) == 840 and len(manifest["cursors"]) == 39
    timelines = {p["name"]: p for p in manifest["timelines"]}
    assert len(timelines) == len(manifest["timelines"]) == 12
    for name, group in timelines.items():
        page = pages[name]
        height = {"Normal": 36, "Compact": 33, "Classic Flash": 33}[name.split(" · ")[1]]
        assert group["page"] == page["id"] and group["height"] == height
        boards = {b["id"]: b["name"] for b in page["boards"]}
        assert len({b["id"] for b in group["boards"]}) == len(group["boards"]) == 14
        rulers = set()
        for b in group["boards"]:
            expected = 9 if boards[b["id"]] == "Panel / Timeline — frame views" else 1
            assert len(b["rulers"]) == expected
            for node_id, measured in b["rulers"]:
                assert abs(measured - height) < 0.1, (name, node_id, measured)
                rulers.add(node_id)
        assert len(rulers) == 22
    for page in pages.values():
        for b in page["boards"]:
            if b["path"]:
                assert b["path"] + ".png" in keys, b["path"]
    print(f"Checked {len(keys)} files and {len(pages)} pages. Figma revision {manifest['revision']}.")
    for warning in manifest["warnings"]:
        print("Builder warning", warning)


if __name__ == "__main__":
    verify()
