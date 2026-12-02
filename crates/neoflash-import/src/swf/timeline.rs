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
use super::shape::{SwfBitmapRef, decode_define_morph_shape, decode_define_shape};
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
    let swf_script_lang = script_language_for_swf(builder.swf_version);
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

        if swf_script_lang == ScriptLanguage::ActionScript2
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
        if let Err(err) = project.validate() {
            builder
                .report
                .error("swf_invalid_project", location, err.to_string());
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

    fn apply_scaling_grids(&mut self) {
        let grids = std::mem::take(&mut self.scaling_grids);
        for (cid, tag_offset, cur_frame, grid_opt) in grids {
            let sym_uid = format!("swf-sym-{cid}");
            let applied = if let Some(grid) = grid_opt
                && grid.iter().all(|v| v.is_finite() && v.abs() <= 1e6)
                && let Some(SwfCharacter::Sprite { symbol_id, .. }) = self.characters.get(&cid)
                && let Some(sym) = self.symbols.iter_mut().find(|s| &s.id == symbol_id)
            {
                sym.set_scale9_grid(Some(grid));
                true
            } else {
                false
            };
            if !applied {
                self.warn_unsupported_tag(
                    "swf_scaling_grid_approximated",
                    78,
                    tag_offset,
                    &sym_uid,
                    cur_frame,
                    "DefineScalingGrid targeted a non-MovieClip character or degenerate rectangle and was skipped.",
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_place_object(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        payload: &[u8],
        root_offset: (f64, f64),
        active_slots: &mut BTreeMap<u16, ActiveSlot>,
        next_span_id: &mut u32,
    ) {
        let mut r = SwfSlice::new(payload);
        if tag_code == 4 {
            let Some(character_id) = r.u16() else { return };
            let Some(depth) = r.u16() else { return };
            let Some(mut matrix) = r.matrix_px() else {
                return;
            };
            matrix[4] += root_offset.0;
            matrix[5] += root_offset.1;
            let (color_transform, alpha) = if r.remaining() > 0 {
                r.cxform(false)
                    .unwrap_or_else(|| (ColorTransform::default(), 1.0))
            } else {
                (ColorTransform::default(), 1.0)
            };
            let span_id = *next_span_id;
            *next_span_id += 1;
            active_slots.insert(
                depth,
                ActiveSlot {
                    span_id,
                    character_id,
                    matrix,
                    color_transform,
                    alpha,
                    ratio: None,
                    name: String::new(),
                    clip_depth: None,
                    visible: true,
                    cache_as_bitmap: false,
                    blend_mode: neoflash_core::BlendMode::Normal,
                    filters: Vec::new(),
                    handlers: Vec::new(),
                },
            );
            return;
        }

        let Some(flags1) = r.u8() else { return };
        let flags2 = if tag_code == 70 {
            r.u8().unwrap_or(0)
        } else {
            0
        };
        let Some(depth) = r.u16() else { return };

        let has_clip_actions = (flags1 & 0x80) != 0;
        let has_clip_depth = (flags1 & 0x40) != 0;
        let has_name = (flags1 & 0x20) != 0;
        let has_ratio = (flags1 & 0x10) != 0;
        let has_cxform = (flags1 & 0x08) != 0;
        let has_matrix = (flags1 & 0x04) != 0;
        let has_character = (flags1 & 0x02) != 0;
        let is_move = (flags1 & 0x01) != 0;

        if tag_code == 70 && ((flags2 & 0x08) != 0 || ((flags2 & 0x10) != 0 && has_character)) {
            let _class_name = r.c_string(self.swf_version);
        }
        let new_char = if has_character { r.u16() } else { None };
        let new_matrix = if has_matrix {
            r.matrix_px().map(|mut m| {
                m[4] += root_offset.0;
                m[5] += root_offset.1;
                m
            })
        } else {
            None
        };
        let new_cxform = if has_cxform { r.cxform(true) } else { None };
        let new_ratio = if has_ratio { r.u16() } else { None };
        let new_name = if has_name {
            r.c_string(self.swf_version).map(|(s, cp)| {
                self.legacy_cp_warned |= cp;
                s
            })
        } else {
            None
        };
        let new_clip_depth = if has_clip_depth { r.u16() } else { None };

        let mut new_visible: Option<bool> = None;
        let mut new_filters: Option<Vec<neoflash_core::FilterSpec>> = None;
        let mut new_blend_mode: Option<neoflash_core::BlendMode> = None;
        let mut new_cache_as_bitmap: Option<bool> = None;
        if tag_code == 70 {
            if (flags2 & 0x01) != 0 {
                let (parsed, unmodeled) = parse_swf_filter_list(&mut r);
                new_filters = Some(parsed);
                if unmodeled {
                    self.warn_filter(tag_code, tag_offset, scope_uid, cur_frame);
                }
            }
            if (flags2 & 0x02) != 0 {
                let blend = r.u8().unwrap_or(0);
                if let Some(bm) = parse_swf_blend_mode(blend) {
                    new_blend_mode = Some(bm);
                } else if blend > 1 {
                    self.warn_blend(tag_code, tag_offset, scope_uid, cur_frame, blend);
                }
            }
            if (flags2 & 0x04) != 0 {
                new_cache_as_bitmap = r.u8().map(|v| v != 0);
            }
            if (flags2 & 0x20) != 0 {
                new_visible = r.u8().map(|v| v != 0);
            }
            if (flags2 & 0x40) != 0 {
                let _bg_rgba = r.rgba();
            }
        }

        let new_handlers = if has_clip_actions {
            let hs = parse_and_decompile_clip_actions(
                &mut r,
                self.swf_version,
                &mut self.legacy_cp_warned,
            );
            for h in &hs {
                self.warn_avm1_sites(
                    tag_code,
                    tag_offset,
                    scope_uid,
                    cur_frame,
                    h.unrecognized_opcodes,
                    &h.unrecognized_sites,
                );
                if h.approximated_event && self.clip_event_warnings < MAX_CATEGORY_WARNINGS {
                    self.clip_event_warnings += 1;
                    self.report.warning(
                        "swf_clip_event_approximated",
                        format!(
                            "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}:depth={depth}",
                            self.location
                        ),
                        "AVM1 clip events without direct runtime equivalents (e.g. initialize, construct, or non-ASCII key codes) were preserved with event-header comments on ObjectScript.",
                    );
                }
            }
            Some(hs)
        } else {
            None
        };

        if is_move && let Some(existing) = active_slots.get_mut(&depth) {
            if let Some(cid) = new_char
                && cid != existing.character_id
            {
                existing.character_id = cid;
                existing.span_id = *next_span_id;
                *next_span_id += 1;
            }
            if let Some(m) = new_matrix {
                existing.matrix = m;
            }
            if let Some((ct, a)) = new_cxform {
                existing.color_transform = ct;
                existing.alpha = a;
            }
            if let Some(rat) = new_ratio {
                existing.ratio = Some(rat);
            }
            if let Some(nm) = new_name {
                existing.name = nm;
            }
            if let Some(cd) = new_clip_depth {
                existing.clip_depth = if cd > 0 { Some(cd) } else { None };
            }
            if let Some(vis) = new_visible {
                existing.visible = vis;
            }
            if let Some(cab) = new_cache_as_bitmap {
                existing.cache_as_bitmap = cab;
            }
            if let Some(bm) = new_blend_mode {
                existing.blend_mode = bm;
            }
            if let Some(fl) = new_filters {
                existing.filters = fl;
            }
            if let Some(hs) = new_handlers {
                existing.handlers = hs;
            }
            return;
        }

        let Some(character_id) = new_char else {
            return;
        };
        let matrix = new_matrix.unwrap_or([1.0, 0.0, 0.0, 1.0, root_offset.0, root_offset.1]);
        let (color_transform, alpha) =
            new_cxform.unwrap_or_else(|| (ColorTransform::default(), 1.0));
        let span_id = *next_span_id;
        *next_span_id += 1;
        active_slots.insert(
            depth,
            ActiveSlot {
                span_id,
                character_id,
                matrix,
                color_transform,
                alpha,
                ratio: new_ratio,
                name: new_name.unwrap_or_default(),
                clip_depth: new_clip_depth.filter(|&cd| cd > 0),
                visible: new_visible.unwrap_or(true),
                cache_as_bitmap: new_cache_as_bitmap.unwrap_or(false),
                blend_mode: new_blend_mode.unwrap_or(neoflash_core::BlendMode::Normal),
                filters: new_filters.unwrap_or_default(),
                handlers: new_handlers.unwrap_or_default(),
            },
        );
    }

    fn build_timeline_from_snapshots(
        &mut self,
        sym_uid: &str,
        snapshots: &[FrameSnapshot],
        is_button: bool,
    ) -> (Timeline, bool) {
        let frame_count = if is_button {
            4u32
        } else {
            (snapshots.len() as u32).max(1)
        };
        let mut all_depths = std::collections::BTreeSet::new();
        for snap in snapshots {
            for &d in snap.slots.keys() {
                all_depths.insert(d);
            }
        }

        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
        enum DepthTrackKind {
            Mask,
            Normal,
            MaskedBy(u16),
        }

        let mut per_frame_roles: Vec<BTreeMap<u16, DepthTrackKind>> =
            vec![BTreeMap::new(); snapshots.len()];
        let mut approx_nonvec_or_nested: std::collections::BTreeSet<u16> =
            std::collections::BTreeSet::new();
        let mut approx_empty_range: BTreeMap<u16, u16> = BTreeMap::new();

        if !is_button {
            let mut mask_has_any_target: std::collections::BTreeSet<u16> =
                std::collections::BTreeSet::new();
            let mut mask_first_clip_end: BTreeMap<u16, u16> = BTreeMap::new();

            for (f_idx, snap) in snapshots.iter().enumerate() {
                let mut active_mask: Option<(u16, u16)> = None;
                for (&depth, slot) in &snap.slots {
                    if active_mask.is_some_and(|(_, clip_end)| depth > clip_end) {
                        active_mask = None;
                    }
                    if let Some((m_depth, _)) = active_mask {
                        if slot.clip_depth.is_some() {
                            approx_nonvec_or_nested.insert(depth);
                        }
                        per_frame_roles[f_idx].insert(depth, DepthTrackKind::MaskedBy(m_depth));
                        mask_has_any_target.insert(m_depth);
                    } else if let Some(clip_end) = slot.clip_depth {
                        if clip_end <= depth || !self.slot_is_pure_vector(slot) {
                            approx_nonvec_or_nested.insert(depth);
                            per_frame_roles[f_idx].insert(depth, DepthTrackKind::Normal);
                        } else {
                            per_frame_roles[f_idx].insert(depth, DepthTrackKind::Mask);
                            mask_first_clip_end.entry(depth).or_insert(clip_end);
                            active_mask = Some((depth, clip_end));
                        }
                    } else {
                        per_frame_roles[f_idx].insert(depth, DepthTrackKind::Normal);
                    }
                }
            }

            for (&m_depth, &clip_end) in &mask_first_clip_end {
                if !mask_has_any_target.contains(&m_depth) {
                    approx_empty_range.insert(m_depth, clip_end);
                    for roles in &mut per_frame_roles {
                        if roles.get(&m_depth) == Some(&DepthTrackKind::Mask) {
                            roles.insert(m_depth, DepthTrackKind::Normal);
                        }
                    }
                }
            }
        }

        let mut layers: Vec<Layer> = Vec::new();
        let mut all_layers_pure_vector = true;

        for &depth in &all_depths {
            let mut track_kinds: Vec<DepthTrackKind> = Vec::new();
            if is_button {
                track_kinds.push(DepthTrackKind::Normal);
            } else {
                for (f_idx, snap) in snapshots.iter().enumerate() {
                    if snap.slots.contains_key(&depth) {
                        let kind = per_frame_roles[f_idx]
                            .get(&depth)
                            .copied()
                            .unwrap_or(DepthTrackKind::Normal);
                        if !track_kinds.contains(&kind) {
                            track_kinds.push(kind);
                        }
                    }
                }
                if track_kinds.is_empty() {
                    track_kinds.push(DepthTrackKind::Normal);
                }
                // Keep `Mask` first, then `MaskedBy(...)`, then `Normal` so canonical layer IDs
                // stay stable and split masked sub-layers remain adjacent to their mask layer.
                track_kinds.sort_by_key(|k| match k {
                    DepthTrackKind::Mask => (0u8, 0u16),
                    DepthTrackKind::MaskedBy(m) => (1u8, *m),
                    DepthTrackKind::Normal => (2u8, 0u16),
                });
            }

            let multi_track = track_kinds.len() > 1;
            for (tk_idx, &track_kind) in track_kinds.iter().enumerate() {
                let layer_id = if !multi_track || tk_idx == 0 {
                    format!("{sym_uid}-d{depth}")
                } else {
                    match track_kind {
                        DepthTrackKind::Mask => format!("{sym_uid}-d{depth}-mask"),
                        DepthTrackKind::Normal => format!("{sym_uid}-d{depth}-normal"),
                        DepthTrackKind::MaskedBy(m_depth) => {
                            format!("{sym_uid}-d{depth}-m{m_depth}")
                        }
                    }
                };

                let mut keyframes: Vec<Keyframe> = Vec::new();
                let mut prev_slot: Option<&ActiveSlot> = None;
                let mut pending_video_spans: Vec<(usize, Id, u32, u16)> = Vec::new();

                for (f_idx, snap) in snapshots.iter().enumerate() {
                    let frame = f_idx as u32;
                    let cur_slot = snap.slots.get(&depth).filter(|_| {
                        is_button
                            || per_frame_roles[f_idx]
                                .get(&depth)
                                .copied()
                                .unwrap_or(DepthTrackKind::Normal)
                                == track_kind
                    });
                    let unchanged = match (prev_slot, cur_slot) {
                        (None, None) => frame > 0,
                        (Some(a), Some(b)) => {
                            a.same_visual_state(b)
                                || (!is_button
                                    && matches!(
                                        self.characters.get(&b.character_id),
                                        Some(SwfCharacter::InlineVideo { .. })
                                    )
                                    && a.same_visual_state_ignoring_ratio(b)
                                    && b.ratio == Some(a.ratio.unwrap_or(0).saturating_add(1)))
                        }
                        _ => false,
                    };
                    if unchanged {
                        prev_slot = cur_slot;
                        continue;
                    }
                    prev_slot = cur_slot;

                    let mut elements = Vec::new();
                    let mut video_meta: Option<(Id, u32, u16)> = None;
                    if let Some(slot) = cur_slot
                        && self.total_elements < MAX_AUTHORED_ELEMENTS
                        && let Some((el, el_vec)) = self.instantiate_slot_with_layer_id(
                            sym_uid, &layer_id, depth, slot, is_button,
                        )
                    {
                        if !el_vec {
                            all_layers_pure_vector = false;
                        }
                        if matches!(el.kind, ElementKind::Video { .. })
                            && let Some(SwfCharacter::InlineVideo {
                                resource_id: Some(res_id),
                                stream_frame_count,
                                ..
                            }) = self.characters.get(&slot.character_id)
                        {
                            video_meta = Some((
                                res_id.clone(),
                                *stream_frame_count,
                                slot.ratio.unwrap_or(0),
                            ));
                        }
                        self.total_elements += 1;
                        elements.push(el);
                    }

                    let kf_idx = keyframes.len();
                    keyframes.push(Keyframe {
                        frame,
                        elements,
                        tween: None,
                        label: String::new(),
                        ..Default::default()
                    });
                    if let Some((res_id, stream_frames, start_ratio)) = video_meta {
                        pending_video_spans.push((kf_idx, res_id, stream_frames, start_ratio));
                    }
                }

                if keyframes.is_empty() {
                    keyframes.push(Keyframe {
                        frame: 0,
                        ..Default::default()
                    });
                }

                // Connect consecutive 1-frame step poses of the same continuous symbol instance with Classic tweens
                // and collapse smooth linear/eased runs into start + end keyframes with recovered Easing.
                if !is_button {
                    recover_classic_tween_spans(&mut keyframes);
                    let safe_fps = self.fps_f64.max(1.0);
                    for (kf_idx, res_id, stream_frames, start_ratio) in pending_video_spans {
                        if let Some(kf) = keyframes.get(kf_idx) {
                            let kf_frame = kf.frame;
                            let end_frame = keyframes
                                .get(kf_idx + 1)
                                .map_or(frame_count, |next| next.frame);
                            let span_frames = end_frame.saturating_sub(kf_frame).max(1);
                            let in_ms = ((f64::from(start_ratio) * 1000.0) / safe_fps)
                                .round()
                                .clamp(0.0, f64::from(u32::MAX - 1))
                                as u32;
                            let avail_frames =
                                stream_frames.saturating_sub(u32::from(start_ratio)).max(1);
                            let played_frames = span_frames.min(avail_frames).max(1);
                            let raw_out_ms =
                                ((f64::from(u32::from(start_ratio).saturating_add(played_frames))
                                    * 1000.0)
                                    / safe_fps)
                                    .round()
                                    .clamp(1.0, f64::from(u32::MAX))
                                    as u32;
                            let out_ms = raw_out_ms.max(in_ms.saturating_add(1));
                            keyframes[kf_idx].video = Some(
                                TimelineVideoSpan::embedded(res_id)
                                    .with_trim_ms(in_ms, Some(out_ms)),
                            );
                        }
                    }
                }

                let mut properties = LayerProperties::default();
                match track_kind {
                    DepthTrackKind::Mask => {
                        properties.role = LayerRole::Mask;
                    }
                    DepthTrackKind::MaskedBy(m_depth) => {
                        properties.mask = Some(format!("{sym_uid}-d{m_depth}"));
                    }
                    DepthTrackKind::Normal => {}
                }

                let layer_idx = layers.len();
                layers.push(Layer {
                    id: layer_id,
                    name: format!("Layer {}", layer_idx + 1),
                    visible: true,
                    locked: false,
                    keyframes,
                    properties,
                });
            }
        }

        if !is_button {
            for &mask_depth in &approx_nonvec_or_nested {
                self.report.warning(
                    "swf_mask_approximated",
                    format!("{}#{sym_uid}:depth-{mask_depth}", self.location),
                    "Non-vector or nested SWF clip_depth mask imported as a normal layer to satisfy authored mask constraints.",
                );
            }
            for (&mask_depth, &clip_end) in &approx_empty_range {
                if !approx_nonvec_or_nested.contains(&mask_depth) {
                    self.report.warning(
                        "swf_mask_approximated",
                        format!("{}#{sym_uid}:depth-{mask_depth}", self.location),
                        format!(
                            "Empty SWF clip_depth range ({mask_depth}..={clip_end}) matched no unmasked layers and was imported as a normal layer."
                        ),
                    );
                }
            }
        }

        // Dedicated Sound layers for timeline/button sounds
        let max_simultaneous_sounds = snapshots.iter().map(|s| s.sounds.len()).max().unwrap_or(0);
        for track in 0..max_simultaneous_sounds {
            let mut skeys = Vec::new();
            for (f_idx, snap) in snapshots.iter().enumerate() {
                if let Some(fs) = snap.sounds.get(track) {
                    skeys.push(Keyframe {
                        frame: f_idx as u32,
                        sound: Some(fs.clone()),
                        ..Default::default()
                    });
                }
            }
            if !skeys.is_empty() {
                if skeys[0].frame != 0 {
                    skeys.insert(
                        0,
                        Keyframe {
                            frame: 0,
                            ..Default::default()
                        },
                    );
                }
                layers.push(Layer {
                    id: format!("{sym_uid}-sound-{}", track + 1),
                    name: if track == 0 {
                        "Sound".into()
                    } else {
                        format!("Sound {}", track + 1)
                    },
                    visible: true,
                    locked: false,
                    keyframes: skeys,
                    properties: LayerProperties::default(),
                });
            }
        }

        if !is_button {
            let (label_layers, _) = neoflash_core::swf_label_layers(
                &format!("{sym_uid}-labels"),
                snapshots
                    .iter()
                    .enumerate()
                    .map(|(frame, snapshot)| (frame as u32, snapshot.labels.as_slice())),
                usize::MAX,
            );
            layers.extend(label_layers);
        }

        if layers.is_empty() {
            layers.push(Layer {
                id: format!("{sym_uid}-layer-1"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    ..Default::default()
                }],
                properties: LayerProperties::default(),
            });
        }

        // Frame scripts
        let pre_place_layer_id = if !is_button
            && snapshots
                .iter()
                .any(|snap| !snap.actions.is_empty() && snap.actions_before_place)
        {
            let aid = format!("{sym_uid}-actions-top");
            layers.push(Layer {
                id: aid.clone(),
                name: "Actions".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    ..Default::default()
                }],
                properties: LayerProperties::default(),
            });
            Some(aid)
        } else {
            None
        };
        let mut scripts = Vec::new();
        if !is_button {
            let lang = script_language_for_swf(self.swf_version);
            for (f_idx, snap) in snapshots.iter().enumerate() {
                if !snap.actions.is_empty() {
                    let source = snap.actions.join("\n\n");
                    if !source.trim().is_empty() {
                        scripts.push(FrameScript {
                            layer: if snap.actions_before_place {
                                pre_place_layer_id.clone()
                            } else {
                                None
                            },
                            frame: f_idx as u32,
                            script: Script {
                                language: lang,
                                source,
                            },
                        });
                    }
                }
            }
        }

        (
            Timeline {
                frame_count,
                layers,
                scripts,
                guides: Vec::new(),
            },
            all_layers_pure_vector,
        )
    }

    fn slot_is_pure_vector(&self, slot: &ActiveSlot) -> bool {
        if Transform::from_matrix(slot.matrix).is_none() {
            return false;
        }
        match self.characters.get(&slot.character_id) {
            Some(SwfCharacter::InlineText { .. } | SwfCharacter::InlineVideo { .. }) => false,
            Some(SwfCharacter::GraphicSymbol { is_pure_vector, .. })
            | Some(SwfCharacter::Button { is_pure_vector, .. })
            | Some(SwfCharacter::Sprite { is_pure_vector, .. }) => *is_pure_vector,
            None => false,
        }
    }

    fn instantiate_slot_with_layer_id(
        &mut self,
        sym_uid: &str,
        layer_id: &str,
        depth: u16,
        slot: &ActiveSlot,
        _is_button: bool,
    ) -> Option<(Element, bool)> {
        let mut transform = Transform::from_matrix(slot.matrix)?;
        transform.color_transform = slot.color_transform;
        transform.alpha = if slot.visible {
            slot.alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let elem_id = format!("swf-el-{layer_id}-s{}", slot.span_id);
        let mut scripts: Vec<ObjectScript> =
            slot.handlers.iter().map(|h| h.script.clone()).collect();
        let filters = slot.filters.clone();
        let blend_mode = slot.blend_mode;
        let cache_as_bitmap = slot.cache_as_bitmap;

        if !self.characters.contains_key(&slot.character_id) {
            if self
                .missing_char_warned
                .insert((sym_uid.to_owned(), depth, slot.character_id))
            {
                self.report.warning(
                    "swf_missing_character",
                    format!("{}#{sym_uid}:depth-{depth}", self.location),
                    format!(
                        "SWF display placement at depth {depth} references undefined character ID {} and was skipped.",
                        slot.character_id
                    ),
                );
            }
            return None;
        }

        match self.characters.get(&slot.character_id)? {
            SwfCharacter::InlineText {
                element,
                fallback_symbol_id,
            } => {
                // Compose placement matrix with the TextBox's local transform so text sits directly on the timeline!
                // Multiply placement alpha with local TextColor alpha so non-opaque DefineText2/DefineEditText alpha is preserved.
                let composed = mul_matrix(slot.matrix, transform_to_matrix(element.transform));
                if scripts.is_empty()
                    && let Some(mut tf) = Transform::from_matrix(composed)
                {
                    let local_alpha = element.transform.alpha.clamp(0.0, 1.0);
                    let mut ct = slot.color_transform;
                    if ct.offsets[3] != 0.0 {
                        ct.multipliers[3] = (ct.multipliers[3] * local_alpha).clamp(-1e4, 1e4);
                        tf.alpha = transform.alpha;
                    } else {
                        tf.alpha = if slot.visible {
                            (slot.alpha * local_alpha).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                    }
                    tf.color_transform = ct;
                    let name = if !slot.name.is_empty() {
                        slot.name.clone()
                    } else {
                        element.name.clone()
                    };
                    Some((
                        Element {
                            id: elem_id,
                            name,
                            transform: tf,
                            kind: element.kind.clone(),
                            scripts,
                            visible: slot.visible,
                            cache_as_bitmap,
                            blend_mode,
                            filters,
                            ..Element::default()
                        },
                        false,
                    ))
                } else {
                    fallback_symbol_id.as_ref().map(|fb| {
                        (
                            Element {
                                id: elem_id,
                                name: slot.name.clone(),
                                transform,
                                kind: ElementKind::Instance {
                                    symbol_id: fb.clone(),
                                    playback: InstancePlayback::SingleFrame(0),
                                },
                                scripts,
                                visible: slot.visible,
                                cache_as_bitmap,
                                blend_mode,
                                filters,
                                ..Element::default()
                            },
                            false,
                        )
                    })
                }
            }
            SwfCharacter::InlineVideo {
                width,
                height,
                fallback_symbol_id,
                ..
            } => {
                if scripts.is_empty() {
                    Some((
                        Element {
                            id: elem_id,
                            name: slot.name.clone(),
                            transform,
                            kind: ElementKind::Video {
                                width: *width,
                                height: *height,
                            },
                            scripts,
                            visible: slot.visible,
                            cache_as_bitmap,
                            blend_mode,
                            filters,
                            ..Element::default()
                        },
                        false,
                    ))
                } else {
                    Some((
                        Element {
                            id: elem_id,
                            name: slot.name.clone(),
                            transform,
                            kind: ElementKind::Instance {
                                symbol_id: fallback_symbol_id.clone(),
                                playback: InstancePlayback::Independent,
                            },
                            scripts,
                            visible: slot.visible,
                            cache_as_bitmap,
                            blend_mode,
                            filters,
                            ..Element::default()
                        },
                        false,
                    ))
                }
            }
            SwfCharacter::GraphicSymbol {
                symbol_id,
                is_morph,
                is_pure_vector,
            } => {
                let playback = if *is_morph {
                    let r = u32::from(slot.ratio.unwrap_or(0));
                    let morph_frame = ((r * 100 + 32767) / 65535).min(100);
                    InstancePlayback::SingleFrame(morph_frame)
                } else {
                    InstancePlayback::SingleFrame(0)
                };
                Some((
                    Element {
                        id: elem_id,
                        name: slot.name.clone(),
                        transform,
                        kind: ElementKind::Instance {
                            symbol_id: symbol_id.clone(),
                            playback,
                        },
                        scripts,
                        visible: slot.visible,
                        cache_as_bitmap,
                        blend_mode,
                        filters,
                        ..Element::default()
                    },
                    *is_pure_vector,
                ))
            }
            SwfCharacter::Button {
                symbol_id,
                tag_code,
                tag_offset,
                instance_scripts,
                is_pure_vector,
            } => {
                let btn_tag = *tag_code;
                let btn_off = *tag_offset;
                let btn_sym = symbol_id.clone();
                let btn_pure = *is_pure_vector;
                let btn_handlers = instance_scripts.clone();
                for h in &btn_handlers {
                    if h.approximated_event && self.clip_event_warnings < MAX_CATEGORY_WARNINGS {
                        self.clip_event_warnings += 1;
                        self.report.warning(
                            "swf_clip_event_approximated",
                            format!(
                                "{}#tag={btn_tag}@{btn_off}:symbol={sym_uid}:depth={depth}",
                                self.location
                            ),
                            "Non-core AVM1 clip/button events (e.g. rollOver, keyPress, mouseMove) were preserved with event-header comments on ObjectScript.",
                        );
                    }
                    scripts.push(h.script.clone());
                }
                Some((
                    Element {
                        id: elem_id,
                        name: slot.name.clone(),
                        transform,
                        kind: ElementKind::Instance {
                            symbol_id: btn_sym,
                            playback: InstancePlayback::Independent,
                        },
                        scripts,
                        visible: slot.visible,
                        cache_as_bitmap,
                        blend_mode,
                        filters,
                        ..Element::default()
                    },
                    btn_pure,
                ))
            }
            SwfCharacter::Sprite {
                symbol_id,
                is_pure_vector,
            } => Some((
                Element {
                    id: elem_id,
                    name: slot.name.clone(),
                    transform,
                    kind: ElementKind::Instance {
                        symbol_id: symbol_id.clone(),
                        playback: InstancePlayback::Independent,
                    },
                    scripts,
                    visible: slot.visible,
                    cache_as_bitmap,
                    blend_mode,
                    filters,
                    ..Element::default()
                },
                *is_pure_vector,
            )),
        }
    }

    fn warn_filter(&mut self, tag_code: u16, tag_offset: usize, scope_uid: &str, cur_frame: usize) {
        if self.filter_warnings < MAX_CATEGORY_WARNINGS {
            self.filter_warnings += 1;
            self.report.warning(
                "swf_filter_approximated",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                    self.location
                ),
                "Unrecognized, truncated, or over-budget (>16) SWF filter entry skipped; recognized filters were preserved.",
            );
        }
    }

    fn warn_blend(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        blend: u8,
    ) {
        if self.blend_warnings < MAX_CATEGORY_WARNINGS {
            self.blend_warnings += 1;
            self.report.warning(
                "swf_blend_mode_approximated",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                    self.location
                ),
                format!("Unrecognized SWF blend mode code {blend} approximated as Normal."),
            );
        }
    }

    fn warn_avm1_sites(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        unrec_count: usize,
        sites: &[(usize, u8)],
    ) {
        if unrec_count == 0 {
            return;
        }
        if sites.is_empty() {
            if self.avm1_warnings < MAX_CATEGORY_WARNINGS {
                self.avm1_warnings += 1;
                self.report.warning(
                    "swf_avm1_partial",
                    format!(
                        "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                        self.location
                    ),
                    format!(
                        "{unrec_count} unrecognized AVM1 action opcode(s) were preserved as diagnostic comments."
                    ),
                );
            }
            return;
        }
        for &(bc_off, op) in sites {
            if self.avm1_warnings >= MAX_CATEGORY_WARNINGS {
                break;
            }
            self.avm1_warnings += 1;
            self.report.warning(
                "swf_avm1_partial",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}:offset=0x{bc_off:x}",
                    self.location
                ),
                format!(
                    "Unrecognized AVM1 action opcode 0x{op:02x} at offset 0x{bc_off:x} preserved as diagnostic comment."
                ),
            );
        }
    }

    fn warn_avm2_sites(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        cur_frame: usize,
        abc_name: &str,
        unrec_count: usize,
        sites: &[(String, usize, usize, u8)],
    ) {
        if unrec_count == 0 {
            return;
        }
        if sites.is_empty() {
            if self.avm2_warnings < MAX_CATEGORY_WARNINGS {
                self.avm2_warnings += 1;
                let sym = if abc_name.is_empty() {
                    "root"
                } else {
                    abc_name
                };
                self.report.warning(
                    "swf_avm2_partial",
                    format!(
                        "{}#tag={tag_code}@{tag_offset}:symbol={sym}:frame={cur_frame}",
                        self.location
                    ),
                    format!(
                        "{unrec_count} unrecognized AVM2 bytecode instruction(s) stopped method body decoding early."
                    ),
                );
            }
            return;
        }
        for (owner, midx, bc_off, op) in sites {
            if self.avm2_warnings >= MAX_CATEGORY_WARNINGS {
                break;
            }
            self.avm2_warnings += 1;
            self.report.warning(
                "swf_avm2_partial",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={owner}:method={midx}:frame={cur_frame}:offset=0x{bc_off:x}",
                    self.location
                ),
                format!(
                    "Unrecognized AVM2 ABC opcode 0x{op:02x} in {owner} (method #{midx}, offset 0x{bc_off:x}) stopped method body decoding early."
                ),
            );
        }
    }

    fn warn_unsupported_tag(
        &mut self,
        code: &str,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        message: &str,
    ) {
        if self.unsupported_tag_warnings < MAX_CATEGORY_WARNINGS {
            self.unsupported_tag_warnings += 1;
            self.report.warning(
                code,
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                    self.location
                ),
                message.to_owned(),
            );
        }
    }
}

