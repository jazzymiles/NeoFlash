# Verification record

## Beta 3 (`0.1.0-beta.3`) Platform & Hardware Matrix

Current contracts and test-backed declaration statuses live in the [compatibility matrix](COMPATIBILITY.md), [capability registry](progress/DETAILS.md), and [ActionScript audit](progress/ACTIONSCRIPT.md) (`docs/progress/actionscript-audit.json`). Raw logs, screenshots, and notarization/package manifests remain local under ignored `target/artifacts/`.

| Platform | Tested hardware / runner | Verified scope |
| --- | --- | --- |
| **macOS 15+ · Apple Silicon (`arm64`)** | Apple Silicon Mac (macOS 15.8 Sequoia, Metal, Rust `1.99.1`) · GitHub Actions `macos-15` | Full `scripts/check.sh` & `--release` suites (`2,328` Rust/egui tests, `213` Node/WASM tests, `98` script fixtures, `27` workflows, `260` release / `72` ordinary Chrome publish cases, Firefox BiDi `10/10`, Safari 27.2 HTML5 matrix, paired A/B performance gate), live NF3 Dark/Light/Mid Neutral Gray/Dark Graphite GUI authoring, Developer ID signing, Apple notarization & Gatekeeper launch (`build 605`–`649`). |
| **macOS 12+ · Intel (`x86_64`)** | **MacBook Pro 15" Retina Mid 2015** (`MacBookPro11,4`, Quad-Core Core i7-4770HQ, Intel Iris Pro `Metal GPUFamily macOS 1`, macOS 12.7.6 Monterey) · Rosetta 2 on macOS 15 | Live desktop Metal GUI launch (verifying the `wgpu` indirect-call validation fix on Tier-1 Argument Buffer GPUs), `2880×1800` Retina Metal single-window (`76.0`–`102.7 FPS`) & 4-viewport multi-window (`84.3 FPS`) rendering, `1.0x`/`1.5x`/`2.0x` Retina physical-pixel cursor & Stage hit-testing accuracy (`< 0.5 px` / `< 1e-4 pt`), `60,000`-shape Merge remerge (`350.6 ms`) & `1,000`-layer Timeline (`2.63 ms/frame`), native `NSPasteboard` multi-flavor vector clipboard parity, standalone `minos 12.0` `x86_64` `ffmpeg`/`ffprobe` `VideoToolbox` H.264/HEVC (`nv12`)/ProRes (`-allow_sw 1`) & VP9/AAC/Opus transcoding, HTML5/SWF/PDF/MP4 export, Developer ID signing & Apple notarization. |
| **Ubuntu 24.04+ · Linux x64 (`amd64`)** | **Bare-metal Intel Retina laptop** (`MacBookPro11,4` `2880×1800` HiDPI, Ubuntu 24.04.5 LTS, X11/Wayland, Vulkan/GLES) · Ubuntu 24.04 ARM64 + Rosetta VM · GitHub Actions `ubuntu-24.04` | `.deb` package install/remove (`libc6 >= 2.39`, desktop launcher, `.nflash` MIME) and portable `.tar.gz`, live GUI authoring, XWayland HiDPI Chrome `Test Movie`, empty-`PATH` static-codec `ffmpeg`/`ffprobe` round trips, full workspace Rust/WASM/A-B CI suite. |
| **Windows 10/11 · x64 / ARM64** | **Bare-metal Windows 10 Pro x64** (`MacBookPro11,4`, Core i7-4770HQ, Intel Iris Pro 5200, `2880×1800` Retina HiDPI) · **Windows 11 24H2 ARM64 VM** (UTM, DX12 native `arm64` & `x86_64` emulation) · GitHub Actions `windows-2022` (MSVC + DX12 WARP) | Portable & per-user `Install-NeoFlash.ps1` launch, hardware DirectX 12 & OpenGL 3.3+ (`WGL`) GUI rendering (`93.8 FPS` dual-window Retina), 150%/200% HiDPI multi-window cursor/dock/layer-drag verification, private Win32 anonymous-pipe Chromium `Test Movie` CDP debugger, headless CLI/JSFL batch authoring, empty-`PATH` `ffmpeg`/`ffprobe` H.264/HEVC/VP9/Opus/MP3 round trips, HTML5 & SWF export, full Windows workspace Rust/WASM/A-B CI suite (interactive physical Windows 11 x64 desktop sign-off remains open). |
| **Flash / Animate & SWF oracles** | Adobe Animate 24.0.16 & 27.0.1.5 · JPEXS FLA Convert 3.0.0 · 310 upstream Ruffle Flash Player `test.swf` + `output.txt` suites | `21/21` public FLA/XFL corpus multi-frame visual + behavioral parity (`examples/fla-corpus/VERIFICATION.md`), `105/105` nonempty private legacy FLAs opened (`104/105` inline + `105/105` `OversizedFlaBundle` byte-exact `.fla` reconstruction), 7 FLA/XFL export profiles, and `310` 1:1 Flash Player trace reference movies. |

## Linked movie workflows (12 December 2026)

- A precompiled FP8 chain loads `chapters/start.swf`, then `./sub/next.swf?v=1` and `../last.swf`. In a clean folder Ruffle visited all three in order. The linked binaries matched their sources byte for byte. Switching the computed chapter between `start` and `last` worked with the same explicit file selection. The [companion tests](../crates/neoflash-export/src/swf/companions/tests.rs) also exercise conflicts, cycles and an unrelated same-named resource.
- Two overlapping movies loaded level 2 before level 1. Three clicks on named inner clips produced the same blue/red/blue sequence in Canvas, DOM and FP8 in Ruffle as the top level was hidden, the lower one unloaded and the upper one restored. Handlers directly on the level roots fired in HTML5 but did not fire in the Ruffle check. Use a named child MovieClip for this interaction across both targets.
- [Loader tests](../web/tests/swf-loader.test.cjs) cover first-frame variables, context overrides, separate level lifetimes, hit testing and Restart. The [video tests](../web/tests/swf-video-stream.test.cjs) cover seeking, VP6 alpha, cancellation and diagnostics. A separate 72-frame, 320 × 240 Spark SWF used one output surface. Seven nonsequential seeks matched the corresponding linear frames.
- In Chrome, both 640 px and 960 px previews exposed the full delivery total. The embedded byte count matched the single document and the sum of generated folder files including the ownership manifest. The offline 300 × 250 Moon Tide creative played without external requests. Its reported ZIP size matched the 7,964-byte archive.

## Historical Subsystem Audits (October–November 2026)

The sections below preserve scoped revision-specific observations (originally recorded **27–28 October 2026** and extended by targeted November audits) referenced by ADRs and `docs/progress/actionscript-audit.json`. They describe only their named revisions and workflows; later features are governed by the current test suite and [compatibility matrix](COMPATIBILITY.md).

<a id="automated-checks"></a>
## Automated verification

The shared local and CI checks run on pinned Rust `1.99.1` and Node `22.23.5`. They cover formatting and strict Clippy, native Rust behavior, the macOS paste adapter, actual WASM and browser-host execution in Node, emitted-script fixtures, project workflows, public FLA corpus integrity, export preparation and demo export. Earlier failed gates and their affected reruns do not constitute an uninterrupted all-green pass.

Use `./scripts/check.sh` for ordinary verification. It runs every HTML5 publish scenario with a representative size
profile and covers Full, Balanced, Compact and Shared across AS2 and AS3. It also checks estimate accuracy with
representative settings and every audio policy. Use `./scripts/check.sh --release` before releasing a candidate.
It adds every HTML5 scenario × size profile combination and the complete font, template, scaling, acceleration and
preview HUD permutations. The release command includes the ordinary regression checks.

Both commands generate the browser fixtures during the Rust suite in a fresh directory under `target/artifacts/`.
Chrome consumes that same directory and writes its report there. Firefox retains its separate engine and
protocol checks. The commands run the following stages in order:

```sh
python3 scripts/design-lock.py                       # NF2 design lock
python3 scripts/editor-api-index.py --check          # Actions toolbox / code-hint index
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
./scripts/build-web.sh                               # WASM runtime
NEOFLASH_PUBLISH_GATE_DIR="$publish_gate_dir" cargo test --locked --workspace # Rust and fresh publish fixtures
cargo test --locked -p egui-winit --lib neoflash_paste_tests
python3 scripts/check-fla-corpus.py                  # public FLA corpus imports and refusals
node --test web/tests/*.test.cjs scripts/check-fla-examples.cjs scripts/tests/*.test.cjs
node crates/neoflash-script/tests/execute.mjs        # emitted-script fixtures
node crates/neoflash-script/tests/project-execute.mjs  # every project workflow family, incl. sound-playback and media-netstream
python3 -B -m unittest discover -s scripts/tests -p 'test_browser_batch.py'
cargo run --locked -p neoflash-export -- --demo --output target/artifacts/demo
node scripts/verify-as-publish-gate.mjs --input-dir="$publish_gate_dir" # Chrome with this run’s Rust output
```

