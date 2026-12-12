# NeoFlash design system

The current NeoFlash authoring reference is [NF 3.15](../../docs/DESIGN-SYSTEM.md).
The [Figma file](https://www.figma.com/design/BUz3pseopiuOg2Uiy3Fog7/Interface-test?node-id=533-6428)
contains the icon library, cursor previews, components and editor layouts in three densities and four themes.
[Classic Flash](https://www.figma.com/design/BUz3pseopiuOg2Uiy3Fog7/Interface-test?node-id=534-216897)
uses 18 px tools in 24 pt cells, 20 pt controls, 18 pt lists and 13 pt checkboxes.
The 840 icon masters cover 305 names on 12, 16, 18 and 20 px grids.
Source SVGs are under `exports/icons` and `exports/cursors`. The current semantic palette combines
the archived token data and `tokens/editor-colors.json`.

The [Timeline panel in Classic Flash · Light](https://www.figma.com/design/BUz3pseopiuOg2Uiy3Fog7/Interface-test?node-id=534-217220)
shows the two-line ruler and aligned layer header. With seconds visible the ruler measures 36 pt in
Normal and 33 pt in Compact and Classic Flash. For the single-line sizes, edge insets and derivation see
[NF 3.15 editor behaviour](../../docs/DESIGN-SYSTEM.md#nf-315-editor-behaviour).

Use the [3.15 export instructions](../figma-plugin/v3/README.md#updating-the-315-reference)
to generate local reference files under `exports/v3/3.15`. The index lists all exported PNGs and SVGs.
The earlier outlines, PDFs and detailed v2.25 reference remain available below.

| Start here | For |
|---|---|
| `docs/pdf/NeoFlash-Design-System-EN.pdf`, `docs/pdf/NeoFlash-Design-System-RU.pdf` | People: overview and full description with illustrations |
| `docs/NeoFlash-Design-System.md` | Claude: exhaustive reference, rules for editing the Figma file |
| `AGENTS.md` → `docs/NeoFlash-Design-System.codex.md` | Codex and other coding agents: implementation brief + reference |
| `tokens/` | `tokens.css`, `typography.css`, `tokens.json` for code |
| `exports/` | PNG @2x and SVG of every screen and panel in Dark, Light, Mid Neutral Gray and Dark Graphite; icons and cursors |
| `site/` | Russian gallery pages for all four themes (self-contained, relative links; `python3 tools/build-gallery.py`) |
| `tools/` | Export plugin, local receiver, doc and PDF build scripts (see `tools/README.md`) |

To regenerate the archival documentation from a compatible export, use the following commands.

```bash
python3 tools/receiver.py            # keep running, then run "NeoFlash Export" in Figma Desktop
python3 tools/build-docs.py && tools/build-pdf.sh
```

The v2.25 contract keeps every implemented feature while repairing Tools/Color alignment, contextual Properties,
panel minima and docking capture, Help, Function Search, Timeline ruler labels and approved optical glyph masters.
Export and verify Dark, Light, Mid Neutral Gray and Dark Graphite; never substitute the old local `.fig` copy for
the cloud source. Stable export/code slugs for the additional themes are `mid-neutral-gray` and `dark-graphite`.
