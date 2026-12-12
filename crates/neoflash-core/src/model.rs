use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub use crate::timeline_video::{
    ExternalVideoAsset, VideoDeploymentMode, VideoManifestEntry, VideoSourceSpec,
    collect_external_video_assets, inspect_video_deployment, resolve_video_resource_source,
    resolve_video_source, strip_non_embedded_video_bytes, timeline_video_sources,
    validate_external_video_path, validate_progressive_video_url, video_manifest_entries,
};

mod appearance;
mod keyframe_and_element;
mod project_features;

pub use appearance::*;
pub use keyframe_and_element::*;
pub use project_features::*;
pub type Color = [u8; 4];
pub type Id = String;

/// Compound-path filling, matching the Canvas/SVG spellings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    #[serde(rename = "nonzero")]
    NonZero,
    #[serde(rename = "evenodd")]
    EvenOdd,
}

/// Absolute coordinates in the element's local space. Each contour begins with
/// MoveTo; drawing after Close requires another MoveTo. Open contours are
/// implicitly closed for filling, but remain open when stroked.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PathCommand {
    MoveTo {
        x: f64,
        y: f64,
    },
    LineTo {
        x: f64,
        y: f64,
    },
    QuadraticTo {
        cx: f64,
        cy: f64,
        x: f64,
        y: f64,
    },
    CubicTo {
        cx1: f64,
        cy1: f64,
        cx2: f64,
        cy2: f64,
        x: f64,
        y: f64,
    },
    Close,
}

/// Only used for editor-created entities; serialized identity survives round trips.
pub fn new_id(prefix: &str) -> Id {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let mut used = allocated_ids().lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let id = format!("{prefix}-{}", COUNTER.fetch_add(1, Ordering::Relaxed));
        if used.insert(id.clone()) {
            return id;
        }
    }
}

fn allocated_ids() -> &'static Mutex<HashSet<Id>> {
    static USED: OnceLock<Mutex<HashSet<Id>>> = OnceLock::new();
    USED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Register imported identities so future editor allocations cannot collide.
pub(crate) fn reserve_ids(project: &Project) {
    let mut used = allocated_ids().lock().unwrap_or_else(|e| e.into_inner());
    used.extend(project.collect_all_ids());
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub format_version: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub background: Color,
    pub root: Id,
    pub symbols: Vec<Symbol>,
    /// Portable library organization, including folders that are currently empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_folders: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SourceUnit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<crate::ResourceUnit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_class: Option<String>,
    /// Ordered scene timelines (MovieClip symbol IDs) played one after another as
    /// the main timeline. Empty means one scene, `root`; otherwise the first scene
    /// is `root`. Scene symbols are not library items and are never instantiated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<Id>,
    /// Authoritative project script language (`R-102`, document version 6). `None` in
    /// pre-`R-102` documents, where the editor resolves `infer_script_language()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_language: Option<ScriptLanguage>,
    /// Whether scripts written in `script_language`'s VM-compatible language (`AS1 ↔ AS2`,
    /// `JS ↔ TS`) are also compiled with a warning instead of skipped (`R-102`, default `true`).
    #[serde(default = "bool_true", skip_serializing_if = "is_true")]
    pub also_compile_compatible_scripts: bool,
}

/// A logical project file. Compilation resolves paths within this snapshot and
/// never reads arbitrary filesystem paths from authored source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceUnit {
    pub id: Id,
    pub path: String,
    pub language: ScriptLanguage,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Symbol {
    pub id: Id,
    pub name: String,
    /// Slash-separated logical library path; empty means the library root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    pub kind: SymbolKind,
    pub timeline: Timeline,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    /// Explicit runtime export identifier, independent of the library name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linkage_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    MovieClip,
    Graphic,
    Button,
}

/// Maximum supported frame count on a single [`Timeline`] (`1..=1_000_000`, `ED-12`).
pub const MAX_TIMELINE_FRAMES: u32 = 1_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub frame_count: u32,
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub scripts: Vec<FrameScript>,
    /// Authoring-only ruler guides of this timeline (document version 6). Never evaluated or
    /// published; HTML5 export strips them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guides: Vec<Guide>,
}