Deliveries that change ActionScript or product status also run `python3 scripts/progress.py --write-reports`, `python3 scripts/progress.py --check` and `python3 -m unittest discover -s scripts/tests -p 'test_progress*.py'`. After a concrete project-family failure, `NEOFLASH_WORKFLOWS=id1,id2 node crates/neoflash-script/tests/project-execute.mjs` selects affected families (for example `NEOFLASH_WORKFLOWS=sound-playback`); that selection is not a complete delivery check. Browser and native UI behavior still require direct observation. The Metal dependency's `block 0.1.6` future-compatibility notice was not a current compilation error.

Outside `check.sh`, a direct `cargo test` typechecks all authored AS examples and exports a smaller sample.
`node scripts/verify-as-publish-gate.mjs` can still generate and run the full Chrome matrix on its own.
The opt-in `as2_and_as3_example_suites_validate_compile_and_publish_cleanly` test in
`packet7_examples_and_express5` remains available through `--ignored --exact` for deliberate example generation
or artifact export. Normal validation checks the checked-in examples in the shared publish gate.

The full check defaults `CARGO_INCREMENTAL=0` so delivery runs do not retain large incremental compiler caches;
set `CARGO_INCREMENTAL=1` explicitly when repeated local edits justify them. Direct Cargo commands keep their
normal settings and debugging information is unchanged. Workflow tests build each compatible native exporter or
compiler tool once per Node process, then execute it for every fixture; no cross-run executable cache is trusted.
That shortcut accepts only empty Cargo configs or the repository's exact macOS deployment-target setting.
Other configs in the working directory, its ancestors or `CARGO_HOME`, and custom target/runner settings,
use ordinary `cargo run` so Cargo retains control of their execution environment.
Unknown or repeated `NEOFLASH_WORKFLOWS` IDs fail before the shared preparation work.

Ordinary cartoon regressions check scene evaluation, morphs, sound commands, masks and Lottie/preview output in
automatically removed temporary directories. They never rewrite authored `examples/**/*.nflash` or encode a full
movie just because a previous export was deleted. For deliberate artifact generation, set
`NEOFLASH_EXPORT_EPISODE3_MEDIA=1` when running the `midnight_express_episode_3_starlight_morph_cartoon` export test
to produce MP4/GIF (MP4 requires FFmpeg). Set `NEOFLASH_EXPORT_CARTOON_HTML5=1` after `scripts/build-web.sh` to export
the cartoon tests with the real browser runtime. Requested artifacts go under
`target/artifacts/generated-examples/`. The top-level `dist/` directory is reserved for current platform
applications/installers and their checksums, not verification output.

The preview Output tests count each emitted line in a browser burst, including lines reported as suppressed. A controlled-clock test separately verifies the 5,000-lines-per-second limit and delivery in the next time window.

### Safari HTML5 deployment checks

On a Mac with Safari Remote Automation enabled, run `node scripts/verify-beta1-browser-matrix.mjs --require-safari`. The command exports the same interactive movie in four configurations. Safari and Chrome open Full, Balanced and Compact directly from disk and Shared over loopback HTTP. The report under `target/beta1-browser-matrix/report.json` records individual results for each browser and profile.

The movie exercises authored graphics, embedded WASM, frame scripts, a button, an editable text field, audio and video. The browser supplies real pointer and keyboard input. In a narrow window the first press can unlock audio and reflow the status panel. The stage waits until the gesture ends to apply its new viewport size.

### Firefox HTML5 compatibility gate

`scripts/verify-firefox-html5-gate.mjs` (`web/tests/firefox-html5-gate.test.cjs`, `T-324`) drives real headless Firefox over native WebDriver BiDi (`--remote-debugging-port=0`, zero external npm dependencies, isolated disposable profile) with Firefox's default `security.fileuri.strict_origin_policy = true` across 10 scenarios (`Full`, `Balanced` and scripted/scriptless `Compact` `file://` bundles plus `Shared` loopback HTTP bundles in both `Canvas` and `DOM` modes). Each run asserts AS2 and AS3 nested `MovieClip` timelines, BiDi pointer hover/click stage coordinates, `TextField` focus/selection/replacement typing, embedded `@font-face` glyph pixels, user-gesture `AudioContext` unlock, bundled and HTTP `206 Range` MP4 `Video` pixels, `URLLoader`/`LoadVars` payloads (and graceful `IOErrorEvent`/`onLoad(false)` handling under strict `file://` origin isolation), `#restart` state reset, and non-BFCache `pagehide`/`unload` RAF/observer/media teardown with zero console, page, rejection or network errors. Missing Firefox fails closed unless `NEOFLASH_ALLOW_MISSING_FIREFOX=1` is explicitly set for headless non-Firefox CI runners.

### NF2 v2.25 four-theme integration

The 10 November 2026 `T-207` design export resolves four named public themes: Dark, Light, Mid Neutral Gray and
Dark Graphite. The documentation/token generator completed with JSON groups `dark`, `light`, `mid_neutral_gray` and
`dark_graphite`; the generated Mid Neutral Gray `color/bg/app` value is `#505050`, while Dark Graphite uses
`color/bg/app = #171717` and `color/timeline/grid = #2E2E2E`. Its public CSS, gallery, export and screenshot slugs are
`dark`, `light`, `mid-neutral-gray` and `dark-graphite`. Generator Python syntax, export-plugin JavaScript syntax,
source JSON parsing and in-memory four-theme table/gallery probes passed.

Focused Rust coverage checks exact palette identity rather than reducing all dark-class palettes to egui's Dark
slot, essential text/timeline contrast in every theme, preference serialization and legacy names, Preferences live
preview with Cancel restoration and Save persistence, gallery/screenshot slug parsing, and the portable Help/Reference
edition's active-theme inheritance, four-theme CSS cycle and script-free output. This evidence establishes token
generation, selection, persistence and semantic-palette wiring. It does not by itself establish pixel parity,
native menu interaction, every panel state, VoiceOver, IME or mixed-DPI behavior. Direct visual acceptance requires
1920 × 1080 native captures and representative panel captures in all four themes compared with the matching final
Figma exports. The generated PDFs and gallery verify reference layout only, not application interaction.

### Dense vector and post-delivery regression

The 9 November 2026 `T-176` audit completed one uninterrupted `./scripts/check.sh` pass with local loopback enabled.
It included the 905-file NF2 lock, strict workspace Clippy, all workspace Rust tests (including 150 core, 488 editor
and 44 export library tests), the 21-case public FLA corpus, 125 Node/WASM host tests, 97 emitted-script/actual-host
fixtures, every project workflow family, the five browser-batch checks and the demo HTML5 export. Harness-declared
browser and UI documentation tests remained explicitly ignored. The private legacy survey imported 105 of 106
documents; the remaining input was an unrecognized container. The release-only private legacy sample test passed.
No native visual comparison was rerun because this audit did not change the locked NF2 presentation.

The release Merge movement benchmark retained exact IDs, contour count and area while remerging 60,000 transformed
rectangles in 141.61 ms on the recorded Apple Silicon host. A preceding audit reached 99,967 rectangles in 277.58 ms;
that is the largest benchmark document below the current 100,000-expanded-node validation budget, so 200,000
independent Stage objects remain intentionally outside that document contract. The HTML5 high-vertex stress scenario
also completed its 60-frame guarded workload within the shared check. These synthetic results establish the guarded
workloads, not a universal frame-rate guarantee.

### Stage grid and main-menu controls

`stage_view_tests` covers independent Show/Snap state, immediate repaint, drawing/moving with one Undo,
Dynamic/Static selection through real popover input, disabled manual colour in Dynamic, lossless saved RGBA and
legacy preference loading. The shared grid family checks 8–2000% zoom, unequal axis spacing, pan and symbol
registration origins, while preserving the document, history and configured snapping step. The UI canvas family
checks both major and minor dynamic-line contrast across sampled RGB page colours. `snapping::tests` checks
priority across moving-selection anchors. `panel_tests::menu_bar_toggles_live_state_without_changing_the_document`
opens all eight main menus and checks View/Control/Window toggles, panel visibility and document preservation.

Native macOS checks cover Light theme on the dark demo, Dark theme on a white page, a grey page, the mode
selector/manual-colour enabled state and Dynamic at 10% zoom. Automatic contrast is page-based; matching
foreground artwork with Over objects, intentional transparent Static colours and sub-point Static axes are
explicit limits. Menu checks are not end-to-end acceptance of every command, audible sound or display setup.

<a id="timeline-scenes-sound"></a>
### Timeline, scenes and sound

