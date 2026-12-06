//! Paint bucket, ink bottle, planar gap-closing face fill, and multi-mode eraser.

use super::*;

impl Editor {
    pub(super) fn tool_paint_hit(
        &self,
        scene: &[DrawItem],
        p: &egui::Painter,
        point: Pos2,
        mapping: StageMapping,
        closed_only: bool,
    ) -> Option<PaintHit> {
        let eligible: HashMap<_, _> = self
            .editable_targets()
            .into_iter()
            .map(|target| (target.element.clone(), target))
            .collect();
        if eligible.is_empty() {
            return None;
        }
        let authored = evaluate_scene(
            &self.project,
            self.symbol_id(),
            self.frame,
            true,
            self.show_layer_masking(p.ctx()),
        );
        let hit_index = authored.hit_index_with_coverage(&self.project);
        let pt_f64 = [point.x as f64, point.y as f64];
        scene.iter().rev().find_map(|item| {
            if item.instance_path.len() != 1 {
                return None;
            }
            let target = eligible.get(item.instance_path.first()?)?;
            let local = inverse(item.transform, point)?;
            let (commands, rule, closed) = path_geometry(&item.kind)?;
            let (_, stroke, width) = paint_parts(&item.kind)?;
            let gap_allowance = if self.tool == Tool::Bucket {
                self.authoring_tools.gap_close.max_gap_px() as f32
            } else {
                0.0
            };
            let local_bbox = crate::stage::local_bounds(item, p);
            let local_slop = (width as f32 * 0.5 + 8.0 + gap_allowance).max(8.0);
            if local_bbox.is_finite() && !local_bbox.expand(local_slop).contains(local) {
                return None;
            }
            if !hit_index.contains_point(&item.instance_path, pt_f64) {
                return None;
            }
            let metric = mapping.map_matrix(item.transform);
            let contour_hit = contour_hit_in_screen_metric(
                &commands,
                rule,
                width,
                metric,
                mapping.edit_to_stage_pos(point),
                self.zoom,
            );
            let outline = (stroke[3] > 0 && width > 0. && contour_hit)
                || (self.tool == Tool::Ink && contour_hit);
            let mut metric = metric;
            for value in &mut metric {
                *value *= f64::from(self.zoom);
            }
            let (is_effectively_closed, gap_closed_cmds) = if self.tool == Tool::Bucket {
                let closure = neoflash_core::close_path_gaps(
                    &commands,
                    metric,
                    self.authoring_tools.gap_close.max_gap_px(),
                )
                .ok()?;
                (
                    closure.remaining_open_contours == 0,
                    (closure.commands != commands).then_some(closure.commands),
                )
            } else {
                (closed, None)
            };
            let inside = is_effectively_closed
                && geometry_contains(
                    gap_closed_cmds.as_deref().unwrap_or(&commands),
                    rule,
                    None,
                    local,
                );
            ((inside || outline) && (!closed_only || is_effectively_closed)).then(|| {
                let mut kind = item.kind.clone();
                if let Some(closed_cmds) = gap_closed_cmds {
                    match &mut kind {
                        ElementKind::Path { commands: c, .. }
                        | ElementKind::PaintedPath { commands: c, .. } => *c = closed_cmds,
                        _ => {}
                    }
                }
                PaintHit {
                    target: target.clone(),
                    kind,
                    local,
                    stroke: outline,
                    matrix: item.transform,
                }
            })
        })
    }
    pub(super) fn change_tool_elements(
        &mut self,
        changes: Vec<(SelectionTarget, Option<ElementKind>)>,
    ) {
        if changes.is_empty() {
            return;
        }
        self.transact(|editor| {
            let before = editor.project.clone();
            for (target, kind) in changes {
                if !editor.target_editable(&target) {
                    continue;
                }
                editor.ensure_key_for(&target.layer, false);
                let Some(index) = editor.target_layer_index(&target) else {
                    continue;
                };
                let frame = editor.frame;
                let elements = &mut editor.symbol_mut().timeline.layers[index]
                    .key_at_mut(frame)
                    .unwrap()
                    .elements;
                if let Some(kind) = kind {
                    if let Some(element) = elements.iter_mut().find(|e| e.id == target.element) {
                        if !matches!(
                            kind,
                            ElementKind::Rectangle { .. } | ElementKind::Ellipse { .. }
                        ) {
                            element.transform.primitive = None;
                        }
                        element.kind = kind;
                    }
                } else {
                    elements.retain(|e| e.id != target.element);
                }
            }
            if let Err(error) = editor.project.validate() {
                editor.project = before;
                editor.message(error.to_string());
            }
        });
        self.normalize_targets();
    }

