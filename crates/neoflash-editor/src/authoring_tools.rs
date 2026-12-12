//! Direct authoring tools. Gestures are drafts; a completed edit is one undo step.
//! Interaction follows the user's Flash CS4 guide (drawing, color, selection, view).
use crate::{
    app::{Editor, Tool},
    selection::SelectionTarget,
    stage::{affine, inverse},
    stage_mapping::StageMapping,
    theme::UiPalette,
};
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use neoflash_core::*;
use std::collections::HashMap;

mod brushes_and_shapes;
mod gradient_and_options;
mod paint_and_eraser;

pub(crate) use brushes_and_shapes::artistic_brush_outline_with_tilt;
use brushes_and_shapes::*;
#[cfg(test)]
pub(crate) use brushes_and_shapes::{brush_outline_with_pressure, shaped_brush_outline};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum FreeTransformMode {
    #[default]
    FreeTransform,
    RotateAndSkew,
    Scale,
    Distort,
    Envelope,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum EraserMode {
    Objects,
    Fills,
    Strokes,
    #[default]
    StrokeSegments,
    SelectedFills,
    Inside,
}

impl EraserMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::StrokeSegments => "Erase normal",
            Self::Fills => "Erase fills",
            Self::Strokes => "Erase lines",
            Self::SelectedFills => "Erase selected fills",
            Self::Inside => "Erase inside",
            Self::Objects => "Erase whole objects",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum EraserShape {
    #[default]
    Round,
    Square,
}

impl EraserShape {
    pub(crate) fn brush_shape(self) -> neoflash_ui::components::BrushShapeKind {
        match self {
            Self::Round => neoflash_ui::components::BrushShapeKind::Round,
            Self::Square => neoflash_ui::components::BrushShapeKind::Square,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum MagicWandSmoothing {
    Pixels,
    Rough,
    #[default]
    Normal,
    Smooth,
}

impl MagicWandSmoothing {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pixels => "Pixels",
            Self::Rough => "Rough",
            Self::Normal => "Normal",
            Self::Smooth => "Smooth",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum GapCloseMode {
    #[default]
    None,
    Small,
    Medium,
    Large,
}

impl GapCloseMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::None => "Don’t close gaps",
            Self::Small => "Close small gaps",
            Self::Medium => "Close medium gaps",
            Self::Large => "Close large gaps",
        }
    }

    pub(crate) fn max_gap_px(self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Small => 6.0,
            Self::Medium => 14.0,
            Self::Large => 28.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArtisticBrushPreset {
    CalligraphicNib,
    TaperedInk,
    RibbonFlat,
    BristleStipple,
}

impl ArtisticBrushPreset {
    pub(crate) const ALL: [(
        Self,
        &'static str,
        f32,
        neoflash_ui::components::BrushShapeKind,
        neoflash_ui::components::BrushStroke,
    ); 4] = [
        (
            Self::CalligraphicNib,
            "Calligraphic Nib",
            14.,
            neoflash_ui::components::BrushShapeKind::Slash,
            neoflash_ui::components::BrushStroke::Chisel,
        ),
        (
            Self::TaperedInk,
            "Tapered Ink",
            16.,
            neoflash_ui::components::BrushShapeKind::Round,
            neoflash_ui::components::BrushStroke::Ink,
        ),
        (
            Self::RibbonFlat,
            "Ribbon Flat",
            18.,
            neoflash_ui::components::BrushShapeKind::RectH,
            neoflash_ui::components::BrushStroke::Flat,
        ),
        (
            Self::BristleStipple,
            "Bristle Stipple",
            14.,
            neoflash_ui::components::BrushShapeKind::OvalH,
            neoflash_ui::components::BrushStroke::Charcoal,
        ),
    ];
}

pub(crate) struct AuthoringToolsState {
    gesture: Option<Gesture>,
    pressure_contact: Option<PressureContact>,
    pub brush_size: f32,
    pub brush_shape: neoflash_ui::components::BrushShapeKind,
    pub artistic_brush: Option<ArtisticBrushPreset>,
    pub brush_smoothing: f64,
    pub brush_pressure: bool,
    pub brush_tilt: bool,
    pub brush_lock_fill: bool,
    pub brush_paint_mode: BrushPaintMode,
    pub brush_inside_seed: Option<[f64; 2]>,
    pub custom_brush_presets: Vec<(String, neoflash_ui::components::BrushShapeKind, f32)>,
    brush_resize: Option<(Pos2, f32)>,
    pub brush_search: String,
    pub eraser_size: f32,
    pub eraser_mode: EraserMode,
    pub eraser_shape: EraserShape,
    pub gap_close: GapCloseMode,
    pub lasso_contact: bool,
    pub lasso_partial_fills: bool,
    pub lasso_polygon_mode: bool,
    pub lasso_polygon: Vec<Pos2>,
    pub lasso_magic_wand: bool,
    pub magic_wand_threshold: u8,
    pub magic_wand_smoothing: MagicWandSmoothing,
    pub magic_wand_dialog: Option<(u8, MagicWandSmoothing)>,
    pub zoom_out: bool,
    pub polystar_star: bool,
    pub polystar_sides: u32,
    pub polystar_point_size: f64,
    pub polystar_dialog: Option<(bool, u32, f64)>,
    pub rect_options: RectangleOptions,
    pub oval_options: OvalOptions,
    pub transform_mode: FreeTransformMode,
    pub info_anchor: neoflash_ui::components::RegistrationPoint,
    pub primitive_drawn_selection: bool,
}
impl Default for AuthoringToolsState {
    fn default() -> Self {
        Self {
            gesture: None,
            pressure_contact: None,
            brush_size: 12.,
            brush_shape: Default::default(),
            artistic_brush: None,
            brush_smoothing: 50.,
            brush_pressure: true,
            brush_tilt: false,
            brush_lock_fill: false,
            brush_paint_mode: BrushPaintMode::PaintNormal,
            brush_inside_seed: None,
            custom_brush_presets: Vec::new(),
            brush_resize: None,
            brush_search: String::new(),
            eraser_size: 16.,
            eraser_mode: EraserMode::StrokeSegments,
            eraser_shape: EraserShape::Round,
            gap_close: GapCloseMode::None,
            lasso_contact: true,
            lasso_partial_fills: true,
            lasso_polygon_mode: false,
            lasso_polygon: Vec::new(),
            lasso_magic_wand: false,
            magic_wand_threshold: 20,
            magic_wand_smoothing: MagicWandSmoothing::Normal,
            magic_wand_dialog: None,
            zoom_out: false,
            polystar_star: false,
            polystar_sides: 5,
            polystar_point_size: 0.5,
            polystar_dialog: None,
            rect_options: RectangleOptions::default(),
            oval_options: OvalOptions::default(),
            transform_mode: FreeTransformMode::FreeTransform,
            info_anchor: neoflash_ui::components::RegistrationPoint::TopLeft,
            primitive_drawn_selection: false,
        }
    }
}
impl AuthoringToolsState {
    pub fn cancel(&mut self) {
        self.gesture = None;
        self.pressure_contact = None;
        self.lasso_polygon.clear();
        if let Some((_, size)) = self.brush_resize.take() {
            self.brush_size = size;
        }
    }
    pub fn reset_document_transient(&mut self) {
        self.cancel();
        self.brush_inside_seed = None;
        self.magic_wand_dialog = None;
        self.polystar_dialog = None;
    }
    pub fn is_drawing(&self) -> bool {
        self.gesture.is_some() || !self.lasso_polygon.is_empty()
    }
    pub(crate) fn is_snapping_gesture(&self) -> bool {
        self.gesture
            .as_ref()
            .is_some_and(|g| matches!(g.tool, Tool::Line | Tool::PolyStar) && !g.shift)
    }
}
struct PressureContact {
    device: egui::TouchDeviceId,
    id: egui::TouchId,
    force: f32,
    tilt: [f32; 2],
}

fn brush_force(force: Option<f32>) -> f32 {
    force
        .filter(|force| force.is_finite())
        .unwrap_or(1.)
        .clamp(0.1, 1.)
}

fn multiply_matrices(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn invert_affine_or_identity(m: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, e, f] = m;
    let det = a * d - b * c;
    if det.is_finite() && det.abs() > 1e-12 {
        let inv = [
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ];
        if inv.iter().all(|v| v.is_finite() && v.abs() <= 1e9) {
            return inv;
        }
    }
    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
}

struct EraserCandidate {
    target: SelectionTarget,
    bounds: Rect,
    item: DrawItem,
    clip_ids: Vec<Id>,
    vector: bool,
    mesh: Option<Option<egui::Mesh>>,
}

impl EraserCandidate {
    fn ensure_mesh(
        &mut self,
        clips: &crate::stage_clipping::ClipMeshes,
        p: &egui::Painter,
    ) -> Option<&egui::Mesh> {
        if self.mesh.is_none() {
            let built = (|| -> Option<egui::Mesh> {
                let raw_mesh = if self.vector {
                    crate::stage_clipping::vector_mesh(&self.item, Pos2::ZERO, 1.)
                        .ok()
                        .flatten()?
                } else {
                    let bounds = crate::stage::local_bounds(&self.item, p);
                    if !bounds.is_finite() || bounds.is_negative() || self.item.alpha <= 0. {
                        return None;
                    }
                    let mut mesh = egui::Mesh::default();
                    for point in [
                        bounds.left_top(),
                        bounds.right_top(),
                        bounds.right_bottom(),
                        bounds.left_bottom(),
                    ] {
                        mesh.colored_vertex(affine(self.item.transform, point), Color32::WHITE);
                    }
                    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                    mesh
                };
                let clipped = clips.clip_mesh(&raw_mesh, &self.clip_ids).ok()?;
                (!clipped.indices.is_empty()).then_some(clipped)
            })();
            self.mesh = Some(built);
        }
        self.mesh.as_ref().and_then(Option::as_ref)
    }
}

struct EraserSceneState {
    clips: crate::stage_clipping::ClipMeshes,
    candidates: Vec<EraserCandidate>,
}

struct Gesture {
    tool: Tool,
    symbol: Id,
    frame: u32,
    layer: Id,
    origin: Pos2,
    zoom: f32,
    mapping: StageMapping,
    pan: Vec2,
    start: Pos2,
    latest: Pos2,
    points: Vec<Pos2>,
    pressures: Vec<f32>,
    tilts: Vec<[f32; 2]>,
    shift: bool,
    alt: bool,
    targets: Vec<SelectionTarget>,
    eraser_state: Option<EraserSceneState>,
    gradient: Option<GradientGesture>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GradientHandleKind {
    Center,
    Width,
    Radius,
    Rotate,
    Focal,
}

struct GradientGesture {
    target: SelectionTarget,
    kind: ElementKind,
    matrix: [f64; 6],
    element_matrix: [f64; 6],
    handle_kind: GradientHandleKind,
    radial: bool,
    focal_point_ratio: f64,
}
impl Gesture {
    fn local(&self, point: Pos2) -> Pos2 {
        self.mapping.screen_to_edit(self.origin, self.zoom, point)
    }
}
const POLYSTAR_MIN_DRAG_PX: f32 = 2.0;
fn polystar_drag_is_large_enough(
    mapping: StageMapping,
    origin: Pos2,
    zoom: f32,
    center: Pos2,
    outer: Pos2,
) -> bool {
    mapping
        .edit_to_screen(origin, zoom, center)
        .distance(mapping.edit_to_screen(origin, zoom, outer))
        > POLYSTAR_MIN_DRAG_PX
}
fn local_position_tolerance(mapping: StageMapping, zoom: f32, screen_tolerance: f32) -> f32 {
    screen_tolerance
        / (zoom.max(crate::stage::MIN_STAGE_ZOOM) * mapping.scale_bounds().1.max(1e-6) as f32)
}
fn extended(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Line
            | Tool::PolyStar
            | Tool::Brush
            | Tool::Bucket
            | Tool::Ink
            | Tool::Eyedropper
            | Tool::Eraser
            | Tool::Lasso
            | Tool::Hand
            | Tool::Zoom
            | Tool::Gradient
    )
}
fn paint_parts(kind: &ElementKind) -> Option<(Color, Color, f64)> {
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
        }
        | ElementKind::PaintedPath {
            fill,
            stroke,
            stroke_width,
            ..
        } => Some((*fill, *stroke, *stroke_width)),
        _ => None,
    }
}
fn paint_gradient(kind: &ElementKind) -> Option<&GradientPaint> {
    if let ElementKind::PaintedPath { fill_gradient, .. } = kind {
        fill_gradient.as_ref()
    } else {
        None
    }
}
fn apply_paint(kind: &mut ElementKind, fill_color: Option<Color>, line: Option<(Color, f64)>) {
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
        }
        | ElementKind::PaintedPath {
            fill,
            stroke,
            stroke_width,
            ..
        } => {
            if let Some(color) = fill_color {
                *fill = color;
            }
            if let Some((color, width)) = line {
                *stroke = color;
                *stroke_width = width;
            }
        }
        _ => {}
    }
    if let ElementKind::PaintedPath {
        fill_gradient,
        stroke_gradient,
        ..
    } = kind
    {
        if fill_color.is_some() {
            *fill_gradient = None;
        }
        if line.is_some() {
            *stroke_gradient = None;
        }
    }
}
fn path_geometry(kind: &ElementKind) -> Option<(Vec<PathCommand>, FillRule, bool)> {
    let point = |x, y| PathCommand::LineTo { x, y };
    match kind {
        ElementKind::Rectangle { width, height, .. } => Some((
            vec![
                PathCommand::MoveTo { x: 0., y: 0. },
                point(*width, 0.),
                point(*width, *height),
                point(0., *height),
                PathCommand::Close,
            ],
            FillRule::NonZero,
            true,
        )),
        ElementKind::Ellipse { width, height, .. } => {
            let (rx, ry) = (*width / 2., *height / 2.);
            let (kx, ky) = (rx * 0.5522847498, ry * 0.5522847498);
            Some((
                vec![
                    PathCommand::MoveTo { x: rx, y: 0. },
                    PathCommand::CubicTo {
                        cx1: rx + kx,
                        cy1: 0.,
                        cx2: *width,
                        cy2: ry - ky,
                        x: *width,
                        y: ry,
                    },
                    PathCommand::CubicTo {
                        cx1: *width,
                        cy1: ry + ky,
                        cx2: rx + kx,
                        cy2: *height,
                        x: rx,
                        y: *height,
                    },
                    PathCommand::CubicTo {
                        cx1: rx - kx,
                        cy1: *height,
                        cx2: 0.,
                        cy2: ry + ky,
                        x: 0.,
                        y: ry,
                    },
                    PathCommand::CubicTo {
                        cx1: 0.,
                        cy1: ry - ky,
                        cx2: rx - kx,
                        cy2: 0.,
                        x: rx,
                        y: 0.,
                    },
                    PathCommand::Close,
                ],
                FillRule::NonZero,
                true,
            ))
        }
        ElementKind::Path {
            commands,
            fill_rule,
            ..
        }
        | ElementKind::PaintedPath {
            commands,
            fill_rule,
            ..
        } => Some((
            commands.clone(),
            *fill_rule,
            commands.iter().any(|c| matches!(c, PathCommand::Close)),
        )),
        _ => None,
    }
}
fn geometry_contains(
    commands: &[PathCommand],
    rule: FillRule,
    width: Option<f64>,
    point: Pos2,
) -> bool {
    let Ok(mesh) = crate::vector::tessellate(commands, rule, width, 0.3) else {
        return false;
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|indices| {
        let p: Vec<_> = indices
            .iter()
            .map(|index| mesh.vertices[*index as usize])
            .collect();
        let cross = |a: usize, b: usize| {
            (p[b].x - p[a].x) * (point.y - p[a].y) - (p[b].y - p[a].y) * (point.x - p[a].x)
        };
        let (a, b, c) = (cross(0, 1), cross(1, 2), cross(2, 0));
        (a >= -0.001 && b >= -0.001 && c >= -0.001) || (a <= 0.001 && b <= 0.001 && c <= 0.001)
    })
}

