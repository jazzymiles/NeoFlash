//! Gradient transform handles, tool option popovers, and brush stroke commit helpers.

use super::*;

impl Editor {
    pub(super) fn gradient_hover_cursor(
        &self,
        origin: Pos2,
        mapping: StageMapping,
        pos: Pos2,
        alt: bool,
    ) -> Option<neoflash_ui::cursors::Cursor> {
        use neoflash_ui::cursors as nf;
        if let Some(g) = &self.authoring_tools.gesture
            && let Some(grad) = &g.gradient
        {
            return Some(match grad.handle_kind {
                GradientHandleKind::Center => nf::MOVE,
                GradientHandleKind::Rotate => nf::ROTATE,
                GradientHandleKind::Focal => nf::RESIZE_H,
                GradientHandleKind::Width => nf::RESIZE_H,
                GradientHandleKind::Radius => nf::RESIZE_D1,
            });
        }
        let element = self.selected_sampled()?;
        let fill = paint_gradient(&element.kind)?;
        let handles = gradient_handle_positions(
            origin,
            self.zoom,
            mapping,
            transform_matrix(element.transform),
            fill.matrix,
            (fill.kind == GradientKind::Radial).then_some(fill.focal_point_ratio),
        );
        match handles.hit(pos, alt)? {
            GradientHandleKind::Center => Some(nf::MOVE),
            GradientHandleKind::Rotate => Some(nf::ROTATE),
            GradientHandleKind::Focal => Some(nf::RESIZE_H),
            GradientHandleKind::Width => Some(nf::RESIZE_H),
            GradientHandleKind::Radius => Some(nf::RESIZE_D1),
        }
    }

    /// Slice Merge-mode fills and strokes on the active editable layer along `points`, selecting
    /// only the enclosed fragments in one Undo step. Object Drawing and grouped artwork remain
    /// whole objects.
    pub fn lasso_select_partial_fill(&mut self, points: &[[f64; 2]]) -> Vec<Id> {
        self.lasso_select_partial_fill_inner(points, None, false, "Lasso split geometry")
    }

