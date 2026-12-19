//! SWF character dictionary, display-list timeline reconstruction, button states,
//! multi-scene splitting, and AVM1/AVM2 script & linkage wiring into a validated
//! NeoFlash `Project`.

use super::avm1::{
    DecompiledObjectHandler, decompile_actions, parse_and_decompile_button2_actions,
    parse_and_decompile_clip_actions, script_language_for_swf,
};
use super::avm2::{RecoveredAs3Class, decompile_do_abc_tag};
use super::bits::{SwfSlice, symbol_class_bindings};
use super::media::{
    SwfSoundAsset, SwfStreamSoundCollector, SwfVideoStreamDef, append_sound_stream_block,
    collect_swf_video_streams, decode_define_sound_tag, decode_jpeg_bitmap_tag,
    decode_lossless_bitmap_tag, finalize_stream_sound, mux_swf_video_stream_to_flv,
    parse_sound_info, parse_sound_stream_head, register_video_resource,
};
use super::shape::{self, SwfBitmapRef, decode_define_morph_shape, decode_define_shape};
use super::text::{
    SwfFontDef, decode_define_edit_text, decode_define_font, decode_define_font_info,
    decode_define_font_name_or_4, decode_define_font2_or_3, decode_define_text,
};
use super::{SwfContainer, SwfInspection};
use crate::ImportReport;
use neoflash_core::{
    Color, ColorTransform, Easing, Element, ElementKind, FrameLabelType, FrameScript, FrameSound,
    Id, InstancePlayback, Keyframe, Layer, LayerProperties, LayerRole, MAX_BITMAP_BYTES,
    MAX_RESOURCE_BYTES, MAX_RESOURCE_TOTAL_BYTES, MAX_RESOURCES, ObjectScript, Project,
    ResourceUnit, Script, ScriptLanguage, SourceUnit, Symbol, SymbolKind, Timeline,
    TimelineVideoSpan, Transform, TweenKind,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

const MAX_AUTHORED_ELEMENTS: usize = 95_000;
mod display_list;
mod linkage_and_scripts;
mod shapes_and_filters;

use linkage_and_scripts::*;
pub(super) use shapes_and_filters::parse_swf_filter_list;
use shapes_and_filters::*;

const MAX_AUTHORED_BITMAPS: usize = 250;
const MAX_CATEGORY_WARNINGS: usize = 64;

#[derive(Clone, Debug)]
enum SwfCharacter {
    GraphicSymbol {
        symbol_id: Id,
        is_morph: bool,
        is_pure_vector: bool,
    },
    InlineText {
        element: Box<Element>,
        fallback_symbol_id: Option<Id>,
    },
    InlineVideo {
        width: f64,
        height: f64,
        fallback_symbol_id: Id,
        resource_id: Option<Id>,
        stream_frame_count: u32,
    },
    Button {
        symbol_id: Id,
        tag_code: u16,
        tag_offset: usize,
        instance_scripts: Vec<DecompiledObjectHandler>,
        is_pure_vector: bool,
    },
    Sprite {
        symbol_id: Id,
        is_pure_vector: bool,
    },
}

#[derive(Clone, Debug)]
struct ButtonRecord {
    states: u8, // bit 0=Up, 1=Over, 2=Down, 2=Down, 3=Hit
    character_id: u16,
    place_depth: u16,
    matrix: [f64; 6],
    color_transform: ColorTransform,
    alpha: f64,
    blend_mode: neoflash_core::BlendMode,
    filters: Vec<neoflash_core::FilterSpec>,
}

struct PendingButton {
    button_id: u16,
    tag_code: u16,
    tag_offset: usize,
    records: Vec<ButtonRecord>,
    handlers: Vec<DecompiledObjectHandler>,
}

struct PendingSprite {
    sprite_id: u16,
    sym_uid: String,
    snaps: Vec<FrameSnapshot>,
}

enum PendingComposite {
    Button(PendingButton),
    Sprite(PendingSprite),
}

impl PendingComposite {
    fn character_id(&self) -> u16 {
        match self {
            Self::Button(b) => b.button_id,
            Self::Sprite(s) => s.sprite_id,
        }
    }
}

#[derive(Clone, Debug)]
struct ActiveSlot {
    span_id: u32,
    character_id: u16,
    matrix: [f64; 6],
    color_transform: ColorTransform,
    alpha: f64,
    ratio: Option<u16>,
    name: String,
    clip_depth: Option<u16>,
    visible: bool,
    cache_as_bitmap: bool,
    blend_mode: neoflash_core::BlendMode,
    filters: Vec<neoflash_core::FilterSpec>,
    handlers: Vec<DecompiledObjectHandler>,
}

impl ActiveSlot {
    fn same_visual_state(&self, other: &Self) -> bool {
        self.ratio == other.ratio && self.same_visual_state_ignoring_ratio(other)
    }

    fn same_visual_state_ignoring_ratio(&self, other: &Self) -> bool {
        self.span_id == other.span_id
            && self.character_id == other.character_id
            && self.matrix == other.matrix
            && self.color_transform == other.color_transform
            && self.alpha == other.alpha
            && self.name == other.name
            && self.clip_depth == other.clip_depth
            && self.visible == other.visible
            && self.cache_as_bitmap == other.cache_as_bitmap
            && self.blend_mode == other.blend_mode
            && self.filters == other.filters
            && self.handlers.len() == other.handlers.len()
    }
}

#[derive(Clone, Debug, Default)]
struct FrameSnapshot {
    slots: BTreeMap<u16, ActiveSlot>,
    labels: Vec<(String, FrameLabelType)>,
    actions: Vec<String>,
    actions_before_place: bool,
    sounds: Vec<FrameSound>,
}

struct SwfBuilder<'a> {
    swf_version: u8,
    fps_f64: f64,
    location: &'a str,
    report: &'a mut ImportReport,
    jpeg_tables: Option<Vec<u8>>,
    bitmaps: HashMap<u16, SwfBitmapRef>,
    bitmap_rgba_bytes: usize,
    decoded_bitmap_budget: usize,
    bitmap_count_limit: usize,
    compact_jpeg_size: Option<[u32; 2]>,
    sounds: HashMap<u16, SwfSoundAsset>,
    fonts: HashMap<u16, SwfFontDef>,
    characters: HashMap<u16, SwfCharacter>,
    pending_composites: Vec<PendingComposite>,
    button_cxforms: HashMap<u16, Vec<(ColorTransform, f64)>>,
    button_sounds: HashMap<u16, Vec<(u32, FrameSound)>>,
    missing_char_warned: HashSet<(String, u16, u16)>,
    init_actions: HashMap<u16, Vec<String>>,
    exports: Vec<(u16, String)>,
    symbol_classes: Vec<(u16, String)>,
    character_by_class: HashMap<String, u16>,
    abc_classes: Vec<RecoveredAs3Class>,
    scenes_meta: Vec<(u32, String)>,
    scaling_grids: Vec<(u16, usize, usize, Option<[f64; 4]>)>,
    binary_data_ids: HashSet<u16>,
    video_streams: BTreeMap<u16, SwfVideoStreamDef>,
    video_stream_warned: HashSet<u16>,
    symbols: Vec<Symbol>,
    resources: Vec<ResourceUnit>,
    resource_bytes_total: usize,
    total_elements: usize,
    text_metrics_warned: bool,
    legacy_cp_warned: bool,
    filter_warnings: usize,
    blend_warnings: usize,
    clip_event_warnings: usize,
    avm1_warnings: usize,
    avm2_warnings: usize,
    unsupported_tag_warnings: usize,
}

