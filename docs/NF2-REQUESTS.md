# NF2 design requests

Implementation contributors must not edit the NF2 design system (`interface/`, `crates/neoflash-ui/`,
`docs/DESIGN-SYSTEM.md`) or change how a panel looks — see AGENTS.md › "Design system (NF2) — locked".
When a task needs something the design does not provide, add a request here and continue with the parts
that do not depend on it. The design track answers each request, updates Figma and `neoflash-ui`, re-pins
the design lock and marks the request as resolved.

## How to write a request

Copy the template, give it the next number, keep it short and concrete.

```markdown
### R-000 · <short title>
- **Status:** open
- **Requested by / for:** implementation track · <work item from docs/NF2-WIRING-PLAN.md>
- **Where:** <panel file and function, or screen / dialog name>
- **Need:** <missing component, variant, state, icon, text, layout, value or behaviour clarification>
- **Why:** <what the feature cannot do without it>
- **Checked:** <reference section, export PNG and outline file you looked at>
- **Proposal (optional):** <closest existing NF2 component or Figma variant>
- **Answer:** <filled in by the design track>
```

Status values: `open`, `answered` (design decision given, waiting for implementation in `neoflash-ui`),
`resolved` (available in the design system), `declined` (with reason).

## Open requests

The section a request sits in is historical. Its `Status` line is authoritative; the index below lists what is
still open.

### Status index (15 November 2026)

- **Delivered in the editor:** R-104 (2026-12-12).
- **Resolved, waiting for the editor to adopt the new API or assets:** R-016 (`set_tooltip_shortcuts`), R-047
  (`CompactTypeHeader`), R-049 (mask icons), R-067b (tool masters), R-081 (`paint_gradient_overflow_preview`).
- **Open, scheduled after Beta 1:** R-001–R-004, R-011, R-013–R-015, R-017–R-021, R-024–R-026, R-028.
- **Answered, waiting for implementation:** R-057 (accessibility repairs), R-061, R-062, R-063, R-068, R-069, R-072–R-080, R-082–R-087, R-089–R-091, R-093–R-097, R-099, R-102, R-103;
  earlier R-022, R-038, R-043.
- Everything else is resolved.

### R-033 · Actions diagnostic peek, fix selection and debugger connection states
- **Status:** resolved
- **Requested by / for:** implementation track · AC-03/AC-08 (Actions tooling)
- **Where:** `sources.rs::script_workspace`, Actions Debug options, Debugger panel
- **Need:** NF2 components/states for error peek and source-range underline; selection among several quick fixes;
  richer debugger disconnected/unsupported/error states and the remaining inspection affordances.
- **Why:** structured diagnostics, unique safe ⌘. fixes and a real Chromium debug protocol now work. Existing
  approved controls show the live call stack, scope values and breakpoints. Fix choices, peek/range presentation,
  expression watches and deeper variable inspection remain unimplemented. Missing visual states need design;
  the existing Watch table alone does not implement expression evaluation.
- **Checked:** `panels-panel-actions-floating.txt` Error peek / "Quick fix ⌘." / overview ruler; `docs-code-editor.txt`;
  `neoflash-ui/src/components/code.rs`; `docs/NF2-ACTIONS-EDITOR.md`.
- **Proposal (optional):** reuse the approved Menu Item presentation for fix choices; specify missing peek/range
  and debugger states. Existing live debugger bindings retain the current NF2 composition.
- **Integration:** shared range painter, ErrorPeek, keyboard-highlighted MenuItem and InlineMessage are available.
  Actions connects ranges, hover/F8 peek and safe fix selection; Debugger connects startup and session states and
  the unavailable Watch message. Expression evaluation and deeper/editable inspection remain separate engine work.
  F8 follows the approved addendum below.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Codex batch” (Dark `124:18100`, Light `132:19052`), column R-033.
  Range: 2 pt wavy underline under the exact range, syntax/error or syntax/warning; gutter/overview marks unchanged.
  Hover or F8 opens the existing Error peek (warning variant uses warning tokens and icon). ⌘. with one safe fix
  applies it; with several, a Menu opens at the caret (Menu Section `N fixes for <code>`, first item highlighted,
  ↩ shown as shortcut, separator, `Show in Compiler errors`); ↑↓ choose, ↩ apply (one Undo step), Esc closes.
  Unsafe fixes are not listed. Debugger toolbar badge states: Connecting (Spinner + Neutral), Running (Accent),
  Paused (Warning, as exported), Disconnected (Neutral + Secondary `Restart`), Not available (Neutral, reason),
  Error (error line, no badge, + `Retry`). Step buttons stay visible and are drawn inactive unless Paused. Without a
  paused frame Call stack and Variables show a tertiary hint; Watch shows an info line “Watch expressions are not
  available yet …” instead of rows until evaluation exists. New shared piece: wavy range underline painter.
  Addendum (approved 5 November 2026, R-044 frame): F8 precedence — (1) a paused debug session → Continue;
  (2) else keyboard focus in the Actions editor → Next problem (caret moves, its peek opens; `⇧F8` previous);
  (3) else → `Modify ▸ Convert to Symbol`. Hovering a range still opens the peek.

### R-001 · Ruler pointer-position marker
- **Status:** open
- **Requested by / for:** implementation track · W0.4 rulers (ST-01 "pointer position marker")
- **Where:** `stage_view.rs › stage_rulers`, `NF2/Stage Ruler`
- **Need:** a marker state of `NF2/Stage Ruler` showing the pointer's position on both rulers (colour, length).
- **Why:** spec ST-01 lists it; the ruler shelf has no marker variant.
- **Checked:** `docs-rulers-guides-grid.txt`, `editor-main.png` (no marker shown).
- **Proposal (optional):** 1 pt `color/guide` tick across the ruler.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-002 · Exact guide position (Move guide)
- **Status:** open
- **Requested by / for:** implementation track · W1.2 guides (ST-02 "double-click → exact position")
- **Where:** guide double-click on the stage
- **Need:** a small popover or dialog with an axis-labelled position field and Remove / Cancel / OK.
- **Why:** dragging is limited to whole pixels at the current zoom; Flash offers a Move Guide dialog.
- **Checked:** reference §3, §6 "View settings", panels exports — no such dialog.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-003 · View ▸ Snapping submenu and object / pixel snapping
- **Status:** open
- **Requested by / for:** implementation track · W1.3 snapping (ST-04, TO-06, MN-03)
- **Where:** `panels/menu.rs › view_menu` (Snapping is a disabled submenu), tools rail snap toggle
- **Need:** the Snapping submenu items (order, labels, shortcuts) and whether Snap to grid / guides repeat there;
  the tools-rail snap toggle placement.
- **Why:** guide and grid snapping work through Grid ▸ / Guides ▸; object and pixel snapping have no entry point.
- **Checked:** `panels-menus.txt` (Snapping row only, no submenu frame), §8.
- **Triage (14 November 2026):** partly live — Snap to objects on the Tools rail and Snap to pixels in Preferences work; the View ▸ Snapping submenu is still disabled. Submenu rows and shortcuts are scheduled after Beta 1.

### R-004 · Lock guides shortcut and View settings colour swatch
- **Status:** open
- **Requested by / for:** implementation track · W1.2 guides
- **Where:** View ▸ Guides ▸ Lock guides; `NF2/View Settings` colour fields
- **Need:** confirm ⌥⌘; (spec ST-02; implemented, not shown on the menu row) and which picker the colour-field
  swatch opens (hex and alpha are editable today; the swatch also shows the alpha checkerboard where the reference
  draws the colour opaque).
- **Why:** the menu row shows no shortcut; clicking the swatch does nothing yet.
- **Checked:** `panels-menus.txt`, `view-settings.png`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088). The ⌥⌘; binding already works; only its menu label and the swatch picker are missing.

### R-011 · Canvas chrome on artwork: rotated boxes, contrast, Light transformation point, cursor map
- **Status:** open
- **Requested by / for:** implementation track · ST-07, ST-11
- **Where:** `neoflash_ui::components::canvas::{paint_selection_box, paint_transform_box, transformation_point}`,
  `neoflash_ui::cursors`; used by `crates/neoflash-editor/src/stage_selection.rs` and `stage_cursor.rs`
- **Need:** (1) a rotated/skewed (quad) variant of `Selection Box` and `Transform Box`; today rotated objects get the
  axis-aligned box of their bounds. (2) A contrast rule over artwork: the 1 pt `accent/default` line has no halo and
  disappears on blue or busy artwork (the old editor overlay used a halo pair). (3) The transformation point is
  `#FFFFFF` with a `bg/canvas` outline, nearly invisible on light artwork in the Light theme. (4) A per-handle cursor
  table (rotate zone size outside corners, skew vs scale hit areas); the editor follows Flash: handles scale, the edge
  between handles skews, up to 18 pt outside a corner rotates.
- **Why:** the boxes and cursors are now wired; these are the remaining visual decisions the editor must not improvise.
- **Checked:** `canvas-editing-chrome.png` (Dark only), `cursors.png`, design doc §3.5 and the canvas chrome catalogue.
- **Triage (14 November 2026):** not delivered in `neoflash-ui`; the editor paints its own halo pair and rotate zone. Still needed; scheduled after Beta 1 together with the canvas-chrome boards.

### R-012 · Colour effect styles (Brightness / Tint / Advanced) and Properties Swap… symbol picker
- **Status:** resolved
- **Requested by / for:** implementation track · W0.6 (PR-04), W0.15 (PR-06)
- **Where:** `crates/neoflash-editor/src/panels/properties.rs` (symbol instance inspector) and `stage.rs` object context menu (`Swap symbol…`, `Duplicate symbol…`)
- **Need:** (1) NF2 row composition in the Properties instance inspector for Colour effect `Style` (`None` / `Brightness` / `Tint` / `Advanced` / `Alpha`) and its per-style value rows (Tint colour + %, Advanced 8 multiplier/offset fields). (2) NF2 row/button placement in Properties for `Swap…` plus the Swap symbol picker dialog or popover (Library row/⋯ `Swap symbol` already works when an instance is selected, and `Duplicate symbol` works in the Library).
- **Why:** `Transform.color_transform` and `Editor::swap_instance_symbol` / `duplicate_symbol` exist, but `panels/properties.rs` currently contains only the Opacity row and no Swap… button or symbol-picker dialog preview; adding new rows or a picker dialog without a locked NF2 composition would violate the design lock.
- **Checked:** `panel-properties-movie-clip.png`, `panels/properties.rs`, `panels/planned_*.rs` (no Swap symbol dialog preview exists).
- **Answer (14 November 2026):** ratified as built: Style select with Brightness / Tint / Advanced rows and `Swap…` with its symbol popup in Properties, `Swap symbol…` in the Stage menu. Composed from existing components; no new design-system piece.

### R-013 · Preferences ▸ General ▸ "follow system" control
- **Status:** open
- **Requested by / for:** implementation track · DL-01
- **Where:** `crates/neoflash-editor/src/panels/preferences.rs` (`prefs_general`), reference `dialog-preferences-*.png`
- **Need:** a selectable state for following the macOS appearance. The reference shows `Dark | Light` and the caption
  "or follow system", which is not a control; a third segment ("System") or a checkbox would make it selectable.
- **Why:** the editor can follow the system theme (egui reports it); without a control the caption stays disabled.
- **Checked:** `dialog-preferences-*.png`, `Segmented` component, design doc Preferences section.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088). Appearance is now a four-theme Select, so the answer will be a `System` option in that Select, not a third segment.

### R-014 · Preferences ▸ General ▸ Accent colour, Language and Selection highlight
- **Status:** open
- **Requested by / for:** implementation track · DL-01 / W3.6
- **Where:** `crates/neoflash-editor/src/panels/preferences.rs` (`prefs_general`)
- **Need:** (1) Confirmation on whether `Accent` swatches override `accent_default`/`accent_hover` tokens in `neoflash-ui`
  or stay disabled; (2) localisation policy for `Language` (`English` is the only interface language today); (3) token/role
  for `Selection ▸ Highlight` (`Layer colour` vs accent).
- **Why:** palette accent tokens live in locked `neoflash-ui`, only English strings exist, and stage selection chrome
  currently uses `accent_default` (R-011).
- **Checked:** `panels-dialog-preferences-general.txt`, `dialog-preferences-general.png`, `docs/DESIGN-SYSTEM.md`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-015 · Preferences ▸ General ▸ Welcome screen (On launch) and Crash recovery dialog
- **Status:** open
- **Requested by / for:** implementation track · DL-01 / W3.6 (`platform-recovery`)
- **Where:** `crates/neoflash-editor/src/panels/preferences.rs` (`prefs_general`, `On launch`) and `crates/neoflash-editor/src/app.rs` (`"Recover unsaved work?"` prompt on launch)
- **Need:** (1) A Welcome / Start screen frame if `"Welcome screen"` should be offered in `On launch` (today `On launch`
  offers `"New document"`, `"Last document"` and `"Example"`); (2) confirmation or a dedicated layout for the launch crash
  recovery dialog (currently reuses the exact 480 pt `Surface::Dialog` + warning badge + `Discard` / `Restore` footer of
  `"Save changes before continuing?"`).
- **Why:** `panels-dialog-preferences-general.txt` shows `"Welcome screen"` as a sample label with no screen frame in
  exports, and `interface-editor-unsaved-changes-dialog.txt` is the only confirmation modal in NF2.
- **Checked:** `panels-dialog-preferences-general.txt`, `interface-editor-unsaved-changes-dialog.txt`, `exports/panels`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088). Crash recovery keeps using the warning modal.

### R-016 · Preferences ▸ General ▸ Show tooltips with shortcuts inside locked NF2 components
- **Status:** resolved
- **Requested by / for:** implementation track · DL-01 / W3.6
- **Where:** `crates/neoflash-ui/src/components/display.rs` (`tooltip`), `headers.rs`, `view_settings.rs`, `swatches.rs`
- **Need:** a `ctx` flag or helper option read by `neoflash_ui::components::display::tooltip` so setting `Show tooltips
  with shortcuts` to off suppresses the shortcut suffix inside the 6 locked `neoflash-ui` call sites (and on `nf::Button`,
  which currently only shows a tooltip when `.shortcut(...)` is non-empty) as well as editor-supplied tooltips.
- **Why:** editor toolbars and panels already gate `.shortcut(...)` via `Editor::tooltip_sc`, but 6 shortcuts (`⌘W`, `Esc`,
  `I`) are passed inside locked `neoflash-ui` components.
- **Checked:** `crates/neoflash-ui/src/components/display.rs`, `button.rs`, `headers.rs`, `view_settings.rs`, `swatches.rs`.
- **Triage (14 November 2026):** partly live — the switch works and editor tooltips obey it; `neoflash_ui::tooltip` has no flag yet. Design-track change in `neoflash-ui`.
- **Answer (14 November 2026):** `neoflash_ui::components::set_tooltip_shortcuts(ctx, show)` hides the shortcut chip of every `NF2/Tooltip`, including the ones inside `neoflash-ui` components and `Button` / `IconButton`. The editor calls it each frame from the Preferences value.

### R-017 · Preferences ▸ Code editor ▸ Custom syntax colour schemes
- **Status:** open
- **Requested by / for:** implementation track · DL-01 / W3.6 (`prefs_code_editor`)
- **Where:** `crates/neoflash-editor/src/panels/preferences.rs` (`prefs_code_editor`) and `crates/neoflash-ui/src/components/code.rs`
- **Need:** (1) An entry point in `neoflash_ui::components::code` accepting custom token colour overrides while enforcing
  the NF2 rule that red is reserved for errors; (2) an interaction spec for clicking a `prefs-syntax` swatch row, naming a
  `Duplicate` scheme, and the JSON schema for `Import…`.
- **Why:** `nf::code::highlight` reads fixed `Palette` `syntax_*` tokens in locked `neoflash-ui`, and the reference shows
  read-only swatches without a picker/rename popover.
- **Checked:** `panels-dialog-preferences-code-editor.txt`, `crates/neoflash-ui/src/components/code.rs`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-018 · Preferences ▸ Timeline ▸ Custom Onion skin Before / After tints
- **Status:** open
- **Requested by / for:** implementation track · DL-01 / W3.6 (`prefs_timeline`)
- **Where:** `crates/neoflash-editor/src/panels/preferences.rs` (`prefs_timeline`) and `crates/neoflash-editor/src/stage.rs`
- **Need:** interaction for the `Before` and `After` `SwatchCell` controls (colour picker popover vs cycling NF2 layer
  tokens) and how custom tints adapt between Dark and Light themes in place of `StageOverlay::onion_before` / `onion_after`.
- **Why:** each `SwatchCell` in `prefs_timeline` is a single cell with no picker attached in the reference.
- **Checked:** `panels-dialog-preferences-timeline.txt`, `crates/neoflash-editor/src/theme.rs`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-019 · Preferences ▸ Drawing ▸ Pen solid anchor points and Snap align guides
- **Status:** open
- **Requested by / for:** implementation track · DL-01 / W3.6 (`prefs_drawing`)
- **Where:** `crates/neoflash-ui/src/components/canvas.rs` (`paint_anchor`, stage alignment overlay)
- **Need:** (1) A solid-unselected state on `NF2/Anchor Point` (`paint_anchor`) for `Show solid points` that remains
  visually distinct from `AnchorState::Selected`; (2) an NF2 canvas painter/token for transient smart-alignment guide lines
  (`Snap align`).
- **Why:** `AnchorState` only has `Unselected` (hollow), `Selected` (filled) and `Hover`, and NF2 forbids hand-styled stage
  overlay strokes.
- **Checked:** `panels-dialog-preferences-drawing.txt`, `crates/neoflash-ui/src/components/canvas.rs`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-020 · Preferences ▸ Shortcuts ▸ Rename shortcut set inline or modal prompt
- **Status:** open
- **Requested by / for:** implementation track · DL-01 / W3.7 (`prefs_shortcuts`)
- **Where:** `crates/neoflash-editor/src/panels/preferences.rs` (`prefs_shortcuts`, `Shortcut set` row)
- **Need:** an inline `TextField` state or small rename popover/modal for the `Rename` button next to the `Shortcut set`
  select (`Duplicate` and `Delete` are wired).
- **Why:** `panels-dialog-preferences-shortcuts.txt` shows only the closed `NF2/Select` and the `Rename` ghost button with
  no editable text field state.
- **Checked:** `panels-dialog-preferences-shortcuts.txt`, `dialog-preferences-shortcuts.png`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-021 · Object Drawing (`J`) toggle on the Tools rail and Modify ▸ Combine objects / Shape submenus
- **Status:** open
- **Requested by / for:** implementation track · TO-06, MN-05 (Classic Flash CS4 drawing modes & vector boolean operations)
- **Where:** `crates/neoflash-editor/src/panels/tools.rs` (Options section at bottom of Tools rail) and `crates/neoflash-editor/src/authoring_modify.rs` (`modify_menu`)
- **Need:** (1) an NF2 `Object Drawing` (`J`) toggle icon/button state in the Tools panel `Options` area when shape/stroke drawing tools (`Pen`, `Line`, `Rectangle`, `Oval`, `PolyStar`, `Pencil`, `Brush`) are active, distinguishing Object Drawing from planar Merge Drawing. (2) Menu row composition and dialogs for `Modify ▸ Combine objects` (`Union`, `Intersect`, `Punch`, `Crop`) and `Modify ▸ Shape` (`Convert lines to fills`, `Expand fill…`, `Soften fill edges…`, `Smooth`, `Straighten`, `Optimize…`).
- **Why:** classic Flash vector authoring relies on toggling Merge vs Object Drawing (`J`) and boolean/contour shape operations; neither the Tools rail icon slot nor the `Expand fill…` / `Soften fill edges…` / `Optimize…` parameter dialogs exist in NF2 yet.
- **Checked:** `panels/tools.rs`, `authoring_modify.rs`, `panels/planned_drawing.rs`, `panels-menus.txt`.
- **Proposal (optional):** a 1-icon toggle button in the Tools `Options` footer using `NF2/Tool Button` selected state, plus compact `NF2/Dialog` sheets with `Field` steppers and `Preview` checkbox for `Expand fill…`, `Soften fill edges…` and `Optimize…`.
- **Triage (14 November 2026):** partly live — the Object Drawing toggle (temporary glyph), Union / Intersect / Punch / Crop and Smooth / Straighten work. Missing: the official `J` icon and Modify ▸ Shape rows with dialogs (Convert lines to fills, Expand fill…, Soften fill edges…, Optimize…). Scheduled after Beta 1.

### R-022 · Bitmap properties and Modify ▸ Bitmap ▸ Trace bitmap… modal dialogs
- **Status:** answered
- **Requested by / for:** implementation track · LB-04, MN-05 (Classic Flash CS4 bitmap asset inspection & vectorization)
- **Where:** `crates/neoflash-editor/src/panels/library.rs` (bitmap item `Properties…` context menu) and `crates/neoflash-editor/src/authoring_modify.rs` (`Modify ▸ Bitmap ▸ Trace bitmap…`)
- **Need:** (1) `Dialog / Bitmap properties` mirroring `Sound properties` (`panels/sound_properties.rs`): thumbnail preview, dimensions/format summary, `Allow smoothing` checkbox, `Compression` select (`Photo (JPEG)` with quality slider vs `Lossless (PNG/GIF)`), ActionScript linkage (`Export for ActionScript`, `Class`), and `Update` / `Import…` / `Test` / `OK` / `Cancel` buttons. (2) `Dialog / Trace bitmap` with `Color threshold`, `Minimum area` (px), `Curve fit` select (`Pixels` / `Very tight` / `Tight` / `Normal` / `Smooth` / `Very smooth`), `Corner threshold` select (`Many corners` / `Normal` / `Few corners`), and `Preview` / `OK` / `Cancel`.
- **Why:** `Swap bitmap` and `Break apart` (bitmap fill) exist in `bitmaps.rs`, while `Sound properties` already has a locked NF2 dialog, but bitmap library items have no `Bitmap properties` dialog and vectorization (`Trace bitmap…`) has no parameter modal.
- **Checked:** `panels/library.rs`, `bitmaps.rs`, `panels/sound_properties.rs` (`dialogs-sound-stroke.png`), `panels/planned_dialogs.rs`, and v2.2 `panels-dialog-trace-bitmap.txt`. The v2.2 export uses palette/colours/paths/corners/noise/method/fill-stroke controls rather than the requested classic threshold/area/curve/corner form; confirm the parameter mapping, defaults and preview/cancel/error behavior before implementation. No approved dialog body or tracing engine exists yet.
- **Proposal (optional):** match the two-column header + `NF2/Dialog` layout of `Sound properties` (`dialogs-sound-stroke.png`) for `Bitmap properties`, and a 4-row `NF2/Dialog` form for `Trace bitmap`.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Codex batch” (Dark `124:18100`, Light `132:19052`), column R-022.
  Trace bitmap: the v2.2 dialog is authoritative and unchanged. Classic mapping/defaults: Color threshold → Colours
  2–30 (16); Minimum area → Noise 1–100 px (8 px); Curve fit → Paths Low–High (50 %); Corner threshold → Corners
  Less–More (50 %); Mode Colour; Method Overlapping; Create Fills; Snap curves / Ignore white off. Presets:
  [Default], Photo — high, Photo — low, Line art, Logo, Technical drawing, Classic Flash. Live preview traces the
  downscaled preview with a Spinner line, last result dimmed; Trace shows a determinate Progress in the footer,
  options disabled, Cancel stops with no change; result replaces the bitmap instance with a group in one Undo step;
  errors show an error line under the preview and keep the dialog open. Engine choice and limits (proposal
  4096 × 4096, 20 000 paths) remain engineering decisions. Bitmap properties: mirrors Sound properties — 120 × 64
  thumbnail, name field, path and `W × H · format · depth · size`, Export: `Compression` (Photo (JPEG) / Lossless
  (PNG/GIF)), `Quality` stepper + `Use publish quality` (JPEG only), `Allow smoothing`, result line, ActionScript:
  `Export for ActionScript`, `Class`, disabled `Base`; Update / Import… / Test, Cancel / OK (one Undo step).

