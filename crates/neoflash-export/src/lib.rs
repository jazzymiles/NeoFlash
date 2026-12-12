//! Self-contained HTML5 publication. Authored evaluation remains in the Rust WASM runtime.

pub mod aep;
pub mod ai_http;
pub mod atlas;
pub mod audio;
pub mod banner;
mod criteo;
mod standalone;
pub use standalone::{is_html_file_path, native_video_mime};
pub mod feedback_http;
pub mod fla_preflight;
pub mod fonts;
pub mod html;
pub mod image_export;
mod image_fill_layers;
pub mod legacy_fla;
mod legacy_swf_video;
pub use legacy_swf_video::{prepare_preview_swf_video, prepare_swf_video_proxies};
pub mod lottie;
pub mod profiles;
pub mod publish;
pub mod release_http;
pub mod svg;
mod svg_bitmap;
pub mod swf;
pub mod video;
pub mod video_audio;
mod video_frames;
pub mod xcode;
pub use aep::*;
pub mod bitmap_encode;
mod sequence_policy;
pub mod sequence_set;
pub mod size_report;
mod source_map;
pub use atlas::*;
mod atomic_io;
mod foreign_scripts;
mod package_assembler;
pub use audio::*;
pub use banner::*;
pub use criteo::*;
pub use feedback_http::*;
pub use fla_preflight::*;
pub use fonts::*;
pub use html::*;
pub use image_export::*;
pub use legacy_fla::*;
pub use lottie::*;
pub use neoflash_core::{HtmlRenderMode, PublishBreakpoint, PublishSettings};
pub use profiles::*;
pub use publish::{
    HtmlAcceleration, HtmlExportOptions, HtmlPublishConfig, HtmlScaleMode, HtmlStageAlign,
    HtmlTemplate, PlayerChromeConfig, PublishOptions, SequencePublishPolicy, SizeEstimate,
    SizeLevel, SizePart, gzip_len, validate_runtime_url,
};
pub use sequence_set::*;
pub use svg::*;
pub use swf::*;
pub use video::*;
pub use xcode::*;

pub(crate) use atomic_io::*;
pub use atomic_io::{
    NflashFileReadError, PlannedExportOutputs, atomic_write, commit_staged_files_atomically,
    is_interchange_project_path, load_cli_project_source, path_is_inside_dir,
    paths_refer_to_same_file, preflight_package_output_dir, read_nflash_project_bytes,
    read_nflash_project_file, reserve_temp_file,
};
use base64::{Engine, engine::general_purpose::STANDARD};
pub use bitmap_encode::{
    BitmapPublishStats, apply_bitmap_export_settings, sha256_bytes, sha256_hex,
};
pub(crate) use foreign_scripts::*;
pub use foreign_scripts::{
    dom_publish_diagnostics, export_warnings, export_warnings_without_foreign_scripts,
};
use neoflash_core::{ElementKind, Project, SceneRange, Script, ScriptLanguage};
pub(crate) use package_assembler::*;
use sequence_policy::apply_sequence_publish_policy;
use serde::Serialize;
pub use size_report::{
    LoadSummary, ResourceLoadItem, compute_load_summary, format_bytes, format_size_report,
};
use size_report::{RuntimeFigures, size_report_from};
use source_map::{
    apply_js_publish_transforms, apply_publish_source_map_shift, build_fallback_bundle_source_map,
};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use thiserror::Error;