    pub(super) fn lasso_select_partial_fill_inner(
        &mut self,
        points: &[[f64; 2]],
        pending_bitmap_break: Option<(Id, Id, u32, u32, bool)>,
        shift_extend: bool,
        undo_label: &str,
    ) -> Vec<Id> {
        self.finish_edits();
        if points.len() < 3 || !self.layer_editable() {
            return Vec::new();
        }
        let mut lasso_cmds = Vec::with_capacity(points.len() + 1);
        lasso_cmds.push(PathCommand::MoveTo {
            x: points[0][0],
            y: points[0][1],
        });
        for &[x, y] in &points[1..] {
            lasso_cmds.push(PathCommand::LineTo { x, y });
        }
        lasso_cmds.push(PathCommand::Close);

        let layer_idx = self.layer;
        let frame = self.frame;
        let mut candidate = self.project.clone();
        let sym_id = self.symbol_id().to_owned();
        let Some(layer_id) = candidate
            .symbol(&sym_id)
            .and_then(|s| s.timeline.layers.get(layer_idx))
            .map(|l| l.id.clone())
        else {
            return Vec::new();
        };

        let mut saved_original_bitmap: Option<Element> = None;
        if let Some((ref bmp_elem_id, ref res_id, bmp_w, bmp_h, bmp_smooth)) = pending_bitmap_break
        {
            Self::ensure_key_for_project(
                &mut candidate,
                &sym_id,
                &layer_id,
                frame,
                false,
                self.workspace.timeline_prefs.auto_keyframe,
            );
            if let Some(sym) = candidate.symbol_mut(&sym_id)
                && let Some(layer) = sym.timeline.layers.get_mut(layer_idx)
                && let Some(key) = layer.key_at_mut(frame)
                && let Some(el) = key.elements.iter_mut().find(|e| e.id == *bmp_elem_id)
            {
                saved_original_bitmap = Some(el.clone());
                el.scripts.clear();
                el.accessibility = None;
                el.transform.primitive = None;
                el.merge = true;
                el.kind = ElementKind::Path {
                    commands: rectangle_path_commands(
                        f64::from(bmp_w),
                        f64::from(bmp_h),
                        RectangleOptions::default(),
                    ),
                    fill_rule: FillRule::NonZero,
                    fill: [255, 255, 255, 255],
                    stroke: [0; 4],
                    stroke_width: 0.0,
                };
                key.set_bitmap_fill(AuthoredBitmapFill {
                    element_id: bmp_elem_id.clone(),
                    resource_id: res_id.clone(),
                    matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    repeat: false,
                    smoothing: bmp_smooth,
                });
            }
        }

        let Some(sym) = candidate.symbol_mut(&sym_id) else {
            return Vec::new();
        };
        let Some(layer) = sym.timeline.layers.get_mut(layer_idx) else {
            return Vec::new();
        };
        let mut prior_bf_by_id: HashMap<Id, (Transform, [f64; 6], AuthoredBitmapFill)> =
            HashMap::new();
        let mut prior_ids: std::collections::HashSet<Id> = std::collections::HashSet::new();
        let mut elem_count_before = 0usize;
        if let Some(key) = layer.key_at(frame) {
            elem_count_before = key.elements.len();
            for el in &key.elements {
                prior_ids.insert(el.id.clone());
            }
            for bf in &key.bitmap_fills {
                if let Some(el) = key.elements.iter().find(|e| e.id == bf.element_id) {
                    prior_bf_by_id.insert(
                        bf.element_id.clone(),
                        (
                            el.transform,
                            multiply_matrices(transform_matrix(el.transform), bf.matrix),
                            bf.clone(),
                        ),
                    );
                }
            }
        }

        let Some(selected_ids) =
            crate::stage_selection::edit_ungrouped_merge_shapes(layer, frame, |elements| {
                lasso_split_merge_fills(elements, &lasso_cmds)
            })
        else {
            return Vec::new();
        };
        if selected_ids.is_empty() {
            return Vec::new();
        }

        // ED-69: If Magic Wand selected the entire bitmap without splitting it (`outside_pieces`
        // was empty, so `selected_ids` still contains `bmp_elem_id`), preserve the original
        // `ElementKind::Bitmap`, its `scripts`, and its `accessibility` instead of breaking it apart!
        if let Some((ref bmp_elem_id, ..)) = pending_bitmap_break
            && selected_ids.contains(bmp_elem_id)
        {
            let only_whole_bitmap = selected_ids.len() == 1
                && layer
                    .key_at(frame)
                    .is_some_and(|k| k.elements.len() == elem_count_before);
            if only_whole_bitmap {
                let mut targets = if shift_extend {
                    self.selection.targets.clone()
                } else {
                    Vec::new()
                };
                let target = SelectionTarget {
                    layer: layer_id,
                    element: bmp_elem_id.clone(),
                };
                if !targets.contains(&target) {
                    targets.push(target);
                }
                self.set_selection(targets);
                return selected_ids;
            }
            if let Some(orig_el) = saved_original_bitmap
                && let Some(key) = layer.key_at_mut(frame)
            {
                if let Some(slot) = key.elements.iter_mut().find(|e| e.id == *bmp_elem_id) {
                    *slot = orig_el;
                }
                key.bitmap_fills.retain(|bf| bf.element_id != *bmp_elem_id);
                prior_bf_by_id.remove(bmp_elem_id);
            }
        }

        // ED-70: Propagate `AuthoredBitmapFill` provenance across all split fragments (`outside_pieces`
        // and `inside_pieces`), even when `outside_pieces[0]` retained the source element ID.
        if !prior_bf_by_id.is_empty()
            && let Some(key) = layer.key_at_mut(frame)
        {
            let current_ids: std::collections::HashSet<Id> =
                key.elements.iter().map(|e| e.id.clone()).collect();
            let mut active_parent_bf: Option<(Transform, [f64; 6], AuthoredBitmapFill)> = None;
            let mut updated_bfs: Vec<AuthoredBitmapFill> = Vec::new();
            for el in &key.elements {
                if prior_ids.contains(&el.id) {
                    active_parent_bf = prior_bf_by_id.get(&el.id).cloned();
                    if let Some((prior_tf, world_matrix, ref template_bf)) = active_parent_bf {
                        let mut bf = template_bf.clone();
                        bf.element_id = el.id.clone();
                        if el.transform != prior_tf {
                            let inv = invert_affine_or_identity(transform_matrix(el.transform));
                            bf.matrix = multiply_matrices(inv, world_matrix);
                        }
                        updated_bfs.push(bf);
                    }
                } else if el.merge
                    && !matches!(
                        el.kind,
                        ElementKind::Path { fill, .. } | ElementKind::PaintedPath { fill, .. } if fill[3] == 0
                    )
                    && let Some((_, world_matrix, ref template_bf)) = active_parent_bf
                {
                    let inv = invert_affine_or_identity(transform_matrix(el.transform));
                    let mut bf = template_bf.clone();
                    bf.element_id = el.id.clone();
                    bf.matrix = multiply_matrices(inv, world_matrix);
                    updated_bfs.push(bf);
                }
            }
            key.bitmap_fills
                .retain(|bf| current_ids.contains(&bf.element_id));
            for bf in updated_bfs {
                key.set_bitmap_fill(bf);
            }
        }

        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        if candidate.validate().is_err() {
            return Vec::new();
        }
        if candidate != self.project {
            self.transact_named(undo_label, |s| {
                s.project = candidate;
            });
        }
        let mut targets = if shift_extend {
            self.selection.targets.clone()
        } else {
            Vec::new()
        };
        for element in &selected_ids {
            let target = SelectionTarget {
                layer: layer_id.clone(),
                element: element.clone(),
            };
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        self.set_selection(targets);
        selected_ids
    }

    /// Classic Flash 8 Magic Wand selection at `stage_pt`:
    /// 1. When clicking a bitmap (`ElementKind::Bitmap` or a broken-apart Merge shape with an
    ///    `AuthoredBitmapFill`), flood-fills contiguous pixels within `magic_wand_threshold`
    ///    (`0..=200`), traces the contour using `magic_wand_smoothing`, and slices/selects the
    ///    matching region in one Undo step.
    /// 2. When clicking a solid vector fill, selects editable vector fills whose color lies within
    ///    `magic_wand_threshold`.
    pub fn magic_wand_select_at(&mut self, stage_pt: Pos2, shift: bool) -> Vec<Id> {
        self.finish_edits();
        if !self.layer_editable() {
            return Vec::new();
        }
        let threshold = self.authoring_tools.magic_wand_threshold.clamp(0, 200);
        let smoothing = self.authoring_tools.magic_wand_smoothing;
        let layer_idx = self.layer;
        let frame = self.frame;

        // 1. Check if `stage_pt` hits a Bitmap or a broken-apart Bitmap fill on the active layer.
        let bitmap_hit: Option<(Id, Id, [f64; 6], bool, bool)> = {
            let sym = self.symbol();
            let layer = &sym.timeline.layers[layer_idx];
            let key = layer.key_at(frame);
            let sampled = sample_layer_at_fps(layer, frame, f64::from(self.project.fps));
            let mut hit = None;
            for element in sampled.iter().rev() {
                if !element.visible {
                    continue;
                }
                match &element.kind {
                    ElementKind::Bitmap {
                        resource_id,
                        width,
                        height,
                        smoothing: bmp_smooth,
                    } => {
                        let elem_m = transform_matrix(element.transform);
                        if let Some(local) = inverse(elem_m, stage_pt)
                            && local.x >= 0.0
                            && local.y >= 0.0
                            && local.x < *width as f32
                            && local.y < *height as f32
                        {
                            hit = Some((
                                element.id.clone(),
                                resource_id.clone(),
                                elem_m,
                                true,
                                *bmp_smooth,
                            ));
                            break;
                        }
                    }
                    ElementKind::Path {
                        commands,
                        fill_rule,
                        fill,
                        ..
                    }
                    | ElementKind::PaintedPath {
                        commands,
                        fill_rule,
                        fill,
                        ..
                    } if fill[3] > 0 => {
                        let Some(bf) = key.and_then(|k| {
                            k.bitmap_fills.iter().find(|bf| bf.element_id == element.id)
                        }) else {
                            continue;
                        };
                        let elem_m = transform_matrix(element.transform);
                        if let Some(local) = inverse(elem_m, stage_pt)
                            && geometry_contains(commands, *fill_rule, None, local)
                        {
                            let world_bmp_m = multiply_matrices(elem_m, bf.matrix);
                            hit = Some((
                                element.id.clone(),
                                bf.resource_id.clone(),
                                world_bmp_m,
                                false,
                                bf.smoothing,
                            ));
                            break;
                        }
                    }
                    _ => {}
                }
            }
            hit
        };

        if let Some((elem_id, resource_id, world_bmp_m, needs_break_apart, bmp_smoothing)) =
            bitmap_hit
            && let Some(bmp_pt) = inverse(world_bmp_m, stage_pt)
            && let Some(resource) = self
                .project
                .resources
                .iter()
                .find(|r| r.id == resource_id)
                .cloned()
            && let Ok(decoded) = resource.decode_image()
        {
            let w = decoded.width as usize;
            let h = decoded.height as usize;
            if w > 0 && h > 0 {
                let sx = (bmp_pt.x.floor() as isize).rem_euclid(w as isize) as usize;
                let sy = (bmp_pt.y.floor() as isize).rem_euclid(h as isize) as usize;
                let (contour_bmp, covers_all_pixels) =
                    magic_wand_bitmap_contour(&decoded.rgba, w, h, sx, sy, threshold, smoothing);
                let effective_contour = if covers_all_pixels {
                    vec![
                        [0.0, 0.0],
                        [w as f64, 0.0],
                        [w as f64, h as f64],
                        [0.0, h as f64],
                    ]
                } else {
                    contour_bmp
                };
                if effective_contour.len() >= 3 {
                    let stage_poly: Vec<[f64; 2]> = effective_contour
                        .into_iter()
                        .map(|[bx, by]| {
                            let p = affine(world_bmp_m, Pos2::new(bx as f32, by as f32));
                            [f64::from(p.x), f64::from(p.y)]
                        })
                        .collect();
                    let pending_break = needs_break_apart.then_some((
                        elem_id,
                        resource_id,
                        decoded.width,
                        decoded.height,
                        bmp_smoothing,
                    ));
                    return self.lasso_select_partial_fill_inner(
                        &stage_poly,
                        pending_break,
                        shift,
                        "Magic Wand split",
                    );
                }
            }
        }

        // 2. Fallback for vector fills: select editable vector shapes whose fill color is within
        // `magic_wand_threshold` of the clicked shape's fill color.
        let sym = self.symbol();
        let layer = &sym.timeline.layers[layer_idx];
        let layer_id = layer.id.clone();
        let sampled = sample_layer_at_fps(layer, frame, f64::from(self.project.fps));
        let mut seed_color: Option<[u8; 4]> = None;
        for element in sampled.iter().rev() {
            if !element.visible {
                continue;
            }
            let Some((commands, fill_rule, _)) = path_geometry(&element.kind) else {
                continue;
            };
            let fill = match &element.kind {
                ElementKind::Rectangle { fill, .. }
                | ElementKind::Ellipse { fill, .. }
                | ElementKind::Path { fill, .. }
                | ElementKind::PaintedPath { fill, .. } => *fill,
                _ => continue,
            };
            if fill[3] == 0 {
                continue;
            }
            if let Some(local) = inverse(transform_matrix(element.transform), stage_pt)
                && geometry_contains(&commands, fill_rule, None, local)
            {
                seed_color = Some(fill);
                break;
            }
        }
        let Some(seed) = seed_color else {
            if !shift {
                self.set_selection(Vec::new());
            }
            return Vec::new();
        };
        let mut matched_ids = Vec::new();
        let mut targets = if shift {
            self.selection.targets.clone()
        } else {
            Vec::new()
        };
        for element in &sampled {
            if !element.visible {
                continue;
            }
            let fill = match &element.kind {
                ElementKind::Rectangle { fill, .. }
                | ElementKind::Ellipse { fill, .. }
                | ElementKind::Path { fill, .. }
                | ElementKind::PaintedPath { fill, .. } => *fill,
                _ => continue,
            };
            if fill[3] > 0 && color_within_threshold(fill, seed, threshold) {
                matched_ids.push(element.id.clone());
                let target = SelectionTarget {
                    layer: layer_id.clone(),
                    element: element.id.clone(),
                };
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
        }
        self.set_selection(targets);
        matched_ids
    }

    /// Update the radial gradient `focal_point_ratio` (`-0.98..=0.98`) on the selected gradient
    /// fill in one `"Gradient focal point"` Undo step (`T-128`, `editor-paint-effects :: focal-handles`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_selected_gradient_focal_point(&mut self, focal_ratio: f64) -> bool {
        self.finish_edits();
        let Some(target) = self
            .selection
            .single()
            .filter(|t| self.target_editable(t))
            .cloned()
        else {
            return false;
        };
        let Some(element) = self.selected_sampled() else {
            return false;
        };
        let mut kind = element.kind;
        let ElementKind::PaintedPath {
            fill_gradient: Some(fill),
            ..
        } = &mut kind
        else {
            return false;
        };
        if fill.kind != GradientKind::Radial {
            return false;
        }
        fill.focal_point_ratio = focal_ratio.clamp(-0.98, 0.98);
        self.change_tool_elements(vec![(target, Some(kind))]);
        true
    }
    /// Options of the active tool (NF2 fields), shared by the Tools popover and Properties › Tool.
    pub(crate) fn authoring_tool_options(&mut self, ui: &mut egui::Ui) {
        use neoflash_ui::components as nf;
        let p = neoflash_ui::palette(ui.ctx());
        let note = |ui: &mut egui::Ui, text: &str, hint: Option<&str>| {
            let response = ui.label(
                neoflash_ui::typography::rich(text, neoflash_ui::TextStyle::Small)
                    .color(p.text_tertiary),
            );
            if let Some(hint) = hint {
                nf::tooltip(response, hint, None);
            }
        };
        let width = ui.available_width();
        match self.tool {
            Tool::Brush => self.brush_tool_contents(ui),
            Tool::Pencil => self.pencil_tool_contents(ui),
            Tool::Eraser => {
                nf::Select::options(
                    ui,
                    "eraser_mode",
                    &mut self.authoring_tools.eraser_mode,
                    &[
                        (EraserMode::StrokeSegments, "Erase normal"),
                        (EraserMode::Fills, "Erase fills"),
                        (EraserMode::Strokes, "Erase lines"),
                        (EraserMode::SelectedFills, "Erase selected fills"),
                        (EraserMode::Inside, "Erase inside"),
                        (EraserMode::Objects, "Erase whole objects"),
                    ],
                    width,
                );
                nf::Segmented::show(
                    ui,
                    &mut self.authoring_tools.eraser_shape,
                    &[
                        (EraserShape::Round, "Round"),
                        (EraserShape::Square, "Square"),
                    ],
                    true,
                );
                let mut size = f64::from(self.authoring_tools.eraser_size);
                ui.add(
                    nf::Field::new(&mut size, "Eraser size")
                        .prefix("Size")
                        .unit("px")
                        .range(1. ..=128.)
                        .stepper()
                        .width(width),
                );
                self.authoring_tools.eraser_size = size as f32;
                let (text, hint): (&str, Option<&str>) = match self.authoring_tools.eraser_mode {
                    EraserMode::Objects => (
                        "Remove touched objects",
                        Some(
                            "Removes each touched object completely, including its fill and stroke",
                        ),
                    ),
                    EraserMode::Fills => (
                        "Remove whole fills · keep strokes",
                        Some(
                            "Removes the entire fill of touched artwork. This mode does not cut holes into fills",
                        ),
                    ),
                    EraserMode::Strokes => (
                        "Remove whole strokes · keep fills",
                        Some(
                            "Removes the entire stroke of touched artwork, keeping its fill intact",
                        ),
                    ),
                    EraserMode::SelectedFills => (
                        "Remove selected fills · keep strokes",
                        Some(
                            "Erases only currently selected fills on editable layers, leaving unselected fills and all strokes intact",
                        ),
                    ),
                    EraserMode::Inside => (
                        "Remove fill where stroke began",
                        Some(
                            "Erases only the single fill inside which the eraser gesture started, leaving other fills and all strokes untouched",
                        ),
                    ),
                    EraserMode::StrokeSegments => (
                        "Cuts through fills and strokes along the eraser path. Grouped and Object Drawing artwork stays whole.",
                        None,
                    ),
                };
                note(ui, text, hint);
            }
            Tool::Lasso => {
                let response = ui.add(nf::Checkbox::new(
                    &mut self.authoring_tools.lasso_contact,
                    "Touch selects",
                ));
                nf::tooltip(
                    response,
                    "Select whole placements whose bounds touch the freehand loop; turn off to require enclosure. Hold Shift to add.",
                    None,
                );
                let partial_resp = ui.add(nf::Checkbox::new(
                    &mut self.authoring_tools.lasso_partial_fills,
                    "Slice merge fills",
                ));
                nf::tooltip(
                    partial_resp,
                    "Slice Merge-mode fills along the freehand lasso contour (or hold Option while dragging) to select only the enclosed fill region",
                    None,
                );
                let poly_resp = ui.add(nf::Checkbox::new(
                    &mut self.authoring_tools.lasso_polygon_mode,
                    "Polygon mode",
                ));
                if poly_resp.changed() && self.authoring_tools.lasso_polygon_mode {
                    self.authoring_tools.lasso_magic_wand = false;
                }
                nf::tooltip(
                    poly_resp,
                    "Click to add straight-sided polygon vertices; double-click (or press Enter) to close the selection loop",
                    None,
                );
                let wand_resp = ui.add(nf::Checkbox::new(
                    &mut self.authoring_tools.lasso_magic_wand,
                    "Magic wand",
                ));
                if wand_resp.changed() && self.authoring_tools.lasso_magic_wand {
                    self.authoring_tools.lasso_polygon_mode = false;
                    self.authoring_tools.lasso_polygon.clear();
                }
                nf::tooltip(
                    wand_resp,
                    "Click a bitmap or fill to select contiguous pixels or fills of matching color within the Magic Wand threshold",
                    None,
                );
                if ui.add(nf::Button::ghost("Magic wand settings…")).clicked() {
                    self.open_magic_wand_settings();
                }
            }
            Tool::Zoom => {
                nf::Segmented::show(
                    ui,
                    &mut self.authoring_tools.zoom_out,
                    &[(false, "Zoom in"), (true, "Zoom out")],
                    true,
                );
                note(
                    ui,
                    "Click or drag area",
                    Some("Option temporarily zooms out. Drag a rectangle to fit that area."),
                );
            }
            Tool::Gradient => {
                note(ui, "Existing fill", None);
                note(ui, "Center: move", None);
                note(ui, "Square: scale / rotate", None);
            }
            Tool::Bucket => {
                let label = format!("Gap size: {}", self.authoring_tools.gap_close.label());
                let (response, _) = nf::Select::new("bucket_gap_size", &label)
                    .width(width)
                    .show(ui, |ui| {
                        for mode in [
                            GapCloseMode::None,
                            GapCloseMode::Small,
                            GapCloseMode::Medium,
                            GapCloseMode::Large,
                        ] {
                            if ui
                                .add(
                                    nf::MenuItem::new(mode.label())
                                        .checked(mode == self.authoring_tools.gap_close),
                                )
                                .clicked()
                            {
                                self.authoring_tools.gap_close = mode;
                            }
                        }
                    });
                nf::tooltip(
                    response,
                    "Closes each contour only when its end-to-start gap fits the chosen limit on screen: Small 6 px, Medium 14 px, Large 28 px. Fills authored vector shapes; bitmap flood fill is unsupported.",
                    None,
                );
                let text = match self.authoring_tools.gap_close {
                    GapCloseMode::None => "Fill closed vector shapes",
                    GapCloseMode::Small => "Close gaps up to 6 px on screen",
                    GapCloseMode::Medium => "Close gaps up to 14 px on screen",
                    GapCloseMode::Large => "Close gaps up to 28 px on screen",
                };
                note(ui, text, None);
            }
            Tool::Ink => note(
                ui,
                "Apply stroke",
                Some("Click vector artwork to apply the current stroke color and width."),
            ),
            Tool::Eyedropper => note(
                ui,
                "Sample color",
                Some(
                    "Click a stroke or fill, preserving alpha. Switches to Ink Bottle or Paint Bucket. Option chooses the stroke.",
                ),
            ),
            Tool::Line => note(ui, "Shift: 45°", None),
            Tool::PolyStar => {
                let kind = if self.authoring_tools.polystar_star {
                    "Star"
                } else {
                    "Polygon"
                };
                note(
                    ui,
                    &format!("{kind} · {} sides", self.authoring_tools.polystar_sides),
                    Some("Drag from centre to outer vertex. Hold Shift to snap to 45°."),
                );
                if ui.add(nf::Button::ghost("PolyStar settings…")).clicked() {
                    self.open_polystar_settings();
                }
            }
            Tool::Rectangle => {
                self.live_rectangle_tool_options(ui);
                if ui.add(nf::Button::ghost("PolyStar settings…")).clicked() {
                    self.open_polystar_settings();
                }
            }
            Tool::Ellipse => {
                self.live_oval_tool_options(ui);
            }
            Tool::Hand => {
                note(ui, "Drag to pan", None);
                note(ui, "Space: temporary", None);
            }
            _ => {}
        }
        if matches!(
            self.tool,
            Tool::Rectangle
                | Tool::Ellipse
                | Tool::PolyStar
                | Tool::Line
                | Tool::Pen
                | Tool::Pencil
                | Tool::Brush
        ) {
            nf::Segmented::show(
                ui,
                &mut self.workspace.drawing.object_drawing,
                &[(false, "Merge drawing"), (true, "Object drawing")],
                true,
            );
        }
        if matches!(
            self.tool,
            Tool::Select
                | Tool::Transform
                | Tool::Rectangle
                | Tool::Ellipse
                | Tool::PolyStar
                | Tool::Line
                | Tool::Pen
        ) {
            let snap_on = self.stage_view.prefs.objects_snap;
            let btn = ui.add(
                nf::IconButton::new(neoflash_ui::icons::i20::TOOL_SNAP, "Snap to objects")
                    .selected(snap_on),
            );
            if btn.clicked() {
                self.toggle_object_snap();
            }
        }
        if self.tool == Tool::Transform {
            self.free_transform_modifier_grid(ui);
        }
    }

    pub(crate) fn set_free_transform_mode(&mut self, mode: FreeTransformMode) {
        self.set_tool(Tool::Transform);
        self.authoring_tools.transform_mode = mode;
        if mode != FreeTransformMode::Envelope {
            self.vector.free_transform_submode = match mode {
                FreeTransformMode::Distort => crate::vector::FreeTransformSubmode::Distort,
                _ => crate::vector::FreeTransformSubmode::ScaleRotateSkew,
            };
        }
        self.status = match mode {
            FreeTransformMode::FreeTransform => "Free Transform".to_owned(),
            FreeTransformMode::RotateAndSkew => "Free Transform: Rotate and Skew".to_owned(),
            FreeTransformMode::Scale => "Free Transform: Scale".to_owned(),
            FreeTransformMode::Distort => "Free Transform: Distort".to_owned(),
            FreeTransformMode::Envelope => "Free Transform: Envelope".to_owned(),
        };
    }

    pub(crate) fn active_free_transform_mode(&self) -> FreeTransformMode {
        let mode = self.authoring_tools.transform_mode;
        if matches!(
            mode,
            FreeTransformMode::Distort | FreeTransformMode::Envelope
        ) && !self.can_distort_or_envelope_selection()
        {
            FreeTransformMode::FreeTransform
        } else {
            mode
        }
    }

    /// 2×2 Classic Flash Free Transform sub-mode modifier buttons (`Rotate and Skew`, `Scale`,
    /// `Distort`, `Envelope`) shown under `Options` when the Free Transform tool (`Q`) is active.
    pub(crate) fn free_transform_modifier_grid(&mut self, ui: &mut egui::Ui) {
        use crate::ui_icons::{TransformModifierIcon, transform_modifier_button};
        let active = self.active_free_transform_mode();
        let can_deform = self.can_distort_or_envelope_selection();
        let gap = neoflash_ui::tokens::space::s1() / 2.0;
        let row_w = 2.0 * neoflash_ui::metrics::tool_button() + gap;
        let row_h = neoflash_ui::metrics::tool_button();
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if transform_modifier_button(
                    ui,
                    TransformModifierIcon::RotateAndSkew,
                    active == FreeTransformMode::RotateAndSkew,
                    true,
                    "Rotate and Skew",
                )
                .clicked()
                {
                    let next = if active == FreeTransformMode::RotateAndSkew {
                        FreeTransformMode::FreeTransform
                    } else {
                        FreeTransformMode::RotateAndSkew
                    };
                    self.set_free_transform_mode(next);
                }
                if transform_modifier_button(
                    ui,
                    TransformModifierIcon::Scale,
                    active == FreeTransformMode::Scale,
                    true,
                    "Scale",
                )
                .clicked()
                {
                    let next = if active == FreeTransformMode::Scale {
                        FreeTransformMode::FreeTransform
                    } else {
                        FreeTransformMode::Scale
                    };
                    self.set_free_transform_mode(next);
                }
            },
        );
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if transform_modifier_button(
                    ui,
                    TransformModifierIcon::Distort,
                    active == FreeTransformMode::Distort,
                    can_deform,
                    "Distort",
                )
                .clicked()
                {
                    let next = if active == FreeTransformMode::Distort {
                        FreeTransformMode::FreeTransform
                    } else {
                        FreeTransformMode::Distort
                    };
                    self.set_free_transform_mode(next);
                }
                if transform_modifier_button(
                    ui,
                    TransformModifierIcon::Envelope,
                    active == FreeTransformMode::Envelope,
                    can_deform,
                    "Envelope",
                )
                .clicked()
                {
                    let next = if active == FreeTransformMode::Envelope {
                        FreeTransformMode::FreeTransform
                    } else {
                        FreeTransformMode::Envelope
                    };
                    self.set_free_transform_mode(next);
                }
            },
        );
    }

    /// Open the Classic Flash 8 `Magic wand settings` modal seeded from current Lasso state.
    pub(crate) fn open_magic_wand_settings(&mut self) {
        self.authoring_tools.magic_wand_dialog = Some((
            self.authoring_tools.magic_wand_threshold.clamp(0, 200),
            self.authoring_tools.magic_wand_smoothing,
        ));
    }

    /// Render the `Magic wand settings` modal dialog (`Threshold: 0..=200`,
    /// `Smoothing: Pixels | Rough | Normal | Smooth`) when open.
    pub(crate) fn magic_wand_settings_modal(&mut self, ctx: &egui::Context) {
        let Some((mut threshold, mut smoothing)) = self.authoring_tools.magic_wand_dialog else {
            return;
        };
        use crate::panels::dialog_helpers::{FormDialog, dialog_width, form_hint, form_row};
        use neoflash_ui::{components as c, metrics};
        let mut accept = false;
        let mut cancel = false;
        let width = dialog_width(ctx, metrics::dialog_s());
        let modal = egui::Modal::new(egui::Id::new("nf2-magic-wand-settings"))
            .frame(c::Surface::Dialog.frame(ctx))
            .backdrop_color(neoflash_ui::palette(ctx).overlay)
            .show(ctx, |ui| {
                let dialog = FormDialog::show(ui, "Magic wand settings", width, None);
                cancel |= dialog.close;
                dialog.page(ui, "magic-wand-page", |ui, _| {
                    form_row(ui, "Threshold", |ui| {
                        let mut threshold_f = f64::from(threshold);
                        if ui
                            .add(
                                c::Field::new(&mut threshold_f, "Threshold")
                                    .range(0.0..=200.0)
                                    .decimals(0)
                                    .stepper()
                                    .width(metrics::field_s()),
                            )
                            .changed()
                        {
                            threshold = (threshold_f.round() as u32).clamp(0, 200) as u8;
                        }
                    });
                    form_hint(ui, "Enter a value between 0 and 200");
                    form_row(ui, "Smoothing", |ui| {
                        c::Select::options(
                            ui,
                            "magic-wand-smoothing",
                            &mut smoothing,
                            &[
                                (MagicWandSmoothing::Pixels, "Pixels"),
                                (MagicWandSmoothing::Rough, "Rough"),
                                (MagicWandSmoothing::Normal, "Normal"),
                                (MagicWandSmoothing::Smooth, "Smooth"),
                            ],
                            metrics::field_m(),
                        );
                    });
                });
                dialog.footer(
                    ui,
                    |_| {},
                    |ui| {
                        accept |= ui.add(c::Button::primary("OK")).clicked();
                        cancel |= ui.add(c::Button::new("Cancel")).clicked();
                    },
                );
            });
        if modal.should_close() {
            cancel = true;
        }
        if !crate::panels::dialog_helpers::blocks_local_dialog_enter(ctx)
            && ctx.input(|i| i.key_pressed(egui::Key::Enter))
        {
            accept = true;
        }
        if !crate::panels::dialog_helpers::is_any_popup_open(ctx)
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            cancel = true;
        }
        if accept {
            self.authoring_tools.magic_wand_threshold = threshold.clamp(0, 200);
            self.authoring_tools.magic_wand_smoothing = smoothing;
            self.authoring_tools.magic_wand_dialog = None;
            self.authoring_tools.lasso_magic_wand = true;
            self.authoring_tools.lasso_polygon_mode = false;
            self.authoring_tools.lasso_polygon.clear();
            self.set_tool(Tool::Lasso);
        } else if cancel {
            self.authoring_tools.magic_wand_dialog = None;
        } else {
            self.authoring_tools.magic_wand_dialog = Some((threshold, smoothing));
        }
    }

    /// Open the NF2 `PolyStar tool settings` modal seeded from current PolyStar tool state.
    pub(crate) fn open_polystar_settings(&mut self) {
        self.authoring_tools.polystar_dialog = Some((
            self.authoring_tools.polystar_star,
            self.authoring_tools.polystar_sides.clamp(3, 32),
            self.authoring_tools.polystar_point_size.clamp(0.05, 0.95),
        ));
    }

    /// Render the NF2 `PolyStar tool settings` modal dialog when open.
    pub(crate) fn polystar_settings_modal(&mut self, ctx: &egui::Context) {
        self.magic_wand_settings_modal(ctx);
        let Some((mut star, mut sides, mut point_size)) = self.authoring_tools.polystar_dialog
        else {
            return;
        };
        use crate::panels::dialog_helpers::{FormDialog, dialog_width, field_block, form_row};
        use neoflash_ui::{components as c, metrics, tokens::TextStyle, typography::rich};
        let mut accept = false;
        let mut cancel = false;
        let width = dialog_width(ctx, metrics::dialog_s());
        let modal = egui::Modal::new(egui::Id::new("nf2-polystar-settings"))
            .frame(c::Surface::Dialog.frame(ctx))
            .backdrop_color(neoflash_ui::palette(ctx).overlay)
            .show(ctx, |ui| {
                let dialog = FormDialog::show(ui, "PolyStar tool settings", width, None);
                cancel |= dialog.close;
                dialog.page(ui, "polystar-page", |ui, _| {
                    let nf = neoflash_ui::palette(ui.ctx());
                    // Shape preview on top: artwork four list rows high.
                    let frame =
                        field_block(ui, egui::vec2(ui.available_width(), 4.0 * metrics::row()));
                    let center = frame.center();
                    let outer_r = frame.height() / 2.0 - metrics::row_gap() - 2.0;
                    let count = if star { sides * 2 } else { sides } as usize;
                    let inner_r = outer_r * (point_size.clamp(0.05, 0.95) as f32);
                    let points: Vec<Pos2> = (0..count)
                        .map(|i| {
                            let a = -std::f32::consts::FRAC_PI_2
                                + (i as f32) * std::f32::consts::TAU / (count as f32);
                            let r = if star && i % 2 == 1 { inner_r } else { outer_r };
                            center + egui::vec2(a.cos(), a.sin()) * r
                        })
                        .collect();
                    let fill = if self.fill[3] > 0 {
                        Color32::from_rgba_unmultiplied(
                            self.fill[0],
                            self.fill[1],
                            self.fill[2],
                            self.fill[3],
                        )
                    } else {
                        nf.accent_default
                    };
                    let stroke = if self.stroke[3] > 0 {
                        Color32::from_rgba_unmultiplied(
                            self.stroke[0],
                            self.stroke[1],
                            self.stroke[2],
                            self.stroke[3],
                        )
                    } else {
                        nf.text_primary
                    };
                    for i in 0..points.len() {
                        // A hairline of the fill hides the seams between the fan triangles.
                        ui.painter().add(Shape::convex_polygon(
                            vec![center, points[i], points[(i + 1) % points.len()]],
                            fill,
                            Stroke::new(1.0_f32, fill),
                        ));
                    }
                    ui.painter()
                        .add(Shape::closed_line(points, Stroke::new(1.5_f32, stroke)));

                    form_row(ui, "Style", |ui| {
                        c::Select::options(
                            ui,
                            "polystar-style",
                            &mut star,
                            &[(false, "Polygon"), (true, "Star")],
                            metrics::field_m(),
                        );
                    });
                    form_row(ui, "Sides", |ui| {
                        let mut sides_f = f64::from(sides);
                        if ui
                            .add(
                                c::Field::new(&mut sides_f, "Sides")
                                    .range(3.0..=32.0)
                                    .decimals(0)
                                    .stepper()
                                    .width(metrics::field_s()),
                            )
                            .changed()
                        {
                            sides = (sides_f.round() as u32).clamp(3, 32);
                        }
                    });
                    form_row(ui, "Point size", |ui| {
                        ui.add_enabled(
                            star,
                            c::Field::new(&mut point_size, "Point size")
                                .range(0.05..=0.95)
                                .decimals(2)
                                .stepper()
                                .width(metrics::field_s()),
                        );
                    });
                    ui.add(
                        egui::Label::new(
                            rich("Point size 0–1: smaller = sharper points", TextStyle::Small)
                                .color(nf.text_tertiary),
                        )
                        .wrap(),
                    );
                });
                dialog.footer(
                    ui,
                    |_| {},
                    |ui| {
                        accept |= ui.add(c::Button::primary("OK")).clicked();
                        cancel |= ui.add(c::Button::new("Cancel")).clicked();
                    },
                );
            });
        if modal.should_close() {
            cancel = true;
        }
        if !crate::panels::dialog_helpers::blocks_local_dialog_enter(ctx)
            && ctx.input(|i| i.key_pressed(egui::Key::Enter))
        {
            accept = true;
        }
        if !crate::panels::dialog_helpers::is_any_popup_open(ctx)
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            cancel = true;
        }
        if accept {
            self.authoring_tools.polystar_star = star;
            self.authoring_tools.polystar_sides = sides.clamp(3, 32);
            self.authoring_tools.polystar_point_size = point_size.clamp(0.05, 0.95);
            self.authoring_tools.polystar_dialog = None;
            self.set_tool(Tool::PolyStar);
        } else if cancel {
            self.authoring_tools.polystar_dialog = None;
        } else {
            self.authoring_tools.polystar_dialog = Some((star, sides, point_size));
        }
    }

    /// Renders NF2 `Rectangle options` or `Oval options` in Properties for a selected
    /// `Rectangle` or `Ellipse`, returning `Some(control_id)` when `element` changed.
    pub(crate) fn primitive_options_properties_ui(
        &mut self,
        ui: &mut egui::Ui,
        element: &mut Element,
    ) -> Option<egui::Id> {
        use neoflash_ui::components as c;
        match &element.kind {
            ElementKind::Rectangle { .. } => {
                let mut opts = element.rectangle_options();
                let mut changed = None;
                c::SectionHeader::new("Rectangle options")
                    .id_salt(("primitive-rect-options", &element.id))
                    .default_open(true)
                    .show(ui, |ui| {
                        changed = rectangle_options_widgets(ui, &mut opts);
                    });
                if changed.is_some() {
                    element.set_rectangle_options(opts);
                    self.authoring_tools.rect_options = opts;
                }
                changed
            }
            ElementKind::Ellipse { .. } => {
                let mut opts = element.oval_options();
                let mut changed = None;
                c::SectionHeader::new("Oval options")
                    .id_salt(("primitive-oval-options", &element.id))
                    .default_open(true)
                    .show(ui, |ui| {
                        changed = oval_options_widgets(ui, &mut opts);
                    });
                if changed.is_some() {
                    element.set_oval_options(opts);
                    self.authoring_tools.oval_options = opts;
                }
                changed
            }
            _ => None,
        }
    }

    pub(super) fn live_rectangle_tool_options(&mut self, ui: &mut egui::Ui) {
        let selected_rect = self
            .selection
            .single()
            .filter(|t| self.target_editable(t))
            .cloned()
            .and_then(|target| {
                let el = self.selected_sampled()?;
                matches!(el.kind, ElementKind::Rectangle { .. })
                    .then(|| (target, el.rectangle_options()))
            });
        let mut opts = selected_rect
            .as_ref()
            .map(|(_, o)| *o)
            .unwrap_or(self.authoring_tools.rect_options);
        if let Some(control) = rectangle_options_widgets(ui, &mut opts) {
            self.authoring_tools.rect_options = opts;
            if let Some((target, _)) = selected_rect {
                let scope = egui::Id::new("tool-rect-primitive-options");
                self.begin_property_edit(scope, control);
                self.ensure_key_for(&target.layer, false);
                if let Some(layer_idx) = self.target_layer_index(&target) {
                    let frame = self.frame;
                    if let Some(el) = self.symbol_mut().timeline.layers[layer_idx]
                        .key_at_mut(frame)
                        .and_then(|k| k.elements.iter_mut().find(|e| e.id == target.element))
                    {
                        el.set_rectangle_options(opts);
                    }
                    self.project.upgrade_format_for_features();
                }
            }
        }
    }

    pub(super) fn live_oval_tool_options(&mut self, ui: &mut egui::Ui) {
        let selected_oval = self
            .selection
            .single()
            .filter(|t| self.target_editable(t))
            .cloned()
            .and_then(|target| {
                let el = self.selected_sampled()?;
                matches!(el.kind, ElementKind::Ellipse { .. }).then(|| (target, el.oval_options()))
            });
        let mut opts = selected_oval
            .as_ref()
            .map(|(_, o)| *o)
            .unwrap_or(self.authoring_tools.oval_options);
        if let Some(control) = oval_options_widgets(ui, &mut opts) {
            self.authoring_tools.oval_options = opts;
            if let Some((target, _)) = selected_oval {
                let scope = egui::Id::new("tool-oval-primitive-options");
                self.begin_property_edit(scope, control);
                self.ensure_key_for(&target.layer, false);
                if let Some(layer_idx) = self.target_layer_index(&target) {
                    let frame = self.frame;
                    if let Some(el) = self.symbol_mut().timeline.layers[layer_idx]
                        .key_at_mut(frame)
                        .and_then(|k| k.elements.iter_mut().find(|e| e.id == target.element))
                    {
                        el.set_oval_options(opts);
                    }
                    self.project.upgrade_format_for_features();
                }
            }
        }
    }
}