impl Timeline {
    /// Maximum supported frame count on a single timeline (`1..=1_000_000`, `ED-12`).
    pub const MAX_FRAMES: u32 = MAX_TIMELINE_FRAMES;
}

/// Direction of a ruler guide. A horizontal guide is a line at `y = position`, a vertical guide a
/// line at `x = position`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuideAxis {
    Horizontal,
    Vertical,
}

/// A ruler guide in timeline coordinates (stage pixels from the scene's top-left corner, or from a
/// symbol's registration point).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub axis: GuideAxis,
    pub position: f64,
}

impl Guide {
    /// Largest number of guides one timeline may hold.
    pub const LIMIT: usize = 1000;
    /// Largest absolute guide position in stage pixels.
    pub const MAX_POSITION: f64 = 1.0e6;
    /// First document version that may contain guides.
    pub const FORMAT_VERSION: u32 = 6;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: Id,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub keyframes: Vec<Keyframe>,
    #[serde(default, skip_serializing_if = "LayerProperties::is_default")]
    pub properties: LayerProperties,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerRole {
    #[default]
    Normal,
    Guide,
    Mask,
    Folder,
}

/// Geometric masks preserve legacy fill silhouettes. Alpha masks composite the
/// source's painted opacity, including gradients and decoded bitmap pixels.
/// Luminance masks weight coverage by BT.709 relative luminance (`0.2126 R + 0.7152 G + 0.0722 B`)
/// multiplied by painted opacity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskMode {
    #[default]
    Geometry,
    Alpha,
    Luminance,
}
impl MaskMode {
    pub const ALL: [Self; 3] = [Self::Geometry, Self::Alpha, Self::Luminance];

    pub fn is_geometry(&self) -> bool {
        *self == Self::Geometry
    }

    pub fn uses_paint_coverage(&self) -> bool {
        matches!(self, Self::Alpha | Self::Luminance)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Geometry => "Geometry",
            Self::Alpha => "Alpha",
            Self::Luminance => "Luminance",
        }
    }
}

/// Authoring relationships use document IDs, never row positions or UI paths.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LayerProperties {
    /// Exclusive authored exposure end; absent in legacy documents means the
    /// containing timeline's end. Zero is an empty layer, not a hidden key store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_frame: Option<u32>,
    #[serde(default)]
    pub role: LayerRole,
    /// The source Flash publish profile includes this layer even with its authoring eye off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publish_when_hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Id>,
    /// Applies to a Mask layer's source, never to its linked target layers.
    #[serde(default, skip_serializing_if = "MaskMode::is_geometry")]
    pub mask_mode: MaskMode,
    /// When true on a Mask layer, target layers are visible outside the mask coverage
    /// (`1 - coverage`) instead of inside (`coverage`), matching After Effects Inverted masks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mask_invert: bool,
    #[serde(default)]
    pub outline: bool,
    /// Authoring-only RGB; None uses the stable layer palette without changing
    /// older documents or published artwork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline_color: Option<[u8; 3]>,
    #[serde(default)]
    pub collapsed: bool,
    /// Authoring groups share selection/transforms without creating a runtime
    /// display object or changing the authored stacking order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<AuthoringGroup>,
    /// Guide layer (same timeline) whose first stroke is the motion path for
    /// classic tweens on this layer. The guide itself is never published artwork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_guide: Option<Id>,
    /// Layer-level blend mode (AE / Animate CC style). Elements on this layer with
    /// `BlendMode::Normal` inherit the layer's blend mode during evaluation.
    #[serde(default, skip_serializing_if = "BlendMode::is_normal")]
    pub blend_mode: BlendMode,
    /// When enabled, symbol instances on this layer synchronize their internal timeline to the
    /// parent timeline frame (`0`-based `frame` + `First frame` offset) rather than resetting at
    /// each placement span start — matching After Effects layer cropping / trim behavior.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sync_timeline: bool,
    /// Optional 9-slice scaling grid `[x, y, width, height]` in symbol coordinates (format 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale9_grid: Option<[f64; 4]>,
    /// Layer Z-depth offset from the stage plane (`0.0`); positive is farther from the camera,
    /// negative is closer, producing parallax when a timeline camera moves or zooms (format 9).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub z_depth: f64,
    /// When true, locks this layer (such as a HUD overlay) to the camera viewport so camera pan,
    /// zoom and rotation do not displace it (format 9).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attach_to_camera: bool,
    /// Layer-level display filters applied to all content on this layer (Flash CS5.5+ / Animate,
    /// format 11). Element-level filters remain a format-7 feature.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<crate::FilterSpec>,
    /// Optional symmetric link to a partner layer (e.g. linked Video + Audio montage tracks,
    /// format 12). Linked layers split, trim, move and ripple-edit together until unlinked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_layer: Option<Id>,
}