fn shape_keyframe(mut shape: super::shape::DecodedSwfShape, prefix: &str) -> Keyframe {
    for (index, element) in shape.elements.iter_mut().enumerate() {
        element.id = format!("{prefix}-{index}");
    }
    let bitmap_fills = shape
        .bitmap_fills
        .into_iter()
        .map(|(index, mut brush)| {
            brush.element_id.clone_from(&shape.elements[index].id);
            brush
        })
        .collect();
    Keyframe {
        elements: shape.elements,
        bitmap_fills,
        ..Default::default()
    }
}

fn single_frame_timeline(sym_uid: &str, elements: Vec<Element>) -> Timeline {
    single_shape_timeline(
        sym_uid,
        super::shape::DecodedSwfShape {
            elements,
            ..Default::default()
        },
    )
}

fn single_shape_timeline(sym_uid: &str, shape: super::shape::DecodedSwfShape) -> Timeline {
    Timeline {
        frame_count: 1,
        layers: vec![Layer {
            id: format!("{sym_uid}-layer-1"),
            name: "Layer 1".into(),
            visible: true,
            locked: false,
            keyframes: vec![shape_keyframe(shape, &format!("{sym_uid}-el"))],
            properties: LayerProperties::default(),
        }],
        scripts: Vec::new(),
        guides: Vec::new(),
    }
}