Automated coverage: `crates/neoflash-core/tests/timeline_tweens.rs` (shape/motion/guided tweens, Orient to path, range edits, Synchronise symbols, the example document and playback of the imported FLA corpus), `tests/timeline_sound.rs` (every sync mode, loops, seek, stop-all, nested clips), `tests/frame_labels.rs` (scene flattening and scene-aware goto), the editor's `timeline_*_tests.rs` and `stage_view_tests.rs` modules, `web/tests/as2-timeline.test.cjs` (two scenes through the real WASM player in AS3 and AS2), `web/tests/wasm.test.cjs` (timeline sound commands) and the `sound-playback` workflow family (Stream offsets, loop restart and `stopAllSounds`/`SoundMixer.stopAll()` through the shipped host with an injected AudioContext). These tests do not establish audible quality, real browser decoding beyond MP3/WAV, Safari, stream behaviour when a browser drops frames, or pixel identity of in-between frames with Flash.

## Open findings and scoped fixes

| Finding | Recorded status and boundary |
| --- | --- |
| `FAMILY-HARNESS-001` | An unlocated aggregate-page `MutationObserver.observe` exception remains unresolved. Clean standalone examples or zero dashboard alerts do not close it. |
| `TRANSFORM-AS2-RGB-001` | AS2 `ColorTransform.rgb` silently stores a custom field without changing the tint in the checked revision; the adjacent `.color` path works. |
| `RESOURCE-FIXTURE-INPUT-001` | The resource example's overlaid label blocks its GET control; clicking the uncovered rectangle works. A general pointer regression was not established. |
| `LINKED-AS2-HOST-ERROR-001` | The checked AS2 missing-link host error escapes authored `try/catch`; the valid linked workflow passes separately. |
| `IMAGE-OBSERVATION-001` | Later image-pipeline logs were unavailable while screenshots/accessibility observations still showed completed actions. Missing logs are not zero-error evidence. |
| Native Sources / `D-008` | Source-specific feedback was implemented after the older detached-Actions finding; live Sources editing, feedback, Undo and reopen acceptance remain pending in this record. |
| `FAMILY-INPUT-001` | The shared mouse guard failed at `01f1381` and `a05a08d`. The observed mouse route was corrected and accepted at `a3fedc3`; this is not universal pointer conformance. |
| `AMF-TYPED-CATCH-001` | Malformed AMF escaped `catch(Error)` at `eddcc30`. The narrow codec-boundary correction was independently accepted at `c10e19e`; native error classes/error IDs remain unverified. |

Other recorded gaps include AS2 defaults/Number/owner-aware behavior, the first unresolved nested linked-target miss in the pointer example, and a clipping-example label overlap. These observations are historical evidence, not a fresh assessment of subsequent code.

<a id="web-container-and-navigation-workflow"></a>
## Web page integration

Real HTML buttons called AS3/AS2 callbacks, Canvas controls called receiver-preserving page functions, and native GET/form POST plus response-free sends produced actual local HTTP receipts. Restart recreated callbacks and the page controls without duplicate activation. Automated actual-WASM checks separately covered returned records, callback replacement/removal and stale wrappers.

The existing `publish-parity-polish` browser family checks an authored startup Error in real Chrome Canvas and DOM
exports while a host reset also fails: the error retains its original identity and authored frame/line, emits one
primary diagnostic, and Restart resumes repeated frame execution. The same Canvas flow checks an ExternalInterface
callback error alongside a renderer failure. Controlled host/WASM families cover hostile thrown values, original
text-measurement exceptions, failed child-mount promises, multiple-resource cleanup, stale callbacks and pending
audio decode reservations. The Firefox publication gate verifies repeated pagehide/unload teardown without a
second flush of disposed storage. These checks establish bounded recovery behavior, not full Flash exceptions.

Cross-origin policy, popup defaults, other engines, native authoring and complete exception/coercion behavior were not verified. See [ADR 0033](decisions/0033-web-container-integration.md).

<a id="independent-pointer-verification-of-01f2261"></a>
<a id="pointer-drag-and-targeting-workflow"></a>
## Pointer dragging and targeting

Audit `POINTER-HTML5-20261027T1113Z`, revision `01f2261`: actual drags exercised an invisible hit-area margin, parent-space limits, child/disabled modes, AS2 outside release and fresh Restart. The AS3 parent was unrotated, the AS2 parent was −4°, and both used unit scale. Shape-versus-bounds checks and a refused negative-width constraint accompanied working drags. Source handlers explicitly called `stopDrag`; release alone was not shown to terminate dragging.

Linked-card body clicks and keyboard activation passed, but an initial nested-target miss remained unresolved. Native cursor effects, arbitrary transforms, active-capture Restart, lockCenter, reparent/detach cancellation, precise glyph/alpha/filter hits, touch and pen were not independently accepted. Controlled-host capture/cursor tests are supplementary. See [ADR 0032](decisions/0032-pointer-drag-hit-testing.md).

<a id="independent-video-verification-of-f42ad94"></a>
<a id="file-video-and-local-stream-workflow"></a>
## Video playback

Audit `VIDEO-HTML5-20261027T1042Z`, revision `f42ad94`: a four-second H.264 clip with silent AAC reached AS3-created and AS2-authored Video views. Real controls verified metadata, pre-completion pause, seek, resume, completion, post-completion Close retaining frames, AS3-only clear and Restart during HTTP playback. Screenshots confirmed retained paused/final frames and changed seek/resume frames.

T-137 separately exercised an imported-style `TimelineVideoSpan` with no script-created `NetStream`. The ordinary
export/actual-WASM host received the original bundled MP4 bytes, created a decoder for the full authored placement
path, advanced to 0.1 s at 10 fps, paused, retired its Blob after leaving the span and created a fresh decoder on
Restart. Native Chrome then showed changing H.264 frames before activation while the media remained browser-muted;
Pause held frame 23/40 and Restart resumed from frame 2/40. This establishes the embedded authored-video publication
path, not audible output, native editor decoding, external/progressive deployment or codec breadth.

This short complete file does not establish audible output, precise synchronization, large-file transport, arbitrary codecs, active-close/rebinding races, smoothing, complex masks/transforms/filters or native Video authoring. See [ADR 0031](decisions/0031-video-streams.md).

`T-327` plus the `T-333` contract correction (`web/tests/media-netstream.test.cjs` and `crates/neoflash-script/tests/media-netstream.mjs`) extends automated Node/WASM and headless Chrome `Canvas` + `DOM` verification to non-RTMP `NetConnection(null)` + `NetStream.play(url, start?, len?, reset?)` file playback across AS3 (`attachNetStream`) and AS2 (`attachVideo`): single-frame `len == 0` freeze, bounded `len > 0` clip completion, Adobe-compatible `reset == false`/`0`/`2` append and `reset == true`/`1`/`3` reset behavior, `NetStream.Play.Switch` on ordinary playlist changes with cumulative `time`, progressive HTTP `206 Range` and `data:` URI `bytesLoaded`/`bytesTotal`, `302` redirects, MP4 `chpl` and WAV `cue ` `onCuePoint` delivery, `receiveAudio`/`receiveVideo`, disposed-stream quota release, explicit `NetConnection.Connect.Rejected` / `NetStream.Play.StreamNotFound` diagnostics for excluded `rtmp*://` URLs, Web Audio `StereoPannerNode` and 2×2 `ChannelSplitter`/`Gain`/`ChannelMerger` `SoundTransform` matrix routing across `SoundChannel`, `NetStream`, `Sprite`/`MovieClip` and AS2 `Sound`, `Sound.isURLInaccessible` CORS enforcement (`SecurityError #2122`/`#2121`), and zero leaked `<video>`/`<audio>` elements, `Blob` URLs or `fetch` sockets after `close()` and `#restart`. `play2` has a bounded local-file transition path but no FMS/RTMP adaptive stream switching; reset `2`/`3` do not aggregate stream messages; progressive `bytesLoaded` is estimated from buffered time; the tests prove `currentFPS` zero/nonzero gating rather than numeric delivered-rate accuracy; and `receiveVideoFPS` records/gates delivery at zero but does not throttle positive frame rates. Live RTMP/RTMFP servers, camera/microphone capture and unverified third-party codecs remain outside scope.

<a id="independent-classpackage-verification-of-6687ced"></a>
<a id="source-class-access-and-package-workflow"></a>
<a id="independent-function-verification-of-11a59df"></a>
<a id="source-function-arguments-and-command-workflow"></a>
## Classes, packages and functions

Audit `CLASSES-HTML5-20261027T1007Z`, revision `6687ced`: visible component workflows verified separate base/derived private state, protected/package collaboration, dynamic enumeration/public JSON, bounded sealed refusals, positive import/final use, distinct AS2 inherited-private behavior and Restart. Rejected final overrides, wildcard ambiguity, every namespace/signature collision and complete reflection/static initialization were not independently accepted.