### R-023 · 9-slice scaling checkbox in Symbol properties and stage 9-slice guide overlay
- **Status:** resolved
- **Requested by / for:** implementation track · DL-04, ST-02 (Classic Flash CS4 `scale9Grid` authoring)
- **Where:** `crates/neoflash-editor/src/symbol_dialog.rs` (`Convert to symbol` / `New symbol` / `Symbol properties`) and `crates/neoflash-editor/src/stage_view.rs` (in-place symbol editing overlay)
- **Need:** (1) placement of the `Enable guides for 9-slice scaling` checkbox (enabled for `MovieClip` and `Button` symbols) inside `symbol_dialog.rs`. (2) Visual token and stroke pattern (e.g. dashed line colour, hover/drag state, bounds clamping indicator) for the 4 `scale9Grid` slice guides when editing a 9-slice symbol, distinct from ordinary `Timeline::guides` solid ruler guides (`docs/NF2-RULERS-GUIDES-GRID.md`).
- **Why:** AS3 `DisplayObject.scale9Grid` exists in runtime/API, and `docs/NF2-RULERS-GUIDES-GRID.md` locks ruler-guide rendering; authoring 9-slice symbols requires a checkbox in `Symbol properties` and a visually distinct dashed guide style.
- **Checked:** `symbol_dialog.rs`, `stage_view.rs`, `docs/NF2-RULERS-GUIDES-GRID.md`, `symbols-panels.png`, `canvas-editing-chrome.png`.
- **Proposal (optional):** place `Enable guides for 9-slice scaling` under the `Advanced` / `Linkage` section of `symbol_dialog.rs`, and draw 9-slice guides as 1 pt dashed `color/guide` lines inside symbol edit mode.
- **Answer (14 November 2026):** ratified as built: the checkbox with X / Y / W / H fields in Symbol properties and the dashed 1 pt `guide` overlay on the Stage. 9-slice applies to movie clips only, as in classic Flash, so the checkbox stays disabled for buttons.

### R-024 · Decoded waveform backdrop and Time In / Time Out trim handles in Edit envelope
- **Status:** open
- **Requested by / for:** implementation track · DL-09, TL-13 (Classic Flash CS4 sound envelope & trim editing; complements `R-010`)
- **Where:** `crates/neoflash-editor/src/panels/edit_envelope.rs` (`edit_envelope_dialog`) and `neoflash_ui::components::EnvelopeLane`
- **Need:** (1) extend `neoflash_ui::components::EnvelopeLane` to accept optional decoded per-bucket `[min, max]` waveform peak data (`&[[f32; 2]]`) for the `L` and `R` channel strips (`R-010` covers `SpanType::Sound` on the main timeline). (2) Draggable `Time In` and `Time Out` vertical trim handles on the `Edit envelope` time ruler with dimmed out-of-range regions outside `[in_point, out_point]`.
- **Why:** the engine and playback foundation is now ready — `WaveformPeaks` (`sample_waveform_peaks`, `wav_waveform_peaks`), cached `TimelineAudio::waveform_peaks` (MP3/WAV), and `FrameSound::{in_point, out_point}` playback trimming in `neoflash-core`, `neoflash-editor`, and `web/audio.js` all work — so only the locked `EnvelopeLane` waveform slot and ruler trim-handle chrome are needed to expose visual trimming in `Edit envelope`.
- **Checked:** `panels/edit_envelope.rs`, `dialogs-sound-stroke.png`, `R-010`, `crates/neoflash-core/src/timeline_sound.rs`.
- **Proposal (optional):** pass `peaks: Option<&[[f32; 2]]>` and `trim: Option<(f32, f32)>` into `EnvelopeLane` + a paired handle bar on the 18 pt ruler between the `L` and `R` lanes.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-025 · Pinnable multi-script tabs (`Pin script`, `⌘=`) in the Actions panel bar
- **Status:** open
- **Requested by / for:** implementation track · AC-01, AC-03 (Classic Flash CS4 multi-script workflow)
- **Where:** `crates/neoflash-editor/src/panels/actions.rs` (`actions_contents` top toolbar / target bar)
- **Need:** (1) a `Pin script` icon button and horizontal pinned-tab strip in the Actions panel header (`Current selection` tab + pinned frame/instance/file tabs with close `×` affordance). (2) Shortcut assignment clarification, since classic Flash uses `⌘=` for `Pin script` while NF2 assigns `⌘=` to `View ▸ Zoom in`.
- **Why:** clicking another object or timeline frame immediately switches the Actions editor away from the active script; pinning tabs lets authors cross-reference and edit multiple frame and object scripts side-by-side without losing selection context.
- **Checked:** `panels/actions.rs`, `panels/actions_sidebar.rs`, `panel-actions-floating.png`, `editor-actions-tab.png`, `scripting-panels.png`.
- **Proposal (optional):** reuse NF2 compact tab pills above the code gutter alongside a pin toggle `IconButton` in `CODE_TOOLS`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-026 · Bandwidth profiler & Simulate download in Test movie and the Motion presets panel
- **Status:** open
- **Requested by / for:** implementation track · TM-02, PN-12 (Classic Flash CS4 publishing diagnostics & reusable motion templates)
- **Where:** `crates/neoflash-editor/src/panels/planned_documents.rs` (`test_movie`) and `crates/neoflash-editor/src/panels/menu.rs` (`window_menu`)
- **Need:** (1) in the `Test Movie` surface (`publish-misc-dialogs.png`), a collapsible `Bandwidth profiler` drawer (per-frame byte bar graph, red frame-budget threshold line, document size/preload summary) and `Simulate download` speed profile controls (`DSL`, `Cable`, `Mobile 3G/4G`, custom `KB/s`). (2) `Panel / Motion presets` (`Window ▸ Motion presets`): folder tree of default & custom presets, live animated preview square, and `Apply` / `Save selection as preset…` footer actions.
- **Why:** `neoflash_export::format_size_report(&Project)` (`--size-report`) now computes exact per-scene, per-frame, symbol, font, resource, and script byte breakdowns ready to feed a `Bandwidth profiler` and `Publish settings ▸ Generate size report` checkbox, and the motion-tween engine (`timeline_motion.rs` Copy/Paste motion) can already serialize/apply motion tracks once a `Motion presets` panel design exists.
- **Checked:** `panels/planned_documents.rs › test_movie`, `panels/planned_dialogs.rs › publish_settings`, `publish-misc-dialogs.png`, `panels/menu.rs › window_menu`, `panels/planned_panels.rs`.
- **Proposal (optional):** add a toggleable profiler strip above the `Test Movie` transport bar and follow the `Code snippets` tree + preview split (`scripting-panels.png`) for `Motion presets`.
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-027 · Instance Colour effect parameter rows and Motion editor Colour effect tracks
- **Status:** resolved
- **Requested by / for:** implementation track · PR-04, PP-02 (Group A core-to-editor wiring)
- **Where:** `crates/neoflash-editor/src/panels/properties.rs` (instance Colour effect section) and `crates/neoflash-editor/src/panels/motion_editor.rs` (`Colour effect` section `+` menu)
- **Need:** exact NF2 row layout and field ranges for each `ColorTransform` style (`Brightness` `-100..=100 %`, `Tint` RGB colour swatch + `0..=100 %` tint weight, `Advanced` 2-column `R/G/B/A × %` + `R/G/B/A + offset` `-255..=255` grid), plus the corresponding `MotionRow` sub-tracks under `Colour effect` in `Motion editor` (`TweenProperty::Color`).
- **Why:** `Transform.color_transform`, classic/motion `ColorTransform` interpolation (`evaluate.rs`), and `.fla` colour-effect import are complete in `neoflash-core`, while `properties.rs` exposes only the `Opacity` slider (building on `R-011`).
- **Checked:** `panel-properties-movie-clip.png`, `motion-panels.png`, `panels/properties.rs`, `panels/motion_editor.rs`.
- **Proposal (optional):** `c::Select` style picker above a conditional 1-row (`Brightness` / `Alpha`), 2-control (`Tint`), or 4×2 `c::Field` (`Advanced`) sub-form matching `SectionHeader("Color effect")`.
- **Answer (14 November 2026):** ratified as built: the Properties rows of R-012 and the Motion editor `Colour effect` group with `Alpha` and one combined `Tint / Colour` track. Separate per-style sub-tracks are not required.

### R-028 · Authoring Strings localization panel (XLIFF) and Text String ID binding
- **Status:** open
- **Requested by / for:** implementation track · Group A (`mx.lang.Locale` authoring UI)
- **Where:** `Window ▸ Strings` (new utility panel) and `crates/neoflash-editor/src/panels/properties.rs` (`TextBox` inspector)
- **Need:** (1) NF2 layout for a `Strings` panel (`Active language` and `Default language` selects, Add/Remove language dialog, `ID | Language…` table, and Import/Export XLIFF 1.0 actions). (2) A `String ID` field row in `Properties` for `Dynamic` / `Static` `TextBox` elements.
- **Why:** the AS2/AS3 `mx.lang.Locale` runtime parser and XLIFF 1.0 loader already work in `neoflash-script`, and `Project.resources` can bundle `.xml`/`.xliff` assets, but there is no NF2 panel or `TextBox` inspector slot to author string tables visually.
- **Checked:** `panels-menus.txt` (§8 `Window`), `panels/planned_*.rs`, `panel-properties-text` outlines — no `Strings` panel preview exists yet.
- **Proposal (optional):** utility panel using `c::Select`, `c::Search`, `c::TableRow`, and an `IconButton` footer (`+`, `Trash`, `Import`, `Export`).
- **Triage (14 November 2026):** not implemented; still needed. Scheduled after Beta 1; its control stays disabled or absent until then (R-088).