impl Symbol {
    /// 9-slice scaling grid `[x, y, width, height]` stored on this symbol's primary layer.
    pub fn scale9_grid(&self) -> Option<[f64; 4]> {
        self.timeline
            .layers
            .iter()
            .find_map(|l| l.properties.scale9_grid)
    }

    /// Set or clear the 9-slice scaling grid `[x, y, width, height]` on this symbol.
    pub fn set_scale9_grid(&mut self, grid: Option<[f64; 4]>) {
        for layer in &mut self.timeline.layers {
            layer.properties.scale9_grid = None;
        }
        if let Some(first) = self.timeline.layers.first_mut() {
            first.properties.scale9_grid = grid;
        }
    }
}

impl Timeline {
    /// Runtime-navigable labels (`Name` and `Anchor`, excluding `Comment` and legacy `//` comments)
    /// in authored order (layer order, then keyframe order) with zero-based frame indices.
    pub fn navigable_labels(&self) -> Vec<(&str, u32)> {
        self.layers
            .iter()
            .flat_map(|layer| &layer.keyframes)
            .filter(|key| key.is_navigable_label())
            .map(|key| (key.label.as_str(), key.frame))
            .collect()
    }

    /// Remap all internal layer, group, and element IDs on this timeline using `fresh_id`,
    /// plus optional `symbol_map` (`ElementKind::Instance`) and `resource_map` (`sound`, `video`,
    /// `bitmap_fills`, `ElementKind::Bitmap`) (`T-259` / `T-260`).
    ///
    /// Preserves element identity across keyframes on the same layer and updates every layer
    /// (`parent`, `mask`, `motion_guide`, `linked_layer`, `groups`) and keyframe element-ID
    /// side-table (`motion_tracks`, `motion_keys`, `instance_overrides`, `bitmap_fills`,
    /// `asset_warps`, `element_parents`, `controller_elements`, `ik_armatures`, `ik_joint_specs`,
    /// `ik_skins`, `appearances`, `extended_accessibility`, `vector_effects`).
    pub fn remap_internal_ids(
        &mut self,
        mut fresh_id: impl FnMut(&str) -> Id,
        symbol_map: Option<&std::collections::BTreeMap<Id, Id>>,
        resource_map: Option<&std::collections::BTreeMap<Id, Id>>,
    ) {
        let mut layer_map = std::collections::HashMap::with_capacity(self.layers.len());
        for layer in &self.layers {
            layer_map.insert(layer.id.clone(), fresh_id("lyr"));
        }
        for script in &mut self.scripts {
            script.layer = script
                .layer
                .as_ref()
                .and_then(|id| layer_map.get(id).cloned());
        }
        for layer in &mut self.layers {
            let mut elem_map = std::collections::HashMap::new();
            for kf in &layer.keyframes {
                for el in &kf.elements {
                    elem_map
                        .entry(el.id.clone())
                        .or_insert_with(|| fresh_id("el"));
                }
                for arm in &kf.ik_armatures {
                    elem_map
                        .entry(arm.id.clone())
                        .or_insert_with(|| fresh_id("ik"));
                    for bone in &arm.bones {
                        elem_map
                            .entry(bone.id.clone())
                            .or_insert_with(|| fresh_id("bone"));
                    }
                }
            }
            if let Some(lid) = layer_map.get(&layer.id) {
                layer.id = lid.clone();
            }
            layer.properties.parent = layer
                .properties
                .parent
                .as_ref()
                .and_then(|id| layer_map.get(id).cloned());
            layer.properties.mask = layer
                .properties
                .mask
                .as_ref()
                .and_then(|id| layer_map.get(id).cloned());
            layer.properties.motion_guide = layer
                .properties
                .motion_guide
                .as_ref()
                .and_then(|id| layer_map.get(id).cloned());
            layer.properties.linked_layer = layer
                .properties
                .linked_layer
                .as_ref()
                .and_then(|id| layer_map.get(id).cloned());
            for group in &mut layer.properties.groups {
                group.id = fresh_id("grp");
                for member in &mut group.members {
                    if let Some(eid) = elem_map.get(member) {
                        *member = eid.clone();
                    }
                }
            }
            for kf in &mut layer.keyframes {
                kf.remap_all_ids(&elem_map, symbol_map, resource_map);
            }
        }
    }