Audit `FUNCTIONS-HTML5-20261027T0914Z`, revision `11a59df`: corrected Default/Batch/Borrow controls verified optional/rest/supplied arguments, tested ordinary versus bound receivers, arity refusals and Restart. An added `arguments.length` probe had changed the initial fixture's allow-extra contract; the corrected result does not erase that altered probe. Complete VM global scope, prototypes/reflection, dynamic Function construction and arbitrary receiver/coercion combinations remain outside the evidence. See [class/package decisions](decisions/0030-class-packages.md) and [function decisions](decisions/0028-source-function-arguments.md).

<a id="independent-image-pipeline-verification-of-6f4f66a"></a>
<a id="bitmapdata-image-pipeline"></a>
<a id="independent-image-loader-verification-of-039afe6"></a>
<a id="runtime-loader-and-moviecliploader-image-batch"></a>
## Bitmap processing and image loading

Audit `IMAGE-PIPELINE-HTML5-20261027T0943Z`, revision `6f4f66a`: the initial source/tint oracle, captured/round-trip/loaded PNG equality, bulk cursor/word checks and partial `setPixels` EOF path were observed. Later palette phases and Restart have screenshot/accessibility evidence, but full PNG traces exist only for the initial phase. Unavailable later logs do not support repeated full-byte comparisons or a whole-run clean-console claim.

Audit `LOADER-HTML5-20261027T0709Z`, revision `039afe6`: embedded PNG, HTTP JPEG, snapshotted `loadBytes`, metadata/event order, replacement/unload, detached-image re-adoption, input and Restart were observed. Held HTTP responses produced no stale callbacks after close→Restart or Restart. Pending HTTP close **alone** remains needs review because Restart intervened; progress-event delivery was not observed.

Exact color/raster conversion, every Matrix/ColorTransform/clip combination, active text capture, non-normal blends, SWF/GIF loading, application domains, complete garbage-collection/reentry semantics and native bitmap authoring remain outside these checks. See [image-pipeline](decisions/0029-bitmap-image-pipeline.md) and [Loader](decisions/0024-runtime-image-loading.md) decisions.

<a id="independent-filter-verification-of-5395375"></a>
<a id="runtime-display-filter-batch"></a>
## Filters

Audit `FILTERS-HTML5-20261027T0844Z`, revision `5395375`: Blur, Glow, DropShadow and ColorMatrix visibly affected complete vector/text/bitmap cards. Alternate/clear/restore/Restart states, copied settings, unchanged shared source pixels, source clicks and excluded halo clicks were observed. Separate renderer-adapter checks cover cache/clip ordering, not browser pixels.

Filtered native editing, actual browser mask/scroll combinations, HiDPI/performance/cache exhaustion, every flag/coercion and exact Flash kernels were not verified. This run does not accept later BitmapData filtering work. See [ADR 0027](decisions/0027-runtime-display-filters.md).

<a id="independent-forms-verification-of-c10e19e"></a>
<a id="text-input-focus-and-saved-form-batch"></a>
## Text input and saved forms

Audit `FORMS-HTML5-20261027T0811Z`, revision `c10e19e`: actual first-click focus, typing/paste, user-only restriction/length limits, multiline UTF-16 selection, Tab transfer, cancellable input, AS3 events and AS2 Selection/change callbacks were observed. Programmatic replacement bypassed user-only filters. Save/reload/Restart retained values; active Restart removed the editing control and discarded the observed unsaved edit. Clearing the named save restored defaults.

The malformed-AMF regression reached generic typed `catch(Error)` with its cursor and input unchanged, closing `AMF-TYPED-CATCH-001` only for that codec boundary. Full EOFError/errorID fidelity is not established. IME, password/selectable modes, complex clipping/occlusion/transforms, all Unicode boundaries, reentrant focus, complete keyboard/accessibility and native input-field authoring remain unaccepted in that historical pass. See [ADR 0026](decisions/0026-text-input-and-focus.md).

`T-326` plus the `T-333` contract correction (`web/tests/text-graphemes-ime.test.cjs`, `crates/neoflash-core/tests/text_field.rs`, `neoflash-editor` `stage_text_edit::tests::t326_*` and `clipboard_tests::t326_*`) verifies maintained UAX #29 extended grapheme cluster navigation, selection clamping, `Backspace`/`Delete`, `replaceText`/`replaceSelectedText` and `maxChars` without splitting Cyrillic/Latin combining marks (`e\u0301`, `и\u0306`), Japanese kana + dakuten (`か\u3099`), Hangul, Indic conjuncts, modern Adlam combining marks, regional indicators or ZWJ emoji (`👨‍👩‍👧‍👦`, `🏳️‍🌈`) across native Stage, Node/WASM and headless Chrome HTML5 (`Canvas` + `DOM`). It also verifies mixed `TextFormatRun` preservation across typing, IME composition preedit/commit/cancel (with `0` Undo steps on cancelled compositions and coalesced `1`-Undo Stage sessions), `useRichTextClipboard` / Stage rich Copy-Cut-Paste (`restrict` before `maxChars`), read-only desktop `TextField.textInteractionMode`, the non-bubbling host/user `textInteractionModeChange` event contract, cancelable AS3 `TextEvent.TEXT_INPUT` (`preventDefault()`) + `Event.CHANGE`, user-only AS2 `TextField.onChanged`, SFNT/TTC (`ttcf`)/WOFF1 `cmap` Format 4 and Format 12/13 `Font.hasGlyphs`, and clean `#restart` teardown in `Canvas` and `DOM` modes. No real mobile/context-menu route currently switches `textInteractionMode` to `SELECTION`, and unresolved/device fonts use a conservative printable-scalar fallback rather than exact glyph inspection; complex-script OpenType GSUB/GPOS shaping, OS-specific IME candidate windows and VoiceOver accessibility are not claimed.

<a id="independent-storage-and-amf-verification-of-eddcc30"></a>
<a id="sharedobject-persistence-and-amf-value-batch"></a>
## Saved data and AMF

Current bounded SOL coverage uses five unchanged public Flash/Ruffle files with pinned hashes and license in `crates/neoflash-core/tests/fixtures/sol/`. Rust AMF/SOL and the host AMF/SOL family cover native reference tables, aliases, sparse indices, dates/XML/ByteArrays, malformed/size limits and transactional recovery. The existing publication-parity browser scenario exercises actual Chrome file input, completed Blob download/re-import and browser persistence after reload/Restart. The saved-game family covers the compiled AS2/AS3 extension calls. Vector/Dictionary/IExternalizable, automatic Flash-storage discovery and RTMP server synchronization remain excluded.

Audit `STORAGE-AMF-HTML5-20261027T0728Z`, revision `eddcc30`: Save/reload/Restart, two pathname scopes and clear preserved bounded AS2/AS3 graph values. Aliases/cycles, selected special values and nested bytes survived; AS2 and AS3 clear retain different data-object identity behavior. An independent byte reader decoded the fixture's AMF0/AMF3 streams and trailing UTF data.

The original malformed-read fixture failed because a raw string escaped `catch(Error)`; its separate `catch(*)` positive control did not fix or erase that failure. The later forms record provides the scoped correction. Broad AMF interoperability, typed/externalizable/XML/Vector/Dictionary reconstruction, native `.sol`, remote synchronization, real quota denial, concurrent tabs and all secure/localPath variants were not accepted. See [ADR 0025](decisions/0025-shared-objects-and-amf.md).

<a id="independent-clipping-verification-of-05d5d43"></a>
<a id="runtime-masks-and-scroll-rectangles-batch"></a>
## Masks and scroll rectangles

Audit `CLIPPING-HTML5-20261027T0652Z`, revision `05d5d43`: vector masks with even-odd holes, copied integral scroll rectangles, visible/excluded clicks, AS2 direct-object `setMask`, retained linked-card state and Restart were observed. Self-mask and fractional-scroll refusals left a working scene. Screenshot and coordinate comparisons supported the observed restoration/offset behavior.

The outer parent viewport edge was not isolated independently. Source reuse/retirement, budgets, arbitrary reentry, exact edge pixels, full accessible clipping, alpha/bitmap/text masks and animated source timelines remain outside this acceptance. See [ADR 0023](decisions/0023-runtime-masks-and-scroll-rectangles.md).

<a id="independent-graphics-verification-of-08f1d9c"></a>
<a id="gradient-graphics-and-shared-path-batch"></a>
## Runtime Graphics

