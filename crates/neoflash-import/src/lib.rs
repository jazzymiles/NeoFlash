//! Strict, read-only legacy inspection and deliberately bounded XFL conversion.
pub mod figma;
mod filter_interp;
mod legacy;
pub mod legacy_interchange;
mod motion_xml;
pub mod psd;
pub mod sequence;
mod source;
pub mod swc;
mod swf;
pub mod vector_fidelity;
pub mod workflows;
mod xfl;
mod xfl_export;

/// Compatibility color for vector consumers that cannot render the bitmap brush.
fn average_bitmap_color(rgba: &[u8]) -> neoflash_core::Color {
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut a_sum = 0u64;
    let mut count = 0u64;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] > 0 {
            r_sum += u64::from(px[0]);
            g_sum += u64::from(px[1]);
            b_sum += u64::from(px[2]);
            a_sum += u64::from(px[3]);
            count += 1;
        }
    }
    if let Some(r) = r_sum.checked_div(count) {
        [
            r as u8,
            (g_sum / count) as u8,
            (b_sum / count) as u8,
            (a_sum / count) as u8,
        ]
    } else {
        [128, 128, 128, 255]
    }
}

pub use figma::*;
pub use legacy::contents::*;
pub use legacy::contours::*;
pub use legacy::geometry::*;
pub use legacy::timeline::*;
pub use legacy::{
    BinaryContentsDocument, BinaryFlaInspection, BinaryGeometryDocument, BinaryStreamGeometry,
    BinaryStreamInspection, BinaryStreamRole, BinaryTimelineDocument,
    MAX_OVERSIZED_BUNDLE_CHUNK_BYTES, MAX_OVERSIZED_BUNDLE_SOURCE_CONTAINER_BYTES,
    MAX_OVERSIZED_BUNDLE_TOTAL_BYTES, OversizedChunkRole, OversizedDeltaReference,
    OversizedFlaBundle, OversizedMediaChunk, OversizedResourceEntry, OversizedSourceArchive,
    RecordCounts, import_legacy_fla_oversized_bundle, read_binary_contents, read_binary_geometry,
    read_binary_timeline,
};
pub use legacy_interchange::*;
pub use psd::*;
pub use sequence::*;
pub use swc::{
    SwcAssetFile, SwcCatalog, SwcComponent, SwcConflictPolicy, SwcDependency, SwcDependencyKind,
    SwcFeatures, SwcInspection, SwcLibrary, SwcLibraryEntry, SwcLinkReport, SwcScriptDef,
    SwcVersionConflict, SwcVersions, build_swc_inspection, import_swc, import_swc_bytes,
    is_flash_builtin_definition, link_swc_into_project, normalize_catalog_id, parse_swc_catalog,
    resolve_swc_dependencies,
};
pub use swf::{
    FlvIndexedContainer, SwfAudioEvent, SwfBytecodePlayer, SwfCompression, SwfDisplayEntry,
    SwfFrameState, SwfInspection, SwfPlaybackResult, SwfScriptInspection, SwfTagCounts, SwfVmKind,
    index_flv_container, inspect_swf_scripts, play_swf_bytes, play_swf_path,
    verify_swf_publication,
};
pub use vector_fidelity::*;
#[doc(hidden)]
pub use xfl::media::{FlashSoundCache, build_flash_sound_cache};
pub use xfl_export::{export_fla, export_fla_bytes};

use neoflash_core::Project;
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportFormat {
    XflDirectory,
    XflArchive,
    LegacyBinaryFla,
    Swf,
    Swc,
    Figma,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: String,
    pub location: String,
    pub message: String,
}

/// Alias for [`Diagnostic`] emitted by import workflows.
pub type ImportDiagnostic = Diagnostic;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Statistics {
    pub symbols: usize,
    pub layers: usize,
    pub keyframes: usize,
    pub elements: usize,
    pub scripts: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportReport {
    pub source: String,
    pub format: ImportFormat,
    pub version: Option<String>,
    pub can_import: bool,
    pub statistics: Statistics,
    pub diagnostics: Vec<Diagnostic>,
    /// Structural inspection, not an editable conversion or a completeness claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_fla: Option<BinaryFlaInspection>,
    /// Bounded read-only SWF header and tag inspection, without bytecode execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swf: Option<SwfInspection>,
    /// SWC catalog and embedded library inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swc: Option<SwcInspection>,
}

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("Cannot read import source: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid or unsafe source container: {0}")]
    Container(String),
    #[error("Import blocked: {0}")]
    Blocked(String),
}

