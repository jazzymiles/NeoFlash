"""Build the incremental v3.15 Figma development plugin from the checked-in masters."""
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
DESIGN = HERE.parents[2] / "design-system"
EXPORTS = DESIGN / "exports"
UPDATED = set("""
tool-spray tool-ink tool-razor tool-puppet tool-bind text-orientation-vertical-ltr
text-orientation-vertical-rtl letter-spacing mod-eraser-mode mod-brush-paint-inside mod-brush-paint-selection trace-bitmap
snap-grid tool-3d-translate new-file font callstack guides
scene step-over guideplus motionguide settings pressure
mod-slice-merge-fills onion onionoutline stepback stepfwd layer
layerplus gradient match-h match-w mod-brush-normal mod-brush-paint-behind
colorwheel find-replace tool-rect-primitive
document gap-h gap-v
""".split())


def build():
    raw = json.loads((DESIGN / "docs/data/figma-dump.json").read_text())
    descriptions = {c["name"].split("/")[-1]: c["description"]
                    for c in raw["components"]["v2.25 · System & Components"]
                    if c["name"].startswith("NF2 Cursor/")}
    icons = {f"{p.parent.name}/{p.stem}": p.read_text() if p.stem in UPDATED or p.parent.name == "18" else ""
             for p in sorted((EXPORTS / "icons").glob("*/*.svg"))}
    cursors = {p.stem: [p.read_text(), descriptions[p.stem]]
               for p in sorted((EXPORTS / "cursors").glob("*.svg"))}
    colors = json.loads((DESIGN / "tokens/editor-colors.json").read_text())
    assert len(icons) == 840 and len(cursors) == 39
    assert {k.split("/")[1] for k, v in icons.items() if v and not k.startswith("18/")} == UPDATED
    assert {k[3:] for k in icons if k.startswith("18/")} == {k[3:] for k in icons if k.startswith("20/")}
    payload = dict(icons=icons, cursors=cursors, colors=colors)
    sources = [p.read_text() for p in sorted((HERE.parent / "src").glob("*.js"))
               if p.name not in ("99-main.js", "08-setup.js")]
    # Use the same board builders as v3 but never redirect the active atoms page or rebuild it.
    js = "\n".join(sources).replace("'v3 · Normal · Light'", "'v3.15 · Normal · Light'")
    js = js.replace("nfPage('v3 · Concept')", "nfPage('v3.15 · Concept')")
    js = js.replace("return 'v3 · ' + density", "return 'v3.15 · ' + density")
    assert "const NF_MASTER = 'v3.15 · Normal · Light'" in js
    payload["notes"] = dict(re.findall(
        r"nf3Slot\(shelf, '(Select|Search|Tool Button|Switch)', '([^']+)'", js))
    assert len(payload["notes"]) == 4
    data = json.dumps(payload, separators=(",", ":"))
    updates = [(HERE / name).read_text() for name in ("density.js", "markers.js", "sync.js")]
    (HERE / "code.js").write_text("\n".join([js, "const NF31 = " + data + ";", *updates]))


if __name__ == "__main__":
    build()