const HOST: &str = include_str!("../../../web/runtime.js");
const AS_INTRINSICS: &str = include_str!("../../../web/as-intrinsics.js");
const DOM_LAYOUT: &str = include_str!("../../../web/dom-layout.js");
const PATH_GEOMETRY: &str = include_str!("../../../web/path.js");
const ACCESSIBILITY: &str = include_str!("../../../web/accessibility.js");
const PREVIEW: &str = include_str!("../../../web/preview.js");
const EVENTS: &str = include_str!("../../../web/events.js");
const STAGE: &str = include_str!("../../../web/stage.js");
const LEGACY_INPUT: &str = include_str!("../../../web/legacy-input.js");
const GEOMETRY: &str = include_str!("../../../web/geom.js");
const GEOMETRY_3D: &str = include_str!("../../../web/geom3d.js");
const AS2_NETWORK: &str = include_str!("../../../web/as2-network.js");
const AS2_FILES: &str = include_str!("../../../web/as2-files.js");
const AS2_LOCALE: &str = include_str!("../../../web/as2-locale.js");
const AS2_TRANSITIONS: &str = include_str!("../../../web/as2-transitions.js");
const AS2_DEPTH_MANAGER: &str = include_str!("../../../web/as2-depth-manager.js");
const AS2_PRINT: &str = include_str!("../../../web/as2-print.js");
const AS2_BOXING: &str = include_str!("../../../web/as2-boxing.js");
const AS2_CAPTURE: &str = include_str!("../../../web/as2-capture.js");
const AS2_CONNECTIONS: &str = include_str!("../../../web/as2-connections.js");
const AS2_STAGE: &str = include_str!("../../../web/as2-stage.js");
const AS2_MEDIA: &str = include_str!("../../../web/as2-media.js");
const AS2_SERVICES: &str = include_str!("../../../web/as2-services.js");
const AS2_OBJECT: &str = include_str!("../../../web/as2-object.js");
const AS2_TEXT: &str = include_str!("../../../web/as2-text.js");
const AS2_BINDING: &str = include_str!("../../../web/as2-binding.js");
const AS2_DATA: &str = include_str!("../../../web/as2-data.js");
const AS2_PLATFORM: &str = include_str!("../../../web/as2-platform.js");
const AS2_STRINGS: &str = include_str!("../../../web/as2-strings.js");
const AS3_STRINGS: &str = include_str!("../../../web/as3-strings.js");
const AS3_FTE_3D: &str = include_str!("../../../web/as3-fte-3d.js");
const SCRIPT_EASING: &str = include_str!("../../../web/easing.js");
const SCRIPT_BROADCASTER: &str = include_str!("../../../web/broadcaster.js");
const SCRIPT_MATH: &str = include_str!("../../../web/math.js");
const SCRIPT_DATE: &str = include_str!("../../../web/date.js");
const SCRIPT_NUMBER_FORMAT: &str = include_str!("../../../web/number-format.js");
const ALGORITHM_NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.txt");
const TIMERS: &str = include_str!("../../../web/timers.js");
const BYTE_ARRAY: &str = include_str!("../../../web/byte-array.js");
const NET: &str = include_str!("../../../web/net.js");
const EXTERNAL: &str = include_str!("../../../web/external.js");
const BITMAP: &str = include_str!("../../../web/bitmap.js");
const TEXT: &str = include_str!("../../../web/text.js");
const TEXT_INPUT: &str = include_str!("../../../web/text-input.js");
const FILTERS: &str = include_str!("../../../web/filters.js");
const AUDIO_FORMATS: &str = include_str!("../../../web/audio-formats.js");
const AUDIO: &str = include_str!("../../../web/audio.js");
const VIDEO: &str = include_str!("../../../web/video.js");
const XML: &str = include_str!("../../../web/xml.js");
const LOADER: &str = include_str!("../../../web/loader.js");
const AMF: &str = include_str!("../../../web/amf.js");
const STORAGE: &str = include_str!("../../../web/storage.js");
const AIR: &str = include_str!("../../../web/air.js");
const AS3_NET_SYS: &str = include_str!("../../../web/as3-net-sys.js");
const AS3_MEDIA_EVENTS: &str = include_str!("../../../web/as3-media-events.js");
const DISPLAY: &str = include_str!("../../../web/display.js");
const MARKER: &str = "neoflash-export.json";

/// Best-effort cleanup for a task-owned temporary file or directory on every early return.
pub(crate) struct TemporaryPathGuard {
    path: PathBuf,
}