    /// Remap referenced `ResourceUnit` IDs across `sound`, `video`, `bitmap_fills`, and
    /// `ElementKind::Bitmap` (`T-259` / `T-260`).
    pub fn remap_resource_ids(&mut self, resource_map: &std::collections::HashMap<Id, Id>) {
        for layer in &mut self.layers {
            for kf in &mut layer.keyframes {
                if let Some(snd) = &mut kf.sound
                    && let Some(rid) = resource_map.get(&snd.resource)
                {
                    snd.resource = rid.clone();
                }
                if let Some(vid) = &mut kf.video
                    && let Some(rid) = resource_map.get(&vid.resource)
                {
                    vid.resource = rid.clone();
                }
                for bf in &mut kf.bitmap_fills {
                    if let Some(rid) = resource_map.get(&bf.resource_id) {
                        bf.resource_id = rid.clone();
                    }
                }
                for el in &mut kf.elements {
                    if let ElementKind::Bitmap { resource_id, .. } = &mut el.kind
                        && let Some(rid) = resource_map.get(resource_id)
                    {
                        *resource_id = rid.clone();
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthoringGroup {
    pub id: Id,
    pub name: String,
    pub members: Vec<Id>,
}
impl Project {
    /// Remove obsolete authoring selection links after destructive edits. Artwork,
    /// runtime identities and scripts are never changed by this housekeeping.
    pub fn prune_authoring_groups(&mut self) {
        for layer in self.symbols.iter_mut().flat_map(|s| &mut s.timeline.layers) {
            let members: std::collections::HashSet<_> = layer
                .keyframes
                .iter()
                .flat_map(|k| &k.elements)
                .map(|e| e.id.as_str())
                .collect();
            layer.properties.groups.retain_mut(|group| {
                let before_len = group.members.len();
                group.members.retain(|id| members.contains(id.as_str()));
                !group.members.is_empty() && !(before_len > 1 && group.members.len() == 1)
            });
        }
    }

    /// Assign fresh symbol, layer, group, element, and optionally resource IDs across the entire
    /// project while preserving every cross-reference (`root`, `scenes`, `Instance.symbol`,
    /// keyframe side-tables, and resource links) (`T-260`).
    pub fn freshen_all_ids(&mut self, remap_resources: bool, mut fresh_id: impl FnMut(&str) -> Id) {
        let mut sym_map = std::collections::BTreeMap::new();
        for sym in &self.symbols {
            sym_map.insert(sym.id.clone(), fresh_id("sym"));
        }
        let res_map = if remap_resources {
            let mut m = std::collections::BTreeMap::new();
            for res in &mut self.resources {
                let next = fresh_id("res");
                m.insert(res.id.clone(), next.clone());
                res.id = next;
            }
            Some(m)
        } else {
            None
        };
        if let Some(next_root) = sym_map.get(&self.root).cloned() {
            self.root = next_root;
        }
        for scene in &mut self.scenes {
            if let Some(next_scene) = sym_map.get(scene) {
                *scene = next_scene.clone();
            }
        }
        for sym in &mut self.symbols {
            if let Some(next_id) = sym_map.get(&sym.id) {
                sym.id = next_id.clone();
            }
            sym.timeline
                .remap_internal_ids(&mut fresh_id, Some(&sym_map), res_map.as_ref());
        }
    }
}
impl Project {
    /// Document features introduced with format 6 (scenes, tween kinds, motion and ruler guides,
    /// frame sounds, and explicit project script language / foreign-script policy).
    pub fn uses_format_6(&self) -> bool {
        !self.scenes.is_empty()
            || self.script_language.is_some()
            || !self.also_compile_compatible_scripts
            || self.symbols.iter().any(|s| !s.timeline.guides.is_empty())
            || self
                .symbols
                .iter()
                .flat_map(|s| &s.timeline.layers)
                .any(|layer| {
                    layer.properties.motion_guide.is_some()
                        || layer.keyframes.iter().any(|k| {
                            !k.tween_kind.is_classic()
                                || k.keyed_properties.is_some()
                                || k.orient_to_path
                                || k.sound.is_some()
                        })
                })
    }

    /// Drop motion-guide links whose guide layer was deleted or is no longer a guide.
    pub fn prune_motion_guides(&mut self) {
        for symbol in &mut self.symbols {
            let guides: HashSet<Id> = symbol
                .timeline
                .layers
                .iter()
                .filter(|l| l.properties.role == LayerRole::Guide)
                .map(|l| l.id.clone())
                .collect();
            let linkable: std::collections::HashSet<Id> = symbol
                .timeline
                .layers
                .iter()
                .filter(|l| l.properties.role != LayerRole::Folder)
                .map(|l| l.id.clone())
                .collect();
            for layer in &mut symbol.timeline.layers {
                if layer.properties.role != LayerRole::Normal
                    || layer
                        .properties
                        .motion_guide
                        .as_ref()
                        .is_some_and(|id| !guides.contains(id))
                {
                    layer.properties.motion_guide = None;
                }
                if layer.properties.role == LayerRole::Folder
                    || layer
                        .properties
                        .linked_layer
                        .as_ref()
                        .is_some_and(|id| id == &layer.id || !linkable.contains(id))
                {
                    layer.properties.linked_layer = None;
                }
            }
        }
    }

    /// Pin legacy layerless (`layer: None`) frame scripts across symbols whenever an edit would
    /// otherwise shift their inferred authoring row onto a newly added, reordered, unhidden, or
    /// newly keyframed higher layer while the previous row still holds its ordinary keyframe.
    pub fn pin_displaced_frame_script_layers(&mut self, before: &Project) {
        for symbol in &mut self.symbols {
            if let Some(old_symbol) = before.symbol(&symbol.id) {
                symbol
                    .timeline
                    .pin_displaced_frame_script_layers(&old_symbol.timeline);
            }
        }
    }

    /// Remove frame scripts whose explicitly owning layer was deleted or became a folder. This is
    /// layer content: it must never be silently reassigned to a neighboring row. A script may
    /// remain owned by an existing layer without an exact key, in which case its marker is shown
    /// on the ruler until the key exists again.
    pub fn prune_frame_script_layers(&mut self) {
        for symbol in &mut self.symbols {
            let valid: HashSet<Id> = symbol
                .timeline
                .layers
                .iter()
                .filter(|layer| layer.properties.role != LayerRole::Folder)
                .map(|layer| layer.id.clone())
                .collect();
            symbol.timeline.scripts.retain(|script| {
                script
                    .layer
                    .as_ref()
                    .is_none_or(|layer| valid.contains(layer))
            });
        }
    }

    /// Raise the format version after an edit that uses a newer document feature.
    pub fn upgrade_format_for_features(&mut self) {
        // A higher version includes all earlier features. Skip scans for gates the
        // document already satisfies, including all lower gates after the first match.
        if self.format_version < 16 && self.uses_format_16() {
            self.format_version = 16;
        }
        if self.format_version < 15 && self.uses_format_15() {
            self.format_version = 15;
        }
        if self.format_version < 14 && self.uses_format_14() {
            self.format_version = 14;
        }
        if self.format_version < 13 && self.uses_format_13() {
            self.format_version = 13;
        }
        if self.format_version < 12 && self.uses_format_12() {
            self.format_version = 12;
        }
        if self.format_version < 11 && self.uses_format_11() {
            self.format_version = 11;
        }
        if self.format_version < 10 && self.uses_format_10() {
            self.format_version = 10;
        }
        if self.format_version < 9 && self.uses_format_9() {
            self.format_version = 9;
        }
        if self.format_version < 8 && self.uses_format_8() {
            self.format_version = 8;
        }
        if self.format_version < 7 && self.uses_format_7() {
            self.format_version = 7;
        }
        if self.format_version < 6 && self.uses_format_6() {
            self.format_version = 6;
        }
        if self.format_version < 5 && self.uses_format_5() {
            self.format_version = 5;
        }
        if self.format_version < 4
            && (!self.library_folders.is_empty()
                || self.symbols.iter().any(|s| {
                    !s.folder.is_empty()
                        || s.timeline.layers.iter().any(|l| !l.properties.is_default())
                }))
        {
            self.format_version = 4;
        }
        if self.format_version < 3 && !self.resources.is_empty() {
            self.format_version = 3;
        }
        if self.format_version < 2 && self.has_program() {
            self.format_version = 2;
        }
    }

    /// Vector mesh paints (`ElementVectorEffects.vector_mesh`), persisted IK joint specs / Bind
    /// shape skins (`Keyframe.{ik_joint_specs, ik_skins}`), and `Ragged`/`Stipple`/`Hatched`
    /// pattern stroke brushes (`T-501`, format 16).
    pub fn uses_format_16(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.layers)
            .flat_map(|layer| &layer.keyframes)
            .any(|key| {
                !key.ik_joint_specs.is_empty()
                    || !key.ik_skins.is_empty()
                    || key.vector_effects.iter().any(|fx| fx.vector_mesh.is_some())
                    || key.appearances.iter().any(|app| {
                        app.entries.iter().any(|entry| {
                            matches!(
                                entry,
                                AppearancePaintEntry::Stroke {
                                    pattern_brush: Some(
                                        PatternBrushKind::Ragged { .. }
                                            | PatternBrushKind::Stipple { .. }
                                            | PatternBrushKind::Hatched { .. }
                                    ),
                                    ..
                                }
                            )
                        })
                    })
            })
    }

    pub fn uses_format_5(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|s| &s.timeline.layers)
            .any(|layer| {
                layer.properties.end_frame.is_some()
                    || layer.keyframes.iter().any(|k| {
                        matches!(k.tween, Some(Easing::Flash { .. }))
                            || k.property_eases
                                .iter()
                                .any(|(_, e)| matches!(e, Easing::Flash { .. }))
                            || k.elements.iter().any(|el| {
                                el.transform.skew != 0.0
                                    || !el.transform.color_transform.is_identity()
                                    || matches!(el.kind, ElementKind::PaintedPath { .. })
                            })
                    })
            })
    }

    pub fn uses_format_15(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.layers)
            .any(|layer| layer.properties.publish_when_hidden)
    }

    /// Resolve publish visibility on a disposable export copy for formats without an editor eye.
    pub fn apply_publish_layer_visibility(&mut self) {
        for layer in self
            .symbols
            .iter_mut()
            .flat_map(|symbol| &mut symbol.timeline.layers)
        {
            layer.visible = layer.published_visible();
            layer.properties.publish_when_hidden = false;
        }
    }

    /// Per-instance symbol behavior overrides (`Element.instance_behavior`) and Classic Flash
    /// keyframe label types (`Keyframe.label_type` = `Comment` | `Anchor`) (format 14).
    pub fn uses_format_14(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.layers)
            .flat_map(|layer| &layer.keyframes)
            .any(|key| {
                !key.label_type.is_default()
                    || key
                        .elements
                        .iter()
                        .any(|element| element.instance_behavior.is_some())
            })
    }

    /// Explicit authoring ownership of frame scripts by layer (format 13).
    pub fn uses_format_13(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.scripts)
            .any(|script| script.layer.is_some())
    }

    /// Timeline-video out-point trims and linked montage layers (format 12).
    ///
    /// The fields are optional so documents without an authored out-point or linked montage track
    /// remain readable by format-9/11 implementations. A document that stores either feature must
    /// advertise the newer format so an older writer cannot silently discard it on save.
    pub fn uses_format_12(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.layers)
            .any(|layer| {
                layer.properties.linked_layer.is_some()
                    || layer.keyframes.iter().any(|key| {
                        key.video
                            .as_ref()
                            .is_some_and(|video| video.end_offset_ms.is_some())
                    })
            })
    }