pub(super) fn rectangle_options_widgets(
    ui: &mut egui::Ui,
    opts: &mut RectangleOptions,
) -> Option<egui::Id> {
    use neoflash_ui::{components as c, icons::i16};
    let mut changed = None;
    let mut r = opts.corner_radii;
    let mut edited_corner = None;
    let (mut top_left, mut top_right) = (r[0], r[1]);
    let (tl, (tr, link)) = crate::paint_controls::two_column_row(
        ui,
        |ui, width| {
            ui.add(
                c::Field::new(&mut top_left, "Top-left radius")
                    .prefix("↖")
                    .range(0.0..=500.0)
                    .decimals(0)
                    .stepper()
                    .width(width),
            )
        },
        |ui, width| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = neoflash_ui::tokens::space::s2();
                let field_width =
                    (width - crate::theme::control_h() - neoflash_ui::tokens::space::s2()).max(0.0);
                let tr = ui.add(
                    c::Field::new(&mut top_right, "Top-right radius")
                        .prefix("↗")
                        .range(0.0..=500.0)
                        .decimals(0)
                        .stepper()
                        .width(field_width),
                );
                let link = ui.add(
                    c::IconButton::new(i16::LINK, "Lock corners").selected(opts.corners_locked),
                );
                (tr, link)
            })
            .inner
        },
    );
    if tl.changed() {
        edited_corner = Some((0, tl.id));
        r[0] = top_left;
    }
    if tr.changed() {
        edited_corner = Some((1, tr.id));
        r[1] = top_right;
    }
    if link.clicked() {
        opts.corners_locked = !opts.corners_locked;
        if opts.corners_locked {
            r = [r[0]; 4];
        }
        changed = Some(link.id);
    }

    let (mut bottom_left, mut bottom_right) = (r[3], r[2]);
    let (bl, br) = crate::paint_controls::two_column_row(
        ui,
        |ui, width| {
            ui.add(
                c::Field::new(&mut bottom_left, "Bottom-left radius")
                    .prefix("↙")
                    .range(0.0..=500.0)
                    .decimals(0)
                    .stepper()
                    .width(width),
            )
        },
        |ui, width| {
            ui.add(
                c::Field::new(&mut bottom_right, "Bottom-right radius")
                    .prefix("↘")
                    .range(0.0..=500.0)
                    .decimals(0)
                    .stepper()
                    .width(width),
            )
        },
    );
    if bl.changed() {
        edited_corner = Some((3, bl.id));
        r[3] = bottom_left;
    }
    if br.changed() {
        edited_corner = Some((2, br.id));
        r[2] = bottom_right;
    }
    if let Some((idx, id)) = edited_corner {
        let v = r[idx].clamp(0.0, 500.0);
        if opts.corners_locked {
            r = [v; 4];
        } else {
            r[idx] = v;
        }
        changed = Some(id);
    }
    let mut slider_val = r[0].clamp(0.0, 100.0);
    let slider = ui.add(
        c::Slider::new(&mut slider_val, 0.0..=100.0, "Corner radius").width(ui.available_width()),
    );
    if slider.changed() {
        r = [slider_val; 4];
        changed = Some(slider.id);
    }
    opts.corner_radii = r;
    let reset = ui.add(c::Button::ghost("Reset"));
    if reset.clicked() && !opts.is_default() {
        *opts = RectangleOptions::default();
        changed = Some(reset.id);
    }
    changed
}