fn morph_shape_timeline(
    sym_uid: &str,
    start: super::shape::DecodedSwfShape,
    end: super::shape::DecodedSwfShape,
) -> Timeline {
    let end_prefix = if start.elements.len() == end.elements.len() {
        format!("{sym_uid}-morph")
    } else {
        format!("{sym_uid}-morph-end")
    };
    Timeline {
        frame_count: 101,
        layers: vec![Layer {
            id: format!("{sym_uid}-layer-1"),
            name: "Morph".into(),
            visible: true,
            locked: false,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    tween: Some(Easing::Linear),
                    tween_kind: TweenKind::Shape,
                    ..shape_keyframe(start, &format!("{sym_uid}-morph"))
                },
                Keyframe {
                    frame: 100,
                    ..shape_keyframe(end, &end_prefix)
                },
            ],
            properties: LayerProperties::default(),
        }],
        scripts: Vec::new(),
        guides: Vec::new(),
    }
}

fn element_is_pure_vector(el: &Element) -> bool {
    match &el.kind {
        ElementKind::Path { .. } | ElementKind::PaintedPath { .. } => true,
        ElementKind::Rectangle { width, height, .. }
        | ElementKind::Ellipse { width, height, .. } => *width > 0.0 && *height > 0.0,
        _ => false,
    }
}

fn transform_to_matrix(t: Transform) -> [f64; 6] {
    let rot = t.rotation.to_radians();
    let y_angle = rot + t.skew.to_radians();
    [
        t.scale_x * rot.cos(),
        t.scale_x * rot.sin(),
        -t.scale_y * y_angle.sin(),
        t.scale_y * y_angle.cos(),
        t.x,
        t.y,
    ]
}

fn mul_matrix(p: [f64; 6], l: [f64; 6]) -> [f64; 6] {
    [
        p[0] * l[0] + p[2] * l[1],
        p[1] * l[0] + p[3] * l[1],
        p[0] * l[2] + p[2] * l[3],
        p[1] * l[2] + p[3] * l[3],
        p[0] * l[4] + p[2] * l[5] + p[4],
        p[1] * l[4] + p[3] * l[5] + p[5],
    ]
}

fn parse_swf_blend_mode(blend: u8) -> Option<neoflash_core::BlendMode> {
    use neoflash_core::BlendMode;
    match blend {
        0 | 1 => Some(BlendMode::Normal),
        2 => Some(BlendMode::Layer),
        3 => Some(BlendMode::Multiply),
        4 => Some(BlendMode::Screen),
        5 => Some(BlendMode::Lighten),
        6 => Some(BlendMode::Darken),
        7 => Some(BlendMode::Difference),
        8 => Some(BlendMode::Add),
        9 => Some(BlendMode::Subtract),
        10 => Some(BlendMode::Invert),
        11 => Some(BlendMode::Alpha),
        12 => Some(BlendMode::Erase),
        13 => Some(BlendMode::Overlay),
        14 => Some(BlendMode::Hardlight),
        _ => None,
    }
}