Audit `GRAPHICS-HTML5-20261027T0619Z`, revision `08f1d9c`: linear/radial fills and strokes, independent copied paint, Vector/cubic paths, real input, reparent/detach lifetime and Restart were observed. Unsupported reflect spreading and incomplete path data produced diagnostics beside the positive scene. `drawRoundRectComplex` is a NeoFlash extension and supplies no Adobe catalogue promotion.

The accepted gradients use pad/RGB. Other spreading/interpolation, all focal cases, alpha hits, exact stroke/raster behavior, resource limits and native gradient authoring were not accepted. Bounds remaining unchanged after an error do not prove complete command-buffer atomicity. See [ADR 0022](decisions/0022-runtime-gradient-graphics.md).

<a id="independent-e4x-verification-of-5be13d9"></a>
<a id="e4x-selectors-editable-targets-and-literal-batch"></a>
<a id="independent-xml-verification-of-f4fcb71"></a>
<a id="xml-parser-dom-and-xmllist-batch"></a>
## XML and E4X

Audit `XML-HTML5-20261027T0545Z`, revision `f4fcb71`: exact embedded XML bytes, AS2 DOM and AS3 tree copy/mutation/serialization, Unicode and expanded namespaces produced the expected visible catalog and Restart state. Fifteen serialized logical trees matched independent parsing. AS2 `parseXML` had failure-only evidence; direct `XML.setChildren` was not established by delegated XMLList use. An unqualified handler probe was inconclusive.

Audit `E4X-HTML5-20261027T0608Z`, revision `5be13d9`: bounded selectors, XML/XMLList literals, ordered interpolation, targeted creation, Namespace/QName selection and content-preserving ambiguous-write refusal were observed. Twenty-four logical structures matched independent parsing. Corrected handler access established a narrow typed XML bridge; it does not rewrite the earlier inconclusive result.

Pretty-print setters, direct methods not invoked, full filters/default namespaces/dynamic names, multi-parent/descendant writes, XML equality/addition and historical parser/coercion behavior remain unverified or unsupported. See [XML](decisions/0020-xml-tree-and-language-facades.md) and [E4X](decisions/0021-e4x-references-and-literals.md) decisions.

<a id="independent-typed-collection-verification-of-6396fd0"></a>
<a id="typed-collections-and-enumeration-batch"></a>
<a id="independent-transform-verification-of-852c8b7"></a>
<a id="runtime-transform-and-colortransform-batch"></a>
## Typed collections and display transforms

Audit `TYPED-COLLECTIONS-HTML5-20261027T0525Z`, revision `6396fd0`: specialized Vector models, identity-keyed Dictionary, JSON public getters and AS2 record enumeration produced the expected inventory. Recycled cards retained listeners and identity; fixed/bounds/type refusals accompanied working controls and Restart. Weak-key GC, arbitrary mutation/order/reentry, other specializations and native enumeration remain outside the evidence.

The bounded coordinator review [COORD-AS3-FOUNDATIONS-20261028](progress/reviews/as3-foundations-20261028.json) extends this same inventory workflow with numeric Class aliases/limits and bound formatting, dynamic property visibility, public source-class reflection without getter execution, and dense Array insertion/removal. Actual exported WASM/Canvas in the in-app browser showed totals 13, 16 and 17 with formatted roots 3.61, 4.00 and 4.12; object/reflection indicators remained true and Restart restored the initial inventory and history. The shared project runner collected all 24 families; a TextField newline expectation was corrected from LF to the established CR result, then only the affected family was rerun successfully. Source fingerprints and the working-tree/coordinator boundary are in the review. Native/interface/bytecode reflection, sparse mutation and full VM/rounding conformance are outside this evidence.

The follow-up [COORD-AS3-OBJECT-IDENTITY-20261028](progress/reviews/as3-object-identity-20261028.json) covers ordinary source-class Class aliases, prototype/constructor links, inherited/unrelated isPrototypeOf results, valueOf identity and default short labels with preserved custom overrides. The same exported inventory displayed `identity true` initially, after two actions and after Restart. Its shared regression collection passed 140 Rust tests, 91 emitted-script fixtures, 25 project workflows and 63 web tests. These observations are scoped to the captured AS3 implementation; later shared-tree Button changes are not independently accepted by this review.

[COORD-AS3-ARRAY-TIMELINE-20261028](progress/reviews/as3-array-timeline-20261028.json) covers shared Array Class identity and captured push/pop/splice/slice/sort/map methods in the same inventory export. Two browser actions produced sorted queues `4,5,7` and `5,6,6` with doubled results `8,10,14` and `10,12,12`; the Array indicator stayed true and Restart restored the initial queue. Captured `sortOn`, getter/override boundaries and call/apply receiver retention also have adapter or actual-WASM host evidence, distinguished per declaration. The captured combined source passed the WASM build, Clippy, 140 Rust tests, 91 emitted-script fixtures, all 25 project workflows and 63 web tests. This remains a bounded partial profile; no original Flash differential execution is claimed.

Audit `TRANSFORMS-HTML5-20261027T0502Z`, revision `852c8b7`: affine/skew preservation, world-pose-preserving reparenting, independent bitmap tints, alpha visibility/hits, copied values and Restart were observed. World matrices agreed with independent arithmetic. AS2 `.rgb` failed silently while `.color` worked (`TRANSFORM-AS2-RGB-001`). Exact rendering, every transform combination and native editing were not established. See [collections](decisions/0019-typed-collections-and-enumeration.md) and [transforms](decisions/0018-runtime-display-transforms.md) decisions.

<a id="independent-data-processing-verification-of-7ed1605"></a>
<a id="date-regexp-and-json-data-processing-batch"></a>
## Dates, JSON and regular expressions

Audit `DATA-HTML5-20261027T0452Z`, revision `7ed1605`: embedded JSON, RegExp/String processing and public getter serialization produced a visible report. AS2/AS3 numeric UTC dates advanced across selected leap-day, year and month boundaries, with nine AS3 timestamps matching an independent UTC oracle; Restart restored the report.

Local calendar/DST, parsing/locale, full PCRE behavior/backtracking limits and arbitrary JSON class/coercion semantics were not verified. Native RegExp serialization required an explicit replacer. Later syntax additions do not inherit this check. See [ADR 0017](decisions/0017-data-processing-builtins.md).

<a id="independent-audio-verification-of-d8f580a"></a>
<a id="scripted-sound-channels-and-silent-browser-decoding"></a>
## Audio

Audit `AUDIO-HTML5-20261027T0429Z`, revision `d8f580a`: embedded AS3 and HTTP AS2 MP3 loading used native browser decoding and source completion. Zero-volume channels demonstrated the distinct repeat-count profiles, transform copies/refusals, Stop and Restart during active playback. A separate native-browser/offline probe verified bounded PCM decoding and silent output; it is supplementary evidence.

Audible quality/pan, WAV native decoding, nonzero offsets/gain, precise clocks, pending-decode races, full mixing, streaming and native timeline audio were not accepted. Later ID3/linkage additions receive no automatic acceptance. See [ADR 0016](decisions/0016-scripted-audio.md).

<a id="independent-text-layout-verification-of-fba17ae"></a>
<a id="text-fields-uniform-formats-and-shared-layout"></a>
<a id="independent-bitmap-verification-of-1bd0e3c"></a>
<a id="bitmap-resources-and-shared-pixel-buffers"></a>
## Text layout and shared bitmaps

Audit `TEXT-LAYOUT-HTML5-20261027T0409Z`, revision `fba17ae`: dynamic AS2/AS3 fields showed width-driven wrapping/alignment at unchanged object scale, independent current/default uniform formats, copied values, content-preserving mixed/range refusals and Restart. Browser metrics are not a Flash font oracle. Rich/mixed runs, portable fonts and live native text authoring were not accepted; later input has its own record.

Audit `BITMAP-HTML5-20261027T0345Z`, revision `1bd0e3c`: exact PNG bytes and selected decoded samples supported shared-view painting, independent clone/copy/scroll, AS2 attachment, disposal and Restart. Direct AS3 construction had only a negative diagnostic and remained needs review. This record does not establish JPEG, alpha-hit, general rasterization or later filter/encode behavior. See [text](decisions/0015-text-fields-and-layout.md) and [bitmap](decisions/0014-bitmap-pixels.md) decisions.

<a id="independent-resource-and-loading-verification-of-c39a29e"></a>
<a id="portable-resources-and-data-loading-batch"></a>
## Portable resources and HTTP data

Audit `RESOURCES-HTML5-20261027T0323Z`, revision `c39a29e`: version-3 embedded text/form/binary bytes were preserved without HTTP requests. Actual GET/POST/sendAndLoad requests retained repeated values and headers, updated visible data and produced useful missing-URL diagnostics. Held responses after close or Restart produced no obsolete callbacks within the observed race.