impl TemporaryPathGuard {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for TemporaryPathGuard {
    fn drop(&mut self) {
        let Ok(metadata) = fs::symlink_metadata(&self.path) else {
            return;
        };
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            let _ = fs::remove_dir_all(&self.path);
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("Invalid project: {0}")]
    InvalidProject(String),
    #[error("Script compilation failed:\n{0}")]
    Scripts(String),
    #[error("Unsupported script for target profile: {0}")]
    UnsupportedScript(String),
    #[error("Missing root symbol: {0}")]
    MissingRootSymbol(String),
    #[error(
        "Compatibility preflight blocked export for {profile} ({blocking_count} blocking item(s)): {first_issue}"
    )]
    CompatibilityBlocked {
        profile: &'static str,
        blocking_count: usize,
        first_issue: String,
    },
    #[error("Round-trip verification failed: {0}")]
    RoundTripVerification(String),
    #[error("HTML5 runtime is missing or incompatible: {0}. Run scripts/build-web.sh first.")]
    MissingRuntime(String),
    #[error(
        "Export destination contains files that do not belong to NeoFlash: {0}. Choose an empty folder or a previous NeoFlash export."
    )]
    Destination(String),
    #[error("Export I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Could not serialize export: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Invalid publish options: {0}")]
    Options(String),
}

fn source_map_is_omitted(map: &neoflash_script::SourceMap) -> bool {
    map.sources.is_empty() && map.mappings.is_empty()
}

fn compact_runtime_locations(
    locations: Vec<neoflash_script::RuntimeSourceLocation>,
) -> Vec<neoflash_script::RuntimeSourceLocation> {
    let mut out: Vec<neoflash_script::RuntimeSourceLocation> = Vec::with_capacity(locations.len());
    for loc in locations {
        if let Some(prev) = out.last()
            && prev.generated_line == loc.generated_line
            && prev.source == loc.source
            && prev.line == loc.line
        {
            continue;
        }
        out.push(loc);
    }
    out
}

#[derive(Clone, Serialize)]
pub(crate) struct CompiledScript {
    language: ScriptLanguage,
    source: String,
    code: String,
    location: String,
    locations: Vec<String>,
    source_url: String,
    #[serde(skip_serializing_if = "source_map_is_omitted")]
    source_map: neoflash_script::SourceMap,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    source_locations: Vec<neoflash_script::RuntimeSourceLocation>,
}

/// Browser host modules in load order, between the bindings with `bundle.js` and `runtime.js`.
const HOST_MODULES: &[(&str, &str)] = &[
    ("path.js", PATH_GEOMETRY),
    ("accessibility.js", ACCESSIBILITY),
    ("preview.js", PREVIEW),
    ("events.js", EVENTS),
    ("stage.js", STAGE),
    ("legacy-input.js", LEGACY_INPUT),
    ("geom.js", GEOMETRY),
    ("geom3d.js", GEOMETRY_3D),
    ("as2-strings.js", AS2_STRINGS),
    ("as2-platform.js", AS2_PLATFORM),
    ("as2-object.js", AS2_OBJECT),
    ("as2-transitions.js", AS2_TRANSITIONS),
    ("as2-depth-manager.js", AS2_DEPTH_MANAGER),
    ("as2-print.js", AS2_PRINT),
    ("as2-boxing.js", AS2_BOXING),
    ("as2-capture.js", AS2_CAPTURE),
    ("as2-connections.js", AS2_CONNECTIONS),
    ("as2-stage.js", AS2_STAGE),
    ("as2-media.js", AS2_MEDIA),
    ("as2-services.js", AS2_SERVICES),
    ("as2-locale.js", AS2_LOCALE),
    ("as2-files.js", AS2_FILES),
    ("as2-network.js", AS2_NETWORK),
    ("as2-text.js", AS2_TEXT),
    ("as2-data.js", AS2_DATA),
    ("as2-binding.js", AS2_BINDING),
    ("as3-strings.js", AS3_STRINGS),
    ("as3-fte-3d.js", AS3_FTE_3D),
    ("easing.js", SCRIPT_EASING),
    ("math.js", SCRIPT_MATH),
    ("date.js", SCRIPT_DATE),
    ("number-format.js", SCRIPT_NUMBER_FORMAT),
    ("broadcaster.js", SCRIPT_BROADCASTER),
    ("timers.js", TIMERS),
    ("byte-array.js", BYTE_ARRAY),
    ("net.js", NET),
    ("external.js", EXTERNAL),
    ("bitmap.js", BITMAP),
    ("text.js", TEXT),
    ("text-input.js", TEXT_INPUT),
    ("filters.js", FILTERS),
    ("audio-formats.js", AUDIO_FORMATS),
    ("audio.js", AUDIO),
    ("video.js", VIDEO),
    ("xml.js", XML),
    ("loader.js", LOADER),
    ("amf.js", AMF),
    ("storage.js", STORAGE),
    ("air.js", AIR),
    ("as3-net-sys.js", AS3_NET_SYS),
    ("as3-media-events.js", AS3_MEDIA_EVENTS),
    ("display.js", DISPLAY),
    ("dom-layout.js", DOM_LAYOUT),
];
const WASM_FILE: &str = "neoflash_web_bg.wasm";
const BINDINGS_FILE: &str = "neoflash_web.js";
const AS_INTRINSICS_FILE: &str = "as-intrinsics.js";
const WASM_FALLBACK_FILE: &str = "neoflash_wasm_fallback.js";
const NOTICES_FILE: &str = "THIRD_PARTY_NOTICES.txt";
const RUNTIME_ID_FILE: &str = "runtime-id.js";
const MODULE_FILE: &str = "module.mjs";
pub(crate) const AS_PRELUDE_MARKER: &str = "/*__NF_AS_PRELUDE__*/";

