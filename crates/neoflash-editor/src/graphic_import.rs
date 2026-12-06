//! One atomic graphic import shared by the File menu and native file drops.
use crate::{
    app::{Editor, reaches},
    selection::{Selection, SelectionTarget},
    stage_mapping::StageMapping,
};
use eframe::egui::{self, Pos2, Rect};
use neoflash_core::*;
use std::{collections::HashMap, path::PathBuf};

mod preparers;
#[cfg(test)]
mod tests;
mod workflows;

use preparers::*;
pub(crate) use preparers::{
    drop_window_is_front, import_svg_project_from_path, merge_graphic_resources,
};

pub(crate) fn is_supported_video_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "mp4" | "m4v" | "mov" | "webm" | "ogv" | "avi"
            )
        })
}

pub(crate) fn is_known_unsupported_video_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "flv" | "mkv" | "wmv"
            )
        })
}

pub(crate) fn is_video_drop_path(path: &std::path::Path) -> bool {
    is_supported_video_path(path) || is_known_unsupported_video_path(path)
}

#[derive(Clone, Debug)]
pub(crate) struct TimelineDropZone {
    pub panel_rect: Rect,
    pub rows_inner_rect: Rect,
    pub grid_clip: Rect,
    pub grid_origin_x: f32,
    pub cell_width: f32,
    pub row_height: f32,
    pub list_origin_y: f32,
    pub visible_layer_indices: Vec<usize>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TimelineDropPlacement {
    pub frame: u32,
    pub hovered_layer: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum MediaPlacementMode {
    LibraryOnly,
    Stage { point: Option<[f64; 2]> },
    Timeline(TimelineDropPlacement),
}

impl MediaPlacementMode {
    fn places_on_timeline_or_stage(self) -> bool {
        !matches!(self, Self::LibraryOnly)
    }

    fn stage_point(self) -> Option<[f64; 2]> {
        match self {
            Self::Stage { point } => point,
            Self::LibraryOnly | Self::Timeline(_) => None,
        }
    }
}

impl TimelineDropZone {
    pub(crate) fn resolve(
        &self,
        pos: Pos2,
        current_frame: u32,
        is_button: bool,
    ) -> TimelineDropPlacement {
        let max_frames = if is_button { 4 } else { 1_000_000 };
        let frame = if self.grid_clip.width() > 0.0 && pos.x >= self.grid_clip.left() {
            crate::timeline_paint::frame_at_x(
                pos.x,
                self.grid_origin_x,
                self.cell_width,
                max_frames,
            )
        } else if is_button {
            current_frame.min(3)
        } else {
            current_frame.min(999_999)
        };
        let hovered_layer = if pos.y >= self.rows_inner_rect.top()
            && pos.y <= self.rows_inner_rect.bottom()
            && pos.y >= self.list_origin_y
            && self.row_height > 0.0
        {
            let row_idx = ((pos.y - self.list_origin_y) / self.row_height).floor() as usize;
            self.visible_layer_indices.get(row_idx).copied()
        } else {
            None
        };
        TimelineDropPlacement {
            frame,
            hovered_layer,
        }
    }

    pub(crate) fn highlight_rect(&self, pos: Pos2, target_frame: u32) -> Rect {
        if pos.y >= self.rows_inner_rect.top()
            && pos.y <= self.rows_inner_rect.bottom()
            && pos.y >= self.list_origin_y
            && self.row_height > 0.0
        {
            let row_idx = ((pos.y - self.list_origin_y) / self.row_height).floor() as usize;
            if row_idx < self.visible_layer_indices.len() {
                let y0 = self.list_origin_y + row_idx as f32 * self.row_height;
                let y1 = y0 + self.row_height;
                if self.grid_clip.width() > 0.0 && pos.x >= self.grid_clip.left() {
                    let x0 = self.grid_origin_x + target_frame as f32 * self.cell_width;
                    let cell = Rect::from_min_size(
                        Pos2::new(x0, y0),
                        egui::vec2(self.cell_width.max(4.0), self.row_height),
                    )
                    .intersect(self.grid_clip);
                    if cell.is_positive() {
                        return cell;
                    }
                }
                let row_strip = Rect::from_min_max(
                    Pos2::new(self.panel_rect.left(), y0),
                    Pos2::new(self.panel_rect.right(), y1),
                )
                .intersect(self.rows_inner_rect);
                if row_strip.is_positive() {
                    return row_strip;
                }
            }
        }
        self.panel_rect.shrink(neoflash_ui::tokens::space::s1())
    }
}

#[derive(Clone)]
pub(crate) struct PreparedGraphic {
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub elements: Vec<Element>,
    pub vector_effects: Vec<ElementVectorEffects>,
    pub resources: Vec<ResourceUnit>,
    pub notice: Option<String>,
}

#[derive(Clone)]
struct PreparedImportGraphic {
    pub graphic: PreparedGraphic,
    pub timeline_override: Option<Timeline>,
    pub symbol_kind: SymbolKind,
    pub playback: InstancePlayback,
    pub helper_symbols: Vec<Symbol>,
}

#[derive(Clone)]
enum PreparedGraphicBatch {
    None,
    Symbols(Vec<PreparedImportGraphic>),
    Keyframes(Box<PreparedImportGraphic>),
}

impl PreparedGraphicBatch {
    fn is_empty(&self) -> bool {
        matches!(self, Self::None)
    }

    fn is_keyframes(&self) -> bool {
        matches!(self, Self::Keyframes(_))
    }
}

#[derive(Clone)]
struct PreparedAudioFile {
    path: PathBuf,
    stem: String,
    unit: ResourceUnit,
    duration_sec: Option<f64>,
}

fn import_audio_duration(unit: &ResourceUnit) -> Option<f64> {
    crate::timeline_sound::decode_unit(unit)
        .ok()
        .map(|audio| audio.duration())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
}

pub(crate) fn layer_is_dedicated_script_layer(timeline: &Timeline, index: usize) -> bool {
    let Some(layer) = timeline.layers.get(index) else {
        return false;
    };
    let has_no_media_or_elements = layer
        .keyframes
        .iter()
        .all(|k| k.elements.is_empty() && k.sound.is_none() && k.video.is_none());
    if !has_no_media_or_elements {
        return false;
    }
    let named_actions = matches!(
        layer.name.trim().to_ascii_lowercase().as_str(),
        "actions" | "action" | "scripts" | "script"
    );
    named_actions || timeline.layer_owns_any_frame_script(index)
}

fn sole_untouched_blank_layer(timeline: &Timeline) -> Option<usize> {
    if timeline.layers.len() != 1 || layer_is_dedicated_script_layer(timeline, 0) {
        return None;
    }
    let layer = &timeline.layers[0];
    let untouched = layer.properties == neoflash_core::LayerProperties::default()
        && layer_effective_outline_color(timeline, layer).is_none()
        && layer_effectively_visible(timeline, layer)
        && !layer_effectively_locked(timeline, layer)
        && layer.keyframes.len() <= 1
        && layer.keyframes.iter().all(|k| {
            k.frame == 0
                && k.elements.is_empty()
                && k.sound.is_none()
                && k.video.is_none()
                && k.camera.is_none()
                && k.filters.is_empty()
                && k.bitmap_fills.is_empty()
                && k.appearances.is_empty()
                && k.vector_effects.is_empty()
                && k.tween.is_none()
                && k.label.is_empty()
        });
    untouched.then_some(0)
}

fn compatible_audio_layer(
    timeline: &Timeline,
    candidate_layer: Option<usize>,
    target_frame: u32,
) -> Option<usize> {
    candidate_layer.filter(|&index| {
        timeline.layers.get(index).is_some_and(|layer| {
            layer.properties.role == LayerRole::Normal
                && layer.properties.mask.is_none()
                && layer_effective_outline_color(timeline, layer).is_none()
                && layer_effectively_visible(timeline, layer)
                && !layer_effectively_locked(timeline, layer)
                && !layer_is_dedicated_script_layer(timeline, index)
                && layer
                    .keyframes
                    .iter()
                    .all(|key| key.elements.is_empty() && key.video.is_none())
                && layer
                    .keyframes
                    .iter()
                    .find(|key| key.frame == target_frame)
                    .and_then(|key| key.sound.as_ref())
                    .is_none()
        })
    })
}

fn compatible_video_layer(timeline: &Timeline, candidate_layer: Option<usize>) -> Option<usize> {
    candidate_layer.filter(|&index| {
        timeline.layers.get(index).is_some_and(|l| {
            l.properties.role == LayerRole::Normal
                && l.properties.mask.is_none()
                && layer_effective_outline_color(timeline, l).is_none()
                && layer_effectively_visible(timeline, l)
                && !layer_effectively_locked(timeline, l)
                && !layer_is_dedicated_script_layer(timeline, index)
                && l.keyframes
                    .iter()
                    .all(|k| k.sound.is_none() && k.video.is_none())
                && !l
                    .keyframes
                    .iter()
                    .flat_map(|k| &k.elements)
                    .any(|e| matches!(e.kind, ElementKind::Video { .. }))
        })
    })
}

fn compatible_graphic_layer(timeline: &Timeline, candidate_layer: Option<usize>) -> Option<usize> {
    candidate_layer.filter(|&index| {
        timeline.layers.get(index).is_some_and(|layer| {
            layer.properties.role == LayerRole::Normal
                && layer.properties.mask.is_none()
                && layer_effective_outline_color(timeline, layer).is_none()
                && layer_effectively_visible(timeline, layer)
                && !layer_effectively_locked(timeline, layer)
                && !layer_is_dedicated_script_layer(timeline, index)
                && layer
                    .keyframes
                    .iter()
                    .all(|k| k.sound.is_none() && k.video.is_none())
        })
    })
}

#[allow(clippy::too_many_arguments)]
fn stage_audio_attachment(
    symbol: &mut Symbol,
    existing_layer: Option<usize>,
    frame: u32,
    fps: f64,
    duration_sec: Option<f64>,
    resource: Id,
    layer_name: &str,
    rename_default_layer: bool,
) -> (usize, u32) {
    let timeline = &mut symbol.timeline;
    let place_frame = if existing_layer.is_some() { frame } else { 0 };
    let layer_index = existing_layer.unwrap_or_else(|| {
        timeline.layers.push(Layer {
            id: new_id("layer"),
            name: layer_name.to_owned(),
            visible: true,
            locked: false,
            properties: Default::default(),
            keyframes: Vec::new(),
        });
        timeline.layers.len() - 1
    });
    let audio_frames = duration_sec
        .map(|seconds| ((seconds * fps).ceil() as u32).clamp(1, 36_000))
        .unwrap_or(1);
    let needed_end = if symbol.kind == SymbolKind::Button {
        timeline.frame_count.max(place_frame + 1).min(4)
    } else {
        place_frame.saturating_add(audio_frames)
    };
    timeline.frame_count = timeline.frame_count.max(needed_end);
    let layer = &mut timeline.layers[layer_index];
    if rename_default_layer && existing_layer == Some(0) && layer.name == "Layer 1" {
        layer.name = layer_name.to_owned();
    }
    if let Some(end) = &mut layer.properties.end_frame {
        *end = (*end).max(needed_end);
    }
    let key_index = match layer
        .keyframes
        .binary_search_by_key(&place_frame, |key| key.frame)
    {
        Ok(index) => index,
        Err(index) => {
            let elements = sample_layer_authored_pose_at_fps(layer, place_frame, fps);
            layer.keyframes.insert(
                index,
                Keyframe {
                    frame: place_frame,
                    elements,
                    ..Keyframe::default()
                },
            );
            index
        }
    };
    let key = &mut layer.keyframes[key_index];
    key.keyed_properties = None;
    key.motion_keys = None;
    key.roving = false;
    key.sound = Some(FrameSound::new(resource));
    layer.normalize_motion_keys();
    (layer_index, place_frame)
}

#[derive(Clone)]
struct PreparedFileImport {
    swcs: Vec<(PathBuf, neoflash_import::SwcLibrary)>,
    fonts: Vec<ResourceUnit>,
    audio: Vec<PreparedAudioFile>,
    videos: Vec<crate::panels::import_video::PreparedVideoFile>,
    swatches: Vec<GlobalSwatch>,
    palette_file_count: usize,
    graphics: PreparedGraphicBatch,
}

impl PreparedFileImport {
    fn category_count(&self) -> usize {
        usize::from(!self.swcs.is_empty())
            + usize::from(!self.fonts.is_empty())
            + usize::from(!self.audio.is_empty())
            + usize::from(!self.videos.is_empty())
            + usize::from(self.palette_file_count != 0)
            + usize::from(!self.graphics.is_empty())
    }
}

struct StagedSwcReport {
    path: PathBuf,
    library_name: String,
    report: neoflash_import::SwcLinkReport,
}

struct StagedGraphicPlacement {
    layer: Option<usize>,
    placed_frame: u32,
    selection: Option<Selection>,
    library_selected: Option<Id>,
    message: String,
    stops_playback: bool,
}

struct FileImportPlan {
    project: Project,
    swc_reports: Vec<StagedSwcReport>,
    audio_source_paths: Vec<(Id, PathBuf)>,
    resource_selected: Option<Id>,
    audio_attached_count: usize,
    video_imported_paths: Vec<String>,
    target_layer: Option<usize>,
    target_frame: Option<u32>,
    selection: Option<Selection>,
    library_selected: Option<Id>,
    graphic_message: Option<String>,
    stops_playback: bool,
}

impl From<PreparedGraphic> for PreparedImportGraphic {
    fn from(graphic: PreparedGraphic) -> Self {
        Self {
            graphic,
            timeline_override: None,
            symbol_kind: SymbolKind::Graphic,
            playback: InstancePlayback::SingleFrame(0),
            helper_symbols: Vec::new(),
        }
    }
}

const IMPORT_GRAPHICS_EXTENSIONS: &[&str] = &[
    "svg", "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "psd", "psb", "fig", "figma",
    "json", "swf", "swc", "pdf", "ai", "eps", "fxg", "act", "clr", "ase", "mp3", "wav", "ogg",
    "flac", "aac", "m4a", "aif", "aiff", "caf", "opus", "mp4", "m4v", "mov", "webm", "ogv", "avi",
    "ttf", "otf", "ttc", "otc", "woff", "woff2",
];

fn is_figma_graphic_path(path: &std::path::Path, ext: &str) -> bool {
    if matches!(ext, "fig" | "figma") {
        return true;
    }
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".figma.json"))
}

