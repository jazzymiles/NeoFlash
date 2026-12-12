"""Check a local v3.15 export against the component sources and semantic tokens."""
from collections import Counter
from pathlib import Path
import json
import struct
import xml.etree.ElementTree as ET

from build import DESIGN, EXPORTS


def read(directory, filename):
    return json.loads((directory / filename).read_text())


def check_markers(group, boards, seen):
    """Check actual Figma positions, including unnumbered timelines and fixed-height rows."""
    layer_height = {"Normal": 24, "Compact": 20, "Classic Flash": 18}[group["name"].split(" · ")[1]]
    expected = {b["id"] for b in group["boards"]}
    expected.update(i for i, title in boards.items() if title in (
        "Panel / Timeline — button symbol", "Panel / Timeline — states legend"))
    assert len(group["markers"]) == len(expected) == 16
    assert {b["id"] for b in group["markers"]} == expected
    counts = Counter()
    sizes = {"Keyframe": (6, 6), "Blank keyframe": (6, 6), "Action keyframe": (6, 6),
             "Property keyframe": (7, 7), "Span end": (5, 8)}
    for board in group["markers"]:
        assert board["entries"], boards[board["id"]]
        for entry in board["entries"]:
            node, kind, height, y, x, pitch, w, h = entry
            assert node not in seen, node
            seen.add(node)
            counts[kind] += 1
            assert height in (14, layer_height, 40) and pitch in (6, 9, 12, 16, 22), entry
            assert abs(height - y - (6 if height <= 20 else 9)) < .05 and y > height / 2, entry
            if kind in sizes:
                assert (w, h) == sizes[kind] and abs(x % pitch - pitch / 2) < .05, entry
                assert y + h / 2 < height, entry
            elif kind == "Tween arrow":
                assert (w, h) == (4, 12), entry
            else:
                assert kind in ("Tween line", "Dashes") and h == 1 and w > 0, entry
    assert counts == {"Keyframe": 115, "Blank keyframe": 16, "Action keyframe": 3,
                      "Property keyframe": 4, "Span end": 49, "Tween line": 31,
                      "Tween arrow": 31, "Dashes": 3}, (group["name"], counts)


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
    markers = set()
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
        check_markers(group, boards, markers)
    for page in pages.values():
        for b in page["boards"]:
            if b["path"]:
                assert b["path"] + ".png" in keys, b["path"]
    print(f"Checked {len(keys)} files, {len(pages)} pages and {len(markers)} Timeline marks. "
          f"Figma revision {manifest['revision']}.")
    for warning in manifest["warnings"]:
        print("Builder warning", warning)


if __name__ == "__main__":
    verify()
