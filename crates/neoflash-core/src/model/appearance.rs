//! Asset warp rigs, 3D/camera poses, IK armatures, vector styles, and multi-paint appearances.

use super::*;

/// Pin constraint mode in an `AssetWarpRig` (T-112, format 9).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpPinKind {
    /// Movable and rotatable deformer pin.
    #[default]
    Open,
    /// Locked anchor pin that holds surrounding geometry near its rest position.
    Fixed,
}

/// Editable deformation pin in element-local coordinates (T-112, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarpPin {
    pub id: Id,
    #[serde(default)]
    pub kind: WarpPinKind,
    pub rest_pos: [f64; 2],
    pub pos: [f64; 2],
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f64,
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub stiffness: f64,
}

impl WarpPin {
    pub const MAX_PINS: usize = 64;
}

/// Serializable Asset Warp rig attached to a vector or bitmap element on a Keyframe (T-112, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetWarpRig {
    pub element_id: Id,
    pub pins: Vec<WarpPin>,
    #[serde(
        default = "default_warp_subdivisions",
        skip_serializing_if = "is_default_warp_subdivisions"
    )]
    pub envelop_subdivisions: u8,
}

/// 2D camera pose authored on a keyframe (T-113, format 9).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraPose {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub x: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub y: f64,
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub zoom: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f64,
    #[serde(
        default = "default_focal_length",
        skip_serializing_if = "is_default_focal_length"
    )]
    pub focal_length: f64,
    #[serde(default, skip_serializing_if = "crate::ColorTransform::is_identity")]
    pub color_transform: crate::ColorTransform,
}

impl Default for CameraPose {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
            rotation: 0.0,
            focal_length: 1000.0,
            color_transform: crate::ColorTransform::default(),
        }
    }
}

/// Parent-child hierarchy link between two elements on the same keyframe (T-113, format 9).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementParentLink {
    pub child_id: Id,
    pub parent_id: Id,
}

/// One bone in a bounded Inverse Kinematics (IK) armature (T-113, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IkBone {
    pub id: Id,
    pub element_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_bone_id: Option<Id>,
    pub length: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_angle: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_angle: Option<f64>,
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub stiffness: f64,
}

impl IkBone {
    pub const MAX_BONES: usize = 64;
}

/// Bounded IK armature rig on a keyframe solved deterministically via CCD (T-113, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IkArmature {
    pub id: Id,
    pub name: String,
    pub bones: Vec<IkBone>,
    pub effector_bone_id: Id,
    pub target_pos: [f64; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pole_pos: Option<[f64; 2]>,
}

/// Named global colour swatch linked across document elements (T-114).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSwatch {
    pub id: Id,
    pub name: String,
    pub color: Color,
}

/// Named reusable vector appearance style (T-114).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorStyle {
    pub id: Id,
    pub name: String,
    pub fill: Color,
    pub stroke: Color,
    pub stroke_width: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<VectorModifier>,
}

/// Pattern or art brush applied along a stroke contour (T-114, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PatternBrushKind {
    DashPattern {
        dash: f64,
        gap: f64,
    },
    ArtStretch {
        stamp_commands: Vec<PathCommand>,
        nominal_length: f64,
    },
    PatternRepeat {
        tile_commands: Vec<PathCommand>,
        spacing: f64,
    },
    Ragged {
        wavelength: f64,
        amplitude: f64,
    },
    Stipple {
        dot_size: f64,
        spacing: f64,
    },
    Hatched {
        spacing: f64,
        angle_deg: f64,
    },
}

/// Ordered fill or stroke entry in an element's appearance stack (T-114, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppearancePaintEntry {
    Fill {
        color: Color,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<crate::GradientPaint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swatch_id: Option<Id>,
        #[serde(default)]
        offset: [f64; 2],
        #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
        opacity: f64,
    },
    Stroke {
        color: Color,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<crate::GradientPaint>,
        width: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swatch_id: Option<Id>,
        #[serde(default, skip_serializing_if = "is_zero")]
        offset_distance: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern_brush: Option<PatternBrushKind>,
        #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
        opacity: f64,
    },
}

/// Non-destructive vector modifier in an element's appearance stack (T-114, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum VectorModifier {
    OffsetContour {
        delta: f64,
    },
    LiveCorners {
        radius: f64,
    },
    Mirror {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis_x: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis_y: Option<f64>,
    },
    Repeater {
        copies: u32,
        offset_x: f64,
        offset_y: f64,
        #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
        scale_step: f64,
        #[serde(default, skip_serializing_if = "is_zero")]
        rotation_step: f64,
    },
}

/// Text on Path or multi-column Area Text flow binding (T-114, format 9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TextPathBinding {
    PathText {
        path_commands: Vec<PathCommand>,
        #[serde(default, skip_serializing_if = "is_zero")]
        start_offset: f64,
    },
    AreaText {
        bounds: [f64; 4],
        #[serde(default = "FrameSound::one")]
        columns: u32,
        #[serde(default, skip_serializing_if = "is_zero")]
        gutter: f64,
    },
}