pub(crate) fn replace_as_prelude_once_with_newlines(
    code: &str,
    prelude: &str,
    keep_newlines: bool,
) -> (String, bool) {
    if !prelude.is_empty()
        && let Some(pos) = code.find(prelude)
    {
        let nl_count = if keep_newlines {
            prelude.as_bytes().iter().filter(|&&b| b == b'\n').count()
        } else {
            0
        };
        let mut out = String::with_capacity(
            code.len()
                .saturating_sub(prelude.len())
                .saturating_add(AS_PRELUDE_MARKER.len() + nl_count),
        );
        out.push_str(&code[..pos]);
        out.push_str(AS_PRELUDE_MARKER);
        for _ in 0..nl_count {
            out.push('\n');
        }
        out.push_str(&code[pos + prelude.len()..]);
        (out, true)
    } else {
        (code.to_owned(), false)
    }
}

pub(crate) fn static_runtime_js_bytes() -> usize {
    HOST.len()
        + HOST_MODULES
            .iter()
            .map(|(_, source)| source.len())
            .sum::<usize>()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct SpriteSheetBundle {
    pub image_url: String,
    pub manifest_url: String,
}

#[derive(Serialize)]
struct Bundle<'a> {
    /// Single main timeline: authored scenes are concatenated before publishing.
    project: &'a Project,
    /// Scene names and frame ranges inside the flattened main timeline.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    scenes: Vec<SceneRange>,
    scripts: Vec<&'a CompiledScript>,
    // The Full profile also ships a program prelude for documents with no authored scripts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    scriptless: bool,
    /// Absent when a smaller size level drops the prelude of a project without scripts.
    #[serde(skip_serializing_if = "Option::is_none")]
    program: Option<ProgramBundle<'a>>,
    /// Shared ActionScript runtime prelude deduplicated out of `program.code` and `scripts[*].code`.
    #[serde(skip_serializing_if = "Option::is_none")]
    as_prelude: Option<String>,
    /// Base64 WebAssembly at the Full level; otherwise the runtime fetches `wasm_url`.
    #[serde(skip_serializing_if = "Option::is_none")]
    wasm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wasm_url: Option<String>,
    /// Shared level: the runtime build this project was published against.
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    player_config: Option<&'a HtmlPublishConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    video_manifest: &'a Vec<neoflash_core::VideoManifestEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sprite_sheet: Option<SpriteSheetBundle>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    asset_urls: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    local_files: &'a std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    swf_video_proxies:
        &'a std::collections::BTreeMap<String, neoflash_core::swf_video::VideoProxies>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    resource_aliases: std::collections::BTreeMap<String, String>,
    publish: PublishInfo,
    warnings: &'a [String],
    load_summary: &'a LoadSummary,
    size_report: &'a str,
    fonts: &'a FontBundle,
}