fn transformed_geometry_contains(
    commands: &[PathCommand],
    rule: FillRule,
    width: f64,
    local_to_metric: [f64; 6],
    point: Pos2,
) -> bool {
    if width <= 0. {
        return false;
    }
    let Ok(mesh) = crate::vector::tessellate(commands, rule, Some(width), 0.2) else {
        return false;
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|indices| {
        let triangle = indices.map(|index| {
            affine(
                local_to_metric,
                Pos2::new(
                    mesh.vertices[index as usize].x,
                    mesh.vertices[index as usize].y,
                ),
            )
        });
        let cross = |a: usize, b: usize| {
            (triangle[b].x - triangle[a].x) * (point.y - triangle[a].y)
                - (triangle[b].y - triangle[a].y) * (point.x - triangle[a].x)
        };
        let (a, b, c) = (cross(0, 1), cross(1, 2), cross(2, 0));
        (a >= -0.001 && b >= -0.001 && c >= -0.001) || (a <= 0.001 && b <= 0.001 && c <= 0.001)
    })
}

fn point_segment_distance(point: Pos2, a: Pos2, b: Pos2) -> f32 {
    let edge = b - a;
    let t = if edge.length_sq() > 0. {
        ((point - a).dot(edge) / edge.length_sq()).clamp(0., 1.)
    } else {
        0.
    };
    point.distance(a + edge * t)
}