    /// Layer/keyframe display-filter stacks and non-embedded timeline-video deployment (format 11).
    pub fn uses_format_11(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.layers)
            .any(|layer| {
                !layer.properties.filters.is_empty()
                    || layer.keyframes.iter().any(|key| {
                        !key.filters.is_empty()
                            || key
                                .video
                                .as_ref()
                                .is_some_and(|video| video.uses_non_embedded_deployment())
                    })
            })
            || self.resources.iter().any(|resource| {
                (resource.is_video() && resource.data_base64.is_empty())
                    || resource
                        .video_source
                        .as_ref()
                        .is_some_and(|vs| !vs.deployment.is_embedded())
            })
    }

    /// Object-scoped Motion Tween settings and property keys (format 10).
    pub fn uses_format_10(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.layers)
            .flat_map(|layer| &layer.keyframes)
            .any(|key| !key.motion_tracks.is_empty() || key.motion_keys.is_some())
    }

    /// Explicit painted-alpha/luminance/inverted timeline masks, per-resource audio/bitmap export
    /// settings, classic tween rotation/scale controls, roving keyframes, 9-slice guides,
    /// variable-width stroke profiles, bitmap fills, instance property overrides, asset warp rigs,
    /// camera/depth/parenting/IK rigs, and appearance/modifier stacks (format 9).
    pub fn uses_format_9(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|s| &s.timeline.layers)
            .any(|layer| {
                !layer.properties.mask_mode.is_geometry()
                    || layer.properties.mask_invert
                    || layer.properties.scale9_grid.is_some()
                    || layer.properties.z_depth != 0.0
                    || layer.properties.attach_to_camera
                    || layer.keyframes.iter().any(|k| {
                        k.classic_rotate_turns > 0
                            || !k.classic_rotate_dir.is_default()
                            || !k.tween_scale
                            || k.roving
                            || !k.instance_overrides.is_empty()
                            || !k.bitmap_fills.is_empty()
                            || !k.asset_warps.is_empty()
                            || k.camera.is_some()
                            || !k.element_parents.is_empty()
                            || !k.controller_elements.is_empty()
                            || !k.ik_armatures.is_empty()
                            || !k.appearances.is_empty()
                            || k.video.is_some()
                            || !k.extended_accessibility.is_empty()
                            || !k.vector_effects.is_empty()
                            || !k.property_expressions.is_empty()
                            || k.perspective_grid.is_some()
                            || k.work_area.is_some()
                            || !k.markers.is_empty()
                            || k.elements.iter().any(|e| {
                                matches!(
                                    e.transform.primitive,
                                    Some(
                                        PrimitiveOptions::Scale9Grid(_)
                                            | PrimitiveOptions::StrokeProfile(_)
                                    )
                                )
                            })
                    })
            })
            || self.resources.iter().any(|r| {
                r.audio_export.as_ref().is_some_and(|e| !e.is_default())
                    || r.bitmap_export.as_ref().is_some_and(|e| !e.is_default())
                    || r.video_source.is_some()
            })
    }

    /// Editable spatial motion curves, classic guide endpoint snapping, layer blend modes and
    /// timeline-synchronized layers (format 8).
    pub fn uses_format_8(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|s| &s.timeline.layers)
            .any(|l| {
                !l.properties.blend_mode.is_normal()
                    || l.properties.sync_timeline
                    || l.keyframes.iter().any(|k| {
                        k.motion_path.is_some()
                            || (k.snap_to_guide && k.tween_kind == TweenKind::Classic)
                    })
            })
    }

    /// Document features introduced with format 7 (parametric Rectangle/Oval options, custom
    /// authoring transformation points, Bounce/Elastic and per-property eases, motion sync/snap
    /// options, custom stereo sound envelopes or trim points, and authored element display
    /// filters/blending/visibility).
    pub fn uses_format_7(&self) -> bool {
        self.symbols
            .iter()
            .flat_map(|s| &s.timeline.layers)
            .any(|l| {
                l.keyframes.iter().any(|k| {
                    matches!(k.tween, Some(Easing::Bounce | Easing::Elastic))
                        || !k.property_eases.is_empty()
                        || !k.shape_hints.is_empty()
                        || k.sync_symbols
                        || k.snap_to_guide
                        || k.sound.as_ref().is_some_and(|s| {
                            s.effect == SoundEffect::Custom
                                || s.envelope.is_some()
                                || s.in_point.is_some()
                                || s.out_point.is_some()
                        })
                        || k.elements.iter().any(|e| {
                            e.transform.pivot.is_some()
                                || e.transform.primitive.is_some()
                                || !e.visible
                                || e.cache_as_bitmap
                                || !e.blend_mode.is_normal()
                                || !e.filters.is_empty()
                                || e.merge
                        })
                })
            })
    }

    /// Scene timelines in play order; a document without scenes has one, `root`.
    pub fn scene_ids(&self) -> Vec<Id> {
        if self.scenes.is_empty() {
            vec![self.root.clone()]
        } else {
            self.scenes.clone()
        }
    }

    pub fn is_scene(&self, id: &str) -> bool {
        id == self.root || self.scenes.iter().any(|scene| scene == id)
    }
}