#[derive(Serialize)]
struct PublishInfo {
    level: &'static str,
    /// Titles of runtime families a Compact package leaves out.
    omitted_modules: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "renderMode")]
    render_mode: Option<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    omit_file_fallback: bool,
}

/// Export an entirely local package that also works when index.html is opened directly.
/// `runtime_dir` contains wasm-bindgen's `--target no-modules` output, global `NeoFlashWasm`.
/// Existing unrelated directories are never overwritten.
pub fn export_project(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
) -> Result<PathBuf, ExportError> {
    export_project_with_policy(project, output_dir, runtime_dir, FontExportPolicy::Embed)
}

/// Export an HTML5 package with an explicit font export policy (`Device`, `Embed`, `Subset`, `Outlines`).
pub fn export_project_with_policy(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    font_policy: FontExportPolicy,
) -> Result<PathBuf, ExportError> {
    let options = PublishOptions {
        fonts: font_policy,
        size: SizeLevel::Full,
        audio: AudioExportPolicy::Original,
    };
    export_project_with_options(project, output_dir, runtime_dir, &options)
}

/// Export an HTML5 package at a size level (see [`SizeLevel`]) with a font policy.
pub fn export_project_with_options(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    options: &PublishOptions,
) -> Result<PathBuf, ExportError> {
    if project.html_render_mode() == HtmlRenderMode::Dom {
        let dom_cfg = HtmlPublishConfig {
            render_mode: HtmlRenderMode::Dom,
            breakpoints: project.publish_settings().breakpoints,
            ..HtmlPublishConfig::default()
        };
        return export_project_with_config(project, output_dir, runtime_dir, options, &dom_cfg);
    }
    let options = options.validated().map_err(ExportError::Options)?;
    let prepared = prepare(project, runtime_dir, options.fonts, options.audio)?;
    let package = assemble(project, &prepared, &options.size)?;
    write_package(output_dir, &package.files, &project.name, "project")
}

/// Export an HTML5 package with unified [`HtmlExportOptions`] (`options`, `config`, and
/// `render_mode`: `Canvas` default or `Dom` for interactive websites and applications, `T-307`).
pub fn export_html_with_options(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    html_options: &HtmlExportOptions,
) -> Result<PathBuf, ExportError> {
    let effective_mode = if html_options.render_mode != HtmlRenderMode::Canvas {
        html_options.render_mode
    } else if html_options.config.render_mode != HtmlRenderMode::Canvas {
        html_options.config.render_mode
    } else {
        project.html_render_mode()
    };
    if effective_mode == HtmlRenderMode::Canvas
        && html_options.config == HtmlPublishConfig::default()
    {
        return export_project_with_options(
            project,
            output_dir,
            runtime_dir,
            &html_options.options,
        );
    }
    let mut cfg = html_options.config.clone();
    cfg.render_mode = effective_mode;
    if cfg.breakpoints.is_empty() && effective_mode == HtmlRenderMode::Dom {
        cfg.breakpoints = project.publish_settings().breakpoints;
    }
    export_project_with_config(
        project,
        output_dir,
        runtime_dir,
        &html_options.options,
        &cfg,
    )
}

/// Result of a single-pass HTML5 package export including precomputed size/load reports and
/// publish diagnostics so editor `Test Movie` and `Publish` avoid recompiling scripts multiple times.
#[derive(Debug, Clone)]
pub struct HtmlPublishOutcome {
    pub index_path: PathBuf,
    pub load_summary: LoadSummary,
    pub size_report: String,
    pub warnings: Vec<String>,
}

/// Export an HTML5 package with explicit [`PublishOptions`] and [`HtmlPublishConfig`]
/// (Clean publish vs. Preview chrome, HTML wrapper template, playback flags, source maps,
/// JPEG quality, sprite sheets, and script minification).
pub fn export_project_with_config(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    options: &PublishOptions,
    config: &HtmlPublishConfig,
) -> Result<PathBuf, ExportError> {
    export_project_with_config_and_wrapper(project, output_dir, runtime_dir, options, config, None)
}