/// Test the actual transformed stroke plus a constant 2.5 px centreline slop. Unlike a scalar
/// inverse scale, this stays local to the pointer under arbitrary affine edit-in-place mapping.
fn contour_hit_in_screen_metric(
    commands: &[PathCommand],
    rule: FillRule,
    width: f64,
    local_to_stage: [f64; 6],
    point_stage: Pos2,
    zoom: f32,
) -> bool {
    if transformed_geometry_contains(commands, rule, width, local_to_stage, point_stage) {
        return true;
    }
    let Ok(metric) = StageMapping::try_new(local_to_stage) else {
        return false;
    };
    let flatten_tolerance =
        (0.25 / (f64::from(zoom) * metric.scale_bounds().1.max(1e-6))).clamp(1e-5, 1.0);
    let Ok(contours) = flatten_path(
        commands,
        FlattenOptions {
            tolerance: flatten_tolerance,
            ..FlattenOptions::default()
        },
    ) else {
        return false;
    };
    let tolerance = 2.5 / zoom.max(1e-6);
    contours.iter().any(|contour| {
        contour.points.windows(2).any(|edge| {
            point_segment_distance(
                point_stage,
                affine(
                    local_to_stage,
                    Pos2::new(edge[0][0] as f32, edge[0][1] as f32),
                ),
                affine(
                    local_to_stage,
                    Pos2::new(edge[1][0] as f32, edge[1][1] as f32),
                ),
            ) <= tolerance
        }) || (contour.closed
            && contour.points.len() > 1
            && point_segment_distance(
                point_stage,
                affine(
                    local_to_stage,
                    Pos2::new(
                        contour.points.last().unwrap()[0] as f32,
                        contour.points.last().unwrap()[1] as f32,
                    ),
                ),
                affine(
                    local_to_stage,
                    Pos2::new(contour.points[0][0] as f32, contour.points[0][1] as f32),
                ),
            ) <= tolerance)
    })
}
struct PaintHit {
    target: SelectionTarget,
    kind: ElementKind,
    local: Pos2,
    stroke: bool,
    matrix: [f64; 6],
}

impl Editor {
    fn effective_stage_tool(&self, ctx: &egui::Context, space: bool) -> Tool {
        if space {
            Tool::Hand
        } else if crate::tablet_input::ctx_active_pointer_kind(ctx)
            == crate::tablet_input::TabletPointerKind::Eraser
            && self.stage_text_edit.active_target.is_none()
        {
            crate::tablet_input::TabletInput::tool_for_pointer_kind(
                crate::tablet_input::TabletPointerKind::Eraser,
            )
        } else {
            self.tool
        }
    }