impl LayerProperties {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassicRotateDirection {
    #[default]
    Auto,
    None,
    Cw,
    Ccw,
}

impl ClassicRotateDirection {
    pub const ALL: [Self; 4] = [Self::Auto, Self::None, Self::Cw, Self::Ccw];

    pub fn is_default(&self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::None => "None",
            Self::Cw => "CW",
            Self::Ccw => "CCW",
        }
    }
}

/// Classic Flash keyframe label classification (`Name`, `Comment`, `Anchor`; format 14).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameLabelType {
    #[default]
    Name,
    Comment,
    Anchor,
}

impl FrameLabelType {
    pub const ALL: [Self; 3] = [Self::Name, Self::Comment, Self::Anchor];

    pub fn is_default(&self) -> bool {
        matches!(self, Self::Name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Comment => "Comment",
            Self::Anchor => "Anchor",
        }
    }
}

/// Per-instance override of a child element inside a Symbol instance on a Keyframe (format 9).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InstancePropertyOverride {
    /// ID or name of the Symbol instance element on this keyframe.
    pub instance_id: Id,
    /// Name of the target child element inside the referenced symbol.
    pub target_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<u32>,
}

/// Authored bitmap fill with an affine FillTransform matrix attached to a shape element (format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuthoredBitmapFill {
    pub element_id: Id,
    pub resource_id: Id,
    /// Affine matrix `[a, b, c, d, tx, ty]` mapping bitmap pixel coordinates to local path space.
    pub matrix: [f64; 6],
    #[serde(default = "bool_true", skip_serializing_if = "is_true")]
    pub repeat: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smoothing: bool,
}

const fn one_f64() -> f64 {
    1.0
}
fn is_one_f64(v: &f64) -> bool {
    (*v - 1.0).abs() <= 1e-9
}
const fn default_warp_subdivisions() -> u8 {
    4
}
fn is_default_warp_subdivisions(v: &u8) -> bool {
    *v == 4
}
const fn default_focal_length() -> f64 {
    1000.0
}
fn is_default_focal_length(v: &f64) -> bool {
    (*v - 1000.0).abs() <= 1e-6
}

const fn bool_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}