pub(super) fn parse_swf_filter_list(
    r: &mut SwfSlice<'_>,
) -> (Vec<neoflash_core::FilterSpec>, bool) {
    use neoflash_core::{FilterSpec, MAX_OBJECT_FILTERS};
    let Some(count) = r.u8().map(usize::from) else {
        return (Vec::new(), true);
    };
    let mut filters = Vec::new();
    let mut unmodeled = false;

    for _ in 0..count {
        let Some(filter_id) = r.u8() else {
            unmodeled = true;
            break;
        };
        let parsed = match filter_id {
            0 => {
                // DropShadowFilter (23 bytes)
                let Some(rgba) = r.rgba() else {
                    unmodeled = true;
                    break;
                };
                let Some(bx) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(by) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(angle_rad) = r.i32().map(|v| f64::from(v) / 65536.0) else {
                    unmodeled = true;
                    break;
                };
                let Some(distance) = r
                    .i32()
                    .map(|v| (f64::from(v) / 65536.0).clamp(-255.0, 255.0))
                else {
                    unmodeled = true;
                    break;
                };
                let Some(strength) = r.fixed8().map(|v| v.clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(flags) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let color =
                    (u32::from(rgba[0]) << 16) | (u32::from(rgba[1]) << 8) | u32::from(rgba[2]);
                let alpha = (f64::from(rgba[3]) / 255.0).clamp(0.0, 1.0);
                let inner = (flags & 0x80) != 0;
                let knockout = (flags & 0x40) != 0;
                let composite_source = (flags & 0x20) != 0;
                let hide_object = !composite_source;
                let quality = (flags & 0x1F).clamp(1, 15);
                let angle = angle_rad.to_degrees().rem_euclid(360.0);
                Some(FilterSpec::DropShadow {
                    distance,
                    angle,
                    color,
                    alpha,
                    blur_x: bx,
                    blur_y: by,
                    strength,
                    quality,
                    inner,
                    knockout,
                    hide_object,
                })
            }
            1 => {
                // BlurFilter (9 bytes)
                let Some(bx) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(by) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(flags) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let passes = if (flags >> 3) != 0 {
                    flags >> 3
                } else {
                    flags & 0x1F
                };
                let quality = passes.clamp(1, 15);
                Some(FilterSpec::Blur {
                    blur_x: bx,
                    blur_y: by,
                    quality,
                })
            }
            2 => {
                // GlowFilter (15 bytes)
                let Some(rgba) = r.rgba() else {
                    unmodeled = true;
                    break;
                };
                let Some(bx) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(by) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(strength) = r.fixed8().map(|v| v.clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(flags) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let color =
                    (u32::from(rgba[0]) << 16) | (u32::from(rgba[1]) << 8) | u32::from(rgba[2]);
                let alpha = (f64::from(rgba[3]) / 255.0).clamp(0.0, 1.0);
                let inner = (flags & 0x80) != 0;
                let knockout = (flags & 0x40) != 0;
                if (flags & 0x20) == 0 {
                    unmodeled = true;
                }
                let quality = (flags & 0x1F).clamp(1, 15);
                Some(FilterSpec::Glow {
                    color,
                    alpha,
                    blur_x: bx,
                    blur_y: by,
                    strength,
                    quality,
                    inner,
                    knockout,
                })
            }
            3 => {
                // BevelFilter (27 bytes): ShadowColor (RGBA), HighlightColor (RGBA)
                let Some(s_rgba) = r.rgba() else {
                    unmodeled = true;
                    break;
                };
                let Some(h_rgba) = r.rgba() else {
                    unmodeled = true;
                    break;
                };
                let Some(bx) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(by) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(angle_rad) = r.i32().map(|v| f64::from(v) / 65536.0) else {
                    unmodeled = true;
                    break;
                };
                let Some(distance) = r
                    .i32()
                    .map(|v| (f64::from(v) / 65536.0).clamp(-255.0, 255.0))
                else {
                    unmodeled = true;
                    break;
                };
                let Some(strength) = r.fixed8().map(|v| v.clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(flags) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let shadow_color = (u32::from(s_rgba[0]) << 16)
                    | (u32::from(s_rgba[1]) << 8)
                    | u32::from(s_rgba[2]);
                let shadow_alpha = (f64::from(s_rgba[3]) / 255.0).clamp(0.0, 1.0);
                let highlight_color = (u32::from(h_rgba[0]) << 16)
                    | (u32::from(h_rgba[1]) << 8)
                    | u32::from(h_rgba[2]);
                let highlight_alpha = (f64::from(h_rgba[3]) / 255.0).clamp(0.0, 1.0);
                let inner = (flags & 0x80) != 0;
                let knockout = (flags & 0x40) != 0;
                if (flags & 0x20) == 0 {
                    unmodeled = true;
                }
                let on_top = (flags & 0x10) != 0;
                let placement = if on_top {
                    "full".to_owned()
                } else if inner {
                    "inner".to_owned()
                } else {
                    "outer".to_owned()
                };
                let quality = (flags & 0x0F).clamp(1, 15);
                let angle = angle_rad.to_degrees().rem_euclid(360.0);
                Some(FilterSpec::Bevel {
                    distance,
                    angle,
                    highlight_color,
                    highlight_alpha,
                    shadow_color,
                    shadow_alpha,
                    blur_x: bx,
                    blur_y: by,
                    strength,
                    quality,
                    placement,
                    knockout,
                })
            }
            4 | 7 => {
                // GradientGlowFilter (4) / GradientBevelFilter (7)
                let Some(num_colors) = r.u8().map(usize::from) else {
                    unmodeled = true;
                    break;
                };
                let mut raw_colors = Vec::with_capacity(num_colors);
                for _ in 0..num_colors {
                    let Some(rgba) = r.rgba() else {
                        unmodeled = true;
                        break;
                    };
                    raw_colors.push(rgba);
                }
                if raw_colors.len() != num_colors {
                    break;
                }
                let mut raw_ratios = Vec::with_capacity(num_colors);
                for _ in 0..num_colors {
                    let Some(rat) = r.u8() else {
                        unmodeled = true;
                        break;
                    };
                    raw_ratios.push(rat);
                }
                if raw_ratios.len() != num_colors {
                    break;
                }
                let Some(bx) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(by) = r.i32().map(|v| (f64::from(v) / 65536.0).clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(angle_rad) = r.i32().map(|v| f64::from(v) / 65536.0) else {
                    unmodeled = true;
                    break;
                };
                let Some(distance) = r
                    .i32()
                    .map(|v| (f64::from(v) / 65536.0).clamp(-255.0, 255.0))
                else {
                    unmodeled = true;
                    break;
                };
                let Some(strength) = r.fixed8().map(|v| v.clamp(0.0, 255.0)) else {
                    unmodeled = true;
                    break;
                };
                let Some(flags) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let inner = (flags & 0x80) != 0;
                let knockout = (flags & 0x40) != 0;
                if (flags & 0x20) == 0 {
                    unmodeled = true;
                }
                let on_top = (flags & 0x10) != 0;
                let placement = if on_top {
                    "full".to_owned()
                } else if inner {
                    "inner".to_owned()
                } else {
                    "outer".to_owned()
                };
                let quality = (flags & 0x0F).clamp(1, 15);
                let angle = angle_rad.to_degrees().rem_euclid(360.0);
                let mut stops: Vec<(u32, f64, u8)> = raw_colors
                    .into_iter()
                    .zip(raw_ratios)
                    .map(|(rgba, rat)| {
                        let c = (u32::from(rgba[0]) << 16)
                            | (u32::from(rgba[1]) << 8)
                            | u32::from(rgba[2]);
                        let a = (f64::from(rgba[3]) / 255.0).clamp(0.0, 1.0);
                        (c, a, rat)
                    })
                    .collect();
                stops.sort_by_key(|s| s.2);
                if stops.len() > 16 {
                    unmodeled = true;
                    stops.truncate(16);
                }
                if stops.is_empty() {
                    unmodeled = true;
                    stops.push((0x000000, 0.0, 0));
                    stops.push((0xFFFFFF, 1.0, 255));
                }
                let colors: Vec<u32> = stops.iter().map(|s| s.0).collect();
                let alphas: Vec<f64> = stops.iter().map(|s| s.1).collect();
                let ratios: Vec<u8> = stops.iter().map(|s| s.2).collect();
                if filter_id == 4 {
                    Some(FilterSpec::GradientGlow {
                        distance,
                        angle,
                        colors,
                        alphas,
                        ratios,
                        blur_x: bx,
                        blur_y: by,
                        strength,
                        quality,
                        placement,
                        knockout,
                    })
                } else {
                    Some(FilterSpec::GradientBevel {
                        distance,
                        angle,
                        colors,
                        alphas,
                        ratios,
                        blur_x: bx,
                        blur_y: by,
                        strength,
                        quality,
                        placement,
                        knockout,
                    })
                }
            }
            5 => {
                // ConvolutionFilter
                let Some(mx) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let Some(my) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let Some(div_bytes) = r.take(4) else {
                    unmodeled = true;
                    break;
                };
                let divisor = f64::from(f32::from_le_bytes(div_bytes.try_into().unwrap()));
                let Some(bias_bytes) = r.take(4) else {
                    unmodeled = true;
                    break;
                };
                let bias = f64::from(f32::from_le_bytes(bias_bytes.try_into().unwrap()));
                let cell_count = usize::from(mx) * usize::from(my);
                let mut matrix = Vec::with_capacity(cell_count);
                for _ in 0..cell_count {
                    let Some(mb) = r.take(4) else {
                        unmodeled = true;
                        break;
                    };
                    let val = f64::from(f32::from_le_bytes(mb.try_into().unwrap()));
                    if val.is_finite() {
                        if !(-65_536.0..=65_536.0).contains(&val) {
                            unmodeled = true;
                        }
                        matrix.push(val.clamp(-65_536.0, 65_536.0));
                    } else {
                        unmodeled = true;
                        matrix.push(0.0);
                    }
                }
                if matrix.len() != cell_count {
                    break;
                }
                let Some(rgba) = r.rgba() else {
                    unmodeled = true;
                    break;
                };
                let Some(flags) = r.u8() else {
                    unmodeled = true;
                    break;
                };
                let color =
                    (u32::from(rgba[0]) << 16) | (u32::from(rgba[1]) << 8) | u32::from(rgba[2]);
                let alpha = (f64::from(rgba[3]) / 255.0).clamp(0.0, 1.0);
                let clamp = (flags & 0x02) != 0;
                let preserve_alpha = (flags & 0x01) != 0;
                if (1..=15).contains(&mx) && (1..=15).contains(&my) {
                    let safe_divisor = if divisor.is_finite() && divisor != 0.0 {
                        if !(-65_536.0..=65_536.0).contains(&divisor) {
                            unmodeled = true;
                        }
                        divisor.clamp(-65_536.0, 65_536.0)
                    } else {
                        unmodeled = true;
                        1.0
                    };
                    let safe_bias = if bias.is_finite() {
                        if !(-65_536.0..=65_536.0).contains(&bias) {
                            unmodeled = true;
                        }
                        bias.clamp(-65_536.0, 65_536.0)
                    } else {
                        unmodeled = true;
                        0.0
                    };
                    Some(FilterSpec::Convolution {
                        matrix_x: mx,
                        matrix_y: my,
                        matrix,
                        divisor: safe_divisor,
                        bias: safe_bias,
                        preserve_alpha,
                        clamp,
                        color,
                        alpha,
                    })
                } else {
                    unmodeled = true;
                    None
                }
            }
            6 => {
                // ColorMatrixFilter (80 bytes = 20 x f32)
                let Some(raw) = r.take(80) else {
                    unmodeled = true;
                    break;
                };
                let mut matrix = [0.0f64; 20];
                for (i, chunk) in raw.as_chunks::<4>().0.iter().enumerate() {
                    let val = f64::from(f32::from_le_bytes(*chunk));
                    matrix[i] = if val.is_finite() {
                        if !(-10_000.0..=10_000.0).contains(&val) {
                            unmodeled = true;
                        }
                        val.clamp(-10_000.0, 10_000.0)
                    } else {
                        unmodeled = true;
                        0.0
                    };
                }
                Some(FilterSpec::ColorMatrix { matrix })
            }
            _ => {
                unmodeled = true;
                break;
            }
        };
        if let Some(f) = parsed {
            if filters.len() < MAX_OBJECT_FILTERS {
                filters.push(f);
            } else {
                unmodeled = true;
            }
        }
    }

    (filters, unmodeled)
}

fn recover_classic_tween_spans(keyframes: &mut Vec<Keyframe>) {
    if keyframes.len() < 2 {
        return;
    }
    // First mark all 1-frame step intervals of the same continuous instance as Linear tweens.
    for ki in 0..keyframes.len().saturating_sub(1) {
        let next_frame = keyframes[ki + 1].frame;
        let cur_frame = keyframes[ki].frame;
        if next_frame == cur_frame + 1
            && keyframes[ki].elements.len() == 1
            && keyframes[ki + 1].elements.len() == 1
            && keyframes[ki].elements[0].id == keyframes[ki + 1].elements[0].id
            && matches!(keyframes[ki].elements[0].kind, ElementKind::Instance { .. })
            && keyframes[ki].elements[0].transform != keyframes[ki + 1].elements[0].transform
        {
            keyframes[ki].tween = Some(Easing::Linear);
        }
    }

    // Now scan for multi-frame runs [start_idx ..= end_idx] (end_idx - start_idx >= 2)
    // where intermediate frames match a single Classic tween curve (Linear, EaseIn/Out, or Flash acceleration).
    let mut out = Vec::with_capacity(keyframes.len());
    let mut i = 0usize;
    while i < keyframes.len() {
        let mut run_end = i;
        while run_end + 1 < keyframes.len()
            && keyframes[run_end + 1].frame == keyframes[run_end].frame + 1
            && keyframes[run_end].elements.len() == 1
            && keyframes[run_end + 1].elements.len() == 1
            && keyframes[run_end].elements[0].id == keyframes[i].elements[0].id
            && keyframes[run_end + 1].elements[0].id == keyframes[i].elements[0].id
            && keyframes[run_end + 1].elements[0].kind == keyframes[i].elements[0].kind
            && keyframes[run_end + 1].elements[0].filters == keyframes[i].elements[0].filters
            && keyframes[run_end + 1].elements[0].blend_mode == keyframes[i].elements[0].blend_mode
            && (run_end == i
                || (keyframes[run_end].label.is_empty() && keyframes[run_end].sound.is_none()))
        {
            run_end += 1;
        }

        if run_end >= i + 2 {
            // Try fitting the longest prefix [i ..= end_cand] (or full run [i ..= run_end])
            if let Some(fitted_ease) = fit_classic_tween_easing(&keyframes[i..=run_end]) {
                let mut start_kf = keyframes[i].clone();
                start_kf.tween = Some(fitted_ease);
                out.push(start_kf);
                i = run_end;
                continue;
            }
        }

        out.push(keyframes[i].clone());
        i += 1;
    }
    *keyframes = out;
}

fn fit_classic_tween_easing(run: &[Keyframe]) -> Option<Easing> {
    if run.len() < 3 {
        return None;
    }
    let a = &run.first()?.elements.first()?.transform;
    let b = &run.last()?.elements.first()?.transform;
    let total_frames = f64::from(run.last()?.frame.saturating_sub(run.first()?.frame));
    if total_frames < 2.0 {
        return None;
    }

    // Check that start and end poses are actually distinct (not a stationary wiggle that happens to end at start).
    let dx = (b.x - a.x).abs();
    let dy = (b.y - a.y).abs();
    let dsx = (b.scale_x - a.scale_x).abs();
    let dsy = (b.scale_y - a.scale_y).abs();
    let drot = (b.rotation - a.rotation).abs();
    let dalpha = (b.alpha - a.alpha).abs();
    if dx < 1e-3 && dy < 1e-3 && dsx < 1e-4 && dsy < 1e-4 && drot < 1e-3 && dalpha < 1e-4 {
        return None;
    }

    let eval_candidate = |ease: Easing| -> Option<f64> {
        let mut max_norm_err = 0.0f64;
        for kf in &run[1..run.len() - 1] {
            let t = f64::from(kf.frame - run[0].frame) / total_frames;
            let p = neoflash_core::easing(t, ease);
            let cur = &kf.elements[0].transform;

            let ex = (cur.x - (a.x + (b.x - a.x) * p)).abs();
            let ey = (cur.y - (a.y + (b.y - a.y) * p)).abs();
            let esx = (cur.scale_x - (a.scale_x + (b.scale_x - a.scale_x) * p)).abs();
            let esy = (cur.scale_y - (a.scale_y + (b.scale_y - a.scale_y) * p)).abs();
            let erot = (cur.rotation - (a.rotation + (b.rotation - a.rotation) * p)).abs();
            let eskew = (cur.skew - (a.skew + (b.skew - a.skew) * p)).abs();
            let ealpha = (cur.alpha - (a.alpha + (b.alpha - a.alpha) * p)).abs();

            // Allow up to 0.15 px for integer-twip rounding, 0.015 for scale/alpha, 0.5 deg for rotation.
            if ex > 0.15
                || ey > 0.15
                || esx > 0.015
                || esy > 0.015
                || erot > 0.5
                || eskew > 0.5
                || ealpha > 0.015
            {
                return None;
            }
            for ci in 0..4 {
                let em = (cur.color_transform.multipliers[ci]
                    - (a.color_transform.multipliers[ci]
                        + (b.color_transform.multipliers[ci] - a.color_transform.multipliers[ci])
                            * p))
                    .abs();
                let eo = (cur.color_transform.offsets[ci]
                    - (a.color_transform.offsets[ci]
                        + (b.color_transform.offsets[ci] - a.color_transform.offsets[ci]) * p))
                    .abs();
                if em > 0.02 || eo > 2.0 {
                    return None;
                }
            }
            let norm = (ex / 0.15)
                .max(ey / 0.15)
                .max(esx / 0.015)
                .max(esy / 0.015)
                .max(erot / 0.5)
                .max(ealpha / 0.015);
            max_norm_err = max_norm_err.max(norm);
        }
        Some(max_norm_err)
    };

    if let Some(lin_err) = eval_candidate(Easing::Linear)
        && lin_err <= 0.45
    {
        return Some(Easing::Linear);
    }

    let mut best: Option<(f64, Easing)> =
        eval_candidate(Easing::Linear).map(|e| (e, Easing::Linear));
    for named in [Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut] {
        if let Some(err) = eval_candidate(named)
            && best.is_none_or(|(b_err, _)| err + 0.02 < b_err)
        {
            best = Some((err, named));
        }
    }
    for acc in -100..=100 {
        if acc == 0 {
            continue;
        }
        let cand = Easing::Flash {
            acceleration: f64::from(acc),
        };
        if let Some(err) = eval_candidate(cand)
            && best.is_none_or(|(b_err, _)| err + 0.01 < b_err)
        {
            best = Some((err, cand));
        }
    }

    best.map(|(_, ease)| match ease {
        Easing::Flash { acceleration } if (acceleration - (-100.0)).abs() < 1e-6 => Easing::EaseIn,
        Easing::Flash { acceleration } if (acceleration - 100.0).abs() < 1e-6 => Easing::EaseOut,
        other => other,
    })
}

fn attach_stream_sound(
    snapshots: &mut [FrameSnapshot],
    pending_sounds: &mut Vec<FrameSound>,
    start_frame: u32,
    fs: FrameSound,
) {
    if let Some(snap) = snapshots.get_mut(start_frame as usize) {
        snap.sounds.push(fs);
    } else {
        pending_sounds.push(fs);
    }
}

fn prepend_frame_script(timeline: &mut Timeline, frame: u32, lang: ScriptLanguage, code: String) {
    if frame >= timeline.frame_count {
        return;
    }
    if let Some(existing) = timeline.scripts.iter_mut().find(|s| s.frame == frame) {
        existing.script.source = format!("{code}\n\n{}", existing.script.source);
    } else {
        timeline.scripts.insert(
            0,
            FrameScript {
                layer: None,
                frame,
                script: Script {
                    language: lang,
                    source: code,
                },
            },
        );
    }
}

fn normalized_scene_ranges(
    meta: &[(u32, String)],
    total_frames: usize,
) -> Vec<(usize, usize, String)> {
    if meta.is_empty() || total_frames == 0 {
        return Vec::new();
    }
    let mut sorted: Vec<(usize, String)> = meta
        .iter()
        .filter_map(|(off, name)| {
            let idx = *off as usize;
            (idx < total_frames).then(|| {
                let clean = if name.trim().is_empty() {
                    "Scene".to_owned()
                } else {
                    name.trim().to_owned()
                };
                (idx, clean)
            })
        })
        .collect();
    sorted.sort_by_key(|(idx, _)| *idx);
    sorted.dedup_by_key(|(idx, _)| *idx);
    if sorted.first().is_none_or(|(idx, _)| *idx != 0) {
        sorted.insert(0, (0, "Scene 1".into()));
    }
    let mut out = Vec::with_capacity(sorted.len());
    for i in 0..sorted.len() {
        let start = sorted[i].0;
        let end = sorted.get(i + 1).map_or(total_frames, |(next, _)| *next);
        if start < end {
            out.push((start, end, sorted[i].1.clone()));
        }
    }
    out
}

fn is_valid_class_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && name.split('.').all(|part| {
            !part.is_empty()
                && part.chars().enumerate().all(|(i, c)| {
                    c == '_' || c == '$' || c.is_alphabetic() || (i > 0 && c.is_numeric())
                })
        })
}

fn char_symbol_id(characters: &HashMap<u16, SwfCharacter>, cid: u16) -> Option<Id> {
    match characters.get(&cid)? {
        SwfCharacter::GraphicSymbol { symbol_id, .. }
        | SwfCharacter::Button { symbol_id, .. }
        | SwfCharacter::Sprite { symbol_id, .. } => Some(symbol_id.clone()),
        SwfCharacter::InlineText {
            fallback_symbol_id, ..
        } => fallback_symbol_id.clone(),
        SwfCharacter::InlineVideo {
            fallback_symbol_id, ..
        } => Some(fallback_symbol_id.clone()),
    }
}

fn apply_linkage_and_abc(
    project: &mut Project,
    characters: &HashMap<u16, SwfCharacter>,
    exports: &[(u16, String)],
    symbol_classes: &[(u16, String)],
    abc_classes: Vec<RecoveredAs3Class>,
    _location: &str,
    _report: &mut ImportReport,
) {
    let mut pure_timeline_classes: HashMap<String, Vec<(u32, String)>> = HashMap::new();
    for cls in &abc_classes {
        if cls.is_pure_timeline_class {
            pure_timeline_classes.insert(
                cls.qualified_name.clone(),
                cls.timeline_frame_scripts.clone(),
            );
        }
    }

    let mut used_export_ids: HashSet<String> = HashSet::new();
    let mut used_exported_classes: HashSet<String> = HashSet::new();

    // 1. Apply AVM1 `ExportAssets`
    for (cid, raw_linkage) in exports {
        let clean: String = raw_linkage
            .chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect();
        if clean.is_empty() || !used_export_ids.insert(clean.clone()) {
            continue;
        }
        let Some(sym_id) = char_symbol_id(characters, *cid) else {
            continue;
        };
        if sym_id == project.root {
            continue;
        }
        if let Some(sym) = project.symbol_mut(&sym_id) {
            if sym.kind == SymbolKind::Graphic {
                sym.kind = SymbolKind::MovieClip;
            }
            sym.linkage_id = Some(clean.clone());
            // Rename generic `"Sprite N"` to the readable export identifier!
            if sym.name.starts_with("Sprite ") || sym.name.starts_with("Button ") {
                sym.name = clean;
            }
        }
    }

    // 2. Apply AVM2 `SymbolClass`
    let mut omitted_pure_classes: HashSet<String> = HashSet::new();
    for (cid, raw_class) in symbol_classes {
        if !is_valid_class_name(raw_class) {
            continue;
        }
        if *cid == 0 {
            if let Some(fscripts) = pure_timeline_classes.get(raw_class) {
                attach_root_as3_frame_scripts(project, fscripts);
                omitted_pure_classes.insert(raw_class.clone());
            } else if project.document_class.is_none() {
                project.document_class = Some(raw_class.clone());
            }
            continue;
        }

        let Some(sym_id) = char_symbol_id(characters, *cid) else {
            continue;
        };
        if sym_id == project.root {
            continue;
        }
        if let Some(fscripts) = pure_timeline_classes.get(raw_class) {
            if let Some(sym) = project.symbol_mut(&sym_id) {
                if sym.kind == SymbolKind::Graphic {
                    sym.kind = SymbolKind::MovieClip;
                }
                attach_as3_frame_scripts(&mut sym.timeline, fscripts);
            }
            omitted_pure_classes.insert(raw_class.clone());
            continue;
        }

        if !used_exported_classes.insert(raw_class.clone()) {
            continue;
        }
        if let Some(sym) = project.symbol_mut(&sym_id) {
            if sym.kind == SymbolKind::Graphic {
                sym.kind = SymbolKind::MovieClip;
            }
            sym.class_name = Some(raw_class.clone());
            if sym.linkage_id.is_none() && used_export_ids.insert(raw_class.clone()) {
                sym.linkage_id = Some(raw_class.clone());
            }
            let short = raw_class.rsplit('.').next().unwrap_or(raw_class);
            if sym.name.starts_with("Sprite ") || sym.name.starts_with("Button ") {
                sym.name = short.to_owned();
            }
        }
    }

    // Also handle Flash SWFs that omit `SymbolClass(0, ...MainTimeline)` when `MainTimeline` is a pure timeline class.
    for (qname, fscripts) in &pure_timeline_classes {
        if (qname.ends_with(".MainTimeline") || qname == "MainTimeline")
            && !omitted_pure_classes.contains(qname)
        {
            attach_root_as3_frame_scripts(project, fscripts);
            omitted_pure_classes.insert(qname.clone());
        }
    }

    // 3. Populate `project.sources` with decompiled `.as` files (excluding omitted auto-generated timeline classes).
    let mut used_paths_lower: HashSet<String> = project
        .sources
        .iter()
        .map(|u| u.path.to_lowercase())
        .collect();
    let mut total_src_bytes: usize = project.sources.iter().map(|u| u.source.len()).sum();
    for (idx, cls) in abc_classes.into_iter().enumerate() {
        if omitted_pure_classes.contains(&cls.qualified_name) {
            continue;
        }
        if cls.source.len() > 1_048_576
            || total_src_bytes + cls.source.len() > 16 * 1024 * 1024
            || project.sources.len() >= 4096
        {
            break;
        }
        let mut path = cls.source_path;
        if !used_paths_lower.insert(path.to_lowercase()) {
            path = format!("{}-{idx}.as", path.strip_suffix(".as").unwrap_or(&path));
            if !used_paths_lower.insert(path.to_lowercase()) {
                continue;
            }
        }
        total_src_bytes += cls.source.len();
        project.sources.push(SourceUnit {
            id: format!("swf-as3-src-{}", idx + 1),
            path,
            language: ScriptLanguage::ActionScript3,
            source: cls.source,
        });
    }
}

fn collect_placed_symbol_ids(
    root_snapshots: &[FrameSnapshot],
    symbols: &[Symbol],
    characters: &HashMap<u16, SwfCharacter>,
) -> HashSet<Id> {
    let mut placed = HashSet::new();
    for snap in root_snapshots {
        for slot in snap.slots.values() {
            if let Some(symbol_id) = char_symbol_id(characters, slot.character_id) {
                placed.insert(symbol_id);
            }
        }
    }
    for sym in symbols {
        for layer in &sym.timeline.layers {
            for kf in &layer.keyframes {
                for el in &kf.elements {
                    if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                        placed.insert(symbol_id.clone());
                    }
                }
            }
        }
    }
    placed
}

fn is_empty_carrier_sprite_symbol(sym: &Symbol) -> bool {
    sym.timeline.frame_count <= 1
        && sym.timeline.scripts.is_empty()
        && sym.timeline.layers.iter().all(|l| {
            l.keyframes
                .iter()
                .all(|kf| kf.elements.is_empty() && kf.sound.is_none())
        })
}

struct ReconstructedAs2Class {
    short_name: String,
    full_name: String,
    super_name: Option<String>,
    ctor: Option<(String, String)>,
    methods: Vec<(bool, String, String, String)>,
    fields: Vec<(bool, String, Option<String>)>,
}

fn split_top_level_avm1_chunks(src: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut brace_depth = 0usize;
    let mut in_str: Option<char> = None;
    let mut escaped = false;
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        cur.push(c);
        if let Some(q) = in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                in_str = None;
            }
            continue;
        }
        if c == '"' || c == '\'' {
            in_str = Some(c);
            continue;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            if let Some(star) = chars.next() {
                cur.push(star);
            }
            while let Some(cc) = chars.next() {
                cur.push(cc);
                if cc == '*' && chars.peek() == Some(&'/') {
                    if let Some(slash) = chars.next() {
                        cur.push(slash);
                    }
                    break;
                }
            }
            if brace_depth == 0 && chars.peek().is_none_or(|n| *n == '\n') {
                let trimmed = cur.trim();
                if !trimmed.is_empty() {
                    chunks.push(trimmed.to_owned());
                }
                cur.clear();
            }
            continue;
        }
        if c == '{' {
            brace_depth += 1;
        } else if c == '}' {
            brace_depth = brace_depth.saturating_sub(1);
            if brace_depth == 0 && chars.peek().is_none_or(|n| *n == '\n' || *n == ';') {
                if chars.peek() == Some(&';')
                    && let Some(semi) = chars.next()
                {
                    cur.push(semi);
                }
                let trimmed = cur.trim();
                if !trimmed.is_empty() {
                    chunks.push(trimmed.to_owned());
                }
                cur.clear();
            }
        } else if c == '\n' && brace_depth == 0 {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                chunks.push(trimmed.to_owned());
            }
            cur.clear();
        }
    }
    let rem = cur.trim();
    if !rem.is_empty() {
        chunks.push(rem.to_owned());
    }
    chunks
}