/// Export an HTML5 package and return its [`HtmlPublishOutcome`] (`index_path`, `load_summary`,
/// `size_report`, and `warnings`) from a single compilation and serialization pass.
pub fn export_project_with_config_and_report(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    options: &PublishOptions,
    config: &HtmlPublishConfig,
) -> Result<HtmlPublishOutcome, ExportError> {
    export_html_with_report(project, output_dir, runtime_dir, options, config, None)
}

/// Resolve the template and all media before committing any output. This also reports
/// warnings produced during encoding, which static project inspection cannot see.
pub fn export_html_with_report(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    options: &PublishOptions,
    config: &HtmlPublishConfig,
    wrapper: Option<&str>,
) -> Result<HtmlPublishOutcome, ExportError> {
    let options = options.validated().map_err(ExportError::Options)?;
    let effective_cfg = resolve_effective_html_config(project, config);
    let prepared = prepare_with_config(
        project,
        runtime_dir,
        options.fonts,
        options.audio,
        Some(effective_cfg.as_ref()),
    )?;
    let package = assemble_with_config(
        project,
        &prepared,
        &options.size,
        Some(effective_cfg.as_ref()),
        wrapper,
    )?;
    let index_path = write_package(output_dir, &package.files, &project.name, "project")?;
    Ok(HtmlPublishOutcome {
        index_path,
        load_summary: package.load_summary,
        size_report: package.size_report,
        warnings: package.warnings,
    })
}

fn resolve_effective_html_config<'a>(
    project: &Project,
    config: &'a HtmlPublishConfig,
) -> std::borrow::Cow<'a, HtmlPublishConfig> {
    if config.render_mode == HtmlRenderMode::Dom && config.breakpoints.is_empty() {
        let doc_bps = project.publish_settings().breakpoints;
        if !doc_bps.is_empty() {
            let mut next = config.clone();
            next.breakpoints = doc_bps;
            return std::borrow::Cow::Owned(next);
        }
    }
    std::borrow::Cow::Borrowed(config)
}

/// Apply package settings while rendering an optional authored HTML wrapper with the
/// final package's project JSON, font rules and ordered runtime script URLs.
pub fn export_project_with_config_and_wrapper(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    options: &PublishOptions,
    config: &HtmlPublishConfig,
    wrapper: Option<&str>,
) -> Result<PathBuf, ExportError> {
    Ok(
        export_html_with_report(project, output_dir, runtime_dir, options, config, wrapper)?
            .index_path,
    )
}