fn path_ext_lower(path: &std::path::Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_palette_ext(ext: &str) -> bool {
    matches!(ext, "act" | "clr" | "ase")
}

fn is_sequence_candidate_image_path(path: &std::path::Path) -> bool {
    matches!(
        path_ext_lower(path).as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff"
    )
}

/// Reject numbered image sequences where two candidate files resolve to the same frame number
/// (for example `walk_1.png` and `walk_01.png` alongside `walk_2.png`) BEFORE decoding bytes or
/// mutating the destination [`Project`] (`T-496C`, Proposal #2).
pub(crate) fn validate_unique_sequence_frame_numbers<P: AsRef<std::path::Path>>(
    inputs: &[P],
    expand_single_seed: bool,
) -> Result<(), String> {
    use std::collections::BTreeMap;

    if inputs.is_empty() {
        return Ok(());
    }

    let first = inputs[0].as_ref();
    let explicit_directory = inputs.len() == 1 && first.is_dir();
    let mut explicit_seed = false;

    let candidates: Vec<PathBuf> = if explicit_directory {
        let mut found = Vec::new();
        let entries = std::fs::read_dir(first).map_err(|e| format!("{}: {e}", first.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_file() && is_sequence_candidate_image_path(&path) {
                found.push(path);
            }
        }
        found.sort();
        found
    } else if inputs.len() == 1 && expand_single_seed && is_sequence_candidate_image_path(first) {
        let Some(file_name) = first.file_name().and_then(|s| s.to_str()) else {
            return Ok(());
        };
        let Some(seed) = neoflash_import::parse_numbered_image_filename(file_name, 0) else {
            return Ok(());
        };
        explicit_seed = true;
        let parent = first
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let mut found = Vec::new();
        let entries =
            std::fs::read_dir(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if !path.is_file() || !is_sequence_candidate_image_path(&path) {
                continue;
            }
            let Some(cand_name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if let Some(item) = neoflash_import::parse_numbered_image_filename(cand_name, 0)
                && item.prefix.eq_ignore_ascii_case(&seed.prefix)
                && item.extension.eq_ignore_ascii_case(&seed.extension)
            {
                found.push(path);
            }
        }
        found.sort();
        found
    } else {
        if inputs.len() < 2
            || inputs
                .iter()
                .any(|p| !is_sequence_candidate_image_path(p.as_ref()))
        {
            return Ok(());
        }
        inputs.iter().map(|p| p.as_ref().to_path_buf()).collect()
    };

    if candidates.len() < 2 {
        return Ok(());
    }

    let mut groups: BTreeMap<(String, String), Vec<(u32, PathBuf)>> = BTreeMap::new();
    let mut unnumbered_count = 0usize;
    for (idx, path) in candidates.iter().enumerate() {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if let Some(item) = neoflash_import::parse_numbered_image_filename(name, idx) {
            groups
                .entry((
                    item.prefix.to_ascii_lowercase(),
                    item.extension.to_ascii_lowercase(),
                ))
                .or_default()
                .push((item.number, path.clone()));
        } else {
            unnumbered_count += 1;
        }
    }

    if groups.is_empty() {
        return Ok(());
    }

    // Multi-file explicit lists only form a sequence when all inputs belong to one numbered family
    // (otherwise editor/CLI falls back to importing independent images such as `hero_1.png` + `villain_1.png`).
    if !explicit_directory && !explicit_seed && (unnumbered_count > 0 || groups.len() > 1) {
        return Ok(());
    }

    let Some((_, dominant)) = groups
        .into_iter()
        .max_by_key(|((p, e), items)| (items.len(), p.len(), e.len()))
    else {
        return Ok(());
    };
    if dominant.len() < 2 {
        return Ok(());
    }

    let mut seen_by_number: BTreeMap<u32, PathBuf> = BTreeMap::new();
    for (number, path) in dominant {
        if let Some(existing) = seen_by_number.get(&number) {
            return Err(format!(
                "Duplicate image sequence frame number {number}: '{}' and '{}' both resolve to frame {number}. Rename or remove one of the conflicting files before importing.",
                existing.display(),
                path.display(),
            ));
        }
        seen_by_number.insert(number, path);
    }
    Ok(())
}

fn format_import_diagnostics(report: &neoflash_import::ImportReport) -> Option<String> {
    let items: Vec<String> = report
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}: {}", d.code, d.location, d.message))
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(items.join(" | "))
    }
}

/// Convert a native Stage drop into the edited symbol's local coordinates.
/// Kept pure so rotated/skewed placement math is covered without a platform drag source.
pub(crate) fn mapped_drop_point(
    mapping: StageMapping,
    origin: Pos2,
    zoom: f32,
    position: Pos2,
) -> [f64; 2] {
    let position = mapping.screen_to_edit(origin, zoom, position);
    [f64::from(position.x), f64::from(position.y)]
}

impl Editor {
    pub(crate) fn import_graphics_dialog(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Graphics, Audio & Libraries", IMPORT_GRAPHICS_EXTENSIONS)
            .pick_files()
        {
            let (figma_paths, other_paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
                .into_iter()
                .partition(|p| crate::panels::figma_import::is_figma_file_path(p));
            if !other_paths.is_empty()
                && let Err(error) = self.import_graphics_paths(&other_paths, None)
            {
                self.notify_with_output(
                    neoflash_ui::components::ToastType::Error,
                    format!("Import failed: {error}"),
                );
            }
            if !figma_paths.is_empty() {
                self.enqueue_figma_import_dialog(
                    figma_paths,
                    crate::panels::figma_import::FigmaImportTarget::Stage { point: None },
                );
            }
        }
    }

    pub(crate) fn import_to_library_dialog(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Graphics, Audio & Libraries", IMPORT_GRAPHICS_EXTENSIONS)
            .pick_files()
        {
            let (figma_paths, other_paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
                .into_iter()
                .partition(|p| crate::panels::figma_import::is_figma_file_path(p));
            if !other_paths.is_empty()
                && let Err(error) = self.import_graphics_to_library_paths(&other_paths)
            {
                self.notify_with_output(
                    neoflash_ui::components::ToastType::Error,
                    format!("Library import failed: {error}"),
                );
            }
            if !figma_paths.is_empty() {
                self.enqueue_figma_import_dialog(
                    figma_paths,
                    crate::panels::figma_import::FigmaImportTarget::Library,
                );
            }
        }
    }

    pub(crate) fn stage_file_drop(
        &mut self,
        ui: &egui::Ui,
        area: Rect,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        if self.beta_feedback.open {
            self.graphic_drop_position = None;
            return;
        }
        let ctx = ui.ctx();
        let pointer = Self::live_viewport_drop_pointer(ctx);
        let (hovering, dropped) = ctx.input(|input| {
            (
                !input.raw.hovered_files.is_empty(),
                input.raw.dropped_files.clone(),
            )
        });
        if hovering {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
            if let Some(position) = pointer {
                self.graphic_drop_position = Some(position);
            }
            let over_other_zone = self.graphic_drop_position.is_some_and(|p| {
                self.timeline_drop_zones
                    .get(&ctx.viewport_id())
                    .is_some_and(|z| z.panel_rect.contains(p))
                    || self
                        .library_drop_rects
                        .get(&ctx.viewport_id())
                        .is_some_and(|r| r.contains(p))
            });
            if !over_other_zone {
                let hot = self.graphic_drop_position.is_some_and(|p| area.contains(p));
                let color = ui.visuals().selection.bg_fill;
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::new("graphic-file-drop"),
                ));
                painter.rect_filled(
                    area.shrink(neoflash_ui::tokens::space::s1()),
                    neoflash_ui::tokens::radius::sm(),
                    color.gamma_multiply(if hot { 0.3 } else { 0.12 }),
                );
                painter.text(
                    area.center(),
                    egui::Align2::CENTER_CENTER,
                    "Drop images, video or audio onto the Stage",
                    egui::FontId::proportional(crate::theme::PANEL_FONT),
                    ui.visuals().text_color(),
                );
            }
        }
        if dropped.is_empty() {
            if !hovering {
                self.graphic_drop_position = None;
            }
            return;
        }
        // Consume once, even when a floating panel causes another viewport pass.
        ctx.input_mut(|input| input.raw.dropped_files.clear());
        let position = pointer
            .or(self.graphic_drop_position.take())
            .unwrap_or(area.center());
        let paths: Option<Vec<_>> = dropped.iter().map(|file| file.path.clone()).collect();
        let Some(paths) = paths else {
            if !area.contains(position) {
                self.message("Drop media onto the Stage, Timeline, or Library.");
            } else {
                self.message("This drop has no local file path. Save the file first, then drag that file onto the Stage.");
            }
            return;
        };
        let (as_paths, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .into_iter()
            .partition(|path| Self::is_actionscript_source_path(path));
        self.deferred_stage_script_drops.extend(as_paths);
        if paths.is_empty() {
            return;
        }
        if area.contains(position) {
            let point = mapped_drop_point(mapping, origin, self.zoom, position);
            let _ = self.import_dropped_media_into_active_document(
                ctx,
                paths,
                MediaPlacementMode::Stage { point: Some(point) },
            );
        } else if ctx.viewport_id() == egui::ViewportId::ROOT
            && position.y <= self.root_top_chrome_bottom()
        {
            // Stale cursor over top chrome (or media dropped on tab strip): place at Stage center.
            let _ = self.import_dropped_media_into_active_document(
                ctx,
                paths,
                MediaPlacementMode::Stage { point: None },
            );
        } else {
            self.message("Drop media onto the Stage, Timeline, or Library.");
        }
    }

    pub(crate) fn timeline_file_drop(&mut self, ui: &egui::Ui, zone: &TimelineDropZone) {
        if self.beta_feedback.open || self.has_modal_dialog_in(ui.ctx()) {
            return;
        }
        let ctx = ui.ctx();
        let mut pointer = Self::live_viewport_drop_pointer(ctx);
        let (hovering, dropped) = ctx.input(|input| {
            (
                !input.raw.hovered_files.is_empty(),
                input.raw.dropped_files.clone(),
            )
        });
        if !hovering && dropped.is_empty() {
            return;
        }
        let in_floating = ctx.viewport_id() != egui::ViewportId::ROOT
            || self.detached.rendering_floating_window.is_some();
        let embedded_native_drop = self
            .detached
            .rendering_floating_window
            .is_some_and(|(_, embedded_drained)| embedded_drained);
        if in_floating
            && (pointer.is_none()
                || (embedded_native_drop && !zone.panel_rect.contains(pointer.unwrap_or_default())))
        {
            pointer = Some(zone.panel_rect.center());
        }
        let Some(pos) = pointer else {
            return;
        };
        let in_zone = zone.panel_rect.contains(pos)
            || (in_floating
                && pos.x >= zone.panel_rect.left()
                && pos.x <= zone.panel_rect.right()
                && pos.y >= 0.0
                && pos.y <= zone.panel_rect.bottom());
        if !in_zone || (!embedded_native_drop && !drop_window_is_front(ctx, pos)) {
            return;
        }
        let is_button = self.symbol().kind == SymbolKind::Button;
        let placement = zone.resolve(pos, self.frame, is_button);
        if hovering {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
            let color = ui.visuals().selection.bg_fill;
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::new(("timeline-file-drop", ctx.viewport_id())),
            ));
            let highlight = if is_button {
                zone.highlight_rect(pos, placement.frame)
            } else {
                zone.panel_rect.shrink(neoflash_ui::tokens::space::s1())
            };
            painter.rect_filled(
                highlight,
                neoflash_ui::tokens::radius::sm(),
                color.gamma_multiply(0.22),
            );
            painter.text(
                zone.panel_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drop audio, video or images onto Timeline",
                egui::FontId::proportional(crate::theme::PANEL_FONT),
                ui.visuals().text_color(),
            );
        }
        if dropped.is_empty() {
            return;
        }
        ctx.input_mut(|input| input.raw.dropped_files.clear());
        let paths: Option<Vec<_>> = dropped.iter().map(|file| file.path.clone()).collect();
        let Some(paths) = paths else {
            self.message(
                "This drop has no local file path. Save the file first, then drag it onto the Timeline.",
            );
            return;
        };
        let (as_paths, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .into_iter()
            .partition(|path| Self::is_actionscript_source_path(path));
        self.deferred_stage_script_drops.extend(as_paths);
        if paths.is_empty() {
            return;
        }
        let _ = self.import_dropped_media_into_active_document(
            ctx,
            paths,
            MediaPlacementMode::Timeline(placement),
        );
    }

    pub(crate) fn library_file_drop(&mut self, ui: &egui::Ui, area: Rect) {
        if self.beta_feedback.open || self.has_modal_dialog_in(ui.ctx()) {
            return;
        }
        let ctx = ui.ctx();
        let mut pointer = Self::live_viewport_drop_pointer(ctx);
        let (hovering, dropped) = ctx.input(|input| {
            (
                !input.raw.hovered_files.is_empty(),
                input.raw.dropped_files.clone(),
            )
        });
        if !hovering && dropped.is_empty() {
            return;
        }
        let in_floating = ctx.viewport_id() != egui::ViewportId::ROOT
            || self.detached.rendering_floating_window.is_some();
        let embedded_native_drop = self
            .detached
            .rendering_floating_window
            .is_some_and(|(_, embedded_drained)| embedded_drained);
        if in_floating
            && (pointer.is_none()
                || (embedded_native_drop && !area.contains(pointer.unwrap_or_default())))
        {
            pointer = Some(area.center());
        }
        let Some(pos) = pointer else {
            return;
        };
        let in_area = area.contains(pos)
            || (in_floating
                && pos.x >= area.left()
                && pos.x <= area.right()
                && pos.y >= 0.0
                && pos.y <= area.bottom());
        if !in_area || (!embedded_native_drop && !drop_window_is_front(ctx, pos)) {
            return;
        }
        if hovering {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
            let color = ui.visuals().selection.bg_fill;
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::new(("library-file-drop", ctx.viewport_id())),
            ));
            painter.rect_filled(
                area.shrink(neoflash_ui::tokens::space::s1()),
                neoflash_ui::tokens::radius::sm(),
                color.gamma_multiply(0.22),
            );
            painter.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "Drop audio, video or images into Library",
                egui::FontId::proportional(crate::theme::PANEL_FONT),
                ui.visuals().text_color(),
            );
        }
        if dropped.is_empty() {
            return;
        }
        ctx.input_mut(|input| input.raw.dropped_files.clear());
        let paths: Option<Vec<_>> = dropped.iter().map(|file| file.path.clone()).collect();
        let Some(paths) = paths else {
            self.message(
                "This drop has no local file path. Save the file first, then drag it into the Library.",
            );
            return;
        };
        let (as_paths, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .into_iter()
            .partition(|path| Self::is_actionscript_source_path(path));
        self.deferred_stage_script_drops.extend(as_paths);
        if paths.is_empty() {
            return;
        }
        let _ = self.import_dropped_media_into_active_document(
            ctx,
            paths,
            MediaPlacementMode::LibraryOnly,
        );
    }

    pub(crate) fn import_dropped_media_into_active_document(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        mode: MediaPlacementMode,
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        if paths
            .iter()
            .any(|path| is_known_unsupported_video_path(path))
        {
            self.message(
                "Video import supports H.264 MP4/M4V/MOV, VP9 WebM, Ogg and AVI video. Transcode this file, then drop it again.",
            );
            return false;
        }
        let (figma_paths, other_paths): (Vec<PathBuf>, Vec<PathBuf>) = match mode {
            MediaPlacementMode::Stage { .. } | MediaPlacementMode::LibraryOnly => paths
                .into_iter()
                .partition(|path| crate::panels::figma_import::is_figma_file_path(path)),
            MediaPlacementMode::Timeline(_) => (Vec::new(), paths),
        };
        let mut succeeded = false;
        if !other_paths.is_empty() {
            let only_videos = other_paths.iter().all(|p| is_supported_video_path(p));
            match self.import_media_paths(&other_paths, mode) {
                Ok(()) => succeeded = true,
                Err(error) => {
                    if only_videos {
                        self.message(format!("Video import failed: {error}"));
                    } else {
                        self.notify_with_output(
                            neoflash_ui::components::ToastType::Error,
                            format!("Import failed: {error}"),
                        );
                    }
                }
            }
        }
        if !figma_paths.is_empty() {
            let target = match mode {
                MediaPlacementMode::Stage { point } => {
                    crate::panels::figma_import::FigmaImportTarget::Stage { point }
                }
                MediaPlacementMode::LibraryOnly | MediaPlacementMode::Timeline(_) => {
                    // `timeline_file_drop` partitions `.fig` paths into `Stage { point: None }`;
                    // any non-Stage mode stays side-effect-free on Stage/Timeline.
                    crate::panels::figma_import::FigmaImportTarget::Library
                }
            };
            self.open_figma_import_dialog(ctx, figma_paths, target);
            succeeded = true;
        }
        succeeded
    }

    pub(crate) fn stage_library_drop(
        &mut self,
        ui: &egui::Ui,
        area: Rect,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        if self.library_panel.drag.is_none() {
            return;
        }
        let ctx = ui.ctx();
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.library_panel.drag = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        let pointer = crate::native_screens::pointer_state()
            .and_then(|(global, down)| {
                ctx.input(|input| input.viewport().inner_rect)
                    .map(|inner| (global / ctx.zoom_factor() - inner.min.to_vec2(), down))
            })
            .or_else(|| {
                ctx.input(|input| {
                    input
                        .pointer
                        .latest_pos()
                        .map(|p| (p, input.pointer.primary_down()))
                })
            });
        let Some((position, down)) = pointer else {
            return;
        };
        let alt = ctx.input(|input| input.modifiers.alt);
        let hit = area.contains(position) && drop_window_is_front(ctx, position);
        if hit {
            match &self.library_panel.drag {
                Some(crate::library::LibraryDrag::Symbol(sym_id)) => {
                    let sym_id = sym_id.clone();
                    let new_name = self
                        .project
                        .symbol(&sym_id)
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| sym_id.clone());
                    let swap_target = alt
                        .then(|| self.stage_swap_target_info(ui, area, origin, mapping, &sym_id))
                        .flatten();
                    if let Some((_, target_rect)) = &swap_target
                        && target_rect.is_finite()
                        && target_rect.is_positive()
                    {
                        neoflash_ui::components::canvas::paint_selection_box(
                            &ui.painter_at(area),
                            ctx,
                            *target_rect,
                            neoflash_ui::components::canvas::SelectionKind::Symbol,
                        );
                    }
                    let label = if let Some((old_name, _)) = swap_target {
                        format!("Replace “{old_name}” with “{new_name}”")
                    } else {
                        format!("Place “{new_name}”")
                    };
                    let ghost_painter = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Tooltip,
                        egui::Id::new("library-symbol-stage-drag-ghost"),
                    ));
                    neoflash_ui::components::drag_ghost_at(
                        &ghost_painter,
                        ctx,
                        position + egui::vec2(12., 12.),
                        &label,
                    );
                }
                Some(crate::library::LibraryDrag::Resource(_)) => {
                    ui.painter_at(area).rect_stroke(
                        area.shrink(3.),
                        2.,
                        egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color),
                        egui::StrokeKind::Inside,
                    );
                    ctx.set_cursor_icon(egui::CursorIcon::Copy);
                }
                Some(crate::library::LibraryDrag::Folder(_)) | None => {}
            }
        }
        if down {
            return;
        }
        if !hit {
            let floating_timeline_open = self.workspace.floating.iter().any(|w| {
                w.panels().contains(&crate::workspace::PanelId::Timeline)
                    && self
                        .workspace
                        .is_panel_visible(crate::workspace::PanelId::Timeline)
            });
            if !floating_timeline_open
                && !(alt
                    && matches!(
                        self.library_panel.drag,
                        Some(crate::library::LibraryDrag::Symbol(_))
                    ))
            {
                self.library_panel.drag = None;
            }
            return;
        }
        let payload = self.library_panel.drag.take().unwrap();
        self.cancel_selection_gesture();
        if alt
            && let crate::library::LibraryDrag::Symbol(ref id) = payload
            && (self.can_swap_instance_symbol(id) || self.can_swap_layer_symbol(self.layer, id))
        {
            self.swap_layer_or_selected_symbol(self.layer, id);
            return;
        }
        let point = Some(mapped_drop_point(mapping, origin, self.zoom, position));
        let result = match payload {
            crate::library::LibraryDrag::Symbol(id) => self.place_library_symbol(ctx, &id, point),
            crate::library::LibraryDrag::Resource(id) => {
                self.place_library_resource(&id, MediaPlacementMode::Stage { point })
            }
            crate::library::LibraryDrag::Folder(_) => Ok(()),
        };
        if let Err(error) = result {
            self.message(format!("Cannot place on Stage: {error}"));
        }
    }

    pub(crate) fn timeline_library_drop(
        &mut self,
        ui: &egui::Ui,
        zone: &TimelineDropZone,
        p: &neoflash_ui::tokens::Palette,
    ) {
        let Some(drag_payload) = self.library_panel.drag.clone() else {
            return;
        };
        if matches!(drag_payload, crate::library::LibraryDrag::Folder(_)) {
            return;
        }
        let ctx = ui.ctx();
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.library_panel.drag = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        let pointer = crate::native_screens::pointer_state()
            .and_then(|(global, down)| {
                ctx.input(|input| input.viewport().inner_rect)
                    .map(|inner| (global / ctx.zoom_factor() - inner.min.to_vec2(), down))
            })
            .or_else(|| {
                ctx.input(|input| {
                    let mut released = None;
                    for event in &input.events {
                        if let egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            ..
                        } = event
                        {
                            released = Some(*pos);
                        }
                    }
                    input
                        .pointer
                        .latest_pos()
                        .or(released)
                        .map(|pt| (pt, input.pointer.primary_down()))
                })
            });
        let Some((pos, down)) = pointer else {
            return;
        };
        let hit = zone.panel_rect.contains(pos) && drop_window_is_front(ctx, pos);
        if !hit {
            return;
        }
        let alt = ctx.input(|input| input.modifiers.alt);
        let is_button = self.symbol().kind == SymbolKind::Button;
        let placement = zone.resolve(pos, self.frame, is_button);

        if alt
            && let crate::library::LibraryDrag::Symbol(ref sym_id) = drag_payload
            && (zone.rows_inner_rect.contains(pos) || zone.grid_clip.contains(pos))
            && let Some(target_layer_idx) = placement.hovered_layer
            && self.can_swap_layer_symbol(target_layer_idx, sym_id)
        {
            if let Some(row_idx) = zone
                .visible_layer_indices
                .iter()
                .position(|&idx| idx == target_layer_idx)
            {
                let highlight = Rect::from_min_max(
                    Pos2::new(
                        zone.rows_inner_rect.left(),
                        zone.list_origin_y + row_idx as f32 * zone.row_height,
                    ),
                    Pos2::new(
                        zone.rows_inner_rect.right(),
                        zone.list_origin_y + (row_idx + 1) as f32 * zone.row_height,
                    ),
                )
                .intersect(zone.rows_inner_rect);
                let hp = ui.painter_at(zone.rows_inner_rect);
                hp.rect_filled(highlight, 0., p.timeline_row_selected);
                hp.rect_stroke(
                    highlight,
                    0.,
                    egui::Stroke::new(1.0_f32, p.accent_default),
                    egui::StrokeKind::Inside,
                );
            }
            let layer_name = self.symbol().timeline.layers[target_layer_idx].name.clone();
            let ghost_painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::new("library-symbol-timeline-swap-ghost"),
            ));
            neoflash_ui::components::drag_ghost_at(
                &ghost_painter,
                ctx,
                pos + egui::vec2(12., 12.),
                &format!("Replace on all keyframes of “{layer_name}”"),
            );
            if !down {
                self.library_panel.drag = None;
                let previous_layer = self.layer;
                self.layer = target_layer_idx;
                if self.layer != previous_layer {
                    self.clear_timeline_frame_selection();
                }
                self.swap_layer_or_selected_symbol(target_layer_idx, sym_id);
            }
            return;
        }

        let item_name = match &drag_payload {
            crate::library::LibraryDrag::Symbol(sym_id) => self
                .project
                .symbol(sym_id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| sym_id.clone()),
            crate::library::LibraryDrag::Resource(res_id) => self
                .project
                .resources
                .iter()
                .find(|r| &r.id == res_id)
                .map(|r| {
                    std::path::Path::new(&r.path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(r.path.as_str())
                        .to_owned()
                })
                .unwrap_or_else(|| res_id.clone()),
            crate::library::LibraryDrag::Folder(_) => String::new(),
        };
        let will_reuse_row = match &drag_payload {
            crate::library::LibraryDrag::Symbol(_) => {
                compatible_graphic_layer(&self.symbol().timeline, placement.hovered_layer).is_some()
            }
            crate::library::LibraryDrag::Resource(res_id) => self
                .project
                .resources
                .iter()
                .find(|r| &r.id == res_id)
                .is_some_and(|unit| {
                    if unit.is_audio() {
                        compatible_audio_layer(
                            &self.symbol().timeline,
                            placement.hovered_layer,
                            placement.frame,
                        )
                        .is_some()
                    } else if unit.is_video() {
                        compatible_video_layer(&self.symbol().timeline, placement.hovered_layer)
                            .is_some()
                    } else {
                        compatible_graphic_layer(&self.symbol().timeline, placement.hovered_layer)
                            .is_some()
                    }
                }),
            crate::library::LibraryDrag::Folder(_) => false,
        };
        let preview_frame = if will_reuse_row { placement.frame } else { 0 };
        let highlight = if will_reuse_row {
            zone.highlight_rect(pos, preview_frame)
        } else {
            zone.panel_rect.shrink(neoflash_ui::tokens::space::s1())
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new(("library-timeline-drop", ctx.viewport_id())),
        ));
        painter.rect_filled(
            highlight,
            neoflash_ui::tokens::radius::sm(),
            ui.visuals().selection.bg_fill.gamma_multiply(0.22),
        );
        painter.rect_stroke(
            highlight,
            neoflash_ui::tokens::radius::sm(),
            egui::Stroke::new(1.0_f32, p.accent_default),
            egui::StrokeKind::Inside,
        );
        neoflash_ui::components::drag_ghost_at(
            &painter,
            ctx,
            pos + egui::vec2(12., 12.),
            &format!("Place “{item_name}” at frame {}", preview_frame + 1),
        );
        ctx.set_cursor_icon(egui::CursorIcon::Copy);

        if down {
            return;
        }
        let payload = self.library_panel.drag.take().unwrap();
        self.cancel_selection_gesture();
        let result = match payload {
            crate::library::LibraryDrag::Symbol(id) => self.place_library_symbol_with_mode(
                ctx,
                &id,
                MediaPlacementMode::Timeline(placement),
            ),
            crate::library::LibraryDrag::Resource(id) => {
                self.place_library_resource(&id, MediaPlacementMode::Timeline(placement))
            }
            crate::library::LibraryDrag::Folder(_) => Ok(()),
        };
        if let Err(error) = result {
            self.message(format!("Cannot place on Timeline: {error}"));
        }
    }

    fn stage_swap_target_info(
        &self,
        ui: &egui::Ui,
        area: Rect,
        origin: Pos2,
        mapping: StageMapping,
        new_symbol_id: &str,
    ) -> Option<(String, Rect)> {
        let mut target_el_id: Option<Id> = None;
        let mut old_sym_id: Option<Id> = None;
        if self.can_swap_instance_symbol(new_symbol_id) {
            for (target, el) in self.sampled_targets() {
                if !self.target_editable(&target) {
                    continue;
                }
                if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                    target_el_id = Some(el.id);
                    old_sym_id = Some(symbol_id.clone());
                    break;
                }
            }
        }
        if old_sym_id.is_none() && self.can_swap_layer_symbol(self.layer, new_symbol_id) {
            let timeline = &self.symbol().timeline;
            if let Some(layer) = timeline.layers.get(self.layer) {
                for el in
                    sample_layer_in_at_fps(timeline, layer, self.frame, f64::from(self.project.fps))
                {
                    if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                        target_el_id = Some(el.id);
                        old_sym_id = Some(symbol_id.clone());
                        break;
                    }
                }
                if old_sym_id.is_none() {
                    old_sym_id = layer
                        .keyframes
                        .iter()
                        .flat_map(|k| &k.elements)
                        .find_map(|el| match &el.kind {
                            ElementKind::Instance { symbol_id, .. } => Some(symbol_id.clone()),
                            _ => None,
                        });
                }
            }
        }
        let old_sym_id = old_sym_id?;
        let old_name = self
            .project
            .symbol(&old_sym_id)
            .map(|s| s.name.clone())
            .unwrap_or(old_sym_id);
        let mut screen_rect = Rect::NOTHING;
        if let Some(el_id) = target_el_id {
            let painter = ui.painter_at(area);
            let scene = self.presented_authored_scene(self.show_layer_masking(ui.ctx()));
            let context_bounds = scene
                .draws
                .iter()
                .filter(|d| d.item.instance_path.first() == Some(&el_id))
                .fold(Rect::NOTHING, |acc, d| {
                    acc.union(crate::stage_selection::mapped_world_bounds(
                        &d.item, &painter, mapping,
                    ))
                });
            if context_bounds.is_finite() && context_bounds.is_positive() {
                screen_rect = Rect::from_min_max(
                    origin + context_bounds.min.to_vec2() * self.zoom,
                    origin + context_bounds.max.to_vec2() * self.zoom,
                );
            }
        }
        Some((old_name, screen_rect))
    }

    pub(crate) fn import_graphics_paths(
        &mut self,
        paths: &[PathBuf],
        point: Option<[f64; 2]>,
    ) -> Result<(), String> {
        self.import_media_paths(paths, MediaPlacementMode::Stage { point })
    }

    pub(crate) fn import_graphics_to_library_paths(
        &mut self,
        paths: &[PathBuf],
    ) -> Result<(), String> {
        self.import_media_paths(paths, MediaPlacementMode::LibraryOnly)
    }

    pub(crate) fn import_media_paths(
        &mut self,
        paths: &[PathBuf],
        mode: MediaPlacementMode,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        if paths.len() > 64 {
            return Err("Import at most 64 graphics at once.".into());
        }
        if paths
            .iter()
            .any(|path| is_known_unsupported_video_path(path))
        {
            return Err(
                "Video import supports H.264 MP4/M4V/MOV, VP9 WebM, Ogg and AVI video. Transcode this file, then drop it again."
                    .into(),
            );
        }

        let place_on_stage = mode.places_on_timeline_or_stage();

        // Partition SWC libraries, audio files, video files, font files, colour palettes, and graphic/interchange files.
        let mut swc_paths = Vec::new();
        let mut audio_paths = Vec::new();
        let mut video_paths = Vec::new();
        let mut font_paths = Vec::new();
        let mut palette_paths = Vec::new();
        let mut graphic_paths = Vec::new();
        for path in paths {
            let ext = path_ext_lower(path);
            if ext == "swc" {
                swc_paths.push(path.clone());
            } else if crate::resources::is_audio_import_path(path) {
                audio_paths.push(path.clone());
            } else if is_supported_video_path(path) {
                video_paths.push(path.clone());
            } else if crate::resources::is_font_import_path(path) {
                font_paths.push(path.clone());
            } else if is_palette_ext(&ext) {
                palette_paths.push(path.clone());
            } else {
                graphic_paths.push(path.clone());
            }
        }

        // Decode every external input before mutating editor or document state.
        let mut parsed_swatches = Vec::new();
        for pal_path in &palette_paths {
            let display = pal_path.display().to_string();
            let bytes = std::fs::read(pal_path).map_err(|e| format!("{display}: {e}"))?;
            let mut swatches = Self::parse_palette_file_bytes(&bytes, &display)?;
            parsed_swatches.append(&mut swatches);
        }

        let used = self
            .project
            .resources
            .iter()
            .try_fold(0usize, |total, resource| {
                total.checked_add(resource.byte_len())
            })
            .ok_or("Project resource byte count overflowed.")?;
        let mut remaining = MAX_RESOURCE_TOTAL_BYTES.saturating_sub(used);

        let mut items = Vec::with_capacity(graphic_paths.len());
        let seq_opts = self.workspace.sequence_import_options.clone();
        let prepared_graphics = if graphic_paths.is_empty() {
            PreparedGraphicBatch::None
        } else {
            let sequence_request =
                graphic_paths.len() >= 2 || (graphic_paths.len() == 1 && graphic_paths[0].is_dir());
            let imported_sequence = if sequence_request {
                validate_unique_sequence_frame_numbers(&graphic_paths, false)
                    .map_err(|error| format!("Image sequence import failed: {error}"))?;
                neoflash_import::import_numbered_image_sequence_paths_with_options(
                    &graphic_paths,
                    false,
                    &seq_opts,
                )
                .map_err(|error| format!("Image sequence import failed: {error}"))?
            } else {
                None
            };

            if let Some(imported_sequence) = imported_sequence {
                if place_on_stage
                    && seq_opts.placement
                        == neoflash_import::ImageSequencePlacement::KeyframesOnSingleLayer
                {
                    PreparedGraphicBatch::Keyframes(Box::new(prepare_sequence_graphic(
                        imported_sequence,
                        neoflash_import::ImageSequencePlacement::KeyframesOnSingleLayer,
                        &mut remaining,
                    )?))
                } else {
                    let seq_item = prepare_sequence_graphic(
                        imported_sequence,
                        seq_opts.placement,
                        &mut remaining,
                    )?;
                    items.push(seq_item);
                    PreparedGraphicBatch::Symbols(items)
                }
            } else {
                for path in &graphic_paths {
                    let ext = path_ext_lower(path);
                    let item = if is_figma_graphic_path(path, &ext) {
                        prepare_figma_graphic(path, &mut remaining)?
                    } else {
                        match ext.as_str() {
                            "psd" | "psb" => prepare_psd_graphic(path, &mut remaining)?,
                            "swf" => prepare_swf_graphic(path, &mut remaining)?,
                            "pdf" | "ai" | "eps" => prepare_pdf_ai_graphic(path, &mut remaining)?,
                            "fxg" => prepare_fxg_graphic(path)?,
                            _ => {
                                let unit = crate::resources::read_resource(path, remaining)?;
                                remaining = remaining.saturating_sub(unit.byte_len());
                                let name = path
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("Graphic")
                                    .to_owned();
                                PreparedImportGraphic::from(prepare_graphic(unit, name)?)
                            }
                        }
                    };
                    items.push(item);
                }
                PreparedGraphicBatch::Symbols(items)
            }
        };

        let mut loaded_swcs = Vec::with_capacity(swc_paths.len());
        for swc_path in &swc_paths {
            let library = neoflash_import::import_swc(swc_path)
                .map_err(|error| format!("{}: {error}", swc_path.display()))?;
            loaded_swcs.push((swc_path.clone(), library));
        }

        let mut fonts = Vec::with_capacity(font_paths.len());
        for font_path in &font_paths {
            let unit = crate::resources::read_font_resource(font_path, remaining)?;
            remaining = remaining.saturating_sub(unit.byte_len());
            fonts.push(unit);
        }
        let mut audio = Vec::with_capacity(audio_paths.len());
        for audio_path in &audio_paths {
            let unit = crate::resources::read_audio_resource(audio_path, remaining)?;
            remaining = remaining.saturating_sub(unit.byte_len());
            let duration_sec = if place_on_stage {
                import_audio_duration(&unit)
            } else {
                None
            };
            let stem = audio_path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Sound")
                .to_owned();
            audio.push(PreparedAudioFile {
                path: audio_path.clone(),
                stem,
                unit,
                duration_sec,
            });
        }
        let mut videos = Vec::with_capacity(video_paths.len());
        for video_path in &video_paths {
            let prepared_video = self.prepare_video_file_for_import(video_path, &mut remaining)?;
            videos.push(prepared_video);
        }

        let prepared = PreparedFileImport {
            swcs: loaded_swcs,
            fonts,
            audio,
            videos,
            swatches: parsed_swatches,
            palette_file_count: palette_paths.len(),
            graphics: prepared_graphics,
        };

        let baseline = self.project.clone();
        let mut plan = self.build_file_import_plan(baseline.clone(), &prepared, mode)?;
        self.finish_edits();
        if self.project != baseline {
            drop(plan);
            plan = self.build_file_import_plan(self.project.clone(), &prepared, mode)?;
        }

        let label = self.file_import_history_label(&prepared, place_on_stage);
        let FileImportPlan {
            project,
            swc_reports,
            audio_source_paths,
            resource_selected,
            audio_attached_count,
            video_imported_paths,
            target_layer,
            target_frame,
            selection,
            library_selected,
            graphic_message,
            stops_playback,
        } = plan;
        if stops_playback {
            self.set_playing(false);
        }
        let clears_timeline_range = target_layer.is_some() || target_frame.is_some();
        self.transact_named(label, |editor| {
            editor.project = project;
            if let Some(layer) = target_layer {
                editor.layer = layer;
            }
            if let Some(frame) = target_frame {
                let last = editor.symbol().timeline.frame_count.saturating_sub(1);
                editor.frame = frame.min(last);
            }
            if clears_timeline_range {
                editor.clear_timeline_frame_selection();
            }
            if let Some(selection) = selection {
                editor.selection = selection;
            }
            if let Some(symbol) = library_selected {
                editor.library_selected = Some(symbol);
            }
        });

        for (id, path) in audio_source_paths {
            self.timeline_audio.source_paths.insert(id, path);
        }
        if resource_selected.is_some() {
            self.resource_panel.selected = resource_selected;
            self.resource_panel.baseline = None;
        }

        self.emit_swc_import_reports(&swc_reports);
        if !prepared.fonts.is_empty() {
            self.show_panel(crate::workspace::PanelId::Library);
            self.message(format!(
                "Imported {} font file(s) into the Library.",
                prepared.fonts.len()
            ));
        }
        if !prepared.audio.is_empty() {
            if audio_attached_count > 0 {
                if prepared.graphics.is_empty() && prepared.videos.is_empty() {
                    self.show_frame_sound();
                } else {
                    self.show_panel(crate::workspace::PanelId::Properties);
                }
                self.message(format!(
                    "Imported {} audio file(s) and attached sound to the timeline.",
                    prepared.audio.len()
                ));
            } else {
                self.show_panel(crate::workspace::PanelId::Library);
                self.message(format!(
                    "Imported {} audio file(s) into the Library.",
                    prepared.audio.len()
                ));
            }
        }
        if !video_imported_paths.is_empty() {
            if place_on_stage {
                if video_imported_paths.len() == 1
                    && prepared.graphics.is_empty()
                    && prepared.audio.is_empty()
                {
                    self.message(format!("Imported video {}.", video_imported_paths[0]));
                } else {
                    self.message(format!(
                        "Imported {} video file(s).",
                        video_imported_paths.len()
                    ));
                }
            } else {
                self.show_panel(crate::workspace::PanelId::Library);
                self.message(format!(
                    "Imported {} video file(s) into the Library.",
                    video_imported_paths.len()
                ));
            }
        }
        if prepared.graphics.is_empty()
            && prepared.videos.is_empty()
            && prepared.palette_file_count != 0
        {
            self.message(format!(
                "Imported {} swatch(es) from {} palette file(s).",
                prepared.swatches.len(),
                prepared.palette_file_count
            ));
        }
        if let Some(message) = graphic_message {
            self.message(message);
        }
        Ok(())
    }

    fn build_file_import_plan(
        &self,
        mut candidate: Project,
        prepared: &PreparedFileImport,
        mode: MediaPlacementMode,
    ) -> Result<FileImportPlan, String> {
        let place_on_stage = mode.places_on_timeline_or_stage();
        let mut swc_reports = Vec::with_capacity(prepared.swcs.len());
        for (path, library) in &prepared.swcs {
            let report = neoflash_import::link_swc_into_project(
                &mut candidate,
                library,
                neoflash_import::SwcConflictPolicy::PreferNewer,
            )
            .map_err(|error| format!("{}: {error}", path.display()))?;
            swc_reports.push(StagedSwcReport {
                path: path.clone(),
                library_name: library.name.clone(),
                report,
            });
        }

        let mut resource_selected = None;
        if !prepared.fonts.is_empty() {
            if prepared.fonts.len() + candidate.resources.len() > neoflash_core::MAX_RESOURCES {
                return Err("The project supports at most 1024 resource files.".into());
            }
            candidate.format_version = candidate.format_version.max(3);
            for prepared_unit in &prepared.fonts {
                let mut unit = prepared_unit.clone();
                unit.path = crate::resources::unique_imported_resource_path(
                    &candidate.resources,
                    &unit.path,
                );
                resource_selected = Some(unit.id.clone());
                candidate.resources.push(unit.clone());
                crate::resources::upsert_imported_font_embedding_metadata(
                    &mut candidate.resources,
                    &unit,
                )?;
            }
        }

        if !prepared.audio.is_empty() {
            if prepared.audio.len() + candidate.resources.len() > neoflash_core::MAX_RESOURCES {
                return Err("The project supports at most 1024 resource files.".into());
            }
            candidate.format_version = candidate.format_version.max(3);
            for audio_item in &prepared.audio {
                let mut unit = audio_item.unit.clone();
                unit.path = crate::resources::unique_imported_resource_path(
                    &candidate.resources,
                    &unit.path,
                );
                resource_selected = Some(unit.id.clone());
                candidate.resources.push(unit);
            }
        }

        let mut staged_videos = Vec::with_capacity(prepared.videos.len());
        let mut video_imported_paths = Vec::with_capacity(prepared.videos.len());
        for video in &prepared.videos {
            let (res_id, rel_path) = Self::upsert_prepared_video_resource(&mut candidate, video)?;
            resource_selected = Some(res_id.clone());
            video_imported_paths.push(rel_path);
            staged_videos.push((res_id, video));
        }

        if !prepared.swatches.is_empty() {
            Self::merge_swatches_into_project(&mut candidate, &prepared.swatches);
        }

        if !place_on_stage {
            let graphic_placement = match &prepared.graphics {
                PreparedGraphicBatch::None => None,
                PreparedGraphicBatch::Symbols(items) => Some(self.stage_prepared_import_graphics(
                    &mut candidate,
                    items.clone(),
                    None,
                    false,
                )?),
                PreparedGraphicBatch::Keyframes(item) => {
                    Some(self.stage_prepared_import_graphics(
                        &mut candidate,
                        vec![item.as_ref().clone()],
                        None,
                        false,
                    )?)
                }
            };
            let (library_selected, graphic_message) = match graphic_placement {
                Some(staged) => (staged.library_selected, Some(staged.message)),
                None => (None, None),
            };
            candidate.pin_displaced_frame_script_layers(&self.project);
            crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
            candidate.validate().map_err(|error| error.to_string())?;
            let audio_source_paths = prepared
                .audio
                .iter()
                .map(|a| (a.unit.id.clone(), a.path.clone()))
                .collect();
            return Ok(FileImportPlan {
                project: candidate,
                swc_reports,
                audio_source_paths,
                resource_selected,
                audio_attached_count: 0,
                video_imported_paths,
                target_layer: None,
                target_frame: None,
                selection: None,
                library_selected,
                graphic_message,
                stops_playback: false,
            });
        }

        let before_timeline_plan = candidate.clone();
        let symbol_id = self.symbol_id().to_owned();
        let is_button = candidate
            .symbol(&symbol_id)
            .is_some_and(|s| s.kind == SymbolKind::Button);
        let is_timeline_drop = matches!(mode, MediaPlacementMode::Timeline(_));
        let separate_graphic_layers =
            is_timeline_drop || !staged_videos.is_empty() || prepared.audio.len() > 1;
        let graphic_track_count = match &prepared.graphics {
            PreparedGraphicBatch::None => 0,
            PreparedGraphicBatch::Keyframes(_) => 1,
            PreparedGraphicBatch::Symbols(items) => {
                if separate_graphic_layers {
                    items.len()
                } else {
                    usize::from(!items.is_empty())
                }
            }
        };
        let total_tracks = prepared.audio.len() + staged_videos.len() + graphic_track_count;
        let single_track = total_tracks == 1;
        let (base_frame, candidate_layer_idx, rename_blank_timeline_layer) = match mode {
            MediaPlacementMode::Stage { .. } | MediaPlacementMode::LibraryOnly => (
                if is_button {
                    self.frame.min(3)
                } else {
                    self.frame.min(999_999)
                },
                Some(self.layer),
                false,
            ),
            MediaPlacementMode::Timeline(tl) => {
                if is_button {
                    if single_track {
                        (tl.frame.min(3), tl.hovered_layer, false)
                    } else {
                        (0, None, false)
                    }
                } else {
                    // After Effects–style Finder drop onto Timeline: imported tracks always start
                    // at Frame 1 (`frame = 0`) without leading blank frames; reuse the sole
                    // untouched empty `Layer 1` on a brand-new document, otherwise create
                    // dedicated stem-named tracks above existing layers.
                    let blank_sole = single_track
                        .then(|| {
                            candidate
                                .symbol(&symbol_id)
                                .and_then(|sym| sole_untouched_blank_layer(&sym.timeline))
                        })
                        .flatten();
                    (0, blank_sole, blank_sole.is_some())
                }
            }
        };
        let stage_shared_empty_layer = !is_timeline_drop
            && staged_videos.is_empty()
            && prepared.audio.len() == 1
            && graphic_track_count == 1
            && candidate_layer_idx.is_some_and(|idx| {
                candidate.symbol(&symbol_id).is_some_and(|sym| {
                    let tl = &sym.timeline;
                    !layer_is_dedicated_script_layer(tl, idx)
                        && tl.layers.get(idx).is_some_and(|l| {
                            l.properties.role == LayerRole::Normal
                                && l.properties.mask.is_none()
                                && layer_effective_outline_color(tl, l).is_none()
                                && layer_effectively_visible(tl, l)
                                && !layer_effectively_locked(tl, l)
                                && l.keyframes.iter().all(|k| {
                                    k.elements.is_empty() && k.video.is_none() && k.sound.is_none()
                                })
                        })
                })
            });

        let mut final_layer: Option<usize> = None;
        let mut resolved_frame: Option<u32> = None;
        let mut selection_targets: Vec<SelectionTarget> = Vec::new();
        let mut stops_playback = false;
        let mut last_symbol: Option<Id> = None;
        let mut graphic_message: Option<String> = None;
        let mut audio_attached_count = 0usize;

        if stage_shared_empty_layer {
            match &prepared.graphics {
                PreparedGraphicBatch::None => {}
                PreparedGraphicBatch::Symbols(items) => {
                    let staged = self.stage_prepared_import_graphics_at(
                        &mut candidate,
                        items.clone(),
                        mode.stage_point(),
                        true,
                        base_frame,
                        candidate_layer_idx,
                        false,
                        false,
                    )?;
                    if let Some(layer) = staged.layer {
                        final_layer = Some(layer);
                    }
                    resolved_frame = Some(staged.placed_frame);
                    if let Some(sel) = staged.selection {
                        selection_targets.extend(sel.targets);
                    }
                    last_symbol = staged.library_selected;
                    graphic_message = Some(staged.message);
                    stops_playback |= staged.stops_playback;
                }
                PreparedGraphicBatch::Keyframes(item) => {
                    let staged = self.stage_sequence_keyframes_at(
                        &mut candidate,
                        item.as_ref().clone(),
                        mode.stage_point(),
                        base_frame,
                        candidate_layer_idx,
                        false,
                    )?;
                    if let Some(layer) = staged.layer {
                        final_layer = Some(layer);
                    }
                    resolved_frame = Some(staged.placed_frame);
                    if let Some(sel) = staged.selection {
                        selection_targets.extend(sel.targets);
                    }
                    last_symbol = staged.library_selected;
                    graphic_message = Some(staged.message);
                    stops_playback |= staged.stops_playback;
                }
            }
        }

        // 1. Place audio track(s).
        for audio_item in &prepared.audio {
            let fps = f64::from(candidate.fps.max(1));
            let symbol = candidate
                .symbol_mut(&symbol_id)
                .ok_or("The current symbol was removed.")?;
            let existing_layer = if stage_shared_empty_layer {
                candidate_layer_idx
            } else if single_track {
                compatible_audio_layer(&symbol.timeline, candidate_layer_idx, base_frame)
            } else {
                None
            };
            let place_at = resolved_frame.unwrap_or(base_frame);
            let (layer, placed_frame) = stage_audio_attachment(
                symbol,
                existing_layer,
                place_at,
                fps,
                audio_item.duration_sec,
                audio_item.unit.id.clone(),
                &audio_item.stem,
                rename_blank_timeline_layer,
            );
            final_layer = Some(layer);
            resolved_frame = Some(placed_frame);
            audio_attached_count += 1;
        }

        // 2. Place video track(s).
        if !staged_videos.is_empty() {
            let base_center = mode.stage_point().unwrap_or_else(|| self.paste_center());
            let fps = f64::from(candidate.fps.max(1));
            for (v_idx, (res_id, video)) in staged_videos.iter().enumerate() {
                let timeline = &mut candidate
                    .symbol_mut(&symbol_id)
                    .ok_or("The current symbol was removed.")?
                    .timeline;
                let existing_layer = if single_track {
                    compatible_video_layer(timeline, candidate_layer_idx)
                } else {
                    None
                };
                let place_frame = if existing_layer.is_some() {
                    base_frame
                } else {
                    0
                };
                let layer_idx = existing_layer.unwrap_or_else(|| {
                    timeline.layers.push(Layer {
                        id: new_id("layer"),
                        name: video.stem.clone(),
                        visible: true,
                        locked: false,
                        properties: Default::default(),
                        keyframes: Vec::new(),
                    });
                    timeline.layers.len() - 1
                });
                let video_frames = ((video.duration_sec * fps).ceil() as u32).max(1);
                let needed_end = if is_button {
                    timeline.frame_count.max(place_frame + 1).min(4)
                } else {
                    place_frame.saturating_add(video_frames)
                };
                timeline.frame_count = timeline.frame_count.max(needed_end);
                let max_tl = timeline.frame_count;
                let layer = &mut timeline.layers[layer_idx];
                if rename_blank_timeline_layer
                    && existing_layer == Some(0)
                    && layer.name == "Layer 1"
                {
                    layer.name = video.stem.clone();
                }
                if let Some(end) = &mut layer.properties.end_frame
                    && *end < needed_end.min(max_tl)
                {
                    *end = needed_end.min(max_tl);
                }
                if !layer.keyframes.iter().any(|k| k.frame == place_frame) {
                    let elems = sample_layer_authored_pose_at_fps(layer, place_frame, fps);
                    layer.keyframes.push(Keyframe {
                        frame: place_frame,
                        elements: elems,
                        ..Keyframe::default()
                    });
                    layer.keyframes.sort_by_key(|k| k.frame);
                }
                let layer_id = layer.id.clone();
                let key = layer
                    .keyframes
                    .iter_mut()
                    .find(|k| k.frame == place_frame)
                    .ok_or("Could not create a video import keyframe.")?;
                key.keyed_properties = None;
                key.motion_keys = None;
                key.roving = false;
                key.video = Some(TimelineVideoSpan {
                    resource: res_id.clone(),
                    sync: VideoSyncMode::Stream,
                    deployment: VideoDeploymentMode::Embedded,
                    external_path: None,
                    stream_url: None,
                    start_offset_ms: 0,
                    end_offset_ms: None,
                    loop_video: false,
                    muted: false,
                    cue_points: Vec::new(),
                });
                let center = [
                    base_center[0] + v_idx as f64 * 16.0,
                    base_center[1] + v_idx as f64 * 16.0,
                ];
                let el_id = new_id("video");
                key.elements.push(Element {
                    id: el_id.clone(),
                    name: video.file_name.clone(),
                    transform: Transform {
                        x: center[0] - video.width * 0.5,
                        y: center[1] - video.height * 0.5,
                        ..Transform::default()
                    },
                    kind: ElementKind::Video {
                        width: video.width,
                        height: video.height,
                    },
                    ..Element::default()
                });
                layer.normalize_motion_keys();
                selection_targets.push(SelectionTarget {
                    layer: layer_id,
                    element: el_id,
                });
                final_layer = Some(layer_idx);
                resolved_frame = Some(place_frame);
                stops_playback = true;
            }
        }

        // 3. Place graphic(s) / image sequence.
        if !stage_shared_empty_layer {
            match &prepared.graphics {
                PreparedGraphicBatch::None => {}
                PreparedGraphicBatch::Symbols(items) => {
                    let staged = self.stage_prepared_import_graphics_at(
                        &mut candidate,
                        items.clone(),
                        mode.stage_point(),
                        true,
                        base_frame,
                        if single_track {
                            candidate_layer_idx
                        } else {
                            None
                        },
                        separate_graphic_layers && !single_track,
                        rename_blank_timeline_layer,
                    )?;
                    if let Some(layer) = staged.layer {
                        final_layer = Some(layer);
                    }
                    resolved_frame = Some(staged.placed_frame);
                    if let Some(sel) = staged.selection {
                        selection_targets.extend(sel.targets);
                    }
                    last_symbol = staged.library_selected;
                    graphic_message = Some(staged.message);
                    stops_playback |= staged.stops_playback;
                }
                PreparedGraphicBatch::Keyframes(item) => {
                    let staged = self.stage_sequence_keyframes_at(
                        &mut candidate,
                        item.as_ref().clone(),
                        mode.stage_point(),
                        base_frame,
                        if single_track {
                            candidate_layer_idx
                        } else {
                            None
                        },
                        rename_blank_timeline_layer,
                    )?;
                    if let Some(layer) = staged.layer {
                        final_layer = Some(layer);
                    }
                    resolved_frame = Some(staged.placed_frame);
                    if let Some(sel) = staged.selection {
                        selection_targets.extend(sel.targets);
                    }
                    last_symbol = staged.library_selected;
                    graphic_message = Some(staged.message);
                    stops_playback |= staged.stops_playback;
                }
            }
        }

        let selection = (!selection_targets.is_empty()).then_some(Selection {
            symbol: symbol_id,
            targets: selection_targets,
        });
        let target_frame = if is_timeline_drop {
            Some(resolved_frame.unwrap_or(0))
        } else {
            resolved_frame.filter(|&f| f != self.frame)
        };

        candidate.pin_displaced_frame_script_layers(&before_timeline_plan);
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        candidate.validate().map_err(|error| error.to_string())?;
        let audio_source_paths = prepared
            .audio
            .iter()
            .map(|a| (a.unit.id.clone(), a.path.clone()))
            .collect();
        Ok(FileImportPlan {
            project: candidate,
            swc_reports,
            audio_source_paths,
            resource_selected,
            audio_attached_count,
            video_imported_paths,
            target_layer: final_layer,
            target_frame,
            selection,
            library_selected: last_symbol,
            graphic_message,
            stops_playback,
        })
    }
}