The resource-label hit limitation remains `RESOURCE-FIXTURE-INPUT-001`. Direct-file opening was not accepted for this resource workflow; cross-origin CORS, redirects, all historical event/error contracts and native Library/Undo/clipboard remain unverified. See [ADR 0013](decisions/0013-portable-resources-and-loading.md).

<a id="independent-linked-movieclip-and-interface-verification-of-798e28b"></a>
<a id="linked-movieclip-and-as3-contract-batch"></a>
<a id="independent-dynamic-display-and-binary-verification-of-2b5deff"></a>
<a id="dynamic-display-graphics-and-bytearray--27-october"></a>
## Linked timelines, interfaces and dynamic display

The current `runtime_lifecycle`, `display_family` and exported `as3-frame-lifecycle` families cover one-frame visits across AS1/AS2/AS3, continuing child clocks, late EXIT_FRAME initialization, direct Stage routes, ancestor-removing constructors and sibling retirement with AS3 listeners and AS2 onUnload. Real Chrome `publish-parity-polish` checks one-frame root/authored/linked scripts, detached identity, late initialization and Restart in Canvas and DOM. Existing `runtime_masks`, `dynamic_display` and `clipped-scene` scenarios retain the bounded vector/painted-mask and retirement evidence. These checks do not certify all Flash ordering or an original-player differential comparison.

Audit `LINKED-INTERFACES-HTML5-20261027T0243Z`, revision `798e28b`: linked AS3 MovieClips had independent authored children/clocks/counts, retained state across detach/reattach and reset on Restart. AS2 `attachMovie` exposed its initObject during construction. Interface/accessor controls preserved independent models and showed nominal conversion/getter-only refusals. Full initial frame-action ordering was not established. The invalid AS2 missing-link case exposed `LINKED-AS2-HOST-ERROR-001` separately from the positive workflow.

The same [Array/timeline review](progress/reviews/as3-array-timeline-20261028.json) covers local MovieClip label/playback/loaded-frame metadata, FrameLabel values and a single unnamed Scene. Browser observations include nearest versus exact labels, keyboard stepping, detach/reattach and true copied/typed/read-only indicators. The final linked export also showed `_up`/`_over` button labels, a frozen label with increasing mouse-event/click counts while disabled, restored transitions when enabled and fresh state after Restart. Automated core/host scenarios cover `_down`, drag-out/release-out/cancel, stale references and per-clip playback independent of preview pause. Complete frame phases, event ordering, keyboard button activation, automatic tab ordering, streamed content and authored multiple scenes remain outside this evidence.

[COORD-AS3-SCENE-LIFECYCLE-20261028](progress/reviews/as3-scene-lifecycle-20261028.json) adds bounded `stopAllMovieClips` and `removeChildren` evidence to that linked workflow. The browser stopped the nested scene, removed exactly two cards (17 children to 15), restored them with working click handlers and reset with Restart. The later source passed a fresh WASM build, the integrated core lifecycle test, three compiler project tests, nine display/Stage tests and Clippy; the earlier full shared-suite passes remain attached to their earlier snapshot. Authored/Loader-owned range refusal, identity retention and unrelated clock behavior are automated evidence. Removal events occur after the atomic batch; native per-child reentrant timing remains unsupported. The review records a transient post-restore readout observation without assigning a diagnosed cause.

Audit `DYNAMIC-BINARY-HTML5-20261027T0220Z`, revision `2b5deff`: runtime cards retained Graphics, state and listeners through reparent/order/detach, ignored input while absent, and restarted fresh. A cycle refusal preserved the observed graph. ByteArray numeric/UTF copying, cursor behavior and the Unicode packet repeated after Restart; EOF/compression diagnostics accompanied working output. Compression, external byte-layout interoperability and native EOFError fidelity were not established. See [display graph](decisions/0012-runtime-display-graph.md) and [project-program](decisions/0011-project-programs-and-browser-families.md) decisions.

<a id="independent-geometrytimer-verification-of-ed3c39b"></a>
<a id="geometry-and-timer-family--27-october"></a>
<a id="independent-as2input-verification-of-a3fedc3"></a>
<a id="as2-project-classes-and-classic-input--27-october"></a>
<a id="independent-collectionstext-verification-of-a05a08d"></a>
<a id="array-string-and-plain-text-families--27-october"></a>
<a id="independent-family-verification-of-01f1381"></a>
<a id="integrated-project-display-and-event-families--27-october"></a>
## Timers, project classes and initial input

Audit `GEOMETRY-TIMER-HTML5-20261027T0152Z`, revision `ed3c39b`: four callbacks moved a marker through the expected typed geometry, completed once and restarted without an abandoned-session tick. Singular inversion and negative delay diagnosed beside the positive workflow. Positive `Matrix.invert`, public Timer reset/stop and exact scheduling were not independently exercised.

Audit `AS2-INPUT-HTML5-20261027T0140Z`, revision `a3fedc3`: project inheritance/imports, separate instance fields, shared static state, mouse/key callbacks and Restart were observed. The shared mouse guard correction restored the tested AS3 class and Stage capture/target/bubble routes. Logical resize and legacy listener removal were not browser-accepted.

Audits `COLLECTIONS-TEXT-HTML5-20261027T0120Z` (`a05a08d`) and `FAMILY-HTML5-20261027T0057Z` (`01f1381`) preserve earlier bounded class, geometry, keyboard, collection and text results alongside the reproduced mouse failure. They do not represent complete-package acceptance. The initial data-to-text profile does not establish every Array/String method or later rich text. Native Sources editing/Undo/reopen remained pending.

<a id="observed-desktop-checks"></a>
<a id="selection-and-free-transform-increment"></a>
## Desktop authoring and transforms

Native macOS checks observed the classic layout and system fonts, rectangle drawing with Undo, text creation, F8 symbol conversion, Save, Actions editing/checking, Library entry, nested scrubbing and onion skin. The saved document contained the new text and symbol.

Headless editor gestures additionally cover Pen/Pencil/Subselection, cross-layer selection, free transforms, reflected/group operations, snapping, cancellation, grouped Undo and frame/tool/view changes. Geometry tests cover compound holes and transformed primitive bounds. These do not replace live native observation: Pen/Pencil/Subselection, V/Q gesture combinations and Accessibility-panel interactions remained pending for their respective builds. Full UX, VoiceOver, IME, multi-display and performance acceptance is not claimed.

<a id="script-and-preservation-regressions"></a>
<a id="clipboard-increment"></a>
<a id="control-flow-solid-contours-and-paste-intent--27-october"></a>
## Clipboard, control flow and binary preservation

Automated compiler/host checks cover closures, recursion, hoisting, shadowing, typed arguments/returns, structured exceptions and visible trace delivery. Binary tests exercise truncated records, exact byte retention, references/ownership, budgets and actionable unsupported boundaries; a deterministic malformed-input probe found no panic in its sampled inputs. These tests establish bounded preservation, not complete binary-document conversion or visual fidelity.

Clipboard model/runtime/editor checks cover nested symbol closure, timelines/scripts, identity remapping, collisions, atomic validation, centered/in-place paste and text-field ownership. Actual macOS Copy/Cut/Paste, menu routing, cross-document transfer and native Save/Open were observed after the initiating-key modifier fix. Actions text operations preserved artwork; Safari Test Movie exercised the exported recovery handlers and Restart. An earlier foreign clipboard value was not reproducible, so exhaustive clipboard timing/platform conformance is not claimed.

The strict solid-contour adapter accepted a small subset of inspected Flash 3 shape candidates and diagnosed the rest. Candidate-level success did not enable editable binary FLA import. See [clipboard](CLIPBOARD.md) and [import boundaries](IMPORTS.md).

<a id="native-workspace-increment--27-october"></a>
## Native workspace

The pressure drawing family drives real stage touch/pointer phases in both themes, tests draft purity, pen-up width, cancellation, unchanged mouse width, save/open geometry, validation and one Undo. The native adapter checks sample order, UI scaling, focus loss, overflow and a missing release; core geometry checks transformed gap thresholds, sparse sweeps, curves and invalid-input budgets. The same editor family covers masked gap rejection and partial erasing, retained fills/gradients/groups and full removal with Undo. A saved taper was inspected in native Dark/Light and an in-app-browser HTML5 export, including Pause/Restart without console errors. This does not establish physical tablet/driver behavior, pressure calibration or access to the still-undesigned gap/eraser controls.

The 28 October authoring batch added ten tools, Modify commands, Align/Transform/Color panels, compact timing fields and Button/Graphic controls. One shared core/editor pass covered the existing families; an outdated default-panel visibility expectation was corrected and rerun alone. A later clipboard review found and fixed version inference for grouped/skewed artwork; only its existing round-trip family was replayed for the affected group, affine and easing cases. Workspace Clippy, Rust/WASM packaging and standalone HTML5 export passed. No authoring test families were added.