/// Export a self-contained Desktop application bundle (`.app` on macOS plus portable Windows
/// `.bat` and Linux `.sh` launchers) wrapping the Clean HTML5 package in `output_dir`.
pub fn export_desktop_app(
    project: &Project,
    output_dir: &Path,
    runtime_dir: &Path,
    options: &PublishOptions,
    config: &HtmlPublishConfig,
) -> Result<PathBuf, ExportError> {
    let mut app_config = resolve_effective_html_config(project, config).into_owned();
    app_config.include_html = true;
    app_config.single_file = false;
    app_config.sprite_sheets = false;
    app_config.assets_folder = false;
    app_config.chrome = PlayerChromeConfig::clean_publish();
    let safe_name: String = project
        .name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_owned();
    let app_stem = if safe_name.is_empty() {
        "NeoFlashApp".to_owned()
    } else {
        safe_name
    };
    let app_dir = output_dir.join(format!("{app_stem}.app"));
    let contents_dir = app_dir.join("Contents");
    let macos_dir = contents_dir.join("MacOS");
    let web_dir = contents_dir.join("Resources").join("web");
    if has_non_ignorable_dir_entries(&app_dir)? && !web_dir.join(MARKER).exists() {
        return Err(ExportError::Destination(app_dir.display().to_string()));
    }
    let options = options.validated().map_err(ExportError::Options)?;
    let prepared = prepare_with_config(
        project,
        runtime_dir,
        options.fonts,
        options.audio,
        Some(&app_config),
    )?;
    let package = assemble_with_config(project, &prepared, &options.size, Some(&app_config), None)?;
    fs::create_dir_all(&macos_dir)?;
    fs::create_dir_all(&web_dir)?;
    write_package(&web_dir, &package.files, &project.name, "project")?;
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>{}</string>
  <key>CFBundleIdentifier</key>
  <string>org.neoflash.published.{}</string>
  <key>CFBundleName</key>
  <string>{}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>1.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
"#,
        html_escape(&app_stem),
        app_stem
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase(),
        html_escape(&project.name),
    );
    atomic_write(&contents_dir.join("Info.plist"), plist.as_bytes())?;
    let launcher = "#!/bin/sh\nDIR=\"$(cd \"$(dirname \"$0\")/../Resources/web\" && pwd)\"\nopen \"$DIR/index.html\"\n";
    let exec_path = macos_dir.join(&app_stem);
    atomic_write(&exec_path, launcher.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&exec_path, fs::Permissions::from_mode(0o755));
    }
    let win_bat = format!(
        "@echo off\r\nstart \"\" \"%~dp0{app_stem}.app\\Contents\\Resources\\web\\index.html\"\r\n"
    );
    atomic_write(
        &output_dir.join(format!("Launch {app_stem}.bat")),
        win_bat.as_bytes(),
    )?;
    let linux_launcher = format!(
        r#"#!/bin/sh
set -eu
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
INDEX="$SCRIPT_DIR/{app_stem}.app/Contents/Resources/web/index.html"
if command -v xdg-open >/dev/null 2>&1; then
    if xdg-open "$INDEX"; then
        exit 0
    fi
fi
if command -v gio >/dev/null 2>&1; then
    exec gio open "$INDEX"
fi
printf '%s\n' 'NeoFlash could not find xdg-open or gio to open the published application.' >&2
exit 127
"#
    );
    let linux_launcher_path = output_dir.join(format!("Launch {app_stem}.sh"));
    atomic_write(&linux_launcher_path, linux_launcher.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&linux_launcher_path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(app_dir)
}

/// Measure every size level for the publish dialog by assembling each package in memory.
/// `runtime_url` is where the Shared level would load the runtime from.
pub fn estimate_publish_sizes(
    project: &Project,
    runtime_dir: &Path,
    font_policy: FontExportPolicy,
    runtime_url: &str,
) -> Result<Vec<SizeEstimate>, ExportError> {
    Ok(estimate_publish_levels_cancellable(
        project,
        runtime_dir,
        font_policy,
        &SizeLevel::all(runtime_url),
        || false,
    )?
    .expect("uncancelled estimate"))
}

/// Measure the exact options used by a publication, without writing any output files.
pub fn estimate_publish_options(
    project: &Project,
    runtime_dir: &Path,
    options: &PublishOptions,
) -> Result<SizeEstimate, ExportError> {
    let options = options.validated().map_err(ExportError::Options)?;
    Ok(estimate_publish_levels_with_audio_cancellable(
        project,
        runtime_dir,
        options.fonts,
        options.audio,
        &[options.size],
        || false,
    )?
    .expect("uncancelled estimate")
    .remove(0))
}