### R-029 · Complete TextBox Properties inspector (text kind, line mode, character & paragraph metrics)
- **Status:** resolved
- **Requested by / for:** implementation track · PR-07 (Group A `TextBox` model-to-UI parity)
- **Where:** `crates/neoflash-editor/src/panels/properties.rs` (`TextBox` selection inspector)
- **Need:** NF2 section/row composition for the remaining `TextBox` / `TextFormat` properties: text kind (`Static` / `Dynamic` / `Input`), line mode (`Single line` / `Multiline` / `Multiline no wrap` / `Password`), toggles (`Selectable`, `Show border`, `Auto-size`, `Auto kern`), fields (`Max chars`, `Variable`, `Letter spacing`, `Line spacing`, `Left margin`, `Right margin`, `Indent`, `URL`, `Target`).
- **Why:** runtime `TextField` / `TextFormat` and legacy `.fla` text import already decode and execute these attributes, whereas `properties.rs` currently exposes only `Content`, `Font`, `Size`, `Style` (B/I), `Color`, and `Align`.
- **Checked:** `panels/properties.rs`, `panels/planned_*.rs`, `docs/NF2-FUNCTIONAL-SPEC.md` PR-07.
- **Proposal (optional):** `Type` + `Behavior` rows at the top of `Character`, `Letter spacing` + `Auto kern` under `Character`, `Margins` / `Indent` / `Line spacing` 2×2 `c::Field` grid under `Paragraph`, and collapsible `Options` (`URL`, `Target`, `Max chars`).
- **Answer (14 November 2026):** ratified as built (text inspector delivered under the owner's CS5 text instruction): header, Character, Advanced character, Paragraph, Container and flow, Options.

### R-030 · Extended per-filter parameter sub-forms and presets in Panel / Filters
- **Status:** resolved
- **Requested by / for:** implementation track · PR-05 (`panels/filters.rs`)
- **Where:** `crates/neoflash-editor/src/panels/filters.rs` (`Filters` section parameter area)
- **Need:** locked NF2 sub-form compositions for non-Blur filter parameters: colour swatch wells (`Drop shadow`, `Glow`, `Bevel` highlight/shadow), `Angle` (`°`) & `Distance` (`px`) row, boolean checkboxes (`Inner`, `Knockout`, `Hide object`), 4-field `Adjust color` (`Brightness`, `Contrast`, `Saturation`, `Hue`), 15-stop gradient bar for `Gradient glow` / `Gradient bevel`, and a `Presets` menu button.
- **Why:** `PanelId::Filters` (`Window ▸ Filters`) is now live with all 7 Flash filter types (`Drop shadow`, `Blur`, `Glow`, `Bevel`, `Gradient glow`, `Gradient bevel`, `Adjust color`) mapped into the locked 2×2 parameter grid from `panel-properties-movie-clip.png`; exposing the remaining per-filter controls requires approved NF2 rows beyond those 4 slots.
- **Checked:** `panel-properties-movie-clip.png`, `panels/planned_panels.rs` (`properties_filters`), `panels/filters.rs`.
- **Proposal (optional):** adaptive 2-column `c::Field` / `c::ColorSwatch` / `c::Checkbox` rows per selected `FilterSpec` variant inside `SectionHeader("Filters")`.
- **Answer (14 November 2026):** ratified as built: per-filter rows, Adjust color, gradient filters with `GradientBar` and the presets menu, all from existing components.

### R-031 · Dynamic focal-point handle and anisotropic radii on Gradient Transform canvas overlay
- **Status:** resolved
- **Requested by / for:** implementation track · TO-04 (`GradientTransform` tool)
- **Where:** `neoflash_ui::components::canvas::paint_gradient_transform` (`crates/neoflash-ui/src/components/canvas.rs`) and `crates/neoflash-editor/src/stage.rs`
- **Need:** extend `paint_gradient_transform` (or add `paint_radial_gradient_transform`) to accept `focal_point_ratio: Option<f32>` (`-1.0..=1.0`, omitted for linear gradients) and separate `(radius_x, radius_y)` ellipse parameters instead of the hardcoded decorative focal marker at `Vec2::new(radius * 0.35, 0.0)`.
- **Why:** `GradientFill.focal_point` (`-1.0..=1.0`), `GradientMatrix` (`scale_x`, `scale_y`, `rotation`), and HTML5 two-circle `createRadialGradient(fx, fy, 0, 0, 0, r)` already work end-to-end, but `crates/neoflash-ui/` is design-locked so the stage overlay cannot move the focal triangle handle dynamically until `neoflash-ui` exposes the parameter.
- **Checked:** `crates/neoflash-ui/src/components/canvas.rs`, `canvas-editing-chrome.png`, `crates/neoflash-editor/src/stage.rs`.
- **Proposal (optional):** `paint_gradient_transform_with_focal(painter, p, center, rx, ry, angle_rad, focal_point: Option<f32>)`.
- **Answer (14 November 2026):** ratified as built: the editor's Gradient Transform overlay (centre, width, radius, rotate, focal) is the approved behaviour. `neoflash_ui::paint_gradient_transform` remains only as the Help illustration.

### R-032 · Publish size scale with weight breakdown in Publish settings
- **Status:** resolved — shared `WeightBar`, `weight_legend`, `weight_totals` and `InlineMessage` are in `neoflash-ui` (`0113b61`)
- **Requested by / for:** implementation track · DL-03 (Publish settings, HTML5 target)
- **Where:** `crates/neoflash-editor/src/panels/planned_dialogs.rs` (`publish_settings`, `Runtime` group and footer `Estimated size`)
- **Need:** (1) a four-stop size scale in the HTML5 `Runtime` group: `Full` · `Balanced` · `Compact` · `Shared runtime`, with a selected stop, a `Custom` state when an individual option differs, and a runtime URL field shown only for `Shared runtime`. (2) a stacked weight bar under it with segments `WebAssembly`, `Runtime scripts`, `Project scripts`, `Content`, `Resources`, `Fonts`, `Page`, two totals (`on disk` and `transfer, gzip`), an optional budget line (for example 150 KB) and a computing state while the estimate runs. (3) a short trade-off line per stop (for example "Needs HTTP(S) hosting", or "Left out: AIR desktop APIs; …") and a warning style when a left-out family could matter.
- **Why:** `neoflash_export::estimate_publish_sizes` returns each level's files, bytes, gzip bytes, per-part breakdown, trade-offs and left-out modules, and `export_project_with_options` publishes any level. The current dialog has only a static `WASM: optimised (−O3)` select and an `Estimated size` footer string, so the user cannot see or choose the trade-off.
- **Checked:** `panels/planned_dialogs.rs › publish_settings`, `publish-misc-dialogs.png`, docs/decisions/0038-publish-size-levels.md.
- **Proposal (optional):** replace the `WASM: optimised (−O3)` select with an NF2 segmented control, so the footer's `Estimated size` mirrors the selected stop.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Codex batch” (Dark `124:18100`, Light `132:19052`), column R-032.
  Runtime group: NF2 Segmented control `Full · Balanced · Compact · Shared runtime` replaces the `WASM` select; `Scale`
  moves to the Loop/Autoplay row. Under it: one trade-off line (info icon + Small secondary text), a Warning badge
  `Left out` + family list when Compact omits families, a stacked weight bar (8 pt, 2 pt gaps, radius sm; WebAssembly
  accent/default, Runtime scripts syntax/keyword, Project scripts syntax/function, Content layer/green, Resources
  warning/default, Fonts syntax/type, Page text/tertiary) with a wrapped legend (swatch, Small label, Mono value in
  on-disk bytes) and totals `On disk · Transfer (gzip) · Files`. Per-part gzip is not shown; no budget marker.
  States: Computing = indeterminate Progress `Estimating <level>…`, totals `—`; Failed = error line + Ghost `Retry`;
  Shared runtime = `Runtime URL` field with an error line under it, Publish/OK disabled while invalid, Ghost
  `Export runtime folder…`; Custom = no segment selected + Neutral badge `Custom` + Ghost `Reset to <nearest>`.
  Footer text mirrors the level (`Compact · 2.47 MB · 864 KB gzip · 7 files`, `Estimating…`, `Size unknown`).
  Changing the level cancels and restarts the estimate; Publish uses the draft, OK saves defaults, Cancel discards;
  Test Movie stays Full. New shared pieces for `neoflash-ui` (T-028): weight bar + legend, inline message line.

## Resolved requests

### R-006 · Paste motion special dialog
- **Status:** resolved
- **Requested by / for:** implementation track · MN-02 frame menu (Copy / Paste motion)
- **Where:** frame menu ▸ Paste motion special… (`panels/timeline.rs › frame_context_menu`, disabled)
- **Need:** a dialog choosing which properties to paste (X/Y, scale, rotation and skew, colour, filters, blend,
  override target scale / rotation, ease) with OK / Cancel.
- **Why:** Copy motion and Paste motion work; the "special" variant has no dialog in the design.
- **Checked:** reference §8 (Frame menu), `panels-menus.txt`, `planned_dialogs.rs` — no Paste motion special dialog.
- **Proposal (optional):** `NF2/Dialog` with a column of `NF2/Checkbox` rows like the other planned dialogs.
- **Answer:** Figma node `118:830` (Dark) / `118:987` (Light), shelf "Timeline & canvas answers". It is an `NF2/Dialog`
  440 pt wide, built from `NF2/Dialog Header` "Paste motion special". Body (24 pt side padding, 12 pt gap): overline
  PROPERTIES, then two columns of `NF2/Checkbox` (10 pt row gap). Left column: X position, Horizontal scale, Rotation
  and skew, Filters, Ease. Right column: Y position, Vertical scale, Colour, Blend mode. All are checked by default,
  and the dialog keeps the last choice for the session. Then overline OPTIONS with two unchecked boxes: Override
  target scale properties, Override target rotation and skew properties. With an override on, the target keeps its
  own scale / rotation and the copied change is added on top. Footer: Ghost "Select none" on the left, Secondary
  Cancel, Primary **Paste**. Enter = Paste, Esc = Cancel, and Paste is disabled while no property is checked. Open it
  from the Frame menu and from Edit ▸ Timeline ▸ Paste motion special…. It is composed only of existing components,
  so `neoflash-ui` needs nothing new.

### R-007 · Orient / Snap rows in the classic Tween section
- **Status:** resolved
- **Requested by / for:** implementation track · TL-01, PR-10 (WIRING-PLAN §7.4 row 5)
- **Where:** `panels/properties.rs` frame Tween section for classic tweens on a guided layer
- **Need:** rows for Orient to path and Snap (to motion guide), as Flash's classic tween properties show them.
- **Why:** `Keyframe.orient_to_path` and `Editor::set_orient_to_path` work, but the classic Tween section has no slot.
- **Checked:** `panel-properties-frame` reference and the Motion tween section, which has these rows.
- **Proposal (optional):** reuse the Motion tween section's Orient checkbox row.
- **Answer:** Figma node `118:913` (Dark) / `118:1067` (Light). This is the classic-tween form of the frame Tween section. After
  the Easing select comes a row with `NF2/Stepper Field` "Rotate" (count, "0 ×") and the `NF2/Select` "Direction:
  Auto / CW / CCW / None", each set to Fill, the same pair as the Motion tween ROTATION row. Then one `NF2/Checkbox`
  per row: **Orient to path**, **Snap to motion guide**, Sync graphic symbols, Scale. Labels are identical to the
  Motion tween panel. Orient and Snap are enabled only when the layer has `motion_guide`. Otherwise they use the
  standard disabled state with the tooltip "Needs a motion guide layer". Controls whose model field does not exist
  yet keep "Not available yet".

### R-008 · Bézier handles for motion path editing
- **Status:** resolved
- **Requested by / for:** implementation track · TL-05 (WIRING-PLAN §7.4 row 9)
- **Where:** stage motion path overlay (`NF2/Motion Path`)
- **Need:** a curve-handle style (tangent line + handle dot, hover/drag states) to bend the path between ◆ keys.
- **Why:** paths are edited only at their ◆ points today.
- **Checked:** R-005 answer (◆ handles only), `canvas.rs`.
- **Answer:** New `NF2/Motion Path Handle` (Figma component set `116:821`, States Default / Hover / Drag;
  `neoflash_ui::components::canvas::{paint_motion_handle, motion_handle_hit, MotionHandleState}`). A 1 pt
  `color/guide` tangent line runs from the ◆ to the handle. The handle is a 7 pt `color/guide` disc with a 1 pt
  `bg/canvas` outline. Hover adds a 13 pt ring; Drag fills `color/guide-selected`. Hit radius is 7 pt and the cursor is
  `arrow-reshape-curve`. Show both handles of the selected ◆ and the handle of each neighbour that faces it, and paint
  handles before `paint_motion_key`. Drag keeps the two handles mirrored (smooth), ⌥-drag breaks the tangent
  (corner), and ⌥-click on a ◆ toggles corner / smooth. A segment without handles stays straight, as in R-005.
  Frame dots follow the curve (sample `117:892`). The data model is an engine decision; WIRING-PLAN §7.4 row 9 plans
  `Keyframe.motion_path` with arc-length sampling in `sample_motion`.

### R-009 · Shape hint markers
- **Status:** resolved
- **Requested by / for:** implementation track · TL-04 (WIRING-PLAN §7.4 row 10)
- **Where:** stage overlay on shape-tween keyframes; View ▸ Show shape hints, Modify ▸ Shape ▸ Add shape hint
- **Need:** the lettered shape-hint marker (a–z) with unplaced / start (yellow) / end (green) states.
- **Why:** shape hints pin the morph correspondence; there is no marker component.
- **Checked:** design system reference, `canvas.rs`.
- **Answer:** New `NF2/Shape Hint` (Figma component set `116:807`, property `Letter`, States Unplaced / Start / End;
  `neoflash_ui::components::canvas::{paint_shape_hint, shape_hint_hit, ShapeHintState, SHAPE_HINT_RADIUS}`). It is a
  16 pt disc with a 1 pt outline and a letter a–z in Inter Semi Bold 10. Unplaced = `danger/default` (red),
  Start = `warning/default` (yellow, start keyframe, matched), End = `success/default` (green, end keyframe, matched).
  The letter and outline use `text/on-accent`. Colours stay on the Dark token mode in both themes, because they sit on
  artwork. Hit radius is 8 pt. Drag places a hint; dragging it off the stage removes it. Letters follow creation
  order, with at most 26 hints. Hints show only on the shape-tween keyframes of the current layer while View ▸ Show
  shape hints (⌥⌘H) is on. Add with Modify ▸ Shape ▸ Add shape hint (⇧⌘H); Remove all hints is in the same submenu.
  See sample `117:863`.

### R-010 · Sound span painter with real waveform peaks
- **Status:** resolved
- **Requested by / for:** implementation track · TL-07, TL-13 (WIRING-PLAN §7.4 row 13)
- **Where:** `neoflash_ui::components::timeline::paint_span(SpanType::Sound)`
- **Need:** a variant that takes decoded peak values instead of the decorative waveform.
- **Why:** Sound spans should show the actual sound.
- **Checked:** `timeline.rs` span painter, `timeline-states-legend.png`.
- **Answer:** New `neoflash_ui::components::timeline::paint_sound_peaks(painter, ctx, rect, channels)` (Figma section `117:930`).
  Paint it over the Sound span from `paint_span`. Each channel is a slice of per-point `(min, max)` in −1…1. One
  mirrored 1 pt `success/default` column is drawn per screen point, with height = peak × (lane height / 2 − 2). Stereo
  uses two lanes (L top, R bottom) 1 pt apart. An empty `channels` (not decoded yet) draws a flat 1 pt centre line
  at 50 %. Compute peaks off the UI thread, cache them per resource and zoom, and never decode while scrubbing. The
  decorative waveform in `paint_span` remains only for the gallery and the timeline legend.

### R-005 · Motion path on the stage
- **Status:** resolved
- **Requested by / for:** implementation track · TL-05 Motion tween, PR-10
- **Where:** `crates/neoflash-editor/src/stage.rs` overlay for the selected motion-tweened instance
- **Need:** an NF2 painter for a motion tween path: polyline through the per-frame positions with frame dots, ◆ markers at property keyframes, selected/hover states, and a drag handle style for editing path points.
- **Why:** motion tweens work (independent tracks, ◆ keys) but the path is invisible on the stage; drawing it with hand-styled egui strokes is not allowed.
- **Checked:** design system reference §5 (Timeline) and §9 (Stage overlays), `exports/interface/*/png/editor-main.png`; no motion-path component in `neoflash-ui`.
- **Proposal (optional):** reuse `color/guide` for the line and the `TL Marker` ◆ glyph at keyframes.
- **Answer:** `neoflash_ui::components::canvas` gains `NF2/Motion Path`: `paint_motion_path` (1 pt `color/guide`
  polyline through the per-frame registration points, 1.5 pt `color/guide` dot per frame), `paint_motion_key` (the
  `TL Marker` ◆ glyph, 4.5 pt half-diagonal, `color/guide` fill with a 1 pt `bg/canvas` outline; Hover adds a
  `color/guide` ring 3 pt outside; Selected = dragging, fill `color/guide-selected`) and `motion_key_hit` (7 pt radius).
  The ◆ itself is the drag handle (Grab / Grabbing cursor); no separate handle style.


### R-034 · Paint Bucket gap closing and partial-stroke eraser controls
- **Status:** resolved
- **Requested by / for:** implementation track · TO-07 drawing follow-ups
- **Where:** `authoring_tools.rs::authoring_tool_options`, Tools options and Properties ▸ Tool.
- **Need:** approved gap choices (None/Small/Medium/Large), a partial-stroke eraser choice, scope/limitation text and their placement in the existing tool options.
- **Why:** tested engines are available, but the current Bucket area only describes closed shapes and Eraser lists Whole objects/fills/strokes. Adding entries or controls changes the locked composition. Masked partial erasing and combined fill/stroke effects are currently refused; touched curves are approximated.
- **Checked:** `panels-panel-tools-floating.txt`, `docs-panels-tools-components.txt`, `panels-brushes-pencil-panels.txt`, `panels-tools-flyout-groups.txt`, TO-07 and the existing options body. The v2.2 Brushes/Pencil work has its own scope.
- **Proposal (optional):** existing NF2 Select rows, retaining the current whole-object modes; the design track chooses labels, order and explanation.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Codex batch” (Dark `124:18100`, Light `132:19052`), column R-034.
  Properties ▸ Tool options (and the floating Tools panel options body; the narrow rail has none). Bucket: NF2
  Select `Gap size: …` with `Don’t close gaps` (default) / `Close small gaps` / `Close medium gaps` / `Close large
  gaps` and a tertiary note; tooltip states the rule and that bitmap flood fill is unsupported. Eraser: the Mode
  select gains `Cut strokes` after the three Whole modes; Size unchanged; per-mode tertiary note. Nothing is
  disabled up front: a refused gesture leaves artwork untouched and shows a Warning Toast with the reason (masked
  layer; fill and stroke changed together; guided tween needing new keys) and an optional mode-switch action.
  Uses existing components only.

### R-035 · Multiple open documents
- **Status:** resolved — shared `NF2/Document Tab` (`DocumentTab`) and `EmptyState` are in `neoflash-ui` (`0113b61`)
- **Requested by / for:** implementation track · editor workspace/document follow-ups
- **Where:** top bar, File/Window menus and `document_sessions.rs::DocumentSession`.
- **Need:** document switcher/tab placement, active/dirty/close states, overflow, and New/Open/Close/Quit transitions.
- **Why:** the existing title and Unsaved badge provide no document selection or per-document close control. The session state now preserves selection/caret identity, history and independent recovery, with tested safe Close/Quit cancellation. The switcher, active/dirty states and document commands still require approved composition before this becomes a user workflow.
- **Checked:** `interface-editor-main.txt`, `panels-menus.txt`, `shell.rs` and planned panel/dialog previews (no document-session preview).
- **Proposal (optional):** design track chooses a tab row or Window menu list; retain the existing unsaved prompt for each affected document.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Codex batch” (Dark `124:18100`, Light `132:19052`), column R-035.
  Document tabs in the top bar between the menus and the workspace selector; they replace `Project title` + Unsaved
  badge. New component `NF2/Document Tab` (`126:18291`; State Active/Inactive/Hover × Dirty): 32 pt, radius md,
  file icon, Body Strong label, 16 pt trailing slot — dot when dirty, × on hover and on the clean active tab; width
  96–220 pt, ending ellipsis, tooltip = full path; equal names add the folder in tertiary text. Overflow: the strip
  scrolls and a Ghost `⌄` Icon Button opens the document list (Menu Section `Open documents`, Checked = active,
  `— unsaved` suffix, Next ⌃⇥ / Previous ⌃⇧⇥, Close ⌘W, Close other documents, Close all ⌥⌘W); the same list is
  appended to Window. New/Open insert after the active tab; opening an open file activates it. Close/Close all/Quit
  visit dirty documents in tab order, activating each before the existing unsaved prompt; Cancel stops the sequence
  on that document; a failed save shows an Error toast and stops. Last document closed: the window stays with an
  Empty State `No document open` (Primary `New document`, Ghost `Open…`); document menus and Publish/Test Movie are
  disabled.
- **Owner directive addendum (5 November 2026, `T-068` / `R-050`):** Personal instruction from the project owner: open document tabs must be placed **below the main menu bar** in their own horizontal bar (`TopBottomPanel::top("document-tabs")`), not inline inside the 48 pt main menu bar row (`TopBottomPanel::top("menu")`). Implemented in the editor in `T-068`; `claude` must update the NF2 design system (Figma `NF2 / Editor — Main` and `R-035` shelf, outlines and docs) to match — see `R-050`.

### R-036 · Named workspace presets
- **Status:** resolved — shared inline message line (`InlineMessage`) is in `neoflash-ui` (`0113b61`)
- **Requested by / for:** implementation track · editor workspace follow-ups
- **Where:** top-bar workspace selector and `shell.rs::workspace_menu`.
- **Need:** Save/Rename/Delete menu order and labels, name-entry/overwrite/delete states, active user-preset label and reset semantics.
- **Why:** the current menu exposes built-in templates and Reset only. Complete preset state now preserves panel visibility, active tabs, sizes and floating/detached layout, with tested save/overwrite/rename/delete and old-layout migration. It still needs approved management controls and naming/confirmation states.
- **Checked:** `panels-menus.txt`, `interface-editor-main.txt`, Preferences General outline and planned dialog previews (no workspace naming dialog).
- **Proposal (optional):** existing NF2 Menu Item/Select/Dialog components after their composition is approved; built-in templates remain intact.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Codex batch” (Dark `124:18100`, Light `132:19052`), column R-036.
  The top-bar selector shows the active preset name. Menu: Menu Section `Built-in` (Classic, Animator, Designer,
  Developer, Essentials), Menu Section `My workspaces` (Checked = active), separator, `Save workspace…`, `Update
  “<name>”`, `Rename “<name>”…`, `Delete “<name>”…`, separator, `Reset “<name>”`. With a built-in active, Update /
  Rename / Delete are Disabled rows. Reset restores the active preset’s saved layout (built-in: shipped layout).
  Dialogs (440 pt, Dialog Header, `Name` field, Cancel + Primary): valid → `Save`; existing name → warning line and
  the primary becomes `Replace`; reserved/empty/too long/32 reached → error line, primary disabled; Rename never
  overwrites (error line, disabled). Delete: `Delete “<name>”?` with Danger `Delete`; the layout stays and the
  selector shows `Unsaved layout`. Applying, resetting or deleting never touches the document, Undo or drafts.
  New shared piece: inline message line (icon + Small text, warning/danger).

### R-037 · Stage-grid contrast and dense-spacing visibility
- **Status:** resolved — Dynamic / Static modes, Dynamic by default (owner decision, 5 November 2026).
- **Where:** Stage grid and the existing Rulers, guides & grid popover.
- **Behaviour:** Dynamic chooses thin light/dark lines and sufficient opacity against the displayed page background;
  each axis independently coarsens at small zoom. Static retains the chosen RGBA and fixed spacing, hiding only
  an axis whose spacing is below one screen point. Both keep the authored snapping step and timeline origin.
- **Control:** existing NF2 Select (`Dynamic` / `Static`) in the Grid section, with the manual colour field enabled
  only in Static. Save as default persists the mode and manual colour; missing mode loads as Dynamic.
- **Boundary:** no outline/halo or Difference blend. Automatic contrast is relative to the page, not each artwork
  pixel when Over objects is enabled. Existing colour editing, Show/Snap and Below/Over behaviour are retained.
- **References:** `docs-rulers-guides-grid.txt`, `panels-view-settings.txt`, ST-03 and `NF2-RULERS-GUIDES-GRID.md`.

### R-038 · NF2 v2.2 panel bodies and shared component APIs
- **Status:** answered
- **Requested by / for:** implementation track · v2.2 Tools, Commands, Brushes, Brush/Pencil properties and Customize tools
- **Where:** `panels/tools.rs`, future panel/dialog bodies, `authoring_tools.rs` canvas feedback.
- **Need:** approved bodies using `Tool Flyout Item` (icon/label/shortcut/active/width → response), `Brush Preset` (stroke/label/size/selected), eight `Brush Shape` variants, `Brush Cursor` (Idle/Resize/Eraser, centre/shape/size/value), sample strokes and Slider value variants. Expose the existing Tool Button corner-mark hit geometry alongside its painter. Specify unavailable/error states and tool catalogue mapping; current implementation has 19 tools versus the outline’s 30.
- **Why:** these specialised components and new planned bodies are absent. Existing flyouts use Menu Item; changing their type or arrangement is a design change. Brush currently has round screen-sized strokes and Size 1–128, while the reference says 1–200 and cursors follow zoom: clarify whether authored size or only the cursor changes. Pencil’s global Drawing preferences are not independent Straighten/Smooth/Ink modes. Commands describes `.nfsl` document scripts, but the existing command registry only dispatches menu/shortcut actions; its execution and source/action/error contract is undefined.
- **Checked:** v2.2 outlines `panels-tools-flyout-groups.txt`, `panels-brushes-pencil-panels.txt`, `panels-canvas-brush-pencil.txt`, `panels-commands-panel-dialog.txt`, `panels-dialog-customize-tools-panel.txt`; corresponding Dark/Light exports; current `neoflash-ui` components and `panels/planned_*.rs`.
- **Proposal (optional):** supply the approved bodies unchanged with response/state APIs, then bind existing tools and draft-only Customize Add/Remove/reorder/Restore/Cancel/OK behavior. Keep unsupported artistic/pattern brushes explicit. Trace bitmap stays under R-022; selection-box contrast stays under R-011.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Codex batch” (Dark `124:18100`, Light `132:19052`), column R-038.
  The exported v2.2 bodies (Tools flyout groups, Brushes & pencil, Canvas brush & pencil, Customize tools) are
  approved unchanged; the Commands panel is not shipped until a `.nfsl` execution contract exists. Decisions: only
  implemented tools appear on the rail, in flyouts and in Customize ▸ Available (no disabled state); Brush size
  1–200 px in document units, the Brush Cursor follows zoom (min 4 pt, above 400 pt crosshair + value chip),
  existing artwork unchanged; Pencil Straighten/Smooth/Ink is a per-tool mode (default Straighten) and Drawing
  preferences set its strength; only supported brush presets are listed; Customize edits a draft (Add › appends to
  the selected slot, ‹ Remove returns to Available, drag reorders, empty slots drop on OK, Restore default resets the
  draft, Cancel/Esc discards, OK saves a global preference outside workspace presets). APIs for T-028:
  `ToolFlyoutItem::new(icon,label).shortcut().active().width() → Response`, `BrushPreset::new(label,size).stroke()
  .selected() → Response`, `BrushShape::new(kind).selected() → Response`, `brush_cursor(painter, centre, shape,
  diameter, state, value)`, `brush_stroke_sample(...)`, `Slider::value(Field|Inline|None)`, `ToolButton::corner_hit
  (rect) → Rect` = bottom-right 12 × 12 pt of the 32 pt button.

### R-039 · Intra-layer object depth arrangement controls and default shortcut confirmation
- **Status:** resolved
- **Requested by / for:** implementation track (`gemini`) · MN-05 / T-041 (`Modify ▸ Arrange`: Bring to front, Bring forward, Send backward, Send to back)
- **Where:** `panels/align.rs` / `panels/properties.rs` / `panels/transform.rs`, stage object context menu (`stage.rs`), `authoring_modify.rs::arrange_menu`, and `commands.rs` (`ModifyArrangeFront`, `ModifyArrangeForward`, `ModifyArrangeBackward`, `ModifyArrangeBack`).
- **Need:** (1) Dedicated NF2 icon buttons or panel section for intra-layer object z-order / depth arrangement (`Bring to front`, `Bring forward`, `Send backward`, `Send to back`) in `Align`, `Transform`, or `Properties` when multiple objects sit on the same layer, plus four 16 px arrange icons and a stage object context-menu `Arrange ▸` submenu placement; and (2) design-track confirmation of the primary vs. secondary default keyboard shortcuts (`⇧⌘↑` / `⌘↑` / `⌘↓` / `⇧⌘↓` from Flash CS4 vs. `⇧⌘]` / `⌘]` / `⌘[` / `⇧⌘[` from modern macOS tools).
- **Why:** Engine and menu support (`Modify ▸ Arrange`, group-atomic depth stepping, boundary no-op disabling, held-frame keyframing, and both `⇧⌘↑`/`⌘↑`/`⌘↓`/`⇧⌘↓` + `⇧⌘]`/`⌘]`/`⌘[`/`⇧⌘[` chords in `commands.rs`) are implemented and tested, but there are no visible 1-click Arrange buttons in any docked panel (`Align`, `Transform`, or `Properties`), and the locked panel layouts and stage object context menu cannot be modified without design approval.
- **Checked:** `interface/design-system/docs/data/outline/panels-menus.txt`, `panels-panel-align-transform-info.txt`, `panels-properties-panel-all-variants.txt`, `docs/NF2-FUNCTIONAL-SPEC.md` §8 (`Modify ▸ Arrange`).
- **Proposal (optional):** Add a 4-button `Arrange` row (`IconButton` 24×24 with `bring-to-front`, `bring-forward`, `send-backward`, `send-to-back` icons) to the `Align` or `Transform` panel, add `Arrange ▸` to the stage object context menu, and keep `⇧⌘↑` / `⌘↑` / `⌘↓` / `⇧⌘↓` as primary menu labels with `⇧⌘]` / `⌘]` / `⌘[` / `⇧⌘[` as secondary chords.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — R-044 · Gemini R-039…R-042 …” (Dark `138:20571`, Light `141:21821`), column Gemini.
  `Modify ▸ Arrange` and the Stage object context menu `Arrange ▸` list Bring to front `⇧⌘↑`, Bring forward `⌘↑`,
  Send backward `⌘↓`, Send to back `⇧⌘↓` (the shortcuts shown); `⇧⌘]` / `⌘]` / `⌘[` / `⇧⌘[` stay as silent
  secondary chords. Items at the boundary are Disabled. Declined: no Arrange buttons or new icons in Align, Transform
  or Properties. Uses existing Menu Item states only.

### R-040 · Layer blend modes (AE / Animate CC style) in Layer Properties, Frame Properties and Timeline layer rows
- **Status:** resolved
- **Requested by / for:** implementation track (`gemini`) · T-036 (`LayerProperties.blend_mode`)
- **Where:** `panels/layer_properties.rs` (`Layer properties` modal dialog), `panels/properties.rs` (Frame / Layer context when no stage object is selected), and `panels/timeline.rs` (`LayerRow` header column).
- **Need:** Approved NF2 placement for `LayerProperties.blend_mode` (`Blending` select with all 14 Flash blend modes `Normal`..`Erase`): (1) a `Blending` row in the `Layer properties` modal dialog (`panels-dialog-layer-properties.txt`), (2) whether `Properties` (when inspecting a frame/layer with no stage selection) should also show the layer `Blending` select alongside `Window ▸ Filters`, and (3) an optional compact badge or mode indicator on `LayerRow` when a layer uses a non-`Normal` blend mode.
- **Why:** `LayerProperties.blend_mode` (format 8) and folder-inherited `layer_effective_blend_mode` are implemented in `neoflash-core` and wired today in the layer right-click menu (`Blending: <mode>` submenu), `Folder and mask…` dialog, and `Window ▸ Filters` (`Blending` select when no stage object is selected), while `panels/layer_properties.rs`, `panels/properties.rs`, and `LayerRow` are governed by the locked NF2 outlines.
- **Checked:** `interface/design-system/docs/data/outline/panels-dialog-layer-properties.txt`, `panels-properties-panel-all-variants.txt`, `interface-timeline-states-legend.txt`, `panels/layer_properties.rs`, `panels/filters.rs`.
- **Proposal (optional):** Add a `Blending` `c::Select` row to `Layer properties` below `Outline color` and a subtle pill/badge on `LayerRow` when `blend_mode != BlendMode::Normal`.
- **Answer:** approved 5 November 2026. (1) Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — R-044 · Gemini R-039…R-042 …” (Dark `138:20571`, Light `141:21821`): `Layer properties` gets a `Blending: <mode>` Select
  next to `Layer height` (inherited folder value reads `Blending: Inherited (<mode>)`). (2) `Properties` stays
  element-only — no layer Blending there. (3) Timeline row — chosen direction is Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Classic timeline + layer Mode & Solo” (Dark `143:22609`, Light `144:25676`): a 64 pt `Mode` cell between
  the layer name and the toggles (header “Mode”), `Normal` in text/tertiary, other modes in text/primary, hover =
  bg/hover; click opens a Menu with the 14 modes grouped Normal·Layer / Darken·Multiply / Lighten·Screen·Add /
  Overlay·Hard light / Difference·Subtract·Invert / Alpha·Erase (Checked = current), one Undo step. Guide, Motion
  guide and Sound rows have no Mode cell. The layer column grows from 280 to 372 pt together with Solo (R-045).
  The AE-style “indicators slot” in the alternative version is not adopted.
  Available in `neoflash-ui`: `timeline::LayerColumns { mode: ModeCell, solo: Option<bool> }` with
  `LayerRow::show_with` / `paint_at_with` (response `mode`, `mode_rect`, `solo`), `layers_header_with` (`clear_solo`),
  `paint_solo_toggle`, `BLEND_MODE_GROUPS`, `metrics::{LAYER_MODE, LAYER_COLUMN_MODE_SOLO}`; gallery section `timeline`.

### R-041 · AE-style Option-drag (Alt-drag) symbol replacement visual feedback, target highlight and cursor
- **Status:** resolved
- **Requested by / for:** implementation track (`gemini`) · PR-06 / T-037 (`swap_layer_or_selected_symbol` on `⌥`-drag from Library)
- **Where:** `graphic_import.rs::stage_library_drop`, `panels/timeline.rs` (`timeline_contents` layer row & span drop target), and `neoflash-ui` cursors/overlays.
- **Need:** Approved NF2 visual feedback when holding `⌥` (`Alt`) while dragging a symbol from `Library` over the Stage or over a Timeline layer row / frame span to replace its symbol: (1) target highlight style on the Stage instance / Timeline layer row (currently uses the 2 px accent selection stroke and `CursorIcon::Copy`), and (2) whether an inline floating chip/tooltip (e.g. `"Replace with <Symbol>"` or a dedicated swap cursor) should appear during `⌥`-drag.
- **Why:** `swap_layer_or_selected_symbol` (replacing the symbol on the selected instance or active/hovered layer across its keyframes in one Undo step while preserving transform, instance name, scripts, filters, and blend mode) is implemented and works on `⌥`-drop onto both Stage and Timeline, plus via `Library ▸ Swap symbol` when a layer is selected; any custom NF2 badge, ghost chip, or cursor requires design-track approval.
- **Checked:** `interface/design-system/docs/data/outline/panels-panel-library.txt`, `interface-timeline-states-legend.txt`, `docs/NF2-FUNCTIONAL-SPEC.md` PR-06.
- **Proposal (optional):** Keep the 2 px accent outline on the hovered Timeline layer row / Stage target and add a compact `NF2/Tooltip` chip `"Replace symbol: <target>"` next to the cursor while `⌥` is held.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — R-044 · Gemini R-039…R-042 …” (Dark `138:20571`, Light `141:21821`), column Gemini. While `⌥` is held over a valid target the
  target shows the existing `Selection Box` (Symbol) and the drag chip `NF2/Drag Ghost` reads `Replace “<old>” with
  “<new>”`; without `⌥` it reads `Place “<new>”`. Over a timeline layer row: selected row fill + 1 pt accent/default
  outline and `Replace on all keyframes of “<layer>”`. No new cursor. Release = one Undo step; Esc cancels.

### R-042 · Timeline-synchronized layer crop (`Sync layer to timeline`) and MovieClip/Graphic `First frame` ("Start from") controls
- **Status:** resolved
- **Requested by / for:** implementation track (`gemini`) · PR-07 / T-038 (`LayerProperties.sync_timeline` and instance `First frame`)
- **Where:** `authoring_symbols.rs::instance_playback_ui` (`Properties` symbol playback section), `panels/layer_properties.rs`, `layer_controls.rs`, and `panels/timeline_controls.rs` (`timeline_frame_view_menu` `⋯` dropdown).
- **Need:** Design review and UX confirmation after human testing for: (1) exposing `First frame` (`1..=frame_count`, Flash "Start from") in `Properties` for both `Graphic` and `MovieClip` instances (and whether `MovieClip` instances should show a dedicated `"Start from frame"` label or the shared `Playback` + `First frame` rows), (2) placement of the layer-level `Sync layer to timeline` (`LayerProperties.sync_timeline`) checkbox in the Timeline `⋯` dropdown, layer context menu, and `Layer properties` dialog, and (3) whether a synced layer whose early frames (`1..6`) are blank should display a distinct span marker/crop indicator on the timeline grid at the frame (`7`) where the symbol enters at its synchronized frame `7`.
- **Why:** Both mechanisms are implemented and ready for human UX testing (`First frame` in `instance_playback_ui` and `Sync layer to timeline` in the layer context menu, `Folder and mask…`, and Timeline `⋯` menu, backed by `LayerProperties.sync_timeline` in format 8), but the user flagged this workflow as needing human testing and NF2 design confirmation for its permanent controls and visual indicators.
- **Checked:** `interface/design-system/docs/data/outline/panels-properties-panel-all-variants.txt`, `panels-dialog-layer-properties.txt`, `interface-timeline-states-legend.txt`, `docs/NF2-FUNCTIONAL-SPEC.md` PR-07.
- **Proposal (optional):** Retain `First frame` (`1..=count`) in `Properties` for `Graphic` and `MovieClip`, keep `Sync layer to timeline` as a checked `MenuItem` in the layer context menu and Timeline `⋯` menu (plus a checkbox in `Layer properties`), and optionally show a small crop/sync tick on the leading keyframe of a synced layer span.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — R-044 · Gemini R-039…R-042 …” (Dark `138:20571`, Light `141:21821`), column Gemini. Graphic: keep the approved `Looping`
  section (First / Last steppers + thumbnail picker). Movie clip: a `Timeline` section (expanded) above `Display` with a
  `Start at frame` Stepper (1…frame count) and the tertiary note “Scripts that call gotoAndPlay take over after it
  starts.” `Layer properties`: Switch `Sync layer to timeline` under the Outline/Blending row with a tertiary
  explanation; the layer context menu and Timeline `⋯` keep the checked `Sync layer to timeline` item. No extra
  span marker on the grid.

### R-043 · Lottie JSON export modal dialog, Publish settings target and warning summary
- **Status:** answered
- **Requested by / for:** implementation track (`gemini`) · DL-03 / MN-01 / T-043 (`File ▸ Export ▸ Export Lottie…`, `Library ▸ Export symbol as Lottie…`)
- **Where:** `panels/menu.rs` (`File ▸ Export ▸`), `panels/library.rs` (symbol context menu & `Library options` `⋯`), `panels/publish_settings.rs` (`Publish settings` modal dialog), and a future `Export Lottie` modal dialog.
- **Need:** Approved NF2 design for: (1) whether `File ▸ Export ▸ Export Lottie…` (`⌥⇧⌘L`) and `Library ▸ Export symbol as Lottie…` should open a dedicated NF2 `Export Lottie` options dialog before the macOS save sheet (controls: `Include stage background`, `Pretty-print JSON`, `Target`: `Full document (all scenes)` vs. `Selected symbol`, plus an inline compatibility/warning summary when scripts, audio, video, or unsupported Flash blend modes/filters are skipped), and (2) whether `File ▸ Publish settings…` should include an optional `Lottie (.json)` output checkbox alongside the HTML5 publish bundle.
- **Why:** Full Bodymovin v5.7.14 Lottie JSON export (`crates/neoflash-export/src/lottie.rs`), CLI `--lottie <FILE.json> [--symbol <ID_OR_NAME>] [--pretty]`, and editor `File ▸ Export ▸ Export Lottie…` (`⌥⇧⌘L`) + `Library ▸ Export symbol as Lottie…` are implemented and write `.lottie.json` via the native save dialog with status-bar diagnostics (`LottieExportReport.warnings`), but `panels/publish_settings.rs` is a locked layout and any pre-export options modal or warning summary dialog requires an NF2 design specification.
- **Checked:** `interface/design-system/docs/data/outline/panels-menus.txt`, `panels-publish-misc-dialogs.txt`, `panels-dialog-preferences-publish.txt`, `panels-panel-library.txt`, `docs/NF2-FUNCTIONAL-SPEC.md` §10 (`DL-03`).
- **Proposal (optional):** Keep `File ▸ Export ▸ Export Lottie…` (`⌥⇧⌘L`) and `Library ▸ Export symbol as Lottie…` in their current menu spots and add a compact 440 pt NF2 `Export Lottie` modal (matching `Export image` / `Publish settings` dialog chrome) with `Include stage background` + `Pretty-print JSON` checkboxes and an inline warning list from `LottieExportReport.warnings`.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — Lottie export
  (R-043)” (Dark `134:19883`, Light `136:20439`); designed ahead with all planned options.
  (1) Both menu items (and the same item in the Library `⋯` menu for a selected symbol) open a 760 pt `Export Lottie`
  dialog in the Export image family before the save sheet: preview + caption (`<source> · scenes · frames · fps ·
  W × H`) and a Compatibility card (counts of exported / approximated / not exported, Ghost `Show details`) on the
  left; options on the right: Format segmented `JSON | dotLottie (.lottie)`; Source Select (`Main timeline · all
  scenes`, current scene, any symbol; Library entry preselects the symbol and turns Background off); Range Select
  `All frames | Frame range` + Frames field; W / H + link + scale Select; `Frame rate: Document (…)`; Layers checkboxes
  `Background colour layer`, `Hidden layers`, `Frame labels as markers`; Content Selects `Movie clips: Nested |
  First frame`, `Text: Shapes | Text layers`, `Images: Embed | Folder`, `Image format: Original | PNG | JPEG`; Output
  `Minify` Switch (= !pretty), `Precision` field 0–4, `Player: lottie-web | Mobile | Skottie` (changes only the
  notes), `Also write HTML preview page`. Footer: `~ size · layers · frames`, Cancel, Primary `Export Lottie` (icon),
  which opens the save sheet. Options that `LottieOptions` lacks today are listed in the Figma mapping table as
  “to add”; until a field exists its control is omitted, not disabled. Report dialog `Lottie export — N notes`:
  groups Missing / Approximated / Not exported, each row icon + message + location + Ghost `Show`; footer `Copy
  report`, `Close` — needs structured notes `{kind, location, message}`. After export: Success / Warning (`Show
  notes`) / Error (`Choose folder…`) toast; lines still go to Output. States: determinate Progress in the footer
  with Cancel for long exports; blocking errors as inline error lines with Export disabled; notes (still image,
  player-specific) as warning lines. (2) Yes: Publish settings gains target `Lottie animation (JSON)` (motion-path
  icon) with the same groups minus Source and Range; footer lists both outputs.

### R-044 · Shared toast host placement and lifetime
- **Status:** resolved — uses the existing `Toast` component; no new design-system piece needed
- **Requested by / for:** implementation track (`codex`) · ST-09 / W0.8; R-034 drawing refusal feedback
- **Where:** window chrome (`shell.rs`), existing `neoflash_ui::components::Toast`.
- **Need:** authoritative anchor and edge offsets, width/available-space behavior, stack direction/limit,
  overlap policy with docks/dialogs, dismissal timing, repeated-message handling and optional action placement.
- **Why:** R-034 specifies a Warning Toast when Cut strokes refuses a gesture, but the editor has no toast host.
  Its controls and atomic refusal are wired; reasons currently use status and Output. R-043 export feedback needs
  the same host. Implementers cannot invent a global overlay composition under the design lock.
- **Checked:** `docs-technical.txt` Toast shelf, design reference component table, ST-09 and WIRING-PLAN W0.8
  (placement/stacking/timing explicitly unspecified), `components/display.rs::Toast`, `shell.rs`.
- **Proposal (optional):** one shared host consuming the existing Toast component; retain messages in Output.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Answers — R-044 · Gemini R-039…R-042 …” (Dark `138:20571`, Light `141:21821`), column R-044. One host for the window: bottom-centre of
  the canvas viewport, 16 pt above its bottom edge (never over the timeline, docks or Properties); with the canvas
  hidden, bottom-centre of the window 16 pt above the status bar. Width hugs content, 320–480 pt, at most viewport
  − 32 pt. Stack newest at the bottom, 8 pt gap, max 3 (a 4th drops the oldest). Lifetime: Info / Success 4 s,
  Warning 6 s, Error until closed or its action is used; hover pauses. A repeated visible message restarts its timer
  and shows `×2`, `×3` instead of stacking. Toasts never take focus and have no shortcut; × always closes. While a
  modal dialog is open new toasts wait until it closes. Every toast is also written to Output. Uses the existing
  Toast component (action text right of the label, before ×).

### R-045 · Layer Solo toggle on the classic timeline
- **Status:** resolved
- **Requested by / for:** project owner · timeline layer display (with R-040 Mode cell); replaces the AE-style EXP-01…06 direction
- **Where:** `panels/timeline.rs` layer rows and header (`NF2/TL Layer`, `NF2/TL Layers Header`, `NF2/TL Toggle`).
- **Need:** a per-layer Solo switch next to visibility, without property rows, parenting or other AE additions.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Classic timeline + layer Mode & Solo” (Dark `143:22609`, Light `144:25676`). A 20 pt Solo cell right after the eye toggle (new `NF2/TL Toggle`
  kind Solo: 8 pt dot, off = 1.5 pt ring text/tertiary, on = accent/default fill); header shows the ring icon after
  the eye. Click toggles; several layers may be soloed; `⌥`-click solos only that layer. While any layer is soloed the
  stage renders only soloed layers (folders: soloing a folder solos its children) and the frame cells of other rows
  are drawn at 45 %. Solo is editor view state: it never changes Visibility, is not saved in the document, is not
  part of Undo and never affects publish/export. Tooltip “Solo — show only soloed layers (⌥-click: only this one)”.
  The AE-style alternative (filter chips, Shy, parenting column, property rows, work area, markers) in `138:20571`
  is kept for reference only and is not approved for implementation.
  Available in `neoflash-ui`: `timeline::LayerColumns { mode: ModeCell, solo: Option<bool> }` with
  `LayerRow::show_with` / `paint_at_with` (response `mode`, `mode_rect`, `solo`), `layers_header_with` (`clear_solo`),
  `paint_solo_toggle`, `BLEND_MODE_GROUPS`, `metrics::{LAYER_MODE, LAYER_COLUMN_MODE_SOLO}`; gallery section `timeline`.

### R-046 · Preferences ▸ Shortcuts: grouped list, search, Only assigned, recorder with Accept / Cancel and conflicts
- **Status:** resolved
- **Requested by / for:** project owner · DL-01 / W3.7 (`prefs_shortcuts`); replaces the flat table and category Select
- **Where:** `crates/neoflash-editor/src/panels/preferences.rs` (`prefs_shortcuts`), `commands.rs` (`CommandCategory`, `conflicts`).
- **Need:** a macOS-style shortcut editor: visible combinations, click to record, Accept or Cancel, conflict warning with a way to
  jump to the other command, warnings for duplicates, grouping, a filter for assigned commands and search by command name.
- **Answer:** approved 5 November 2026. Figma `BUz3pseopiuOg2Uiy3Fog7` › v2 · Panels › “Preferences ▸ Shortcuts — macOS-style
  recorder” (Dark `146:28332`, Light `147:28550`).
  Top: `Shortcut set` row unchanged (Select + Duplicate / Rename / Delete). Filter row: `NF2/Search` “Search commands” (Fill;
  matches command title and menu path), Switch `Only assigned` (off by default) and, when conflicts exist, a Warning Badge
  `N conflict(s)` — click toggles “show only conflicting commands”. The category Select is removed.
  List: one `NF2/Section Header` per `CommandCategory` in menu order, label `<Menu> · <assigned> of <total> assigned` (with a
  search: `<n> matches`; groups without matches are hidden); collapsed state is remembered per session. Rows 32 pt, indent
  28 pt: Body title (text/primary when assigned, text/secondary when not), optional conflict note (warning icon + Small
  warning text “Also on <command>”), shortcut cell 140 pt right-aligned: `NF2/Kbd` chips per key, several chords joined by
  tertiary “or”; unassigned = tertiary “—”, on hover accent “Add shortcut”. Selected row = bg/selected.
  Recorder: click the cell (or ↩ on a selected row) → row selected fill + recorder field (bg/field, 1 pt border/focus, radius 6,
  150 pt) showing “Press keys…” and a Ghost `Cancel`. Every key combination is captured except bare Esc (cancel) and bare ⌫
  (remove the shortcut). Captured chords show as chips; pressing again replaces them; buttons become Secondary `Cancel` +
  Primary `Accept`. If the chord is used by another command in the active set, a warning strip (warning/subtle fill) under the
  row reads “<chord> is already used by <menu path>. Accept keeps both — only the first in menu order runs.” with Ghost
  `Go to <menu path>`, which scrolls to that command, selects it and opens its recorder. Accept keeps both and both rows show
  “Also on …”; Cancel, Esc or a click elsewhere restores the previous chord. Row context menu: Add another shortcut, Remove
  shortcut, Reset to default. Empty result: tertiary “No commands match “<query>”. Clear the search or turn off Only
  assigned.” Footer and Reset command / Export as HTML… are unchanged; Save keeps conflicts (they are warnings, not errors).
  Shared pieces for `neoflash-ui`: shortcut row (title, note, chip cell) and shortcut recorder field.
  Available in `neoflash-ui`: `shortcuts::{ShortcutRow (new/chords/conflict/selected → row, cell), ShortcutRecorder
  (new/captured/conflict_with → accept, cancel, go_to), conflict_strip}` and `SHORTCUT_ROW / SHORTCUT_INDENT / SHORTCUT_CELL /
  SHORTCUT_RECORDER`; “▸” in menu paths renders through the NF2 Symbols fallback font. Gallery section `shortcuts`.

### R-047 · Compact TypeHeader for Brush and Pencil properties
- **Status:** resolved
- **Requested by / for:** implementation track · T-029 / R-038 Brush and Pencil properties
- **Where:** `crates/neoflash-editor/src/panels/brushes.rs::{brush_tool_contents, pencil_tool_contents}`;
  shared `crates/neoflash-ui/src/components/inspector.rs::TypeHeader`.
- **Need:** a shared variant matching the approved 36 pt header row and 36×36 pt icon tile, with a 20 pt tool
  icon and a 10 pt gap before the title/subtitle.
- **Why:** the locked `TypeHeader` always allocates a 48 pt row/tile and a 12 pt title gap; its API exposes only
  icon, title and subtitle. The editor uses it unchanged, so these two headers cannot match the approved outline.
- **Checked:** `interface/design-system/docs/data/outline/panels-brushes-pencil-panels.txt` Brush and Pencil
  properties rows; `exports/panels/{dark,light}/boards/png/brushes-pencil-panels.png`; `TypeHeader` implementation.
- **Proposal (optional):** add a compact `TypeHeader` variant/API with the approved geometry, preserving the
  existing 48 pt default for other properties panels. No editor-local replacement or locked-file changes made.
- **Triage (14 November 2026):** still needed; the compact variant is a design-track change in `neoflash-ui`.
- **Answer (14 November 2026):** `neoflash_ui::components::CompactTypeHeader` — 36 pt row and tile, 20 pt tool icon, 10 pt gap, same fields as `TypeHeader`. Brush and Pencil properties use it; every other properties panel keeps the 48 pt `TypeHeader`.

### R-048 · Explicit soft-alpha mode for timeline masks
- **Status:** resolved
- **Requested by / for:** implementation track · T-062 timeline and scripted masking
- **Where:** `panels/layer_properties.rs` (DL-16), layer context menu / `Folder and mask…`.
- **Need:** an approved way to select geometry masking versus soft alpha masking on a mask layer, including
  the default state, labels, explanatory text and placement in the existing layer controls.
- **Why:** legacy geometry masks ignore source opacity. Gradients and PNG alpha must use an explicit mode so
  opening old documents preserves their appearance. The shared engine can store and evaluate the mode;
  AS2/AS3 separately retain their existing target-plus-source `cacheAsBitmap` contract.
- **Checked:** `interface/design-system/docs/data/outline/panels-symbols-panels.txt` DL-16 Layer properties
  (Normal/Guide/Guided/Mask/Masked/Folder types, Outline and Layer height), `docs-timeline-layers.txt`, current
  `panels/layer_properties.rs`, and `layer_controls.rs`. None specifies a geometry/alpha selector.
- **Proposal (optional):** a design-owned Select or Radio state on Mask properties with Geometry as the legacy
  default and Alpha as the explicit alternative. No new editor-local control or locked visual changes made.
- **Answer (14 November 2026):** ratified as built: `Mask mode` Select (Geometry default, Alpha, Luminance) and `Invert mask` Switch in Layer properties, visible for mask layers. The duplicate raw form in the layer menu is removed by R-079.

### R-049 · Two timeline layer-row icons after `Mode` for AE-style Mask Channel (Alpha / Color-Luminance) and Mask Inversion
- **Status:** resolved
- **Requested by / for:** project owner & implementation track (`gemini`) · T-064 / T-062 follow-up
- **Where:** `crates/neoflash-ui/src/components/timeline.rs` (`LayerRow` / `LayerColumns` right after `ModeCell`), `crates/neoflash-editor/src/panels/timeline.rs`, `crates/neoflash-editor/src/panels/layer_properties.rs`.
- **Need:** **2 official NF2 16×16 icons** placed on the timeline layer row right after the `Mode` cell (when a layer is a `Mask` or linked to a mask), matching After Effects Track Matte / Mask inline toggles:
  1. **Mask channel icon (Alpha vs Color / Luminance, plus Geometry silhouette):** switches or indicates whether the mask evaluates **Alpha** (`α` / transparency channel), **Color / Luminance** (`Luma` — BT.709 luminance `0.2126 R + 0.7152 G + 0.0722 B × α`), or classic **Geometry** silhouette.
  2. **Mask Invert icon (`Inverted`):** toggles `mask_invert` (`1.0 - coverage` for Alpha/Luminance masks; exterior stage-bounds minus interior silhouette for Geometry masks), just like the `Inverted` checkbox/icon next to Track Matte in After Effects.
- **Why:** The project owner explicitly requested AE-style mask inversion (`mask_invert`) and Color/Luminance (`цвет и альфа`) mask modes with **2 icons from Claude** placed on the layer row right after `Mode` (authorizing temporary After Effects-style icons on the layer row after `Mode` in the editor until Claude delivers the 2 official NF2 icons).
- **Checked:** `Figma 143:22609` (Dark) / `144:25676` (Light) (`R-040` `Mode` cell + `R-045` `Solo` column at `LAYER_COLUMN_MODE_SOLO = 372`), `crates/neoflash-ui/src/icons.rs`, `crates/neoflash-ui/src/components/timeline.rs`.
- **Proposal (optional):** Add 2 vector icons (`Icon::MaskAlphaLuma` / `Icon::MaskLuma` and `Icon::MaskInvert`) to `neoflash-ui::icons` and reserve compact inline toggle slots right after `Mode` on mask rows (and matching controls in `Layer properties` / context menu). Until `R-049` lands in `neoflash-ui`, the editor paints temporary AE-style inline icons right after `Mode` in `panels/timeline.rs` without touching locked `neoflash-ui` files.
- **Answer (14 November 2026):** four 16 px masters with 12 px versions, in Figma and in `neoflash_ui::icons`: `i16::MASK_GEOMETRY` (solid disc — the silhouette), `i16::MASK_ALPHA` (ring, right half filled), `i16::MASK_LUMA` (small sun) for the channel slot, which shows the current mode and cycles on click, and `i16::MASK_INVERT` (solid rounded square with the disc knocked out) for the invert toggle, drawn Selected while inversion is on. Both slots stay right after `Mode` on mask rows, where the temporary glyphs are now. The editor replaces its temporary painted glyphs with these icons; the three-letter "Geo / Alpha / Luma" label next to them is dropped, the tooltip names the mode.

### R-050 · Move open document tabs strip (`R-035`) below the main menu bar in the NF2 design system (personal owner directive)
- **Status:** resolved — 5 November 2026 (`claude`, owner-approved): Figma `NF2 / Editor — Main` Dark `1:10114` / Light `59:50910` and the R-035 shelves (`126:18242` / `132:19270`) now show a 40 pt Document bar below the 48 pt menu bar (bg/app, 12 pt sides, border/subtle bottom line, tabs + ⌄ left-aligned); the project title + Unsaved badge are gone from the menu bar. Reference text updated; PNG/outline exports refresh with the next export-plugin run.
- **Requested by / for:** project owner (personal directive, recorded by `gemini` in `T-068`) · `claude` design system update for `R-035`
- **Where:** Figma `BUz3pseopiuOg2Uiy3Fog7` (`NF2 / Editor — Main` and `v2 · Panels` › `R-035`), `interface/design-system/docs/data/outline/interface-editor-main.txt`, `docs/DESIGN-SYSTEM.md`; editor implementation in `crates/neoflash-editor/src/{document_chrome,shell,dock_grid,app}.rs`.
- **Need:** Update the NF2 design system so the open document tabs strip (`NF2/Document Tab` + `⌄` `Open documents` button) sits in its own horizontal bar **directly below the 48 pt main menu bar** (`TopBottomPanel::top("document-tabs")`, 40 pt height, `bg/app` fill, 12 pt horizontal padding, 1 px `border/subtle` bottom divider) instead of inside the 48 pt main menu bar row between `Help` and the workspace selector.
- **Why:** Direct personal instruction from the project owner (5 November 2026: *"вкладки с открытыми документами должны быть ниже главного меню; поправь и отпишись чтобы клод поправил это в дизайн системе — это мое личное указание"*). Placing document tabs on the same row as the main menu (`File Edit View...`) crowded the top bar and separated the tab strip from the `⌄` overflow button; the editor has already been updated in `T-068` to render the document tab bar directly below the main menu bar using existing NF2 components and tokens.
- **Checked:** `docs/NF2-REQUESTS.md` R-035, `interface/design-system/docs/data/outline/interface-editor-main.txt`, `crates/neoflash-ui/src/components/headers.rs` (`DocumentTab`), `crates/neoflash-editor/src/document_chrome.rs`.

### R-051 · Comfortable and Compact / Classic Flash editor density profiles
- **Status:** resolved — owner decision 2026-11-07; implemented
- **Requested by / for:** project owner · T-101 / V-D01 (approved T-099 visual audit)
- **Where:** NF2 editor shell, main/document bars, dock headers, panels, Timeline and status chrome.
- **Need:** Two complete metric profiles with identical information architecture and behavior: the current readable
  `Comfortable` profile and a materially denser `Compact / Classic Flash` profile. Specify row/header heights, gaps,
  icon glyph sizes, click/focus rectangles, panel minimums, switching/persistence and representative Dark/Light
  full-editor references. Compact must reclaim Stage space without shrinking essential pointer targets blindly.
- **Why:** Actual 4K native screenshots show that individually reasonable bars and panels compound into excessive
  permanent chrome for a keyboard-first professional workflow. Existing Compact variants cover isolated components,
  not a coherent editor-wide profile.
- **Checked:** T-099 screenshots and §9; `interface-editor-main.txt`; current Dark/Light editor exports; R-047 and
  R-050 (narrow component-specific work, not an editor-wide density system).
- **Proposal (optional):** Keep 14–16 pt optical glyphs inside 24–28 pt hit/focus rectangles; allow smaller expert
  spacing only where keyboard access and non-overlapping targets remain explicit.
- **Partial answer (T-101, 2026-11-07, owner):** Type scale B for every profile (Title 12, Body 11, Small 10, new
  Caption 10, Mono 11/10; see DESIGN-SYSTEM.md). Timeline control sizes per profile: Comfortable 32 / Compact 28 /
  Classic Flash 24 pt; layer-height presets 28 / 22 / 16. Profile switching and editor-wide metrics remain open.
- **Answer (T-101, 2026-11-07, owner-approved):** Three runtime profiles Comfortable / Compact / Classic Flash with
  the metrics recorded in DESIGN-SYSTEM.md; behaviour and composition are identical. Switch in Preferences ▸ General
  ▸ Density (live preview, Cancel restores) and Window ▸ Density; a profile change selects its layer-row preset
  (28/22/16) and default layer-column width; default Comfortable.

### R-052 · Responsive Timeline controls, transport-sized Play and compact layer header
- **Status:** resolved
- **Requested by / for:** project owner · T-101 / V-D02; T-078
- **Where:** NF2 Timeline controls/header, transport row, layer header columns and frame-grid navigation.
- **Need:** Define control visibility priority and an explicit overflow state for narrower widths; size Play within
  the transport family while retaining selected/accent emphasis; provide a genuinely narrow adjustable layer-header
  composition and `Fit range` / `Fit content` commands. Supply normal, narrow and overflow references in both themes.
- **Why:** `target/t076-midnight-express-2/timeline-controls-clipped.png` proves Duration and frame/key/tween/Ease/
  Sound controls become visually unreachable at a normal desktop width while the large Play control dominates.
- **Checked:** T-078; T-099 §9; current Timeline outlines/exports; `midnight-express-3-{dark,light}.png` and
  `timeline-controls-clipped.png`.
- **Proposal (optional):** Keep transport and playhead navigation always visible; move low-frequency actions into a
  labelled overflow rather than clipping them.
- **Partial answer (T-101, 2026-11-07, owner):** Hide controls by priority (lowest first, rightmost on ties, then give
  back smaller items that fit) instead of clipping or hidden scrolling; never hide Add/Delete layer, transport, the
  frame number and the right-end More menu, whose "Hidden controls" section lists hidden items in bar order. Fit
  selection / Fit content join Frame view. Narrow 200 pt layer column hides Mode and shows a 20 pt `mixer` glyph for
  non-Normal blend modes. Transport-over-frame-1 alignment is kept only when the whole bar fits. Owner round 2:
  control sizes 32/28/24 per density profile (wired with R-051), layer-height presets 28/22/16 with `NF2/Caption`,
  no Auto height, square Play. Implemented (uncommitted, pending owner acceptance): priority fit + More menu with
  grouped hidden controls, square Primary SM Play, presets, Narrow glyph, Fit selection/content; tests pass.
- **Answer (14 November 2026):** delivered in `cc9f9b8` and accepted by the owner on 7 November 2026: priority hiding with the More menu, square Play, Fit selection / content, narrow layer header.

### R-053 · Collapsed, edge-docked and contextual Stage toolbar states
- **Status:** resolved — owner decision 2026-11-07; implemented
- **Requested by / for:** project owner · T-101 / V-D03
- **Where:** the floating Stage/canvas toolbar and its interaction with artwork, pasteboard and docks.
- **Need:** Approved collapsed, edge-docked and context-expanded states, including transition, persistence, keyboard
  access, drag position and collision/avoidance behavior. The expanded toolbar must not permanently cover artwork.
- **Why:** The existing toolbar is visually clear but occupies roughly 400 logical points and visibly overlays the
  drawing in the inspected native authoring screenshots.
- **Checked:** T-099 §9; `target/ui-shots/t090-post-move-dark.png`; current editor main exports and canvas chrome.
- **Proposal (optional):** A one-button collapsed state at a canvas edge, expanding in place only for the active tool.
- **Answer (T-101, 2026-11-07, owner-approved):** Floating, Collapsed (corner pill that expands in place on hover)
  and Edit bar (Flash-style strip above the Stage; the canvas shrinks). Floating states hide during canvas drags.
  View ▸ Stage toolbar and the toolbar's context menu switch states; the density profile picks the default
  (Comfortable/Compact → Collapsed, Classic Flash → Edit bar). Dragging the floating toolbar to other corners was
  not requested and is not implemented.

### R-054 · Inspector / Library priority layouts and fast focus expansion
- **Status:** resolved — owner decision 2026-11-07; implemented
- **Requested by / for:** project owner · T-101 / V-D04
- **Where:** right dock composition containing Properties and Library.
- **Need:** Define saved `Inspector priority` and `Library priority` layouts, a clearer splitter and fast keyboard/
  pointer focus-expand behavior while preserving the Tools–Stage–Properties/Library spatial model.
- **Why:** In several normal native screenshots Properties leaves Library as little more than a title and search row,
  although Library is a continuous production surface for animation work.
- **Checked:** T-099 §9; `midnight-express-3-{dark,light}.png`, `t027-compact-dark.png`, `t068-dark.png`; current
  Properties and Library panel outlines.
- **Proposal (optional):** A reversible focus action that expands the requested panel without changing document state.
- **Answer (T-101, 2026-11-07, owner-approved):** Inspector priority (Properties 68 % / Library 32 %, default) and
  Library priority (the reverse) for stacked side-dock groups; Window ▸ Inspector / Library priority (⌥⌘F3 / ⌥⌘L)
  and a double-click on the splitter switch them; the splitter grip is always visible. Layout only.

### R-055 · Compact Color state and narrower Preferences composition
- **Status:** resolved — owner decision 2026-11-07; implemented
- **Requested by / for:** project owner · T-101 / V-D05
- **Where:** Color panel and Preferences dialog shell/pages.
- **Need:** A compact persistent Color state (swatches/chip, hex and alpha with on-demand full picker) plus a narrower
  Preferences composition with reduced unused width and spacing while retaining current type legibility and controls.
- **Why:** The current Color panel is clear but consumes most of the right dock vertically; Preferences is readable
  but substantially wider and airier than its content requires.
- **Checked:** T-099 §9; `target/ui-shots/color-dark.png`; `target/ui-shots/t066-preferences-publish-dark.png`;
  current Color and Preferences outlines/exports.
- **Proposal (optional):** Treat the full SV/channels picker as an expanded state, not mandatory permanent chrome.
- **Answer (T-101, 2026-11-07, owner-approved):** Compact Color by default (toggle + hex · alpha on top, recent
  colours; the full picker opens below on demand and is remembered). Preferences 720 pt with a 160 pt category list
  and 120 pt labels; the Code editor syntax grid and font select were tightened so every page keeps one width.

### R-056 · Pixel-aligned optical icon masters for small UI sizes
- **Status:** resolved — 2026-11-07 (owner decision "1 pt on the grid"): optical masters on 12 / 16 / 20 grids in Figma
  and `exports/icons`, size-matched drawing in `neoflash_ui::icons`; rules in `docs/DESIGN-SYSTEM.md`. A 24 px grid is
  not needed (no 24 pt icon slot).
- **Requested by / for:** project owner · T-101 / V-D06
- **Where:** small Timeline, tool, layer-state and icon-only controls across NF2.
- **Need:** Define optical vector masters on 16/20/24 grids, integer placement and consistent small-size stroke rules;
  supply unscaled 1×/2× QA sheets and component guidance so one large SVG is not softly scaled into every slot.
- **Why:** Most large icons are crisp, but several small Timeline/tool glyphs have uneven optical weight. A wholesale
  retro-bitmap switch would lose Retina/scaling/accessibility benefits and is not requested.
- **Checked:** T-099 §9 and its eight native screenshots; current icon catalogue, Timeline legend and tool exports.
- **Proposal (optional):** Keep fixed optical glyph geometry inside the larger hit/focus rectangles from R-051.

### R-057 · Contrast, focus, accessible-name and keyboard-only acceptance matrix
- **Status:** answered
- **Requested by / for:** project owner · T-101 / V-D07; T-117
- **Where:** both themes, editor shell, Timeline, panels, dialogs, icon-only controls and drag-first interactions.
- **Need:** A measurable acceptance matrix for secondary/disabled text, dividers, selected and focus states, small
  Timeline marks, non-color state cues, accessible names/tooltips, Tab/Shift-Tab order, target sizes and non-drag
  alternatives. Provide representative Dark/Light references and testable component states.
- **Why:** The light theme is visibly weaker for secondary hierarchy, and a keyboard-first professional editor still
  needs complete native focus/accessibility behavior rather than relying on shortcuts alone.
- **Checked:** T-099 §9; Apple HIG Accessibility/Focus; WCAG 2.2; current Preferences, Timeline and editor exports;
  R-011/R-016 (narrower component concerns only).
- **Proposal (optional):** Preserve the useful status-bar shortcut hints and duplicate state with shape/icon/text when
  color is currently the main signal.
- **Answer (14 November 2026):** the matrix is in `docs/DESIGN-SYSTEM.md` › "Accessibility acceptance matrix": eighteen surfaces against keyboard operation, focus ring, accessible names and disabled reasons, each marked tested, implemented, partial or absent, with the Beta 1 acceptance bar and the order of repair. It is built from the code and tests, not from a screen-reader session; the repairs it lists are implementation work.

### R-058 · Denser two-tone raw-shape selection hatch
- **Status:** resolved — owner decision 2026-11-07; implemented in `neoflash-ui`
- **Requested by / for:** project owner · T-101 / V-D08 (explicit follow-up to T-099)
- **Where:** `NF2/Shape Selection` in `crates/neoflash-ui/src/components/canvas.rs`; raw/Merge fill and stroke
  selection overlay used by the Stage.
- **Need:** Reduce the repeat period/perpendicular gap between the two-tone 45° hatch bands used for selected raw
  shapes. Preserve the black/white theme-independent pair, current line weights, clipping to fills/strokes and holes,
  every supported selection path and its minimum contrast. Supply the exact new pitch plus unscaled 1×/2× samples
  over light, dark, mid-tone and saturated artwork.
- **Why:** The owner finds the current selection bands too widely spaced and wants a denser, more continuous indication
  of the selected shape without making the overlay heavier or theme-dependent.
- **Checked:** `docs/DESIGN-SYSTEM.md` (`NF2/Shape Selection`: current 8 pt repeat, 1.5 pt pair offset);
  `docs-canvas-editing-chrome.txt`; current canvas component/contrast test; T-030 acceptance and T-099 §9.
- **Proposal (optional):** Change the 8 pt repeat pitch, not the 1.5 pt white/black pair offset, unless unscaled design
  samples show that both values need coordinated optical adjustment. Extend the existing selection-hatch acceptance
  family after the design lands; do not reopen completed T-030.
- **Answer (T-101, 2026-11-07):** Owner chose a 4 pt repeat measured horizontally (≈ 2.83 pt perpendicular to the
  stripes) after reviewing 8/6/5/4 pt samples at 1×/2× over light, dark, mid-tone, saturated, gradient and thin-stroke
  artwork in both themes. Colours, 1 pt line weights and the 1.5 pt pair offset are unchanged.
  `SHAPE_SELECTION_PERIOD` is 4.0; the editor's bounded hatch phase follows it. Contrast, clipping/hole/stroke and
  cache tests pass; the design lock is re-pinned. Native 1×/2× Stage acceptance over real artwork remains pending.

### R-059 · Help ▸ Search functions entry point
- **Status:** resolved — owner decision 2026-11-08; implemented and synchronized to Figma/NF2
- **Requested by / for:** project owner · T-132 live authoring report
- **Where:** main `Help` menu in `crates/neoflash-editor/src/panels/menu.rs`; existing searchable command catalogue in
  `panels/preferences.rs::prefs_shortcuts` (`R-046`).
- **Need:** an approved `Search functions…` Help-menu row (label, order, shortcut and whether it opens a dedicated
  command palette or the existing searchable Shortcuts catalogue with its search field focused). The existing
  Timeline `Help` / `F1` row now opens that catalogue, and global `F1` does the same; the requested discoverable main
  Help entry cannot be added until its menu composition is approved.
- **Why:** the owner needs feature discovery by function name from Help, not only shortcut editing or prior knowledge
  of `F1`.
- **Checked:** `panels-menus.txt`, `interface-editor-main.txt`, `R-046`, current Help menu (`Open example`, `About
  NeoFlash`) and Timeline menu (`Help`, `F1`).
- **Proposal (optional):** first Help row `Search functions…` with `F1`, opening `PAGE_SHORTCUTS`, clearing the current
  filter only when explicitly requested and focusing `Search commands`; keep `Open example`, separator and About.
- **Answer (T-134, 2026-11-08):** Owner explicitly authorized implementation from the existing NF2 components without
  waiting for the design-track handoff. The proposal is adopted exactly: `Search functions…` is the first Help row,
  shows `F1`, clears prior filters and focuses the existing `Search commands` field. Global F1 and Timeline Help share
  the same path. T-135 synchronized the Dark/Light Menus boards and every v2.2 editor top bar, exported the outlines
  and reference data, regenerated the design reference, and re-pinned the design lock.
- **Follow-up answer (T-136, 2026-11-08):** Native use showed that routing discovery through the shortcut editor was
  not the approved modern-package interaction. The owner supplied the Figma menu-search reference and authorized the
  existing NF2 components: the Help row, global F1 and Timeline Help now open a focused popover with `Search`,
  `Menu Items`, fuzzy matching, menu paths, shortcuts, keyboard navigation and direct command execution. Preferences
  ▸ Shortcuts remains exclusively for editing bindings; the locked menu row itself is unchanged.

### R-060 · Bitmap Trace and object actions in Stage / Library context menus
- **Status:** resolved
- **Requested by / for:** project owner · T-132 live authoring report
- **Where:** Stage-object context menu (`stage.rs::stage_object_commands`) and image-resource context menu
  (`resources.rs`); existing Trace dialog/controller in `bitmap_trace.rs` and `R-022`.
- **Need:** approved rows, grouping, labels and states for contextual bitmap operations, at minimum `Trace bitmap…`
  on a selected Stage bitmap and on an image in `Library ▸ Resource files`. Confirm whether other common rows
  (`Bitmap properties…`, `Break apart`, `Duplicate`, `Clear`) join the Stage menu and where they sit relative to the
  locked symbol rows. For a Library resource with no placement, confirm that Trace creates a new editable Graphic
  symbol while leaving the source bitmap resource unchanged.
- **Why:** the Trace engine and dialog work from `Modify ▸ Bitmap`, but the owner expects the object-local command on
  right-click, especially directly in the Library list. Adding rows independently would change locked menu
  composition.
- **Checked:** `panels-menus.txt` Stage-object outline, `panels-dialog-trace-bitmap.txt`, `R-022`, current Stage and
  resource context menus, `bitmap_trace.rs::{can_trace_bitmap,open_trace_bitmap,commit_bitmap_trace}`.
- **Proposal (optional):** Stage bitmap group: `Trace bitmap…`, `Bitmap properties…`, `Break apart`; resource image
  group: `Trace bitmap…`, `Bitmap properties…`. Direct-resource Trace creates one new Graphic symbol beside the
  resource, selects it in Library and commits one Undo without placing or mutating Stage artwork.
- **Answer (14 November 2026):** ratified as built: `Trace bitmap…` and `Bitmap properties…` in the Stage, Library and resource menus (row order in R-067).

### R-061 · Default Eraser “cut portions” mode label and description
- **Status:** answered
- **Requested by / for:** project owner · T-132 live authoring report
- **Where:** existing Eraser mode Select and helper copy in `authoring_tools.rs`; `R-034` currently specifies
  `Cut strokes` / “fills stay intact”.
- **Need:** an approved replacement label and helper text for the now-primary partial eraser behavior, which cuts the
  swept disk through raw Merge fills and strokes. Whole objects, whole fills and whole strokes remain explicit
  optional modes. Confirm whether the existing eraser icon remains valid.
- **Why:** keeping the old `Cut strokes` wording would falsely describe the implemented default and conceal fill
  cutting; changing locked labels without the design track is forbidden.
- **Checked:** `R-034`, Eraser Tool options outline/export and current `EraserMode` menu/help copy.
- **Proposal (optional):** first/default row `Erase portions`; helper `Cut through Merge fills and strokes along the
  eraser path. Grouped and Object Drawing artwork stays whole.` Keep the three existing Whole modes below it.
- **Answer (14 November 2026):** the default mode is labelled `Erase normal`, the classic Flash name, and keeps the existing eraser icon. Helper text: "Cuts through fills and strokes along the eraser path. Grouped and Object Drawing artwork stays whole." The old "Cut touched strokes · keep fills" helper is removed. The three Whole modes follow it unchanged.

### R-062 · Pen path completion hint after Escape behavior repair
- **Status:** answered
- **Requested by / for:** project owner · T-132 live authoring report
- **Where:** Pen drafting action/hint in the Stage toolbar and status help; current copy describes `Esc` as Cancel.
- **Need:** approved hint copy for the classic Pen lifecycle: click the first anchor to close, `Esc` finishes the
  current open path and leaves Pen active for a new path, Command-click finishes open, and choosing Pen again also
  finishes. A truly short/invalid draft may still be cancelled.
- **Why:** the repaired behavior prevents Escape from deleting a valid contour, but the locked hint must not continue
  promising `Cancel · Esc`.
- **Checked:** `editor-editing-symbol-in-place` / Stage toolbar references, current Pen hint and vector gesture tests.
- **Proposal (optional):** primary hint `Finish path · Esc` with secondary tooltip listing close-first-anchor and
  Command-click; retain a separate explicit Cancel action if the design needs one.
- **Answer (14 November 2026):** while a Pen path is open the bar shows `Finish` (Primary, shortcut chip `Esc`), `Close path` (Secondary) and `Discard` (Ghost, no shortcut), which replaces `Cancel · Esc` and is the only action that drops the draft. Tooltip of `Finish`: "Finish the open path. Click the first anchor to close it". Enter keeps working as a second key for Finish without a chip.

### R-063 · Affine Edit-in-Place grid, guides, rulers and Brush cursor
- **Status:** answered
- **Requested by / for:** implementation boundary · T-133 affine in-context symbol editing
- **Where:** locked `NF2/Stage Grid`, `NF2/Guide`, `NF2/Stage Ruler` and `NF2/Brush Cursor`; editor mapping in
  `stage_view.rs` and `authoring_tools.rs`.
- **Need:** define how local authoring axes are shown when an edited symbol instance is rotated to an arbitrary angle,
  skewed, reflected or non-uniformly scaled. The current locked Guide and Ruler components express only screen-
  horizontal/vertical lines and a positive one-dimensional scale, while the Brush cursor is circular. Specify whether
  guides/grid follow the oblique local axes or remain screen-aligned with projected coordinates; how reflected ruler
  labels run; guide hit/cursor states; and whether the Brush cursor becomes the transformed ellipse matching the
  committed local brush footprint.
- **Why:** T-133 keeps all document mutations affine-exact. Axis-preserving and quarter-turn mappings can reuse the
  existing Guide/Grid components (including swapped axes), but the locked Ruler accepts only a positive scalar: local
  labels are therefore used only when both mapped axes increase screen-right/down, while reversed/reflected and
  quarter-turn directions fall back to the screen ruler. Drawing ordinary horizontal chrome for an oblique local axis
  or a circle for an elliptical brush would misrepresent the result. Until this state is approved, arbitrary-oblique
  local grid/guide paint and snap are withheld and artwork tools remain functional.
- **Checked:** `editor-editing-symbol-in-place`, current Stage grid/guide/ruler exports and component APIs,
  `docs/NF2-RULERS-GUIDES-GRID.md`, T-133 affine mapping and screen-metric gesture tests.
- **Proposal (optional):** add context-axis variants that retain existing colors, weights and selected/locked states:
  two oblique ruler axes anchored at the instance registration point, oblique full-canvas guides/grid, and an affine
  outline Brush cursor with the existing size label and focus/hit target. Keep screen-space click tolerances unchanged.
- **Answer (14 November 2026):** for Beta 1 the current fallback is the approved behaviour: the local ruler only when both local axes advance in the positive screen direction, otherwise the screen ruler; grid and guides exact for axis-preserving and quarter-turn placements and withheld for oblique or reflected ones. No new chrome is drawn for the oblique case in this release.

### R-064 · Compact Document and Window menu grouping
- **Status:** resolved — owner decision 2026-11-08; implemented and synchronized to Figma/NF2
- **Requested by / for:** project owner · T-134 live authoring repair
- **Where:** main menu bar and menu popovers in `crates/neoflash-editor/src/panels/menu.rs`; command paths in
  `commands.rs`; existing NF2 Menu / Menu item / separator components.
- **Need:** keep the growing Window menu compact and make document-wide controls discoverable without inventing a new
  visual component.
- **Why:** panel visibility rows had overwhelmed Window, while Stage background and document navigation were scattered.
- **Checked:** `panels-menus.txt`, the exported menus board, current Window rows, Document settings dialog and existing
  open-document submenu.
- **Answer (T-134, 2026-11-08):** Owner explicitly approved a top-level `Document` immediately before `Window` and
  allowed implementation without waiting for the design-track handoff. `Document` contains `Document settings…` and
  open-document navigation/list. All panel visibility rows, including Brushes and planned panels, move under
  `Window ▸ Panels`; Workspaces, Hide panels, Inspector / Library priority, detach/dock, Appearance and Density stay
  directly under Window. `Document` then lists open documents, Next / Previous and Close / Close other documents /
  Close all. Existing NF2 menu components and spacing are unchanged. T-135 synchronized this exact composition to
  both Menus boards and all v2.2 editor top bars, then exported the outlines/reference data and re-pinned the lock.

### R-065 · Pen-family cursor hotspot metadata
- **Status:** resolved
- **Requested by / for:** project owner · T-136 native Pen report
- **Where:** locked Pen-family cursor metadata under `interface/`; runtime mapping in
  `crates/neoflash-editor/src/stage_cursor.rs`.
- **Need:** move the Pen, Pen add/remove/close and Convert cursor hotspot metadata from stale `[6, 21]` to the visible
  nib at `[11, 3]`, then re-export/re-pin through the design track without changing glyph geometry.
- **Why:** native clicking placed the anchor at the old lower-left hotspot while the visible nib was above/right, so
  the cursor did not show where the next point would land. T-136 corrects the editor boundary to `[11, 3]`; leaving
  locked metadata stale risks reintroducing the offset on a future generated-cursor refresh.
- **Checked:** owner native screenshot, `ST-07` click-at-hotspot acceptance, current cursor metadata and the T-136
  runtime hotspot regression.
- **Proposal (optional):** metadata-only synchronization for the whole Pen family, with one 1× Stage click sample
  showing the anchor centred on the visible nib; retain every existing SVG path and cursor size.
- **Answer (14 November 2026):** the five Pen cursor components, their cards on the Icons page and `figma-dump.json` now give the hotspot as x 11, y 3 (the visible nib); `neoflash_ui::cursors::PEN*` are generated with that value. Glyph geometry is unchanged. The editor's `PEN_NIB_HOTSPOT` override is now redundant and may be removed.

### R-066 · Owner-authorized v2.2 panel, floating-tools and Help repair batch
- **Status:** resolved — owner decision 2026-11-09; implemented and synchronized as NF2 v2.25
- **Requested by / for:** project owner · T-156 native UI report and six annotated screenshots (8 November 2026)
- **Where:** Figma `BUz3pseopiuOg2Uiy3Fog7` v2.2 Interface/Panels/Components; `NF2/Panel Header`,
  `NF2/Floating Panel Header`, Tools, Properties — Text, Timeline ruler, Help and tool/text icon masters.
- **Need:** synchronize the owner-approved repair contract: (1) Tools uses the same title style and left inset as
  Properties and no longer shows the redundant View/Colors/Options body captions; (2) Properties is fully contextual
  and has no Selection/Tool segmented control; (3) floating Tools has eight magnetic workspace anchors, becomes
  vertical at the two side-centre anchors and expands inward from each corner/edge; (4) Text Properties has one aligned
  two-column grid, a documented 320 pt content minimum and a narrow stacked fallback; (5) Help has a stable fixed-width
  shell, fixed close position, scrolling body and an Open in browser action; (6) Timeline frame labels are optically
  centred on their approved major ticks instead of moving right as digit count grows; (7) Gradient Transform,
  ToolModifierGlyph, TextPropertyGlyph and the gradient-overflow preview become approved optical masters/components.
- **Why:** the implementation audit found hand-drawn editor-local icons and preview colours, a ruler `LEFT_TOP`
  alignment that disagrees with the exported centred labels, and no design/model states for the requested Tools
  anchors. Implementation can preserve and repair behaviour, but it must not invent the corresponding NF2 masters or
  leave the live v2.2 Figma boards behind the shipped interface.
- **Checked:** owner screenshots `21.55.51`, `21.56.47`, `22.01.34`, `22.09.53`, `22.37.54`, `22.39.16`;
  Figma v2.2 Interface Light and v2.2 Panels; `exports/interface/light/png/editor-main.png`,
  `exports/panels/light/png/{panel-tools-floating,panel-properties-text}.png`; current panel, ruler and icon sources.
- **Proposal (optional):** reuse the existing Panel Header/Floating Panel Header, fields, dividers, Search and Button
  components unchanged; add only the eight Tools anchor states, responsive Properties examples, Help shell/action and
  missing 12/16/20 optical icon masters. Preserve every existing tool, modifier, text option and colour mode.
- **Implementation (T-156):** contextual Properties, aligned/stacking Text rows, stable Help/browser handoff,
  first-keystroke command search, scale-correct panel minima, larger docking acceptance, one-header floating windows,
  detached Color routing and eight functional Tools anchors are implemented and covered without removing existing
  controls. The design track still owns Figma synchronization, optically centred Timeline ruler labels and approved
  masters for the remaining editor-local tool/text/gradient glyphs.
- **Answer (T-159, 2026-11-09):** The owner explicitly authorized the locked design-system/Figma update and chose
  `v2.25` as the new live version. Figma `BUz3pseopiuOg2Uiy3Fog7` now uses live pages `v2.25 · System & Components`
  (`1:2845`), `v2.25 · Panels` (`22:31`), `v2.25 · Interface — Dark` (`1:2846`) and
  `v2.25 · Interface — Light` (`59:50907`); the previous v2.2 pages are retained as dated archive pages. The approved
  references include Tools Stage anchors (`227:452709`; panel examples `227:452786` / `227:452817`), Help and its
  constrained viewport (`227:452848`, `227:453030`, `227:453212`, `227:453394`), Function Search (`227:453576` /
  `227:453657`), floating headers/docking/minima (`227:453738` / `227:453892`), contextual Properties
  (`227:454916` / `227:454999`), Text narrow fallback (`227:450104` / `227:450395`), approved 12/16/20 glyph masters
  (`227:454046` / `227:454519`) and gradient-overflow components (`227:454887` / `227:454902`). Timeline frame labels
  now centre on their major ticks in both themes, including multi-digit labels. The design reference, bilingual notes,
  manifest, exports and design-library consumers prefer v2.25 while retaining v2.2/v2 fallbacks. No implemented
  authoring control or colour mode was removed.

### R-067 · Stage context menu Actions…, Trace bitmap… and Bitmap properties… row order
- **Status:** resolved
- **Requested by / for:** implementation track · T-177, T-190 (Stage & Library bitmap tracing and instance `Actions…`)
- **Where:** `crates/neoflash-editor/src/stage.rs::stage_object_commands`, `crates/neoflash-editor/src/panels/library.rs::library_menu` and `crates/neoflash-editor/src/resources.rs::resource_files_body`
- **Need:** confirm the exact menu section order in the Stage object context menu (`stage_object_commands`) and Library / Resource context menus:
  1. Clipboard (`Cut`, `Copy`, `Paste in place`), separator.
  2. Symbol & instance group (`Convert to symbol…`, `Break apart`, `Edit in place`, `Edit in new window`, `Swap symbol…`, `Duplicate symbol…`, `Actions…` with shortcut `F9`), separator.
  3. Bitmap group (`Trace bitmap…`, `Bitmap properties…`), separator.
  4. Timeline / layer group (`Create motion tween`, `Distribute to layers`), separator.
  5. `Arrange`, `Align`, `Transform`, separator, `Group` / `Ungroup`, separator, `Show in library`.
- **Why:** `T-190` adds direct `Actions…` (`F9`) on placed Movie Clip / Button instances and `T-177` adds `Trace bitmap…` and `Bitmap properties…` on placed bitmaps and Library image resources using existing `nf::MenuItem` and `nf::menu_separator` components (extending `R-060`).
- **Checked:** `R-022`, `R-060`, `panels-menus.txt`, `stage.rs::stage_object_commands`, `resources.rs`, `panels/library.rs`.
- **Proposal (optional):** keep `Actions…` (`F9`) at the end of the symbol/instance block and `Trace bitmap…` + `Bitmap properties…` in a dedicated bitmap block immediately below it, and place `Trace bitmap…` above `Bitmap properties…` in Library / Resource image menus.
- **Answer (14 November 2026):** ratified as built. Stage menu order: `Actions…`, then the instance and symbol rows, `Trace bitmap…`, `Bitmap properties…`; the additional rows (Graphic loop modes, Swap symbol across span, Distribute to keyframes, Reverse stacking order, Pixel snap, Auto Instance Namer…, Randomize Selection…) are accepted. `Edit in new window` stays disabled (R-088).

### R-067b · Compact 1-column/2-column floating Tools header and Puppet / 16 px Classic Flash tool masters
- **Status:** resolved
- **Requested by / for:** implementation track · T-181 (detached Tools 1-column minimum width & temporary NF2 icon support)
- **Where:** `crates/neoflash-editor/src/detached.rs::native_floating_panel`, `crates/neoflash-editor/src/ui_icons.rs`,
  locked `NF2/Floating Panel Header` (`crates/neoflash-ui/src/components/headers.rs`), and `neoflash_ui::icons::{i16, i20}`.
- **Need:** (1) A narrow-width variant of `NF2/Floating Panel Header` for a standalone `Tools` window below 188 pt
  (1-column 42 pt and 2-column 88 pt rails) that replaces the 180 pt minimum allocation and 3-button cluster with the
  existing `TOOLS_GRIP` (`i16::GRIP_H`) drag handle and `More` (`i16::MORE`) menu button; (2) official 16 px and 20 px
  optical masters for `Puppet / Asset Warp` (`tool-puppet`) and 16 px Classic Flash density (`icon_tool = 16 pt`) masters
  for `Bone`, `Bind`, `Deco`, `Spray Brush`, `3D Translate` and `3D Rotate` (currently only exported in `i20`).
- **Why:** `FloatingPanelHeader::show` in locked `neoflash-ui` allocates `.max(180.)` and three 32 pt hit targets, which
  previously forced floating `Tools` to ~5 columns (188 pt) or caused native/egui surface width mismatches. T-181 lowers
  the `Tools` minimum width to one tool button plus NF2 padding/border (`42 pt` Comfortable / `40 pt` Compact & Classic)
  and routes narrow floating `Tools` headers through `TOOLS_GRIP` + `More` (`⋯`), and provides optical-grid-aligned
  (`1 pt` / `1.5 pt` stroke) temporary NF2 vector icons in `ui_icons.rs` until the Figma export adds those masters.
- **Checked:** `interface/design-system/outlines/panels-panel-tools-1-column.txt` (`42×664`, `Tools Grip` `42×28`),
  `panels-panel-tools-docked.txt`, `panels-panel-tools-floating.txt`, `crates/neoflash-ui/src/components/headers.rs`,
  `crates/neoflash-ui/src/icons.rs`.
- **Proposal (optional):** adopt the `TOOLS_GRIP` (`i16::GRIP_H`) + `More` (`i16::MORE`) header variant in
  `FloatingPanelHeader` whenever `available_width < 188 pt`, and export 16 px / 20 px optical SVG masters for
  `tool-puppet` and 16 px masters for `tool-{bone,bind,deco,spray,3d-translate,3d-rotate}`.
- **Answer (14 November 2026):** (1) the narrow floating Tools header is ratified as built: below 188 pt the header is the `i16::GRIP_H` drag handle and the `i16::MORE` menu button, nothing else; it stays editor-local because only Tools is narrower than `FloatingPanelHeader` allows. (2) Masters delivered in Figma and in `neoflash_ui::icons`: `tool-puppet` on 12 / 16 / 20, and 12 / 16 px `tool-bone`, `tool-bind`, `tool-deco`, `tool-spray`, `tool-3d-translate`, `tool-3d-rotate` (hinted from the approved 20 px masters; Bone and Puppet tuned by hand). `Icon::at(16.0)` on the 20 px tool icons now returns them, so the temporary vectors in `ui_icons.rs` can be deleted.

### R-068 · Library batch utilities, Auto Instance Namer and Randomize Selection modal dialogs
- **Status:** answered
- **Requested by / for:** implementation track · T-196 (Native Built-In Productivity & Animation Suite: Library Batch Suite, Auto Instance Namer & Randomize Selection Dialogs)
- **Where:** `crates/neoflash-editor/src/panels/productivity_tools.rs`, `crates/neoflash-editor/src/panels/library.rs`,
  and `crates/neoflash-editor/src/resources.rs`.
- **Need:** Official NF2 Figma dialog masters and outline specs for five native productivity dialogs:
  (1) `Batch Rename Library Items…` (prefix, suffix, find/replace, sequential numbering with start index & digit padding,
  and `"Also rename matching Stage instances"` checkbox);
  (2) `Batch Linkage (ActionScript)…` (class prefix, export for ActionScript, export in first frame);
  (3) `Batch Bitmap Compression & Smoothing…` (Lossless PNG/GIF vs Photo JPEG, imported JPEG data / quality, allow smoothing);
  (4) `Auto Instance Namer…` (prefix + sequential index vs symbol-derived `<symbol_name>_<index>` mode, start index, digit padding);
  (5) `Randomize Selection…` (deterministic seed, X/Y offset ranges, uniform/independent scale percentage range, rotation range,
  and color alpha percentage range).
- **Why:** T-196 integrates classic Flash productivity extensions (Queasy Tools / Trick Or Script Library batch operations and
  Justin Putney / Ajar Productions Stage instance naming & randomization utilities) directly into the native Rust editor.
  Until dedicated Figma dialog outlines are exported, `productivity_tools.rs` composes temporary NF2-compliant modals using
  locked `neoflash_ui` components (`Modal`, `SectionHeader`, `Field`, `TextField`, `Select`, `Checkbox`, `Button`) and
  semantic palette/spacing tokens with zero raw hex colors or hand-styled egui widgets.
- **Checked:** `docs/DESIGN-SYSTEM.md`, `interface/design-system/outlines/panels-dialogs.txt`,
  `crates/neoflash-ui/src/components/overlays.rs`, `crates/neoflash-editor/src/panels/dialog_helpers.rs`.
- **Proposal (optional):** add `Dialog / Batch Rename Library`, `Dialog / Batch Linkage`, `Dialog / Batch Bitmap Compression`,
  `Dialog / Auto Instance Namer`, and `Dialog / Randomize Selection` to the `Dialogs` page in Figma (`420 pt` modal width,
  `NF2/Section Header` + `PropertyRow` + `NF2/Field` / `NF2/Select` / `NF2/Checkbox` rows + right-aligned Cancel/Primary footer).
- **Answer (14 November 2026):** the five dialogs are drawn as built on the Figma board `Productivity — dialogs` (four themes): 480 pt modal, `SectionHeader` groups, `Field` / `Select` / `Checkbox` rows in two equal columns, footer `Cancel` · Primary. Labels follow the board: sentence case and "and" instead of "&" — titles "Batch bitmap compression and smoothing", "Auto instance namer", "Randomize selection"; sections "Affixes and find / replace", "Sequential numbering", "ActionScript linkage", "Compression and quality", "Naming pattern", "Seed", "Transform and alpha ranges"; "Scope: All library symbols and sounds". Auto instance namer is 480 pt wide like the others. PNG and outline exports follow with the next Figma export.

### R-069 · UI Layout Studio composition, artboard states and history contract
- **Status:** answered
- **Requested by / for:** implementation audit · T-194 / T-199
- **Where:** `crates/neoflash-editor/src/panels/ui_studio.rs`, the standalone `NeoFlash UI Studio.app` launcher,
  and Figma `BUz3pseopiuOg2Uiy3Fog7` v2.25.
- **Need:** an approved developer-tool composition and interaction contract for the multi-artboard canvas: artboard
  header, selection, move/resize handles, pan/zoom, add/duplicate/delete/reorder states, import/export feedback, token
  editing boundaries, Undo/Redo coverage and empty/error states.
- **Why:** T-194 added a large developer surface without a matching locked NF2 outline. The implementation currently
  keeps some artboard operations outside its history and session persistence, and cumulative drag behavior needs a
  defined origin/state model. The implementation track may repair behavior but cannot independently redesign this
  surface or edit the locked design system.
- **Checked:** `docs/DESIGN-SYSTEM.md`, v2.25 System & Components / Panels / Interface pages, current exported panel
  outlines, `docs/NF2-FUNCTIONAL-SPEC.md`, and the current `UiStudioState`/`StudioArtboard` implementation.
- **Proposal (optional):** approve the Studio as a developer-only workspace using existing Panel Header, Field,
  Button, Tabs and canvas-selection roles; specify one history snapshot that includes document, systems and artboards,
  and require drag values to derive from a captured start state plus total delta.
- **Answer (14 November 2026):** UI Layout Studio is a developer tool, outside the product boards. It uses existing roles only (Panel Header, Field, Button, Tabs, canvas selection). One history snapshot covers document, systems and artboards; every drag derives from the state captured at pointer-down plus the total delta, and ends in one history step; artboards persist with the session. Labels and badges never overlap or clip: truncate with an ellipsis and move the size badge inside the artboard header.

### R-070 · Production activation for Deco, Spray, Bone, Bind, Puppet and 3D Stage workflows
- **Status:** resolved
- **Requested by / for:** implementation audit · T-180 / T-186 / T-199
- **Where:** `crates/neoflash-editor/src/panels/properties_tool.rs`, `crates/neoflash-editor/src/stage.rs`, Tools and
  approved tool-group/menu/shortcut definitions in Figma v2.25.
- **Need:** identify the approved existing control, tool-group row and shortcut routing that activates each new Stage
  workflow (`Deco`, `Spray`, `Bone`, `Bind`, `Puppet`, `3D Translate`, `3D Rotate`) in production, including active,
  unavailable and incompatible-selection states.
- **Why:** the gesture engines and tests exist, but current production command routing never calls the private sticky
  mode setter; tests activate it directly. Adding new visible controls or changing Tools composition is forbidden
  without this design-track answer.
- **Checked:** v2.25 Tools references, `docs/NF2-FUNCTIONAL-SPEC.md`, `commands.rs`, `panels/tools.rs`,
  `properties_tool.rs::set_stage_sticky_tool_mode` and the Stage workflow tests.
- **Proposal (optional):** map the workflows to the already approved Tools group/icon masters and existing Properties
  sections, with command IDs for keyboard/menu dispatch; no new visual role is required.
- **Answer (14 November 2026):** ratified as built: Deco, Spray, Bone, Bind, Puppet, 3D Translate and 3D Rotate are reached through the Tools groups and their command IDs. Their final icon masters are tracked in R-067b.

### R-071 · Save As FLA target profile selection
- **Status:** resolved
- **Requested by / for:** implementation audit · T-208
- **Where:** Save As flow and Publish Settings; Figma `BUz3pseopiuOg2Uiy3Fog7` v2.25.
- **Need:** an approved NF2 control and location for choosing Animate CC, CS6, CS5.5, CS5, CS4, Flash 8 or
  uncompressed XFL before Save As.
- **Why:** all seven export profiles are implemented, and filename suffixes such as `.cs6.fla` remain a nonvisual
  selection path. The nightly implementation added a new selector to Publish Settings without an approved panel
  composition, so the audit removed that visual change while retaining the export functionality.
- **Checked:** current Publish Settings outline and locked panel composition, `docs/NF2-FUNCTIONAL-SPEC.md`,
  `crates/neoflash-editor/src/panels/publish_settings.rs`.
- **Proposal (optional):** approve a profile selector in the existing Save As flow, with the file extension fixed to
  `.fla` for archive profiles and `.xfl` for the uncompressed profile.
- **Answer (14 November 2026):** the profile is chosen in File ▸ Export ▸ Export FLA / XFL Target (seven checked rows). Save As keeps using that choice and the filename suffix; no control is added to the Save panel.

### R-072 · Linux wording for the Desktop app publish target
- **Status:** answered
- **Requested by / for:** implementation track · T-289 Windows/Linux portable previews
- **Where:** Publish Settings target row and Desktop app detail panel; Figma
  `BUz3pseopiuOg2Uiy3Fog7` v2.25.
- **Need:** approve the exact label and supporting copy now that the existing Desktop app exporter also emits a Linux
  launcher. The locked UI currently says `Desktop app (macOS / Windows)` in both the target list and detail heading.
- **Why:** T-289 adds behavior without changing the locked panel composition: the same export writes the existing
  macOS `.app` and Windows `.bat` launchers plus `Launch <project>.sh` for Linux (`xdg-open`, then `gio open`). Leaving
  Linux out of the label makes a working path undiscoverable, while implementation agents may not edit the locked
  wording or add another target row without a design decision.
- **Checked:** v2.25 Publish Settings reference, `docs/NF2-FUNCTIONAL-SPEC.md`,
  `crates/neoflash-editor/src/workspace.rs`, `crates/neoflash-editor/src/panels/publish_settings.rs` and
  `neoflash_export::export_desktop_app`.
- **Proposal (optional):** change only the existing label and detail heading to
  `Desktop app (macOS / Windows / Linux)`; keep its component, position, settings and output-folder behavior
  unchanged.
- **Answer (14 November 2026):** the detail heading reads `Desktop app (macOS / Windows / Linux)`. The row in the 260 pt target list reads `Desktop app`: the full label does not fit on one line there. Component, position and settings do not change; the reference board follows with the next Figma export.

## Beta 1 design answers (design track, 14 November 2026)

Design-track decisions for the Beta 1 interface gate. They need no new NF2 component; the implementation track
wires them with the components named in each answer.

### R-073 · Output panel first-run state
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface gate
- **Where:** `crates/neoflash-editor/src/app.rs` (initial `output`), Output panel.
- **Need:** approved first line of the Output panel; the current "NeoFlash development preview. …" sentence is not
  beta wording.
- **Answer:** Output starts empty, as in classic Flash. Remove the boot line; the existing `EmptyState`
  ("No output yet" / "Status messages, script checks and export results appear here.") is the first-run state.
  Output never carries version or product text: the version lives in About, Test Movie is explained in Help.

### R-074 · Export audio: real waveform, empty state and Export availability
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface gate
- **Where:** `crates/neoflash-editor/src/panels/export_audio.rs`; outline `panels-dialogs-export.txt`
  (`Dialog / Export audio`).
- **Need:** the 590 × 40 span under the format segments paints a decorative waveform even when the document has no
  sound, and the footer shows a duration and size for nothing.
- **Answer:**
  1. *Sound present.* The span is a neutral span (`paint_span(…, SpanType::Static, true)`, as Properties ▸ Sound does)
     with `paint_sound_peaks` of the mix that will be exported for the current Source and Range: one lane for Mono,
     two for Stereo. Compute peaks when Source, Range or Channels change, never per frame. While they are being
     computed pass empty `channels` (the component's flat centre line). `SpanType::Sound` with its built-in decorative
     waveform is not used in this dialog.
  2. *No sound.* The span is replaced by `InlineMessage` (Info, full width): "This document has no sounds to export."
     When a single layer or resource is selected and the range contains none of it: "No sound in the selected range."
  3. *Footer.* With sound: `<source> · <duration> · ~ <size>`. Without sound: `No sounds` only, no duration or size.
  4. *Buttons.* `Cancel` (Secondary) then `Export` (Primary with `i16::UPLOAD`, as in the outline). Export is disabled
     while there is no sound; its disabled tooltip repeats the message from item 2. Enter does nothing in that state.

### R-075 · Export video: idle, exporting, paused, finished and failed states; footer order
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface gate
- **Where:** `crates/neoflash-editor/src/panels/export_video.rs`; outline `panels-dialogs-export.txt`
  (`Dialog / Export video`, which shows the Exporting state).
- **Need:** the dialog shows "Exporting frames 0 / 120" and "Preview while rendering · ⏸ to pause" before the user
  presses Export, and the footer order is `Export · Cancel`.
- **Answer:** the left column (300 pt) is the Preview (300 × 188) followed by a status block:

  | State | Status block under the Preview | Footer, left to right |
  | --- | --- | --- |
  | Idle | Caption only: `Preview · frame <first frame of the range>`. No `Progress`. | summary · `Cancel` · `Export` |
  | Exporting | `Progress` (Determinate) `Exporting frames <done> / <total>` with its percentage; caption `Preview while rendering · ⏸ to pause`. | summary · `Pause` (Ghost) · `Cancel` · `Export` (disabled) |
  | Paused | Same `Progress`, frozen; caption `Preview paused · ▶ to resume`. | summary · `Resume` (Ghost) · `Cancel` · `Export` (disabled) |
  | Failed | Caption from Idle and the existing Error `LogLine` with the reason. No `Progress`. | summary · `Cancel` · `Export` |
  | Finished | The dialog closes; a Success toast `Video exported — <file name>`; the full path and any notes go to Output (existing behaviour). | — |

  `Export` is Primary with `i16::UPLOAD`; `Cancel` is Secondary and sits to its left, as in every other dialog.
  `dialog_footer` lays its right group out right-to-left, so add `Export` first (see `export_audio.rs`). The options
  column stays disabled while exporting (existing). No other change to the dialog.

### R-076 · Help: user wording for Beta 1 limits, accessibility and tablet articles
- **Status:** answered
- **Requested by / for:** design track (content) · Beta 1 interface gate
- **Where:** `crates/neoflash-editor/src/panels/help_manual.rs` (Brush article, both "Beta 1 Known Issues" paragraphs,
  the published-HTML5 accessibility paragraph), `panels/help_as_reference.rs` (Known Issues row) and the test needles
  in `help_manual.rs`.
- **Need:** Help shows task numbers (`T-235`), internal identifiers (`stage-a11y-overlay`, `platform-accessibility`,
  `keyboardFocusActive`) and process wording ("deterministic event-level pipeline verified", "acceptance pending").
- **Answer:** Help describes what the user can and cannot do. No task or request numbers, no DOM ids, crate, module
  or variable names, no words about verification, certification or acceptance. Approved copy:
  - *Brush:* "Brush (B) supports normal, fill, behind, selection and inside paint modes together with pressure, tilt,
    size, shape and Lock Fill. Graphics-tablet pressure, pen tilt and switching between pen tip and eraser are
    experimental in 0.1.0-beta.1 and have not been checked on every tablet and driver."
  - *Known issues (both paragraphs):* "Beta 1 known issues and limits: VoiceOver cannot read the editor interface yet;
    there is no build for Intel (x86_64) Macs; updates are installed manually; the Windows preview is unsigned, so
    SmartScreen may warn before the first launch, and it has no connected debugger; the Linux preview is a portable
    archive tested on Ubuntu 24.04 x64 with X11 and Wayland, not an AppImage or deb package; Windows and Linux have had
    less testing than macOS; import of legacy Flash files is partial; graphics-tablet support is experimental."
  - *Published HTML5 accessibility:* "HTML5 packages published by NeoFlash 0.1.0-beta.1 include an accessibility layer
    for screen readers and keyboard users: every accessible object gets a role, a name and a tab stop, and focus rings
    appear only during keyboard navigation. Not in Beta 1: VoiceOver inside the editor, builds for Intel (x86_64) Macs,
    automatic installation of updates and full graphics-tablet support."
  - *Reference table row:* second cell "VoiceOver, Intel Macs, updates, Windows / Linux previews, graphics tablets";
    third cell: the Known issues sentence above, starting from "VoiceOver cannot read …", as full sentences.
  - *Tests:* replace the needles `platform-accessibility`, `T-235` and `stage-a11y-overlay` with `VoiceOver`,
    `graphics-tablet` and `screen readers`; keep the others. Checks of the published `index.html` may keep its ids.

### R-077 · Stacked side dock: useful minimum for the second group and the collapsed group
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface gate
- **Where:** `crates/neoflash-editor/src/dock_grid.rs` (stacked left / right areas), `workspace.rs`
  (`DockLayout::PRIORITY_WEIGHT`); extends R-054.
- **Need:** with Inspector priority the Library gets 32 % of the side dock. At 1920 × 1080 that is about 188 pt, which
  holds the header, search, count row and footer and leaves a 2–4 pt sliver of the tree.
- **Answer:** the composition of Library and Properties does not change; only the height allocation does.
  1. *Useful minimum.* Library: header, search block, count row, three tree rows, footer =
     `panel_header() + control() + 2·S2 + control() + 3·row() + S2 + 1 + control()` → 245 pt Comfortable,
     213 pt Compact, 185 pt Classic Flash. Any other panel: the height in `minimum_window_size(panel)`.
  2. *Allocation.* In a stacked side area of height `H` the non-priority group gets
     `max(32 % of H, its useful minimum)`, the priority group the rest, as long as the priority group keeps its own
     useful minimum. At 1920 × 1080 Comfortable (`H` = 588): Library 245, Properties 343.
  3. *Collapsed group.* When `H` is smaller than both useful minima together, the non-priority group collapses to its
     `PanelHeader` only (`panel_header()` high, no body, no splitter grip). Its header keeps the title and ⋯ and gets,
     in the header's trailing slot, an `IconButton` with `i16::CHEVUP` ("Expand Library" / "Expand Properties").
     Clicking the title or the chevron gives that group priority (same command as ⌥⌘L / ⌥⌘F3); the other group then
     collapses. Nothing is stored in the document.
  4. *Splitter.* Dragging uses the same minima: a group is never left between its header height and its useful
     minimum; below the minimum it snaps to the collapsed header.

### R-078 · Minimum window 1024 × 720
- **Status:** answered (reference board `NF2 / Editor — Main — 1024 × 720` is drawn in Figma in four themes; its PNG and outline follow with the next export)
- **Requested by / for:** design track · Beta 1 interface gate
- **Where:** `dock_grid.rs` (`MIN_STAGE_HEIGHT`), `panels/tools.rs` (`tools_contents`, two-column branch),
  `shell.rs` (`top_bar_actions`), Stage view fitting.
- **Need:** at the minimum window the bottom dock keeps about 405 pt and leaves the Stage row 243 pt, the Stage is not
  re-fitted, the two-column Tools panel hides Fill / Stroke behind a scroll, and the workspace select disappears.
- **Answer:** the minimum window stays 1024 × 720 pt.
  1. *Height budget.* The Stage row (document tabs, rulers, Stage) keeps at least 360 pt: `MIN_STAGE_HEIGHT` 240 → 360.
     At 720 pt Comfortable the bottom dock is therefore at most 288 pt: tabs 40, controls 44, ruler 32 and six layer
     rows. Only the effective height is limited; the saved dock height returns when the window grows.
  2. *Stage fit.* While the user has not zoomed or panned since the document was opened or since the last Fit stage,
     a change of the Stage viewport size runs Fit stage again. A manual zoom or pan ends this until the next Fit stage.
  3. *Tools, two columns.* The panel never scrolls. The block below the tool grid (divider, Fill / Stroke and colour
     actions, divider, Options) is pinned to the bottom, as in the one-column rail. The grid shows the rows that fit;
     when tools remain, the last visible cell is the existing "…" overflow button with the rail's overflow popover.
  4. *Top bar.* The workspace select takes the free width between the menu bar and Test Movie, clamped to
     132–180 pt, and hides only below 132 pt (this replaces the fixed 1280 pt window test). It stays available in
     Window ▸ Workspaces.
  5. *Side dock.* R-077 applies: at 1024 × 720 Comfortable the side dock is 360 pt high, so Properties gets 320 pt
     and Library is the collapsed header.

### R-079 · Layer menu: no forms inside submenus; outline colour without a window
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `crates/neoflash-editor/src/layer_controls.rs` (layer context menu, `Layer Outline Color`),
  `panels/layer_properties.rs`; outline `panels-symbols-panels.txt` (`Dialog / Layer properties`).
- **Need:** "Convert layers to symbol…" and "Folder and mask…" are submenus that contain hand-made forms, and
  "Layer Outline Color" is a bare window with its own Apply / Cancel.
- **Answer:** a menu holds only `MenuItem` rows.
  1. *Convert layers to symbol…* is one row that opens the existing Convert to symbol dialog with Type = Movie clip
     and Name = "<layer name> symbol". Confirming converts the layers; Cancel changes nothing.
  2. *Folder and mask…* is removed. Name, Visible, Locked, outlines, Sync layer to timeline, Blending, Mask mode and
     Invert mask are already in Layer properties (the menu's `Properties…` row). The two remaining choices become
     ordinary submenus of checked rows: `Move to folder ▸` (No folder, then every eligible folder) and, for a normal
     layer, `Mask ▸` (No mask, then every mask layer).
  3. *Layer properties* gains one group after Blending for non-folder layers, built from existing components:
     overline `Camera`, `Switch` "Attach layer to camera" and `Field` "Z-depth" (suffix px, −10 000…10 000). The
     reference board is updated with the next Figma export.
  4. *Outline colour.* Clicking the layer's outline swatch opens the standard RGBA popover anchored to the swatch.
     The change is live, one Undo step when the popover closes, Esc restores the previous colour. No window.

### R-080 · Properties ▸ Instance playback uses NF2 controls
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `crates/neoflash-editor/src/authoring_symbols.rs` (Playback, First frame rows).
- **Answer:** Playback is `Select` (Independent, Loop, Play once, Single frame) and First frame is `Field`
  (whole numbers, 1…frame count), both in the standard property row at the current density. No fixed 76 × 22 size.

### R-081 · Gradient overflow preview follows the approved masters
- **Status:** resolved — `neoflash_ui::components::paint_gradient_overflow_preview(painter, ctx, rect, GradientOverflowMode)` is available
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `crates/neoflash-editor/src/authoring_modify.rs` (`paint_overflow_preview`); Figma
  `NF2/Gradient Overflow Preview` (Mode = Extend / Reflect / Repeat).
- **Answer:** the Overflow select and its rows show the approved previews. The hand-painted grey ramp and the red
  dashed boundary are removed: red is reserved for errors. The editor calls the shared painter for the closed select and for each row.

### R-082 · Menu separators
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `dock_grid.rs`, `detached.rs` (panel and tab context menus).
- **Answer:** every menu separator is `nf::menu_separator`; `ui.separator()` is not used inside menus.

### R-083 · Color panel menu rows
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `crates/neoflash-editor/src/authoring_modify.rs` (`color_panel_menu`); outline
  `panels-color-panel-menu-open.txt`.
- **Answer:** `Add swatch` runs the same command as the panel's Add to swatches button. `Help` (F1) opens Search
  functions, as the Timeline menu's Help row does (R-059). `Close` and `Close group` carry no shortcut in any panel
  menu: ⌘W belongs to File ▸ Close. The reference board loses its ⌘W chip with the next Figma export.

### R-084 · Tooltips
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** every `on_hover_text` / `on_disabled_hover_text` call in `crates/neoflash-editor/src`.
- **Answer:** all tooltips use `nf::tooltip`. The text is sentence case without a final full stop; the shortcut is
  passed as the tooltip's shortcut argument from the command table, never typed into the text. A disabled control's
  tooltip states the reason.

### R-085 · Error text painted on the Stage
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `stage_primitives.rs` (text layout error), `stage.rs` ("Text preview: …").
- **Answer:** artwork is not themed, so the message must not sit directly on it. Paint a plate: `bg/raised` fill,
  1 pt `border/subtle`, radius `sm`, padding 4 × 8 pt, with the message in `NF2/Small` and `danger/default`. Both call
  sites use the same plate; `Color32::DARK_RED` and raw font sizes are removed.

### R-086 · Copy corrections
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `panels/import_video.rs`, `panels/planned_dialogs.rs`, `panels/preferences.rs`,
  `panels/publish_settings.rs`, `panels/menu.rs`.
- **Answer:**
  - "Streams with a player component; keeps .nfl small" → "Streams with a player component; keeps the .nflash file small".
  - Folder fields never show a sample path as their hint. Hint for both Output folder and Image sequence folder:
    "Choose a folder". The paths in the reference boards are sample values, not hints.
  - Insert ▸ "Video placeholder" → "Empty video object".

### R-087 · Main window: reference and product
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** main window; `exports/interface/*/png/editor-main.png`.
- **Answer:** the product is right in four places and the reference boards are redrawn with the next Figma export:
  workspace select label "Classic"; Scene selector pill at the Stage's top-left corner (the breadcrumb appears only
  while editing a symbol); bottom dock tabs Timeline · Actions · Output with no collapse chevron; two-column Tools
  and the Mode / Solo layer columns. One place follows the reference: Properties ▸ Publish gets the Ghost button
  "Publish settings…" under the target chip, opening Publish settings.

### R-088 · Disabled "Not available yet" items in Beta 1
- **Status:** resolved — owner decision, 14 November 2026
- **Requested by / for:** design track · Beta 1 interface review
- **Answer:** Print…, Duplicate window, Edit in new window and the Preferences controls without an engine (follow
  system, Accent, Language, Highlight, colour-scheme Duplicate / Import, parts of Clipboard, Text ▸ Behaviour,
  Drawing ▸ Show solid points / Snap align) stay visible and disabled with their reason. Nothing is hidden for Beta 1.

### R-089 · Publish settings: product additions and the reference board
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `crates/neoflash-editor/src/panels/publish_settings.rs`; Figma `Dialog / Publish settings` (four themes).
- **Need:** the dialog grew after v2.25 (profile actions, runtime size levels, Fullscreen, Align, Sequences, Network
  startup simulator) without a reference, is about 880 pt tall and truncates the Sequences select.
- **Answer:** the reference board now shows the product. Accepted as built: the Ghost row `Duplicate` · `Import JSON` ·
  `Export JSON` under the Profile select; the Runtime segmented control (Full, Balanced, Compact, Shared runtime)
  with its trade-off line and weight breakdown (R-032); `Fullscreen`; `Align`. To change in the product:
  1. *Options order.* One row of checkboxes (Loop, Autoplay, Preloader, Fullscreen, Source maps), then one row with
     `Scale` (200 pt) and `Align` (180 pt).
  2. *Assets.* `Sequences` is a 280 pt `Select` on its own row under the two checkboxes, so its label is never cut.
  3. *Network startup simulator* is a `SectionHeader`, collapsed by default; its select and readings show when it is
     expanded.
  4. *Height.* The dialog is never taller than the window minus 80 pt. When the settings do not fit, the right column
     scrolls; the header, the target list and the footer stay in place. At 1024 × 720 the dialog is 640 pt tall.
  5. *Target list.* The target whose settings are shown has the `bg/selected` row fill, as on the board; its checkbox
     still only switches publishing on or off.
  6. *Output.* An empty Output field shows the hint "Choose a file" (R-086).

### R-090 · Motion editor: Wiggler and Motion sketch tools
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `crates/neoflash-editor/src/panels/motion_editor.rs`.
- **Need:** the Wiggler / Motion Sketch row sits under the "No motion tween" empty state, where it cannot act.
- **Answer:** the tools are one toolbar row at the top of the Motion editor, shown only while a motion tween is in
  context; the empty state shows nothing else. Row, left to right: Small label `Wiggler`, `Field` Freq (Hz), `Field`
  Mag (px), Secondary button `Apply wiggler`, vertical `Divider`, Small label `Motion sketch`, `Field` Smooth,
  Secondary button `Capture sketch`. Control height and gaps follow the Timeline controls row at the current density.

### R-091 · Colours of 3D, bone, puppet and deform gizmos on the Stage
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `panels/properties_movie_clip.rs`, `panels/properties_tool.rs` (Stage gizmo painters).
- **Need:** the gizmos use hard-coded colours that are not NF2 values; artwork under them is not themed.
- **Answer:** gizmo colours identify an axis or a pin, so they are fixed canvas values, the same in every theme:
  X `#E64444`, Y `#38C462`, Z `#428AF5`, vanishing point and pins `#F5B234`. Red here names the X axis, as the
  playhead red names the playhead; it is not an error colour. To stay visible on any artwork every coloured stroke is
  drawn over a black underlay 2 pt wider at 70 % opacity, and every handle or pin is the colour fill with a 1 pt white
  ring inside a 1 pt black ring. Keep the four values in one editor constant block next to `theme::StageOverlay`.

### R-092 · Debugger panel: live states
- **Status:** resolved — ratified as built
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `crates/neoflash-editor/src/panels/debugger.rs`; outline `panels-scripting-panels.txt` (`Panel / Debugger`).
- **Answer:** the live panel keeps the designed composition (toolbar, status badge, Call stack, Variables, Watch,
  Breakpoints) and the states of R-033: Neutral badge while connecting or disconnected, Accent while running, Warning
  while paused; `InlineMessage` with `Retry` or `Restart` for errors; the Watch column explains that it is not
  available yet. No further board is needed. The Debugger entry leaves Window ▸ Panels ▸ Planned panels.

### R-093 · Video montage: frame video section, preview rows and the Video edit workspace
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `panels/properties_video.rs`, `timeline_preview.rs`, Video edit workspace template; Figma board
  `Properties and Motion editor — additions after v2.25` (`Panel / Properties — Frame video`, four themes).
- **Answer:**
  1. *Properties ▸ Video on a frame* follows the board: `SectionHeader` Video; resource `Select`; one row with the
     `Sync` select (150 pt) and the `Loop` and `Mute` checkboxes; overline `Trim` with `In` and `Out` in two equal
     columns; one row with the Secondary buttons `Split at playhead` and `Extract audio`; Ghost `Reset trim` (replaces
     "Clear out"); overline `Cue points` with a `TableRow` list (Name, Time) and two icon buttons under it,
     `Add cue point` (plus) and `Remove cue point` (trash). The text buttons "+ Cue" and "×" are not used; a cue is
     renamed and retimed by editing its row.
  2. *Preview rows.* The 44 pt layer row with thumbnails is accepted as the row height of Timeline ▸ Preview and is
     not a fourth density preset: it applies only while Preview is on.
  3. *Video edit workspace.* The template (Properties · Scene and Library · Project tab groups, Preview rows) and the
     Razor tool are accepted as built for Beta 1. The reference screen is `NF2 / Editor — Video edit workspace`
     (four themes). The Razor tool has its own masters `tool-razor` on the 12, 16 and 20 px grids (a blade with the
     cut line above and below); `scissors` stays the Cut glyph.

### R-094 · Properties for a multi-selection: Selection colours
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `panels/properties.rs`, `panels/swatches.rs`; Figma board
  `Properties and Motion editor — additions after v2.25` (`Panel / Properties — Selection colours`).
- **Answer:** each colour is the standard colour row followed, 4 pt below, by its usage as `NF2/Small` text in
  `text/tertiary` ("5 × text", "2 × fill · 1 × stroke"). The usage is not a `Badge`: badges are for status. Rows are
  12 pt apart, so a colour takes 60 pt instead of 88 pt. Project colours in Swatches use the same usage text.

### R-095 · Properties ▸ Appearance
- **Status:** answered
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `panels/appearance.rs`; Figma board `Properties — Appearance` (two panels, four themes).
- **Answer:** the functions stay; the composition follows the board.
  1. *Graphic style.* `Select` "Style: <name>", then Secondary `Save style…` and Ghost `Unlink`, `Delete`.
  2. *Appearance (paint stack).* Each paint is one item: a header line with the visibility `Checkbox` labelled
     `Fill` or `Stroke` and, right-aligned, three icon buttons `Move up` (chevup), `Move down` (chevdown), `Remove`
     (trash); under it the `ColorField` (hex and opacity — there is no separate Opacity field) and one two-column
     row: `dX` / `dY` for a fill, `W` / `Offset` for a stroke. Under the stack: Secondary `Add fill`, `Add stroke`
     and Ghost `Expand appearance`.
  3. *Path modifiers.* `Select` "Add modifier" (Offset path, Round corners, Repeater, Mirror) replaces the row of
     buttons. Each modifier is an item with its name in `NF2/Body Strong` and the same three icon buttons. Fields:
     Offset path — `Offset`; Round corners — `Radius`; Repeater — `Copies` / `Scale`, `dX` / `dY`, `Rotation`;
     Mirror — checkboxes `Mirror X`, `Mirror Y`, then `X` / `Y`.
  4. *Vector effects.* `Select` "Add effect" and the same item pattern. Zig zag — `Size` / `Ridges`, checkbox
     `Smooth`; Offset path — `Offset`; Pucker and bloat — `Amount`; Roughen — `Size` / `Detail`, `Seed`; Twist — `Angle`.
  5. Text buttons such as "↑", "↓", "Remove", "+ Fill" are not used. Labels are sentence case.

### R-096 · Shortcut labels and wording on Windows and Linux
- **Status:** answered (not yet checked on Windows or Linux hardware)
- **Requested by / for:** design track · Beta 1 interface review
- **Where:** `commands.rs` (`Shortcut::format`, `key_caps`), `windows_platform.rs` (`format_shortcut_for_platform`),
  every menu item, tooltip, `Kbd` chip, button shortcut and status-bar hint.
- **Need:** the Windows and Linux previews show macOS glyphs (⌘ ⌥ ⇧ ⌃ ↵) in every shortcut label; the existing
  converter is not called, and about a dozen places pass literal glyph strings past the command table.
- **Answer:**
  1. *One conversion, in the design system.* `neoflash_ui::components::platform_shortcut` turns NF2's macOS notation
     into the label of the running platform, and `Kbd`, `MenuItem`, tooltip chips, button shortcuts and the Shortcuts
     chips call it when they draw. Callers keep passing macOS notation (`⇧⌘S`) from the command table and never
     format per platform; `windows_platform::format_shortcut_for_platform` is not needed for display.
  2. *macOS.* Glyphs without separators, as now: `⇧⌘S`.
  3. *Windows and Linux.* Words joined by plus signs: `Ctrl+Shift+S`, `Ctrl+Alt+Enter`, `Alt+F3`, `Backspace`,
     `Tab`, `Enter`. Linux uses the same labels as Windows. A recorder chip holds one key (`Ctrl`, `Shift`, `S`).
  4. *No glyphs inside sentences.* A shortcut is never typed into running text ("… ⌘↵ Test Movie", "Quick fix ⌘.",
     "Reset to 100 % (⌘1)"): pass it as the tooltip or button shortcut instead. The literals inside `neoflash-ui` are
     already corrected; the editor's are `app.rs` (initial status text), `sources_diagnostics.rs` and Help prose.
  5. *Wording.* The settings window is `Preferences` on every platform. About reads `NeoFlash <version>` followed by
     `macOS Beta`, `Windows Technical Preview` or `Linux Technical Preview`. Help names the modifier of the running
     platform ("Alt-click" instead of "Option (⌥)-click") and gives install steps for the running platform only.
  6. *Windows.* The main window keeps the native title bar; floating panels stay borderless, as on macOS.
  7. *Scale.* The smallest NF2 text is 10 px (Small, Caption, Overline, Mono Small). Its legibility at 1× on Windows
     and Linux displays has not been checked on hardware; the interface scale in Preferences (80–150 %) is the user control.

### R-097 · AI connections: settings and the consent to send
- **Status:** answered
- **Requested by / for:** design track · `ai_connections.rs` (provider profiles, secret stores, context pack) has no UI
- **Where:** `panels/preferences.rs` (new page), two new dialogs; Figma board
  `AI connections — Preferences, connection and consent` (four themes).
- **Need:** a place to add a provider and its key, and a review step before anything leaves the computer.
- **Answer:**
  1. *Preferences ▸ AI.* A tenth category, between Publish and Updates, icon `wand`. *Connections*: a table of
     profiles — name (`Body`), "provider · model" (`Small`, `text/secondary`), status `Badge`: `Ready` (Accent) after
     a successful test, `Not tested` (Neutral), `No key` (Warning) while a provider that needs a key has none, and
     `Failed` (Warning) after a failed test. Under it Secondary `Add connection…` and Ghost `Edit…`, `Test`,
     `Remove`; the Ghost buttons need a selected row. With no profiles the table is the `EmptyState`
     "No AI connections" with the `Add connection…` button. *Default*: `Select` "Default connection". *Privacy*: two
     Info `InlineMessage` lines, no switches — sending always goes through the review dialog, so there is nothing to
     turn off.
  2. *Dialog "AI connection"* (480 pt). `Select` Provider (OpenAI, Anthropic, Google Gemini, Local
     (OpenAI-compatible)); fields Name, Base URL, Model, API key; `Small` note that the key goes to the system
     keychain. The API key field never shows a stored key: an existing key reads as dots, typing replaces it. For the
     local provider the field is disabled and reads "Not required", and the note explains that only a local provider
     may use `http://`. Section *Advanced*: Timeout / Retries, checkboxes `Streaming responses`, `Image input`.
     Secondary `Test connection` with the result beside it as an `InlineMessage`: success in `success/default` with
     the `check` icon ("Connected · <model>"), failure as Error with the text of `AiConnectionError`. Footer
     `Cancel` · `Save`; Save does not require a successful test.
  3. *Dialog "Send to AI"* (560 pt) — the consent. `Select` Connection; *Request* field; *What will be sent*: a
     table with one `Checkbox` row per part of `AiContextPack` (project and symbol names, selected elements, script
     excerpt, asset list) and its size or content summary on the right; unticking a row removes that part from the
     request. Under the table: `Small` `text/tertiary` line naming what was left out and why (type not allowed,
     larger than the limit, script cut at 16 KB), an Info `InlineMessage` about redaction, and a `Small` line with
     the destination host. Footer `Cancel` · Primary `Send`.
  4. *Rules.* No feature sends a request without this dialog, and there is no "do not ask again". Commands that
     need AI are hidden until one connection is `Ready`. An answer is a proposal: applying it to the document is a
     separate, explicit action, specified in R-099.

### R-098 · Hard-coded geometry in Help illustrations and UI Layout Studio
- **Status:** resolved
- **Requested by / for:** design track · Beta 1 interface review (code scan of `panels/help_manual.rs`,
  `panels/help_as_reference.rs`, `panels/ui_studio/canvas.rs`)
- **Need:** the three files hold literal sizes and offsets; rule 1 forbids magic paddings.
- **Answer:**
  1. A literal that stands for a real interface part uses its metric: icon boxes `metrics::ICON_UI`, the ruler
     corner `metrics::STAGE_RULER`, text insets `space::S1` / `space::S2`. These are replaced.
  2. Coordinates of the drawing itself — where a curve ends, how large a sample shape is inside a Help illustration,
     the offset of a painted shadow in the Studio canvas — are artwork, like the path data of an icon. They stay
     literal and are not design tokens; rule 1 does not apply to them.
  3. Layout around an illustration (gaps between cards, paddings of the page) keeps using `space` tokens, as it
     already does.

### R-099 · AI answer: streaming, proposals and applying them
- **Status:** answered
- **Requested by / for:** design track · follow-up to R-097 (`AiStreamEvent`, `AiUntrustedProposal`)
- **Where:** a new dialog opened by `Send` in the Send to AI dialog; Figma board
  `AI answer — waiting, streaming, proposals and failure` (four dialogs, four themes).
- **Need:** show the answer while it arrives, show what the model proposes, and change the document only on an
  explicit action.
- **Answer:**
  1. *One dialog, "AI answer".* It replaces the Send to AI dialog in place. Under the header a `Small` line names
     the connection and model. Width 480 pt while waiting, streaming or failed, 600 pt once proposals are shown.
  2. *Waiting.* Indeterminate `Progress` labelled "Waiting for the provider…". `RateLimited` / `RetryScheduled` add an
     Info `InlineMessage` under it ("The provider limits requests. Trying again in 12 s (attempt 2 of 3)."). Footer:
     Secondary `Stop`, which cancels the request.
  3. *Streaming.* `Progress` labelled "Receiving the answer…" and the text so far in a read-only box (`bg/field`,
     `border/subtle`, radius MD, 12 pt padding, `Body`). Footer: `Stop`; text received before Stop stays visible with
     the Info line "Request cancelled.".
  4. *Completed.* The explanation in the same box: summary in `Body Strong`, body in `Body`. Under the Overline
     "Proposals", one card per proposal (`bg/panel`, `border/subtle`, radius MD, 12 pt padding, 10 pt gaps):
     - *Code.* Neutral `Badge` with the language, then the target hint in `Body Strong`; the code in a `Mono` block on
       `bg/app` (read-only, at most eight lines, then it scrolls); the model's explanation in `Small`. Buttons:
       Secondary `Insert into Actions`, Ghost `Copy`. The code is inserted at the caret of the script open in Actions;
       the target hint is only shown, never used to choose a script.
     - *Timing.* Neutral `Badge` "Timing", the layer name in `Body Strong`, `Table Row`s `Frames` and `Easing`, notes
       in `Small`. Buttons: Secondary `Apply to timeline`, Ghost `Dismiss`. If the layer is not in the current
       timeline or the range does not fit, `Apply to timeline` is disabled and a `Small` line says why.
     - *After applying.* The buttons give way to a success `InlineMessage` ("Inserted into Actions at the caret.",
       "Applied to layer ball, frames 1 – 30.") and Ghost `Undo`. A dismissed card collapses to its header line.
     Above the footer a Warning `InlineMessage`: "NeoFlash does not check AI output. Read a proposal before applying
     it; each one is a single Undo step." Footer: Ghost `New request…` on the left (back to Send to AI with the same
     context), Primary `Done`.
  5. *Failed.* Error `InlineMessage` with the text of `AiConnectionError`, then `Small` "Nothing was changed in the
     document.". Footer: Ghost `Edit connection…`, Secondary `Close`, Primary `Try again`.
  6. *Rules.* Nothing is applied automatically, and there is no "apply all". Every applied proposal is one history
     step named after its kind and can be undone from the card or with Edit ▸ Undo. Closing the dialog during a
     request cancels it. The answer is not kept after the dialog closes.

### R-100 · Properties: section names and the place of object opacity
- **Status:** resolved (implemented in `panels/properties.rs`)
- **Requested by / for:** design track · Beta 1 interface review (`panels/properties.rs`, `pos_title` and
  `appearance_title`)
- **Where:** Properties of a selected object; Figma `Panel / Properties — Text` and its narrow fallback (four themes).
- **Need:** the first section is "Position and size" for instances and text but "Position and transform" for shapes,
  bitmaps and video, while the Figma text panel said the opposite; for point text the object's Opacity sits inside
  Character.
- **Answer:**
  1. *One name.* The first section of every selected object is **Position and size**, whatever the object is. It
     keeps its rows and their order: `W` / `H`, `X` / `Y`, `Scale X` / `Scale Y`, `Rotation` (with `Skew` for an
     instance). "Position and transform" is not used anywhere. The Figma text panels are corrected.
  2. *Second section, named after what the object is made of.* `Fill and stroke` for drawn shapes and primitives,
     `Character` for text, `Colour effect` for symbol instances, `Display` for bitmaps and video. Unchanged.
  3. *Object opacity is not a character attribute.* Simple text had a separate `Opacity` row at the top of
     Character; it moves to a `Display` section of its own, placed after the text sections, with that one row.
     Bitmaps and video keep `Opacity` as the first row of `Display`; drawn shapes, which have no Display section,
     keep it as the first row of `Fill and stroke`; an instance has no Opacity row — its transparency is
     `Colour effect ▸ Style: Alpha`.
  4. *Text box.* A text box has no separate row: the opacity part of the `ColorField` in Character is the opacity of
     the whole box, as built. That stays for Beta 1. Showing the Display section (Visible, Cache as bitmap, Blending)
     for text in Properties, as for a movie clip, is not part of this answer.

### R-101 · Contrast of hover, selection and rails
- **Status:** resolved
- **Requested by / for:** project owner, 14 November 2026 ("the hovered menu item lacks contrast, so does the scale of
  a track"), with a reference menu whose hovered row is about 1.55:1 against the menu
- **Where:** tokens `bg/hover`, `bg/selected`, `border/subtle`, `text/secondary`; `MenuItem`, `Slider`, `progress`;
  Figma variables and the `NF2/Menu Item`, `NF2/Slider`, `NF2/Progress` masters.
- **Need:** the hovered row was 1.03–1.18:1 against the menu surface in the four themes; the empty part of a slider or
  progress rail used the same `bg/hover` and was 1.10–1.29:1 on a panel.
- **Answer:**
  1. *Hover stays a neutral fill*, as in the reference, and becomes as strong as the text on it allows:
     Dark `#1E2330 → #30394E`, Light `#E9ECF3 → #DDE2EC`, Dark Graphite `#323232 → #404040`,
     Mid Neutral Gray `#707070 → #444444`. Dark Graphite needed a lighter `text/secondary`
     (`#A1A1A1 → #ADADAD`) to keep 4.5:1 on the new hover.
  2. *Selection* follows: Dark `#1F2A48 → #253155`, Light `#E3EBFF → #D6E2FF`, Mid Neutral Gray
     `#576572 → #374049`. Dark Graphite is unchanged. `accent/subtle` keeps its values.
  3. *Menu row.* On the hovered or keyboard-highlighted row the icon, the submenu chevron and the shortcut rise to
     `text/primary`; the label keeps its colour (`danger/default` for a destructive command) and the check mark
     stays `accent/default`. Lists that mark a row from the keyboard (code hints) use `MenuItem::highlighted`
     instead of painting their own fill.
  4. *Rails.* The empty part of a `Slider` rail and of a `progress` bar is `border/strong`. `bg/hover` is a state
     fill and is not used for parts of a control.
  5. *Dividers in Dark Graphite.* `border/subtle` `#2A2A2A → #323232`; it was 1.01:1 on `bg/raised`, so dividers in
     menus and dialogs could not be seen.
  6. The scrollbar track keeps `bg/hover` (it appears only while the pointer is over the scroll area); the idle thumb
     is about 1.7:1 on it, the hovered and dragged thumb at least 3:1.
  7. Not changed: the borders of Mid Neutral Gray (its surfaces lie on both sides of any border grey), and field
     boundaries in general, which stay as recorded under "Control boundaries".

### R-102 · Unified project script language lock and foreign-script policy in Document Properties, Document settings and Actions
- **Status:** answered (board `Script language — Document settings, Properties and Actions` is drawn in Figma in four themes, outline `panels-script-language.txt`, exported as `boards/png/script-language.png`)
- **Requested by / for:** project owner & implementation track (`gemini`), 14 November 2026 · unified scripting architecture (`T-314`)
- **Where:** `crates/neoflash-editor/src/panels/properties.rs` (`Properties — Document` when nothing is selected on Stage, `Publish` section around L1220), `crates/neoflash-editor/src/panels/document_settings.rs` (`Dialog / Document settings`, `Script` row at L414–429), and `crates/neoflash-editor/src/panels/actions.rs` (`Actions` toolbar language selector at L347–398); outlines `panels-inspector-document` / `document-dialogs` / `panels-scripting-panels.txt`.
- **Why:**
  1. Currently `Project` has no authoritative project-level `script_language`: `Document settings` (`⌘J`) shows `Script` disabled as `"Not available yet"`, `Properties — Document` shows no script language at all, and `Actions` allows switching `ScriptLanguage` per individual frame/object (`Frame 1 = AS2`, `Frame 2 = TypeScript`, `Frame 3 = AS3`).
  2. Mixing incompatible VMs (`AVM1` AS1/AS2 `_x`/`_alpha: 0..100`/`on(release)` vs `AVM2` AS3 `x`/`alpha: 0..1` vs `JS/TS`) in one project breaks runtime state, autocomplete/snippets, and `.fla`/`.swf` export (which require one unambiguous document script target).
  3. The owner decided to lock one authoritative script language at the project level, while preserving existing scripts written in other languages (never deleting user code) under an explicit project policy: either **skip** foreign-language scripts on compile/publish (with warnings), or **compile with warnings** where VM-compatible (`JS ↔ TS` on the ES runtime, `AS1 ↔ AS2` on AVM1; cross-VM scripts remain skipped with a warning).
- **Proposed UI / state:**
  1. *Properties — Document (`panels/properties.rs`):* in `Publish` (or a compact `Script` group right above `Publish`), add `Select` `Script` (`ActionScript 3.0`, `ActionScript 2.0`, `ActionScript 1.0`, `TypeScript`, `JavaScript`) plus the foreign-script policy control (`Checkbox` `"Skip scripts in other languages"` or `Select` `"Other languages: Skip / Compile compatible with warnings"`), with a `Small` / `Warning` count line when mismatched scripts exist in the document.
  2. *Dialog / Document settings (`⌘J`, `panels/document_settings.rs`):* enable the existing `Script` `Select` (220 pt), include the same foreign-script policy control, and show a `Warning` `InlineMessage` when changing `Script` in a project that already contains scripts in another language (stating that existing scripts are kept and skipped or compiled with warnings, never deleted). Include `script_language` in `Make default`.
  3. *Panel / Actions (`panels/actions.rs`):* lock new frame/source scripts to the project's `Script` language (replacing free per-frame language switching in the toolbar with a read-only language `Badge` or shortcut to `Document settings…`, and disabling the `Object` script target with a clear tooltip when the project language is `ActionScript 3.0`, `JavaScript` or `TypeScript`). When inspecting a legacy/imported script whose tag differs from the project language, show an `InlineMessage` above the editor naming the script's language, current policy (`Skipped` or `Compiled with warning`), and an explicit action to retag/adopt it if desired.
- **Answer:**
  1. *One language per project, in the classic place.* `Script` is a document setting, as in Flash. Options, in this
     order: `ActionScript 3.0`, `ActionScript 2.0`, `ActionScript 1.0`, `TypeScript`, `JavaScript` — plain names; the
     "· strict" suffix of the old dialog board is not used. The same value is edited in two places: `Document settings`
     (`⌘J`) and `Properties — Document ▸ Publish`. The new board supersedes the `Script` row of
     `Dialog / Document settings` on `Document — dialogs`.
  2. *The policy is one checkbox, not a second Select.* Under `Script`, with an empty label cell so that the box aligns
     with the Select: a `Checkbox` whose label names the language it affects — `Also compile ActionScript 1.0`
     (project ActionScript 2.0), `Also compile ActionScript 2.0` (ActionScript 1.0), `Also compile JavaScript`
     (TypeScript), `Also compile TypeScript` (JavaScript). Off: every script in another language is skipped when
     compiling and publishing. On: scripts in the named language are compiled, each with a warning; scripts in any
     other language are still skipped. Default: on. With `ActionScript 3.0` no such language exists: the checkbox
     stays visible, disabled and unchecked, reads `Also compile compatible languages` and carries the tooltip
     "ActionScript 3.0 has no compatible language" (R-088: nothing is hidden). The stored choice survives a change of
     language.
  3. *Count message.* While the document holds scripts in other languages (frame scripts, object scripts and source
     files are counted together), an `InlineMessage` follows the checkbox in both places, with the same text:
     "5 scripts are in other languages and stay in the document: 2 compile with a warning, 3 are skipped when
     publishing." Only skipped: "3 scripts are in other languages and stay in the document. They are skipped when
     publishing." Only compiled: "2 scripts are in JavaScript and compile with a warning." Singular: "1 script is …".
     Type `Warning` when at least one script is skipped, otherwise `Info`. No scripts in other languages — no message.
     In the dialog the message is computed for the values being edited, so the consequence is visible before OK;
     there is no separate confirmation.
  4. *Dialog / Document settings.* Enable the existing `Script` `Select` (220 pt) and drop "Not available yet". Rows
     after `Frame rate`: `Script` · checkbox row (empty 120 pt label cell) · message row (empty label cell, the
     `InlineMessage` fills the rest). OK applies language and policy together with the other settings in the dialog's
     one Undo step. `Make default` stores both.
  5. *Properties — Document ▸ Publish.* Order: target `Badge` · `select_row` "Script" · checkbox row (empty label
     cell) · `InlineMessage` at full width · Ghost `Publish settings…`. Each change is one Undo step, without a
     confirmation.
  6. *Actions toolbar.* The language `Select` (160 pt, after the target `Select`) is replaced by a `Badge` in the same
     place, vertically centred, with the same 4 pt before the divider. It shows the language of the script in the
     editor: `Neutral` when the script is compiled, `Warning` when it is skipped. Tooltip "Set in Document settings"
     with the shortcut `⌘J`. A new frame, object or event script is always created in the project language; the
     per-script choice and the remembered preferred language are removed. The Project files toolbar follows the same
     rule: the per-file language `Select` becomes this `Badge`, and `New class` offers only the project's ActionScript
     version (disabled with the reason "The project script language is <language>" for the other three languages).
  7. *Notice on a script in another language.* One row between the toolbar separator and the panel body, across the
     whole panel width: padding 6 × 12 pt, a 1 pt `border/subtle` line under it, an `InlineMessage` that fills the row
     and a Ghost `Button` at the right. Skipped — `Warning`: "This script is ActionScript 3.0. The project uses
     TypeScript, so the script is skipped when publishing." Compiled — `Info`: "This script is JavaScript. The project
     uses TypeScript; the script compiles with a warning." Button `Mark as <project language>`: it changes only the
     language tag of the script, never its text, in one Undo step; `Check script` then reports what does not compile.
     The word "Convert" is not used, because nothing is translated. The script stays fully editable; highlighting,
     code hints and `Check script` follow the script's own language. The notice cannot be dismissed and disappears
     when the languages match. A source file whose language comes from its extension gets the notice without the
     button.
  8. *Not taken from the proposal.* The `Selected object` target is not disabled for ActionScript 3.0, TypeScript or
     JavaScript: object scripts in those languages are an existing NeoFlash feature (owner decision of 9 November
     2026 — the instance `Actions…` route stays and non-classic handlers are labelled and exported honestly) and
     existing documents contain them. A separate policy `Select`, a confirmation dialog on language change and a
     shortcut button to Document settings in the Actions toolbar are not added either.
  9. *What the engine owes the interface.* Every skipped or compatibly compiled script produces one warning with its
     location in `Compiler errors` and in the publish report; opening it shows the script in Actions with the notice
     of item 7. A document saved before this setting must open with a visible result — its language chosen by the
     implementation track's migration rule, and the count message of item 3 whenever that rule leaves scripts in
     other languages. No script is ever deleted or rewritten by a change of language or policy.

### R-103 · Beta feedback: the `Bug?` chip on the Stage and the feedback dialog
- **Status:** answered (board `Beta feedback — Bug? chip and feedback dialog` is drawn in Figma in four themes, outline `panels-beta-feedback.txt`, exported as `boards/png/beta-feedback.png`)
- **Requested by / for:** project owner, 15 November 2026 · Beta 1 testing (`T-316`)
- **Where:** the Stage (bottom-left corner) and a new dialog.
- **Need:** a floating element at the bottom-left of the Stage that reads "Bug?" and opens a feedback form; four
  variants of the form — email, name and text · email and text · name and text · text only — each with a send button
  and the possibility to attach screenshots or other images.
- **Answer:**
  1. *Chip.* A pill of the same build as the Stage's Scene selector: 34 pt high, `bg/raised`, 1 pt `border/subtle`,
     radius 6, padding 8 × 12 pt, 6 pt gap, icon `i16::DEBUG` and the `NF2/Small` text "Bug?", no chevron. It sits in
     the bottom-left corner of the Stage area on the Scene selector's left edge (16 pt right of the vertical ruler,
     or of the Stage edge when rulers are hidden), 10 pt above the bottom edge, like the Zoom control. Hover:
     `bg/hover`. Tooltip "Send beta feedback". It floats over the artwork, does not scroll or zoom with it and takes
     keyboard focus in the normal Tab order. It is shown in beta builds only; a release build has no chip.
  2. *Dialog "Beta feedback"* (480 pt, standard dialog shell with the close button). Body, 12 pt between rows, all
     rows at full width: `Field` with the prefix "Email" · `Field` with the prefix "Name" · `TextArea`, six rows,
     hint "What happened? What did you expect?" · the list of attached images (absent while there are none) · footer
     Ghost `Attach image…` at the left, then `Cancel` · Primary `Send` at the right. A click on the chip opens it
     with the focus in the text.
  3. *Four variants, one layout.* They differ only in which of the two fields exist; order and sizes never change:
     email, name and text (314 pt high) · email and text (270 pt) · name and text (270 pt) · text only (226 pt);
     every attached image adds 32 pt. One variant is built into a given beta build; the user does not switch between
     them. The board shows the first variant with two images attached and the other three without.
     **Beta 1 ships the fourth variant — text only, with image attachments, no Email and no Name** (owner decision,
     15 November 2026). The other three stay on the board as alternatives and are not built.
  4. *Attached images.* `Attach image…` opens the system file dialog for PNG, JPEG, GIF and WebP, several files at
     once; pasting an image from the clipboard (`⌘V`) and dropping image files on the dialog attach them too. Each
     image is one 32 pt row under the text: icon `i16::BITMAP`, file name (`Body`, truncated in the middle when
     long), size (`Small`, `text/tertiary`) and at the right a Ghost `IconButton` `i16::X` "Remove" that drops only
     this row. A pasted image is named "Pasted image" with a number. At most five images of 10 MB each; a file over
     the limit or of another type is not added and an Error `InlineMessage` under the list names it and the reason.
     With five images `Attach image…` is disabled with the reason as its tooltip. The dialog does not take a
     screenshot by itself and shows no previews.
  5. *Rules.* Only the text is required: `Send` is disabled while it is empty, with or without images. Email and Name may stay empty; a
     filled Email that is not an address shows an Error `InlineMessage` under the field and keeps the dialog open.
     `Send` closes the dialog and shows the Success `Toast` "Feedback sent"; a failure keeps the dialog and its
     contents and shows an Error `InlineMessage` above the footer with the reason. `Esc` and `Cancel` close without
     sending; the typed text and the attached images are kept until the application quits. `⌘↵` sends.
  6. *What is sent.* Exactly the fields and the images the dialog shows. Where the feedback goes (service, transport,
     storage) is decided by the implementation track (owner decision, 15 November 2026); the dialog stays the same. If the build is to attach anything else (version, system,
     the open document), that needs a visible line in the dialog first — ask the design track.

### R-104 · Publish settings ▸ HTML5: explicit Render mode (Canvas / DOM) selector
- **Status:** delivered in T-540, 2026-12-12
- **Requested by / for:** implementation track (P2) · DL-03 / T-307 / T-311 (HTML5 DOM publishing mode)
- **Where:** `crates/neoflash-editor/src/panels/publish_settings.rs` (`Publish settings` dialog, `HTML5` section)
- **Need:** an explicit `Render mode` (`Canvas` / `DOM`) `Select` or `Segmented` control row in `Publish settings ▸ HTML5` (plus placement relative to `Profile`, `Runtime`, and `Acceleration`).
- **Why:** `HtmlPublishConfig::render_mode` (`HtmlRenderMode::{Canvas, Dom}`) works in `neoflash-export --render-mode dom` and `--headless export --target html5 --render-mode dom`, but in the locked `DL-03` dialog layout DOM mode can currently only be enabled by choosing `Profile: Web App · DOM` (`Balanced`), preventing GUI users from pairing `HtmlRenderMode::Dom` with other presets or runtime size levels such as `Web · Compact`, `Full`, or `Shared` without hand-editing CLI flags.
- **Checked:** `docs/DESIGN-SYSTEM.md` (`DL-03`), `interface/design-system/outlines/panels-dialog-publish-settings.txt`, `crates/neoflash-editor/src/panels/publish_settings.rs`.
- **Proposal (optional):** add a paired `Select` row `Render: Canvas | DOM` beside `Acceleration` (disabling `Acceleration` when `DOM` is selected, since `Acceleration` hints apply to the primary `<canvas>` host).
- **Answer:** HTML5 → Runtime has a segmented Canvas / DOM control alongside Acceleration. It leaves the size level intact, and DOM disables the Canvas acceleration selector. Checked at all three editor densities.

### R-105 · Timeline frame context menu hierarchy and bounded size
- **Status:** open
- **Requested by / for:** project owner, 5 November 2026 · Timeline regression follow-up (`T-353`)
- **Where:** Timeline frame context menu in `crates/neoflash-editor/src/panels/timeline.rs`; locked Figma file
  `BUz3pseopiuOg2Uiy3Fog7` and the owner's 5 November screenshots (16:16, 16:18, 16:19 and 17:21).
- **Need:** define the approved menu hierarchy, section order, submenu boundaries and bounded width/height or overflow
  behaviour for the full frame-command set.
- **Why:** the existing commands are functional, but the flat menu can become disproportionately large and obscure
  the Timeline. Implementation cannot regroup, resize or introduce submenus while the NF2 composition is locked.
- **Proposal (optional):** keep the most frequent frame actions at the first level and move coherent command families
  into named submenus, with an explicit maximum visible height and scrolling rule. The design track decides the exact
  grouping, labels and dimensions.
- **Answer:** *(pending design track)*

### R-106 · Compact `Used colours` and colour-replacement layout in `Swatches` and `Properties`
- **Status:** resolved (v3)
- **Requested by / for:** project owner, 18 November 2026 · follow-up to `T-386` (`Used colours` + `Only on stage`) and `R-094` (`T-387`)
- **Where:** `crates/neoflash-editor/src/panels/swatches.rs` (`Swatches` ▸ `Used colours`), `crates/neoflash-editor/src/panels/properties.rs` (Document `Properties` ▸ `Used colours` and multi-selection `Selection colours`); Figma file `BUz3pseopiuOg2Uiy3Fog7`.
- **Need:** a much more compact NF2 layout for the `Used colours` list and the batch colour-replacement controls (`From` → `To` replace + `Import palette…`) across all four themes.
- **Why:** each colour currently occupies two stacked rows (~52–60 pt: a full-width `Colour N` + `#RRGGBB` + `α %` row plus a second usage/select row), followed by four full-width stacked rows at the bottom (`From colour`, `To colour`, `Replace colour across project (JSFL)`, and `Import palette (.act, .clr, .ase)…`), taking excessive vertical space in both `Swatches` and `Properties`.
- **Checked:** `docs/NF2-REQUESTS.md` (`R-094`), `docs/DESIGN-SYSTEM.md`, `crates/neoflash-editor/src/panels/swatches.rs`.
- **Proposal (optional):** drop the redundant `"Colour N"` text prefix so each used colour fits on a single compact 28 pt row (swatch trigger + `#HEX` + compact usage count badge `2 stage · 1 lib` / `3×` + right-aligned `Select on stage` icon button), move `Import palette…` into the `Swatches` panel `⋯` header menu, and condense batch `From → To` replacement into a single inline `From [swatch] → To [swatch] [Replace]` bar or a collapsible sub-row. The design track decides the exact composition, spacing and tokens.
- **Answer (design track, 18 November 2026, `T-389` / v3):** resolved as part of design system v3
  ([DESIGN-SYSTEM.md › v3](DESIGN-SYSTEM.md#v3--density-aware-atoms-and-stable-layouts)). The section header row
  carries `Only on stage` (checkbox) and a ⋯ menu with `Import palette (.act, .clr, .ase)…`. Each used colour is
  **one** row of `control()` height: swatch chip (opens the colour popover; `Colour N` stays as its accessible
  name) · one compound `#RRGGBB` field with the alpha percent on its right side · usage text (`5 × text`) in a
  fixed right-aligned cell · `Select on stage` icon button. Replacement is one bar:
  `Replace [From chip] › [To chip] … [Replace all]`; the JSFL note moves to the button tooltip. The same row is
  used in `Swatches`, document `Properties` and multi-selection `Selection colours`. Eight colours take about
  250 pt in Normal, 200 pt in Compact and 180 pt in Classic Flash instead of about 480 pt. Figma: board
  `Panel / Properties — Document, Used colours` on the `v3 · <Density> · <Theme>` pages; builder `S.usedColours`
  in `interface/figma-plugin/v3/src/20-surfaces-a.js`. Implemented in `panels/swatches.rs`.