fn parse_fn_header_and_body(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix("function(")?;
    let close_paren = rest.find(") {")?;
    let params = rest[..close_paren].trim().to_owned();
    let after_open = &rest[close_paren + 3..];
    let body_raw = after_open
        .strip_suffix("};")
        .or_else(|| after_open.strip_suffix('}'))?;
    Some((params, dedent_four_spaces(body_raw)))
}

fn dedent_four_spaces(body: &str) -> String {
    let trimmed = body.trim_matches('\n');
    if trimmed.trim().is_empty() {
        return String::new();
    }
    trimmed
        .lines()
        .map(|line| line.strip_prefix("    ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn collect_this_field_idents_in_as2(code: &str, out: &mut std::collections::BTreeSet<String>) {
    let bytes = code.as_bytes();
    let mut i = 0usize;
    let mut in_str: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = Some(b);
            i += 1;
            continue;
        }
        if i + 5 < bytes.len()
            && &bytes[i..i + 5] == b"this."
            && (i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'$'))
        {
            let start = i + 5;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'$')
            {
                end += 1;
            }
            if end > start {
                // Skip method calls `this.foo(...)` — only record property accesses/assignments.
                let mut look = end;
                while look < bytes.len() && bytes[look].is_ascii_whitespace() {
                    look += 1;
                }
                if bytes.get(look) != Some(&b'(')
                    && let Ok(ident) = std::str::from_utf8(&bytes[start..end])
                {
                    out.insert(ident.to_owned());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

fn try_reconstruct_avm1_init_classes(
    src: &str,
    hint_qname: Option<&str>,
) -> Option<Vec<(String, String)>> {
    let chunks = split_top_level_avm1_chunks(src);
    if chunks.is_empty() {
        return None;
    }
    let mut classes: Vec<ReconstructedAs2Class> = Vec::new();
    let find_or_insert = |classes: &mut Vec<ReconstructedAs2Class>,
                          short_or_qname: &str,
                          hint: Option<&str>|
     -> Option<usize> {
        let clean = short_or_qname
            .strip_prefix("_global.")
            .unwrap_or(short_or_qname);
        if !is_valid_class_name(clean) {
            return None;
        }
        let short = clean.rsplit('.').next().unwrap_or(clean);
        if let Some(pos) = classes
            .iter()
            .position(|c| c.short_name == short || c.full_name == clean)
        {
            if clean.contains('.') && !classes[pos].full_name.contains('.') {
                classes[pos].full_name = clean.to_owned();
            }
            return Some(pos);
        }
        let full = if clean.contains('.') {
            clean.to_owned()
        } else if let Some(hq) = hint
            && (hq == short || hq.ends_with(&format!(".{short}")))
        {
            hq.to_owned()
        } else {
            short.to_owned()
        };
        classes.push(ReconstructedAs2Class {
            short_name: short.to_owned(),
            full_name: full,
            super_name: None,
            ctor: None,
            methods: Vec::new(),
            fields: Vec::new(),
        });
        Some(classes.len() - 1)
    };

    for chunk in chunks {
        if chunk.starts_with("var __reg") && chunk.ends_with(';') && !chunk.contains('=') {
            continue;
        }
        if chunk.starts_with("ASSetPropFlags(") && chunk.ends_with(");") {
            continue;
        }
        if chunk.starts_with("if (")
            && chunk.contains("_global.")
            && (chunk.contains("{}") || chunk.contains("new Object()"))
        {
            continue;
        }
        if let Some(inner) = chunk
            .strip_prefix("/* ")
            .and_then(|s| s.strip_suffix(" */"))
            && let Some((sub, sup)) = inner.split_once(" extends ")
        {
            let sub_clean = sub.trim().strip_prefix("_global.").unwrap_or(sub.trim());
            let sup_clean = sup.trim().strip_prefix("_global.").unwrap_or(sup.trim());
            if is_valid_class_name(sub_clean)
                && is_valid_class_name(sup_clean)
                && let Some(idx) = find_or_insert(&mut classes, sub_clean, hint_qname)
            {
                classes[idx].super_name = Some(sup_clean.to_owned());
                continue;
            }
            return None;
        }
        if let Some(rest) = chunk.strip_prefix("function ") {
            let open_paren = rest.find('(')?;
            let fn_name = rest[..open_paren].trim();
            if !is_valid_class_name(fn_name) || fn_name.contains('.') {
                return None;
            }
            let close_paren = rest[open_paren + 1..].find(") {")? + open_paren + 1;
            let params = rest[open_paren + 1..close_paren].trim().to_owned();
            let after_open = &rest[close_paren + 3..];
            let body_raw = after_open.strip_suffix('}')?;
            let idx = find_or_insert(&mut classes, fn_name, hint_qname)?;
            classes[idx].ctor = Some((params, dedent_four_spaces(body_raw)));
            continue;
        }
        // Handle `_global.<pkg>.<Class> = <Class>;` or `_global.<pkg>.<Class> = function(...) { ... };`
        if let Some(eq_pos) = chunk.find(" = ") {
            let lhs_raw = chunk[..eq_pos].trim();
            let rhs_raw = chunk[eq_pos + 3..].trim();
            let lhs = lhs_raw.strip_prefix("var ").map_or(lhs_raw, str::trim);
            if let Some(qname) = lhs.strip_prefix("_global.")
                && is_valid_class_name(qname)
            {
                if let Some((params, body)) = parse_fn_header_and_body(rhs_raw) {
                    let idx = find_or_insert(&mut classes, qname, hint_qname)?;
                    classes[idx].full_name = qname.to_owned();
                    classes[idx].ctor = Some((params, body));
                    continue;
                }
                if let Some(rhs_ident) = rhs_raw.strip_suffix(';') {
                    let rhs_clean = rhs_ident.trim();
                    let short = qname.rsplit('.').next().unwrap_or(qname);
                    if rhs_clean == short
                        && let Some(idx) = find_or_insert(&mut classes, qname, hint_qname)
                    {
                        classes[idx].full_name = qname.to_owned();
                        continue;
                    }
                }
            }
            // Prototype member: `<Target>.prototype.<member> = ...`
            if let Some((target_raw, member_raw)) = lhs.split_once(".prototype.") {
                let target = target_raw.strip_prefix("_global.").unwrap_or(target_raw);
                let member = member_raw.trim();
                if is_valid_class_name(target)
                    && is_valid_class_name(member)
                    && !member.contains('.')
                    && let Some(idx) = classes
                        .iter()
                        .position(|c| c.short_name == target || c.full_name == target)
                {
                    if let Some((params, body)) = parse_fn_header_and_body(rhs_raw) {
                        classes[idx]
                            .methods
                            .push((false, member.to_owned(), params, body));
                        continue;
                    }
                    if let Some(expr) = rhs_raw.strip_suffix(';') {
                        classes[idx].fields.push((
                            false,
                            member.to_owned(),
                            Some(expr.trim().to_owned()),
                        ));
                        continue;
                    }
                }
                return None;
            }
            // Static member: `<Target>.<member> = ...`
            if let Some((target_raw, member_raw)) = lhs.rsplit_once('.') {
                let target = target_raw.strip_prefix("_global.").unwrap_or(target_raw);
                let member = member_raw.trim();
                if member != "prototype"
                    && is_valid_class_name(target)
                    && is_valid_class_name(member)
                    && !member.contains('.')
                    && let Some(idx) = classes
                        .iter()
                        .position(|c| c.short_name == target || c.full_name == target)
                {
                    if let Some((params, body)) = parse_fn_header_and_body(rhs_raw) {
                        classes[idx]
                            .methods
                            .push((true, member.to_owned(), params, body));
                        continue;
                    }
                    if let Some(expr) = rhs_raw.strip_suffix(';') {
                        classes[idx].fields.push((
                            true,
                            member.to_owned(),
                            Some(expr.trim().to_owned()),
                        ));
                        continue;
                    }
                }
            }
        }
        return None;
    }

    if classes.is_empty() || classes.iter().any(|c| c.ctor.is_none()) {
        return None;
    }

    let mut out = Vec::with_capacity(classes.len());
    for cls in classes {
        let (ctor_params, ctor_body) = cls.ctor?;
        let mut declared_names: HashSet<String> = HashSet::new();
        for (_, m_name, _, _) in &cls.methods {
            declared_names.insert(m_name.clone());
        }
        for (_, f_name, _) in &cls.fields {
            declared_names.insert(f_name.clone());
        }
        let mut inferred_props = std::collections::BTreeSet::new();
        collect_this_field_idents_in_as2(&ctor_body, &mut inferred_props);
        for (is_static, _, _, m_body) in &cls.methods {
            if !*is_static {
                collect_this_field_idents_in_as2(m_body, &mut inferred_props);
            }
        }

        let mut buf = String::new();
        buf.push_str("dynamic class ");
        buf.push_str(&cls.full_name);
        if let Some(sup) = &cls.super_name {
            buf.push_str(" extends ");
            buf.push_str(sup);
        }
        buf.push_str(" {\n");
        for (is_static, f_name, f_init) in &cls.fields {
            buf.push_str(if *is_static {
                "    public static var "
            } else {
                "    public var "
            });
            buf.push_str(f_name);
            if let Some(init) = f_init {
                buf.push_str(" = ");
                buf.push_str(init);
            }
            buf.push_str(";\n");
        }
        for prop in inferred_props {
            if declared_names.contains(&prop) || prop.starts_with('_') && cls.super_name.is_some() {
                continue;
            }
            buf.push_str("    public var ");
            buf.push_str(&prop);
            buf.push_str(";\n");
        }
        buf.push_str("    public function ");
        buf.push_str(&cls.short_name);
        buf.push('(');
        buf.push_str(&ctor_params);
        buf.push_str(") {\n");
        if !ctor_body.is_empty() {
            for line in ctor_body.lines() {
                buf.push_str("        ");
                buf.push_str(line);
                buf.push('\n');
            }
        }
        buf.push_str("    }\n");
        for (is_static, m_name, m_params, m_body) in &cls.methods {
            buf.push_str(if *is_static {
                "    public static function "
            } else {
                "    public function "
            });
            buf.push_str(m_name);
            buf.push('(');
            buf.push_str(m_params);
            buf.push_str(") {\n");
            if !m_body.is_empty() {
                for line in m_body.lines() {
                    buf.push_str("        ");
                    buf.push_str(line);
                    buf.push('\n');
                }
            }
            buf.push_str("    }\n");
        }
        buf.push_str("}\n");
        out.push((cls.full_name, buf));
    }
    Some(out)
}

const AS2_FLASH_PACKAGE_IMPORTS: &[(&str, &str)] = &[
    ("BitmapData", "flash.display.BitmapData"),
    ("ExternalInterface", "flash.external.ExternalInterface"),
    ("BevelFilter", "flash.filters.BevelFilter"),
    ("BitmapFilter", "flash.filters.BitmapFilter"),
    ("BlurFilter", "flash.filters.BlurFilter"),
    ("ColorMatrixFilter", "flash.filters.ColorMatrixFilter"),
    ("ConvolutionFilter", "flash.filters.ConvolutionFilter"),
    (
        "DisplacementMapFilter",
        "flash.filters.DisplacementMapFilter",
    ),
    ("DropShadowFilter", "flash.filters.DropShadowFilter"),
    ("GlowFilter", "flash.filters.GlowFilter"),
    ("GradientBevelFilter", "flash.filters.GradientBevelFilter"),
    ("GradientGlowFilter", "flash.filters.GradientGlowFilter"),
    ("ColorTransform", "flash.geom.ColorTransform"),
    ("Matrix", "flash.geom.Matrix"),
    ("Point", "flash.geom.Point"),
    ("Rectangle", "flash.geom.Rectangle"),
    ("Transform", "flash.geom.Transform"),
    ("FileReference", "flash.net.FileReference"),
    ("FileReferenceList", "flash.net.FileReferenceList"),
    ("TextRenderer", "flash.text.TextRenderer"),
    ("Tween", "mx.transitions.Tween"),
];

fn extract_unqualified_as2_idents(source: &str) -> (HashSet<String>, HashSet<String>) {
    let mut referenced = HashSet::new();
    let mut locally_declared = HashSet::new();
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut in_str: Option<u8> = None;
    let mut prev_ident: Option<String> = None;
    let mut prev_was_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = Some(b);
            prev_ident = None;
            prev_was_dot = false;
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            if let Ok(ident) = std::str::from_utf8(&bytes[start..i]) {
                if !prev_was_dot {
                    referenced.insert(ident.to_owned());
                    if matches!(prev_ident.as_deref(), Some("var" | "function")) {
                        locally_declared.insert(ident.to_owned());
                    }
                }
                prev_ident = Some(ident.to_owned());
            }
            prev_was_dot = false;
            continue;
        }
        prev_was_dot = b == b'.';
        prev_ident = None;
        i += 1;
    }
    (referenced, locally_declared)
}

fn prepend_missing_as2_imports(
    source: &mut String,
    own_short_name: Option<&str>,
    available_imports: &[(String, String)],
) {
    let (referenced, locally_declared) = extract_unqualified_as2_idents(source);
    let mut header = String::new();
    for (short, qname) in available_imports {
        if own_short_name == Some(short.as_str()) {
            continue;
        }
        if !referenced.contains(short) || locally_declared.contains(short) {
            continue;
        }
        let import_stmt = format!("import {qname};");
        if source.contains(&import_stmt) {
            continue;
        }
        header.push_str(&import_stmt);
        header.push('\n');
    }
    if !header.is_empty() {
        header.push_str(source);
        *source = header;
    }
}

fn synthesize_avm1_imports_on_project(project: &mut Project) {
    let mut short_counts: HashMap<String, usize> = HashMap::new();
    let mut source_qnames: Vec<(usize, String, String)> = Vec::new();
    for (idx, unit) in project.sources.iter().enumerate() {
        if unit.language != ScriptLanguage::ActionScript2 {
            continue;
        }
        let qname = unit
            .path
            .trim_end_matches(".as")
            .replace('\\', "/")
            .trim_matches('/')
            .replace('/', ".");
        if !qname.contains('.') || !is_valid_class_name(&qname) {
            continue;
        }
        let short = qname.rsplit('.').next().unwrap_or(&qname).to_owned();
        *short_counts.entry(short.clone()).or_insert(0) += 1;
        source_qnames.push((idx, short, qname));
    }

    let mut available_imports: Vec<(String, String)> = AS2_FLASH_PACKAGE_IMPORTS
        .iter()
        .map(|(s, q)| ((*s).to_owned(), (*q).to_owned()))
        .collect();
    for (_, short, qname) in &source_qnames {
        if short_counts.get(short).copied() == Some(1)
            && !available_imports.iter().any(|(s, _)| s == short)
        {
            available_imports.push((short.clone(), qname.clone()));
        }
    }
    available_imports.sort_by(|a, b| a.1.cmp(&b.1));

    for unit in &mut project.sources {
        if unit.language == ScriptLanguage::ActionScript2 {
            let own_short = unit
                .path
                .trim_end_matches(".as")
                .rsplit(['/', '\\'])
                .next()
                .map(str::to_owned);
            prepend_missing_as2_imports(&mut unit.source, own_short.as_deref(), &available_imports);
        }
    }
    for sym in &mut project.symbols {
        for fs in &mut sym.timeline.scripts {
            if fs.script.language == ScriptLanguage::ActionScript2 {
                prepend_missing_as2_imports(&mut fs.script.source, None, &available_imports);
            }
        }
    }
}

fn attach_root_as3_frame_scripts(project: &mut Project, fscripts: &[(u32, String)]) {
    if project.scenes.len() > 1 {
        let mut ranges: Vec<(Id, u32, u32)> = Vec::with_capacity(project.scenes.len());
        let mut offset = 0u32;
        for scene_id in project.scenes.clone() {
            if let Some(sym) = project.symbol(&scene_id) {
                let len = sym.timeline.frame_count.max(1);
                ranges.push((scene_id, offset, offset.saturating_add(len)));
                offset = offset.saturating_add(len);
            }
        }
        for (scene_id, start, end) in ranges {
            let local_scripts: Vec<(u32, String)> = fscripts
                .iter()
                .filter(|(f, _)| *f >= start && *f < end)
                .map(|(f, code)| (*f - start, code.clone()))
                .collect();
            if !local_scripts.is_empty()
                && let Some(sym) = project.symbol_mut(&scene_id)
            {
                attach_as3_frame_scripts(&mut sym.timeline, &local_scripts);
            }
        }
    } else if let Some(root_sym) = project.symbol_mut(&project.root.clone()) {
        attach_as3_frame_scripts(&mut root_sym.timeline, fscripts);
    }
}

fn attach_as3_frame_scripts(timeline: &mut Timeline, fscripts: &[(u32, String)]) {
    for (frame, code) in fscripts {
        if *frame < timeline.frame_count && !code.trim().is_empty() {
            if let Some(existing) = timeline.scripts.iter_mut().find(|s| s.frame == *frame) {
                existing.script.language = ScriptLanguage::ActionScript3;
                existing.script.source.push_str("\n\n");
                existing.script.source.push_str(code);
            } else {
                timeline.scripts.push(FrameScript {
                    layer: None,
                    frame: *frame,
                    script: Script {
                        language: ScriptLanguage::ActionScript3,
                        source: code.clone(),
                    },
                });
            }
        }
    }
    timeline.scripts.sort_by_key(|s| s.frame);
}

fn embed_swf_provenance_and_source(
    project: &mut Project,
    container: &SwfContainer,
    inspection: &SwfInspection,
    mut resource_bytes_total: usize,
    location: &str,
    report: &mut ImportReport,
) {
    let raw = &container.raw_bytes;
    let fnv = fnv1a_64(raw);
    let prov_json = serde_json::json!({
        "format": "swf",
        "swf_version": container.swf_version,
        "compression": inspection.compression,
        "raw_bytes": raw.len(),
        "declared_file_length": container.declared_file_length,
        "fnv1a64": format!("{fnv:016x}"),
        "stage_bounds_twips": inspection.stage_bounds_twips,
        "frame_rate": inspection.frame_rate,
        "frame_count": inspection.frame_count,
        "as3_flag": inspection.as3_flag,
        "tags": inspection.tags,
    });
    if let Ok(prov_bytes) = serde_json::to_vec_pretty(&prov_json)
        && prov_bytes.len() <= MAX_RESOURCE_BYTES
        && project.resources.len() < MAX_RESOURCES
        && resource_bytes_total + prov_bytes.len() <= MAX_RESOURCE_TOTAL_BYTES
        && let Ok(unit) = ResourceUnit::from_bytes(
            "swf-provenance",
            "legacy/swf-provenance.json",
            "application/json",
            &prov_bytes,
        )
    {
        resource_bytes_total += prov_bytes.len();
        project.resources.push(unit);
    }

    // Embed original `legacy/source.swf` when <= 16 MiB and total resources remain <= 48 MiB
    // so base64 expansion stays safely under `MAX_PROJECT_JSON_BYTES` (128 MiB).
    let safe_embed_ceiling = 48 * 1024 * 1024;
    if !raw.is_empty()
        && raw.len() <= MAX_RESOURCE_BYTES
        && project.resources.len() < MAX_RESOURCES
        && resource_bytes_total + raw.len() <= safe_embed_ceiling
        && let Ok(unit) = ResourceUnit::from_bytes(
            "swf-original-source",
            "legacy/source.swf",
            "application/x-shockwave-flash",
            raw,
        )
    {
        project.resources.push(unit);
    } else if !raw.is_empty() {
        report.warning(
            "swf_source_not_embedded",
            location,
            format!(
                "Original SWF ({} bytes) exceeds single-resource (16 MiB) or document budget; provenance digest ({fnv:016x}) was recorded without embedding raw SWF bytes.",
                raw.len()
            ),
        );
    }
}

fn finalize_project_format_version(project: &mut Project) {
    project.format_version = 1;
    if project.has_program() {
        project.enable_program();
    }
    if !project.resources.is_empty() {
        project.format_version = project.format_version.max(3);
    }
    let uses_v4 = !project.library_folders.is_empty()
        || project.symbols.iter().any(|s| {
            !s.folder.is_empty() || s.timeline.layers.iter().any(|l| !l.properties.is_default())
        });
    if uses_v4 {
        project.format_version = project.format_version.max(4);
    }
    let uses_v5 = project.symbols.iter().any(|s| {
        s.timeline.layers.iter().any(|l| {
            l.properties.end_frame.is_some()
                || l.keyframes.iter().any(|k| {
                    matches!(k.tween, Some(Easing::Flash { .. }))
                        || k.elements.iter().any(|e| {
                            e.transform.skew != 0.0
                                || !e.transform.color_transform.is_identity()
                                || matches!(e.kind, ElementKind::PaintedPath { .. })
                        })
                })
        })
    });
    if uses_v5 {
        project.format_version = project.format_version.max(5);
    }
    project.upgrade_format_for_features();
}

fn populate_project_statistics(project: &Project, report: &mut ImportReport) {
    report.statistics.symbols = project.symbols.len();
    report.statistics.layers = project
        .symbols
        .iter()
        .map(|s| s.timeline.layers.len())
        .sum();
    report.statistics.keyframes = project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .map(|l| l.keyframes.len())
        .sum();
    report.statistics.elements = project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .flat_map(|l| &l.keyframes)
        .map(|k| k.elements.len())
        .sum();
    let timeline_scripts: usize = project
        .symbols
        .iter()
        .map(|s| s.timeline.scripts.len())
        .sum();
    let object_scripts: usize = project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .map(|e| e.scripts.len())
        .sum();
    report.statistics.scripts = timeline_scripts + object_scripts + project.sources.len();
}

fn parse_hex_rgb(hex: &str) -> Option<Color> {
    let s = hex.strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b, 255])
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::{AuthoredBitmapFill, BlendMode, FillRule, PathCommand};

    #[test]
    fn inline_single_use_dictionary_shape_preserves_placement_and_bitmap_paint() {
        let drawing = ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: 0.0, y: 0.0 },
                PathCommand::LineTo { x: 12.0, y: 0.0 },
                PathCommand::LineTo { x: 12.0, y: 8.0 },
                PathCommand::Close,
            ],
            fill_rule: FillRule::NonZero,
            fill: [255; 4],
            stroke: [0; 4],
            stroke_width: 0.0,
        };
        let shape = |id: &str| Symbol {
            id: id.into(),
            name: id.into(),
            folder: "Shapes".into(),
            kind: SymbolKind::Graphic,
            timeline: single_frame_timeline(
                id,
                vec![Element {
                    kind: drawing.clone(),
                    ..Default::default()
                }],
            ),
            class_name: None,
            linkage_id: None,
        };
        let mut single = shape("single");
        let frame = &mut single.timeline.layers[0].keyframes[0];
        let mut brush = AuthoredBitmapFill {
            element_id: frame.elements[0].id.clone(),
            resource_id: "gradient-texture".into(),
            matrix: [0.5, 0.1, -0.2, 1.5, 7.0, 2.0],
            repeat: false,
            smoothing: true,
        };
        frame.bitmap_fills.push(brush.clone());
        let shared = shape("shared");
        let mut linked = shape("linked");
        linked.linkage_id = Some("ExportedDrawing".into());
        let mut project = Project::blank();
        let placement = |id: &str, symbol_id: &str| Element {
            id: id.into(),
            name: format!("named-{id}"),
            kind: ElementKind::Instance {
                symbol_id: symbol_id.into(),
                playback: InstancePlayback::SingleFrame(0),
            },
            ..Default::default()
        };
        let mut first = placement("photo", "single");
        first.transform.x = 42.0;
        first.transform.rotation = 27.0;
        first.blend_mode = BlendMode::Multiply;
        let mut expected = vec![
            first,
            placement("copy-a", "shared"),
            placement("copy-b", "shared"),
            placement("export", "linked"),
        ];
        project.symbols[0].timeline.layers[0].keyframes[0].elements = expected.clone();
        expected[0].kind = drawing;
        brush.element_id.clone_from(&expected[0].id);

        // Exceed the real library limit by one. Shared and linked candidates appear first.
        project
            .symbols
            .extend([shared.clone(), linked.clone(), single]);
        let mut unused = shared.clone();
        unused.timeline.layers.clear();
        for i in project.symbols.len()..10_001 {
            unused.id = format!("unused-{i}");
            project.symbols.push(unused.clone());
        }
        let mut report = ImportReport {
            source: "fixture.swf".into(),
            format: crate::ImportFormat::Swf,
            version: None,
            can_import: true,
            statistics: Default::default(),
            diagnostics: Vec::new(),
            binary_fla: None,
            swf: None,
            swc: None,
        };
        inline_single_use_dictionary_shapes(&mut project, &mut report, "fixture.swf");

        assert_eq!(project.symbols.len(), 10_000);
        assert!(project.symbol("single").is_none());
        assert_eq!(project.symbol("shared"), Some(&shared));
        assert_eq!(project.symbol("linked"), Some(&linked));
        let frame = &project.symbols[0].timeline.layers[0].keyframes[0];
        assert_eq!(frame.elements, expected);
        assert_eq!(frame.bitmap_fills, [brush]);
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(report.diagnostics[0].code, "swf_inline_single_use_shapes");
    }

    #[test]
    fn io27_nested_button_in_sprite_and_sprite_in_button_materialize_and_missing_char_warns() {
        fn push_swf_tag(out: &mut Vec<u8>, code: u16, payload: &[u8]) {
            if payload.len() < 63 {
                let hdr = (code << 6) | (payload.len() as u16);
                out.extend_from_slice(&hdr.to_le_bytes());
            } else {
                let hdr = (code << 6) | 0x3F;
                out.extend_from_slice(&hdr.to_le_bytes());
                out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            }
            out.extend_from_slice(payload);
        }

        // Minimal DefineShape (tag 2) id=1: empty bounds (0x00) + 1 solid red fill + 4-edge box?
        // Even simpler: DefineEditText (tag 37) id=1 so character #1 is registered with a trivial byte header!
        // DefineEditText(id=1, bounds=0x00 (1 byte: nbits=0 => 5 bits 0 padded = 1 byte), flags=0x0000):
        let edit_text_1 = [1u8, 0, 0, 0, 0];

        // DefineButton (tag 7) id=2:
        //   button_id=2,
        //   record: flags=0x0F (Up|Over|Down|Hit), char_id=1, depth=1, identity matrix (0x00),
        //   end_records=0x00,
        //   AVM1 actions: ActionPush string "btn2_click", ActionTrace (0x26), End (0x00)
        let mut btn2 = Vec::new();
        btn2.extend_from_slice(&2u16.to_le_bytes());
        btn2.push(0x0F);
        btn2.extend_from_slice(&1u16.to_le_bytes());
        btn2.extend_from_slice(&1u16.to_le_bytes());
        btn2.push(0x00); // identity matrix
        btn2.push(0x00); // end button records
        let msg = b"btn2_click\0";
        btn2.push(0x96); // ActionPush
        btn2.extend_from_slice(&((1 + msg.len()) as u16).to_le_bytes());
        btn2.push(0x00); // type 0 = string
        btn2.extend_from_slice(msg);
        btn2.push(0x26); // ActionTrace
        btn2.push(0x00); // End actions

        // DefineSprite (tag 39) id=3:
        //   places Button #2 at depth 1 AND dangling undefined character #999 at depth 2, ShowFrame, End.
        let mut spr3_tags = Vec::new();
        // PlaceObject2 (tag 26): flags=0x06 (HasMatrix | HasCharacter), depth=1, char_id=2, matrix=0x00
        let mut po_btn = Vec::new();
        po_btn.push(0x06);
        po_btn.extend_from_slice(&1u16.to_le_bytes());
        po_btn.extend_from_slice(&2u16.to_le_bytes());
        po_btn.push(0x00);
        push_swf_tag(&mut spr3_tags, 26, &po_btn);

        let mut po_dangling = Vec::new();
        po_dangling.push(0x06);
        po_dangling.extend_from_slice(&2u16.to_le_bytes());
        po_dangling.extend_from_slice(&999u16.to_le_bytes());
        po_dangling.push(0x00);
        push_swf_tag(&mut spr3_tags, 26, &po_dangling);

        push_swf_tag(&mut spr3_tags, 1, &[]); // ShowFrame
        push_swf_tag(&mut spr3_tags, 0, &[]); // End

        let mut spr3 = Vec::new();
        spr3.extend_from_slice(&3u16.to_le_bytes());
        spr3.extend_from_slice(&1u16.to_le_bytes()); // frame_count = 1
        spr3.extend_from_slice(&spr3_tags);

        // DefineButton (tag 7) id=4 placing Sprite #3 (Sprite-in-Button):
        let mut btn4 = Vec::new();
        btn4.extend_from_slice(&4u16.to_le_bytes());
        btn4.push(0x0F);
        btn4.extend_from_slice(&3u16.to_le_bytes()); // char_id = 3 (Sprite 3)
        btn4.extend_from_slice(&1u16.to_le_bytes());
        btn4.push(0x00);
        btn4.push(0x00);
        btn4.push(0x00);

        // Root tags: DefineEditText(1), DefineButton(2), DefineSprite(3), DefineButton(4), PlaceObject2(3 at d1), PlaceObject2(4 at d2), ShowFrame, End
        let mut root_tags = Vec::new();
        push_swf_tag(&mut root_tags, 37, &edit_text_1);
        push_swf_tag(&mut root_tags, 7, &btn2);
        push_swf_tag(&mut root_tags, 39, &spr3);
        push_swf_tag(&mut root_tags, 7, &btn4);
        let mut po_spr3 = vec![0x06];
        po_spr3.extend_from_slice(&1u16.to_le_bytes());
        po_spr3.extend_from_slice(&3u16.to_le_bytes());
        po_spr3.push(0x00);
        push_swf_tag(&mut root_tags, 26, &po_spr3);
        let mut po_btn4 = vec![0x06];
        po_btn4.extend_from_slice(&2u16.to_le_bytes());
        po_btn4.extend_from_slice(&4u16.to_le_bytes());
        po_btn4.push(0x00);
        push_swf_tag(&mut root_tags, 26, &po_btn4);
        push_swf_tag(&mut root_tags, 1, &[]);
        push_swf_tag(&mut root_tags, 0, &[]);

        // SWF8 FWS header: "FWS", version=8, file_length, RECT(nbits=0 => 0x00), fps=24.0 (0x00, 24), frame_count=1
        let mut swf = Vec::new();
        swf.extend_from_slice(b"FWS\x08");
        swf.extend_from_slice(&0u32.to_le_bytes()); // patched below
        swf.push(0x00); // empty stage RECT (5 zero bits padded to 1 byte)
        swf.extend_from_slice(&[0x00, 24]); // 24.0 fps
        swf.extend_from_slice(&1u16.to_le_bytes()); // 1 frame
        swf.extend_from_slice(&root_tags);
        let len = swf.len() as u32;
        swf[4..8].copy_from_slice(&len.to_le_bytes());

        let tmp = std::env::temp_dir().join(format!("neoflash-io27-{}.swf", std::process::id()));
        std::fs::write(&tmp, &swf).unwrap();
        let (project, report) = crate::import_project_with_report(&tmp).expect("import io27 SWF");
        let _ = std::fs::remove_file(&tmp);
        project.validate().expect("imported project validates");

        let btn2_sym = project
            .symbols
            .iter()
            .find(|s| s.name == "Button 2")
            .expect("Button 2 symbol exists");
        let spr3_sym = project
            .symbols
            .iter()
            .find(|s| s.name == "Sprite 3")
            .expect("Sprite 3 symbol exists");
        let btn4_sym = project
            .symbols
            .iter()
            .find(|s| s.name == "Button 4")
            .expect("Button 4 symbol exists");

        // Sprite 3 must contain the nested Button 2 placement AND its Click handler script!
        let placed_btn2 = spr3_sym
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
            .find(|el| matches!(&el.kind, ElementKind::Instance { symbol_id, .. } if symbol_id == &btn2_sym.id))
            .expect("Button 2 must be materialized inside Sprite 3");
        assert!(
            placed_btn2
                .scripts
                .iter()
                .any(|s| s.script.source.contains("btn2_click")),
            "Button 2 instance scripts must attach inside Sprite 3: {:?}",
            placed_btn2.scripts
        );

        // Button 4 must contain the nested Sprite 3 placement!
        let has_spr3_in_btn4 = btn4_sym
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
            .any(|el| matches!(&el.kind, ElementKind::Instance { symbol_id, .. } if symbol_id == &spr3_sym.id));
        assert!(
            has_spr3_in_btn4,
            "Sprite 3 must be materialized inside Button 4"
        );

        // Dangling character #999 at Sprite 3 depth 2 must emit a located `swf_missing_character` warning!
        assert!(
            report.diagnostics.iter().any(|d| {
                d.code == "swf_missing_character" && d.location.contains("swf-sym-3:depth-2")
            }),
            "expected located swf_missing_character diagnostic, got {:?}",
            report.diagnostics
        );
    }
}