/// Measure the exact [`PublishOptions`] and [`HtmlPublishConfig`] used by a publication,
/// with cooperative cancellation.
pub fn estimate_publish_options_cancellable_with_config(
    project: &Project,
    runtime_dir: &Path,
    options: &PublishOptions,
    config: &HtmlPublishConfig,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Option<SizeEstimate>, ExportError> {
    if cancelled() {
        return Ok(None);
    }
    let options = options.validated().map_err(ExportError::Options)?;
    let effective_cfg = resolve_effective_html_config(project, config);
    let prepared = prepare_with_config(
        project,
        runtime_dir,
        options.fonts,
        options.audio,
        Some(effective_cfg.as_ref()),
    )?;
    if cancelled() {
        return Ok(None);
    }
    let shared = if matches!(options.size, SizeLevel::Shared(_)) {
        let files =
            shared_runtime_package_files(&prepared.bindings, &prepared.wasm, &prepared.runtime_id);
        let marker = package_marker(&files, "shared runtime", "runtime")?;
        let mut bytes = marker.len();
        let mut gzip = gzip_len(&marker);
        for (_, file) in &files {
            if cancelled() {
                return Ok(None);
            }
            bytes += file.len();
            gzip += gzip_len(file);
        }
        Some((bytes, gzip))
    } else {
        None
    };
    let package = assemble_with_config_inner(
        project,
        &prepared,
        &options.size,
        Some(effective_cfg.as_ref()),
        None,
        true,
    )?;
    measure(
        options.size,
        &package,
        &project.name,
        shared,
        &mut cancelled,
    )
}

/// Measure requested levels in order, sharing preparation, without writing output files.
/// `None` means cancelled, never a partial result. Cancellation is cooperative between
/// preparation, package assembly and individual file compression; those operations finish
/// before cancellation is observed. Call from a worker when keeping the UI responsive.
pub fn estimate_publish_levels_cancellable(
    project: &Project,
    runtime_dir: &Path,
    font_policy: FontExportPolicy,
    levels: &[SizeLevel],
    cancelled: impl FnMut() -> bool,
) -> Result<Option<Vec<SizeEstimate>>, ExportError> {
    estimate_publish_levels_with_audio_cancellable(
        project,
        runtime_dir,
        font_policy,
        AudioExportPolicy::Original,
        levels,
        cancelled,
    )
}

/// Measure requested levels with both font and audio export policies.
pub fn estimate_publish_levels_with_audio_cancellable(
    project: &Project,
    runtime_dir: &Path,
    font_policy: FontExportPolicy,
    audio_policy: AudioExportPolicy,
    levels: &[SizeLevel],
    mut cancelled: impl FnMut() -> bool,
) -> Result<Option<Vec<SizeEstimate>>, ExportError> {
    if cancelled() {
        return Ok(None);
    }
    let levels = levels
        .iter()
        .map(|size| {
            PublishOptions {
                fonts: font_policy,
                size: size.clone(),
                audio: audio_policy,
            }
            .validated()
            .map(|options| options.size)
            .map_err(ExportError::Options)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if levels.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let prepared = prepare(project, runtime_dir, font_policy, audio_policy)?;
    if cancelled() {
        return Ok(None);
    }
    let mut shared_weight = None;
    let mut estimates = Vec::with_capacity(levels.len());
    for level in levels {
        if cancelled() {
            return Ok(None);
        }
        let shared = if matches!(level, SizeLevel::Shared(_)) {
            if shared_weight.is_none() {
                let files = shared_runtime_package_files(
                    &prepared.bindings,
                    &prepared.wasm,
                    &prepared.runtime_id,
                );
                let marker = package_marker(&files, "shared runtime", "runtime")?;
                let mut bytes = marker.len();
                let mut gzip = gzip_len(&marker);
                for (_, file) in &files {
                    if cancelled() {
                        return Ok(None);
                    }
                    bytes += file.len();
                    gzip += gzip_len(file);
                }
                shared_weight = Some((bytes, gzip));
            }
            shared_weight
        } else {
            None
        };
        let package = assemble_with_config_inner(project, &prepared, &level, None, None, true)?;
        let Some(estimate) = measure(level, &package, &project.name, shared, &mut cancelled)?
        else {
            return Ok(None);
        };
        estimates.push(estimate);
    }
    Ok((!cancelled()).then_some(estimates))
}

/// Publish the runtime folder that Shared-level projects load from `--runtime-url`. Publish it
/// again from each NeoFlash build: projects check that they were published against the same one.
pub fn export_shared_runtime(
    output_dir: &Path,
    runtime_dir: &Path,
) -> Result<PathBuf, ExportError> {
    let (bindings, wasm) = read_runtime(runtime_dir)?;
    let prepared_id = shared_runtime_id(&bindings, &wasm);
    let files = shared_runtime_package_files(&bindings, &wasm, &prepared_id);
    write_package(output_dir, &files, "shared runtime", "runtime")?;
    Ok(output_dir.to_path_buf())
}

#[cfg(test)]
#[path = "export_lib_tests.rs"]
mod tests;