pub(crate) fn build_project_from_swf(
    container: &SwfContainer,
    inspection: &SwfInspection,
    body: &[u8],
    tags_offset: usize,
    location: &str,
    report: &mut ImportReport,
    publication_bitmap_budget: Option<usize>,
) -> Option<Project> {
    let bounds = inspection.stage_bounds_twips.unwrap_or([0, 11000, 0, 8000]);
    let width_px = if bounds[1] < bounds[0] {
        550
    } else {
        ((i64::from(bounds[1]) - i64::from(bounds[0])).max(20) as f64 / 20.0)
            .round()
            .clamp(1.0, 65535.0) as u32
    };
    let height_px = if bounds[3] < bounds[2] {
        400
    } else {
        ((i64::from(bounds[3]) - i64::from(bounds[2])).max(20) as f64 / 20.0)
            .round()
            .clamp(1.0, 65535.0) as u32
    };
    let stage_dx = if bounds[1] < bounds[0] {
        0.0
    } else {
        -(f64::from(bounds[0]) / 20.0)
    };
    let stage_dy = if bounds[3] < bounds[2] {
        0.0
    } else {
        -(f64::from(bounds[2]) / 20.0)
    };
    let fps_f64 = inspection.frame_rate.unwrap_or(24.0).clamp(1.0, 1000.0);
    let fps = fps_f64.round().clamp(1.0, 1000.0) as u32;
    let background = inspection
        .background_color
        .as_deref()
        .and_then(parse_hex_rgb)
        .unwrap_or([255, 255, 255, 255]);

    let project_name = Path::new(location)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported SWF")
        .to_owned();

    let decoded_bitmap_budget = publication_bitmap_budget
        .unwrap_or(MAX_BITMAP_BYTES)
        .max(MAX_BITMAP_BYTES);
    let bitmap_count_limit = if publication_bitmap_budget.is_some() {
        MAX_RESOURCES
    } else {
        MAX_AUTHORED_BITMAPS
    };
    let compact_jpeg_size =
        if inspection.tags.bitmaps <= bitmap_count_limit && inspection.tags.show_frame > 1 {
            super::media::compact_jpeg_dimensions(
                body.get(tags_offset..)?,
                inspection.tags.bitmaps,
                decoded_bitmap_budget / 4,
            )
        } else {
            None
        };
    let tag_bytes = body.get(tags_offset..)?;
    let symbol_classes = symbol_class_bindings(tag_bytes);
    let video_streams = collect_swf_video_streams(tag_bytes);
    let mut builder = SwfBuilder {
        swf_version: container.swf_version,
        fps_f64,
        location,
        report,
        jpeg_tables: None,
        bitmaps: HashMap::new(),
        bitmap_rgba_bytes: 0,
        decoded_bitmap_budget,
        bitmap_count_limit,
        compact_jpeg_size,
        sounds: HashMap::new(),
        fonts: HashMap::new(),
        characters: HashMap::new(),
        pending_composites: Vec::new(),
        button_cxforms: HashMap::new(),
        button_sounds: HashMap::new(),
        missing_char_warned: HashSet::new(),
        init_actions: HashMap::new(),
        exports: Vec::new(),
        character_by_class: symbol_classes
            .iter()
            .map(|(id, name)| (name.clone(), *id))
            .collect(),
        symbol_classes,
        abc_classes: Vec::new(),
        scenes_meta: Vec::new(),
        scaling_grids: Vec::new(),
        binary_data_ids: HashSet::new(),
        video_streams,
        video_stream_warned: HashSet::new(),
        symbols: Vec::new(),
        resources: Vec::new(),
        resource_bytes_total: 0,
        total_elements: 0,
        text_metrics_warned: false,
        legacy_cp_warned: false,
        filter_warnings: 0,
        blend_warnings: 0,
        clip_event_warnings: 0,
        avm1_warnings: 0,
        avm2_warnings: 0,
        unsupported_tag_warnings: 0,
    };

    let root_snapshots =
        builder.process_timeline_tags(tag_bytes, tags_offset, "root", (stage_dx, stage_dy));
    builder.finalize_pending_composites();
    builder.apply_scaling_grids();

    // Reconstruct AVM1 `DoInitAction` AS2 classes into `SourceUnit`s when valid, and attach any
    // remaining non-class `DoInitAction` scripts to target sprites (or root frame 0).
    let placed_char_sym_ids =
        collect_placed_symbol_ids(&root_snapshots, &builder.symbols, &builder.characters);
    let mut reconstructed_as2_sources: Vec<SourceUnit> = Vec::new();
    let mut removed_init_sprite_ids: HashSet<Id> = HashSet::new();
    let mut consumed_package_exports: HashSet<(u16, String)> = HashSet::new();
    let mut root_extra_frame0_actions = Vec::new();
    let init_actions = std::mem::take(&mut builder.init_actions);
    let mut ordered_init_actions: Vec<(u16, Vec<String>)> = init_actions.into_iter().collect();
    ordered_init_actions.sort_by_key(|(cid, _)| *cid);
    let mut swf_script_lang = script_language_for_swf(builder.swf_version);
    for (sprite_char_id, scripts) in ordered_init_actions {
        let joined = scripts.join("\n\n");
        if joined.trim().is_empty() {
            continue;
        }
        let target_sym_id = match builder.characters.get(&sprite_char_id) {
            Some(SwfCharacter::Sprite { symbol_id, .. }) => Some(symbol_id.clone()),
            _ => None,
        };
        let pkg_export_opt = builder
            .exports
            .iter()
            .find(|(cid, name)| *cid == sprite_char_id && name.starts_with("__Packages."))
            .map(|(_, name)| name.clone());
        let has_non_pkg_export = builder
            .exports
            .iter()
            .any(|(cid, name)| *cid == sprite_char_id && !name.starts_with("__Packages."))
            || builder
                .symbol_classes
                .iter()
                .any(|(cid, _)| *cid == sprite_char_id);
        let is_empty_unplaced_sprite = target_sym_id.as_ref().is_some_and(|sid| {
            !placed_char_sym_ids.contains(sid)
                && !has_non_pkg_export
                && builder
                    .symbols
                    .iter()
                    .find(|s| s.id == *sid)
                    .is_some_and(is_empty_carrier_sprite_symbol)
        });
        let hint_qname = pkg_export_opt
            .as_deref()
            .and_then(|s| s.strip_prefix("__Packages."))
            .filter(|q| is_valid_class_name(q));

        if builder.swf_version >= 6
            && (pkg_export_opt.is_some() || is_empty_unplaced_sprite)
            && let Some(recovered_classes) = try_reconstruct_avm1_init_classes(&joined, hint_qname)
        {
            for (full_name, class_src) in recovered_classes {
                let idx = reconstructed_as2_sources.len() + 1;
                let mut rel_path = format!("{}.as", full_name.replace('.', "/"));
                if reconstructed_as2_sources
                    .iter()
                    .any(|u| u.path.eq_ignore_ascii_case(&rel_path))
                {
                    rel_path = format!("{}-{idx}.as", rel_path.trim_end_matches(".as"));
                }
                reconstructed_as2_sources.push(SourceUnit {
                    id: format!("swf-as2-src-{idx}"),
                    path: rel_path,
                    language: ScriptLanguage::ActionScript2,
                    source: class_src,
                });
            }
            if let Some(pkg_exp) = pkg_export_opt {
                consumed_package_exports.insert((sprite_char_id, pkg_exp));
            }
            if is_empty_unplaced_sprite && let Some(sid) = target_sym_id {
                removed_init_sprite_ids.insert(sid);
            }
            continue;
        }

        if let Some(sym_id) = target_sym_id
            && let Some(sym) = builder.symbols.iter_mut().find(|s| s.id == sym_id)
        {
            prepend_frame_script(&mut sym.timeline, 0, swf_script_lang, joined);
        } else {
            root_extra_frame0_actions.push(joined);
        }
    }
    if !removed_init_sprite_ids.is_empty() {
        builder
            .symbols
            .retain(|s| !removed_init_sprite_ids.contains(&s.id));
        builder.characters.retain(|_, ch| match ch {
            SwfCharacter::Sprite { symbol_id, .. } => !removed_init_sprite_ids.contains(symbol_id),
            _ => true,
        });
    }
    if !consumed_package_exports.is_empty() {
        builder
            .exports
            .retain(|entry| !consumed_package_exports.contains(entry));
    }

    // Build root timeline (or split into ordered scene timelines when `DefineSceneAndFrameLabelData` defines >1 scene).
    let root_id: Id = "swf-root".into();
    let mut scenes_ids: Vec<Id> = Vec::new();
    let mut root_snapshots = root_snapshots;
    if root_snapshots.is_empty() {
        root_snapshots.push(FrameSnapshot::default());
    }
    if !root_extra_frame0_actions.is_empty() {
        let mut combined = root_extra_frame0_actions;
        combined.append(&mut root_snapshots[0].actions);
        root_snapshots[0].actions = combined;
    }

    let valid_multi_scenes = normalized_scene_ranges(&builder.scenes_meta, root_snapshots.len());
    if valid_multi_scenes.len() > 1 {
        let mut scene_symbols = Vec::with_capacity(valid_multi_scenes.len());
        for (si, (start, end, sname)) in valid_multi_scenes.into_iter().enumerate() {
            let sid = if si == 0 {
                root_id.clone()
            } else {
                format!("swf-scene-{}", si + 1)
            };
            scenes_ids.push(sid.clone());
            let (timeline, _) =
                builder.build_timeline_from_snapshots(&sid, &root_snapshots[start..end], false);
            scene_symbols.push(Symbol {
                id: sid,
                name: sname,
                folder: String::new(),
                kind: SymbolKind::MovieClip,
                timeline,
                class_name: None,
                linkage_id: None,
            });
        }
        // Place scene symbols first, followed by library symbols.
        let mut all_symbols = scene_symbols;
        all_symbols.append(&mut builder.symbols);
        builder.symbols = all_symbols;
    } else {
        let root_name = valid_multi_scenes
            .first()
            .map(|(_, _, n)| n.clone())
            .unwrap_or_else(|| "Scene 1".into());
        let (root_timeline, _) =
            builder.build_timeline_from_snapshots(&root_id, &root_snapshots, false);
        let root_sym = Symbol {
            id: root_id.clone(),
            name: root_name,
            folder: String::new(),
            kind: SymbolKind::MovieClip,
            timeline: root_timeline,
            class_name: None,
            linkage_id: None,
        };
        builder.symbols.insert(0, root_sym);
    }

    if builder.legacy_cp_warned {
        builder.report.warning(
            "swf_legacy_codepage",
            location,
            "SWF <= 5 non-UTF-8 strings were decoded using legacy Windows-1251/1252 heuristic.",
        );
    }

    // Collect library folders actually used by symbols.
    let mut folder_set = std::collections::BTreeSet::new();
    for s in &builder.symbols {
        if !s.folder.is_empty() && s.id != root_id {
            folder_set.insert(s.folder.clone());
        }
    }

    let mut project = Project {
        format_version: 1,
        name: project_name,
        width: width_px,
        height: height_px,
        fps,
        background,
        root: root_id.clone(),
        symbols: builder.symbols,
        library_folders: folder_set.into_iter().collect(),
        sources: reconstructed_as2_sources,
        resources: builder.resources,
        document_class: None,
        scenes: scenes_ids,
        script_language: None,
        also_compile_compatible_scripts: true,
    };

    // AS2 could also target SWF 6. Only a successfully reconstructed class
    // overrides the AS1 default, including scripts parsed before DoInitAction.
    if builder.swf_version == 6 && !project.sources.is_empty() {
        swf_script_lang = ScriptLanguage::ActionScript2;
        for symbol in &mut project.symbols {
            for frame in &mut symbol.timeline.scripts {
                frame.script.language = swf_script_lang;
            }
            for handler in symbol
                .timeline
                .layers
                .iter_mut()
                .flat_map(|layer| &mut layer.keyframes)
                .flat_map(|key| &mut key.elements)
                .flat_map(|element| &mut element.scripts)
            {
                handler.script.language = swf_script_lang;
            }
        }
    }

    // Wire `ExportAssets`, `SymbolClass`, and decompiled AVM2 AS3 classes + `addFrameScript` timeline scripts!
    apply_linkage_and_abc(
        &mut project,
        &builder.characters,
        &builder.exports,
        &builder.symbol_classes,
        builder.abc_classes,
        location,
        builder.report,
    );
    if publication_bitmap_budget.is_some_and(|n| n > MAX_BITMAP_BYTES) {
        // Registering a SWF bitmap creates a helper symbol for direct PlaceObject placements.
        // A brush-only dictionary image already lives in resources. Its unused helper must
        // not turn that image into an additional authored bitmap surface for validation.
        let mut placed = HashSet::new();
        for symbol in &project.symbols {
            for frame in symbol.timeline.layers.iter().flat_map(|l| &l.keyframes) {
                for element in &frame.elements {
                    if let ElementKind::Instance { symbol_id, .. } = &element.kind {
                        placed.insert(symbol_id.clone());
                    }
                }
            }
        }
        project.symbols.retain(|symbol| {
            symbol.folder != "Bitmaps"
                || symbol.linkage_id.is_some()
                || symbol.class_name.is_some()
                || placed.contains(&symbol.id)
        });
    }
    inline_single_use_dictionary_shapes(&mut project, builder.report, location);
    if !inspection.as3_flag && swf_script_lang == ScriptLanguage::ActionScript2 {
        synthesize_avm1_imports_on_project(&mut project);
    }
    project.script_language = Some(
        if inspection.as3_flag
            || project
                .sources
                .iter()
                .any(|u| u.language == ScriptLanguage::ActionScript3)
            || project.document_class.is_some()
        {
            ScriptLanguage::ActionScript3
        } else {
            swf_script_lang
        },
    );

    // Embed provenance summary + original SWF bytes when within the 64 MiB resource / 128 MiB JSON budget.
    embed_swf_provenance_and_source(
        &mut project,
        container,
        inspection,
        builder.resource_bytes_total,
        location,
        builder.report,
    );

    finalize_project_format_version(&mut project);

    if publication_bitmap_budget.is_some() {
        project.resources.retain(|r| r.path != "legacy/source.swf");
        let issues: Vec<_> = neoflash_core::validate(&project)
            .into_iter()
            .filter(|issue| {
                !(issue.path == "symbols"
                    && issue.message == "symbol count exceeds 10000"
                    && project.symbols.len() <= usize::from(u16::MAX))
            })
            .collect();
        if !issues.is_empty() {
            let msg = issues
                .into_iter()
                .map(|i| format!("{}: {}", i.path, i.message))
                .collect::<Vec<_>>()
                .join("; ");
            builder.report.error("swf_invalid_project", location, msg);
            return None;
        }
        return Some(project);
    }

    // Final validation & 128 MiB JSON budget check.
    match project.to_json() {
        Ok(_) => {
            populate_project_statistics(&project, builder.report);
            Some(project)
        }
        Err(first_err) => {
            // If pretty-printed JSON exceeded 128 MiB solely because `legacy/source.swf` pushed it over,
            // shed `legacy/source.swf` and re-check once!
            let before_len = project.resources.len();
            project
                .resources
                .retain(|r| !r.path.starts_with("legacy/source.swf"));
            if project.resources.len() < before_len {
                builder.report.warning(
                    "swf_source_not_embedded",
                    location,
                    "Original SWF bytes were omitted so the converted project fits within the 128 MiB document limit.",
                );
                finalize_project_format_version(&mut project);
                if project.to_json().is_ok() {
                    populate_project_statistics(&project, builder.report);
                    return Some(project);
                }
            }
            builder.report.error(
                "swf_invalid_project",
                location,
                format!("Converted SWF project failed validation: {first_err}"),
            );
            None
        }
    }
}