    /// Returns true when extended tools/temporary Hand own this pointer phase.
    pub(crate) fn authoring_tool_stage(
        &mut self,
        ui: &egui::Ui,
        p: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        view: Rect,
        scene: &[DrawItem],
    ) -> bool {
        let space =
            ui.input(|i| i.key_down(egui::Key::Space)) && !self.blocks_stage_space_pan(ui.ctx());
        let stylus_eraser = crate::tablet_input::ctx_active_pointer_kind(ui.ctx())
            == crate::tablet_input::TabletPointerKind::Eraser
            && self.stage_text_edit.active_target.is_none();
        let owned = extended(self.tool)
            || stylus_eraser
            || space
            || self.authoring_tools.gesture.is_some()
            || !self.authoring_tools.lasso_polygon.is_empty();
        if !owned {
            return false;
        }
        let allow_unmodified = !self.blocks_unmodified_shortcuts(ui.ctx());
        if ui.input(|i| (allow_unmodified && i.key_pressed(egui::Key::Escape)) || !i.focused) {
            self.authoring_tools.cancel();
            return true;
        }
        if self.tool == Tool::Lasso && !space && !self.authoring_tools.lasso_polygon.is_empty() {
            let (enter, shift, alt) = ui.input(|i| {
                (
                    allow_unmodified && i.key_pressed(egui::Key::Enter),
                    i.modifiers.shift,
                    i.modifiers.alt,
                )
            });
            let finish_alt_release = !self.authoring_tools.lasso_polygon_mode
                && !alt
                && self.authoring_tools.lasso_polygon.len() >= 3;
            if enter || finish_alt_release {
                let pts = std::mem::take(&mut self.authoring_tools.lasso_polygon);
                self.finish_lasso_points(&pts, shift, alt, scene, p);
                return true;
            }
        }
        // The approved resize chord owns its whole gesture, so it cannot also lay down paint.
        if self.tool == Tool::Brush && self.authoring_tools.gesture.is_none() {
            let pointer = ui.input(|i| i.pointer.clone());
            if self.authoring_tools.brush_resize.is_none()
                && ui.input(|i| i.modifiers.alt && i.modifiers.command)
                && pointer.primary_pressed()
                && let Some(pos) = pointer.interact_pos().filter(|pos| view.contains(*pos))
            {
                self.authoring_tools.brush_resize = Some((pos, self.authoring_tools.brush_size));
            }
            if let Some((start, size)) = self.authoring_tools.brush_resize {
                if let Some(pos) = pointer.interact_pos() {
                    self.authoring_tools.brush_size = (size
                        + (pos.x - start.x)
                            / (self.zoom.max(0.001) * mapping.scale_bounds().1.max(1e-6) as f32))
                        .clamp(1., 200.);
                    paint_mapped_brush_cursor(
                        p,
                        origin,
                        self.zoom,
                        mapping,
                        pos,
                        self.authoring_tools.brush_shape,
                        self.authoring_tools.brush_size,
                        neoflash_ui::components::BrushCursorState::Resize,
                        Some(&format!("{} px", self.authoring_tools.brush_size.round())),
                    );
                }
                if pointer.primary_released() {
                    self.authoring_tools.brush_resize = None;
                }
                return true;
            }
        }
        let stale = self.authoring_tools.gesture.as_ref().is_some_and(|g| {
            g.symbol != self.symbol_id()
                || g.frame != self.frame
                || (g.tool != Tool::Hand
                    && (g.origin != origin || g.zoom != self.zoom || g.mapping != mapping))
        });
        if stale {
            self.authoring_tools.cancel();
        }
        for event in ui.input(|i| i.events.clone()) {
            match event {
                egui::Event::Touch {
                    device_id,
                    id,
                    phase,
                    pos,
                    force,
                } => {
                    let current = self
                        .authoring_tools
                        .pressure_contact
                        .as_ref()
                        .is_some_and(|contact| contact.device == device_id && contact.id == id);
                    match phase {
                        egui::TouchPhase::Start
                            if self.authoring_tools.pressure_contact.is_none()
                                && self.effective_stage_tool(ui.ctx(), space) == Tool::Brush
                                && !space
                                && view.contains(pos)
                                && ui
                                    .ctx()
                                    .layer_id_at(pos)
                                    .is_none_or(|layer| layer == ui.layer_id()) =>
                        {
                            self.authoring_tools.pressure_contact = Some(PressureContact {
                                device: device_id,
                                id,
                                force: brush_force(force),
                                tilt: crate::tablet_input::ctx_active_tilt(ui.ctx())
                                    .unwrap_or([0.0, 0.0]),
                            });
                        }
                        egui::TouchPhase::Move if current => {
                            let next_tilt = crate::tablet_input::ctx_active_tilt(ui.ctx())
                                .unwrap_or([0.0, 0.0]);
                            if let Some(contact) = &mut self.authoring_tools.pressure_contact {
                                contact.force = brush_force(force);
                                contact.tilt = next_tilt;
                            }
                            self.update_authoring_gesture(pos, scene, p);
                        }
                        egui::TouchPhase::End if current => {
                            // Pen-up often reports zero; retain the last contact width.
                            self.update_authoring_gesture(pos, scene, p);
                        }
                        egui::TouchPhase::Cancel if current => self.authoring_tools.cancel(),
                        _ => {}
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if view.contains(pos)
                    && ui
                        .ctx()
                        .layer_id_at(pos)
                        .is_none_or(|layer| layer == ui.layer_id()) =>
                {
                    let tool = self.effective_stage_tool(ui.ctx(), space);
                    if matches!(tool, Tool::Line | Tool::PolyStar | Tool::Brush)
                        && !self.layer_editable()
                    {
                        continue;
                    }
                    if tool == Tool::Hand {
                        self.end_vector_pointer_phase();
                        self.cancel_selection_gesture();
                        self.shape_draft = None;
                        if self.vector.point_drag.is_some() {
                            self.cancel_vector();
                        }
                    } else if tool != Tool::Lasso || self.authoring_tools.lasso_polygon.is_empty() {
                        // finish_edits cancels the previous draft, not this pen-down sample.
                        let contact = self.authoring_tools.pressure_contact.take();
                        self.finish_edits();
                        self.authoring_tools.pressure_contact = contact;
                    }
                    self.playing = false;
                    let local = mapping.screen_to_edit(origin, self.zoom, pos);
                    // Line ends and PolyStar centres snap to guides, objects, grid and pixels (ST-04).
                    let local = if matches!(tool, Tool::Line | Tool::PolyStar) {
                        mapping.screen_to_edit(
                            origin,
                            self.zoom,
                            self.snap_screen(mapping, origin, pos),
                        )
                    } else {
                        local
                    };
                    if tool == Tool::Lasso {
                        if self.authoring_tools.lasso_magic_wand {
                            self.magic_wand_select_at(local, modifiers.shift);
                            continue;
                        }
                        if self.authoring_tools.lasso_polygon_mode
                            || modifiers.alt
                            || !self.authoring_tools.lasso_polygon.is_empty()
                        {
                            let double_clicked = ui.input(|i| {
                                i.pointer
                                    .button_double_clicked(egui::PointerButton::Primary)
                            });
                            let close_to_start = self
                                .authoring_tools
                                .lasso_polygon
                                .first()
                                .is_some_and(|first| {
                                    self.authoring_tools.lasso_polygon.len() >= 3
                                        && mapping
                                            .edit_to_screen(origin, self.zoom, *first)
                                            .distance(pos)
                                            <= 8.0
                                });
                            if (double_clicked && self.authoring_tools.lasso_polygon.len() >= 3)
                                || close_to_start
                            {
                                let pts = std::mem::take(&mut self.authoring_tools.lasso_polygon);
                                self.finish_lasso_points(
                                    &pts,
                                    modifiers.shift,
                                    modifiers.alt,
                                    scene,
                                    p,
                                );
                            } else if self.authoring_tools.lasso_polygon.len() < 2048 {
                                self.authoring_tools.lasso_polygon.push(local);
                            }
                            continue;
                        }
                    }
                    if matches!(tool, Tool::Ink | Tool::Eyedropper) {
                        self.paint_tool_click(scene, p, local, mapping, modifiers.alt);
                        continue;
                    }
                    let gradient = if tool == Tool::Gradient {
                        // A fill's transform handle may lie outside its artwork.
                        let selected_handle = self.selected_sampled().and_then(|element| {
                            let fill = paint_gradient(&element.kind)?;
                            let matrix = transform_matrix(element.transform);
                            let handles = gradient_handle_positions(
                                origin,
                                self.zoom,
                                mapping,
                                matrix,
                                fill.matrix,
                                (fill.kind == GradientKind::Radial)
                                    .then_some(fill.focal_point_ratio),
                            );
                            handles.hit(pos, modifiers.alt)?;
                            Some(PaintHit {
                                target: self.selection.single()?.clone(),
                                kind: element.kind,
                                local: inverse(matrix, local)?,
                                stroke: false,
                                matrix,
                            })
                        });
                        let Some(hit) = selected_handle
                            .or_else(|| self.tool_paint_hit(scene, p, local, mapping, true))
                        else {
                            continue;
                        };
                        let Some(gradient) = paint_gradient(&hit.kind) else {
                            self.message("Gradient Transform edits an existing gradient fill. Select imported gradient artwork.");
                            continue;
                        };
                        let matrix = gradient.matrix;
                        let radial = gradient.kind == GradientKind::Radial;
                        let focal_point_ratio = gradient.focal_point_ratio;
                        let handles = gradient_handle_positions(
                            origin,
                            self.zoom,
                            mapping,
                            hit.matrix,
                            matrix,
                            radial.then_some(focal_point_ratio),
                        );
                        let handle_kind = handles
                            .hit(pos, modifiers.alt)
                            .unwrap_or(GradientHandleKind::Center);
                        self.set_selection(vec![hit.target.clone()]);
                        Some(GradientGesture {
                            target: hit.target,
                            kind: hit.kind,
                            matrix,
                            element_matrix: hit.matrix,
                            handle_kind,
                            radial,
                            focal_point_ratio,
                        })
                    } else {
                        None
                    };
                    let eraser_state = if tool == Tool::Eraser {
                        match self.prepare_eraser_state(p, mapping) {
                            Ok(state) => Some(state),
                            Err(error) => {
                                self.message(error);
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    if matches!(tool, Tool::PolyStar | Tool::Line)
                        || (tool == Tool::Brush
                            && self.authoring_tools.brush_paint_mode
                                != BrushPaintMode::PaintSelection)
                    {
                        self.clear_selection();
                    }
                    self.authoring_tools.gesture = Some(Gesture {
                        tool,
                        symbol: self.symbol_id().to_owned(),
                        frame: self.frame,
                        layer: self.symbol().timeline.layers[self.layer].id.clone(),
                        origin,
                        zoom: self.zoom,
                        mapping,
                        pan: self.pan,
                        start: pos,
                        latest: pos,
                        points: vec![local],
                        pressures: vec![
                            self.authoring_tools
                                .pressure_contact
                                .as_ref()
                                .map_or(1., |c| c.force),
                        ],
                        tilts: vec![
                            self.authoring_tools
                                .pressure_contact
                                .as_ref()
                                .map(|c| c.tilt)
                                .or_else(|| crate::tablet_input::ctx_active_tilt(ui.ctx()))
                                .unwrap_or([0.0, 0.0]),
                        ],
                        shift: modifiers.shift,
                        alt: modifiers.alt,
                        targets: vec![],
                        eraser_state,
                        gradient,
                    });
                    self.update_authoring_gesture(pos, scene, p);
                }
                egui::Event::PointerMoved(pos) => self.update_authoring_gesture(pos, scene, p),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                } => {
                    if self.effective_stage_tool(ui.ctx(), space) == Tool::Lasso
                        && !self.authoring_tools.lasso_polygon.is_empty()
                        && ui.input(|i| {
                            i.pointer
                                .button_double_clicked(egui::PointerButton::Primary)
                        })
                    {
                        let mut pts = std::mem::take(&mut self.authoring_tools.lasso_polygon);
                        if pts.len() >= 4 {
                            let last_s =
                                mapping.edit_to_screen(origin, self.zoom, pts[pts.len() - 1]);
                            let prev_s =
                                mapping.edit_to_screen(origin, self.zoom, pts[pts.len() - 2]);
                            if last_s.distance(prev_s) <= 4.0 {
                                pts.pop();
                            }
                        }
                        if pts.len() >= 3 {
                            self.finish_lasso_points(
                                &pts,
                                modifiers.shift,
                                modifiers.alt,
                                scene,
                                p,
                            );
                        } else {
                            self.authoring_tools.lasso_polygon = pts;
                        }
                        self.authoring_tools.pressure_contact = None;
                        continue;
                    }
                    self.update_authoring_gesture(pos, scene, p);
                    if let Some(gesture) = self.authoring_tools.gesture.take() {
                        self.finish_authoring_gesture(gesture, scene, p, view);
                    }
                    self.authoring_tools.pressure_contact = None;
                }
                _ => {}
            }
        }
        self.paint_authoring_gesture(p, origin, mapping, view);
        if let Some(pos) = ui.input(|i| i.pointer.latest_pos())
            && view.contains(pos)
        {
            let tool = self.effective_stage_tool(ui.ctx(), space);
            use neoflash_ui::cursors as nf;
            self.stage_cursor = Some(match tool {
                Tool::Hand if self.authoring_tools.gesture.is_some() => nf::HAND_CLOSED,
                Tool::Zoom if ui.input(|i| i.modifiers.alt) || self.authoring_tools.zoom_out => {
                    nf::ZOOM_OUT
                }
                Tool::Gradient => self
                    .gradient_hover_cursor(origin, mapping, pos, ui.input(|i| i.modifiers.alt))
                    .unwrap_or_else(|| {
                        crate::stage_cursor::tool_cursor_precise(
                            tool,
                            self.workspace.drawing.precise_cursors,
                        )
                    }),
                _ => crate::stage_cursor::tool_cursor_precise(
                    tool,
                    self.workspace.drawing.precise_cursors,
                ),
            });
            if matches!(tool, Tool::Brush | Tool::Eraser) {
                let chip = format!(
                    "{} px",
                    if tool == Tool::Brush {
                        self.authoring_tools.brush_size
                    } else {
                        self.authoring_tools.eraser_size
                    }
                    .round()
                );
                if tool == Tool::Brush {
                    let preview_shape = if self.authoring_tools.brush_tilt
                        && let Some([tx, ty]) = crate::tablet_input::ctx_active_tilt(ui.ctx())
                        && crate::tablet_input::tilt_to_nib_angle_deg(tx, ty).is_some()
                    {
                        crate::tablet_input::tilt_to_brush_shape(tx, ty)
                    } else {
                        self.authoring_tools.brush_shape
                    };
                    paint_mapped_brush_cursor(
                        p,
                        origin,
                        self.zoom,
                        mapping,
                        pos,
                        preview_shape,
                        self.authoring_tools.brush_size,
                        neoflash_ui::components::BrushCursorState::Idle,
                        Some(&chip),
                    );
                } else {
                    neoflash_ui::components::brush_cursor(
                        p,
                        pos,
                        self.authoring_tools.eraser_shape.brush_shape(),
                        self.authoring_tools.eraser_size,
                        neoflash_ui::components::BrushCursorState::Eraser,
                        Some(&chip),
                    );
                }
            }
        }
        owned
    }
    fn update_authoring_gesture(&mut self, pos: Pos2, _scene: &[DrawItem], p: &egui::Painter) {
        let Some(mut g) = self.authoring_tools.gesture.take() else {
            return;
        };
        g.latest = pos;
        let (mod_shift, mod_alt) = p.ctx().input(|i| (i.modifiers.shift, i.modifiers.alt));
        g.shift = mod_shift;
        if matches!(g.tool, Tool::Line | Tool::PolyStar | Tool::Bucket) {
            g.alt = mod_alt;
        }
        let mut point = g.local(pos);
        if matches!(g.tool, Tool::Line | Tool::PolyStar) && !g.shift {
            point = g.local(self.snap_screen(g.mapping, g.origin, pos));
        }
        if matches!(g.tool, Tool::Line | Tool::PolyStar | Tool::Bucket) && g.shift {
            self.stage_view.snap_ring = None;
            let start_screen = g.mapping.edit_to_screen(g.origin, g.zoom, g.points[0]);
            let screen_vec = pos - start_screen;
            let angle = (screen_vec.angle() / std::f32::consts::FRAC_PI_4).round()
                * std::f32::consts::FRAC_PI_4;
            let snapped_screen = start_screen + Vec2::angled(angle) * screen_vec.length();
            point = g.local(snapped_screen);
        }
        match g.tool {
            Tool::Hand => {
                if pos != g.start {
                    self.mark_manual_stage_view();
                }
                self.pan = g.pan + (pos - g.start);
                p.ctx().request_repaint();
            }
            Tool::Line | Tool::PolyStar | Tool::Bucket => {
                g.points.truncate(1);
                g.points.push(point);
            }
            Tool::Brush | Tool::Lasso => {
                if g.points.last().is_none_or(|last| {
                    g.mapping
                        .edit_to_screen(g.origin, g.zoom, *last)
                        .distance(pos)
                        >= 1.5
                }) {
                    if g.points.len() >= 2048 {
                        self.message("Gesture exceeds 2048 points and was cancelled. Draw a shorter stroke or loop.");
                        return;
                    }
                    g.points.push(point);
                    g.pressures.push(
                        self.authoring_tools
                            .pressure_contact
                            .as_ref()
                            .map_or(1., |c| c.force),
                    );
                    g.tilts.push(
                        self.authoring_tools
                            .pressure_contact
                            .as_ref()
                            .map(|c| c.tilt)
                            .or_else(|| crate::tablet_input::ctx_active_tilt(p.ctx()))
                            .unwrap_or([0.0, 0.0]),
                    );
                } else if g.tool == Tool::Brush {
                    // Stationary pressure/tilt changes update the current contact, not a duplicate point.
                    if let Some(last) = g.pressures.last_mut() {
                        *last = self
                            .authoring_tools
                            .pressure_contact
                            .as_ref()
                            .map_or(1., |c| c.force);
                    }
                    if let Some(last_tilt) = g.tilts.last_mut() {
                        *last_tilt = self
                            .authoring_tools
                            .pressure_contact
                            .as_ref()
                            .map(|c| c.tilt)
                            .or_else(|| crate::tablet_input::ctx_active_tilt(p.ctx()))
                            .unwrap_or(*last_tilt);
                    }
                }
            }
            Tool::Eraser => {
                let radius = self.authoring_tools.eraser_size / 2. / g.zoom;
                let square = self.authoring_tools.eraser_shape == EraserShape::Square;
                let previous = *g.points.last().unwrap_or(&point);
                let previous_metric = g.mapping.edit_to_stage_pos(previous);
                let point_metric = g.mapping.edit_to_stage_pos(point);
                let swept_aabb = Rect::from_two_pos(previous_metric, point_metric).expand(radius);
                if let Some(state) = g.eraser_state.as_mut() {
                    let clips = &state.clips;
                    for cand in &mut state.candidates {
                        if !cand.bounds.intersects(swept_aabb) || g.targets.contains(&cand.target) {
                            continue;
                        }
                        if let Some(mesh) = cand.ensure_mesh(clips, p)
                            && swept_brush_hits_mesh(
                                mesh,
                                previous_metric,
                                point_metric,
                                radius,
                                square,
                            )
                        {
                            g.targets.push(cand.target.clone());
                        }
                    }
                }
                if point != previous {
                    g.points.push(point);
                }
            }
            _ => {}
        }
        self.authoring_tools.gesture = Some(g);
    }
    fn finish_authoring_gesture(
        &mut self,
        mut g: Gesture,
        scene: &[DrawItem],
        p: &egui::Painter,
        view: Rect,
    ) {
        if g.symbol != self.symbol_id() || g.frame != self.frame {
            return;
        }
        match g.tool {
            Tool::Line | Tool::Brush => {
                let Some(layer) = self
                    .symbol()
                    .timeline
                    .layers
                    .iter()
                    .position(|layer| layer.id == g.layer)
                else {
                    return;
                };
                self.layer = layer;
                if !self.layer_editable() {
                    return;
                }
                let line_pts = line_gesture_points(&g);
                let commands = if g.tool == Tool::Brush {
                    self.brush_gesture_commands(&g)
                } else {
                    polyline(&line_pts, false)
                };
                if commands.len() < 2
                    || (g.tool == Tool::Line
                        && g.mapping
                            .edit_to_screen(g.origin, g.zoom, line_pts[0])
                            .distance(g.mapping.edit_to_screen(
                                g.origin,
                                g.zoom,
                                *line_pts.last().unwrap(),
                            ))
                            < 0.1)
                {
                    return;
                }
                if commands.len() > 100_000 {
                    self.message("Stroke is too complex; draw shorter brush strokes.");
                    return;
                }
                if g.tool == Tool::Brush {
                    self.authoring_tools.brush_inside_seed = g
                        .points
                        .first()
                        .map(|pt| [f64::from(pt.x), f64::from(pt.y)]);
                }
                self.add_shape_with_active_paint(
                    ElementKind::Path {
                        commands,
                        fill_rule: FillRule::NonZero,
                        fill: if g.tool == Tool::Brush {
                            self.fill
                        } else {
                            [0; 4]
                        },
                        // A fill-only brush has zero stroke width, not an erased stroke paint.
                        // Keep the chosen RGB/alpha available in Properties and the next tool.
                        stroke: self.stroke,
                        stroke_width: if g.tool == Tool::Line {
                            self.stroke_width
                        } else {
                            0.
                        },
                    },
                    Transform::default(),
                    g.tool == Tool::Brush,
                );
                self.authoring_tools.primitive_drawn_selection = true;
            }
            Tool::Bucket => {
                let start = g.points[0];
                let end = *g.points.last().unwrap_or(&start);
                let dragged = g
                    .mapping
                    .edit_to_screen(g.origin, g.zoom, start)
                    .distance(g.mapping.edit_to_screen(g.origin, g.zoom, end))
                    >= 4.0;
                self.paint_tool_click_or_bucket(
                    scene,
                    p,
                    start,
                    dragged.then_some(end),
                    g.mapping,
                    g.alt,
                );
            }
            Tool::Eraser => {
                let mode = self.authoring_tools.eraser_mode;
                if mode != EraserMode::Objects {
                    self.erase_stroke_parts(&mut g, p);
                    return;
                }
                let mut sampled_ids_by_layer: HashMap<usize, std::collections::HashSet<Id>> =
                    HashMap::new();
                let mut changes = vec![];
                for target in g.targets {
                    let Some(index) = self.target_layer_index(&target) else {
                        continue;
                    };
                    let ids = sampled_ids_by_layer.entry(index).or_insert_with(|| {
                        sample_layer_at_fps(
                            &self.symbol().timeline.layers[index],
                            self.frame,
                            f64::from(self.project.fps),
                        )
                        .into_iter()
                        .map(|e| e.id)
                        .collect()
                    });
                    if ids.contains(&target.element) {
                        changes.push((target, None));
                    }
                }
                self.change_tool_elements(changes);
            }
            Tool::Lasso => {
                self.finish_lasso_points(&g.points, g.shift, g.alt, scene, p);
            }
            Tool::Zoom => {
                let region = Rect::from_two_pos(g.start, g.latest);
                let zoom_out = g.alt || self.authoring_tools.zoom_out;
                let previous = self.zoom;
                let next = if !zoom_out && region.width() > 6. && region.height() > 6. {
                    (previous
                        * (view.width() / region.width()).min(view.height() / region.height()))
                    .clamp(0.08, 20.)
                } else {
                    (previous * if zoom_out { 0.5 } else { 2. }).clamp(0.08, 20.)
                };
                let anchor = if !zoom_out && region.width() > 6. && region.height() > 6. {
                    region.center()
                } else {
                    g.latest
                };
                let destination = if !zoom_out && region.width() > 6. && region.height() > 6. {
                    view.center()
                } else {
                    anchor
                };
                self.pan = destination
                    - view.center()
                    - (anchor - view.center() - g.pan) * (next / previous);
                self.zoom = next;
                self.mark_manual_stage_view();
            }
            Tool::Gradient => {
                if g.latest == g.start {
                    return;
                }
                if let Some(gradient) = &g.gradient {
                    if gradient.handle_kind == GradientHandleKind::Focal {
                        if let Some(focal_ratio) = gradient_focal_ratio(&g, gradient) {
                            let mut kind = gradient.kind.clone();
                            if let ElementKind::PaintedPath {
                                fill_gradient: Some(fill),
                                ..
                            } = &mut kind
                            {
                                fill.focal_point_ratio = focal_ratio;
                            }
                            self.change_tool_elements(vec![(gradient.target.clone(), Some(kind))]);
                        }
                    } else if let Some(matrix) = gradient_matrix(&g, gradient) {
                        let mut kind = gradient.kind.clone();
                        if let ElementKind::PaintedPath {
                            fill_gradient: Some(fill),
                            ..
                        } = &mut kind
                        {
                            fill.matrix = matrix;
                        }
                        self.change_tool_elements(vec![(gradient.target.clone(), Some(kind))]);
                    }
                }
            }
            Tool::PolyStar => {
                let Some(layer) = self
                    .symbol()
                    .timeline
                    .layers
                    .iter()
                    .position(|layer| layer.id == g.layer)
                else {
                    return;
                };
                self.layer = layer;
                if !self.layer_editable() || g.points.len() < 2 {
                    return;
                }
                let center = [g.points[0].x as f64, g.points[0].y as f64];
                let outer = [g.points[1].x as f64, g.points[1].y as f64];
                let (dx, dy) = (outer[0] - center[0], outer[1] - center[1]);
                let radius = dx.hypot(dy);
                if !polystar_drag_is_large_enough(
                    g.mapping,
                    g.origin,
                    g.zoom,
                    g.points[0],
                    g.points[1],
                ) {
                    return;
                }
                let angle = dy.atan2(dx);
                let (commands, origin_xy) = polystar_path_commands(
                    center,
                    radius,
                    angle,
                    self.authoring_tools.polystar_sides,
                    self.authoring_tools.polystar_star,
                    self.authoring_tools.polystar_point_size,
                );
                if commands.len() < 3 {
                    return;
                }
                self.add_shape_with_active_paint(
                    ElementKind::Path {
                        commands,
                        fill_rule: FillRule::NonZero,
                        fill: self.fill,
                        stroke: self.stroke,
                        stroke_width: self.stroke_width,
                    },
                    Transform {
                        x: origin_xy[0],
                        y: origin_xy[1],
                        ..Default::default()
                    },
                    true,
                );
                self.authoring_tools.primitive_drawn_selection = true;
            }
            _ => {}
        }
    }

    pub(crate) fn finish_lasso_points(
        &mut self,
        points: &[Pos2],
        shift: bool,
        alt: bool,
        scene: &[DrawItem],
        p: &egui::Painter,
    ) {
        if points.len() < 3 {
            return;
        }
        if (self.authoring_tools.lasso_partial_fills || alt) && self.layer_editable() {
            let pts: Vec<[f64; 2]> = points
                .iter()
                .map(|pt| [f64::from(pt.x), f64::from(pt.y)])
                .collect();
            let previous = shift.then(|| self.selection.targets.clone());
            if !self.lasso_select_partial_fill(&pts).is_empty() {
                if let Some(mut previous) = previous {
                    previous.extend(self.selection.targets.clone());
                    self.set_selection(previous);
                }
                return;
            }
        }
        let mapping = self.stage_mapping();
        let context_points: Vec<Pos2> = points
            .iter()
            .map(|&pt| mapping.edit_to_stage_pos(pt))
            .collect();
        let editable = self.editable_targets();
        let eligible: HashMap<_, _> = editable
            .iter()
            .cloned()
            .map(|t| (t.element.clone(), t))
            .collect();
        let mut boxes = HashMap::<Id, Rect>::new();
        for item in scene {
            if let Some(id) = item.instance_path.first()
                && eligible.contains_key(id)
            {
                let bounds = crate::stage_selection::mapped_world_bounds(item, p, mapping);
                if bounds.is_finite() {
                    boxes
                        .entry(id.clone())
                        .and_modify(|r| *r = r.union(bounds))
                        .or_insert(bounds);
                }
            }
        }
        for (empty_target, empty_el) in self.empty_editable_instances(scene) {
            if eligible.contains_key(&empty_target.element)
                && empty_el.transform.x.is_finite()
                && empty_el.transform.y.is_finite()
            {
                let pt = mapping.edit_to_stage_pos(Pos2::new(
                    empty_el.transform.x as f32,
                    empty_el.transform.y as f32,
                ));
                boxes
                    .entry(empty_target.element)
                    .or_insert_with(|| Rect::from_min_max(pt, pt));
            }
        }
        let mut targets = if shift {
            self.selection.targets.clone()
        } else {
            vec![]
        };
        targets.extend(editable.into_iter().filter(|target| {
            boxes.get(&target.element).is_some_and(|bounds| {
                lasso_rect(&context_points, *bounds, self.authoring_tools.lasso_contact)
            })
        }));
        if !targets.is_empty()
            && self
                .selected_frame_range()
                .is_some_and(|(start, end, _)| start == end)
        {
            self.clear_timeline_frame_selection();
        }
        self.set_selection(targets);
    }

    fn paint_authoring_gesture(
        &self,
        p: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        view: Rect,
    ) {
        let palette = UiPalette::current(p.ctx());
        if !self.authoring_tools.lasso_polygon.is_empty() {
            let screen = |point: Pos2| mapping.edit_to_screen(origin, self.zoom, point);
            let mut pts: Vec<Pos2> = self
                .authoring_tools
                .lasso_polygon
                .iter()
                .map(|pt| screen(*pt))
                .collect();
            if let Some(latest) = p.ctx().input(|i| i.pointer.latest_pos()) {
                pts.push(latest);
            }
            if pts.len() >= 2 {
                p.add(Shape::line(
                    pts.clone(),
                    Stroke::new(1.5_f32, palette.overlay),
                ));
            }
            for &pt in &self.authoring_tools.lasso_polygon {
                let s = screen(pt);
                p.rect(
                    Rect::from_center_size(s, Vec2::splat(5.0)),
                    0.0,
                    palette.handle_fill,
                    Stroke::new(1.25_f32, palette.overlay),
                    StrokeKind::Inside,
                );
            }
        }
        if let Some(g) = &self.authoring_tools.gesture {
            let screen = |point: Pos2| g.mapping.edit_to_screen(g.origin, g.zoom, point);
            match g.tool {
                Tool::Line | Tool::Brush => {
                    if g.tool == Tool::Brush {
                        let commands = self.brush_gesture_commands(g);
                        if let Ok(geometry) = crate::vector::tessellate_cached(
                            &commands,
                            FillRule::NonZero,
                            None,
                            0.3,
                        ) {
                            let mut mesh = egui::Mesh::default();
                            mesh.vertices.reserve(geometry.vertices.len());
                            let color = Color32::from_rgba_unmultiplied(
                                self.fill[0],
                                self.fill[1],
                                self.fill[2],
                                self.fill[3],
                            );
                            for point in &geometry.vertices {
                                mesh.colored_vertex(screen(Pos2::new(point.x, point.y)), color);
                            }
                            mesh.indices.clone_from(&geometry.indices);
                            if g.mapping.determinant() < 0.0 {
                                for tri in mesh.indices.as_chunks_mut::<3>().0 {
                                    tri.swap(1, 2);
                                }
                            }
                            p.add(Shape::mesh(mesh));
                        }
                        return;
                    }
                    let line_pts = line_gesture_points(g);
                    let commands = polyline(&line_pts, false);
                    if self.stroke_width > 0.
                        && let Ok(geometry) = crate::vector::tessellate_cached(
                            &commands,
                            FillRule::NonZero,
                            Some(self.stroke_width),
                            0.2,
                        )
                    {
                        let mut mesh = egui::Mesh::default();
                        mesh.vertices.reserve(geometry.vertices.len());
                        let color = Color32::from_rgba_unmultiplied(
                            self.stroke[0],
                            self.stroke[1],
                            self.stroke[2],
                            self.stroke[3],
                        );
                        for point in &geometry.vertices {
                            mesh.colored_vertex(screen(Pos2::new(point.x, point.y)), color);
                        }
                        mesh.indices.clone_from(&geometry.indices);
                        if g.mapping.determinant() < 0.0 {
                            for tri in mesh.indices.as_chunks_mut::<3>().0 {
                                tri.swap(1, 2);
                            }
                        }
                        p.add(Shape::mesh(mesh));
                    }
                }
                Tool::Bucket => {
                    if g.points.len() >= 2 && self.authoring_modify.drawing_fill_gradient.is_some()
                    {
                        let a = screen(g.points[0]);
                        let b = screen(*g.points.last().unwrap());
                        if a.distance(b) >= 4.0 {
                            p.line_segment([a, b], Stroke::new(3.0_f32, palette.overlay_halo));
                            p.line_segment([a, b], Stroke::new(1.5_f32, palette.overlay));
                            p.circle(
                                a,
                                4.5,
                                palette.handle_fill,
                                Stroke::new(1.5_f32, palette.overlay),
                            );
                            p.rect(
                                Rect::from_center_size(b, Vec2::splat(8.0)),
                                0.0,
                                palette.handle_fill,
                                Stroke::new(1.5_f32, palette.overlay),
                                StrokeKind::Inside,
                            );
                        }
                    }
                }
                Tool::Lasso => {
                    p.add(Shape::closed_line(
                        g.points.iter().map(|point| screen(*point)).collect(),
                        Stroke::new(1.5_f32, palette.overlay),
                    ));
                }
                Tool::Zoom => {
                    p.rect_stroke(
                        Rect::from_two_pos(g.start, g.latest).intersect(view),
                        0,
                        Stroke::new(1.5_f32, palette.overlay),
                        StrokeKind::Inside,
                    );
                }
                // The cursor is the complete Eraser preview. Hit targets stay internal instead
                // of flashing whole-object boxes while the cursor crosses artwork.
                Tool::Eraser => {}
                Tool::Gradient => {
                    if let Some(gradient) = &g.gradient {
                        let is_focal = gradient.handle_kind == GradientHandleKind::Focal;
                        let matrix = if is_focal {
                            Some(gradient.matrix)
                        } else {
                            gradient_matrix(g, gradient)
                        };
                        let focal_ratio = if is_focal {
                            gradient_focal_ratio(g, gradient).unwrap_or(gradient.focal_point_ratio)
                        } else {
                            gradient.focal_point_ratio
                        };
                        if let Some(matrix) = matrix {
                            paint_gradient_handles(
                                p,
                                g.origin,
                                g.zoom,
                                g.mapping,
                                gradient.element_matrix,
                                matrix,
                                gradient.radial.then_some(focal_ratio),
                            );
                        }
                    }
                }
                Tool::PolyStar if g.points.len() >= 2 => {
                    let center = [g.points[0].x as f64, g.points[0].y as f64];
                    let outer = [g.points[1].x as f64, g.points[1].y as f64];
                    let (dx, dy) = (outer[0] - center[0], outer[1] - center[1]);
                    let radius = dx.hypot(dy);
                    if polystar_drag_is_large_enough(
                        g.mapping,
                        g.origin,
                        g.zoom,
                        g.points[0],
                        g.points[1],
                    ) {
                        let (commands, origin_xy) = polystar_path_commands(
                            center,
                            radius,
                            dy.atan2(dx),
                            self.authoring_tools.polystar_sides,
                            self.authoring_tools.polystar_star,
                            self.authoring_tools.polystar_point_size,
                        );
                        let stroke_color = Color32::from_rgba_unmultiplied(
                            self.stroke[0],
                            self.stroke[1],
                            self.stroke[2],
                            self.stroke[3],
                        );
                        if self.stroke[3] > 0
                            && self.stroke_width > 0.
                            && let Ok(geometry) = crate::vector::tessellate_cached(
                                &commands,
                                FillRule::NonZero,
                                Some(self.stroke_width),
                                0.2,
                            )
                        {
                            let mut mesh = egui::Mesh::default();
                            mesh.vertices.reserve(geometry.vertices.len());
                            for point in &geometry.vertices {
                                mesh.colored_vertex(
                                    screen(Pos2::new(
                                        (origin_xy[0] + f64::from(point.x)) as f32,
                                        (origin_xy[1] + f64::from(point.y)) as f32,
                                    )),
                                    stroke_color,
                                );
                            }
                            mesh.indices.clone_from(&geometry.indices);
                            if g.mapping.determinant() < 0.0 {
                                for tri in mesh.indices.as_chunks_mut::<3>().0 {
                                    tri.swap(1, 2);
                                }
                            }
                            p.add(Shape::mesh(mesh));
                        } else {
                            let pts: Vec<Pos2> = commands
                                .iter()
                                .filter_map(|cmd| match *cmd {
                                    PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => {
                                        Some(screen(Pos2::new(
                                            (origin_xy[0] + x) as f32,
                                            (origin_xy[1] + y) as f32,
                                        )))
                                    }
                                    _ => None,
                                })
                                .collect();
                            if pts.len() >= 3 {
                                p.add(Shape::closed_line(
                                    pts,
                                    Stroke::new(1.5_f32, palette.overlay),
                                ));
                            }
                        }
                    }
                }
                _ => {}
            }
        } else if self.tool == Tool::Gradient
            && let Some(element) = self.selected_sampled()
            && let Some(fill) = paint_gradient(&element.kind)
        {
            paint_gradient_handles(
                p,
                origin,
                self.zoom,
                mapping,
                transform_matrix(element.transform),
                fill.matrix,
                (fill.kind == GradientKind::Radial).then_some(fill.focal_point_ratio),
            );
        }
    }
}