pub(super) fn oval_options_widgets(ui: &mut egui::Ui, opts: &mut OvalOptions) -> Option<egui::Id> {
    use neoflash_ui::{components as c, icons::i16, tokens::space};
    let mut changed = None;
    let (s, e) = crate::paint_controls::two_column_row(
        ui,
        |ui, width| {
            ui.add(
                c::Field::new(&mut opts.start_angle, "Start")
                    .prefix("Start")
                    .unit("°")
                    .range(0.0..=360.0)
                    .decimals(0)
                    .stepper()
                    .width(width),
            )
        },
        |ui, width| {
            ui.add(
                c::Field::new(&mut opts.end_angle, "End")
                    .prefix("End")
                    .unit("°")
                    .range(0.0..=360.0)
                    .decimals(0)
                    .stepper()
                    .width(width),
            )
        },
    );
    if s.changed() {
        opts.start_angle = opts.start_angle.clamp(0.0, 360.0);
        changed = Some(s.id);
    }
    if e.changed() {
        opts.end_angle = opts.end_angle.clamp(0.0, 360.0);
        changed = Some(e.id);
    }
    // FORM_GRID_EXCEPTION: Inner is deliberately paired with an action checkbox, not a value.
    let inner_width = ((ui.available_width() - space::s2()) / 2.0).max(64.0);
    ui.horizontal(|ui| {
        let inner = ui.add(
            c::Field::new(&mut opts.inner_radius, "Inner")
                .prefix("Inner")
                .unit("%")
                .range(0.0..=99.0)
                .decimals(0)
                .stepper()
                .width(inner_width),
        );
        if inner.changed() {
            opts.inner_radius = opts.inner_radius.clamp(0.0, 99.0);
            changed = Some(inner.id);
        }
        let close = ui.add(c::Checkbox::new(&mut opts.close_path, "Close path"));
        if close.changed() {
            changed = Some(close.id);
        }
    });
    let reset = ui.add(c::Button::ghost("Reset").icon(i16::RESET_TRANSFORM));
    if reset.clicked() && !opts.is_default() {
        *opts = OvalOptions::default();
        changed = Some(reset.id);
    }
    changed
}