Native observations confirmed FPS/duration coupling with unchanged frame count, Brush with Undo, the Align controls, dragging an Align tab into a native floating window, returning it through Dock Top, and importing a PNG through the File menu onto the Stage. Finder-to-Stage dragging and dragging back between separate windows did **not** produce confirmed acceptance in this session. The routing model supports edge/tab/group destinations, but that is not evidence that every native gesture works. Drops on floating panels now receive explicit Stage guidance.

The exported authoring example ran in the in-app browser: a Button called AS2 and AS3 click handlers, satisfied `is SimpleButton`, and accepted a click in its invisible Hit margin. Graphic Loop/Play once with a starting frame and Restart were observed; no browser errors were recorded. This is a bounded linked/authored Button workflow, not arbitrary SimpleButton state-object API coverage. The local Flash CS4 book informed tool, group, symbol and panel behavior; implementation limits remain in [Workspace controls](WORKSPACE.md).

Native checks observed persistent detached Actions/Dark theme, accessible Check Script controls, F9 reopening/focus, docking, readable Light theme, compact Timeline footer reachability and synchronized scrolling in a large authored fixture. Detached tool choice and text selection/clipboard state survived docking in their checked build.

Native authoring checks also observed importing a local PNG onto the Stage, drawing with separate fill/stroke alpha and stroke width, layer-column resizing, drag reordering, custom layer-outline color, resizing the docked Timeline by its edge, and detaching Library by its header. A saved project reopened with its reordered layers and outline setting. Its ordinary HTML5 export displayed the embedded PNG and translucent drawing with solid artwork despite editor outlines, advanced frames and paused without runtime errors. Font fallback and embedded-resource notices remained visible.

Headless checks cover preferences/recovery, visibility/focus, contrast, clipboard viewport routing, native-window tab/split models and stable layout. Finder-to-Stage dragging and every cross-window docking destination still need direct native acceptance. A child-window startup panic was corrected by initializing accessibility before showing the child. Physical monitor relocation/disconnect, VoiceOver speech, IME and complete desktop accessibility remain unverified. Later dock/tab/split implementations do not inherit these earlier observations.

<a id="observed-html5-checks"></a>
<a id="vector-path-increment"></a>
<a id="authored-semantics-and-preview-scale"></a>
## Browser rendering, keyboard controls and preview scale

Actual **Chrome** checks observed nested animation, Pause, object Click scripts and Restart. Vector examples verified Bézier strokes, compound/even-odd/concave fills and transformed path input. The manual Canvas path suite exercised winding, transparent fills, curves, closing strokes, caps and caller-transform independence; Node tests separately cover cache budgets. This does not establish exhaustive geometry/performance or native drawing gestures.

The shared accessibility families (`web/tests/accessibility.test.cjs`, `dom-layout-and-portability.test.cjs`, `dom-publish-mode.test.cjs`, `runtime.test.cjs` and `stage.test.cjs`) cover native/scripted focus, live names and roles, explicit Tab eligibility, clearing metadata, silent/simple descendants, stable and replaced lifetimes, and stale-control cleanup. The real Chrome publication fixture checks both Canvas and DOM, including the accessibility tree, Full/Compact/Shared packages, HTTP and local files, forms, Enter activation and Restart. Native AccessKit families verify selected search results and polite/assertive atomic notifications without focus theft; direct macOS observation covers search filtering, selected results and command activation. These checks do not verify VoiceOver speech, full native Stage/Timeline semantics, independent DOM browse ordering or complete raster-island semantics.

Chrome keyboard checks observed named buttons, one activation per Enter/Space, retained focus during animation, disabled/image semantics and focus scrolling. A narrow viewport showed the complete fixed stage in Fit and a scrollable full-size stage at 100%; Pan moved the viewport without firing scripts. A separate in-app-browser check included 200% focus scrolling and Fit reset. Full VoiceOver, physical touch and cross-engine accessibility remain unverified; fixed-stage scaling is not responsive layout authoring.

A later native Test Movie opened and exercised one local export in **Safari**. That specific check does not verify every standalone resource/media workflow or clean-machine typography. Export packaging tests establish embedded WASM and local scripts; that historical acceptance did not exercise font embedding.

<a id="real-fla-to-html5--27-october"></a>
## Real FLA import and HTML5

The Animate comparison uses one five-frame nested classic tween with labels and frame scripts. On a licensed Animate host, generate the AS1, AS2 and AS3 variants in a new directory, run its `author.jsfl` in Animate, wait for `ORACLE_DONE` in Output, then run `capture.jsfl` and compare the captured results:

```sh
python3 scripts/verify-animate-oracle.py prepare target/artifacts/animate-oracle --editor target/debug/neoflash-editor
# Run the two generated JSFL commands in Animate between prepare and check.
python3 scripts/verify-animate-oracle.py check target/artifacts/animate-oracle --editor target/debug/neoflash-editor
```

The check compares RGBA frames from FLA and XFL authoring views, script traces and frame checksums from Test Movie, and frames after reimporting Adobe-saved AS3 FLA and SWF files. Animate 24.0.16 converts AS1/AS2 authoring documents to AS3 when opening them. Test Movie exercises the original FP8 AVM1 publications directly and the FP10 AVM2 publication plus both Adobe-republished AS3 movies.

The public Ruffle CS6 `goto_label` FLA exercises duplicate names, label case and a blank tail in an independent seven-frame scene. Its upstream SWF and the FP8 SWF republished from the editable import produce the same 17-line reference trace in Adobe Test Movie (Flash Player 35.0.0.61). The HTML5 publication also reproduces the trace after Restart. Native preview now reproduces the 17-line companion trace. The original SWF and a movie republished from its FLA are separate test subjects.

The FP8 and FP10 writers also publish a scenario that modifies a computed property through functions with side effects, exercises `do…while` with `break` and `continue`, and uses bitwise assignments. The standalone Adobe Flash Player Debugger 35.0.0.60 and native preview each emit the same six lines, `14, 3, 2, 5, 2, 4`. The AVM2 writer marks backward loop targets for Adobe bytecode verification.

For a per-file comparison with Python 3.11 or later, stage copies of the pinned corpus and run the generated `corpus.jsfl` in Adobe Animate. The comparison samples the first, middle and last distinct frame of every scene. It records RGBA differences separately from editable scene structure and companion SWF traces. Reports include the source and tool hashes. Generate everything under an ignored output directory.

```sh
cargo build --locked --release -p neoflash-export --example compare_fla_corpus
python3 scripts/compare-fla-corpus.py prepare target/artifacts/adobe-corpus
# Open target/artifacts/adobe-corpus/corpus.jsfl in Animate and let the capture finish.
python3 scripts/compare-fla-corpus.py compare target/artifacts/adobe-corpus
```

Adobe Animate 27.0.1.5 opened all 21 pinned inputs. Across 42 authoring frames the stage size, frame rate, background and scene durations agreed in every document. Seven frames matched pixel for pixel, covering all samples in four documents. With `AuthoredScene::evaluate_editable_stage_with_filters` (freezing independent `MovieClip` clocks at frame `0` on the static authoring stage while keeping `Graphic` symbols synchronized, compositing display-subtree `FilterSpec`s and all 14 `BlendMode`s, excluding pure unfilled stroke contours from `LayerRole::Mask` coverage, and reporting `editable_stage` separately from `scripted_playback` in `compare-fla-corpus.py`), the mean absolute RGB error after compositing onto each document's stage background improved from `1.37` to `1.28` on a 0–255 scale (`0` regressions > `0.01`). Remaining examples show font hinting, bitmap sampling and shape-tween contours, while `scripted_playback` flags the 5 documents (`8` frames) where runtime `MovieClip` clocks or scripts intentionally diverge from static authoring scrubbing. Eighteen documents matched on scene structure. Two XFL imports use an extra key to represent a blank tail, and the CS4 motion scene stores 60 sampled poses for two authored spans. All five companion SWFs with published Flash Player traces reproduced them in native preview.

The historical collection contained 105 nonempty documents and one empty file. Animate and NeoFlash opened all 105 documents. Across 107 scenes and 179 sampled frames the stage settings, background and scene durations agreed. Scene structure matched in 94 files. Twenty-four RGBA frames were exact, covering all samples in eight documents. The mean absolute RGB error over the composited frames improved from `16.16` to `12.39` (`-23.3%`, `38` frames improved, `0` regressions > `0.01`), while `scripted_playback` identified 45 documents (`71` frames) with runtime `MovieClip`/script timeline divergence from the static authoring stage. Remaining differences include host font metrics, text antialiasing and complex legacy raster/effect composites. Independent playback traces are available for the five pinned public companions. Of 68 same-name private SWF companions, 67 had matching dimensions, frame rate and frame count. Their source revisions remain unestablished.

