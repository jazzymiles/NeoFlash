use crate::theme::UiPalette;
use crate::{
    app::{Editor, Tool},
    selection::{Selection, SelectionTarget},
    stage_mapping::StageMapping,
    transform_geometry as geometry,
};
use eframe::egui::{self, Pos2, Rect, Stroke};
use neoflash_core::*;
use neoflash_ui::components::canvas as cv;
use neoflash_ui::cursors::{self as nf, Cursor};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
struct Scope {
    symbol: Id,
    frame: u32,
    origin: Pos2,
    zoom: f32,
    mapping: StageMapping,
}
impl Scope {
    fn new(editor: &Editor, mapping: StageMapping, origin: Pos2) -> Self {
        Self {
            symbol: editor.symbol_id().to_owned(),
            frame: editor.frame,
            origin,
            zoom: editor.zoom,
            mapping,
        }
    }
    fn matches(&self, editor: &Editor) -> bool {
        self.symbol == editor.symbol_id() && self.frame == editor.frame
    }
    fn local(&self, point: Pos2) -> geometry::Point {
        let point = self.mapping.screen_to_edit(self.origin, self.zoom, point);
        [f64::from(point.x), f64::from(point.y)]
    }
    fn screen(&self, point: Pos2) -> Pos2 {
        self.mapping.edit_to_screen(self.origin, self.zoom, point)
    }
}

#[derive(Clone)]
pub(crate) struct ReshapeEntry {
    target: SelectionTarget,
    base_element: Element,
    action: crate::vector::ReshapeAction,
}

#[derive(Clone, Copy)]
#[allow(clippy::large_enum_variant)]
enum GestureKind {
    Move,
    Reshape {
        edit_anchor: Pos2,
    },
    Pivot {
        initial_world: geometry::Point,
    },
    Resize {
        bounds: geometry::Bounds,
        handle: geometry::ResizeHandle,
    },
    BoxScale {
        bounds: geometry::Bounds,
        handle: geometry::ResizeHandle,
        center: geometry::Point,
    },
    Scale {
        context_pivot: geometry::Point,
        context_center: geometry::Point,
    },
    Rotate {
        single: bool,
        pivot: geometry::Point,
        local_bounds: Option<geometry::Bounds>,
    },
    /// Free Transform edge drag: shear along the edge (`horizontal` = top/bottom edge, x shear)
    /// about the opposite edge, or about the transformation point with ⌥. Coordinates are in
    /// the mapped parent context because the visible transform box is screen-axis aligned there.
    Skew {
        horizontal: bool,
        edge: f64,
        opposite: f64,
        center: f64,
    },
    Distort {
        source_bounds: geometry::Bounds,
        initial_quad: geometry::DistortQuad,
        handle: geometry::ResizeHandle,
    },
    Envelope {
        initial_cage: geometry::EnvelopeCage,
        handle: geometry::EnvelopeHandle,
    },
    Marquee,
}

