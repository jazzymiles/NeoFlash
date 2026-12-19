# Roadmap

NeoFlash provides an open-source Flash-inspired studio in Rust for interactive websites, web applications, 2D games, and animation, with HTML5 + WebAssembly as its primary publishing target.

**[Beta 2 (`0.1.0-beta.2`)](https://github.com/jazzymiles/NeoFlash/releases/tag/v0.1.0-beta.2) ships Developer ID signed, Apple-notarized builds for macOS 15+ (Apple Silicon) and macOS 12+ (Intel), alongside Windows x64 and Ubuntu 24.04 x64 Technical Previews.** What already works today is recorded in the [detailed capability registry](progress/DETAILS.md), [ActionScript declaration audit](progress/ACTIONSCRIPT.md), and [compatibility matrix](COMPATIBILITY.md). This page tracks remaining product, runtime, and platform work.

## Remaining Product & Platform Work

| Area | Open work beyond `0.1.0-beta.2` |
| --- | --- |
| **Drawing & stage tools** | Predictive stroke-smoothing preview, multi-object group numeric skew, and richer direct Stage gestures for `Deco` / `Spray Brush` symbol templates (Merge & Object Drawing partial fill/stroke erasing with Round/Square brushes, `Ragged`/`Stipple`/`Hatched` stroke styles, calligraphic/artistic `Brushes` presets, and persisted IK `Bind` multi-bone skin weights & joint constraints already work). |
| **Timelines, text & media** | Lower peak memory during large project loads, OS-native IME candidate-window parity across platforms and richer HTML/CSS text authoring controls (OpenType `GSUB`/`GPOS` + UAX #9 Bidi complex-script shaping, `>100,000`-node element-patch Undo budgets, and dropped-frame Web Audio `Stream` resynchronization already work). |
| **Interactive web & ads** | Reduce peak memory for large single-file HTML publications. Reduce first-frame stalls on large nested movie loads and measure sustained frame delivery across browsers, viewport sizes and device pixel ratios. Validating `Criteo · HTML5 ZIP` and `Web Banner · Native` creatives against live hosted ad-exchange submission portals (offline IAB/Criteo/GAM creative validation, `tabIndex` DOM browse-order reordering, and canvas-island ARIA semantics already work). |
| **Code authoring & debugging** | Deeper cross-file static type-flow inference and exact attribution of deduplicated shared-handler occurrences in Source Maps. |
| **ActionScript & SWF conformance** | Extend SWF publishing to device sound profiles and verify more dynamic media paths. Expand bytecode and frame-construction parity across the SWF publisher, `SwfBytecodePlayer` and HTML5 `Loader`. Extend native video packaging to interleaved audio, multi-stream components and nested bundles. Expand SWF group compositing and cross-movie class isolation. Add external RTMP / Adobe Media Server gateway support (`SharedObject.getRemote` / `connect` currently synchronize over the self-hosted `neoflash-sync` WebSocket relay). |
| **Design & legacy import** | Variable-font axis interpolation on Figma imports, proprietary Illustrator plugin live-effect streams outside PDF 1.7 / Level 3 PostScript, and narrowing host font-metric / anti-aliasing residuals in multi-frame Adobe Animate visual comparisons (true-vector PDF/AI/EPS `ShadingType 4..7` & SVG2 `<meshgradient>` mesh gradients, nested `HORIZONTAL`/`VERTICAL`/`WRAP` Figma Auto Layout, and PSD fill/adjustment layers already work). |
| **Platform, accessibility & updates** | Production EV/OV Authenticode certificate provisioning & interactive physical Windows 11 x64 desktop sign-off (`Preferences ▸ Updates` one-click `Install and Relaunch` with `.rollback` recovery and `package-windows.ps1 -Sign` + `Install-NeoFlash.ps1` per-user setup scripts already work), broader non-Ubuntu Linux distribution certification, physical Wacom & Apple Sidecar hardware certification, spoken macOS VoiceOver verification, activating the optional Beta feedback endpoint, and wiring user-facing editor extensions and interface localization. |

<a id="as3-flash-player-foundations-first"></a>
## AS3: Flash Player Foundations First

ActionScript 2 (`1,236 / 1,238` Working) and ActionScript 3 (`4,162 / 4,164` Working) are tracked across the same eight Flash Player target areas (`0` Missing declarations in both languages; only 2 RTMP/FMS `SharedObject` declarations remain `Partial` in each). Deeper behavioral edge cases follow this priority order:

| Stage | Scope | Remaining conformance focus |
| --- | --- | --- |
| **1. Mathematics & numeric values** | `Math`, `Number`/`int`/`uint`, formatting, 2D `Point`/`Rectangle`/`Matrix` | Rare coercion/arity edge cases and historical player rounding switches. |
| **2. Objects, language & collections** | Classes, interfaces, `Array`, `Vector.<T>`, `Dictionary`, `String`, `Date`, `RegExp`, `XML`/E4X, `ByteArray` | Exotic prototype mutations, full PCRE backtracking parity, and full ECMA-357 E4X corner cases. |
| **3. MovieClip & timeline** | Multi-scene timelines, labels, nested clocks, `SimpleButton`, phased frame lifecycle | Streaming-progress edge cases and rare reentrant `goto` construction ordering. |
| **4. Display list, events & input** | `DisplayObjectContainer`, event phases, masks, `scrollRect`, `Stage` scale/align/fullscreen, keyboard/mouse/focus | Automatic keyboard tab ordering and focus-restoration edge cases. |
| **5. Graphics, bitmaps & effects** | `Graphics`, gradients, bitmap fills, `BitmapData` (incl. PNG/JPEG/JPEG-XR encode), 8 filter families, 14 blend modes + Pixel Bender `SHADER` | Exact Flash software-rasterizer pixel parity on subpixel strokes, noise seeds, and complex filter chains. |
| **6. Text & fonts** | `TextField`, `TextFormat`, `StyleSheet`, embedded TrueType/OpenType/WOFF1 fonts, Flash Text Engine (`flash.text.engine.*`), IME | Host-independent glyph metric parity with Flash's proprietary text rasterizer. |
| **7. Local sound & video** | `Sound`, `SoundChannel`, 2×2 `SoundTransform`, `SoundMixer`, progressive `NetStream` & `Video`, cue points | Sub-frame cue-point timing in browsers (pure-Rust Sorenson Spark, On2 VP6/VP6-Alpha, ScreenVideo v1/v2, and `.flv` decoding already work). |
| **8. External services & Player APIs** | `URLLoader`, `SharedObject` + AMF0/AMF3 `.sol` + `neoflash-sync`, `ExternalInterface`, `Loader` SWF, `Worker`, `Socket`, `ContextMenu`, `PrintJob`, `Camera`/`Microphone`, `Stage3D`, DRM | Browser sandbox boundaries (raw TCP sockets, OS binary self-update, hardware EME CDMs) and native RTMP/FMS servers. |

**Outside the Flash Player target (never counted in percentages):** AIR-only desktop/mobile APIs (`1,448` AS3 entries), Flex `mx.*`/`spark.*`, `fl.*` UI components, TLF `flashx.textLayout.*`, and external libraries (`37,990` AS3 and `1,069` AS2 entries) remain unscheduled far-future tracks unless priorities explicitly change. Note that JSFL (`docs/JSFL-COMPATIBILITY.md`) is authoring-time editor automation, not a published Player runtime API.

## Principles & Validation

- Compatible open-source algorithms may be adapted into the shared Rust core with preserved licenses and pinned provenance (`docs/*-PROVENANCE.md`, `THIRD_PARTY_NOTICES.txt`); complete third-party ActionScript engines are never embedded.
- Unsupported content produces actionable, located diagnostics rather than silent omission.
- Compiler and unit tests alone do not establish user-visible completion: editor workflows require desktop verification and HTML5 features require real browser verification ([verification record](VERIFICATION.md), [known issues](BACKLOG.md)).