A direct Animate check agreed with the imported eye and lock states on 118 root layers across 14 historical sources. A two-color XFL fixture checked both hidden-layer publish settings in Animate, NeoFlash and the WASM runtime. The hidden root square stays off in the timeline view. The placed symbol's hidden square follows the publish setting, and editing the symbol itself respects its eye state.

Three static SWFs also have independent Flash Player PNGs for nonsequential and duplicate gradient stops. For the nonsequential case, preserving the visible spans in Flash file order reduced the mean absolute RGBA channel difference from 87.31 to 1.71 on the 0–255 scale. [Flash Player reference images](https://github.com/ruffle-rs/ruffle/pull/23059)

For an authoring comparison, render the imported project with `ImageExportOptions.runtime_capture = false` and compare against Animate’s seven timeline PNGs. Both renderers clear the last two frames. On the five visible frames the square’s edges differ at 84 or 169 of 220,000 pixels per frame, including a one-pixel width difference on frames two and four. The ordinary image-export setting captures scripted playback, which can visit a different frame from the authoring playhead.

Importer regressions guard fragmented text/CDATA preservation, namespace shadowing and unsupported metadata. This proves one real FLA workflow, not generic binary FLA/SWF conversion or complete ActionScript compatibility. See the [public corpus](../examples/fla-corpus/README.md) and [import limits](IMPORTS.md).

<a id="html5-correctness-visibility-placement-and-numeric-profiles--27-october"></a>
## Visibility, replacement and numeric profiles

Actual **Chrome** and in-app-browser checks observed Boolean visibility removing pixels/hit targets while clocks continued, retained hidden state, fresh nested symbol-replacement state, accepted hidden-layer publishing and fresh placements after imported blank gaps. AS2 `parseInt("0777")` returned 511, AS3 returned 777, and bounded AS3 `toFixed` precision/refusals preserved adjacent custom-function behavior.

Additional visibility coercion diagnostics were checked in Chrome. Unsupported inputs produced contextual errors; the AS2 host-error boundary was not treated as complete typed exception support. Reference expectations were documentation-based, with no original Flash execution. Safari/Firefox, complete owner/type contracts and universal event ordering were not accepted by these checks.

<a id="legacy-corpus"></a>
<a id="artifacts"></a>
## Legacy inspection and build boundaries

Local corpus inspection recognized FLA/SWF signatures, accepted a bounded set of compound containers and retained typed timeline/shape/reference data with explicit partial-graph boundaries. Unsupported payloads, shared/cyclic edges and unread suffixes remained diagnosed or preserved. Inspection counts are not editable-import compatibility; binary-document conversion remained blocked in that profile. Private corpus content and derived artwork were not published.

<a id="beta-1-release-acceptance-and-tablet-boundary"></a>
## Beta 3 (`0.1.0-beta.3`) release acceptance, golden examples, tablet event pipeline and accessibility smoke

Run [`./scripts/check.sh --release`](#automated-checks) on the candidate before distribution packaging.

Ordinary local macOS packaging is intentionally narrower than release acceptance: `./scripts/package-macos.sh`
creates and verifies only the self-contained Apple Silicon `dist/NeoFlash.app`. ZIP, DMG, corresponding-source and
checksum gates run only for an owner-authorized complete release through
`./scripts/package-macos.sh release --beta-release`; notarization consumes that complete release set. An app-only
build must not be reported as a complete Beta release package.

Build 702 (`v0.1.0-beta.3`, following Beta 2 build 666 at `98aaa637` and Beta 1 build 605 at `d1d529a1`) distributes Developer ID signed, Apple-notarized apps and disk images for Apple Silicon and Intel alongside Windows x64 and Ubuntu 24.04 x64 Technical Previews. The extracted ZIP apps and the disk images carry stapled tickets. Run `xcrun stapler validate /path/to/NeoFlash.app` and `spctl --assess --type execute --verbose=4 /path/to/NeoFlash.app` to check a downloaded app. [Packages and checksums](https://github.com/jazzymiles/NeoFlash/releases/tag/v0.1.0-beta.3)

Automated Beta 1 verification (`t278_beta1_help_golden_examples_and_accessibility_smoke` and `t235_tablet_pressure_tilt_consecutive_strokes_eraser_switch_undo_and_save_reopen`) covers:

- **Built-in Help, Scripting Reference and offline Browser HTML:** All 19 chapters (`0..10` Authoring Help, `10..19` Scripting Reference) and portable `file://` HTML exports across all four NF2 themes (`Dark`, `Light`, `Mid Neutral Gray` and `Dark Graphite`) emit zero `<script>` tags and agree with public docs on the **NeoFlash `0.1.0-beta.3`** release identity for **macOS 15+ Apple Silicon, macOS 12+ Intel plus Windows/Linux x64 Technical Previews**, user-confirmed updates, `.nflash` backups, bug reporting, bundled media-helper locations, included licence evidence, corresponding-source/checksum files and platform limits.
- **Windows/Linux portable packages:** The manual Technical Preview workflow builds the Windows x64 ZIP on `windows-2022` and the Linux x64 tar.gz and .deb on `ubuntu-24.04`, verifies internal and external SHA-256 manifests, runs the packaged FFmpeg/FFprobe codec profile with an empty `PATH`, boots the packaged WASM runtime, and captures DX12 WARP plus Linux X11/Vulkan and Wayland/GLES startup screenshots. The Ubuntu package check installs with APT, verifies the desktop launcher, project MIME type and payload hashes, opens a project through the installed command under X11, then removes the package while retaining the project. Physical Windows 11 desktops, other Linux distributions, AppImage and signed Windows distribution require separate checks.
- **Representative golden examples and public FLA round-trip:** Authoring & tweens (`examples/animation/timeline-tweens.nflash`), text & input (`examples/ui-and-text/text-form.nflash`), timeline sound (`examples/video-and-audio/timeline-sound.nflash`), video (`examples/video-and-audio/video-playback.nflash`), interactive AS2/AS3 mini-apps (`examples/as2/08-interactive-arcade-miniapp.nflash`, `examples/as3/08-interactive-arcade-miniapp.nflash`), and a licensed public FLA fixture (`examples/fla-corpus/upstream/ruffle/avm1-frame-labels/test.fla` imported via `neoflash_import`) load, pass `Project::validate()`, evaluate in the shared Rust runtime, and publish to standalone HTML5 bundles via `neoflash_export`.
- **Keyboard focus & published HTML5 accessibility overlay:** Native keyboard-only focus navigation (`Tab` / `Shift+Tab`) activates `neoflash_ui::theme::keyboard_focus` rings and clears them on pointer press, while published HTML5 `#stage-a11y-overlay` nodes emit `role`, `aria-label`, `tabindex` and `data-focus-policy="keyboard-distinct"` with validated deterministic tab/reading order. The desktop keyboard checks exercise gradient stop edits and Undo, menu and script-tab focus, shortcut assignments, and scrolling to the focused control. Spoken VoiceOver output remains unverified.
- **Deterministic graphics-tablet event pipeline (`T-235`):** Event-level regression checks verify multi-sample pressure retention (`0.05..=1.0`), tilt-to-nib-angle mapping (`tilt_x`, `tilt_y` -> calligraphic nib orientation), fast consecutive strokes without dropped final segments, pen-tip to Eraser switching (`TabletPointerKind::PenTip` / `Eraser`) with pointer-capture release cleanup, single-step Undo, and `.nflash` save/reopen round-trip. Physical Wacom and Apple Sidecar hardware certification remains an explicit external hardware check (`T-235`), and physical tablet support is advertised as **experimental** in `0.1.0-beta.3`.
- **macOS notarization transaction harness (`T-328`):** `scripts/tests/test_notarize_macos_beta.py` exercises `scripts/notarize-macos-beta.sh` end-to-end and across parameterized tool/swap/signal failures (`codesign`, `ditto`, `xcrun notarytool` including `"Invalid"` log retrieval, `stapler`, `spctl`, `hdiutil`, bundled-media provenance refresh, same-filesystem two-phase swap rollback and `SIGTERM` cleanup) without credentials, proving byte-identical preservation of all five `dist/` release artifacts on abort and atomic replacement on simulated completion. This validates local transactional staging and rollback only, not live Apple Developer ID signing or Apple Notary Service acceptance.

Release macOS bundles and shared WASM built successfully in the recorded increments; ad-hoc signatures passed strict verification. Windows/Linux Technical Preview runner evidence has the boundary above. Notarization, Intel macOS acceptance, physical Windows 11 and broader Linux interactive acceptance, full ActionScript conformance, generic FLA/SWF conversion and production readiness are not established. Build and verification commands are in the [README](../README.md); public fixture provenance remains with the [corpus](../examples/fla-corpus/README.md).