impl ImportReport {
    pub(crate) fn error(
        &mut self,
        code: &str,
        location: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Error,
            code: code.into(),
            location: location.into(),
            message: message.into(),
        });
    }
    pub(crate) fn warning(
        &mut self,
        code: &str,
        location: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            code: code.into(),
            location: location.into(),
            message: message.into(),
        });
    }
}

pub(crate) fn timeline_has_single_pristine_blank_layer(timeline: &neoflash_core::Timeline) -> bool {
    if timeline.layers.len() != 1 {
        return false;
    }
    let layer = &timeline.layers[0];
    if layer.name != "Layer 1" || !layer.visible || layer.locked || !layer.properties.is_default() {
        return false;
    }
    if timeline
        .scripts
        .iter()
        .any(|s| s.layer.is_none() || s.layer.as_deref() == Some(layer.id.as_str()))
    {
        return false;
    }
    layer.keyframes.is_empty()
        || (layer.keyframes.len() == 1 && layer.keyframes[0] == neoflash_core::Keyframe::default())
}

pub(crate) fn load_image_from_memory_bounded(
    raw: &[u8],
    explicit_format: Option<image::ImageFormat>,
) -> image::ImageResult<image::DynamicImage> {
    let mut reader = match explicit_format {
        Some(fmt) => image::ImageReader::with_format(std::io::Cursor::new(raw), fmt),
        None => image::ImageReader::new(std::io::Cursor::new(raw)).with_guessed_format()?,
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode()
}

fn blocked_error_from_report(report: &ImportReport) -> ImportError {
    ImportError::Blocked(
        report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| format!("{} [{}]: {}", d.location, d.code, d.message))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

pub fn analyze_path(path: &Path) -> Result<(ImportReport, Option<Project>), ImportError> {
    let (report, project) = analyze(path)?;
    let valid_project = if report.can_import { project } else { None };
    Ok((report, valid_project))
}

pub fn import_project_with_report(path: &Path) -> Result<(Project, ImportReport), ImportError> {
    let (report, project) = analyze_path(path)?;
    if report.can_import {
        let project =
            project.ok_or_else(|| ImportError::Blocked("no converted document".into()))?;
        return Ok((project, report));
    }
    Err(blocked_error_from_report(&report))
}

pub fn inspect(path: &Path) -> Result<ImportReport, ImportError> {
    Ok(analyze_path(path)?.0)
}

pub fn import_project(path: &Path) -> Result<Project, ImportError> {
    Ok(import_project_with_report(path)?.0)
}

fn analyze(path: &Path) -> Result<(ImportReport, Option<Project>), ImportError> {
    let source = source::read(path)?;
    let mut report = ImportReport {
        source: path.display().to_string(),
        format: source.format.clone(),
        version: source.version.clone(),
        can_import: false,
        statistics: Statistics::default(),
        diagnostics: vec![],
        binary_fla: None,
        swf: None,
        swc: None,
    };
    let project = match source.format {
        ImportFormat::XflDirectory | ImportFormat::XflArchive => xfl::convert_with_script_warnings(
            &source.files,
            &source.binary_files,
            &source.script_warnings,
            &mut report,
        ),
        ImportFormat::LegacyBinaryFla => source
            .binary
            .as_ref()
            .and_then(|binary| legacy::convert::convert(binary, &mut report)),
        ImportFormat::Swf => {
            let location = path.display().to_string();
            if let Some(container) = source.swf.as_ref() {
                swf::convert(container, &location, &mut report)
            } else {
                report.error(
                    "swf_invalid_container",
                    location,
                    "SWF container could not be loaded for conversion.",
                );
                None
            }
        }
        ImportFormat::Swc => {
            let location = path.display().to_string();
            swc::convert(&source.files, &source.binary_files, &location, &mut report)
        }
        ImportFormat::Figma => {
            match figma::import_figma_path(path, &figma::FigmaImportOptions::default()) {
                Ok((proj, fig_report)) => {
                    let valid = if fig_report.can_import {
                        Some(proj)
                    } else {
                        None
                    };
                    return Ok((fig_report, valid));
                }
                Err(err) => {
                    report.error(
                        "figma_import_failed",
                        path.display().to_string(),
                        err.to_string(),
                    );
                    None
                }
            }
        }
        ImportFormat::Unknown => {
            report.error(
                "unknown_format",
                path.display().to_string(),
                "Source is not a recognized XFL document, XFL ZIP, compound binary FLA or SWF.",
            );
            None
        }
    };
    report.can_import = project.is_some()
        && !report
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error);
    Ok((report, project))
}