/// Free Transform hit zone on the screen (Flash layout): pivot circle, handles scale, the edge
/// between handles skews, just outside a corner rotates.
#[derive(Clone, Copy)]
enum Zone {
    Pivot(Pos2),
    Handle(Rect),
    Edge(Pos2, Pos2),
    Rotate { corner: Pos2, frame: Rect },
}
impl Zone {
    fn contains(self, pos: Pos2) -> bool {
        match self {
            Zone::Pivot(at) => at.distance(pos) <= 7.,
            Zone::Handle(rect) => rect.expand(3.).contains(pos),
            Zone::Edge(a, b) => {
                let ab = b - a;
                let t = ((pos - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0., 1.);
                (a + ab * t).distance(pos) <= 4.
            }
            Zone::Rotate { corner, frame } => {
                !frame.expand(2.).contains(pos) && corner.distance(pos) <= 18.
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct SelectionGesture {
    scope: Scope,
    kind: GestureKind,
    press: Pos2,
    latest: Pos2,
    original_selection: Selection,
    targets: Vec<(SelectionTarget, Transform)>,
    base_elements: Vec<(SelectionTarget, Element)>,
    reshape_entries: Vec<ReshapeEntry>,
    /// `(layer_id, keyframe_frame, element_id, original_transform)` for other keyframes in
    /// `onion_range()` when `Edit multiple frames` is active.
    other_keyframes: Vec<(Id, u32, Id, Transform)>,
    hit: Option<SelectionTarget>,
    shift: bool,
    duplicate: bool,
    duplicated: bool,
    moved: bool,
    began: bool,
    changed: bool,
    angle: f64,
    /// Selection bounds (stage) when the move started: the edges that snap (ST-04).
    snap_bounds: Option<Rect>,
    /// Transient group pivot snapshot when a multi-selection gesture started.
    initial_group_pivot: Option<geometry::Point>,
    /// NF2 cursor shown for the whole gesture.
    cursor: Cursor,
}

pub(crate) struct ShapeDraft {
    scope: Scope,
    layer: Id,
    tool: Tool,
    start: Pos2,
}

struct SelectionGeometry {
    local: Option<geometry::Bounds>,
    initial: Option<Transform>,
    /// Axis-aligned bounds in the edited timeline's coordinates. Gestures and document mutations
    /// stay in this space.
    world: Rect,
    /// Axis-aligned bounds after composing the active in-place mapping into every draw transform.
    /// Screen-axis chrome uses this instead of transforming an already axis-aligned `world` box.
    context_world: Rect,
    world_pivot: geometry::Point,
    resizable: bool,
    /// Local/context bounds, NF2 selection-box kind, and whether this is an ungrouped Merge shape.
    boxes: Vec<(Id, Rect, Rect, cv::SelectionKind, bool)>,
}

/// `NF2/Selection Box` kind for a placement: symbols show their registration and transformation
/// points, text shows its sizing handle (point text = auto width, text box = fixed size), and
/// parametric primitives show primitive control corners.
fn selection_kind(element: &Element) -> cv::SelectionKind {
    if element.has_parametric_options() {
        return cv::SelectionKind::Primitive;
    }
    match element.kind {
        ElementKind::Instance { .. } => cv::SelectionKind::Symbol,
        ElementKind::Text { .. } => cv::SelectionKind::TextStatic,
        ElementKind::TextBox { .. } => cv::SelectionKind::TextDynamic,
        _ => cv::SelectionKind::Group,
    }
}

fn bounds(rect: Rect) -> geometry::Bounds {
    geometry::Bounds {
        min: [rect.min.x as f64, rect.min.y as f64],
        max: [rect.max.x as f64, rect.max.y as f64],
    }
}
fn position(point: geometry::Point) -> Pos2 {
    Pos2::new(point[0] as f32, point[1] as f32)
}
fn inverse_matrix(m: [f64; 6]) -> Option<[f64; 6]> {
    let d = m[0] * m[3] - m[1] * m[2];
    if !d.is_finite() || d.abs() < 1e-12 {
        return None;
    }
    Some([
        m[3] / d,
        -m[1] / d,
        -m[2] / d,
        m[0] / d,
        (m[2] * m[5] - m[3] * m[4]) / d,
        (m[1] * m[4] - m[0] * m[5]) / d,
    ])
}
fn transformed_rect(rect: Rect, m: [f64; 6]) -> Rect {
    if !rect.is_finite() {
        return Rect::NOTHING;
    }
    let mut result = Rect::NOTHING;
    for p in [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ] {
        result.extend_with(crate::stage::affine(m, p));
    }
    result
}

/// Bounds of one draw after the edit-to-context transform is composed into the draw itself.
/// Mapping a precomputed AABB is not equivalent when the two transforms rotate/skew in opposite
/// directions, so all screen-axis bounds go through this helper.
pub(crate) fn mapped_world_bounds(
    item: &DrawItem,
    painter: &egui::Painter,
    mapping: StageMapping,
) -> Rect {
    let mut mapped = item.clone();
    mapped.transform = mapping.map_matrix(mapped.transform);
    crate::stage::world_bounds(&mapped, painter)
}

fn context_rect_to_screen(rect: Rect, origin: Pos2, zoom: f32) -> Rect {
    Rect::from_min_max(
        origin + rect.min.to_vec2() * zoom,
        origin + rect.max.to_vec2() * zoom,
    )
}

/// Screen lengths of the authored rectangle's two local edge vectors. An AABB
/// of an oblique zero-width rectangle can have two non-zero dimensions, so
/// creation thresholds must measure the edges themselves.
fn mapped_local_edge_screen_lengths(bounds: Rect, mapping: StageMapping, zoom: f32) -> [f32; 2] {
    let [a, b, c, d, _, _] = mapping.matrix();
    [
        bounds.width().abs() * a.hypot(b) as f32 * zoom.abs(),
        bounds.height().abs() * c.hypot(d) as f32 * zoom.abs(),
    ]
}

/// Groups are independent drawing objects even when their members retain raw Merge geometry.
/// Temporarily exclude those members from planar edits, preserving their flags and stack order.
pub(crate) fn edit_ungrouped_merge_shapes<R>(
    layer: &mut Layer,
    frame: u32,
    edit: impl FnOnce(&mut Vec<Element>) -> R,
) -> Option<R> {
    let grouped: HashSet<_> = layer
        .properties
        .groups
        .iter()
        .flat_map(|group| group.members.iter().cloned())
        .collect();
    let elements = &mut layer.key_at_mut(frame)?.elements;
    let protected: HashSet<_> = elements
        .iter()
        .filter(|element| element.merge && grouped.contains(&element.id))
        .map(|element| element.id.clone())
        .collect();
    for element in elements.iter_mut().filter(|e| protected.contains(&e.id)) {
        element.merge = false;
    }
    let result = edit(elements);
    for element in elements.iter_mut().filter(|e| protected.contains(&e.id)) {
        element.merge = true;
    }
    Some(result)
}

impl Editor {
    pub(crate) fn is_snapping_object_gesture(&self) -> bool {
        self.object_gesture.as_ref().is_some_and(|g| {
            g.moved
                && matches!(
                    g.kind,
                    GestureKind::Move
                        | GestureKind::Reshape { .. }
                        | GestureKind::Pivot { .. }
                        | GestureKind::Resize { .. }
                        | GestureKind::BoxScale { .. }
                        | GestureKind::Scale { .. }
                )
        })
    }

    pub(crate) fn selection_bounds(
        &self,
        scene: &[DrawItem],
        painter: &egui::Painter,
    ) -> Option<Rect> {
        self.selection_geometry(scene, painter, StageMapping::identity())
            .map(|geometry| geometry.world)
    }

    #[cfg(test)]
    pub(crate) fn selection_context_bounds(
        &self,
        scene: &[DrawItem],
        painter: &egui::Painter,
        mapping: StageMapping,
    ) -> Option<Rect> {
        self.selection_geometry(scene, painter, mapping)
            .map(|geometry| geometry.context_world)
    }

    #[cfg(test)]
    pub(crate) fn selection_boxes(
        &self,
        scene: &[DrawItem],
        painter: &egui::Painter,
        mapping: StageMapping,
    ) -> Vec<(Id, Rect, Rect, cv::SelectionKind, bool)> {
        self.selection_geometry(scene, painter, mapping)
            .map(|geometry| geometry.boxes)
            .unwrap_or_default()
    }
    pub(crate) fn finish_selection_gesture(&mut self) {
        if let Some(gesture) = self.object_gesture.take()
            && gesture.began
        {
            if gesture.changed {
                if !matches!(
                    gesture.kind,
                    GestureKind::Pivot { .. } | GestureKind::Reshape { .. }
                ) {
                    self.remerge_selected_after_move(&gesture);
                }
                self.commit_history();
            } else {
                self.history.cancel(&mut self.project);
            }
        }
    }

    fn remerge_selected_after_move(&mut self, gesture: &SelectionGesture) {
        let frame = self.frame;
        let mut layer_order = Vec::new();
        let mut moved_by_layer: HashMap<Id, Vec<Id>> = HashMap::new();
        for (target, _) in &gesture.targets {
            if !moved_by_layer.contains_key(&target.layer) {
                layer_order.push(target.layer.clone());
            }
            moved_by_layer
                .entry(target.layer.clone())
                .or_default()
                .push(target.element.clone());
        }
        let mut new_selection = Vec::new();
        let mut any_remerged = false;
        for layer_id in layer_order {
            let Some(moved_ids) = moved_by_layer.get(&layer_id) else {
                continue;
            };
            let Some(layer_idx) = self
                .symbol()
                .timeline
                .layers
                .iter()
                .position(|l| l.id == layer_id)
            else {
                continue;
            };
            let grouped: HashSet<Id> = self.symbol().timeline.layers[layer_idx]
                .properties
                .groups
                .iter()
                .filter(|g| !g.members.is_empty())
                .flat_map(|g| g.members.iter().cloned())
                .collect();
            let merge_eligible: HashSet<&Id> = self.symbol().timeline.layers[layer_idx]
                .key_at(frame)
                .map(|k| {
                    k.elements
                        .iter()
                        .filter(|e| e.merge && !grouped.contains(&e.id))
                        .map(|e| &e.id)
                        .collect()
                })
                .unwrap_or_default();
            let merge_moved: Vec<Id> = moved_ids
                .iter()
                .filter(|id| merge_eligible.contains(id))
                .cloned()
                .collect();
            if merge_moved.is_empty() {
                for id in moved_ids {
                    new_selection.push(SelectionTarget {
                        layer: layer_id.clone(),
                        element: id.clone(),
                    });
                }
                continue;
            }
            any_remerged = true;
            let merge_moved_set: HashSet<&Id> = merge_moved.iter().collect();
            if let Some(remerged_ids) = edit_ungrouped_merge_shapes(
                &mut self.symbol_mut().timeline.layers[layer_idx],
                frame,
                |elements| remerge_moved_elements_in_keyframe(elements, &merge_moved),
            ) {
                for id in moved_ids {
                    if !merge_moved_set.contains(id) {
                        new_selection.push(SelectionTarget {
                            layer: layer_id.clone(),
                            element: id.clone(),
                        });
                    }
                }
                for id in remerged_ids {
                    new_selection.push(SelectionTarget {
                        layer: layer_id.clone(),
                        element: id,
                    });
                }
            }
        }
        if any_remerged {
            self.set_selection(new_selection);
        }
        // ED-52: When Edit Multiple Frames dragged other keyframes inside this gesture, also
        // reconcile ungrouped Merge Drawing overlaps on each affected `(layer_id, key_frame)`
        // inside the same open history transaction.
        if !gesture.duplicated && !gesture.other_keyframes.is_empty() {
            let mut other_order: Vec<(Id, u32)> = Vec::new();
            let mut other_moved: HashMap<(Id, u32), Vec<Id>> = HashMap::new();
            for (layer_id, key_frame, elem_id, _) in &gesture.other_keyframes {
                if *key_frame == frame {
                    continue;
                }
                let pair = (layer_id.clone(), *key_frame);
                if !other_moved.contains_key(&pair) {
                    other_order.push(pair.clone());
                }
                other_moved.entry(pair).or_default().push(elem_id.clone());
            }
            for (layer_id, key_frame) in other_order {
                let Some(moved_ids) = other_moved.get(&(layer_id.clone(), key_frame)) else {
                    continue;
                };
                let Some(layer_idx) = self
                    .symbol()
                    .timeline
                    .layers
                    .iter()
                    .position(|l| l.id == layer_id)
                else {
                    continue;
                };
                let grouped: HashSet<Id> = self.symbol().timeline.layers[layer_idx]
                    .properties
                    .groups
                    .iter()
                    .filter(|g| !g.members.is_empty())
                    .flat_map(|g| g.members.iter().cloned())
                    .collect();
                let merge_eligible: HashSet<&Id> = self.symbol().timeline.layers[layer_idx]
                    .keyframes
                    .iter()
                    .find(|k| k.frame == key_frame)
                    .map(|k| {
                        k.elements
                            .iter()
                            .filter(|e| e.merge && !grouped.contains(&e.id))
                            .map(|e| &e.id)
                            .collect()
                    })
                    .unwrap_or_default();
                let merge_moved: Vec<Id> = moved_ids
                    .iter()
                    .filter(|id| merge_eligible.contains(id))
                    .cloned()
                    .collect();
                if merge_moved.is_empty() {
                    continue;
                }
                let _ = edit_ungrouped_merge_shapes(
                    &mut self.symbol_mut().timeline.layers[layer_idx],
                    key_frame,
                    |elements| remerge_moved_elements_in_keyframe(elements, &merge_moved),
                );
            }
        }
    }
    /// Ensure a keyframe on `layer_id` at `self.frame` for a stage drag/transform (respecting
    /// `auto_keyframe`), and when a new keyframe is created on an untweened in-between frame,
    /// apply `timeline_prefs.tween_on_drag` to the span starting at the previous keyframe.
    fn split_layer_for_stage_transform(&mut self, layer_id: &str) {
        use crate::workspace::TweenOnDrag;
        let frame = self.frame;
        let tween_pref = self.workspace.timeline_prefs.tween_on_drag;
        let prev_untweened = self
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|l| l.id == layer_id)
            .and_then(|layer| {
                if layer.keyframes.iter().any(|k| k.frame == frame)
                    || motion_span(layer, frame).is_some()
                    || layer.properties.end_frame.is_some_and(|end| frame >= end)
                {
                    return None;
                }
                let prev = layer.key_at(frame)?;
                (prev.frame < frame && prev.tween.is_none()).then(|| {
                    // Every element has a stable ID and an independent transform track. The
                    // motion evaluator therefore supports several objects in one layer; only an
                    // empty keyframe is unsuitable for automatic Motion tween creation.
                    let motion_ok = !prev.elements.is_empty();
                    (prev.frame, motion_ok)
                })
            });

        if tween_pref == TweenOnDrag::Motion
            && let Some((prev_frame, motion_ok)) = prev_untweened
        {
            if motion_ok {
                if let Some(prev) = self
                    .symbol_mut()
                    .timeline
                    .layers
                    .iter_mut()
                    .find(|l| l.id == layer_id)
                    .and_then(|l| l.keyframes.iter_mut().find(|k| k.frame == prev_frame))
                {
                    prev.tween = Some(Easing::Linear);
                    prev.tween_kind = TweenKind::Motion;
                }
                self.ensure_key_for(layer_id, false);
                self.project.upgrade_format_for_features();
                return;
            }
            self.message("A motion tween needs at least one object on its keyframe.");
        }

        if tween_pref == TweenOnDrag::Classic && prev_untweened.is_some() {
            self.ensure_key_at(layer_id, self.frame, false);
        } else {
            self.ensure_key_for(layer_id, false);
        }

        if tween_pref == TweenOnDrag::Classic
            && let Some((prev_frame, _)) = prev_untweened
        {
            let ease = self.workspace.default_ease;
            let created = self
                .symbol()
                .timeline
                .layers
                .iter()
                .find(|l| l.id == layer_id)
                .is_some_and(|l| l.keyframes.iter().any(|k| k.frame == frame));
            if created {
                if let Some(prev) = self
                    .symbol_mut()
                    .timeline
                    .layers
                    .iter_mut()
                    .find(|l| l.id == layer_id)
                    .and_then(|l| l.keyframes.iter_mut().find(|k| k.frame == prev_frame))
                {
                    prev.tween = Some(ease);
                    prev.tween_kind = TweenKind::Classic;
                    prev.property_eases.clear();
                    prev.sync_symbols = false;
                    prev.snap_to_guide = false;
                }
                if matches!(ease, Easing::Flash { .. }) {
                    self.project.format_version = self.project.format_version.max(5);
                }
                self.project.upgrade_format_for_features();
            }
        }
    }
    pub(crate) fn cancel_selection_gesture(&mut self) {
        if let Some(gesture) = self.object_gesture.take() {
            if gesture.began {
                self.history.cancel(&mut self.project);
            }
            if matches!(
                gesture.kind,
                GestureKind::Distort { .. } | GestureKind::Envelope { .. }
            ) {
                self.authoring_modify.distort_session = None;
                self.authoring_modify.envelope_session = None;
            }
            self.selection = gesture.original_selection;
        }
    }
    pub(crate) fn cancel_stale_selection_gesture(&mut self) {
        let Some(gesture) = &self.object_gesture else {
            return;
        };
        let scope_changed =
            !gesture.scope.matches(self) || !matches!(self.tool, Tool::Select | Tool::Transform);
        let stale = scope_changed
            || ((!gesture.targets.is_empty() || !gesture.reshape_entries.is_empty()) && {
                let allowed: HashSet<_> = self.editable_targets().into_iter().collect();
                gesture
                    .targets
                    .iter()
                    .any(|(target, _)| !allowed.contains(target))
                    || gesture
                        .reshape_entries
                        .iter()
                        .any(|entry| !allowed.contains(&entry.target))
            });
        if stale {
            self.cancel_selection_gesture();
        }
    }
    fn selection_geometry(
        &self,
        scene: &[DrawItem],
        p: &egui::Painter,
        mapping: StageMapping,
    ) -> Option<SelectionGeometry> {
        if self.selection.is_empty() {
            return None;
        }
        let single = self.selected_sampled();
        let initial = single.as_ref().map(|element| element.transform);
        let inverse = initial.and_then(|t| inverse_matrix(transform_matrix(t)));
        let selected: HashSet<_> = self
            .selection
            .targets
            .iter()
            .map(|target| &target.element)
            .collect();
        let mut world = Rect::NOTHING;
        let mut context_world = Rect::NOTHING;
        let mut local = Rect::NOTHING;
        let mut per_target: Vec<(Id, Rect, Rect)> = Vec::with_capacity(selected.len());
        let mut per_target_idx: HashMap<Id, usize> = HashMap::with_capacity(selected.len());
        for item in scene {
            let Some(id) = item.instance_path.first() else {
                continue;
            };
            if !selected.contains(id) {
                continue;
            };
            let rect = crate::stage::local_bounds(item, p);
            let item_world = crate::stage::world_bounds(item, p);
            let item_context = mapped_world_bounds(item, p, mapping);
            if !item_world.is_finite() || !item_context.is_finite() {
                continue;
            }
            world = world.union(item_world);
            context_world = context_world.union(item_context);
            if let Some(&idx) = per_target_idx.get(id) {
                per_target[idx].1 = per_target[idx].1.union(item_world);
                per_target[idx].2 = per_target[idx].2.union(item_context);
            } else {
                per_target_idx.insert(id.clone(), per_target.len());
                per_target.push((id.clone(), item_world, item_context));
            }
            if let Some(matrix) = inverse {
                local = local.union(transformed_rect(
                    rect,
                    affine_multiply(matrix, item.transform),
                ));
            }
        }
        for (_target, element) in self.sampled_targets() {
            if selected.contains(&element.id)
                && !per_target_idx.contains_key(&element.id)
                && matches!(element.kind, ElementKind::Instance { .. })
                && element.transform.x.is_finite()
                && element.transform.y.is_finite()
            {
                let pt = Pos2::new(element.transform.x as f32, element.transform.y as f32);
                let item_world = Rect::from_min_max(pt, pt);
                let ctx_pt = mapping.edit_to_stage_pos(pt);
                let item_context = Rect::from_min_max(ctx_pt, ctx_pt);
                world = world.union(item_world);
                context_world = context_world.union(item_context);
                per_target_idx.insert(element.id.clone(), per_target.len());
                per_target.push((element.id.clone(), item_world, item_context));
                if inverse.is_some() {
                    local = local.union(Rect::from_min_max(Pos2::ZERO, Pos2::ZERO));
                }
            }
        }
        if !world.is_finite() || !context_world.is_finite() {
            return None;
        }
        let local = local.is_finite().then(|| bounds(local));
        let resizable = if let (Some(local), Some(initial)) = (local, initial) {
            let point = geometry::transformed_point(initial, local.max);
            geometry::resize_single(
                initial,
                local,
                geometry::ResizeHandle::SouthEast,
                point,
                point,
                geometry::ResizeOptions::default(),
            )
            .is_some()
                || (context_world.width() > 1e-6 && context_world.height() > 1e-6)
        } else {
            self.selection.len() > 1 && world.width() > 1e-6 && world.height() > 1e-6
        };
        let mut member_to_group: HashMap<&Id, &Id> = HashMap::new();
        for layer in &self.symbol().timeline.layers {
            for group in &layer.properties.groups {
                if !group.members.is_empty() {
                    for member in &group.members {
                        member_to_group.insert(member, &group.id);
                    }
                }
            }
        }
        let multiple = self.timeline_edit.edit_multiple;
        let (start_f, end_f) = if multiple {
            self.onion_range()
        } else {
            (self.frame, self.frame)
        };
        let mut kinds: HashMap<Id, (cv::SelectionKind, bool)> =
            HashMap::with_capacity(selected.len());
        for layer in &self.symbol().timeline.layers {
            if let Some(key) = layer.key_at(self.frame) {
                for element in &key.elements {
                    if selected.contains(&element.id) {
                        let is_merge = element.merge && !member_to_group.contains_key(&element.id);
                        kinds.insert(element.id.clone(), (selection_kind(element), is_merge));
                    }
                }
            }
            if multiple {
                for key in layer
                    .keyframes
                    .iter()
                    .filter(|k| (start_f..=end_f).contains(&k.frame))
                {
                    for element in &key.elements {
                        if selected.contains(&element.id) && !kinds.contains_key(&element.id) {
                            let is_merge =
                                element.merge && !member_to_group.contains_key(&element.id);
                            kinds.insert(element.id.clone(), (selection_kind(element), is_merge));
                        }
                    }
                }
            }
        }
        let mut boxes: Vec<(Id, Rect, Rect, cv::SelectionKind, bool)> = Vec::new();
        let mut group_box_idx: HashMap<&Id, usize> = HashMap::new();
        for (id, local, context) in per_target
            .into_iter()
            .filter(|(_, local, context)| local.is_finite() && context.is_finite())
        {
            if let Some(&group_id) = member_to_group.get(&id) {
                if let Some(&idx) = group_box_idx.get(group_id) {
                    boxes[idx].1 = boxes[idx].1.union(local);
                    boxes[idx].2 = boxes[idx].2.union(context);
                } else {
                    group_box_idx.insert(group_id, boxes.len());
                    boxes.push((
                        group_id.clone(),
                        local,
                        context,
                        cv::SelectionKind::Group,
                        false,
                    ));
                }
            } else {
                let (kind, is_merge) = kinds
                    .get(&id)
                    .copied()
                    .unwrap_or((cv::SelectionKind::Group, false));
                boxes.push((id, local, context, kind, is_merge));
            }
        }
        let world_pivot = if let Some(initial) = initial
            && let Some(local_pivot) = initial.pivot
        {
            geometry::transformed_point(initial, local_pivot)
        } else if let (Some(local), Some(initial)) = (local, initial)
            && !single.as_ref().is_some_and(|e| {
                matches!(
                    e.kind,
                    ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
                )
            })
        {
            geometry::transformed_point(initial, local.center())
        } else if let Some((targets, gp)) = &self.authoring_modify.group_pivot
            && targets == &self.selection.targets
        {
            *gp
        } else {
            bounds(world).center()
        };
        Some(SelectionGeometry {
            local,
            initial,
            world,
            context_world,
            world_pivot,
            resizable,
            boxes,
        })
    }
    pub(crate) fn pick_placement(
        &self,
        scene: &[DrawItem],
        p: &egui::Painter,
        point: Pos2,
        mapping: StageMapping,
    ) -> Option<SelectionTarget> {
        self.pick_placement_with_hit_index(scene, p, point, mapping, None)
    }

    pub(crate) fn pick_placement_with_hit_index(
        &self,
        scene: &[DrawItem],
        p: &egui::Painter,
        point: Pos2,
        mapping: StageMapping,
        prebuilt_index: Option<&neoflash_core::AuthoredHitIndex<'_>>,
    ) -> Option<SelectionTarget> {
        const EMPTY_INSTANCE_HIT_RADIUS_PT: f32 = 10.0;
        let editable = self.editable_targets();
        let eligible: HashSet<&str> = editable.iter().map(|t| t.element.as_str()).collect();
        let mut items_by_root: HashMap<&str, Vec<&DrawItem>> = HashMap::new();
        for item in scene {
            if let Some(root_id) = item.instance_path.first()
                && eligible.contains(root_id.as_str())
            {
                items_by_root
                    .entry(root_id.as_str())
                    .or_default()
                    .push(item);
            }
        }
        let empty_map: HashMap<Id, Element> = if self.playing {
            HashMap::new()
        } else {
            self.empty_editable_instances(scene)
                .into_iter()
                .map(|(t, el)| (t.element, el))
                .collect()
        };
        let owned_authored;
        let owned_index;
        let hit_index = if let Some(idx) = prebuilt_index {
            idx
        } else {
            owned_authored =
                self.presented_interactive_authored_scene(self.show_layer_masking(p.ctx()));
            owned_index = owned_authored.hit_index_with_coverage(&self.project);
            &owned_index
        };
        let context_point = mapping.edit_to_stage_pos(point);
        let zoom = self.zoom.max(0.01);
        let pt_f64 = [point.x as f64, point.y as f64];

        for target in editable.iter().rev() {
            if let Some(items) = items_by_root.get(target.element.as_str()) {
                let hit = items.iter().rev().any(|item| {
                    let mapped_transform = mapping.map_matrix(item.transform);
                    crate::stage::hit_item_mapped_with_slop(
                        item,
                        mapped_transform,
                        p,
                        context_point,
                        self.zoom,
                        0.0,
                    ) && hit_index.contains_point(&item.instance_path, pt_f64)
                });
                if hit {
                    return Some(target.clone());
                }
            } else if let Some(empty_el) = empty_map.get(&target.element)
                && empty_el.transform.x.is_finite()
                && empty_el.transform.y.is_finite()
            {
                let marker_ctx = mapping.edit_to_stage_pos(Pos2::new(
                    empty_el.transform.x as f32,
                    empty_el.transform.y as f32,
                ));
                if (marker_ctx - context_point).length() * zoom <= EMPTY_INSTANCE_HIT_RADIUS_PT {
                    return Some(target.clone());
                }
            }
        }

        let slop = self.workspace.drawing.click_accuracy.click_slop_px();
        if slop > 0.0 {
            for target in editable.iter().rev() {
                if let Some(items) = items_by_root.get(target.element.as_str()) {
                    let hit = items.iter().rev().any(|item| {
                        let mapped_transform = mapping.map_matrix(item.transform);
                        crate::stage::hit_item_mapped_with_slop(
                            item,
                            mapped_transform,
                            p,
                            context_point,
                            self.zoom,
                            slop,
                        ) && hit_index.contains_point(&item.instance_path, pt_f64)
                    });
                    if hit {
                        return Some(target.clone());
                    }
                }
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pick_reshape_target_with_hit_index(
        &self,
        scene: &[DrawItem],
        p: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        pos: Pos2,
        alt: bool,
        prebuilt_index: Option<&neoflash_core::AuthoredHitIndex<'_>>,
    ) -> Option<(Cursor, Pos2, SelectionTarget, Vec<ReshapeEntry>)> {
        if self.tool != Tool::Select {
            return None;
        }
        let local = mapping.screen_to_edit(origin, self.zoom, pos);
        let context_point = mapping.edit_to_stage_pos(local);
        let eligible: HashMap<_, _> = self
            .editable_targets()
            .into_iter()
            .map(|target| (target.element.clone(), target))
            .collect();
        let selected_ids: HashSet<_> = self
            .selection
            .targets
            .iter()
            .map(|target| target.element.as_str())
            .collect();
        let sym = self.symbol();
        let grouped: HashSet<_> = sym
            .timeline
            .layers
            .iter()
            .flat_map(|layer| layer.properties.groups.iter())
            .flat_map(|group| group.members.iter().map(|id| id.as_str()))
            .collect();
        let elements_by_id: HashMap<&str, (&Layer, &Element)> = sym
            .timeline
            .layers
            .iter()
            .filter_map(|layer| layer.key_at(self.frame).map(|key| (layer, key)))
            .flat_map(|(layer, key)| {
                key.elements
                    .iter()
                    .map(move |element| (element.id.as_str(), (layer, element)))
            })
            .collect();
        let owned_authored;
        let owned_index;
        let hit_index = if let Some(idx) = prebuilt_index {
            idx
        } else {
            owned_authored =
                self.presented_interactive_authored_scene(self.show_layer_masking(p.ctx()));
            owned_index = owned_authored.hit_index_with_coverage(&self.project);
            &owned_index
        };
        let element_stroke_width = |el: &Element| -> f64 {
            match &el.kind {
                ElementKind::Rectangle {
                    stroke,
                    stroke_width,
                    ..
                }
                | ElementKind::Ellipse {
                    stroke,
                    stroke_width,
                    ..
                }
                | ElementKind::Path {
                    stroke,
                    stroke_width,
                    ..
                }
                | ElementKind::PaintedPath {
                    stroke,
                    stroke_width,
                    ..
                } if stroke[3] > 0 => *stroke_width,
                _ => 0.0,
            }
        };

        let local_f64 = [local.x as f64, local.y as f64];
        for item in scene.iter().rev() {
            let Some(root_id) = item.instance_path.first() else {
                continue;
            };
            let Some(target) = eligible.get(root_id) else {
                continue;
            };
            let mapped_transform = mapping.map_matrix(item.transform);
            let item_hit = crate::stage::hit_item_mapped_with_slop(
                item,
                mapped_transform,
                p,
                context_point,
                self.zoom,
                0.0,
            ) && hit_index.contains_point(&item.instance_path, local_f64);
            if selected_ids.contains(root_id.as_str())
                || grouped.contains(root_id.as_str())
                || item.instance_path.len() != 1
            {
                if item_hit {
                    return None;
                }
                continue;
            }
            let Some(&(layer, element)) = elements_by_id.get(root_id.as_str()) else {
                if item_hit {
                    return None;
                }
                continue;
            };
            let Some(commands) = crate::vector::editable_element_commands(element) else {
                if item_hit {
                    return None;
                }
                continue;
            };
            let m = transform_matrix(element.transform);
            let stroke_w = element_stroke_width(element);
            if let Some((action, cursor, edit_anchor)) = crate::vector::hit_reshape_on_commands(
                &commands, stroke_w, m, mapping, origin, self.zoom, pos, alt,
            ) && hit_index.contains_point(
                &item.instance_path,
                [edit_anchor.x as f64, edit_anchor.y as f64],
            ) {
                let mut entries = vec![ReshapeEntry {
                    target: target.clone(),
                    base_element: element.clone(),
                    action,
                }];
                if element.merge
                    && let Some(key) = layer.key_at(self.frame)
                {
                    for other in &key.elements {
                        if other.id == element.id
                            || !other.merge
                            || selected_ids.contains(other.id.as_str())
                            || grouped.contains(other.id.as_str())
                        {
                            continue;
                        }
                        let Some(other_cmds) = crate::vector::editable_element_commands(other)
                        else {
                            continue;
                        };
                        let other_m = transform_matrix(other.transform);
                        let other_stroke_w = element_stroke_width(other);
                        if let Some((other_action, _, other_anchor)) =
                            crate::vector::hit_reshape_on_commands(
                                &other_cmds,
                                other_stroke_w,
                                other_m,
                                mapping,
                                origin,
                                self.zoom,
                                pos,
                                alt,
                            )
                            && other_anchor.distance(edit_anchor) <= 2.5
                        {
                            entries.push(ReshapeEntry {
                                target: SelectionTarget {
                                    layer: layer.id.clone(),
                                    element: other.id.clone(),
                                },
                                base_element: other.clone(),
                                action: other_action,
                            });
                        }
                    }
                }
                return Some((cursor, edit_anchor, target.clone(), entries));
            }
            if item_hit {
                return None;
            }
        }
        None
    }

    fn update_selection_gesture(
        &mut self,
        pos: Pos2,
        modifiers: egui::Modifiers,
        scene: &[DrawItem],
        p: &egui::Painter,
    ) {
        self.cancel_stale_selection_gesture();
        let Some(mut gesture) = self.object_gesture.take() else {
            return;
        };
        let current = gesture.scope.local(pos);
        if let GestureKind::Rotate { pivot, .. } = gesture.kind
            && let Some(delta) =
                geometry::rotation_delta(pivot, gesture.scope.local(gesture.latest), current, false)
        {
            gesture.angle += delta;
        }
        gesture.latest = pos;
        gesture.moved |= pos.distance(gesture.press) >= 3.;
        if !gesture.moved {
            self.object_gesture = Some(gesture);
            return;
        }
        p.ctx()
            .data_mut(|d| d.remove::<(f64, Pos2)>(egui::Id::new("nf2-pivot-click")));
        if matches!(gesture.kind, GestureKind::Marquee) {
            let marquee = Rect::from_two_pos(gesture.press, pos);
            let mut targets = if gesture.shift {
                gesture.original_selection.targets.clone()
            } else {
                vec![]
            };
            let eligible: HashMap<_, _> = self
                .editable_targets()
                .into_iter()
                .map(|target| (target.element.clone(), target))
                .collect();
            let mut indices = HashMap::<Id, usize>::new();
            let mut candidates: Vec<(SelectionTarget, Rect)> = Vec::new();
            for item in scene {
                let Some(id) = item.instance_path.first() else {
                    continue;
                };
                let Some(target) = eligible.get(id) else {
                    continue;
                };
                let rect = context_rect_to_screen(
                    mapped_world_bounds(item, p, gesture.scope.mapping),
                    gesture.scope.origin,
                    gesture.scope.zoom,
                );
                if !rect.is_finite() {
                    continue;
                }
                if let Some(&index) = indices.get(id) {
                    candidates[index].1 = candidates[index].1.union(rect);
                } else {
                    indices.insert(id.clone(), candidates.len());
                    candidates.push((target.clone(), rect));
                }
            }
            for (empty_target, empty_el) in self.empty_editable_instances(scene) {
                if eligible.contains_key(&empty_target.element)
                    && !indices.contains_key(&empty_target.element)
                    && empty_el.transform.x.is_finite()
                    && empty_el.transform.y.is_finite()
                {
                    let marker_screen = gesture.scope.mapping.edit_to_screen(
                        gesture.scope.origin,
                        gesture.scope.zoom,
                        Pos2::new(empty_el.transform.x as f32, empty_el.transform.y as f32),
                    );
                    indices.insert(empty_target.element.clone(), candidates.len());
                    candidates.push((
                        empty_target,
                        Rect::from_min_max(marker_screen, marker_screen),
                    ));
                }
            }
            targets.extend(
                candidates
                    .into_iter()
                    .filter(|(_, rect)| rect.is_finite() && marquee.contains_rect(*rect))
                    .map(|(target, _)| target),
            );
            if !targets.is_empty()
                && self
                    .selected_frame_range()
                    .is_some_and(|(start, end, _)| start == end)
            {
                self.clear_timeline_frame_selection();
            }
            self.set_selection(targets);
            self.object_gesture = Some(gesture);
            return;
        }
        if matches!(
            gesture.kind,
            GestureKind::Distort { .. } | GestureKind::Envelope { .. }
        ) {
            let press = gesture.scope.local(gesture.press);
            let current = gesture.scope.local(pos);
            let context_press = gesture.scope.mapping.edit_to_stage_point(press);
            let context_current = gesture.scope.mapping.edit_to_stage_point(current);
            let edit_to_context = gesture.scope.mapping.matrix();
            let deformed: Option<Vec<(SelectionTarget, Element)>> = match gesture.kind {
                GestureKind::Distort {
                    source_bounds,
                    initial_quad,
                    handle,
                } => initial_quad
                    .dragged(handle, context_press, context_current, modifiers.shift)
                    .and_then(|next_quad| {
                        let updated: Vec<_> = gesture
                            .base_elements
                            .iter()
                            .filter_map(|(target, base_el)| {
                                let el = geometry::deform_element_quad(
                                    base_el,
                                    edit_to_context,
                                    source_bounds,
                                    next_quad,
                                )?;
                                Some((target.clone(), el))
                            })
                            .collect();
                        (updated.len() == gesture.base_elements.len()).then(|| {
                            self.authoring_modify.distort_session =
                                Some(crate::authoring_modify::ActiveDistortSession {
                                    symbol: self.symbol_id().to_owned(),
                                    frame: self.frame,
                                    targets: self.selection.targets.clone(),
                                    source_bounds,
                                    quad: next_quad,
                                    base_elements: gesture.base_elements.clone(),
                                    last_applied_elements: updated.clone(),
                                });
                            updated
                        })
                    }),
                GestureKind::Envelope {
                    initial_cage,
                    handle,
                } => initial_cage
                    .dragged(handle, context_press, context_current)
                    .and_then(|next_cage| {
                        let updated: Vec<_> = gesture
                            .base_elements
                            .iter()
                            .filter_map(|(target, base_el)| {
                                let el = geometry::deform_element_envelope(
                                    base_el,
                                    edit_to_context,
                                    &next_cage,
                                )?;
                                Some((target.clone(), el))
                            })
                            .collect();
                        (updated.len() == gesture.base_elements.len()).then(|| {
                            let sym_id = self.symbol_id().to_owned();
                            let frame = self.frame;
                            for (target, base_el) in &gesture.base_elements {
                                self.authoring_modify
                                    .envelope_backups
                                    .entry((sym_id.clone(), frame, target.element.clone()))
                                    .or_insert_with(|| base_el.clone());
                            }
                            self.authoring_modify.envelope_session =
                                Some(crate::authoring_modify::ActiveEnvelopeSession {
                                    symbol: sym_id,
                                    frame,
                                    targets: self.selection.targets.clone(),
                                    cage: next_cage,
                                    base_elements: gesture.base_elements.clone(),
                                    last_applied_elements: updated.clone(),
                                });
                            updated
                        })
                    }),
                _ => None,
            };
            if let Some(updated_elements) = deformed {
                if !gesture.began {
                    self.history.begin(&self.project);
                    let mut layers_to_split = Vec::new();
                    for (target, _) in &gesture.targets {
                        if !layers_to_split.contains(&target.layer) {
                            layers_to_split.push(target.layer.clone());
                        }
                    }
                    for layer_id in &layers_to_split {
                        self.split_layer_for_stage_transform(layer_id);
                    }
                    gesture.began = true;
                }
                gesture.changed = true;
                let frame = self.frame;
                let updated_map: HashMap<&str, &Element> = updated_elements
                    .iter()
                    .map(|(target, el)| (target.element.as_str(), el))
                    .collect();
                for layer in &mut self.symbol_mut().timeline.layers {
                    if let Some(key) = layer.key_at_mut(frame) {
                        for element in &mut key.elements {
                            if let Some(new_el) = updated_map.get(element.id.as_str()) {
                                *element = (*new_el).clone();
                            }
                        }
                    }
                }
            }
            self.object_gesture = Some(gesture);
            return;
        }
        if let GestureKind::Reshape { edit_anchor } = gesture.kind {
            let origin = gesture.scope.origin;
            let snapped_screen = self.snap_drag(
                gesture.scope.mapping,
                origin,
                gesture.press,
                pos,
                edit_anchor,
            );
            let current_edit = position(gesture.scope.local(snapped_screen));
            let delta_edit = current_edit - edit_anchor;
            if modifiers.alt {
                for entry in &mut gesture.reshape_entries {
                    entry.action = entry.action.with_corner_modifier();
                }
                gesture.cursor = nf::ARROW_RESHAPE_CORNER;
            }
            if !gesture.began {
                self.history.begin(&self.project);
                let mut layers_to_split = Vec::new();
                for entry in &gesture.reshape_entries {
                    if !layers_to_split.contains(&entry.target.layer) {
                        layers_to_split.push(entry.target.layer.clone());
                    }
                }
                for layer_id in &layers_to_split {
                    self.split_layer_for_stage_transform(layer_id);
                }
                gesture.began = true;
            }
            let mut updated_map: HashMap<&str, Element> = HashMap::new();
            let active_drag = delta_edit.length_sq() > 1e-6;
            for entry in &gesture.reshape_entries {
                let reshaped = if active_drag {
                    let m = transform_matrix(entry.base_element.transform);
                    inverse_matrix(m).and_then(|inv| {
                        let local_anchor = crate::stage::affine(inv, edit_anchor);
                        let local_current = crate::stage::affine(inv, current_edit);
                        let local_delta = [
                            f64::from(local_current.x - local_anchor.x),
                            f64::from(local_current.y - local_anchor.y),
                        ];
                        let base_cmds =
                            crate::vector::editable_element_commands(&entry.base_element)?;
                        let new_cmds = crate::vector::apply_reshape_action(
                            &base_cmds,
                            entry.action,
                            local_delta,
                        )?;
                        let mut el = entry.base_element.clone();
                        crate::vector::write_editable_element_commands(&mut el, new_cmds);
                        Some(el)
                    })
                } else {
                    None
                };
                updated_map.insert(
                    entry.target.element.as_str(),
                    reshaped.unwrap_or_else(|| entry.base_element.clone()),
                );
            }
            let frame = self.frame;
            for layer in &mut self.symbol_mut().timeline.layers {
                if let Some(key) = layer.key_at_mut(frame) {
                    for element in &mut key.elements {
                        if let Some(new_el) = updated_map.get(element.id.as_str()) {
                            *element = new_el.clone();
                        }
                    }
                }
            }
            gesture.changed = active_drag;
            self.object_gesture = Some(gesture);
            return;
        }
        let originals: Vec<_> = gesture.targets.iter().map(|(_, t)| *t).collect();
        let other_originals: Vec<_> = gesture
            .other_keyframes
            .iter()
            .map(|(_, _, _, t)| *t)
            .collect();
        let press = gesture.scope.local(gesture.press);
        // Snapping (guides, grid): moves snap the selection's edges and centre; handles snap the
        // dragged handle point; scaling snaps the pointer.
        let origin = gesture.scope.origin;
        let current = match gesture.kind {
            GestureKind::Pivot { initial_world } => gesture.scope.local(self.snap_drag(
                gesture.scope.mapping,
                origin,
                gesture.press,
                pos,
                position(initial_world),
            )),
            GestureKind::Resize { bounds, handle } => {
                let anchor = position(geometry::transformed_point(
                    originals[0],
                    handle.point(bounds),
                ));
                gesture.scope.local(self.snap_drag(
                    gesture.scope.mapping,
                    origin,
                    gesture.press,
                    pos,
                    anchor,
                ))
            }
            GestureKind::BoxScale { bounds, handle, .. } => {
                let anchor = gesture
                    .scope
                    .mapping
                    .stage_to_edit_pos(position(handle.point(bounds)));
                gesture.scope.local(self.snap_drag(
                    gesture.scope.mapping,
                    origin,
                    gesture.press,
                    pos,
                    anchor,
                ))
            }
            GestureKind::Scale { .. } => {
                gesture
                    .scope
                    .local(self.snap_screen(gesture.scope.mapping, origin, pos))
            }
            _ => current,
        };
        let (transforms, other_transforms) = match gesture.kind {
            GestureKind::Move => {
                let mut delta = [current[0] - press[0], current[1] - press[1]];
                let mut lock = [false, false];
                if modifiers.shift {
                    if delta[0].abs() >= delta[1].abs() {
                        delta[1] = 0.;
                        lock[1] = true;
                    } else {
                        delta[0] = 0.;
                        lock[0] = true;
                    }
                }
                let bounds = *gesture.snap_bounds.get_or_insert_with(|| {
                    self.selection_geometry(scene, p, gesture.scope.mapping)
                        .map_or(Rect::NOTHING, |g| g.world)
                });
                delta = self.snap_move(
                    gesture.scope.mapping,
                    origin,
                    bounds,
                    position(press),
                    delta,
                    lock,
                );
                if let Some(gp) = gesture.initial_group_pivot {
                    self.authoring_modify.group_pivot = Some((
                        self.selection.targets.clone(),
                        [gp[0] + delta[0], gp[1] + delta[1]],
                    ));
                }
                let translate = |list: &[Transform]| -> Option<Vec<Transform>> {
                    let moved: Vec<_> = list
                        .iter()
                        .map(|t| Transform {
                            x: t.x + delta[0],
                            y: t.y + delta[1],
                            ..*t
                        })
                        .collect();
                    moved
                        .iter()
                        .all(|t| {
                            t.x.is_finite()
                                && t.y.is_finite()
                                && t.x.abs() <= 1e12
                                && t.y.abs() <= 1e12
                        })
                        .then_some(moved)
                };
                let main = translate(&originals);
                let others = if other_originals.is_empty() {
                    None
                } else {
                    translate(&other_originals)
                };
                (main, others)
            }
            GestureKind::Pivot { .. } => {
                let main = if originals.len() == 1 {
                    inverse_matrix(transform_matrix(originals[0])).and_then(|inv| {
                        let lx = inv[0] * current[0] + inv[2] * current[1] + inv[4];
                        let ly = inv[1] * current[0] + inv[3] * current[1] + inv[5];
                        (lx.is_finite() && ly.is_finite() && lx.abs() <= 1e9 && ly.abs() <= 1e9)
                            .then_some(vec![Transform {
                                pivot: Some([lx, ly]),
                                ..originals[0]
                            }])
                    })
                } else {
                    if current[0].is_finite() && current[1].is_finite() {
                        self.authoring_modify.group_pivot =
                            Some((self.selection.targets.clone(), current));
                    }
                    None
                };
                let others = if originals.len() == 1
                    && !other_originals.is_empty()
                    && let Some(ref main_vec) = main
                {
                    let new_pivot = main_vec[0].pivot;
                    Some(
                        other_originals
                            .iter()
                            .map(|t| Transform {
                                pivot: new_pivot,
                                ..*t
                            })
                            .collect(),
                    )
                } else {
                    None
                };
                (main, others)
            }
            GestureKind::Resize { bounds, handle } => {
                let opts = geometry::ResizeOptions {
                    from_center: modifiers.alt,
                    preserve_aspect: modifiers.shift,
                };
                let main = geometry::resize_single_with_pivot(
                    originals[0],
                    bounds,
                    handle,
                    press,
                    current,
                    opts,
                    originals[0].pivot,
                )
                .map(|t| vec![t]);
                let others = if other_originals.is_empty() {
                    None
                } else {
                    other_originals
                        .iter()
                        .map(|&orig| {
                            geometry::resize_single_with_pivot(
                                orig, bounds, handle, press, current, opts, orig.pivot,
                            )
                        })
                        .collect::<Option<Vec<_>>>()
                };
                (main, others)
            }
            GestureKind::BoxScale {
                bounds,
                handle,
                center,
            } => {
                let opts = geometry::ResizeOptions {
                    from_center: modifiers.alt,
                    preserve_aspect: modifiers.shift,
                };
                let context_press = gesture.scope.mapping.edit_to_stage_point(press);
                let context_current = gesture.scope.mapping.edit_to_stage_point(current);
                let edit_to_context = gesture.scope.mapping.matrix();
                let main = geometry::scale_box_in_context(
                    &originals,
                    edit_to_context,
                    bounds,
                    handle,
                    center,
                    context_press,
                    context_current,
                    opts,
                );
                let others = if other_originals.is_empty() {
                    None
                } else {
                    geometry::scale_box_in_context(
                        &other_originals,
                        edit_to_context,
                        bounds,
                        handle,
                        center,
                        context_press,
                        context_current,
                        opts,
                    )
                };
                (main, others)
            }
            GestureKind::Scale {
                context_pivot,
                context_center,
            } => {
                let context_anchor = if modifiers.alt {
                    context_center
                } else {
                    context_pivot
                };
                let context_press = gesture.scope.mapping.edit_to_stage_point(press);
                let context_current = gesture.scope.mapping.edit_to_stage_point(current);
                let factor =
                    geometry::uniform_scale_factor(context_anchor, context_press, context_current);
                let anchor = gesture.scope.mapping.stage_to_edit_point(context_anchor);
                let main = factor
                    .and_then(|factor| geometry::uniform_scale_many_by(&originals, anchor, factor));
                let others = if other_originals.is_empty() {
                    None
                } else {
                    factor.and_then(|factor| {
                        geometry::uniform_scale_many_by(&other_originals, anchor, factor)
                    })
                };
                (main, others)
            }
            GestureKind::Rotate {
                single: true,
                pivot,
                local_bounds,
            } => {
                let main = geometry::rotate_single_about_by(
                    originals[0],
                    pivot,
                    gesture.angle,
                    modifiers.shift,
                )
                .map(|t| vec![t]);
                let others = if other_originals.is_empty() {
                    None
                } else {
                    other_originals
                        .iter()
                        .map(|&orig| {
                            let other_pivot = local_bounds
                                .map(|lb| {
                                    let lp = orig.pivot.unwrap_or_else(|| lb.center());
                                    geometry::transformed_point(orig, lp)
                                })
                                .unwrap_or(pivot);
                            geometry::rotate_single_about_by(
                                orig,
                                other_pivot,
                                gesture.angle,
                                modifiers.shift,
                            )
                        })
                        .collect::<Option<Vec<_>>>()
                };
                (main, others)
            }
            GestureKind::Rotate {
                single: false,
                pivot,
                ..
            } => {
                let main =
                    geometry::rotate_many_by(&originals, pivot, gesture.angle, modifiers.shift);
                let others = if other_originals.is_empty() {
                    None
                } else {
                    geometry::rotate_many_by(
                        &other_originals,
                        pivot,
                        gesture.angle,
                        modifiers.shift,
                    )
                };
                (main, others)
            }
            GestureKind::Skew {
                horizontal,
                edge,
                opposite,
                center,
            } => {
                let axis = if horizontal { 0 } else { 1 };
                let anchor = if modifiers.alt { center } else { opposite };
                let context_press = gesture.scope.mapping.edit_to_stage_point(press);
                let context_current = gesture.scope.mapping.edit_to_stage_point(current);
                let delta = context_current[axis] - context_press[axis];
                let main = geometry::skew_many_in_context(
                    &originals,
                    gesture.scope.mapping.matrix(),
                    horizontal,
                    edge,
                    anchor,
                    delta,
                );
                let others = if other_originals.is_empty() {
                    None
                } else {
                    geometry::skew_many_in_context(
                        &other_originals,
                        gesture.scope.mapping.matrix(),
                        horizontal,
                        edge,
                        anchor,
                        delta,
                    )
                };
                (main, others)
            }
            GestureKind::Reshape { .. }
            | GestureKind::Distort { .. }
            | GestureKind::Envelope { .. }
            | GestureKind::Marquee => {
                unreachable!()
            }
        };
        if let Some(transforms) = transforms {
            let others_ok = gesture.other_keyframes.is_empty() || other_transforms.is_some();
            if others_ok {
                let other_changed = other_transforms
                    .as_ref()
                    .is_some_and(|ot| *ot != other_originals);
                let want_duplicate = matches!(gesture.kind, GestureKind::Move)
                    && (gesture.duplicate || modifiers.alt);
                gesture.changed = gesture.duplicated || originals != transforms || other_changed;
                if gesture.changed && !gesture.began {
                    self.history.begin(&self.project);
                    if want_duplicate {
                        let sampled_map: HashMap<SelectionTarget, Element> =
                            self.sampled_targets().into_iter().collect();
                        let source_targets: Vec<(SelectionTarget, Element)> = gesture
                            .targets
                            .iter()
                            .filter_map(|(target, orig_t)| {
                                let mut el = sampled_map.get(target)?.clone();
                                el.transform = *orig_t;
                                Some((target.clone(), el))
                            })
                            .collect();
                        if !source_targets.is_empty() {
                            gesture.targets =
                                self.duplicate_targets_with_offset(source_targets, 0.0, 0.0);
                            gesture.other_keyframes.clear();
                            gesture.duplicated = true;
                            gesture.changed = true;
                            if let Some((_, gp)) = &mut self.authoring_modify.group_pivot {
                                let pos = *gp;
                                self.authoring_modify.group_pivot =
                                    Some((self.selection.targets.clone(), pos));
                            }
                        }
                    } else {
                        let multiple = self.timeline_edit.edit_multiple;
                        let (start, end) = if multiple {
                            self.onion_range()
                        } else {
                            (self.frame, self.frame)
                        };
                        let mut layers_to_split = Vec::new();
                        for (target, _) in &gesture.targets {
                            if layers_to_split.contains(&target.layer) {
                                continue;
                            }
                            let should_split = if !multiple {
                                true
                            } else {
                                self.symbol()
                                    .timeline
                                    .layers
                                    .iter()
                                    .find(|l| l.id == target.layer)
                                    .and_then(|l| l.key_at(self.frame))
                                    .is_some_and(|k| {
                                        !(start..=end).contains(&k.frame)
                                            && k.elements.iter().any(|e| e.id == target.element)
                                    })
                            };
                            if should_split {
                                layers_to_split.push(target.layer.clone());
                            }
                        }
                        let apply_tween = !matches!(gesture.kind, GestureKind::Pivot { .. });
                        for layer_id in &layers_to_split {
                            if apply_tween {
                                self.split_layer_for_stage_transform(layer_id);
                            } else {
                                self.ensure_key_for(layer_id, false);
                            }
                        }
                    }
                    gesture.began = true;
                } else if gesture.began && !gesture.duplicated && want_duplicate {
                    // Pressing Option/Alt mid-drag restores originals and switches to moving copies.
                    let frame = self.frame;
                    let orig_map: HashMap<_, _> = gesture
                        .targets
                        .iter()
                        .map(|(target, orig_t)| (target.element.as_str(), *orig_t))
                        .collect();
                    let multiple = self.timeline_edit.edit_multiple;
                    for layer in &mut self.symbol_mut().timeline.layers {
                        let key_opt = if multiple {
                            layer.keyframes.iter_mut().find(|k| k.frame == frame)
                        } else {
                            layer.key_at_mut(frame)
                        };
                        if let Some(key) = key_opt {
                            for element in &mut key.elements {
                                if let Some(orig_t) = orig_map.get(element.id.as_str()) {
                                    element.transform = *orig_t;
                                }
                            }
                        }
                    }
                    let mut restore_other_by_keyframe: HashMap<
                        (&str, u32),
                        HashMap<&str, Transform>,
                    > = HashMap::new();
                    for (layer_id, key_frame, elem_id, orig_t) in &gesture.other_keyframes {
                        restore_other_by_keyframe
                            .entry((layer_id.as_str(), *key_frame))
                            .or_default()
                            .insert(elem_id.as_str(), *orig_t);
                    }
                    if !restore_other_by_keyframe.is_empty() {
                        for layer in &mut self.symbol_mut().timeline.layers {
                            let layer_id = layer.id.as_str();
                            for key in &mut layer.keyframes {
                                if let Some(elem_transforms) =
                                    restore_other_by_keyframe.get(&(layer_id, key.frame))
                                {
                                    for elem in &mut key.elements {
                                        if let Some(orig_t) = elem_transforms.get(elem.id.as_str())
                                        {
                                            elem.transform = *orig_t;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let sampled_map: HashMap<SelectionTarget, Element> =
                        self.sampled_targets().into_iter().collect();
                    let source_targets: Vec<(SelectionTarget, Element)> = gesture
                        .targets
                        .iter()
                        .filter_map(|(target, orig_t)| {
                            let mut el = sampled_map.get(target)?.clone();
                            el.transform = *orig_t;
                            Some((target.clone(), el))
                        })
                        .collect();
                    if !source_targets.is_empty() {
                        gesture.targets =
                            self.duplicate_targets_with_offset(source_targets, 0.0, 0.0);
                        gesture.other_keyframes.clear();
                        gesture.duplicated = true;
                        gesture.changed = true;
                        if let Some((_, gp)) = &mut self.authoring_modify.group_pivot {
                            let pos = *gp;
                            self.authoring_modify.group_pivot =
                                Some((self.selection.targets.clone(), pos));
                        }
                    }
                }
                if gesture.began {
                    let frame = self.frame;
                    let all_skew = transforms.iter().any(|t| t.skew != 0.)
                        || (!gesture.duplicated
                            && other_transforms
                                .as_ref()
                                .is_some_and(|ot| ot.iter().any(|t| t.skew != 0.)));
                    let all_pivot = transforms.iter().any(|t| t.pivot.is_some())
                        || (!gesture.duplicated
                            && other_transforms
                                .as_ref()
                                .is_some_and(|ot| ot.iter().any(|t| t.pivot.is_some())));
                    // Affine axes (skew) need document format 5; custom pivots need format 7.
                    if all_skew {
                        self.project.format_version = self.project.format_version.max(5);
                    }
                    if all_pivot {
                        self.project.format_version = self.project.format_version.max(7);
                    }
                    let changed: HashMap<_, _> = gesture
                        .targets
                        .iter()
                        .zip(transforms)
                        .map(|((target, _), transform)| (target.element.as_str(), transform))
                        .collect();
                    let multiple = self.timeline_edit.edit_multiple && !gesture.duplicated;
                    let (edit_start, edit_end) = if multiple {
                        self.onion_range()
                    } else {
                        (frame, frame)
                    };
                    for layer in &mut self.symbol_mut().timeline.layers {
                        let key_opt = if multiple {
                            if layer.keyframes.iter().any(|k| k.frame == frame) {
                                layer.keyframes.iter_mut().find(|k| k.frame == frame)
                            } else if layer
                                .key_at(frame)
                                .is_some_and(|k| !(edit_start..=edit_end).contains(&k.frame))
                            {
                                layer.key_at_mut(frame)
                            } else {
                                None
                            }
                        } else {
                            layer.key_at_mut(frame)
                        };
                        if let Some(key) = key_opt {
                            for element in &mut key.elements {
                                if let Some(transform) = changed.get(element.id.as_str()) {
                                    element.transform = *transform;
                                }
                            }
                        }
                    }
                    if !gesture.duplicated
                        && let Some(other_transforms) = other_transforms
                    {
                        let mut other_by_keyframe: HashMap<(&str, u32), HashMap<&str, Transform>> =
                            HashMap::new();
                        for ((layer_id, key_frame, elem_id, _), new_transform) in
                            gesture.other_keyframes.iter().zip(other_transforms)
                        {
                            other_by_keyframe
                                .entry((layer_id.as_str(), *key_frame))
                                .or_default()
                                .insert(elem_id.as_str(), new_transform);
                        }
                        if !other_by_keyframe.is_empty() {
                            for layer in &mut self.symbol_mut().timeline.layers {
                                let layer_id = layer.id.as_str();
                                for key in &mut layer.keyframes {
                                    if let Some(elem_transforms) =
                                        other_by_keyframe.get(&(layer_id, key.frame))
                                    {
                                        for elem in &mut key.elements {
                                            if let Some(new_transform) =
                                                elem_transforms.get(elem.id.as_str())
                                            {
                                                elem.transform = *new_transform;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        self.object_gesture = Some(gesture);
    }

    /// Classic Merge Drawing marquee semantics: crossing a raw fill or stroke cuts at the
    /// marquee boundary and selects only the enclosed fragments. Object Drawing placements and
    /// authored groups remain whole objects.
    fn split_marquee_merge_geometry(&mut self, gesture: &SelectionGesture) {
        if !gesture.moved || !matches!(gesture.kind, GestureKind::Marquee) {
            return;
        }
        let screen_rect = Rect::from_two_pos(gesture.press, gesture.latest);
        if screen_rect.width() <= 0.5 || screen_rect.height() <= 0.5 {
            return;
        }
        let corners = [
            screen_rect.left_top(),
            screen_rect.right_top(),
            screen_rect.right_bottom(),
            screen_rect.left_bottom(),
        ]
        .map(|point| gesture.scope.local(point));
        let polygon = vec![
            PathCommand::MoveTo {
                x: corners[0][0],
                y: corners[0][1],
            },
            PathCommand::LineTo {
                x: corners[1][0],
                y: corners[1][1],
            },
            PathCommand::LineTo {
                x: corners[2][0],
                y: corners[2][1],
            },
            PathCommand::LineTo {
                x: corners[3][0],
                y: corners[3][1],
            },
            PathCommand::Close,
        ];
        let editable_layers: HashSet<_> = self
            .editable_targets()
            .into_iter()
            .map(|target| target.layer)
            .collect();
        let mut candidate = self.project.clone();
        let symbol_id = self.symbol_id().to_owned();
        let Some(symbol) = candidate.symbol_mut(&symbol_id) else {
            return;
        };
        let mut selected = Vec::new();
        for layer in &mut symbol.timeline.layers {
            if !editable_layers.contains(&layer.id) {
                continue;
            }
            let layer_id = layer.id.clone();
            let result = edit_ungrouped_merge_shapes(layer, self.frame, |elements| {
                split_merge_geometry_by_polygon(elements, &polygon)
            });
            match result {
                Some(Ok(ids)) => selected.extend(ids.into_iter().map(|element| SelectionTarget {
                    layer: layer_id.clone(),
                    element,
                })),
                Some(Err(error)) => {
                    self.message(format!("Marquee could not split drawing geometry: {error}"));
                    return;
                }
                None => {}
            }
        }
        if selected.is_empty() {
            return;
        }
        candidate.upgrade_format_for_features();
        if let Err(error) = candidate.validate() {
            self.message(format!(
                "Marquee could not preserve valid drawing geometry: {error}"
            ));
            return;
        }
        let mut targets = self.selection.targets.clone();
        targets.extend(selected);
        if candidate != self.project {
            self.transact_named("Marquee split geometry", |editor| {
                editor.project = candidate;
            });
        }
        self.set_selection(targets);
    }

    pub(crate) fn selection_stage(
        &mut self,
        ui: &egui::Ui,
        p: &egui::Painter,
        mapping: StageMapping,
        origin: Pos2,
        scene: &[DrawItem],
        response: &egui::Response,
    ) {
        let rect = response.rect;
        self.cancel_stale_selection_gesture();
        if self.object_gesture.as_ref().is_some_and(|g| {
            g.scope.origin != origin || g.scope.zoom != self.zoom || g.scope.mapping != mapping
        }) {
            self.cancel_selection_gesture();
        }
        self.normalize_targets();
        let zoom = self.zoom;
        let screen = |point: Pos2| mapping.edit_to_screen(origin, zoom, point);
        let geometry = self.selection_geometry(scene, p, mapping);
        // Free Transform zones, first match wins: handles, then skew edges, then rotate corners.
        let mut zones: Vec<(Zone, GestureKind, Cursor)> = Vec::new();
        let mut cmd_corner_distort_zones: Vec<(Rect, GestureKind, Cursor)> = Vec::new();
        let mut transform_frame = None;
        let mut transform_pivot_screen = None;
        if let Some(g) = &geometry {
            let frame = context_rect_to_screen(g.context_world, origin, zoom);
            let collapsed_empty_symbols = frame.width() <= 1e-3
                && frame.height() <= 1e-3
                && !g.boxes.is_empty()
                && g.boxes
                    .iter()
                    .all(|(_, _, _, k, _)| *k == cv::SelectionKind::Symbol);
            if self.tool == Tool::Transform {
                if !collapsed_empty_symbols {
                    use crate::authoring_tools::FreeTransformMode;
                    use geometry::ResizeHandle as H;
                    const BOX: [H; 8] = [
                        H::NorthWest,
                        H::NorthEast,
                        H::SouthEast,
                        H::SouthWest,
                        H::North,
                        H::East,
                        H::South,
                        H::West,
                    ];
                    let active_mode = self.active_free_transform_mode();
                    transform_frame = Some(frame);
                    let context_world = bounds(g.context_world);
                    let pal = neoflash_ui::palette(p.ctx());
                    let ctx_to_screen = |pt: geometry::Point| -> Pos2 {
                        origin + egui::vec2(pt[0] as f32, pt[1] as f32) * zoom
                    };

                    if active_mode == FreeTransformMode::Envelope {
                        let sampled = self.sampled_targets();
                        let session_valid = self
                            .authoring_modify
                            .envelope_session
                            .as_ref()
                            .is_some_and(|s| {
                                s.symbol == self.symbol_id()
                                    && s.frame == self.frame
                                    && s.targets == self.selection.targets
                                    && s.last_applied_elements == sampled
                            });
                        if !session_valid {
                            let cage = geometry::EnvelopeCage::from_bounds(context_world);
                            self.authoring_modify.envelope_session =
                                Some(crate::authoring_modify::ActiveEnvelopeSession {
                                    symbol: self.symbol_id().to_owned(),
                                    frame: self.frame,
                                    targets: self.selection.targets.clone(),
                                    cage,
                                    base_elements: sampled.clone(),
                                    last_applied_elements: sampled,
                                });
                        }
                        if let Some(session) = &self.authoring_modify.envelope_session {
                            let cage = session.cage;
                            let ref_rect = Rect::from_min_max(
                                ctx_to_screen(cage.bounds.min),
                                ctx_to_screen(cage.bounds.max),
                            );
                            p.rect_stroke(
                                ref_rect,
                                0.0,
                                Stroke::new(1.0_f32, pal.accent_default),
                                egui::StrokeKind::Inside,
                            );
                            for seg in 0..8 {
                                let mut prev_pt = ctx_to_screen(cage.boundary_segment(seg, 0.0));
                                for step in 1..=12 {
                                    let next_pt = ctx_to_screen(
                                        cage.boundary_segment(seg, step as f64 / 12.0),
                                    );
                                    p.line_segment(
                                        [prev_pt, next_pt],
                                        Stroke::new(1.0_f32, pal.accent_default),
                                    );
                                    prev_pt = next_pt;
                                }
                            }
                            for i in 0..8 {
                                let a = ctx_to_screen(cage.anchors[i]);
                                let tp = ctx_to_screen(cage.tangent_prev[i]);
                                let tn = ctx_to_screen(cage.tangent_next[i]);
                                p.line_segment([a, tp], Stroke::new(1.0_f32, pal.accent_default));
                                p.line_segment([a, tn], Stroke::new(1.0_f32, pal.accent_default));
                            }
                            // Register anchor squares first in `zones` so overlapping anchor/tangent hits prefer the anchor if exact, then paint tangents and anchors.
                            for i in 0..8 {
                                let pos = ctx_to_screen(cage.anchors[i]);
                                let h_rect = Rect::from_center_size(pos, egui::Vec2::splat(7.5));
                                zones.push((
                                    Zone::Handle(h_rect),
                                    GestureKind::Envelope {
                                        initial_cage: cage,
                                        handle: geometry::EnvelopeHandle::Anchor(i),
                                    },
                                    nf::ARROW_MOVE,
                                ));
                            }
                            for i in 0..8 {
                                for (pt, handle) in [
                                    (
                                        cage.tangent_prev[i],
                                        geometry::EnvelopeHandle::TangentPrev(i),
                                    ),
                                    (
                                        cage.tangent_next[i],
                                        geometry::EnvelopeHandle::TangentNext(i),
                                    ),
                                ] {
                                    let pos = ctx_to_screen(pt);
                                    p.circle_filled(pos, 4.0, pal.bg_panel);
                                    p.circle_filled(pos, 2.5, pal.text_primary);
                                    p.circle_stroke(
                                        pos,
                                        4.0,
                                        Stroke::new(1.0_f32, pal.accent_default),
                                    );
                                    let h_rect =
                                        Rect::from_center_size(pos, egui::Vec2::splat(7.5));
                                    zones.push((
                                        Zone::Handle(h_rect),
                                        GestureKind::Envelope {
                                            initial_cage: cage,
                                            handle,
                                        },
                                        nf::ARROW_MOVE,
                                    ));
                                }
                            }
                            for i in 0..8 {
                                let pos = ctx_to_screen(cage.anchors[i]);
                                let sq = Rect::from_center_size(pos, egui::Vec2::splat(6.5));
                                p.rect_filled(sq, 0.0, pal.text_primary);
                                p.rect_stroke(
                                    sq.expand(0.75),
                                    0.0,
                                    Stroke::new(1.25_f32, pal.bg_panel),
                                    egui::StrokeKind::Outside,
                                );
                            }
                        }
                    } else if active_mode == FreeTransformMode::Distort {
                        let sampled = self.sampled_targets();
                        let session_valid = self
                            .authoring_modify
                            .distort_session
                            .as_ref()
                            .is_some_and(|s| {
                                s.symbol == self.symbol_id()
                                    && s.frame == self.frame
                                    && s.targets == self.selection.targets
                                    && s.last_applied_elements == sampled
                            });
                        if !session_valid {
                            let quad = geometry::DistortQuad::from_bounds(context_world);
                            self.authoring_modify.distort_session =
                                Some(crate::authoring_modify::ActiveDistortSession {
                                    symbol: self.symbol_id().to_owned(),
                                    frame: self.frame,
                                    targets: self.selection.targets.clone(),
                                    source_bounds: context_world,
                                    quad,
                                    base_elements: sampled.clone(),
                                    last_applied_elements: sampled,
                                });
                        }
                        if let Some(session) = &self.authoring_modify.distort_session {
                            let source_bounds = session.source_bounds;
                            let quad = session.quad;
                            for i in 0..4 {
                                let a = ctx_to_screen(quad.corners[i]);
                                let b = ctx_to_screen(quad.corners[(i + 1) % 4]);
                                p.line_segment([a, b], Stroke::new(1.0_f32, pal.accent_default));
                            }
                            let quad_center = ctx_to_screen(quad.center());
                            for box_handle in BOX {
                                let pos = ctx_to_screen(quad.handle_point(box_handle));
                                let h_rect = Rect::from_center_size(pos, egui::Vec2::splat(7.0));
                                p.rect_filled(h_rect, 0.0, pal.bg_panel);
                                p.rect_stroke(
                                    h_rect,
                                    0.0,
                                    Stroke::new(1.25_f32, pal.accent_default),
                                    egui::StrokeKind::Inside,
                                );
                                let cursor = crate::stage_cursor::resize_cursor(pos - quad_center);
                                zones.push((
                                    Zone::Handle(h_rect),
                                    GestureKind::Distort {
                                        source_bounds,
                                        initial_quad: quad,
                                        handle: box_handle,
                                    },
                                    cursor,
                                ));
                            }
                        }
                    } else {
                        // `NF2/Transform Box` (Scale / RotateAndSkew / FreeTransform) on the selection's stage bounds.
                        let degenerate_point_box =
                            !g.resizable && frame.width() <= 1e-3 && frame.height() <= 1e-3;
                        let rects =
                            cv::paint_transform_box(p, p.ctx(), frame, cv::TransformMode::Scale);
                        let pivot_world = g.world_pivot;
                        let pivot_screen = screen(position(pivot_world));
                        let pivot_displaced = pivot_screen.distance(frame.center()) > 0.5;
                        if !degenerate_point_box || pivot_displaced {
                            transform_pivot_screen = Some(pivot_screen);
                        }
                        if pivot_displaced {
                            cv::transformation_point(p, p.ctx(), pivot_screen);
                        }
                        let pivot_first =
                            (frame.width() > 18.0 && frame.height() > 18.0) || pivot_displaced;
                        if pivot_first {
                            zones.push((
                                Zone::Pivot(pivot_screen),
                                GestureKind::Pivot {
                                    initial_world: pivot_world,
                                },
                                nf::MOVE,
                            ));
                        }
                        let single = g.local.is_some() && g.initial.is_some();
                        let context_pivot = mapping.edit_to_stage_point(pivot_world);
                        let can_deform = self.can_distort_or_envelope_selection();
                        if matches!(
                            active_mode,
                            FreeTransformMode::FreeTransform | FreeTransformMode::Scale
                        ) && g.resizable
                        {
                            let is_curved_or_path = self.selected_sampled().is_some_and(|el| {
                                matches!(
                                    el.kind,
                                    ElementKind::Path { .. }
                                        | ElementKind::PaintedPath { .. }
                                        | ElementKind::Ellipse { .. }
                                )
                            });
                            for (rect, box_handle) in rects.iter().zip(BOX) {
                                let kind = if let (Some(local), Some(initial)) =
                                    (g.local, g.initial)
                                {
                                    let mapped_initial =
                                        mapping.map_matrix(transform_matrix(initial));
                                    let axis_aligned_in_context = (mapped_initial[1].abs() <= 1e-6
                                        && mapped_initial[2].abs() <= 1e-6)
                                        || (mapped_initial[0].abs() <= 1e-6
                                            && mapped_initial[3].abs() <= 1e-6);
                                    let use_box_scale = !axis_aligned_in_context
                                        && (initial.skew.abs() > 1e-4
                                            || is_curved_or_path
                                            || !box_handle.is_corner());
                                    if use_box_scale {
                                        GestureKind::BoxScale {
                                            bounds: context_world,
                                            handle: box_handle,
                                            center: context_pivot,
                                        }
                                    } else {
                                        // A single placement resizes in its own axes: the box handle drives the
                                        // local handle of the same kind nearest to it on screen.
                                        let distance = |h: &H| {
                                            screen(position(geometry::transformed_point(
                                                initial,
                                                h.point(local),
                                            )))
                                            .distance(rect.center())
                                        };
                                        let handle = H::ALL
                                            .into_iter()
                                            .filter(|h| h.is_corner() == box_handle.is_corner())
                                            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
                                            .unwrap_or(box_handle);
                                        GestureKind::Resize {
                                            bounds: local,
                                            handle,
                                        }
                                    }
                                } else if !box_handle.is_corner() {
                                    GestureKind::BoxScale {
                                        bounds: context_world,
                                        handle: box_handle,
                                        center: context_pivot,
                                    }
                                } else {
                                    GestureKind::Scale {
                                        context_pivot: box_handle.opposite().point(context_world),
                                        context_center: context_pivot,
                                    }
                                };
                                let cursor = crate::stage_cursor::resize_cursor(
                                    rect.center() - frame.center(),
                                );
                                zones.push((Zone::Handle(*rect), kind, cursor));
                                if active_mode == FreeTransformMode::FreeTransform
                                    && can_deform
                                    && box_handle.is_corner()
                                {
                                    let quad = geometry::DistortQuad::from_bounds(context_world);
                                    cmd_corner_distort_zones.push((
                                        rect.expand(3.0),
                                        GestureKind::Distort {
                                            source_bounds: context_world,
                                            initial_quad: quad,
                                            handle: box_handle,
                                        },
                                        cursor,
                                    ));
                                }
                            }
                        } else if active_mode == FreeTransformMode::RotateAndSkew {
                            // In `Rotate and Skew` sub-mode, corner handles rotate and edge midpoint handles skew.
                            for (rect, box_handle) in rects.iter().zip(BOX) {
                                if box_handle.is_corner() {
                                    zones.push((
                                        Zone::Handle(*rect),
                                        GestureKind::Rotate {
                                            single,
                                            pivot: pivot_world,
                                            local_bounds: g.local,
                                        },
                                        nf::ROTATE,
                                    ));
                                } else {
                                    let (horizontal, edge, opposite) = match box_handle {
                                        H::North => {
                                            (true, context_world.min[1], context_world.max[1])
                                        }
                                        H::South => {
                                            (true, context_world.max[1], context_world.min[1])
                                        }
                                        H::West => {
                                            (false, context_world.min[0], context_world.max[0])
                                        }
                                        H::East => {
                                            (false, context_world.max[0], context_world.min[0])
                                        }
                                        _ => unreachable!(),
                                    };
                                    let cursor = if horizontal { nf::SKEW_H } else { nf::SKEW_V };
                                    zones.push((
                                        Zone::Handle(*rect),
                                        GestureKind::Skew {
                                            horizontal,
                                            edge,
                                            opposite,
                                            center: context_pivot[if horizontal { 1 } else { 0 }],
                                        },
                                        cursor,
                                    ));
                                }
                            }
                        }
                        if !pivot_first && !degenerate_point_box {
                            zones.push((
                                Zone::Pivot(pivot_screen),
                                GestureKind::Pivot {
                                    initial_world: pivot_world,
                                },
                                nf::MOVE,
                            ));
                        }
                        if matches!(
                            active_mode,
                            FreeTransformMode::FreeTransform | FreeTransformMode::RotateAndSkew
                        ) {
                            let [nw, ne, se, sw, n, e, s, w] = rects.map(|r| r.center());
                            let edges = [
                                (nw, n, true, context_world.min[1], context_world.max[1]),
                                (n, ne, true, context_world.min[1], context_world.max[1]),
                                (sw, s, true, context_world.max[1], context_world.min[1]),
                                (s, se, true, context_world.max[1], context_world.min[1]),
                                (nw, w, false, context_world.min[0], context_world.max[0]),
                                (w, sw, false, context_world.min[0], context_world.max[0]),
                                (ne, e, false, context_world.max[0], context_world.min[0]),
                                (e, se, false, context_world.max[0], context_world.min[0]),
                            ];
                            for (from, to, horizontal, edge, opposite) in edges {
                                // Leave room around the handles; tiny boxes have no skew zone.
                                let gap = (to - from).normalized() * 9.;
                                if from.distance(to) <= 18. || !gap.is_finite() {
                                    continue;
                                }
                                let kind = GestureKind::Skew {
                                    horizontal,
                                    edge,
                                    opposite,
                                    center: context_pivot[if horizontal { 1 } else { 0 }],
                                };
                                let cursor = if horizontal { nf::SKEW_H } else { nf::SKEW_V };
                                zones.push((Zone::Edge(from + gap, to - gap), kind, cursor));
                            }
                            let rotate_frame = if degenerate_point_box {
                                frame.expand(7.0)
                            } else {
                                frame
                            };
                            for corner in [nw, ne, se, sw] {
                                let kind = GestureKind::Rotate {
                                    single,
                                    pivot: pivot_world,
                                    local_bounds: g.local,
                                };
                                zones.push((
                                    Zone::Rotate {
                                        corner,
                                        frame: rotate_frame,
                                    },
                                    kind,
                                    nf::ROTATE,
                                ));
                            }
                        }
                    }
                } else if matches!(
                    self.active_free_transform_mode(),
                    crate::authoring_tools::FreeTransformMode::FreeTransform
                        | crate::authoring_tools::FreeTransformMode::RotateAndSkew
                ) {
                    let single = g.local.is_some() && g.initial.is_some();
                    zones.push((
                        Zone::Rotate {
                            corner: frame.center(),
                            frame: frame.expand(9.0),
                        },
                        GestureKind::Rotate {
                            single,
                            pivot: g.world_pivot,
                            local_bounds: g.local,
                        },
                        nf::ROTATE,
                    ));
                }
            } else {
                // `NF2/Selection Box` around Object-mode placements; hatch mesh over Merge shapes.
                let any_merge = g.boxes.iter().any(|(_, _, _, _, merge)| *merge);
                let has_mask_layers = any_merge
                    && self.show_layer_masking(p.ctx())
                    && self.project.symbols.iter().any(|s| {
                        s.timeline
                            .layers
                            .iter()
                            .any(|l| l.properties.role == LayerRole::Mask)
                    });
                let authored = has_mask_layers.then(|| {
                    self.presented_interactive_authored_scene(self.show_layer_masking(p.ctx()))
                });
                let mapped_authored = authored.as_ref().map(|scene| mapping.map_scene(scene));
                let masks = mapped_authored
                    .as_ref()
                    .filter(|scene| !scene.clips.is_empty())
                    .map(|scene| crate::stage_clipping::ClipMeshes::new(&scene.clips, origin, zoom))
                    .transpose();
                let needs_items_by_root = any_merge
                    || g.boxes
                        .iter()
                        .any(|(_, _, _, kind, _)| *kind == cv::SelectionKind::TextDynamic);
                let mut items_by_root: HashMap<&Id, Vec<&DrawItem>> = HashMap::new();
                if needs_items_by_root {
                    for item in scene {
                        if let Some(root_id) = item.instance_path.first() {
                            items_by_root.entry(root_id).or_default().push(item);
                        }
                    }
                }
                let clips_by_path: HashMap<&[Id], &[Id]> = mapped_authored
                    .as_ref()
                    .filter(|scene| !scene.clips.is_empty())
                    .map(|scene| {
                        scene
                            .draws
                            .iter()
                            .map(|draw| {
                                (draw.item.instance_path.as_slice(), draw.clip_ids.as_slice())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                for (id, _, context_rect, kind, is_merge) in &g.boxes {
                    let rect = context_rect_to_screen(*context_rect, origin, zoom);
                    if *is_merge {
                        let masks = match &masks {
                            Ok(masks) => masks.as_ref(),
                            Err(error) => {
                                if self.status != *error {
                                    self.message(error.clone());
                                }
                                continue;
                            }
                        };
                        if let Some(items) = items_by_root.get(id) {
                            for item in items {
                                let mut mapped_item = (*item).clone();
                                mapped_item.transform = mapping.map_matrix(mapped_item.transform);
                                let clip_ids = clips_by_path
                                    .get(item.instance_path.as_slice())
                                    .copied()
                                    .unwrap_or(&[]);
                                if let Err(error) = crate::stage_clipping::paint_shape_selection(
                                    p,
                                    &mapped_item,
                                    origin,
                                    zoom,
                                    rect,
                                    masks.map(|m| (m, clip_ids)),
                                ) && self.status != error
                                {
                                    self.message(error);
                                }
                            }
                        }
                    } else if !(rect.width() <= 1e-3
                        && rect.height() <= 1e-3
                        && *kind == cv::SelectionKind::Symbol)
                    {
                        cv::paint_selection_box(p, p.ctx(), rect, *kind);
                        if *kind == cv::SelectionKind::TextDynamic
                            && let Some(items) = items_by_root.get(id)
                            && let Some(item) = items.first()
                        {
                            crate::text_boxes::paint_container_guides(p, &item.kind, |local_pt| {
                                let edit_pt = crate::stage::affine(item.transform, local_pt);
                                mapping.edit_to_screen(origin, zoom, edit_pt)
                            });
                        }
                    }
                }
            }
        }
        if !matches!(self.tool, Tool::Select | Tool::Transform) {
            return;
        }
        let move_cursor = if self.tool == Tool::Transform {
            nf::MOVE
        } else {
            nf::ARROW_MOVE
        };
        if let Some(pos) = ui.input(|input| input.pointer.hover_pos())
            && rect.contains(pos)
        {
            let local = mapping.screen_to_edit(origin, self.zoom, pos);
            let alt = ui.input(|input| input.modifiers.alt);
            let cmd = ui.input(|input| input.modifiers.command || input.modifiers.ctrl);
            let cmd_distort_cursor = cmd
                .then(|| {
                    cmd_corner_distort_zones
                        .iter()
                        .find(|(r, ..)| r.contains(pos))
                        .map(|(_, _, cursor)| *cursor)
                })
                .flatten();
            self.stage_cursor = Some(if let Some(gesture) = &self.object_gesture {
                gesture.cursor
            } else if let Some(cursor) = cmd_distort_cursor {
                cursor
            } else if let Some((_, _, cursor)) = zones.iter().find(|(zone, ..)| zone.contains(pos))
            {
                *cursor
            } else if transform_frame.is_some_and(|frame| frame.contains(pos)) {
                move_cursor
            } else {
                let authored =
                    self.presented_interactive_authored_scene(self.show_layer_masking(p.ctx()));
                let hit_index = authored.hit_index_with_coverage(&self.project);
                if let Some((reshape_cursor, ..)) = self.pick_reshape_target_with_hit_index(
                    scene,
                    p,
                    origin,
                    mapping,
                    pos,
                    alt,
                    Some(&hit_index),
                ) {
                    reshape_cursor
                } else if self
                    .pick_placement_with_hit_index(scene, p, local, mapping, Some(&hit_index))
                    .is_some()
                {
                    move_cursor
                } else {
                    nf::ARROW
                }
            });
        }
        let events = ui.input(|input| input.events.clone());
        for event in events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if rect.contains(pos)
                    && ui
                        .ctx()
                        .layer_id_at(pos)
                        .is_none_or(|layer| layer == response.layer_id) =>
                {
                    self.finish_edits();
                    self.playing = false;
                    let original_selection = self.selection.clone();
                    let local = mapping.screen_to_edit(origin, self.zoom, pos);
                    let cmd_distort = (modifiers.command || modifiers.ctrl)
                        .then(|| {
                            cmd_corner_distort_zones
                                .iter()
                                .find(|(r, ..)| r.contains(pos))
                                .map(|(_, kind, cursor)| (*kind, *cursor))
                        })
                        .flatten();
                    let zone = cmd_distort.or_else(|| {
                        zones
                            .iter()
                            .find(|(zone, ..)| zone.contains(pos))
                            .map(|(_, kind, cursor)| (*kind, *cursor))
                    });
                    if matches!(zone, Some((GestureKind::Pivot { .. }, _))) {
                        let pivot_click_id = egui::Id::new("nf2-pivot-click");
                        let now = ui.input(|i| i.time);
                        let double = ui
                            .ctx()
                            .data(|d| d.get_temp::<(f64, Pos2)>(pivot_click_id))
                            .is_some_and(|(t, prev)| {
                                now >= t && now - t <= 0.45 && prev.distance(pos) <= 8.0
                            });
                        if double {
                            ui.ctx()
                                .data_mut(|d| d.remove::<(f64, Pos2)>(pivot_click_id));
                            self.reset_transformation_point();
                            continue;
                        }
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(pivot_click_id, (now, pos)));
                    }
                    let press_authored =
                        self.presented_interactive_authored_scene(self.show_layer_masking(p.ctx()));
                    let press_hit_index = press_authored.hit_index_with_coverage(&self.project);
                    let reshape_pick = (!modifiers.shift)
                        .then(|| {
                            self.pick_reshape_target_with_hit_index(
                                scene,
                                p,
                                origin,
                                mapping,
                                pos,
                                modifiers.alt,
                                Some(&press_hit_index),
                            )
                        })
                        .flatten();
                    let hit = self.pick_placement_with_hit_index(
                        scene,
                        p,
                        local,
                        mapping,
                        Some(&press_hit_index),
                    );
                    // Preferences ▸ Shift-select off: clicking an object adds it without ⇧.
                    let additive =
                        modifiers.shift || (!self.workspace.shift_select && hit.is_some());
                    let mut cursor = move_cursor;
                    let mut reshape_entries = Vec::new();
                    let kind = if let Some((kind, zone_cursor)) = zone {
                        cursor = zone_cursor;
                        kind
                    } else if hit
                        .as_ref()
                        .is_none_or(|target| self.selection.targets.contains(target))
                        && transform_frame.is_some_and(|frame| frame.contains(pos))
                    {
                        // Free Transform: dragging anywhere inside the box moves the selection.
                        GestureKind::Move
                    } else if let Some((reshape_cursor, edit_anchor, _, entries)) = reshape_pick {
                        cursor = reshape_cursor;
                        reshape_entries = entries;
                        GestureKind::Reshape { edit_anchor }
                    } else if let Some(target) = &hit {
                        if self
                            .selected_frame_range()
                            .is_some_and(|(start, end, _)| start == end)
                        {
                            self.clear_timeline_frame_selection();
                        }
                        if !self.selection.targets.contains(target) {
                            let mut targets = if additive {
                                self.selection.targets.clone()
                            } else {
                                vec![]
                            };
                            targets.push(target.clone());
                            self.set_selection(targets);
                        }
                        GestureKind::Move
                    } else {
                        if !modifiers.shift {
                            self.clear_selection();
                            // A blank Stage click returns Properties from a Timeline frame/range
                            // to the document Stage, where the approved Background field lives.
                            self.clear_timeline_frame_selection();
                        }
                        cursor = nf::ARROW;
                        GestureKind::Marquee
                    };
                    let sampled_now = self.sampled_targets();
                    let targets: Vec<(SelectionTarget, Transform)> = sampled_now
                        .iter()
                        .map(|(target, element)| (target.clone(), element.transform))
                        .collect();
                    let base_elements: Vec<(SelectionTarget, Element)> = match kind {
                        GestureKind::Envelope { .. } => self
                            .authoring_modify
                            .envelope_session
                            .as_ref()
                            .filter(|s| {
                                s.symbol == self.symbol_id()
                                    && s.frame == self.frame
                                    && s.targets == self.selection.targets
                            })
                            .map(|s| s.base_elements.clone())
                            .unwrap_or_else(|| sampled_now.clone()),
                        GestureKind::Distort { .. } => self
                            .authoring_modify
                            .distort_session
                            .as_ref()
                            .filter(|s| {
                                s.symbol == self.symbol_id()
                                    && s.frame == self.frame
                                    && s.targets == self.selection.targets
                                    && s.last_applied_elements == sampled_now
                            })
                            .map(|s| s.base_elements.clone())
                            .unwrap_or_else(|| sampled_now.clone()),
                        _ => Vec::new(),
                    };
                    let other_keyframes = if self.timeline_edit.edit_multiple {
                        let (start, end) = self.onion_range();
                        let selected_set: HashSet<(&str, &str)> = targets
                            .iter()
                            .map(|(t, _)| (t.layer.as_str(), t.element.as_str()))
                            .collect();
                        let mut others = Vec::new();
                        let sym = self.symbol();
                        for layer in &sym.timeline.layers {
                            if layer.properties.role == LayerRole::Folder
                                || !layer_effectively_visible(&sym.timeline, layer)
                                || layer_effectively_locked(&sym.timeline, layer)
                                || !self.is_layer_id_effectively_soloed(&layer.id)
                            {
                                continue;
                            }
                            let layer_id = layer.id.as_str();
                            for key in &layer.keyframes {
                                if !(start..=end).contains(&key.frame) || key.frame == self.frame {
                                    continue;
                                }
                                for elem in &key.elements {
                                    if selected_set.contains(&(layer_id, elem.id.as_str())) {
                                        others.push((
                                            layer.id.clone(),
                                            key.frame,
                                            elem.id.clone(),
                                            elem.transform,
                                        ));
                                    }
                                }
                            }
                        }
                        others
                    } else {
                        vec![]
                    };
                    let initial_group_pivot = self
                        .authoring_modify
                        .group_pivot
                        .as_ref()
                        .filter(|(t, _)| *t == self.selection.targets)
                        .map(|(_, gp)| *gp);
                    self.object_gesture = Some(SelectionGesture {
                        scope: Scope::new(self, mapping, origin),
                        kind,
                        press: pos,
                        latest: pos,
                        original_selection,
                        targets,
                        base_elements,
                        reshape_entries,
                        other_keyframes,
                        hit,
                        shift: additive,
                        duplicate: modifiers.alt && matches!(kind, GestureKind::Move),
                        duplicated: false,
                        moved: false,
                        began: false,
                        changed: false,
                        angle: 0.,
                        snap_bounds: None,
                        initial_group_pivot,
                        cursor,
                    });
                }
                egui::Event::PointerMoved(pos) => {
                    self.update_selection_gesture(pos, ui.input(|i| i.modifiers), scene, p)
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                } => {
                    self.update_selection_gesture(pos, modifiers, scene, p);
                    if let Some(gesture) = self.object_gesture.as_ref()
                        && !gesture.moved
                        && matches!(
                            gesture.kind,
                            GestureKind::Move | GestureKind::Reshape { .. } | GestureKind::Marquee
                        )
                    {
                        let mut targets = if gesture.shift {
                            gesture.original_selection.targets.clone()
                        } else {
                            vec![]
                        };
                        if let Some(hit) = gesture.hit.clone() {
                            if gesture.shift && targets.contains(&hit) {
                                let group = self.grouped_targets(&hit);
                                targets.retain(|target| !group.contains(target));
                            } else {
                                targets.push(hit);
                            }
                        }
                        if !targets.is_empty()
                            && self
                                .selected_frame_range()
                                .is_some_and(|(start, end, _)| start == end)
                        {
                            self.clear_timeline_frame_selection();
                        }
                        self.set_selection(targets);
                    }
                    if let Some(gesture) = self
                        .object_gesture
                        .as_ref()
                        .filter(|gesture| {
                            gesture.moved && matches!(gesture.kind, GestureKind::Marquee)
                        })
                        .cloned()
                    {
                        self.split_marquee_merge_geometry(&gesture);
                    }
                    self.finish_selection_gesture();
                }
                egui::Event::PointerGone if !ui.input(|i| i.pointer.primary_down()) => {
                    self.cancel_selection_gesture();
                }
                _ => {}
            }
        }
        if let Some(g) = &self.object_gesture
            && matches!(g.kind, GestureKind::Marquee)
            && g.moved
        {
            cv::paint_marquee(p, p.ctx(), Rect::from_two_pos(g.press, g.latest));
        }
        let mut pivot_double_clicked = false;
        if self.tool == Tool::Transform
            && response.double_clicked()
            && !self.stage_view.guide_pointer
            && let Some(pivot_screen) = transform_pivot_screen
            && ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|pos| pos.distance(pivot_screen) <= 8.0)
        {
            self.reset_transformation_point();
            pivot_double_clicked = true;
        }
        let double_click_on_transform_handle = self.tool == Tool::Transform
            && response
                .interact_pointer_pos()
                .is_some_and(|pos| zones.iter().any(|(z, ..)| z.contains(pos)));
        let double_click_hits_selection = response.interact_pointer_pos().is_some_and(|pos| {
            self.pick_placement(
                scene,
                p,
                mapping.screen_to_edit(origin, self.zoom, pos),
                mapping,
            )
            .is_some_and(|target| self.selection.targets.contains(&target))
        });
        if matches!(self.tool, Tool::Select | Tool::Transform)
            && !pivot_double_clicked
            && !double_click_on_transform_handle
            && response.double_clicked()
            && !self.stage_view.guide_pointer
            && double_click_hits_selection
        {
            if self
                .selected_sampled()
                .is_some_and(|element| matches!(element.kind, ElementKind::Instance { .. }))
            {
                self.enter_selected_symbol_in_place();
            } else if self.selected_sampled().is_some_and(|e| {
                matches!(
                    e.kind,
                    ElementKind::Text { .. } | ElementKind::TextBox { .. }
                )
            }) {
                self.show_panel(crate::workspace::PanelId::Properties);
                self.focus_selected_text_editor(ui.ctx());
                if let Some(target) = self.selection.single().cloned() {
                    let caret = response
                        .interact_pointer_pos()
                        .and_then(|pos| {
                            let stage_pt = mapping.screen_to_edit(origin, self.zoom, pos);
                            let sampled = self.selected_sampled()?;
                            let local_pt = crate::stage::inverse(
                                transform_matrix(sampled.transform),
                                stage_pt,
                            )?;
                            let geom = self.stage_text_geometry(Some(p), &sampled.kind)?;
                            Some(geom.hit_test_utf16(local_pt))
                        })
                        .unwrap_or_else(|| {
                            self.selected_sampled()
                                .and_then(|e| e.kind.text_utf16_len())
                                .unwrap_or(0)
                        });
                    self.enter_stage_text_edit(target, caret, None);
                }
            } else if let Some(target) = self.selection.single().cloned() {
                self.expand_merge_double_click_selection(&target);
            }
        }
    }

    /// Double-clicking a Merge-mode fill selects the fill and its adjacent Merge strokes;
    /// double-clicking a Merge-mode stroke selects all connected Merge stroke segments.
    pub(crate) fn expand_merge_double_click_selection(&mut self, target: &SelectionTarget) {
        let Some(layer_idx) = self.target_layer_index(target) else {
            return;
        };
        let Some(key) = self.symbol().timeline.layers[layer_idx].key_at(self.frame) else {
            return;
        };
        let Some(el) = key.elements.iter().find(|e| e.id == target.element) else {
            return;
        };
        if !el.merge {
            return;
        }
        let ids = if is_merge_fill(el) {
            merge_fill_adjacent_stroke_ids(&key.elements, &target.element)
        } else if is_merge_stroke(el) {
            merge_connected_stroke_ids(&key.elements, &target.element)
        } else {
            Vec::new()
        };
        if ids.len() > 1 {
            let targets = ids
                .into_iter()
                .map(|element| SelectionTarget {
                    layer: target.layer.clone(),
                    element,
                })
                .collect();
            self.set_selection(targets);
        }
    }

    /// Reset the Free Transform transformation point (pivot) to the selection's default centre,
    /// or snap a symbol instance's default centre pivot to its registration point `(0, 0)`.
    pub(crate) fn reset_transformation_point(&mut self) {
        if let Some(target) = self.selection.single().cloned() {
            if !self.target_editable(&target) {
                return;
            }
            let Some(sampled) = self.selected_sampled() else {
                return;
            };
            let is_instance = matches!(sampled.kind, ElementKind::Instance { .. });
            if sampled.transform.pivot.is_none() && !is_instance {
                return;
            }
            let next_pivot = if sampled.transform.pivot.is_some() {
                None
            } else {
                Some([0.0, 0.0])
            };
            self.transact(|s| {
                if next_pivot.is_some() {
                    s.project.format_version = s.project.format_version.max(7);
                }
                s.ensure_key_for(&target.layer, false);
                if let Some(layer_idx) = s.target_layer_index(&target) {
                    let frame = s.frame;
                    if let Some(el) = s.symbol_mut().timeline.layers[layer_idx]
                        .key_at_mut(frame)
                        .and_then(|k| k.elements.iter_mut().find(|e| e.id == target.element))
                    {
                        el.transform.pivot = next_pivot;
                    }
                }
            });
        } else if self
            .authoring_modify
            .group_pivot
            .as_ref()
            .is_some_and(|(t, _)| *t == self.selection.targets)
        {
            self.authoring_modify.group_pivot = None;
        }
    }

    pub(crate) fn shape_stage(
        &mut self,
        ui: &egui::Ui,
        p: &egui::Painter,
        mapping: StageMapping,
        origin: Pos2,
        _page: Rect,
        rect: Rect,
    ) {
        let stale = self.shape_draft.as_ref().is_some_and(|draft| {
            !draft.scope.matches(self)
                || draft.scope.origin != origin
                || draft.scope.zoom != self.zoom
                || draft.scope.mapping != mapping
                || draft.tool != self.tool
                || !self.layer_editable()
                || self
                    .symbol()
                    .timeline
                    .layers
                    .get(self.layer)
                    .is_none_or(|layer| layer.id != draft.layer)
        });
        if stale {
            self.shape_draft = None;
        }
        for event in ui.input(|input| input.events.clone()) {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } if matches!(self.tool, Tool::Rectangle | Tool::Ellipse | Tool::Text)
                    && !(self.tool == Tool::Text && self.stage_text_edit.pointer_dragging)
                    && rect.contains(pos)
                    && self.layer_editable()
                    && ui
                        .ctx()
                        .layer_id_at(pos)
                        .is_none_or(|layer| layer == ui.layer_id()) =>
                {
                    self.finish_edits();
                    self.clear_selection();
                    self.playing = false;
                    let start = self.snap_screen(mapping, origin, pos);
                    self.shape_draft = Some(ShapeDraft {
                        scope: Scope::new(self, mapping, origin),
                        layer: self.symbol().timeline.layers[self.layer].id.clone(),
                        tool: self.tool,
                        start,
                    });
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                } => {
                    if let Some(draft) = self.shape_draft.take() {
                        let pos = self.snap_screen(mapping, origin, pos);
                        self.stage_view.snap_ring = None;
                        let bounds = shape_draft_bounds(&draft, pos, modifiers);
                        let screen_edges = mapped_local_edge_screen_lengths(
                            bounds,
                            draft.scope.mapping,
                            draft.scope.zoom,
                        );
                        if screen_edges[0] > 2. && screen_edges[1] > 2. {
                            if draft.tool == Tool::Text {
                                self.create_stage_text(ui.ctx(), bounds.min, Some(bounds));
                                continue;
                            }
                            let mut transform = Transform {
                                x: bounds.min.x as f64,
                                y: bounds.min.y as f64,
                                ..Default::default()
                            };
                            let kind = if draft.tool == Tool::Rectangle {
                                if !self.authoring_tools.rect_options.is_default() {
                                    transform.primitive = Some(PrimitiveOptions::Rectangle(
                                        self.authoring_tools.rect_options,
                                    ));
                                }
                                ElementKind::Rectangle {
                                    width: bounds.width() as f64,
                                    height: bounds.height() as f64,
                                    fill: self.fill,
                                    stroke: self.stroke,
                                    stroke_width: self.stroke_width,
                                }
                            } else {
                                if !self.authoring_tools.oval_options.is_default() {
                                    transform.primitive = Some(PrimitiveOptions::Oval(
                                        self.authoring_tools.oval_options,
                                    ));
                                }
                                ElementKind::Ellipse {
                                    width: bounds.width() as f64,
                                    height: bounds.height() as f64,
                                    fill: self.fill,
                                    stroke: self.stroke,
                                    stroke_width: self.stroke_width,
                                }
                            };
                            self.add_shape_with_active_paint(kind, transform, true);
                            self.authoring_tools.primitive_drawn_selection = true;
                        } else {
                            self.clear_selection();
                        }
                    }
                }
                egui::Event::Key {
                    key: key @ (egui::Key::ArrowUp | egui::Key::ArrowDown),
                    pressed: true,
                    modifiers,
                    ..
                } if self
                    .shape_draft
                    .as_ref()
                    .is_some_and(|d| d.tool == Tool::Rectangle) =>
                {
                    let step = if modifiers.shift { 10.0 } else { 2.0 };
                    let delta = if key == egui::Key::ArrowUp {
                        step
                    } else {
                        -step
                    };
                    for r in &mut self.authoring_tools.rect_options.corner_radii {
                        *r = (*r + delta).clamp(0.0, 200.0);
                    }
                }
                _ => {}
            }
        }
        if self.shape_draft.is_some()
            && let Some(pos) = ui.input(|input| input.pointer.latest_pos())
            && let pos = self.snap_screen(mapping, origin, pos)
            && let Some(draft) = &self.shape_draft
        {
            let modifiers = ui.input(|input| input.modifiers);
            let local_bounds = shape_draft_bounds(draft, pos, modifiers);
            let screen = |pt: Pos2| draft.scope.screen(pt);
            let palette = UiPalette::current(p.ctx());
            // Keep the gesture overlay, but follow the same oval/rounded-rectangle contour as the
            // committed primitive (including arcs, inner radius and corner radii).
            let contour = match draft.tool {
                Tool::Ellipse => Some(oval_path_commands(
                    local_bounds.width() as f64,
                    local_bounds.height() as f64,
                    self.authoring_tools.oval_options,
                )),
                Tool::Rectangle if !self.authoring_tools.rect_options.is_default() => {
                    Some(rectangle_path_commands(
                        local_bounds.width() as f64,
                        local_bounds.height() as f64,
                        self.authoring_tools.rect_options,
                    ))
                }
                _ => None,
            };
            let max_scale = draft.scope.mapping.scale_bounds().1.max(1e-12) as f32;
            for (width, color) in [(3.0_f32, palette.overlay_halo), (1.0_f32, palette.overlay)] {
                if let Some(commands) = &contour {
                    crate::vector::paint_path(
                        p,
                        commands,
                        crate::vector::PathPaint {
                            rule: FillRule::NonZero,
                            fill: egui::Color32::TRANSPARENT,
                            stroke: color,
                            width: (width / (draft.scope.zoom * max_scale)) as f64,
                            tolerance: 0.25 / (draft.scope.zoom * max_scale),
                            fingerprint: None,
                        },
                        |point| screen(local_bounds.min + point.to_vec2()),
                    );
                } else {
                    let corners = [
                        local_bounds.left_top(),
                        local_bounds.right_top(),
                        local_bounds.right_bottom(),
                        local_bounds.left_bottom(),
                    ]
                    .map(screen);
                    for edge in corners
                        .into_iter()
                        .zip(corners.into_iter().cycle().skip(1))
                        .take(4)
                    {
                        p.line_segment([edge.0, edge.1], Stroke::new(width, color));
                    }
                }
            }
        }
    }
}

fn shape_draft_bounds(draft: &ShapeDraft, pos: Pos2, modifiers: egui::Modifiers) -> Rect {
    let start = position(draft.scope.local(draft.start));
    let end = position(draft.scope.local(pos));
    let mut delta = end - start;
    if modifiers.shift {
        let ux = draft
            .scope
            .mapping
            .local_delta_to_screen(draft.scope.zoom, [1.0, 0.0])
            .length()
            .max(1e-6);
        let uy = draft
            .scope
            .mapping
            .local_delta_to_screen(draft.scope.zoom, [0.0, 1.0])
            .length()
            .max(1e-6);
        let screen_side = (delta.x.abs() * ux).max(delta.y.abs() * uy);
        let side_x = screen_side / ux;
        let side_y = screen_side / uy;
        delta.x = if delta.x < 0. { -side_x } else { side_x };
        delta.y = if delta.y < 0. { -side_y } else { side_y };
    }
    if modifiers.alt {
        Rect::from_center_size(start, egui::vec2(2.0 * delta.x.abs(), 2.0 * delta.y.abs()))
    } else {
        Rect::from_two_pos(start, start + delta)
    }
}