impl Editor {
    pub(super) fn brush_gesture_commands(&self, gesture: &Gesture) -> Vec<PathCommand> {
        let mut points = gesture.points.clone();
        let smoothing = (self.authoring_tools.brush_smoothing / 100.) as f32;
        if smoothing > 0. && points.len() > 2 {
            for (index, triple) in gesture.points.windows(3).enumerate() {
                points[index + 1] =
                    triple[1].lerp(triple[0].lerp(triple[2], 0.5), smoothing * 0.75);
            }
        }
        let mut pressure = if self.authoring_tools.brush_pressure {
            gesture.pressures.clone()
        } else {
            vec![1.; points.len()]
        };
        if smoothing > 0. && points.len() > 3 && pressure.len() == points.len() {
            let pos_tol =
                local_position_tolerance(gesture.mapping, gesture.zoom, 0.15 + smoothing * 0.65);
            (points, pressure) = simplify_round_spine(&points, &pressure, pos_tol, 0.025);
        }
        let pos_tol = local_position_tolerance(gesture.mapping, gesture.zoom, 0.22);
        let hardware_tilt: Option<[f32; 2]> = if self.authoring_tools.brush_tilt {
            gesture
                .tilts
                .iter()
                .rev()
                .copied()
                .find(|[tx, ty]| crate::tablet_input::tilt_to_nib_angle_rad(*tx, *ty).is_some())
        } else {
            None
        };
        if let Some(preset) = self.authoring_tools.artistic_brush {
            let nib_angle = hardware_tilt
                .and_then(|[tx, ty]| crate::tablet_input::tilt_to_nib_angle_rad(tx, ty));
            return artistic_brush_outline_with_tilt(
                &points,
                &pressure,
                self.authoring_tools.brush_size,
                preset,
                self.authoring_tools.brush_tilt,
                nib_angle,
                pos_tol,
            );
        }
        let shape = if let Some([tx, ty]) = hardware_tilt {
            crate::tablet_input::tilt_to_brush_shape(tx, ty)
        } else {
            self.authoring_tools.brush_shape
        };
        shaped_brush_outline_with_position_tolerance(
            &points,
            &pressure,
            self.authoring_tools.brush_size,
            shape,
            pos_tol,
        )
    }
}