// SWF assigns a dictionary entry even to an anonymous drawing placed exactly once. Large
// movies can hold more such entries than the editable library. Move their drawing to the
// one placement, preserving its ID, name, transform, masks, blend, and bitmap paint.
fn inline_single_use_dictionary_shapes(
    project: &mut Project,
    report: &mut ImportReport,
    location: &str,
) {
    const EDITABLE_LIBRARY_LIMIT: usize = 10_000;
    if project.symbols.len() <= EDITABLE_LIBRARY_LIMIT {
        return;
    }
    let mut uses = HashMap::<Id, usize>::new();
    for sym in &project.symbols {
        for layer in &sym.timeline.layers {
            for frame in &layer.keyframes {
                for el in &frame.elements {
                    if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                        let count = uses.entry(symbol_id.clone()).or_default();
                        *count = count.saturating_add(1);
                        if !el.scripts.is_empty() || el.instance_behavior.is_some() {
                            *count = usize::MAX;
                        }
                    }
                }
            }
        }
    }
    let excess = project.symbols.len() - EDITABLE_LIBRARY_LIMIT;
    let mut drawings = HashMap::new();
    project.symbols.retain_mut(|sym| {
        if drawings.len() == excess
            || uses.get(&sym.id) != Some(&1)
            || sym.folder != "Shapes"
            || sym.kind != SymbolKind::Graphic
            || sym.linkage_id.is_some()
            || sym.class_name.is_some()
            || sym.timeline.frame_count != 1
            || !sym.timeline.scripts.is_empty()
        {
            return true;
        }
        let [layer] = sym.timeline.layers.as_mut_slice() else {
            return true;
        };
        let [frame] = layer.keyframes.as_mut_slice() else {
            return true;
        };
        let [drawing] = frame.elements.as_mut_slice() else {
            return true;
        };
        if drawing.transform != Transform::default()
            || !drawing.scripts.is_empty()
            || !matches!(
                drawing.kind,
                ElementKind::Path { .. }
                    | ElementKind::PaintedPath { .. }
                    | ElementKind::Bitmap { .. }
            )
        {
            return true;
        }
        drawings.insert(
            sym.id.clone(),
            (std::mem::take(drawing).kind, frame.bitmap_fills.pop()),
        );
        false
    });
    if drawings.is_empty() {
        return;
    }
    let count = drawings.len();
    for sym in &mut project.symbols {
        for layer in &mut sym.timeline.layers {
            for frame in &mut layer.keyframes {
                for el in &mut frame.elements {
                    if let ElementKind::Instance { symbol_id, .. } = &el.kind
                        && let Some((drawing, brush)) = drawings.remove(symbol_id)
                    {
                        el.kind = drawing;
                        if let Some(mut brush) = brush {
                            brush.element_id.clone_from(&el.id);
                            frame.bitmap_fills.push(brush);
                        }
                    }
                }
            }
        }
    }
    report.warning("swf_inline_single_use_shapes", location, format!(
        "{count} anonymous single-use dictionary shapes were recovered directly as editable drawings on their original layers."
    ));
}