/// Editable appearance stack, linked style, vector modifiers, and text-path binding for an element (T-114, format 9).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ElementAppearance {
    pub element_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_swatch_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_swatch_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<AppearancePaintEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<VectorModifier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_binding: Option<TextPathBinding>,
}

impl VectorStyle {
    /// Replace the style-owned part of an appearance while preserving unrelated text bindings.
    ///
    /// A linked Graphic Style owns its paints and path modifiers. Keeping this conversion here
    /// ensures the editor, authored evaluation, and exporters all observe the same stack instead
    /// of updating only the element's legacy primary paint fields.
    pub fn apply_to_appearance(&self, appearance: &mut ElementAppearance) {
        appearance.fill_swatch_id = None;
        appearance.stroke_swatch_id = None;
        appearance.entries = vec![
            AppearancePaintEntry::Fill {
                color: self.fill,
                gradient: None,
                swatch_id: None,
                offset: [0.0, 0.0],
                opacity: 1.0,
            },
            AppearancePaintEntry::Stroke {
                color: self.stroke,
                gradient: None,
                width: self.stroke_width,
                swatch_id: None,
                offset_distance: 0.0,
                pattern_brush: None,
                opacity: 1.0,
            },
        ];
        appearance.modifiers = self.modifiers.clone();
    }

    pub(super) fn apply_to_element(&self, element: &mut Element) -> bool {
        match &mut element.kind {
            ElementKind::Rectangle {
                fill,
                stroke,
                stroke_width,
                ..
            }
            | ElementKind::Ellipse {
                fill,
                stroke,
                stroke_width,
                ..
            }
            | ElementKind::Path {
                fill,
                stroke,
                stroke_width,
                ..
            } => {
                *fill = self.fill;
                *stroke = self.stroke;
                *stroke_width = self.stroke_width;
                true
            }
            ElementKind::PaintedPath {
                fill,
                stroke,
                stroke_width,
                fill_gradient,
                stroke_gradient,
                ..
            } => {
                *fill = self.fill;
                *stroke = self.stroke;
                *stroke_width = self.stroke_width;
                *fill_gradient = None;
                *stroke_gradient = None;
                true
            }
            _ => false,
        }
    }
}