    pub(super) fn paint_bucket_planar_face_at(
        &mut self,
        painter: &egui::Painter,
        point: Pos2,
        drag_end: Option<Pos2>,
        mapping: StageMapping,
    ) -> bool {
        if !self.layer_editable() {
            return false;
        }
        let layer = &self.symbol().timeline.layers[self.layer];
        let elements = sample_layer_at_fps(layer, self.frame, f64::from(self.project.fps));
        let boundary_ids: std::collections::HashSet<_> =
            elements.iter().map(|element| element.id.as_str()).collect();
        let authored =
            self.presented_interactive_authored_scene(self.show_layer_masking(painter.ctx()));
        if let Some(masked_boundary) = authored.draws.iter().find(|draw| {
            draw.item.instance_path.len() == 1
                && draw
                    .item
                    .instance_path
                    .first()
                    .is_some_and(|id| boundary_ids.contains(id.as_str()))
                && !draw.clip_ids.is_empty()
        }) {
            let hit_index = authored.hit_index_with_coverage(&self.project);
            if !hit_index.contains_draw(masked_boundary, [f64::from(point.x), f64::from(point.y)]) {
                return false;
            }
        }
        let mut screen_metric = mapping.matrix();
        for value in &mut screen_metric {
            *value *= f64::from(self.zoom);
        }
        let commands = match paint_bucket_planar_face_in_metric(
            &elements,
            [f64::from(point.x), f64::from(point.y)],
            screen_metric,
            self.authoring_tools.gap_close.max_gap_px(),
        ) {
            Ok(Some(commands)) => commands,
            Ok(None) => return false,
            Err(error) => {
                self.notify(
                    neoflash_ui::components::ToastType::Warning,
                    format!(
                        "Paint Bucket stopped before editing: {error}. Simplify the active layer or isolate a smaller region."
                    ),
                );
                return true;
            }
        };
        let id = new_id("object");
        let base_fill = if self.has_active_drawing_bitmap_fill() {
            crate::authoring_modify::ensure_solid_non_none(self.fill)
        } else {
            self.fill
        };
        let mut element = Element {
            id: id.clone(),
            name: format!("fill_{}", id.rsplit('-').next().unwrap_or("1")),
            merge: true,
            kind: ElementKind::Path {
                commands,
                fill_rule: FillRule::NonZero,
                fill: base_fill,
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        };
        self.apply_active_tool_paint_with_bucket(
            &mut element,
            false,
            Some(point),
            drag_end.map(|end| (point, end)),
        );
        self.transact_named("Paint Bucket face", |editor| {
            editor.ensure_key(false);
            let layer = editor.layer;
            let frame = editor.frame;
            let created = crate::stage_selection::edit_ungrouped_merge_shapes(
                &mut editor.symbol_mut().timeline.layers[layer],
                frame,
                |elements| apply_merge_shape_to_keyframe(elements, element),
            )
            .unwrap_or_default();
            editor.attach_active_drawing_bitmap_fill_to_elements(layer, frame, &created);
            let layer_id = editor.symbol().timeline.layers[layer].id.clone();
            editor.set_selection(
                created
                    .into_iter()
                    .map(|element| SelectionTarget {
                        layer: layer_id.clone(),
                        element,
                    })
                    .collect(),
            );
        });
        true
    }

    pub(super) fn paint_tool_click(
        &mut self,
        scene: &[DrawItem],
        p: &egui::Painter,
        point: Pos2,
        mapping: StageMapping,
        alt: bool,
    ) {
        self.paint_tool_click_or_bucket(scene, p, point, None, mapping, alt);
    }

    pub(super) fn paint_tool_click_or_bucket(
        &mut self,
        scene: &[DrawItem],
        p: &egui::Painter,
        point: Pos2,
        drag_end: Option<Pos2>,
        mapping: StageMapping,
        alt: bool,
    ) {
        let tool = self.tool;
        let Some(hit) = self.tool_paint_hit(scene, p, point, mapping, tool == Tool::Bucket) else {
            if tool == Tool::Bucket && self.paint_bucket_planar_face_at(p, point, drag_end, mapping)
            {
                return;
            }
            self.message(if tool==Tool::Bucket {"Paint Bucket fills existing closed vector shapes. Close an open path first; enter a symbol to edit its artwork."} else {"Choose vector artwork on an unlocked layer; enter a symbol to edit its artwork."});
            return;
        };
        let (fill, stroke, width) = paint_parts(&hit.kind).unwrap();
        if tool == Tool::Eyedropper {
            if hit.stroke || alt {
                if let ElementKind::PaintedPath {
                    stroke_gradient: Some(gradient),
                    ..
                } = &hit.kind
                {
                    self.stroke = gradient.sample(hit.local.x as f64, hit.local.y as f64);
                    self.authoring_modify.drawing_stroke_gradient = Some(gradient.clone());
                } else {
                    self.stroke = stroke;
                    self.authoring_modify.drawing_stroke_gradient = None;
                }
                self.stroke_width = width;
            } else if let Some(gradient) = paint_gradient(&hit.kind) {
                self.fill = gradient.sample(hit.local.x as f64, hit.local.y as f64);
                self.authoring_modify.drawing_fill_gradient = Some(gradient.clone());
                self.authoring_tools.brush_lock_fill = true;
            } else {
                self.fill = fill;
                self.authoring_modify.drawing_fill_gradient = None;
            }
            return;
        }
        let mut element = self
            .target_layer_index(&hit.target)
            .and_then(|idx| {
                sample_layer_at_fps(
                    &self.symbol().timeline.layers[idx],
                    self.frame,
                    f64::from(self.project.fps),
                )
                .into_iter()
                .find(|e| e.id == hit.target.element)
            })
            .unwrap_or_else(|| Element {
                kind: hit.kind.clone(),
                ..Default::default()
            });
        if tool == Tool::Ink
            && is_merge_fill(&element)
            && self.grouped_targets(&hit.target).len() == 1
            && let Some((commands, fill_rule)) = element.to_path_commands()
        {
            let id = new_id("object");
            let mut outline = Element {
                id: id.clone(),
                name: format!("stroke_{}", id.rsplit('-').next().unwrap_or("1")),
                transform: element.transform,
                merge: true,
                visible: element.visible,
                kind: ElementKind::Path {
                    commands,
                    fill_rule,
                    fill: [0; 4],
                    stroke: self.stroke,
                    stroke_width: self.stroke_width,
                },
                ..Element::default()
            };
            self.apply_active_tool_paint(&mut outline, true);
            let layer_id = hit.target.layer.clone();
            self.transact_named("Ink Bottle contour", |editor| {
                editor.ensure_key_for(&layer_id, false);
                let Some(index) = editor
                    .symbol()
                    .timeline
                    .layers
                    .iter()
                    .position(|layer| layer.id == layer_id)
                else {
                    return;
                };
                let frame = editor.frame;
                let created = crate::stage_selection::edit_ungrouped_merge_shapes(
                    &mut editor.symbol_mut().timeline.layers[index],
                    frame,
                    |elements| apply_merge_shape_to_keyframe(elements, outline),
                )
                .unwrap_or_default();
                editor.set_selection(
                    created
                        .into_iter()
                        .map(|element| SelectionTarget {
                            layer: layer_id.clone(),
                            element,
                        })
                        .collect(),
                );
            });
            return;
        }
        if tool == Tool::Bucket
            && let (
                ElementKind::Path {
                    commands: hit_c, ..
                }
                | ElementKind::PaintedPath {
                    commands: hit_c, ..
                },
                ElementKind::Path {
                    commands: dst_c, ..
                }
                | ElementKind::PaintedPath {
                    commands: dst_c, ..
                },
            ) = (&hit.kind, &mut element.kind)
            && hit_c != dst_c
        {
            *dst_c = hit_c.clone();
        }
        let local_end = drag_end.and_then(|end| inverse(hit.matrix, end));
        self.apply_active_tool_paint_with_bucket(
            &mut element,
            tool == Tool::Ink,
            (tool == Tool::Bucket).then_some(hit.local),
            (tool == Tool::Bucket)
                .then_some(local_end)
                .flatten()
                .map(|end| (hit.local, end)),
        );
        if tool == Tool::Bucket {
            let attach_bmp = self.has_active_drawing_bitmap_fill();
            if attach_bmp {
                match &mut element.kind {
                    ElementKind::Rectangle { fill, .. }
                    | ElementKind::Ellipse { fill, .. }
                    | ElementKind::Path { fill, .. }
                    | ElementKind::PaintedPath { fill, .. }
                        if fill[3] == 0 =>
                    {
                        *fill = crate::authoring_modify::ensure_solid_non_none(self.fill);
                    }
                    _ => {}
                }
            }
            let target = hit.target.clone();
            let next_kind = element.kind;
            self.transact_named("Paint Bucket", |editor| {
                let before = editor.project.clone();
                if editor.target_editable(&target) {
                    editor.ensure_key_for(&target.layer, false);
                    if let Some(index) = editor.target_layer_index(&target) {
                        let frame = editor.frame;
                        if let Some(key) =
                            editor.symbol_mut().timeline.layers[index].key_at_mut(frame)
                        {
                            if let Some(slot) =
                                key.elements.iter_mut().find(|e| e.id == target.element)
                            {
                                if !matches!(
                                    next_kind,
                                    ElementKind::Rectangle { .. } | ElementKind::Ellipse { .. }
                                ) {
                                    slot.transform.primitive = None;
                                }
                                slot.kind = next_kind;
                            }
                            if !attach_bmp {
                                key.bitmap_fills
                                    .retain(|bf| bf.element_id != target.element);
                            }
                        }
                        if attach_bmp {
                            let elem_ids = std::slice::from_ref(&target.element);
                            editor.attach_active_drawing_bitmap_fill_to_elements(
                                index, frame, elem_ids,
                            );
                        }
                    }
                }
                editor.project.upgrade_format_for_features();
                if let Err(error) = editor.project.validate() {
                    editor.project = before;
                    editor.message(error.to_string());
                }
            });
            self.normalize_targets();
        } else {
            self.change_tool_elements(vec![(hit.target.clone(), Some(element.kind))]);
        }
        self.set_selection(vec![hit.target]);
    }

    /// Cut through raw Merge fills and strokes with the swept eraser. Object Drawing paths retain
    /// the established stroke-segment behavior so filters, groups and instance identity are never
    /// silently flattened.
    pub(super) fn erase_stroke_parts(&mut self, gesture: &mut Gesture, painter: &egui::Painter) {
        let mode = self.authoring_tools.eraser_mode;
        let square = self.authoring_tools.eraser_shape == EraserShape::Square;
        let selected_ids: std::collections::HashSet<Id> = self
            .selection
            .targets
            .iter()
            .map(|t| t.element.clone())
            .collect();
        let inside_target_id: Option<Id> = (mode == EraserMode::Inside)
            .then(|| {
                let state = gesture.eraser_state.as_mut()?;
                let start_metric = gesture.mapping.edit_to_stage_pos(gesture.points[0]);
                let start_radius = self.authoring_tools.eraser_size / 2. / gesture.zoom;
                let probe_rect =
                    Rect::from_center_size(start_metric, Vec2::splat(start_radius.max(0.5) * 2.0));
                let clips = &state.clips;
                let mut disk_hit = None;
                for cand in state.candidates.iter_mut().rev() {
                    if !cand.bounds.intersects(probe_rect) {
                        continue;
                    }
                    if let Some(mesh) = cand.ensure_mesh(clips, painter)
                        && swept_disk_hits_mesh(mesh, start_metric, start_metric, 0.5)
                    {
                        disk_hit = Some(cand.target.element.clone());
                        break;
                    }
                }
                disk_hit.or_else(|| {
                    for cand in state.candidates.iter_mut().rev() {
                        if !cand.bounds.intersects(probe_rect) {
                            continue;
                        }
                        if let Some(mesh) = cand.ensure_mesh(clips, painter)
                            && swept_brush_hits_mesh(
                                mesh,
                                start_metric,
                                start_metric,
                                start_radius,
                                square,
                            )
                        {
                            return Some(cand.target.element.clone());
                        }
                    }
                    None
                })
            })
            .flatten();
        let local_points: Vec<_> = gesture
            .points
            .iter()
            .map(|p| [f64::from(p.x), f64::from(p.y)])
            .collect();
        let points: Vec<_> = local_points
            .iter()
            .map(|point| gesture.mapping.edit_to_stage_point(*point))
            .collect();
        let affected_layers: std::collections::HashSet<_> = gesture
            .targets
            .iter()
            .map(|target| target.layer.clone())
            .collect();
        let authored =
            self.presented_interactive_authored_scene(self.show_layer_masking(painter.ctx()));
        let mut draw_by_elem_id: HashMap<&str, &AuthoredDraw> =
            HashMap::with_capacity(authored.draws.len());
        for draw in &authored.draws {
            if draw.item.instance_path.len() == 1
                && let Some(id) = draw.item.instance_path.first()
            {
                draw_by_elem_id.entry(id.as_str()).or_insert(draw);
            }
        }
        let mut changes = Vec::new();
        for target in &gesture.targets {
            if mode == EraserMode::SelectedFills && !selected_ids.contains(&target.element) {
                continue;
            }
            if mode == EraserMode::Inside
                && inside_target_id.as_deref() != Some(target.element.as_str())
            {
                continue;
            }
            let Some(&draw) = draw_by_elem_id.get(target.element.as_str()) else {
                continue;
            };
            let Some(index) = self.target_layer_index(target) else {
                continue;
            };
            let Some(element) = sample_layer_at_fps(
                &self.symbol().timeline.layers[index],
                self.frame,
                f64::from(self.project.fps),
            )
            .into_iter()
            .find(|element| element.id == target.element) else {
                continue;
            };
            let layer = &self.symbol().timeline.layers[index];
            let is_grouped = layer
                .properties
                .groups
                .iter()
                .any(|g| g.members.iter().any(|id| id == &element.id));
            if !element.merge
                && is_grouped
                && matches!(
                    mode,
                    EraserMode::Fills
                        | EraserMode::Strokes
                        | EraserMode::SelectedFills
                        | EraserMode::Inside
                )
            {
                if paint_parts(&element.kind).is_some() {
                    let mut retained = element.clone();
                    let strip_side_fill = matches!(
                        mode,
                        EraserMode::Fills | EraserMode::SelectedFills | EraserMode::Inside
                    );
                    apply_paint(
                        &mut retained.kind,
                        strip_side_fill.then_some([0; 4]),
                        (mode == EraserMode::Strokes).then_some(([0; 4], 0.)),
                    );
                    let had_side_fill =
                        draw.item.bitmap_fill.is_some() || draw.item.mesh_fill.is_some();
                    if retained.kind != element.kind || (strip_side_fill && had_side_fill) {
                        changes.push((target.clone(), vec![retained], Vec::new(), strip_side_fill));
                    }
                }
                continue;
            }
            if !draw.clip_ids.is_empty() {
                self.notify(neoflash_ui::components::ToastType::Warning, "Partial stroke erasing on masked artwork is not available yet; no artwork was changed.");
                return;
            }
            if element.merge {
                // Raw Merge geometry is handled as one planar layer operation below, including
                // fill subtraction and exact stroke fragments.
                continue;
            }
            if layer.properties.motion_guide.is_some()
                && !layer.keyframes.iter().any(|key| key.frame == self.frame)
                && (self.workspace.timeline_prefs.auto_keyframe
                    || motion_span(layer, self.frame).is_some())
                && draw.item.transform != transform_matrix(element.transform)
            {
                self.notify(neoflash_ui::components::ToastType::Warning, "Partial stroke erasing cannot insert a keyframe inside guided motion yet. Erase at an existing keyframe, or turn off Auto keyframe for a classic tween; no artwork was changed.");
                return;
            }
            let Some((commands, rule)) = element.to_path_commands() else {
                continue;
            };
            let Some((fill, stroke, width)) = paint_parts(&element.kind) else {
                continue;
            };
            let (fill_gradient, stroke_gradient) = match &element.kind {
                ElementKind::PaintedPath {
                    fill_gradient,
                    stroke_gradient,
                    ..
                } => (fill_gradient.clone(), stroke_gradient.clone()),
                _ => (None, None),
            };
            let has_fill = fill[3] > 0
                || fill_gradient.is_some()
                || draw.item.bitmap_fill.is_some()
                || draw.item.mesh_fill.is_some();
            let has_stroke = width > 0. && (stroke[3] > 0 || stroke_gradient.is_some());
            let has_effects = !element.filters.is_empty()
                || element.blend_mode != BlendMode::Normal
                || element.cache_as_bitmap;

            if is_grouped {
                let result = match neoflash_core::erase_path_stroke_with_shape(
                    &commands,
                    gesture.mapping.map_matrix(draw.item.transform),
                    &points,
                    f64::from(self.authoring_tools.eraser_size / 2. / gesture.zoom),
                    0.2 / f64::from(gesture.zoom),
                    square,
                ) {
                    Ok(result) => result,
                    Err(error) => {
                        self.notify(
                            neoflash_ui::components::ToastType::Warning,
                            error.to_string(),
                        );
                        return;
                    }
                };
                if !result.changed {
                    continue;
                }
                if has_fill && has_effects {
                    self.notify(neoflash_ui::components::ToastType::Warning, "Partial stroke erasing on a combined fill/stroke with filters or blend modes is not available yet; no artwork was changed.");
                    return;
                }
                let mut replacements = Vec::new();
                if has_fill {
                    let mut retained = element.clone();
                    apply_paint(&mut retained.kind, None, Some(([0; 4], 0.)));
                    replacements.push(retained);
                }
                if !result.commands.is_empty() {
                    let mut retained = element.clone();
                    if has_fill {
                        retained.id = new_id("object");
                        retained.scripts.clear();
                        retained.accessibility = None;
                        retained.name.clear();
                    }
                    retained.transform.primitive = None;
                    retained.kind = if stroke_gradient.is_some() {
                        ElementKind::PaintedPath {
                            commands: result.commands,
                            fill_rule: rule,
                            fill: [0; 4],
                            stroke,
                            stroke_width: width,
                            fill_gradient: None,
                            stroke_gradient,
                        }
                    } else {
                        ElementKind::Path {
                            commands: result.commands,
                            fill_rule: rule,
                            fill: [0; 4],
                            stroke,
                            stroke_width: width,
                        }
                    };
                    replacements.push(retained);
                }
                changes.push((target.clone(), replacements, Vec::new(), false));
                continue;
            }

            // Standalone Object Drawing (`!element.merge && !is_grouped`): carve exact fill
            // and/or stroke geometry in element-local coordinates while preserving `merge = false`.
            let carve_fill = has_fill
                && matches!(
                    mode,
                    EraserMode::StrokeSegments
                        | EraserMode::Fills
                        | EraserMode::SelectedFills
                        | EraserMode::Inside
                );
            let carve_stroke =
                has_stroke && matches!(mode, EraserMode::StrokeSegments | EraserMode::Strokes);
            if !carve_fill && !carve_stroke {
                continue;
            }
            if has_fill && has_stroke && has_effects {
                self.notify(neoflash_ui::components::ToastType::Warning, "Partial stroke erasing on a combined fill/stroke with filters or blend modes is not available yet; no artwork was changed.");
                return;
            }

            let elem_local_to_metric = gesture.mapping.map_matrix(draw.item.transform);
            let Some(metric_to_elem_local) = invert_affine_matrix(elem_local_to_metric) else {
                continue;
            };
            let elem_local_points: Vec<[f64; 2]> = points
                .iter()
                .map(|p| {
                    [
                        metric_to_elem_local[0] * p[0]
                            + metric_to_elem_local[2] * p[1]
                            + metric_to_elem_local[4],
                        metric_to_elem_local[1] * p[0]
                            + metric_to_elem_local[3] * p[1]
                            + metric_to_elem_local[5],
                    ]
                })
                .collect();
            let radius = f64::from(self.authoring_tools.eraser_size / 2. / gesture.zoom);
            let tol = 0.2 / f64::from(gesture.zoom);

            let mut fill_changed = false;
            let mut surviving_fills: Vec<Element> = Vec::new();
            if carve_fill {
                let synthetic_side_fill = fill[3] == 0 && fill_gradient.is_none();
                let temp_fill = if synthetic_side_fill {
                    [255, 255, 255, 255]
                } else {
                    fill
                };
                let temp_fill_kind =
                    if fill_gradient.is_some() || (!has_stroke && stroke_gradient.is_some()) {
                        ElementKind::PaintedPath {
                            commands: commands.clone(),
                            fill_rule: rule,
                            fill: temp_fill,
                            stroke: if has_stroke { [0; 4] } else { stroke },
                            stroke_width: 0.0,
                            fill_gradient: fill_gradient.clone(),
                            stroke_gradient: if has_stroke {
                                None
                            } else {
                                stroke_gradient.clone()
                            },
                        }
                    } else {
                        ElementKind::Path {
                            commands: commands.clone(),
                            fill_rule: rule,
                            fill: temp_fill,
                            stroke: if has_stroke { [0; 4] } else { stroke },
                            stroke_width: 0.0,
                        }
                    };
                let mut temp_vec = vec![Element {
                    id: element.id.clone(),
                    name: element.name.clone(),
                    transform: Transform {
                        alpha: element.transform.alpha,
                        color_transform: element.transform.color_transform,
                        ..Transform::default()
                    },
                    kind: temp_fill_kind,
                    scripts: element.scripts.clone(),
                    accessibility: element.accessibility.clone(),
                    visible: element.visible,
                    cache_as_bitmap: false,
                    blend_mode: BlendMode::Normal,
                    filters: Vec::new(),
                    merge: true,
                    instance_behavior: None,
                }];
                match erase_merge_geometry_with_shape(
                    &mut temp_vec,
                    &elem_local_points,
                    elem_local_to_metric,
                    radius,
                    tol,
                    square,
                ) {
                    Ok(changed) => {
                        fill_changed = changed;
                        if synthetic_side_fill {
                            for f_el in &mut temp_vec {
                                apply_paint(&mut f_el.kind, Some(fill), None);
                            }
                        }
                        surviving_fills = temp_vec;
                    }
                    Err(error) => {
                        self.notify(
                            neoflash_ui::components::ToastType::Warning,
                            error.to_string(),
                        );
                        return;
                    }
                }
            } else if has_fill {
                let mut retained_fill = element.clone();
                apply_paint(&mut retained_fill.kind, None, Some(([0; 4], 0.)));
                surviving_fills.push(retained_fill);
            }

            let mut stroke_changed = false;
            let mut surviving_stroke: Option<Element> = None;
            if carve_stroke {
                let result = match neoflash_core::erase_path_stroke_with_shape(
                    &commands,
                    elem_local_to_metric,
                    &points,
                    radius,
                    tol,
                    square,
                ) {
                    Ok(result) => result,
                    Err(error) => {
                        self.notify(
                            neoflash_ui::components::ToastType::Warning,
                            error.to_string(),
                        );
                        return;
                    }
                };
                stroke_changed = result.changed;
                if !result.commands.is_empty() {
                    let mut st_el = element.clone();
                    st_el.transform.primitive = None;
                    st_el.kind = if stroke_gradient.is_some() {
                        ElementKind::PaintedPath {
                            commands: result.commands,
                            fill_rule: rule,
                            fill: [0; 4],
                            stroke,
                            stroke_width: width,
                            fill_gradient: None,
                            stroke_gradient: stroke_gradient.clone(),
                        }
                    } else {
                        ElementKind::Path {
                            commands: result.commands,
                            fill_rule: rule,
                            fill: [0; 4],
                            stroke,
                            stroke_width: width,
                        }
                    };
                    surviving_stroke = Some(st_el);
                }
            } else if has_stroke {
                let mut st_el = element.clone();
                if fill_changed {
                    st_el.transform.primitive = None;
                    st_el.kind = if stroke_gradient.is_some() {
                        ElementKind::PaintedPath {
                            commands: commands.clone(),
                            fill_rule: rule,
                            fill: [0; 4],
                            stroke,
                            stroke_width: width,
                            fill_gradient: None,
                            stroke_gradient: stroke_gradient.clone(),
                        }
                    } else {
                        ElementKind::Path {
                            commands: commands.clone(),
                            fill_rule: rule,
                            fill: [0; 4],
                            stroke,
                            stroke_width: width,
                        }
                    };
                } else {
                    apply_paint(&mut st_el.kind, Some([0; 4]), None);
                }
                surviving_stroke = Some(st_el);
            }

            if !fill_changed && !stroke_changed {
                continue;
            }

            let fill_count = surviving_fills.len();
            let strip_primary_side_fill = carve_fill && fill_count == 0;
            let total_surviving = fill_count + usize::from(surviving_stroke.is_some());
            if has_effects && total_surviving > 1 {
                self.notify(
                    neoflash_ui::components::ToastType::Warning,
                    "Partial erasing cannot split an element with filters, Cache as bitmap, or a non-Normal blend mode into multiple fragments; no artwork was changed.",
                );
                return;
            }

            let mut replacements = Vec::with_capacity(total_surviving);
            for mut f_el in surviving_fills {
                f_el.merge = false;
                f_el.filters = element.filters.clone();
                f_el.blend_mode = element.blend_mode;
                f_el.cache_as_bitmap = element.cache_as_bitmap;
                f_el.visible = element.visible;
                replacements.push(f_el);
            }
            if let Some(mut s_el) = surviving_stroke {
                s_el.merge = false;
                s_el.filters = element.filters.clone();
                s_el.blend_mode = element.blend_mode;
                s_el.cache_as_bitmap = element.cache_as_bitmap;
                s_el.visible = element.visible;
                replacements.push(s_el);
            }
            for (idx, rep) in replacements.iter_mut().enumerate() {
                if idx == 0 {
                    rep.id = element.id.clone();
                    rep.name = element.name.clone();
                    rep.scripts = element.scripts.clone();
                    rep.accessibility = element.accessibility.clone();
                } else {
                    if rep.id.is_empty() || rep.id == element.id {
                        rep.id = new_id("object");
                    }
                    rep.name.clear();
                    rep.scripts.clear();
                    rep.accessibility = None;
                }
            }
            let new_fill_frag_ids: Vec<Id> = replacements
                .iter()
                .take(fill_count)
                .skip(1)
                .map(|el| el.id.clone())
                .collect();
            changes.push((
                target.clone(),
                replacements,
                new_fill_frag_ids,
                strip_primary_side_fill,
            ));
        }
        let mut candidate = self.project.clone();
        let mut merge_changed = false;
        let mut merge_error = None;
        let symbol_id = self.symbol_id().to_owned();
        if let Some(symbol) = candidate.symbol_mut(&symbol_id) {
            for layer in &mut symbol.timeline.layers {
                if !affected_layers.contains(&layer.id) {
                    continue;
                }
                let radius = f64::from(self.authoring_tools.eraser_size / 2. / gesture.zoom);
                let tol = 0.2 / f64::from(gesture.zoom);
                let matrix = gesture.mapping.matrix();
                let result = crate::stage_selection::edit_ungrouped_merge_shapes(
                    layer,
                    self.frame,
                    |elements| {
                        if mode == EraserMode::StrokeSegments {
                            erase_merge_geometry_with_shape(
                                elements,
                                &local_points,
                                matrix,
                                radius,
                                tol,
                                square,
                            )
                        } else {
                            let mut any_changed = false;
                            let mut next = Vec::with_capacity(elements.len());
                            for el in std::mem::take(elements) {
                                let eligible = match mode {
                                    EraserMode::Fills => is_merge_fill(&el),
                                    EraserMode::Strokes => neoflash_core::is_merge_stroke(&el),
                                    EraserMode::SelectedFills => {
                                        is_merge_fill(&el) && selected_ids.contains(&el.id)
                                    }
                                    EraserMode::Inside => {
                                        is_merge_fill(&el)
                                            && inside_target_id.as_deref() == Some(el.id.as_str())
                                    }
                                    _ => false,
                                };
                                if eligible {
                                    let mut single = vec![el];
                                    match erase_merge_geometry_with_shape(
                                        &mut single,
                                        &local_points,
                                        matrix,
                                        radius,
                                        tol,
                                        square,
                                    ) {
                                        Ok(changed) => {
                                            any_changed |= changed;
                                            next.extend(single);
                                        }
                                        Err(err) => return Err(err),
                                    }
                                } else {
                                    next.push(el);
                                }
                            }
                            *elements = next;
                            Ok(any_changed)
                        }
                    },
                );
                match result {
                    Some(Ok(changed)) => merge_changed |= changed,
                    Some(Err(error)) => {
                        merge_error = Some(error.to_string());
                        break;
                    }
                    None => {}
                }
            }
        }
        if let Some(error) = merge_error {
            self.notify(neoflash_ui::components::ToastType::Warning, error);
            return;
        }
        if changes.is_empty() && !merge_changed {
            return;
        }
        self.transact(|editor| {
            let before = editor.project.clone();
            editor.project = candidate;
            for (target, mut replacements, new_fill_frag_ids, strip_primary_side_fill) in changes {
                if !editor.target_editable(&target) {
                    continue;
                }
                editor.ensure_key_for(&target.layer, false);
                let Some(index) = editor.target_layer_index(&target) else {
                    continue;
                };
                let frame = editor.frame;
                let layer = &mut editor.symbol_mut().timeline.layers[index];
                let spliced_ids = {
                    let key = layer.key_at_mut(frame).unwrap();
                    if let Some(position) = key
                        .elements
                        .iter()
                        .position(|element| element.id == target.element)
                    {
                        // With Auto keyframe off, the destination is the existing
                        // span key, not the interpolated pose sampled for geometry.
                        let transform = key.elements[position].transform;
                        for replacement in &mut replacements {
                            replacement.transform = transform;
                            if matches!(
                                replacement.kind,
                                ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
                            ) {
                                replacement.transform.primitive = None;
                            }
                        }
                        let ids: Vec<_> = replacements
                            .iter()
                            .map(|element| element.id.clone())
                            .collect();
                        key.elements.splice(position..=position, replacements);
                        if strip_primary_side_fill {
                            key.bitmap_fills
                                .retain(|bf| bf.element_id != target.element);
                            key.vector_effects.retain_mut(|fx| {
                                if fx.element_id == target.element {
                                    fx.vector_mesh = None;
                                }
                                !fx.is_empty()
                            });
                        }
                        if !new_fill_frag_ids.is_empty() {
                            let cloned_bf: Vec<_> = key
                                .bitmap_fills
                                .iter()
                                .filter(|bf| bf.element_id == target.element)
                                .cloned()
                                .collect();
                            let cloned_fx: Vec<_> = key
                                .vector_effects
                                .iter()
                                .filter(|fx| fx.element_id == target.element)
                                .cloned()
                                .collect();
                            let cloned_ap: Vec<_> = key
                                .appearances
                                .iter()
                                .filter(|ap| ap.element_id == target.element)
                                .cloned()
                                .collect();
                            for frag_id in &new_fill_frag_ids {
                                for mut bf in cloned_bf.clone() {
                                    bf.element_id = frag_id.clone();
                                    key.bitmap_fills.push(bf);
                                }
                                for mut fx in cloned_fx.clone() {
                                    fx.element_id = frag_id.clone();
                                    fx.vector_blend = None;
                                    if !fx.is_empty() {
                                        key.vector_effects.push(fx);
                                    }
                                }
                                for mut ap in cloned_ap.clone() {
                                    ap.element_id = frag_id.clone();
                                    key.appearances.push(ap);
                                }
                            }
                        }
                        Some(ids)
                    } else {
                        None
                    }
                };
                if let Some(ids) = spliced_ids {
                    for group in &mut layer.properties.groups {
                        if let Some(position) =
                            group.members.iter().position(|id| *id == target.element)
                        {
                            // Keep the original id if other keyframes still use it.
                            for (offset, id) in ids
                                .into_iter()
                                .filter(|id| *id != target.element)
                                .enumerate()
                            {
                                group.members.insert(position + 1 + offset, id);
                            }
                            break;
                        }
                    }
                }
            }
            editor.prune_authoring_groups();
            crate::timeline_commands::upgrade_all_format_versions(&mut editor.project);
            if let Err(error) = editor.project.validate() {
                editor.project = before;
                editor.message(error.to_string());
            }
        });
        self.normalize_targets();
    }

    /// Bucket and Ink share the same active paints as newly drawn artwork. Only
    /// the chosen well changes; the opposite paint and gradient keep their data.
    pub(super) fn apply_active_tool_paint(&self, element: &mut Element, stroke_well: bool) {
        self.apply_active_tool_paint_with_bucket(element, stroke_well, None, None);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn apply_bucket_gradient_to_element(
        &self,
        element: &mut Element,
        start: Pos2,
        end: Option<Pos2>,
    ) {
        self.apply_active_tool_paint_with_bucket(
            element,
            false,
            Some(start),
            end.map(|to| (start, to)),
        );
    }

    pub(super) fn apply_active_tool_paint_with_bucket(
        &self,
        element: &mut Element,
        stroke_well: bool,
        click_local: Option<Pos2>,
        drag_local: Option<(Pos2, Pos2)>,
    ) {
        apply_paint(
            &mut element.kind,
            (!stroke_well).then_some(self.fill),
            stroke_well.then_some((self.stroke, self.stroke_width)),
        );
        let gradient = if stroke_well {
            &self.authoring_modify.drawing_stroke_gradient
        } else {
            &self.authoring_modify.drawing_fill_gradient
        };
        let Some(mut gradient) = gradient.clone() else {
            return;
        };
        let Some((commands, fill_rule)) = element.to_path_commands() else {
            return;
        };
        let Some((fill, stroke, stroke_width)) = paint_parts(&element.kind) else {
            return;
        };
        gradient.matrix = crate::authoring_modify::default_gradient_matrix(&commands);
        if !stroke_well && !self.authoring_tools.brush_lock_fill {
            if let Some((from, to)) = drag_local
                && (to - from).length() > 1e-3
            {
                if gradient.kind == GradientKind::Linear {
                    let dx = f64::from(to.x - from.x) * 0.5 / 819.2;
                    let dy = f64::from(to.y - from.y) * 0.5 / 819.2;
                    gradient.matrix = [
                        dx,
                        dy,
                        -dy,
                        dx,
                        f64::from(from.x + to.x) * 0.5,
                        f64::from(from.y + to.y) * 0.5,
                    ];
                } else {
                    let dx = f64::from(to.x - from.x) / 819.2;
                    let dy = f64::from(to.y - from.y) / 819.2;
                    gradient.matrix = [dx, dy, -dy, dx, f64::from(from.x), f64::from(from.y)];
                }
            } else if let Some(pt) = click_local
                && gradient.kind == GradientKind::Radial
            {
                gradient.matrix[4] = f64::from(pt.x);
                gradient.matrix[5] = f64::from(pt.y);
            }
        }
        let (mut fill_gradient, mut stroke_gradient) = match &element.kind {
            ElementKind::PaintedPath {
                fill_gradient,
                stroke_gradient,
                ..
            } => (fill_gradient.clone(), stroke_gradient.clone()),
            _ => (None, None),
        };
        if stroke_well {
            stroke_gradient = Some(gradient);
        } else {
            fill_gradient = Some(gradient);
        }
        element.kind = ElementKind::PaintedPath {
            commands,
            fill_rule,
            fill,
            stroke,
            stroke_width,
            fill_gradient,
            stroke_gradient,
        };
    }

    /// Snapshot lightweight bounding boxes per eraser gesture; tessellate and clip candidate
    /// meshes lazily only when the swept eraser pointer AABB intersects `cand.bounds` (`ED-71`).
    pub(super) fn prepare_eraser_state(
        &self,
        p: &egui::Painter,
        mapping: StageMapping,
    ) -> Result<EraserSceneState, String> {
        let eligible: HashMap<_, _> = self
            .editable_targets()
            .into_iter()
            .map(|target| (target.element.clone(), target))
            .collect();
        let authored = mapping.map_scene(
            &self.presented_interactive_authored_scene(self.show_layer_masking(p.ctx())),
        );
        let clips = crate::stage_clipping::ClipMeshes::new(&authored.clips, Pos2::ZERO, 1.)?;
        let selected_set: std::collections::HashSet<&SelectionTarget> =
            if self.authoring_tools.eraser_mode == EraserMode::SelectedFills {
                self.selection.targets.iter().collect()
            } else {
                std::collections::HashSet::new()
            };
        let mut candidates = Vec::new();
        for draw in &authored.draws {
            let Some(target) = draw
                .item
                .instance_path
                .first()
                .and_then(|id| eligible.get(id))
            else {
                continue;
            };
            if self.authoring_tools.eraser_mode == EraserMode::SelectedFills
                && !selected_set.contains(target)
            {
                continue;
            }
            let mut item = draw.item.clone();
            let vector = paint_parts(&item.kind).is_some();
            if self.authoring_tools.eraser_mode != EraserMode::Objects {
                if !vector || item.instance_path.len() != 1 {
                    continue;
                }
                match self.authoring_tools.eraser_mode {
                    EraserMode::Fills | EraserMode::SelectedFills | EraserMode::Inside => {
                        apply_paint(&mut item.kind, None, Some(([0; 4], 0.)))
                    }
                    EraserMode::Strokes => {
                        apply_paint(&mut item.kind, Some([0; 4]), None);
                        item.bitmap_fill = None;
                        item.mesh_fill = None;
                    }
                    EraserMode::StrokeSegments | EraserMode::Objects => {}
                }
            } else if !vector && item.alpha <= 0. {
                continue;
            }
            let local_b = crate::stage::local_bounds(&item, p);
            if !local_b.is_finite() || local_b.is_negative() {
                continue;
            }
            let mut bounds = Rect::NOTHING;
            for pt in [
                local_b.left_top(),
                local_b.right_top(),
                local_b.right_bottom(),
                local_b.left_bottom(),
            ] {
                bounds.extend_with(affine(item.transform, pt));
            }
            if !bounds.is_finite() {
                continue;
            }
            candidates.push(EraserCandidate {
                target: target.clone(),
                bounds: bounds.expand(1.0),
                item,
                clip_ids: draw.clip_ids.clone(),
                vector,
                mesh: None,
            });
        }
        Ok(EraserSceneState { clips, candidates })
    }
}