impl SwfBuilder<'_> {
    fn register_character_symbol(
        &mut self,
        char_id: u16,
        name: String,
        folder: &str,
        kind: SymbolKind,
        timeline: Timeline,
    ) -> Id {
        let symbol_id = format!("swf-sym-{char_id}");
        self.symbols.push(Symbol {
            id: symbol_id.clone(),
            name,
            folder: folder.to_owned(),
            kind,
            timeline,
            class_name: None,
            linkage_id: None,
        });
        symbol_id
    }

    fn process_timeline_tags(
        &mut self,
        bytes: &[u8],
        base_tag_offset: usize,
        scope_uid: &str,
        root_offset: (f64, f64),
    ) -> Vec<FrameSnapshot> {
        let mut snapshots: Vec<FrameSnapshot> = Vec::new();
        let mut active_slots: BTreeMap<u16, ActiveSlot> = BTreeMap::new();
        let mut next_span_id: u32 = 1;
        let mut pending_labels = Vec::new();
        let mut pending_actions: Vec<String> = Vec::new();
        let mut pending_sounds: Vec<FrameSound> = Vec::new();
        let mut stream_collector: Option<SwfStreamSoundCollector> = None;
        let mut stream_seq: usize = 0;
        let mut saw_pending_frame_mutation = false;
        let mut frame_saw_place = false;
        let mut frame_actions_before_place = false;

        let mut pos = 0usize;
        while pos + 2 <= bytes.len() {
            let tag_offset = base_tag_offset.saturating_add(pos);
            let cur_frame = snapshots.len();
            let raw_hdr = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
            pos += 2;
            let tag_code = raw_hdr >> 6;
            let short_len = usize::from(raw_hdr & 0x3f);
            let tag_len = if short_len == 0x3f {
                if pos + 4 > bytes.len() {
                    break;
                }
                let l = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4;
                l
            } else {
                short_len
            };
            let payload_start = base_tag_offset.saturating_add(pos);
            let end = pos.saturating_add(tag_len).min(bytes.len());
            let payload = &bytes[pos..end];
            pos = end;

            match tag_code {
                0 => break,
                // ShowFrame
                1 => {
                    snapshots.push(FrameSnapshot {
                        slots: active_slots.clone(),
                        labels: std::mem::take(&mut pending_labels),
                        actions: std::mem::take(&mut pending_actions),
                        actions_before_place: frame_actions_before_place && frame_saw_place,
                        sounds: std::mem::take(&mut pending_sounds),
                    });
                    saw_pending_frame_mutation = false;
                    frame_saw_place = false;
                    frame_actions_before_place = false;
                }
                // DefineShape 1/2/3/4
                2 | 22 | 32 | 83 if scope_uid == "root" => {
                    if let Some((shape_id, decoded)) = decode_define_shape(
                        tag_code,
                        payload,
                        &self.bitmaps,
                        self.location,
                        self.report,
                    ) {
                        let is_pure_vector = decoded.elements.iter().all(element_is_pure_vector);
                        let timeline =
                            single_shape_timeline(&format!("swf-sym-{shape_id}"), decoded);
                        let sym_id = self.register_character_symbol(
                            shape_id,
                            format!("Shape {shape_id}"),
                            "Shapes",
                            SymbolKind::Graphic,
                            timeline,
                        );
                        self.characters.insert(
                            shape_id,
                            SwfCharacter::GraphicSymbol {
                                symbol_id: sym_id,
                                is_morph: false,
                                is_pure_vector,
                            },
                        );
                    }
                }
                // DefineMorphShape 1/2
                46 | 84 if scope_uid == "root" => {
                    if let Some((morph_id, decoded)) = decode_define_morph_shape(
                        tag_code,
                        payload,
                        &self.bitmaps,
                        self.location,
                        self.report,
                    ) {
                        let is_pure_vector = decoded
                            .start_elements
                            .elements
                            .iter()
                            .all(element_is_pure_vector)
                            && decoded
                                .end_elements
                                .elements
                                .iter()
                                .all(element_is_pure_vector);
                        let sym_id_preview = format!("swf-sym-{morph_id}");
                        let timeline = morph_shape_timeline(
                            &sym_id_preview,
                            decoded.start_elements,
                            decoded.end_elements,
                        );
                        let sym_id = self.register_character_symbol(
                            morph_id,
                            format!("MorphShape {morph_id}"),
                            "Shapes",
                            SymbolKind::Graphic,
                            timeline,
                        );
                        self.characters.insert(
                            morph_id,
                            SwfCharacter::GraphicSymbol {
                                symbol_id: sym_id,
                                is_morph: true,
                                is_pure_vector,
                            },
                        );
                    }
                }
                // JPEGTables
                8 if scope_uid == "root" => {
                    self.jpeg_tables = Some(payload.to_vec());
                }
                // DefineBits, DefineBitsJPEG2/3/4
                6 | 21 | 35 | 90 if scope_uid == "root" => {
                    if self.bitmaps.len() < self.bitmap_count_limit
                        && self.bitmap_rgba_bytes < self.decoded_bitmap_budget
                    {
                        if let Some((bid, bref)) = decode_jpeg_bitmap_tag(
                            tag_code,
                            payload,
                            self.jpeg_tables.as_deref(),
                            self.compact_jpeg_size,
                            &mut self.resources,
                            &mut self.resource_bytes_total,
                            self.location,
                            self.report,
                        ) {
                            let px_bytes = (bref.stored_size[0] as usize)
                                .saturating_mul(bref.stored_size[1] as usize)
                                .saturating_mul(4);
                            if self.bitmap_rgba_bytes + px_bytes <= self.decoded_bitmap_budget {
                                self.bitmap_rgba_bytes += px_bytes;
                                self.register_bitmap_character(bid, &bref);
                                self.bitmaps.insert(bid, bref);
                            }
                        }
                    } else {
                        self.report.warning(
                            "swf_media_budget",
                            self.location,
                            "Bitmap skipped because document reached the 250-bitmap / 128 MiB decoded pixel budget.",
                        );
                    }
                }
                // DefineBitsLossless 1/2
                20 | 36 if scope_uid == "root" => {
                    if self.bitmaps.len() < self.bitmap_count_limit
                        && self.bitmap_rgba_bytes < self.decoded_bitmap_budget
                    {
                        if let Some((bid, bref)) = decode_lossless_bitmap_tag(
                            tag_code,
                            payload,
                            &mut self.resources,
                            &mut self.resource_bytes_total,
                            self.location,
                            self.report,
                        ) {
                            let px_bytes = (bref.stored_size[0] as usize)
                                .saturating_mul(bref.stored_size[1] as usize)
                                .saturating_mul(4);
                            if self.bitmap_rgba_bytes + px_bytes <= self.decoded_bitmap_budget {
                                self.bitmap_rgba_bytes += px_bytes;
                                self.register_bitmap_character(bid, &bref);
                                self.bitmaps.insert(bid, bref);
                            }
                        }
                    } else {
                        self.report.warning(
                            "swf_media_budget",
                            self.location,
                            "Lossless bitmap skipped because document reached the 250-bitmap / 128 MiB decoded pixel budget.",
                        );
                    }
                }
                // Fonts
                10 if scope_uid == "root" => decode_define_font(payload, &mut self.fonts),
                13 | 62 if scope_uid == "root" => decode_define_font_info(
                    tag_code,
                    payload,
                    self.swf_version,
                    &mut self.fonts,
                    &mut self.legacy_cp_warned,
                ),
                48 | 75 if scope_uid == "root" => decode_define_font2_or_3(
                    tag_code,
                    payload,
                    self.swf_version,
                    &mut self.fonts,
                    &mut self.legacy_cp_warned,
                ),
                88 | 91 if scope_uid == "root" => decode_define_font_name_or_4(
                    tag_code,
                    payload,
                    self.swf_version,
                    &mut self.fonts,
                ),
                // DefineText / DefineText2
                11 | 33 if scope_uid == "root" => {
                    if let Some((tid, decoded)) = decode_define_text(
                        tag_code,
                        payload,
                        &self.fonts,
                        self.location,
                        self.report,
                        &mut self.text_metrics_warned,
                    ) {
                        self.register_text_character(tid, decoded.elements);
                    }
                }
                // DefineEditText
                37 if scope_uid == "root" => {
                    if let Some((tid, decoded)) = decode_define_edit_text(
                        payload,
                        self.swf_version,
                        &self.fonts,
                        self.location,
                        self.report,
                        &mut self.text_metrics_warned,
                        &mut self.legacy_cp_warned,
                    ) {
                        self.register_text_character(tid, decoded.elements);
                    }
                }
                // DefineSound
                14 if scope_uid == "root" => {
                    if let Some((sid, asset)) = decode_define_sound_tag(
                        payload,
                        &mut self.resources,
                        &mut self.resource_bytes_total,
                        self.location,
                        self.report,
                    ) {
                        self.sounds.insert(sid, asset);
                    }
                }
                // StartSound
                15 => {
                    let mut r = SwfSlice::new(payload);
                    if let Some(sid) = r.u16()
                        && let Some(asset) = self.sounds.get(&sid)
                        && let Some(fs) =
                            parse_sound_info(&mut r, asset, self.location, self.report)
                    {
                        pending_sounds.push(fs);
                        saw_pending_frame_mutation = true;
                    }
                }
                // SoundStreamHead / SoundStreamHead2
                18 | 45 => {
                    if let Some(prev) = stream_collector.take() {
                        stream_seq += 1;
                        let stream_scope = scope_uid.strip_prefix("swf-").unwrap_or(scope_uid);
                        if let Some((sf, fs)) = finalize_stream_sound(
                            &format!("{stream_scope}-{stream_seq}"),
                            prev,
                            &mut self.resources,
                            &mut self.resource_bytes_total,
                            self.location,
                            self.report,
                        ) {
                            attach_stream_sound(&mut snapshots, &mut pending_sounds, sf, fs);
                        }
                    }
                    stream_collector = parse_sound_stream_head(payload);
                }
                // SoundStreamBlock
                19 => {
                    if let Some(col) = stream_collector.as_mut() {
                        append_sound_stream_block(col, snapshots.len() as u32, payload);
                    }
                }
                // DefineButton / DefineButton2
                7 | 34 if scope_uid == "root" => {
                    self.decode_define_button(tag_code, tag_offset, cur_frame, payload);
                }
                // DefineButtonCxform
                23 if scope_uid == "root" => {
                    self.decode_button_cxform(payload);
                }
                // DefineButtonSound
                17 if scope_uid == "root" => {
                    self.decode_button_sound(payload);
                }
                // DefineSprite
                39 if scope_uid == "root" && payload.len() >= 4 => {
                    let sprite_id = u16::from_le_bytes([payload[0], payload[1]]);
                    let sym_uid = format!("swf-sym-{sprite_id}");
                    let child_snaps = self.process_timeline_tags(
                        &payload[4..],
                        payload_start.saturating_add(4),
                        &sym_uid,
                        (0.0, 0.0),
                    );
                    let snaps = if child_snaps.is_empty() {
                        vec![FrameSnapshot::default()]
                    } else {
                        child_snaps
                    };
                    self.pending_composites
                        .retain(|c| c.character_id() != sprite_id);
                    self.pending_composites
                        .push(PendingComposite::Sprite(PendingSprite {
                            sprite_id,
                            sym_uid,
                            snaps,
                        }));
                }
                // PlaceObject, PlaceObject2, PlaceObject3
                4 | 26 | 70 => {
                    self.apply_place_object(
                        tag_code,
                        tag_offset,
                        scope_uid,
                        cur_frame,
                        payload,
                        root_offset,
                        &mut active_slots,
                        &mut next_span_id,
                    );
                    saw_pending_frame_mutation = true;
                    frame_saw_place = true;
                }
                // RemoveObject (5), RemoveObject2 (28)
                5 => {
                    let mut r = SwfSlice::new(payload);
                    let _cid = r.u16();
                    if let Some(depth) = r.u16() {
                        active_slots.remove(&depth);
                        saw_pending_frame_mutation = true;
                    }
                }
                28 => {
                    let mut r = SwfSlice::new(payload);
                    if let Some(depth) = r.u16() {
                        active_slots.remove(&depth);
                        saw_pending_frame_mutation = true;
                    }
                }
                // FrameLabel
                43 => {
                    let mut r = SwfSlice::new(payload);
                    if let Some((lbl, cp)) = r.c_string(self.swf_version) {
                        self.legacy_cp_warned |= cp;
                        if !lbl.is_empty() {
                            let kind = if r.u8() == Some(1) {
                                FrameLabelType::Anchor
                            } else {
                                FrameLabelType::Name
                            };
                            pending_labels.push((lbl, kind));
                            saw_pending_frame_mutation = true;
                        }
                    }
                }
                // DoAction
                12 => {
                    let (src, unrec, sites) =
                        decompile_actions(payload, self.swf_version, &mut self.legacy_cp_warned);
                    self.warn_avm1_sites(tag_code, tag_offset, scope_uid, cur_frame, unrec, &sites);
                    if !src.trim().is_empty() {
                        if !frame_saw_place {
                            frame_actions_before_place = true;
                        }
                        pending_actions.push(src);
                        saw_pending_frame_mutation = true;
                    }
                }
                // DoInitAction
                59 if scope_uid == "root" && payload.len() >= 2 => {
                    let sprite_id = u16::from_le_bytes([payload[0], payload[1]]);
                    let init_sym = format!("swf-sym-{sprite_id}");
                    let (src, unrec, mut sites) = decompile_actions(
                        &payload[2..],
                        self.swf_version,
                        &mut self.legacy_cp_warned,
                    );
                    for (off, _) in &mut sites {
                        *off = off.saturating_add(2);
                    }
                    self.warn_avm1_sites(tag_code, tag_offset, &init_sym, cur_frame, unrec, &sites);
                    if !src.trim().is_empty() {
                        self.init_actions.entry(sprite_id).or_default().push(src);
                    }
                }
                // Root SymbolClass bindings were collected before timeline traversal
                // so that earlier tags (including StartSound2) can use them.
                76 if scope_uid == "root" => {}
                // ExportAssets
                56 if scope_uid == "root" => {
                    let mut r = SwfSlice::new(payload);
                    let count = usize::from(r.u16().unwrap_or(0));
                    for _ in 0..count {
                        let Some(cid) = r.u16() else { break };
                        let Some((name, cp)) = r.c_string(self.swf_version) else {
                            break;
                        };
                        self.legacy_cp_warned |= cp;
                        if !name.is_empty() {
                            self.character_by_class.entry(name.clone()).or_insert(cid);
                            self.exports.push((cid, name));
                        }
                    }
                }
                // ImportAssets (57) / ImportAssets2 (71)
                57 | 71 => {
                    self.warn_unsupported_tag(
                        "swf_import_assets_unsupported",
                        tag_code,
                        tag_offset,
                        scope_uid,
                        cur_frame,
                        "External runtime SWF asset import (ImportAssets) cannot be resolved into local library symbols.",
                    );
                }
                // DefineScalingGrid
                78 if scope_uid == "root" => {
                    let mut r = SwfSlice::new(payload);
                    let cid = r.u16().unwrap_or(0);
                    let grid = r.rect_twips().and_then(|[xmin, xmax, ymin, ymax]| {
                        let w = f64::from(xmax - xmin) / 20.0;
                        let h = f64::from(ymax - ymin) / 20.0;
                        (w > 0.0 && h > 0.0).then_some([
                            f64::from(xmin) / 20.0,
                            f64::from(ymin) / 20.0,
                            w,
                            h,
                        ])
                    });
                    self.scaling_grids.push((cid, tag_offset, cur_frame, grid));
                }
                // DoABC / DoABC2
                72 | 82 if scope_uid == "root" => {
                    if let Some(bundle) = decompile_do_abc_tag(tag_code, payload) {
                        self.warn_avm2_sites(
                            tag_code,
                            tag_offset,
                            cur_frame,
                            &bundle.abc_name,
                            bundle.unrecognized_opcodes,
                            &bundle.unrecognized_sites,
                        );
                        self.abc_classes.extend(bundle.classes);
                    } else if self.avm2_warnings < MAX_CATEGORY_WARNINGS {
                        self.avm2_warnings += 1;
                        let loc = format!(
                            "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                            self.location
                        );
                        self.report.warning(
                            "swf_avm2_partial",
                            loc,
                            "An AVM2 DoABC bytecode block could not be parsed cleanly.",
                        );
                    }
                }
                // DefineSceneAndFrameLabelData
                86 if scope_uid == "root" => {
                    let mut r = SwfSlice::new(payload);
                    if let Some(scene_count) = r.encoded_u32() {
                        for _ in 0..scene_count.min(256) {
                            let Some(offset) = r.encoded_u32() else { break };
                            let Some((sname, _)) = r.c_string(9) else {
                                break;
                            };
                            self.scenes_meta.push((offset, sname));
                        }
                    }
                }
                // DefineBinaryData
                87 if scope_uid == "root" => {
                    if payload.len() >= 6 {
                        let bin_id = u16::from_le_bytes([payload[0], payload[1]]);
                        let raw_bin = &payload[6..];
                        if self.binary_data_ids.insert(bin_id)
                            && raw_bin.len() <= MAX_RESOURCE_BYTES
                            && self.resources.len() < MAX_RESOURCES
                            && self.resource_bytes_total + raw_bin.len() <= MAX_RESOURCE_TOTAL_BYTES
                            && let Ok(unit) = ResourceUnit::from_bytes(
                                format!("swf-binary-{bin_id}"),
                                format!("legacy/binary-{bin_id}.bin"),
                                "application/octet-stream",
                                raw_bin,
                            )
                        {
                            self.resource_bytes_total += raw_bin.len();
                            self.resources.push(unit);
                        } else {
                            self.warn_unsupported_tag(
                                "swf_binary_data_skipped",
                                tag_code,
                                tag_offset,
                                scope_uid,
                                cur_frame,
                                &format!(
                                    "DefineBinaryData character {bin_id} ({} bytes) exceeded resource budgets or duplicated an ID.",
                                    raw_bin.len()
                                ),
                            );
                        }
                    } else {
                        self.warn_unsupported_tag(
                            "swf_binary_data_skipped",
                            tag_code,
                            tag_offset,
                            scope_uid,
                            cur_frame,
                            "Truncated DefineBinaryData tag skipped.",
                        );
                    }
                }
                // StartSound2 uses an embedded sound class in place of a character ID.
                89 => {
                    let mut reader = SwfSlice::new(payload);
                    let class = reader.c_string(9).map(|(name, _)| name).unwrap_or_default();
                    let sound = self
                        .character_by_class
                        .get(&class)
                        .and_then(|id| self.sounds.get(id))
                        .and_then(|asset| {
                            parse_sound_info(&mut reader, asset, self.location, self.report)
                        });
                    if let Some(sound) = sound {
                        pending_sounds.push(sound);
                        saw_pending_frame_mutation = true;
                    } else {
                        let message = format!(
                            "StartSound2 class '{class}' has no readable embedded sound or SOUNDINFO."
                        );
                        self.warn_unsupported_tag(
                            "swf_sound_approximated",
                            tag_code,
                            tag_offset,
                            scope_uid,
                            cur_frame,
                            &message,
                        );
                    }
                }
                // DefineVideoStream (60)
                60 if scope_uid == "root" && payload.len() >= 8 => {
                    let vid = u16::from_le_bytes([payload[0], payload[1]]);
                    let num_frames = u16::from_le_bytes([payload[2], payload[3]]);
                    let raw_w = u16::from_le_bytes([payload[4], payload[5]]);
                    let raw_h = u16::from_le_bytes([payload[6], payload[7]]);
                    let codec_id = payload.get(9).copied().unwrap_or(0);
                    let vw = if raw_w == 0 {
                        160.0
                    } else {
                        f64::from(raw_w).clamp(1.0, 8192.0)
                    };
                    let vh = if raw_h == 0 {
                        120.0
                    } else {
                        f64::from(raw_h).clamp(1.0, 8192.0)
                    };
                    let pre_def = self.video_streams.get(&vid).cloned();
                    let max_packet_frame = pre_def
                        .as_ref()
                        .and_then(|d| d.frames.keys().next_back().copied())
                        .map_or(0u32, |f| u32::from(f).saturating_add(1));
                    let stream_frame_count = u32::from(num_frames).max(max_packet_frame).max(1);

                    let resource_id = match pre_def {
                        Some(ref def) if def.budget_exceeded => {
                            if self.video_stream_warned.insert(vid) {
                                self.report.warning(
                                    "swf_media_budget",
                                    format!(
                                        "{}#tag=60@{tag_offset}:symbol=swf-sym-{vid}:frame={cur_frame}",
                                        self.location
                                    ),
                                    format!(
                                        "SWF embedded video stream #{vid} exceeded the 16 MiB / 64 MiB resource limit."
                                    ),
                                );
                            }
                            None
                        }
                        Some(ref def) if !def.frames.is_empty() => {
                            match mux_swf_video_stream_to_flv(def, self.fps_f64) {
                                Ok(flv_bytes) => {
                                    self.video_stream_warned.insert(vid);
                                    register_video_resource(
                                        vid,
                                        &flv_bytes,
                                        &mut self.resources,
                                        &mut self.resource_bytes_total,
                                        self.location,
                                        self.report,
                                    )
                                }
                                Err(err_msg) => {
                                    if self.video_stream_warned.insert(vid) {
                                        self.report.warning(
                                            "swf_video_viewport",
                                            format!(
                                                "{}#tag=60@{tag_offset}:symbol=swf-sym-{vid}:frame={cur_frame}",
                                                self.location
                                            ),
                                            err_msg,
                                        );
                                    }
                                    None
                                }
                            }
                        }
                        _ => {
                            if (num_frames > 0 || codec_id != 0)
                                && self.video_stream_warned.insert(vid)
                            {
                                let reason = if codec_id != 0 && !matches!(codec_id, 2..=7) {
                                    format!(
                                        "SWF DefineVideoStream #{vid} uses unknown codec_id {codec_id} and was imported as a Video viewport placeholder."
                                    )
                                } else {
                                    "SWF DefineVideoStream has 0 embedded VideoFrame tags (external NetStream viewport placeholder).".to_owned()
                                };
                                self.report.warning(
                                    "swf_video_viewport",
                                    format!(
                                        "{}#tag=60@{tag_offset}:symbol=swf-sym-{vid}:frame={cur_frame}",
                                        self.location
                                    ),
                                    reason,
                                );
                            }
                            None
                        }
                    };

                    let el = Element {
                        id: format!("swf-video-{vid}-el"),
                        name: String::new(),
                        transform: Transform::default(),
                        kind: ElementKind::Video {
                            width: vw,
                            height: vh,
                        },
                        ..Element::default()
                    };
                    let mut tl = single_frame_timeline(&format!("swf-sym-{vid}"), vec![el]);
                    tl.frame_count = stream_frame_count;
                    if let Some(ref res_id) = resource_id {
                        let out_ms = ((f64::from(stream_frame_count) * 1000.0)
                            / self.fps_f64.max(1.0))
                        .round()
                        .max(1.0) as u32;
                        tl.layers[0].keyframes[0].video = Some(
                            TimelineVideoSpan::embedded(res_id.clone())
                                .with_trim_ms(0, Some(out_ms)),
                        );
                    }
                    let sym_id = self.register_character_symbol(
                        vid,
                        format!("Video {vid}"),
                        "Media",
                        SymbolKind::MovieClip,
                        tl,
                    );
                    self.characters.insert(
                        vid,
                        SwfCharacter::InlineVideo {
                            width: vw,
                            height: vh,
                            fallback_symbol_id: sym_id,
                            resource_id,
                            stream_frame_count,
                        },
                    );
                }
                // VideoFrame (61)
                61 => {
                    if payload.len() >= 2 {
                        let vid = u16::from_le_bytes([payload[0], payload[1]]);
                        if !self.video_streams.contains_key(&vid)
                            && self.video_stream_warned.insert(vid)
                        {
                            self.report.warning(
                                "swf_video_viewport",
                                format!(
                                    "{}#tag=61@{tag_offset}:symbol=swf-sym-{vid}:frame={cur_frame}",
                                    self.location
                                ),
                                format!(
                                    "Orphan SWF VideoFrame referenced undefined DefineVideoStream #{vid}."
                                ),
                            );
                        }
                    }
                }
                // Non-drawable metadata, debugger, telemetry, and font-hint stream tags
                9 | 24 | 41 | 49 | 51 | 58 | 63 | 64 | 65 | 66 | 69 | 73 | 74 | 77 | 92 | 93 => {}
                _ => {
                    self.warn_unsupported_tag(
                        "swf_tag_unsupported",
                        tag_code,
                        tag_offset,
                        scope_uid,
                        cur_frame,
                        &format!(
                            "SWF tag {tag_code} ({} bytes) is not reconstructed into editable authoring elements.",
                            payload.len()
                        ),
                    );
                }
            }
        }

        if snapshots.is_empty() && saw_pending_frame_mutation {
            snapshots.push(FrameSnapshot {
                slots: active_slots,
                labels: pending_labels,
                actions: pending_actions,
                actions_before_place: frame_actions_before_place && frame_saw_place,
                sounds: pending_sounds,
            });
        } else if !snapshots.is_empty()
            && (!pending_actions.is_empty()
                || !pending_sounds.is_empty()
                || !pending_labels.is_empty())
            && let Some(last) = snapshots.last_mut()
        {
            last.labels.extend(pending_labels);
            last.actions.extend(pending_actions);
            last.sounds.extend(pending_sounds);
        }

        if let Some(col) = stream_collector {
            stream_seq += 1;
            let stream_scope = scope_uid.strip_prefix("swf-").unwrap_or(scope_uid);
            if let Some((sf, fs)) = finalize_stream_sound(
                &format!("{stream_scope}-{stream_seq}"),
                col,
                &mut self.resources,
                &mut self.resource_bytes_total,
                self.location,
                self.report,
            ) {
                let mut extra = Vec::new();
                attach_stream_sound(&mut snapshots, &mut extra, sf, fs);
                if !extra.is_empty()
                    && let Some(first) = snapshots.first_mut()
                {
                    first.sounds.extend(extra);
                }
            }
        }

        snapshots
    }

    fn register_bitmap_character(&mut self, bitmap_id: u16, bref: &SwfBitmapRef) {
        // SWF occasionally places a bitmap character ID directly via `PlaceObject*`.
        let el = Element {
            id: format!("swf-bmpchar-{bitmap_id}-el"),
            name: String::new(),
            transform: Transform::from_matrix(bref.stored_matrix([1., 0., 0., 1., 0., 0.]))
                .unwrap_or_default(),
            kind: ElementKind::Bitmap {
                resource_id: bref.resource_id.clone(),
                width: bref.stored_size[0],
                height: bref.stored_size[1],
                smoothing: true,
            },
            ..Element::default()
        };
        let tl = single_frame_timeline(&format!("swf-sym-{bitmap_id}"), vec![el]);
        let sym_id = self.register_character_symbol(
            bitmap_id,
            format!("Bitmap {bitmap_id}"),
            "Bitmaps",
            SymbolKind::Graphic,
            tl,
        );
        self.characters.insert(
            bitmap_id,
            SwfCharacter::GraphicSymbol {
                symbol_id: sym_id,
                is_morph: false,
                is_pure_vector: false,
            },
        );
    }

    fn register_text_character(&mut self, text_id: u16, elements: Vec<Element>) {
        if elements.len() == 1 && matches!(elements[0].kind, ElementKind::TextBox { .. }) {
            let elem = elements.into_iter().next().unwrap();
            let tl = single_frame_timeline(&format!("swf-sym-{text_id}"), vec![elem.clone()]);
            let fallback_id = self.register_character_symbol(
                text_id,
                format!("Text {text_id}"),
                "Text",
                SymbolKind::Graphic,
                tl,
            );
            self.characters.insert(
                text_id,
                SwfCharacter::InlineText {
                    element: Box::new(elem),
                    fallback_symbol_id: Some(fallback_id),
                },
            );
        } else {
            let is_pure_vector = elements.iter().all(element_is_pure_vector);
            let tl = single_frame_timeline(&format!("swf-sym-{text_id}"), elements);
            let sym_id = self.register_character_symbol(
                text_id,
                format!("Text {text_id}"),
                "Text",
                SymbolKind::Graphic,
                tl,
            );
            self.characters.insert(
                text_id,
                SwfCharacter::GraphicSymbol {
                    symbol_id: sym_id,
                    is_morph: false,
                    is_pure_vector,
                },
            );
        }
    }

    fn decode_define_button(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        cur_frame: usize,
        payload: &[u8],
    ) {
        let mut r = SwfSlice::new(payload);
        let Some(button_id) = r.u16() else { return };
        let sym_uid = format!("swf-sym-{button_id}");
        let is_button2 = tag_code == 34;
        let action_abs_offset = if is_button2 {
            let _flags = r.u8().unwrap_or(0);
            let off_pos = r.pos();
            let rel = usize::from(r.u16().unwrap_or(0));
            if rel == 0 { None } else { Some(off_pos + rel) }
        } else {
            None
        };

        let mut records = Vec::new();
        for _ in 0..1024 {
            let Some(flags) = r.u8() else { break };
            if flags == 0 {
                break;
            }
            let Some(character_id) = r.u16() else { break };
            let Some(place_depth) = r.u16() else { break };
            let Some(matrix) = r.matrix_px() else { break };
            let (color_transform, alpha) = if is_button2 {
                r.cxform(true)
                    .unwrap_or_else(|| (ColorTransform::default(), 1.0))
            } else {
                (ColorTransform::default(), 1.0)
            };
            let mut filters = Vec::new();
            let mut blend_mode = neoflash_core::BlendMode::Normal;
            if is_button2 && (flags & 0x10) != 0 {
                let (parsed, unmodeled) = parse_swf_filter_list(&mut r);
                filters = parsed;
                if unmodeled {
                    self.warn_filter(tag_code, tag_offset, &sym_uid, cur_frame);
                }
            }
            if is_button2 && (flags & 0x20) != 0 {
                let blend = r.u8().unwrap_or(0);
                if let Some(bm) = parse_swf_blend_mode(blend) {
                    blend_mode = bm;
                } else if blend > 1 {
                    self.warn_blend(tag_code, tag_offset, &sym_uid, cur_frame, blend);
                }
            }
            records.push(ButtonRecord {
                states: flags & 0x0F,
                character_id,
                place_depth,
                matrix,
                color_transform,
                alpha,
                blend_mode,
                filters,
            });
        }

        let handlers = if is_button2 {
            if let Some(off) = action_abs_offset
                && off < payload.len()
            {
                let mut hs = parse_and_decompile_button2_actions(
                    &payload[off..],
                    self.swf_version,
                    &mut self.legacy_cp_warned,
                );
                for h in &mut hs {
                    for (bc_off, _) in &mut h.unrecognized_sites {
                        *bc_off = bc_off.saturating_add(off);
                    }
                    self.warn_avm1_sites(
                        tag_code,
                        tag_offset,
                        &sym_uid,
                        cur_frame,
                        h.unrecognized_opcodes,
                        &h.unrecognized_sites,
                    );
                }
                hs
            } else {
                Vec::new()
            }
        } else {
            let rest_off = r.pos();
            let rest = r.rest();
            if rest.is_empty() {
                Vec::new()
            } else {
                let (src, unrec, mut sites) =
                    decompile_actions(rest, self.swf_version, &mut self.legacy_cp_warned);
                for (bc_off, _) in &mut sites {
                    *bc_off = bc_off.saturating_add(rest_off);
                }
                self.warn_avm1_sites(tag_code, tag_offset, &sym_uid, cur_frame, unrec, &sites);
                if src.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![DecompiledObjectHandler {
                        script: ObjectScript {
                            event: neoflash_core::ObjectEvent::Click,
                            script: Script {
                                language: script_language_for_swf(self.swf_version),
                                source: src,
                            },
                        },
                        approximated_event: false,
                        unrecognized_opcodes: unrec,
                        unrecognized_sites: sites,
                    }]
                }
            }
        };

        self.pending_composites
            .retain(|c| c.character_id() != button_id);
        self.pending_composites
            .push(PendingComposite::Button(PendingButton {
                button_id,
                tag_code,
                tag_offset,
                records,
                handlers,
            }));
    }

    fn decode_button_cxform(&mut self, payload: &[u8]) {
        let mut r = SwfSlice::new(payload);
        let Some(button_id) = r.u16() else { return };
        let mut list = Vec::new();
        while r.remaining() > 0 {
            let Some(cx) = r.cxform(false) else { break };
            list.push(cx);
        }
        if !list.is_empty() {
            self.button_cxforms.insert(button_id, list);
        }
    }

    fn decode_button_sound(&mut self, payload: &[u8]) {
        let mut r = SwfSlice::new(payload);
        let Some(button_id) = r.u16() else { return };
        let mut attached = Vec::new();
        // 4 button sound slots: 0=OverUpToIdle(Up/frame 0), 1=IdleToOverUp(Over/frame 1),
        // 2=OverUpToOverDown(Down/frame 2), 3=OverDownToOverUp(release/Hit frame 3).
        for state_slot in 0..4u32 {
            let Some(sound_id) = r.u16() else { break };
            if sound_id == 0 {
                continue;
            }
            if let Some(asset) = self.sounds.get(&sound_id) {
                let Some(fs) = parse_sound_info(&mut r, asset, self.location, self.report) else {
                    break;
                };
                attached.push((state_slot, fs));
            } else {
                let dummy = super::media::SwfSoundAsset {
                    resource_id: format!("swf-sound-{sound_id}"),
                    duration_44: 0,
                };
                if super::media::read_sound_info(&mut r, &dummy, |_| {}).is_none() {
                    break;
                }
                self.report.warning(
                    "swf_sound_approximated",
                    format!("{}#button:{button_id}:slot:{state_slot}", self.location),
                    format!(
                        "DefineButtonSound slot {state_slot} referenced missing sound character {sound_id}."
                    ),
                );
            }
        }
        if !attached.is_empty() {
            self.button_sounds.insert(button_id, attached);
        }
    }

    fn finalize_pending_composites(&mut self) {
        let pending = std::mem::take(&mut self.pending_composites);
        for item in pending {
            match item {
                PendingComposite::Button(mut btn) => {
                    if let Some(cx_list) = self.button_cxforms.get(&btn.button_id) {
                        for (rec, &(ct, alpha)) in btn.records.iter_mut().zip(cx_list.iter()) {
                            rec.color_transform = ct;
                            rec.alpha = alpha;
                        }
                    }
                    let sym_uid = format!("swf-sym-{}", btn.button_id);
                    let mut snaps = vec![FrameSnapshot::default(); 4];
                    let mut next_span = 1u32;
                    for rec in &btn.records {
                        for (state_idx, snap) in snaps.iter_mut().enumerate().take(4) {
                            if (rec.states & (1 << state_idx)) != 0 {
                                let span_id = next_span;
                                next_span += 1;
                                snap.slots.insert(
                                    rec.place_depth,
                                    ActiveSlot {
                                        span_id,
                                        character_id: rec.character_id,
                                        matrix: rec.matrix,
                                        color_transform: rec.color_transform,
                                        alpha: rec.alpha,
                                        ratio: None,
                                        name: String::new(),
                                        clip_depth: None,
                                        visible: true,
                                        cache_as_bitmap: false,
                                        blend_mode: rec.blend_mode,
                                        filters: rec.filters.clone(),
                                        handlers: Vec::new(),
                                    },
                                );
                            }
                        }
                    }
                    if let Some(bsounds) = self.button_sounds.get(&btn.button_id) {
                        for (f, fs) in bsounds {
                            if let Some(snap) = snaps.get_mut(*f as usize) {
                                snap.sounds.push(fs.clone());
                            }
                        }
                    }
                    let (timeline, is_pure_vector) =
                        self.build_timeline_from_snapshots(&sym_uid, &snaps, true);
                    let sym_id = self.register_character_symbol(
                        btn.button_id,
                        format!("Button {}", btn.button_id),
                        "Buttons",
                        SymbolKind::Button,
                        timeline,
                    );
                    self.characters.insert(
                        btn.button_id,
                        SwfCharacter::Button {
                            symbol_id: sym_id,
                            tag_code: btn.tag_code,
                            tag_offset: btn.tag_offset,
                            instance_scripts: btn.handlers,
                            is_pure_vector,
                        },
                    );
                }
                PendingComposite::Sprite(spr) => {
                    let (timeline, is_pure_vector) =
                        self.build_timeline_from_snapshots(&spr.sym_uid, &spr.snaps, false);
                    let sym_id = self.register_character_symbol(
                        spr.sprite_id,
                        format!("Sprite {}", spr.sprite_id),
                        "Sprites",
                        SymbolKind::MovieClip,
                        timeline,
                    );
                    self.characters.insert(
                        spr.sprite_id,
                        SwfCharacter::Sprite {
                            symbol_id: sym_id,
                            is_pure_vector,
                        },
                    );
                }
            }
        }
    }
}