fn appearance_source_color_from_effective(effective: Color, entry_opacity: &mut f64) -> Color {
    let mut source = effective;
    let opacity = if entry_opacity.is_finite() {
        entry_opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let effective_alpha = f64::from(effective[3]);
    if opacity <= f64::EPSILON {
        *entry_opacity = 1.0;
    } else {
        let source_alpha = effective_alpha / opacity;
        if source_alpha <= 255.0 {
            *entry_opacity = opacity;
            source[3] = source_alpha.round().clamp(0.0, 255.0) as u8;
            return source;
        }
        // The requested visible alpha cannot be represented at the old opacity. Preserve the
        // visible Properties value exactly and raise the entry opacity only as far as necessary.
        *entry_opacity = (effective_alpha / 255.0).clamp(0.0, 1.0);
        source[3] = 255;
        return source;
    }
    source
}

struct VectorElementPaints {
    fill: Color,
    fill_gradient: Option<crate::GradientPaint>,
    stroke: Color,
    stroke_gradient: Option<crate::GradientPaint>,
    stroke_width: f64,
}

fn vector_element_paints(kind: &ElementKind) -> Option<VectorElementPaints> {
    match kind {
        ElementKind::Rectangle {
            fill,
            stroke,
            stroke_width,
            ..
        }
        | ElementKind::Ellipse {
            fill,
            stroke,
            stroke_width,
            ..
        }
        | ElementKind::Path {
            fill,
            stroke,
            stroke_width,
            ..
        } => Some(VectorElementPaints {
            fill: *fill,
            fill_gradient: None,
            stroke: *stroke,
            stroke_gradient: None,
            stroke_width: *stroke_width,
        }),
        ElementKind::PaintedPath {
            fill,
            stroke,
            fill_gradient,
            stroke_gradient,
            stroke_width,
            ..
        } => Some(VectorElementPaints {
            fill: *fill,
            fill_gradient: fill_gradient.clone(),
            stroke: *stroke,
            stroke_gradient: stroke_gradient.clone(),
            stroke_width: *stroke_width,
        }),
        _ => None,
    }
}

impl ElementAppearance {
    /// Mirror direct Properties paint edits into the primary entries of a stored Appearance stack.
    /// Other paints, offsets, opacity, modifiers, and text bindings remain untouched.
    pub fn sync_primary_paints_from_kinds(
        &mut self,
        before: &ElementKind,
        after: &ElementKind,
    ) -> bool {
        let Some(old) = vector_element_paints(before) else {
            return false;
        };
        let Some(new) = vector_element_paints(after) else {
            return false;
        };

        let fill_changed = old.fill != new.fill || old.fill_gradient != new.fill_gradient;
        let stroke_paint_changed =
            old.stroke != new.stroke || old.stroke_gradient != new.stroke_gradient;
        let stroke_width_changed = (old.stroke_width - new.stroke_width).abs() > f64::EPSILON;
        let stroke_changed = stroke_paint_changed || stroke_width_changed;
        if fill_changed {
            self.fill_swatch_id = None;
            let index = self
                .entries
                .iter()
                .position(|entry| {
                    matches!(entry, AppearancePaintEntry::Fill { opacity, .. } if *opacity > 0.0)
                })
                .or_else(|| {
                    self.entries
                        .iter()
                        .position(|entry| matches!(entry, AppearancePaintEntry::Fill { .. }))
                });
            if let Some(index) = index {
                if let AppearancePaintEntry::Fill {
                    color,
                    gradient,
                    swatch_id,
                    opacity,
                    ..
                } = &mut self.entries[index]
                {
                    *color = appearance_source_color_from_effective(new.fill, opacity);
                    *gradient = new.fill_gradient;
                    *swatch_id = None;
                }
            } else {
                self.entries.insert(
                    0,
                    AppearancePaintEntry::Fill {
                        color: new.fill,
                        gradient: new.fill_gradient,
                        swatch_id: None,
                        offset: [0.0, 0.0],
                        opacity: 1.0,
                    },
                );
            }
        }
        if stroke_changed {
            let index = self
                .entries
                .iter()
                .position(|entry| {
                    matches!(entry, AppearancePaintEntry::Stroke { opacity, .. } if *opacity > 0.0)
                })
                .or_else(|| {
                    self.entries
                        .iter()
                        .position(|entry| matches!(entry, AppearancePaintEntry::Stroke { .. }))
                });
            if let Some(index) = index {
                if let AppearancePaintEntry::Stroke {
                    color,
                    gradient,
                    width,
                    swatch_id,
                    opacity,
                    ..
                } = &mut self.entries[index]
                {
                    if stroke_paint_changed {
                        self.stroke_swatch_id = None;
                        *color = appearance_source_color_from_effective(new.stroke, opacity);
                        *gradient = new.stroke_gradient;
                        *swatch_id = None;
                    }
                    if stroke_width_changed {
                        *width = new.stroke_width;
                    }
                }
            } else {
                let swatch_id = if stroke_paint_changed {
                    self.stroke_swatch_id = None;
                    None
                } else {
                    self.stroke_swatch_id.clone()
                };
                self.entries.push(AppearancePaintEntry::Stroke {
                    color: new.stroke,
                    gradient: new.stroke_gradient,
                    width: new.stroke_width,
                    swatch_id,
                    offset_distance: 0.0,
                    pattern_brush: None,
                    opacity: 1.0,
                });
            }
        }
        fill_changed || stroke_changed
    }
}

/// An object-specific spatial-path override on a Motion Tween track (format 10).
///
/// Absence of an override keeps the legacy keyframe-level `motion_path`. `Disabled`
/// is therefore distinct from absence: it lets one object opt out of a legacy shared
/// path without changing the other objects on the layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MotionPathOverride {
    Disabled,
    Path { commands: Vec<PathCommand> },
}

/// Sparse object-specific settings for one object in a Motion Tween span (format 10).
///
/// Every optional field falls back to the corresponding legacy setting on the span's
/// start keyframe. `property_eases: Some(vec![])` explicitly removes inherited
/// per-property overrides for this object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionTrackOverride {
    pub element_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub easing: Option<Easing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub property_eases: Option<Vec<(TweenProperty, Easing)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orient_to_path: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snap_to_guide: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_symbols: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_path: Option<MotionPathOverride>,
}

impl MotionTrackOverride {
    pub fn new(element_id: impl Into<Id>) -> Self {
        Self {
            element_id: element_id.into(),
            easing: None,
            property_eases: None,
            orient_to_path: None,
            snap_to_guide: None,
            sync_symbols: None,
            motion_path: None,
        }
    }

    pub fn is_noop(&self) -> bool {
        self.easing.is_none()
            && self.property_eases.is_none()
            && self.orient_to_path.is_none()
            && self.snap_to_guide.is_none()
            && self.sync_symbols.is_none()
            && self.motion_path.is_none()
    }
}

/// Properties keyed for one object on a Motion Tween property keyframe (format 10).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionPropertyKey {
    pub element_id: Id,
    pub properties: Vec<TweenProperty>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub roving: bool,
}

/// Resolved spatial path for one object. `Legacy` preserves the format-8 shared
/// first-element-reference behavior; `Object` is authored directly for `element_id`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionPathSource<'a> {
    None,
    Legacy(&'a [PathCommand]),
    Object(&'a [PathCommand]),
}
