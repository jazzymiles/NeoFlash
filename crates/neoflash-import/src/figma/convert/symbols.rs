//! Component, symbol, layer, and vector/text leaf lowering for Figma import.

use super::*;

impl<'a, 'b> FigmaBuildCtx<'a, 'b> {
    pub(super) fn ensure_component_symbol(&mut self, comp_id: &str) -> Option<BuiltSymbolInfo> {
        if let Some(existing) = self.component_symbols.get(comp_id) {
            return Some(existing.clone());
        }
        if self.building_components.contains(comp_id) {
            return None;
        }
        if self.project.symbols.len() >= MAX_PROJECT_SYMBOLS {
            self.page_truncated = true;
            if !self.warned_symbol_budget {
                self.warned_symbol_budget = true;
                self.report.warning(
                    "figma-symbol-budget-exceeded",
                    comp_id.to_owned(),
                    format!("Compacted remaining Figma symbols after reaching {MAX_PROJECT_SYMBOLS} symbols."),
                );
            }
            return None;
        }
        let comp_node = *self.master_nodes.get(comp_id)?;
        self.building_components.insert(comp_id.to_owned());

        let sym_id = new_id("figsym");
        let (layers, expanded_nodes, graph_depth) =
            self.build_symbol_layers_with_optional_bg(comp_node, MAX_EXPANDED_SCENE_NODES / 2, 1);
        self.building_components.remove(comp_id);

        self.project.symbols.push(Symbol {
            id: sym_id.clone(),
            name: sanitize_symbol_name(&comp_node.name),
            folder: "Figma Components".into(),
            kind: SymbolKind::MovieClip,
            timeline: Timeline {
                frame_count: 1,
                layers,
                scripts: Vec::new(),
                guides: Vec::new(),
            },
            class_name: None,
            linkage_id: None,
        });
        self.report.statistics.symbols = self.project.symbols.len();

        let info = BuiltSymbolInfo {
            symbol_id: sym_id,
            width: comp_node.width,
            height: comp_node.height,
            expanded_nodes,
            graph_depth,
        };
        self.component_symbols
            .insert(comp_id.to_owned(), info.clone());
        Some(info)
    }

    pub(super) fn resolve_instance_symbol(
        &mut self,
        comp_id: &str,
        inst_node: &FigmaNode,
        location: &str,
    ) -> Option<BuiltSymbolInfo> {
        let master_ref = *self.master_nodes.get(comp_id)?;
        let resizes_layout_master = inst_node.instance_text_layouts.is_empty()
            && inst_node.auto_layout.has_explicit_size
            && master_uses_layout_or_constraints(master_ref)
            && ((inst_node.width - master_ref.width).abs() > 0.25
                || (inst_node.height - master_ref.height).abs() > 0.25);
        if inst_node.symbol_overrides.is_empty()
            && inst_node.instance_text_layouts.is_empty()
            && !resizes_layout_master
        {
            return self.ensure_component_symbol(comp_id);
        }
        let sig = hash_instance_overrides(comp_id, inst_node, resizes_layout_master);
        if let Some(cached) = self.variant_cache.get(&sig) {
            return Some(cached.clone());
        }
        if self.variant_cache.len() >= MAX_VARIANT_SYMBOLS
            || self.project.symbols.len() >= MAX_PROJECT_SYMBOLS.saturating_sub(400)
            || self.authored_elements >= MAX_AUTHORED_ELEMENTS.saturating_sub(6_000)
            || self.building_components.contains(comp_id)
        {
            if !self.warned_override_budget {
                self.warned_override_budget = true;
                self.report.warning(
                    "figma-instance-override-approximated",
                    location.to_owned(),
                    "Additional component instance overrides reused master symbols to stay within project symbol/element limits.",
                );
            }
            return self.ensure_component_symbol(comp_id);
        }

        let mut specialized = master_ref.clone();
        let had_text_layouts = !inst_node.instance_text_layouts.is_empty();
        let mut any_applied = apply_instance_text_layouts(&mut specialized, inst_node);
        let mut needs_layout_reflow = false;
        for ov in &inst_node.symbol_overrides {
            if apply_override_at_path(&mut specialized, &ov.guid_path, ov, !had_text_layouts) {
                any_applied = true;
                if !had_text_layouts
                    && (ov.characters.is_some()
                        || ov.font_size.is_some()
                        || ov.text_auto_resize.is_some()
                        || ov.visible.is_some()
                        || ov.overridden_symbol_id.is_some())
                {
                    needs_layout_reflow = true;
                }
            }
        }
        if resizes_layout_master {
            self.reflow_ctx.visiting_masters.insert(comp_id.to_owned());
            resize_container_to_dimensions(
                &mut specialized,
                inst_node.width,
                inst_node.height,
                &self.master_nodes,
                &mut self.reflow_ctx,
                0,
            );
            self.reflow_ctx.visiting_masters.remove(comp_id);
            any_applied = true;
            needs_layout_reflow = true;
        }
        if !any_applied {
            return self.ensure_component_symbol(comp_id);
        }
        if needs_layout_reflow {
            self.reflow_ctx.visiting_masters.insert(comp_id.to_owned());
            let _ = reflow_figma_node_inner(
                &mut specialized,
                &self.master_nodes,
                &mut self.reflow_ctx,
                false,
                0,
            );
            self.reflow_ctx.visiting_masters.remove(comp_id);
            apply_reverse_z_order_recursive(&mut specialized, 0);
        }

        self.building_components.insert(comp_id.to_owned());
        let sym_id = new_id("figvar");
        let (layers, expanded_nodes, graph_depth) = self.build_symbol_layers_with_optional_bg(
            &specialized,
            MAX_EXPANDED_SCENE_NODES / 2,
            1,
        );
        self.building_components.remove(comp_id);

        self.project.symbols.push(Symbol {
            id: sym_id.clone(),
            name: sanitize_symbol_name(&format!("{} Variant", specialized.name)),
            folder: "Figma Components".into(),
            kind: SymbolKind::MovieClip,
            timeline: Timeline {
                frame_count: 1,
                layers,
                scripts: Vec::new(),
                guides: Vec::new(),
            },
            class_name: None,
            linkage_id: None,
        });
        self.report.statistics.symbols = self.project.symbols.len();

        let info = BuiltSymbolInfo {
            symbol_id: sym_id,
            width: specialized.width,
            height: specialized.height,
            expanded_nodes,
            graph_depth,
        };
        self.variant_cache.insert(sig, info.clone());
        Some(info)
    }

    pub(super) fn build_symbol_layers_with_optional_bg(
        &mut self,
        container: &FigmaNode,
        expanded_budget: usize,
        depth: usize,
    ) -> (Vec<Layer>, usize, usize) {
        let mut layers = Vec::new();
        let mut expanded_used = 1usize;
        let has_children = !container.children.is_empty();
        let has_border = !container.strokes.is_empty()
            && (container.stroke_weight > 0.0 || container.border_weights.is_some());

        if (!container.fills.is_empty() || (!has_children && has_border))
            && container.width > 0.0
            && container.height > 0.0
            && self.authored_elements < MAX_AUTHORED_ELEMENTS
        {
            let mut bg_node = container.clone();
            if has_children && has_border {
                // Separate foreground Frame/Component borders onto a top "Border" layer above clipped children.
                bg_node.strokes.clear();
                bg_node.stroke_weight = 0.0;
                bg_node.border_weights = None;
                bg_node.stroke_paths.clear();
                bg_node.stroke_paths_are_outlines = false;
            }
            let mut bg_bfs = Vec::new();
            let mut bg_vfs = Vec::new();
            let mut bg_els = self.shape_elements(
                &bg_node,
                Transform::default(),
                BlendMode::Normal,
                &[],
                &format!("{} / Background", container.name),
                expanded_budget.saturating_sub(expanded_used),
                &mut bg_bfs,
                &mut bg_vfs,
            );
            // The placed instance owns visibility, including instances of hidden masters.
            for element in &mut bg_els {
                element.visible = true;
            }
            if !bg_els.is_empty() {
                expanded_used = expanded_used.saturating_add(bg_els.len());
                layers.push(Layer {
                    id: new_id("layer"),
                    name: "Background".into(),
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: bg_els,
                        bitmap_fills: bg_bfs,
                        vector_effects: bg_vfs,
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties::default(),
                });
                self.report.statistics.layers += 1;
                self.report.statistics.keyframes += 1;
            }
        }

        let rem_budget = expanded_budget.saturating_sub(expanded_used);
        let (child_layers, child_exp, max_dep) = self.build_layers_for_children(
            &container.children,
            0.0,
            0.0,
            if container.clips_content {
                Some((
                    container.width.max(1.0),
                    container.height.max(1.0),
                    container.corner_radii,
                ))
            } else {
                None
            },
            &container.name,
            rem_budget,
            depth + 1,
        );
        expanded_used = expanded_used.saturating_add(child_exp);
        layers.extend(child_layers);

        if has_children
            && has_border
            && container.width > 0.0
            && container.height > 0.0
            && self.authored_elements < MAX_AUTHORED_ELEMENTS
        {
            let mut border_node = container.clone();
            border_node.fills.clear();
            border_node.effects.clear();
            let mut border_bfs = Vec::new();
            let mut border_vfs = Vec::new();
            let mut border_els = self.shape_elements(
                &border_node,
                Transform::default(),
                BlendMode::Normal,
                &[],
                &format!("{} / Border", container.name),
                expanded_budget.saturating_sub(expanded_used),
                &mut border_bfs,
                &mut border_vfs,
            );
            for element in &mut border_els {
                element.visible = true;
            }
            if !border_els.is_empty() {
                expanded_used = expanded_used.saturating_add(border_els.len());
                layers.push(Layer {
                    id: new_id("layer"),
                    name: "Border".into(),
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: border_els,
                        bitmap_fills: border_bfs,
                        vector_effects: border_vfs,
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties::default(),
                });
                self.report.statistics.layers += 1;
                self.report.statistics.keyframes += 1;
            }
        }

        if layers.is_empty() {
            layers.push(Layer {
                id: new_id("layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            });
        }
        (layers, expanded_used, max_dep)
    }

    pub(super) fn build_symbol_with_optional_bg(
        &mut self,
        container: &FigmaNode,
        folder: &str,
        expanded_budget: usize,
        depth: usize,
    ) -> Option<BuiltSymbolInfo> {
        if self.project.symbols.len() >= MAX_PROJECT_SYMBOLS {
            self.page_truncated = true;
            if !self.warned_symbol_budget {
                self.warned_symbol_budget = true;
                self.report.warning(
                    "figma-symbol-budget-exceeded",
                    container.name.clone(),
                    format!("Compacted remaining Figma containers after reaching {MAX_PROJECT_SYMBOLS} symbols."),
                );
            }
            return None;
        }
        let sym_id = new_id("figsym");
        let (layers, expanded_nodes, graph_depth) =
            self.build_symbol_layers_with_optional_bg(container, expanded_budget, depth);
        self.project.symbols.push(Symbol {
            id: sym_id.clone(),
            name: sanitize_symbol_name(&container.name),
            folder: folder.to_owned(),
            kind: SymbolKind::MovieClip,
            timeline: Timeline {
                frame_count: 1,
                layers,
                scripts: Vec::new(),
                guides: Vec::new(),
            },
            class_name: None,
            linkage_id: None,
        });
        self.report.statistics.symbols = self.project.symbols.len();
        Some(BuiltSymbolInfo {
            symbol_id: sym_id,
            width: container.width,
            height: container.height,
            expanded_nodes,
            graph_depth,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn convert_leaf_to_elements(
        &mut self,
        node: &FigmaNode,
        offset_x: f64,
        offset_y: f64,
        location: &str,
        expanded_budget: usize,
        depth: usize,
        bitmap_fills: &mut Vec<AuthoredBitmapFill>,
        vector_effects: &mut Vec<ElementVectorEffects>,
    ) -> (Vec<Element>, usize, usize) {
        if depth > MAX_SYMBOL_GRAPH_DEPTH
            || expanded_budget == 0
            || self.authored_elements >= MAX_AUTHORED_ELEMENTS
        {
            self.page_truncated |=
                expanded_budget == 0 || self.authored_elements >= MAX_AUTHORED_ELEMENTS;
            return (Vec::new(), 0, 1);
        }
        let blend_mode = self.map_blend_mode(&node.blend_mode, location);
        let filters = self.map_effects(&node.effects, location);
        let base_tf = self.node_transform(node, offset_x, offset_y);

        // 1. Instance of a registered Figma Component / Symbol (with optional override variant)
        if node.node_type == "INSTANCE"
            && let Some(cid) = &node.component_id
            && let Some(comp_info) = self.resolve_instance_symbol(cid, node, location)
            && depth + comp_info.graph_depth <= MAX_SYMBOL_GRAPH_DEPTH
        {
            if comp_info.expanded_nodes > expanded_budget {
                self.page_truncated = true;
                if !self.warned_expanded_budget {
                    self.warned_expanded_budget = true;
                    self.report.warning(
                        "figma-expanded-node-budget-exceeded",
                        location.to_owned(),
                        format!("Compacted deeply repeated Figma instances after reaching {MAX_EXPANDED_SCENE_NODES} expanded nodes."),
                    );
                }
                return (Vec::new(), 0, 1);
            }
            let mut inst_tf = base_tf;
            if comp_info.width > 1e-3
                && comp_info.height > 1e-3
                && node.width > 1e-3
                && node.height > 1e-3
                && ((node.width - comp_info.width).abs() > 0.25
                    || (node.height - comp_info.height).abs() > 0.25)
            {
                inst_tf.scale_x =
                    (inst_tf.scale_x * (node.width / comp_info.width)).clamp(-1000.0, 1000.0);
                inst_tf.scale_y =
                    (inst_tf.scale_y * (node.height / comp_info.height)).clamp(-1000.0, 1000.0);
            }
            let el = Element {
                id: new_id("el"),
                name: sanitize_instance_name(&node.name),
                transform: inst_tf,
                kind: ElementKind::Instance {
                    symbol_id: comp_info.symbol_id,
                    playback: InstancePlayback::Independent,
                },
                visible: node.visible,
                cache_as_bitmap: !filters.is_empty(),
                blend_mode,
                filters,
                ..Element::default()
            };
            self.authored_elements += 1;
            self.report.statistics.elements += 1;
            return (
                vec![el],
                comp_info.expanded_nodes,
                1 + comp_info.graph_depth,
            );
        }

        // 1b. Master `COMPONENT` / `SYMBOL` placed directly on a design-system sheet frame
        if matches!(node.node_type.as_str(), "COMPONENT" | "SYMBOL")
            && !node.is_state_group
            && self.master_nodes.contains_key(&node.id)
            && let Some(comp_info) = self.ensure_component_symbol(&node.id)
            && depth + comp_info.graph_depth <= MAX_SYMBOL_GRAPH_DEPTH
        {
            if comp_info.expanded_nodes > expanded_budget {
                self.page_truncated = true;
                return (Vec::new(), 0, 1);
            }
            let el = Element {
                id: new_id("el"),
                name: sanitize_instance_name(&node.name),
                transform: base_tf,
                kind: ElementKind::Instance {
                    symbol_id: comp_info.symbol_id,
                    playback: InstancePlayback::Independent,
                },
                visible: node.visible,
                cache_as_bitmap: !filters.is_empty(),
                blend_mode,
                filters,
                ..Element::default()
            };
            self.authored_elements += 1;
            self.report.statistics.elements += 1;
            return (
                vec![el],
                comp_info.expanded_nodes,
                1 + comp_info.graph_depth,
            );
        }

        // On frames and other containers, fill geometry describes the background. Boolean
        // operations instead use their computed outline in place of the operand children.
        let container = matches!(
            node.node_type.as_str(),
            "FRAME" | "GROUP" | "SECTION" | "COMPONENT_SET" | "COMPONENT" | "SYMBOL" | "INSTANCE"
        );
        if !node.children.is_empty()
            && (container || node.fill_paths.is_empty())
            && node.text.is_none()
        {
            let Some(sym_info) =
                self.build_symbol_with_optional_bg(node, "Figma Layers", expanded_budget, depth)
            else {
                return (Vec::new(), 0, 1);
            };
            if depth + sym_info.graph_depth > MAX_SYMBOL_GRAPH_DEPTH {
                return (Vec::new(), 0, 1);
            }
            let el = Element {
                id: new_id("el"),
                name: sanitize_instance_name(&node.name),
                transform: base_tf,
                kind: ElementKind::Instance {
                    symbol_id: sym_info.symbol_id,
                    playback: InstancePlayback::Independent,
                },
                visible: node.visible,
                cache_as_bitmap: !filters.is_empty(),
                blend_mode,
                filters,
                ..Element::default()
            };
            self.authored_elements += 1;
            self.report.statistics.elements += 1;
            return (vec![el], sym_info.expanded_nodes, 1 + sym_info.graph_depth);
        }

        // 3. Editable Text (`TEXT`)
        if let Some(td) = &node.text {
            let text_color = node
                .fills
                .iter()
                .find_map(|p| match p {
                    FigmaPaint::Solid { color } => Some(*color),
                    FigmaPaint::Gradient { stops, .. } => stops.first().map(|s| s.color),
                    _ => None,
                })
                .unwrap_or([255, 255, 255, 255]);
            let text_rgb = (u32::from(text_color[0]) << 16)
                | (u32::from(text_color[1]) << 8)
                | u32::from(text_color[2]);
            let mut text_tf = base_tf;
            text_tf.alpha = (text_tf.alpha * (f64::from(text_color[3]) / 255.0)).clamp(0.0, 1.0);

            let safe_font = sanitize_font_family(&td.font_family);
            let font_size = td.font_size.clamp(1.0, 1024.0);
            // NeoFlash measures line advances as 1.2 em plus leading; Figma stores the entire advance.
            let min_leading = -(font_size * 0.9);
            let leading = td
                .line_height
                .map(|lh| (lh - font_size * 1.2).clamp(min_leading, 500.0))
                .unwrap_or(2.0);

            let base_fmt = TextFormat {
                font: safe_font,
                size: font_size,
                color: text_rgb,
                bold: td.bold,
                italic: td.italic,
                underline: td.underline,
                align: td.align,
                letter_spacing: td.letter_spacing.clamp(-60.0, 60.0),
                leading,
                ..TextFormat::default()
            };

            let normalized_chars = neoflash_core::normalize_text(&td.characters);
            let mut final_fmt = base_fmt.clone();
            if td.justify {
                final_fmt.set_align_mode(Some("justify".into()));
            }
            let auto_size = matches!(td.auto_resize.as_str(), "HEIGHT" | "WIDTH_AND_HEIGHT");
            {
                // Figma text starts at its frame's edges; the default Flash field has a 2px gutter.
                let mut opts = AuthoredTextFieldOptions {
                    padding_left: 0.0,
                    padding_right: 0.0,
                    padding_top: 0.0,
                    padding_bottom: 0.0,
                    auto_size: if auto_size { "left" } else { "none" }.to_owned(),
                    vertical_align: td.align_v.clone(),
                    strikethrough: td.strikethrough,
                    ..AuthoredTextFieldOptions::default()
                };
                if !td.style_runs.is_empty() {
                    let total_u16 = normalized_chars.encode_utf16().count() as u32;
                    let mut sorted_runs = td.style_runs.clone();
                    sorted_runs.sort_by_key(|sr| (sr.start_utf16, sr.end_utf16));
                    let mut runs = Vec::new();
                    let mut cursor = 0u32;
                    let mut covered_strikethrough = 0u32;
                    for sr in &sorted_runs {
                        let s = sr.start_utf16.min(total_u16).max(cursor);
                        let e = sr.end_utf16.min(total_u16);
                        if e <= s {
                            continue;
                        }
                        if s > cursor {
                            runs.push(TextFormatRun {
                                start: cursor,
                                end: s,
                                format: base_fmt.clone(),
                            });
                        }
                        if sr.style.strikethrough == Some(true) {
                            covered_strikethrough = covered_strikethrough.saturating_add(e - s);
                        }
                        let mut rf = base_fmt.clone();
                        if let Some(fam) = &sr.style.font_family {
                            rf.font = sanitize_font_family(fam);
                        }
                        if let Some(fs) = sr.style.font_size {
                            rf.size = fs.clamp(1.0, 1024.0);
                            let min_l = -(rf.size * 0.9);
                            rf.leading = rf.leading.clamp(min_l, 500.0);
                        }
                        if let Some(b) = sr.style.bold {
                            rf.bold = b;
                        }
                        if let Some(it) = sr.style.italic {
                            rf.italic = it;
                        }
                        if let Some(u) = sr.style.underline {
                            rf.underline = u;
                        }
                        if let Some(c) = sr.style.fill_color {
                            rf.color =
                                (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
                        }
                        if let Some(ls) = sr.style.letter_spacing {
                            rf.letter_spacing = ls.clamp(-60.0, 60.0);
                        }
                        if let Some(lh) = sr.style.line_height {
                            let min_l = -(rf.size * 0.9);
                            rf.leading = (lh - rf.size * 1.2).clamp(min_l, 500.0);
                        }
                        runs.push(TextFormatRun {
                            start: s,
                            end: e,
                            format: rf,
                        });
                        cursor = e;
                    }
                    if cursor < total_u16 {
                        runs.push(TextFormatRun {
                            start: cursor,
                            end: total_u16,
                            format: base_fmt,
                        });
                    }
                    if total_u16 > 0 && covered_strikethrough == total_u16 {
                        opts.strikethrough = true;
                    }
                    opts.format_runs = runs;
                }
                final_fmt.set_field_options(Some(opts));
            }

            let word_wrap = td.auto_resize != "WIDTH_AND_HEIGHT";
            let multiline =
                normalized_chars.contains('\n') || (word_wrap && node.height > font_size * 1.6);
            let el = Element {
                id: new_id("el"),
                name: sanitize_element_name(&node.name),
                transform: text_tf,
                kind: ElementKind::TextBox {
                    text: normalized_chars,
                    width: node.width.max(16.0),
                    height: node.height.max(font_size * 1.25).max(16.0),
                    format: final_fmt,
                    word_wrap,
                    multiline,
                },
                visible: node.visible,
                cache_as_bitmap: !filters.is_empty(),
                blend_mode,
                filters,
                ..Element::default()
            };
            self.authored_elements += 1;
            self.report.statistics.elements += 1;
            return (vec![el], 1, 1);
        }

        let elements = self.shape_elements(
            node,
            base_tf,
            blend_mode,
            &filters,
            location,
            expanded_budget,
            bitmap_fills,
            vector_effects,
        );
        let count = elements.len();
        (elements, count, 1)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn shape_elements(
        &mut self,
        node: &FigmaNode,
        base_tf: Transform,
        blend_mode: BlendMode,
        filters: &[FilterSpec],
        location: &str,
        expanded_budget: usize,
        bitmap_fills: &mut Vec<AuthoredBitmapFill>,
        vector_effects: &mut Vec<ElementVectorEffects>,
    ) -> Vec<Element> {
        #[derive(Clone)]
        enum ResolvedFigmaStroke {
            Standard {
                solid: Color,
                grad: Option<GradientPaint>,
            },
            Mesh {
                solid: Color,
                kind: FigmaGradientKind,
                stops: Vec<GradientStop>,
                uv_transform: Option<[f64; 6]>,
            },
        }

        let mut out = Vec::new();
        let (fallback_cmds, prim_opt) = self.fallback_shape_commands(node);
        let indep_borders = has_unequal_border_weights(node);
        let mut resolved_strokes: Vec<ResolvedFigmaStroke> = Vec::new();
        for sp in &node.strokes {
            match sp {
                FigmaPaint::Solid { color } => {
                    resolved_strokes.push(ResolvedFigmaStroke::Standard {
                        solid: *color,
                        grad: None,
                    })
                }
                FigmaPaint::Gradient {
                    kind,
                    stops,
                    uv_transform,
                } => {
                    let fallback_c = stops.first().map(|s| s.color).unwrap_or([0, 0, 0, 255]);
                    match kind {
                        FigmaGradientKind::Linear | FigmaGradientKind::Radial => {
                            let gkind = if *kind == FigmaGradientKind::Radial {
                                GradientKind::Radial
                            } else {
                                GradientKind::Linear
                            };
                            let grad = build_figma_gradient_paint(
                                gkind,
                                stops,
                                *uv_transform,
                                node.width,
                                node.height,
                            );
                            resolved_strokes.push(ResolvedFigmaStroke::Standard {
                                solid: fallback_c,
                                grad,
                            });
                        }
                        FigmaGradientKind::Angular | FigmaGradientKind::Diamond => {
                            resolved_strokes.push(ResolvedFigmaStroke::Mesh {
                                solid: fallback_c,
                                kind: *kind,
                                stops: stops.clone(),
                                uv_transform: *uv_transform,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        let stroke_w = if resolved_strokes.is_empty() || indep_borders {
            0.0
        } else {
            node.stroke_weight.clamp(0.0, 256.0)
        };
        let valid_stroke_paths: Vec<(Vec<PathCommand>, FillRule)> = node
            .stroke_paths
            .iter()
            .filter(|(c, _)| validate_path_commands(c).is_ok())
            .cloned()
            .collect();
        let any_mesh_stroke = resolved_strokes
            .iter()
            .any(|s| matches!(s, ResolvedFigmaStroke::Mesh { .. }));
        let use_expanded_stroke_outlines = !indep_borders
            && stroke_w > 0.0
            && node.stroke_paths_are_outlines
            && !valid_stroke_paths.is_empty();
        // Mesh-painted strokes cannot be stored inline on `ElementKind::Path::stroke`; emit them as
        // dedicated expanded outline `Path` elements carrying `ElementVectorEffects.vector_mesh`!
        let defer_all_strokes_to_trailing = !node.fills.is_empty()
            && stroke_w > 0.0
            && (use_expanded_stroke_outlines || any_mesh_stroke);
        let (stroke_solid, stroke_grad) = if defer_all_strokes_to_trailing {
            ([0, 0, 0, 0], None)
        } else {
            match resolved_strokes.first() {
                Some(ResolvedFigmaStroke::Standard { solid, grad }) => (*solid, grad.clone()),
                _ => ([0, 0, 0, 0], None),
            }
        };
        let inline_stroke_w = if defer_all_strokes_to_trailing {
            0.0
        } else {
            stroke_w
        };

        let paths_to_fill: Vec<(Vec<PathCommand>, FillRule)> = if !node.fill_paths.is_empty() {
            node.fill_paths
                .iter()
                .filter(|(c, _)| validate_path_commands(c).is_ok())
                .cloned()
                .collect()
        } else if validate_path_commands(&fallback_cmds).is_ok() {
            vec![(fallback_cmds.clone(), FillRule::NonZero)]
        } else {
            Vec::new()
        };

        let is_rect_node = node.is_rectangular();

        if node.fills.is_empty() && !use_expanded_stroke_outlines && stroke_w > 0.0 {
            let centerline_cmds: Vec<Vec<PathCommand>> = if !valid_stroke_paths.is_empty() {
                valid_stroke_paths.iter().map(|(c, _)| c.clone()).collect()
            } else if validate_path_commands(&fallback_cmds).is_ok() {
                vec![fallback_cmds.clone()]
            } else {
                Vec::new()
            };
            let total_stroke_els = resolved_strokes.len() * centerline_cmds.len();
            let mut emitted_stroke_els = 0usize;
            for rstroke in &resolved_strokes {
                for scmds in &centerline_cmds {
                    if self.authored_elements >= MAX_AUTHORED_ELEMENTS
                        || out.len() >= expanded_budget
                    {
                        self.page_truncated = true;
                        break;
                    }
                    emitted_stroke_els += 1;
                    let is_last = emitted_stroke_els == total_stroke_els;
                    let el_id = new_id("el");
                    let kind = match rstroke {
                        ResolvedFigmaStroke::Standard { solid, grad } => {
                            if grad.is_some() {
                                ElementKind::PaintedPath {
                                    commands: scmds.clone(),
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: *solid,
                                    fill_gradient: None,
                                    stroke_gradient: grad.clone(),
                                    stroke_width: stroke_w,
                                }
                            } else {
                                ElementKind::Path {
                                    commands: scmds.clone(),
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: *solid,
                                    stroke_width: stroke_w,
                                }
                            }
                        }
                        ResolvedFigmaStroke::Mesh {
                            solid,
                            kind,
                            stops,
                            uv_transform,
                        } => {
                            let expanded = expand_variable_width_stroke(
                                scmds,
                                stroke_w,
                                &StrokeWidthProfile::default(),
                            );
                            if !expanded.is_empty() && validate_path_commands(&expanded).is_ok() {
                                if let Some(mesh) = build_figma_mesh_paint(
                                    *kind,
                                    stops,
                                    *uv_transform,
                                    node.width,
                                    node.height,
                                    &expanded,
                                ) {
                                    let rep = mesh.representative_color();
                                    vector_effects.push(ElementVectorEffects {
                                        element_id: el_id.clone(),
                                        vector_mesh: Some(mesh),
                                        ..ElementVectorEffects::default()
                                    });
                                    ElementKind::Path {
                                        commands: expanded,
                                        fill_rule: FillRule::NonZero,
                                        fill: rep,
                                        stroke: [0, 0, 0, 0],
                                        stroke_width: 0.0,
                                    }
                                } else {
                                    ElementKind::Path {
                                        commands: scmds.clone(),
                                        fill_rule: FillRule::NonZero,
                                        fill: [0, 0, 0, 0],
                                        stroke: *solid,
                                        stroke_width: stroke_w,
                                    }
                                }
                            } else {
                                ElementKind::Path {
                                    commands: scmds.clone(),
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: *solid,
                                    stroke_width: stroke_w,
                                }
                            }
                        }
                    };
                    out.push(Element {
                        id: el_id,
                        name: sanitize_element_name(&node.name),
                        transform: base_tf,
                        kind,
                        visible: node.visible,
                        cache_as_bitmap: !filters.is_empty(),
                        blend_mode,
                        filters: if is_last {
                            filters.to_vec()
                        } else {
                            Vec::new()
                        },
                        ..Element::default()
                    });
                    self.authored_elements += 1;
                    self.report.statistics.elements += 1;
                }
            }
        }

        let extra_centerline_strokes = !node.fills.is_empty()
            && !use_expanded_stroke_outlines
            && stroke_w > 0.0
            && (any_mesh_stroke || resolved_strokes.len() > 1);
        let has_trailing_stroke_elements = use_expanded_stroke_outlines || extra_centerline_strokes;

        for (fi, paint) in node.fills.iter().enumerate() {
            if self.authored_elements >= MAX_AUTHORED_ELEMENTS || out.len() >= expanded_budget {
                self.page_truncated = true;
                break;
            }
            let is_last_fill = fi + 1 == node.fills.len();
            let cur_stroke = if is_last_fill {
                stroke_solid
            } else {
                [0, 0, 0, 0]
            };
            let cur_stroke_w = if is_last_fill { inline_stroke_w } else { 0.0 };
            let cur_stroke_grad = if is_last_fill {
                stroke_grad.clone()
            } else {
                None
            };
            let apply_filters_on_fill = is_last_fill && !has_trailing_stroke_elements;

            match paint {
                FigmaPaint::Image {
                    image_ref,
                    scale_mode,
                    alpha,
                    image_transform,
                    scaling_factor,
                    ..
                } => {
                    if let Some((res_id, iw, ih)) = self.lookup_image(image_ref, location) {
                        // Direct crisp `Bitmap` ONLY for non-rounded rectangular fills matching aspect ratio
                        // without explicit path or custom crop/tile/fit matrix.
                        if node.uses_bitmap_instance(iw, ih, scale_mode, *image_transform) {
                            let mut img_tf = base_tf;
                            if iw > 0 && ih > 0 && node.width > 0.0 && node.height > 0.0 {
                                img_tf.scale_x *= node.width / f64::from(iw);
                                img_tf.scale_y *= node.height / f64::from(ih);
                            }
                            img_tf.alpha = (img_tf.alpha * alpha).clamp(0.0, 1.0);
                            out.push(Element {
                                id: new_id("el"),
                                name: sanitize_element_name(&node.name),
                                transform: img_tf,
                                kind: ElementKind::Bitmap {
                                    resource_id: res_id,
                                    width: iw,
                                    height: ih,
                                    smoothing: true,
                                },
                                visible: node.visible,
                                cache_as_bitmap: !filters.is_empty(),
                                blend_mode,
                                filters: if apply_filters_on_fill && cur_stroke_w == 0.0 {
                                    filters.to_vec()
                                } else {
                                    Vec::new()
                                },
                                ..Element::default()
                            });
                            self.authored_elements += 1;
                            self.report.statistics.elements += 1;
                            if cur_stroke_w > 0.0 && self.authored_elements < MAX_AUTHORED_ELEMENTS
                            {
                                out.push(Element {
                                    id: new_id("el"),
                                    name: format!("{} Stroke", sanitize_element_name(&node.name)),
                                    transform: base_tf,
                                    kind: ElementKind::Rectangle {
                                        width: node.width.max(1.0),
                                        height: node.height.max(1.0),
                                        fill: [0, 0, 0, 0],
                                        stroke: cur_stroke,
                                        stroke_width: cur_stroke_w,
                                    },
                                    visible: node.visible,
                                    cache_as_bitmap: !filters.is_empty(),
                                    blend_mode,
                                    filters: if apply_filters_on_fill {
                                        filters.to_vec()
                                    } else {
                                        Vec::new()
                                    },
                                    ..Element::default()
                                });
                                self.authored_elements += 1;
                                self.report.statistics.elements += 1;
                            }
                        } else if let Some((cmds, rule)) = paths_to_fill.first() {
                            // Cropped / tiled / fitted / non-matching-aspect / rounded / vector shape with bitmap fill -> `Path` + `AuthoredBitmapFill`!
                            let el_id = new_id("el");
                            let mut shp_tf = base_tf;
                            shp_tf.alpha = (shp_tf.alpha * alpha).clamp(0.0, 1.0);
                            let (bf_matrix, bf_repeat) = compute_bitmap_fill_matrix(
                                iw,
                                ih,
                                node.width,
                                node.height,
                                scale_mode,
                                *image_transform,
                                *scaling_factor,
                            );
                            bitmap_fills.push(AuthoredBitmapFill {
                                element_id: el_id.clone(),
                                resource_id: res_id,
                                matrix: bf_matrix,
                                repeat: bf_repeat,
                                smoothing: true,
                            });
                            out.push(Element {
                                id: el_id,
                                name: sanitize_element_name(&node.name),
                                transform: shp_tf,
                                kind: ElementKind::Path {
                                    commands: cmds.clone(),
                                    fill_rule: *rule,
                                    fill: [255, 255, 255, 255],
                                    stroke: cur_stroke,
                                    stroke_width: cur_stroke_w,
                                },
                                visible: node.visible,
                                cache_as_bitmap: !filters.is_empty(),
                                blend_mode,
                                filters: if apply_filters_on_fill {
                                    filters.to_vec()
                                } else {
                                    Vec::new()
                                },
                                ..Element::default()
                            });
                            self.authored_elements += 1;
                            self.report.statistics.elements += 1;
                        }
                    } else if let Some((cmds, rule)) = paths_to_fill.first() {
                        out.push(Element {
                            id: new_id("el"),
                            name: sanitize_element_name(&node.name),
                            transform: base_tf,
                            kind: ElementKind::Path {
                                commands: cmds.clone(),
                                fill_rule: *rule,
                                fill: [180, 180, 190, 255],
                                stroke: cur_stroke,
                                stroke_width: cur_stroke_w,
                            },
                            visible: node.visible,
                            cache_as_bitmap: !filters.is_empty(),
                            blend_mode,
                            filters: filters.to_vec(),
                            ..Element::default()
                        });
                        self.authored_elements += 1;
                        self.report.statistics.elements += 1;
                    }
                }
                FigmaPaint::Solid { color } => {
                    if is_rect_node && node.fill_paths.is_empty() {
                        let mut tf = base_tf;
                        tf.primitive = prim_opt;
                        out.push(Element {
                            id: new_id("el"),
                            name: sanitize_element_name(&node.name),
                            transform: tf,
                            kind: if cur_stroke_grad.is_some() {
                                ElementKind::PaintedPath {
                                    commands: fallback_cmds.clone(),
                                    fill_rule: FillRule::NonZero,
                                    fill: *color,
                                    stroke: cur_stroke,
                                    fill_gradient: None,
                                    stroke_gradient: cur_stroke_grad,
                                    stroke_width: cur_stroke_w,
                                }
                            } else {
                                ElementKind::Rectangle {
                                    width: node.width.max(1.0),
                                    height: node.height.max(1.0),
                                    fill: *color,
                                    stroke: cur_stroke,
                                    stroke_width: cur_stroke_w,
                                }
                            },
                            visible: node.visible,
                            cache_as_bitmap: !filters.is_empty(),
                            blend_mode,
                            filters: if apply_filters_on_fill {
                                filters.to_vec()
                            } else {
                                Vec::new()
                            },
                            ..Element::default()
                        });
                        self.authored_elements += 1;
                        self.report.statistics.elements += 1;
                    } else if node.node_type == "ELLIPSE" && node.fill_paths.is_empty() {
                        let mut tf = base_tf;
                        tf.primitive = prim_opt;
                        out.push(Element {
                            id: new_id("el"),
                            name: sanitize_element_name(&node.name),
                            transform: tf,
                            kind: ElementKind::Ellipse {
                                width: node.width.max(1.0),
                                height: node.height.max(1.0),
                                fill: *color,
                                stroke: cur_stroke,
                                stroke_width: cur_stroke_w,
                            },
                            visible: node.visible,
                            cache_as_bitmap: !filters.is_empty(),
                            blend_mode,
                            filters: if apply_filters_on_fill {
                                filters.to_vec()
                            } else {
                                Vec::new()
                            },
                            ..Element::default()
                        });
                        self.authored_elements += 1;
                        self.report.statistics.elements += 1;
                    } else {
                        for (cmds, rule) in &paths_to_fill {
                            if self.authored_elements >= MAX_AUTHORED_ELEMENTS
                                || out.len() >= expanded_budget
                            {
                                self.page_truncated = true;
                                break;
                            }
                            out.push(Element {
                                id: new_id("el"),
                                name: sanitize_element_name(&node.name),
                                transform: base_tf,
                                kind: if cur_stroke_grad.is_some() {
                                    ElementKind::PaintedPath {
                                        commands: cmds.clone(),
                                        fill_rule: *rule,
                                        fill: *color,
                                        stroke: cur_stroke,
                                        fill_gradient: None,
                                        stroke_gradient: cur_stroke_grad.clone(),
                                        stroke_width: cur_stroke_w,
                                    }
                                } else {
                                    ElementKind::Path {
                                        commands: cmds.clone(),
                                        fill_rule: *rule,
                                        fill: *color,
                                        stroke: cur_stroke,
                                        stroke_width: cur_stroke_w,
                                    }
                                },
                                visible: node.visible,
                                cache_as_bitmap: !filters.is_empty(),
                                blend_mode,
                                filters: if apply_filters_on_fill {
                                    filters.to_vec()
                                } else {
                                    Vec::new()
                                },
                                ..Element::default()
                            });
                            self.authored_elements += 1;
                            self.report.statistics.elements += 1;
                        }
                    }
                }
                FigmaPaint::Gradient {
                    kind,
                    stops,
                    uv_transform,
                } => match kind {
                    FigmaGradientKind::Linear | FigmaGradientKind::Radial => {
                        let gkind = if *kind == FigmaGradientKind::Radial {
                            GradientKind::Radial
                        } else {
                            GradientKind::Linear
                        };
                        let grad = build_figma_gradient_paint(
                            gkind,
                            stops,
                            *uv_transform,
                            node.width,
                            node.height,
                        );
                        let fallback_c = stops.first().map(|s| s.color).unwrap_or([0, 0, 0, 255]);
                        for (cmds, rule) in &paths_to_fill {
                            if self.authored_elements >= MAX_AUTHORED_ELEMENTS
                                || out.len() >= expanded_budget
                            {
                                self.page_truncated = true;
                                break;
                            }
                            let kind = if grad.is_some() || cur_stroke_grad.is_some() {
                                ElementKind::PaintedPath {
                                    commands: cmds.clone(),
                                    fill_rule: *rule,
                                    fill: fallback_c,
                                    stroke: cur_stroke,
                                    fill_gradient: grad.clone(),
                                    stroke_gradient: cur_stroke_grad.clone(),
                                    stroke_width: cur_stroke_w,
                                }
                            } else {
                                ElementKind::Path {
                                    commands: cmds.clone(),
                                    fill_rule: *rule,
                                    fill: fallback_c,
                                    stroke: cur_stroke,
                                    stroke_width: cur_stroke_w,
                                }
                            };
                            out.push(Element {
                                id: new_id("el"),
                                name: sanitize_element_name(&node.name),
                                transform: base_tf,
                                kind,
                                visible: node.visible,
                                cache_as_bitmap: !filters.is_empty(),
                                blend_mode,
                                filters: if apply_filters_on_fill {
                                    filters.to_vec()
                                } else {
                                    Vec::new()
                                },
                                ..Element::default()
                            });
                            self.authored_elements += 1;
                            self.report.statistics.elements += 1;
                        }
                    }
                    FigmaGradientKind::Angular | FigmaGradientKind::Diamond => {
                        let fallback_c = stops.first().map(|s| s.color).unwrap_or([0, 0, 0, 255]);
                        for (cmds, rule) in &paths_to_fill {
                            if self.authored_elements >= MAX_AUTHORED_ELEMENTS
                                || out.len() >= expanded_budget
                            {
                                self.page_truncated = true;
                                break;
                            }
                            let el_id = new_id("el");
                            let fill_color = if let Some(mesh) = build_figma_mesh_paint(
                                *kind,
                                stops,
                                *uv_transform,
                                node.width,
                                node.height,
                                cmds,
                            ) {
                                let rep = mesh.representative_color();
                                vector_effects.push(ElementVectorEffects {
                                    element_id: el_id.clone(),
                                    vector_mesh: Some(mesh),
                                    ..ElementVectorEffects::default()
                                });
                                rep
                            } else {
                                fallback_c
                            };
                            let el_kind = if cur_stroke_grad.is_some() {
                                ElementKind::PaintedPath {
                                    commands: cmds.clone(),
                                    fill_rule: *rule,
                                    fill: fill_color,
                                    stroke: cur_stroke,
                                    fill_gradient: None,
                                    stroke_gradient: cur_stroke_grad.clone(),
                                    stroke_width: cur_stroke_w,
                                }
                            } else {
                                ElementKind::Path {
                                    commands: cmds.clone(),
                                    fill_rule: *rule,
                                    fill: fill_color,
                                    stroke: cur_stroke,
                                    stroke_width: cur_stroke_w,
                                }
                            };
                            out.push(Element {
                                id: el_id,
                                name: sanitize_element_name(&node.name),
                                transform: base_tf,
                                kind: el_kind,
                                visible: node.visible,
                                cache_as_bitmap: !filters.is_empty(),
                                blend_mode,
                                filters: if apply_filters_on_fill {
                                    filters.to_vec()
                                } else {
                                    Vec::new()
                                },
                                ..Element::default()
                            });
                            self.authored_elements += 1;
                            self.report.statistics.elements += 1;
                        }
                    }
                },
            }
        }

        if use_expanded_stroke_outlines {
            // `strokeGeometry` in `fig-kiwi` / `.figma.json` is already an expanded filled outline polygon:
            // emit as filled `Path` / `PaintedPath` (`stroke_width = 0.0`) across all visible `node.strokes`!
            let total_outline_els = resolved_strokes.len() * valid_stroke_paths.len();
            let mut emitted_outline_els = 0usize;
            for rstroke in &resolved_strokes {
                for (scmds, srule) in &valid_stroke_paths {
                    if self.authored_elements >= MAX_AUTHORED_ELEMENTS
                        || out.len() >= expanded_budget
                    {
                        self.page_truncated = true;
                        break;
                    }
                    emitted_outline_els += 1;
                    let is_last = emitted_outline_els == total_outline_els;
                    let el_id = new_id("el");
                    let kind = match rstroke {
                        ResolvedFigmaStroke::Standard { solid, grad } => {
                            if let Some(grad) = grad {
                                ElementKind::PaintedPath {
                                    commands: scmds.clone(),
                                    fill_rule: *srule,
                                    fill: *solid,
                                    stroke: [0, 0, 0, 0],
                                    fill_gradient: Some(grad.clone()),
                                    stroke_gradient: None,
                                    stroke_width: 0.0,
                                }
                            } else {
                                ElementKind::Path {
                                    commands: scmds.clone(),
                                    fill_rule: *srule,
                                    fill: *solid,
                                    stroke: [0, 0, 0, 0],
                                    stroke_width: 0.0,
                                }
                            }
                        }
                        ResolvedFigmaStroke::Mesh {
                            solid,
                            kind,
                            stops,
                            uv_transform,
                        } => {
                            let fill_c = if let Some(mesh) = build_figma_mesh_paint(
                                *kind,
                                stops,
                                *uv_transform,
                                node.width,
                                node.height,
                                scmds,
                            ) {
                                let rep = mesh.representative_color();
                                vector_effects.push(ElementVectorEffects {
                                    element_id: el_id.clone(),
                                    vector_mesh: Some(mesh),
                                    ..ElementVectorEffects::default()
                                });
                                rep
                            } else {
                                *solid
                            };
                            ElementKind::Path {
                                commands: scmds.clone(),
                                fill_rule: *srule,
                                fill: fill_c,
                                stroke: [0, 0, 0, 0],
                                stroke_width: 0.0,
                            }
                        }
                    };
                    out.push(Element {
                        id: el_id,
                        name: if node.fills.is_empty() {
                            sanitize_element_name(&node.name)
                        } else {
                            format!("{} Stroke", sanitize_element_name(&node.name))
                        },
                        transform: base_tf,
                        kind,
                        visible: node.visible,
                        cache_as_bitmap: !filters.is_empty(),
                        blend_mode,
                        filters: if is_last {
                            filters.to_vec()
                        } else {
                            Vec::new()
                        },
                        ..Element::default()
                    });
                    self.authored_elements += 1;
                    self.report.statistics.elements += 1;
                }
            }
        } else if extra_centerline_strokes && stroke_w > 0.0 {
            let extra_cmds: Vec<Vec<PathCommand>> = if !valid_stroke_paths.is_empty() {
                valid_stroke_paths.iter().map(|(c, _)| c.clone()).collect()
            } else if validate_path_commands(&fallback_cmds).is_ok() {
                vec![fallback_cmds.clone()]
            } else {
                Vec::new()
            };
            let trailing_slice = if defer_all_strokes_to_trailing {
                &resolved_strokes[..]
            } else {
                &resolved_strokes[1..]
            };
            let total_extra = trailing_slice.len() * extra_cmds.len();
            let mut emitted_extra = 0usize;
            for rstroke in trailing_slice {
                for scmds in &extra_cmds {
                    if self.authored_elements >= MAX_AUTHORED_ELEMENTS
                        || out.len() >= expanded_budget
                    {
                        self.page_truncated = true;
                        break;
                    }
                    emitted_extra += 1;
                    let is_last = emitted_extra == total_extra;
                    let el_id = new_id("el");
                    let kind = match rstroke {
                        ResolvedFigmaStroke::Standard { solid, grad } => {
                            if grad.is_some() {
                                ElementKind::PaintedPath {
                                    commands: scmds.clone(),
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: *solid,
                                    fill_gradient: None,
                                    stroke_gradient: grad.clone(),
                                    stroke_width: stroke_w,
                                }
                            } else {
                                ElementKind::Path {
                                    commands: scmds.clone(),
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: *solid,
                                    stroke_width: stroke_w,
                                }
                            }
                        }
                        ResolvedFigmaStroke::Mesh {
                            solid,
                            kind,
                            stops,
                            uv_transform,
                        } => {
                            let expanded = expand_variable_width_stroke(
                                scmds,
                                stroke_w,
                                &StrokeWidthProfile::default(),
                            );
                            if !expanded.is_empty() && validate_path_commands(&expanded).is_ok() {
                                if let Some(mesh) = build_figma_mesh_paint(
                                    *kind,
                                    stops,
                                    *uv_transform,
                                    node.width,
                                    node.height,
                                    &expanded,
                                ) {
                                    let rep = mesh.representative_color();
                                    vector_effects.push(ElementVectorEffects {
                                        element_id: el_id.clone(),
                                        vector_mesh: Some(mesh),
                                        ..ElementVectorEffects::default()
                                    });
                                    ElementKind::Path {
                                        commands: expanded,
                                        fill_rule: FillRule::NonZero,
                                        fill: rep,
                                        stroke: [0, 0, 0, 0],
                                        stroke_width: 0.0,
                                    }
                                } else {
                                    ElementKind::Path {
                                        commands: scmds.clone(),
                                        fill_rule: FillRule::NonZero,
                                        fill: [0, 0, 0, 0],
                                        stroke: *solid,
                                        stroke_width: stroke_w,
                                    }
                                }
                            } else {
                                ElementKind::Path {
                                    commands: scmds.clone(),
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: *solid,
                                    stroke_width: stroke_w,
                                }
                            }
                        }
                    };
                    out.push(Element {
                        id: el_id,
                        name: format!("{} Stroke", sanitize_element_name(&node.name)),
                        transform: base_tf,
                        kind,
                        visible: node.visible,
                        cache_as_bitmap: !filters.is_empty(),
                        blend_mode,
                        filters: if is_last {
                            filters.to_vec()
                        } else {
                            Vec::new()
                        },
                        ..Element::default()
                    });
                    self.authored_elements += 1;
                    self.report.statistics.elements += 1;
                }
            }
        }

        if indep_borders && self.authored_elements + 4 <= MAX_AUTHORED_ELEMENTS {
            for rstroke in &resolved_strokes {
                if self.authored_elements + 4 > MAX_AUTHORED_ELEMENTS {
                    break;
                }
                let (sc_solid, sc_grad) = match rstroke {
                    ResolvedFigmaStroke::Standard { solid, grad } => (*solid, grad.clone()),
                    ResolvedFigmaStroke::Mesh {
                        solid,
                        stops,
                        uv_transform,
                        ..
                    } => (
                        *solid,
                        build_figma_gradient_paint(
                            GradientKind::Radial,
                            stops,
                            *uv_transform,
                            node.width,
                            node.height,
                        ),
                    ),
                };
                let borders =
                    build_independent_border_elements(node, base_tf, sc_solid, sc_grad, blend_mode);
                let added = borders.len();
                self.authored_elements += added;
                self.report.statistics.elements += added;
                out.extend(borders);
            }
            if node.fills.is_empty()
                && !filters.is_empty()
                && let Some(last) = out.last_mut()
            {
                last.filters = filters.to_vec();
                last.cache_as_bitmap = true;
            }
        }

        if out.is_empty() && !filters.is_empty() && self.authored_elements < MAX_AUTHORED_ELEMENTS {
            let filter_geom = paths_to_fill
                .first()
                .map(|(c, r)| (c.clone(), *r))
                .or_else(|| {
                    validate_path_commands(&fallback_cmds)
                        .ok()
                        .map(|()| (fallback_cmds.clone(), FillRule::NonZero))
                });
            if let Some((cmds, rule)) = filter_geom {
                out.push(Element {
                    id: new_id("el"),
                    name: sanitize_element_name(&node.name),
                    transform: base_tf,
                    kind: ElementKind::Path {
                        commands: cmds,
                        fill_rule: rule,
                        fill: [0, 0, 0, 0],
                        stroke: [0, 0, 0, 0],
                        stroke_width: 0.0,
                    },
                    visible: node.visible,
                    cache_as_bitmap: true,
                    blend_mode,
                    filters: filters.to_vec(),
                    ..Element::default()
                });
                self.authored_elements += 1;
                self.report.statistics.elements += 1;
            }
        }

        out
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_layers_for_children(
        &mut self,
        children: &[FigmaNode],
        offset_x: f64,
        offset_y: f64,
        clip_bounds: Option<(f64, f64, [f64; 4])>,
        parent_loc: &str,
        expanded_budget: usize,
        depth: usize,
    ) -> (Vec<Layer>, usize, usize) {
        if depth > MAX_SYMBOL_GRAPH_DEPTH
            || expanded_budget == 0
            || self.authored_elements >= MAX_AUTHORED_ELEMENTS
        {
            self.page_truncated |= (expanded_budget == 0
                || self.authored_elements >= MAX_AUTHORED_ELEMENTS)
                && children
                    .iter()
                    .any(|child| child.visible || self.options.import_hidden_layers);
            return (Vec::new(), 0, 1);
        }
        let mut layers = Vec::new();
        let mut active_mask_layer_id: Option<String> = None;
        let mut expanded_used = 0usize;
        let mut max_depth = 1usize;

        // Optional frame clip mask (`clipsContent: true`)
        if self.options.preserve_masks
            && let Some((cw, ch, cr)) = clip_bounds
            && !children.is_empty()
            && self.authored_elements < MAX_AUTHORED_ELEMENTS
        {
            let clip_id = new_id("layer");
            let max_r = 0.5 * cw.min(ch);
            let [tl, tr, br, bl] = cr.map(|v| {
                if v.is_finite() {
                    v.clamp(0.0, max_r)
                } else {
                    0.0
                }
            });
            let nf_r = [tl, tr, bl, br];
            let mut clip_tf = Transform::default();
            if nf_r.iter().any(|&v| v > 0.0) {
                clip_tf.primitive = Some(PrimitiveOptions::Rectangle(RectangleOptions {
                    corner_radii: nf_r,
                    corners_locked: (nf_r[0] - nf_r[1]).abs() < 1e-6
                        && (nf_r[0] - nf_r[2]).abs() < 1e-6
                        && (nf_r[0] - nf_r[3]).abs() < 1e-6,
                }));
            }
            let clip_el = Element {
                id: new_id("el"),
                name: "Clip Bounds".into(),
                transform: clip_tf,
                kind: ElementKind::Rectangle {
                    width: cw,
                    height: ch,
                    fill: [0, 0, 0, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Element::default()
            };
            layers.push(Layer {
                id: clip_id.clone(),
                name: "Frame Clip".into(),
                visible: true,
                locked: true,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![clip_el],
                    ..Keyframe::default()
                }],
                properties: LayerProperties {
                    role: LayerRole::Mask,
                    mask_mode: MaskMode::Geometry,
                    ..LayerProperties::default()
                },
            });
            self.authored_elements += 1;
            expanded_used += 1;
            self.report.statistics.layers += 1;
            self.report.statistics.keyframes += 1;
            self.report.statistics.elements += 1;
            active_mask_layer_id = Some(clip_id);
        }

        if self.options.layer_mapping == FigmaLayerMapping::FlattenSingleLayer && depth <= 1 {
            let mut all_elements = Vec::new();
            let mut all_bfs = Vec::new();
            let mut all_vfs = Vec::new();
            for child in children {
                if !child.visible && !self.options.import_hidden_layers {
                    continue;
                }
                let rem = expanded_budget.saturating_sub(expanded_used);
                if rem == 0 || self.authored_elements >= MAX_AUTHORED_ELEMENTS {
                    self.page_truncated = true;
                    break;
                }
                let loc = format!("{parent_loc} / {}", child.name);
                let (els, c_exp, c_dep) = self.convert_leaf_to_elements(
                    child,
                    offset_x,
                    offset_y,
                    &loc,
                    rem,
                    depth + 1,
                    &mut all_bfs,
                    &mut all_vfs,
                );
                expanded_used = expanded_used.saturating_add(c_exp);
                max_depth = max_depth.max(c_dep);
                all_elements.extend(els);
            }
            layers.push(Layer {
                id: new_id("layer"),
                name: sanitize_layer_name(parent_loc),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: all_elements,
                    bitmap_fills: all_bfs,
                    vector_effects: all_vfs,
                    ..Keyframe::default()
                }],
                properties: LayerProperties {
                    mask: active_mask_layer_id,
                    ..LayerProperties::default()
                },
            });
            self.report.statistics.layers += 1;
            self.report.statistics.keyframes += 1;
            return (layers, expanded_used, max_depth);
        }

        for child in children {
            if !child.visible && !self.options.import_hidden_layers {
                continue;
            }
            if self.authored_elements >= MAX_AUTHORED_ELEMENTS {
                self.page_truncated = true;
                if !self.warned_element_budget {
                    self.warned_element_budget = true;
                    self.report.warning(
                        "figma-geometry-compacted",
                        parent_loc.to_owned(),
                        format!("Compacted remaining Figma elements after reaching {MAX_AUTHORED_ELEMENTS} authored elements."),
                    );
                }
                break;
            }
            let rem_budget = expanded_budget.saturating_sub(expanded_used);
            if rem_budget == 0 {
                self.page_truncated = true;
                if !self.warned_expanded_budget {
                    self.warned_expanded_budget = true;
                    self.report.warning(
                        "figma-expanded-node-budget-exceeded",
                        parent_loc.to_owned(),
                        format!("Compacted remaining Figma nodes after reaching {MAX_EXPANDED_SCENE_NODES} expanded scene nodes."),
                    );
                }
                break;
            }
            let loc = format!("{parent_loc} / {}", child.name);

            // A plain, translated frame of leaves needs only a named timeline folder.
            // Each child stays independently editable and retains its own mask, lock and order.
            // A frame with clipping, paint, compositing or a non-translation matrix needs a symbol.
            let shallow_group =
                matches!(child.node_type.as_str(), "GROUP" | "SECTION") && depth <= 3;
            let leaf_frame = child.node_type == "FRAME"
                && child
                    .children
                    .iter()
                    .all(|node| node.children.is_empty() && !node.is_mask);
            let translation = child.relative_transform.map_or_else(
                || (child.rotation_deg == 0.0).then_some([child.x, child.y]),
                |[a, b, c, d, tx, ty]| ([a, b, c, d] == [1., 0., 0., 1.]).then_some([tx, ty]),
            );
            if (shallow_group || leaf_frame)
                && !child.is_mask
                && !child.clips_content
                && child.fills.is_empty()
                && child.strokes.is_empty()
                && child.effects.is_empty()
                && (child.opacity - 1.0).abs() < 1e-6
                && matches!(child.blend_mode.as_str(), "" | "PASS_THROUGH" | "NORMAL")
                && self.options.layer_mapping == FigmaLayerMapping::TimelineLayers
                && !child.children.is_empty()
                && child.children.len() <= 64
                && let Some([tx, ty]) = translation
            {
                let folder_id = new_id("folder");
                layers.push(Layer {
                    id: folder_id.clone(),
                    name: sanitize_layer_name(&child.name),
                    visible: child.visible,
                    locked: child.locked,
                    keyframes: Vec::new(),
                    properties: LayerProperties {
                        role: LayerRole::Folder,
                        ..LayerProperties::default()
                    },
                });
                self.report.statistics.layers += 1;

                let (group_sub_layers, g_exp, g_dep) = self.build_layers_for_children(
                    &child.children,
                    offset_x - tx,
                    offset_y - ty,
                    None,
                    &loc,
                    rem_budget,
                    depth + 1,
                );
                expanded_used = expanded_used.saturating_add(g_exp);
                max_depth = max_depth.max(g_dep);
                for mut sl in group_sub_layers {
                    if sl.properties.parent.is_none() {
                        sl.properties.parent = Some(folder_id.clone());
                    }
                    if sl.properties.mask.is_none() && sl.properties.role == LayerRole::Normal {
                        sl.properties.mask = active_mask_layer_id.clone();
                    }
                    layers.push(sl);
                }
                continue;
            }

            let mut bfs = Vec::new();
            let mut vfs = Vec::new();
            let (mut elements, c_exp, c_dep) = self.convert_leaf_to_elements(
                child,
                offset_x,
                offset_y,
                &loc,
                rem_budget,
                depth + 1,
                &mut bfs,
                &mut vfs,
            );
            expanded_used = expanded_used.saturating_add(c_exp);
            max_depth = max_depth.max(c_dep);

            if self.options.layer_mapping == FigmaLayerMapping::MovieClipSymbols
                && elements.len() == 1
                && !matches!(elements[0].kind, ElementKind::Instance { .. })
                && self.project.symbols.len() < MAX_PROJECT_SYMBOLS
            {
                let sym_id = new_id("figmc");
                let mut inner_el = elements.remove(0);
                let outer_filters = std::mem::take(&mut inner_el.filters);
                let outer_cache = !outer_filters.is_empty() || inner_el.cache_as_bitmap;
                inner_el.cache_as_bitmap = false;
                let inner_bfs = std::mem::take(&mut bfs);
                let inner_vfs = std::mem::take(&mut vfs);
                self.project.symbols.push(Symbol {
                    id: sym_id.clone(),
                    name: sanitize_symbol_name(&child.name),
                    folder: "Figma Layers".into(),
                    kind: SymbolKind::MovieClip,
                    timeline: Timeline {
                        frame_count: 1,
                        layers: vec![Layer {
                            id: new_id("layer"),
                            name: sanitize_layer_name(&child.name),
                            visible: true,
                            locked: false,
                            keyframes: vec![Keyframe {
                                frame: 0,
                                elements: vec![inner_el],
                                bitmap_fills: inner_bfs,
                                vector_effects: inner_vfs,
                                ..Keyframe::default()
                            }],
                            properties: LayerProperties::default(),
                        }],
                        scripts: Vec::new(),
                        guides: Vec::new(),
                    },
                    class_name: None,
                    linkage_id: None,
                });
                self.report.statistics.symbols = self.project.symbols.len();
                elements.push(Element {
                    id: new_id("el"),
                    name: sanitize_instance_name(&child.name),
                    transform: Transform::default(),
                    kind: ElementKind::Instance {
                        symbol_id: sym_id,
                        playback: InstancePlayback::Independent,
                    },
                    cache_as_bitmap: outer_cache,
                    filters: outer_filters,
                    ..Element::default()
                });
                max_depth = max_depth.max(2);
            }

            let lid = new_id("layer");
            let mut props = LayerProperties {
                blend_mode: self.map_blend_mode(&child.blend_mode, &loc),
                ..LayerProperties::default()
            };

            if child.is_mask && self.options.preserve_masks {
                props.role = LayerRole::Mask;
                props.mask_mode = match child.mask_type.as_str() {
                    "VECTOR" | "OUTLINE" => MaskMode::Geometry,
                    "LUMINANCE" => MaskMode::Luminance,
                    _ => MaskMode::Alpha,
                };
                // Sanitize mask elements so `authored_layers::validate_layers` ALWAYS passes:
                // - `TextBox` has no vector path -> replace with bounding rectangle (`figma-mask-text-bounds-approximated`)
                // - `Instance` may contain nested `TextBox` / `Bitmap` -> replace with bounding rectangle on `Geometry` masks
                // - `Bitmap` on a `Geometry` mask requires paint coverage -> upgrade to `MaskMode::Alpha`
                let mut had_text = false;
                let mut had_instance = false;
                let mut had_bitmap = false;
                for el in &mut elements {
                    match &el.kind {
                        ElementKind::TextBox { width, height, .. } => {
                            let w = (*width).clamp(1.0, 32_768.0);
                            let h = (*height).clamp(1.0, 32_768.0);
                            el.kind = ElementKind::Rectangle {
                                width: w,
                                height: h,
                                fill: [0, 0, 0, 255],
                                stroke: [0, 0, 0, 0],
                                stroke_width: 0.0,
                            };
                            had_text = true;
                        }
                        ElementKind::Instance { .. } => {
                            let w = child.width.clamp(1.0, 32_768.0);
                            let h = child.height.clamp(1.0, 32_768.0);
                            el.transform = self.node_transform(child, offset_x, offset_y);
                            el.kind = ElementKind::Rectangle {
                                width: w,
                                height: h,
                                fill: [0, 0, 0, 255],
                                stroke: [0, 0, 0, 0],
                                stroke_width: 0.0,
                            };
                            had_instance = true;
                        }
                        ElementKind::Bitmap { .. } => {
                            had_bitmap = true;
                        }
                        _ => {}
                    }
                }
                if elements.is_empty() {
                    elements.push(Element {
                        id: new_id("el"),
                        name: sanitize_element_name(&child.name),
                        transform: self.node_transform(child, offset_x, offset_y),
                        kind: ElementKind::Rectangle {
                            width: child.width.clamp(1.0, 32_768.0),
                            height: child.height.clamp(1.0, 32_768.0),
                            fill: [0, 0, 0, 255],
                            stroke: [0, 0, 0, 0],
                            stroke_width: 0.0,
                        },
                        ..Element::default()
                    });
                    self.authored_elements += 1;
                }
                if had_text {
                    self.report.warning(
                        "figma-mask-text-bounds-approximated",
                        loc.clone(),
                        "Figma text mask approximated as its bounding rectangle mask.",
                    );
                }
                if had_instance {
                    self.report.warning(
                        "figma-mask-instance-bounds-approximated",
                        loc.clone(),
                        "Figma component instance mask approximated as its bounding rectangle mask.",
                    );
                }
                if had_bitmap && props.mask_mode == MaskMode::Geometry {
                    props.mask_mode = MaskMode::Alpha;
                    self.report.warning(
                        "figma-mask-bitmap-alpha",
                        loc.clone(),
                        "Figma vector mask with bitmap fill upgraded to Alpha mask mode.",
                    );
                }
                active_mask_layer_id = Some(lid.clone());
            } else if let Some(mid) = &active_mask_layer_id {
                props.mask = Some(mid.clone());
            }

            layers.push(Layer {
                id: lid,
                name: sanitize_layer_name(&child.name),
                visible: child.visible,
                locked: child.locked,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements,
                    bitmap_fills: bfs,
                    vector_effects: vfs,
                    ..Keyframe::default()
                }],
                properties: props,
            });
            self.report.statistics.layers += 1;
            self.report.statistics.keyframes += 1;
        }

        (layers, expanded_used, max_depth)
    }

    pub(super) fn build_page_layers(
        &mut self,
        page: &FigmaNode,
        layout: PageLayout,
        primary: bool,
        expanded_budget: usize,
    ) -> (Vec<Layer>, usize) {
        let mut children = page
            .children
            .iter()
            .filter(|n| n.visible || self.options.import_hidden_layers);
        let artboard = children.next().filter(|n| {
            children.next().is_none()
                && matches!(
                    n.node_type.as_str(),
                    "FRAME" | "COMPONENT" | "SYMBOL" | "SECTION"
                )
                && n.visible
                && !n.locked
                && !n.is_mask
                && n.opacity == 1.0
                && matches!(n.blend_mode.as_str(), "" | "NORMAL" | "PASS_THROUGH")
                && n.effects.is_empty()
                && n.strokes.is_empty()
                && n.corner_radii == [0.0; 4]
                && matches!(
                    n.fills.as_slice(),
                    [] | [FigmaPaint::Solid {
                        color: [_, _, _, 255]
                    }]
                )
                && layout.fills_stage(
                    n,
                    (self.project.width, self.project.height),
                    self.options.resize_stage_to_artboard,
                )
        });
        let background = artboard
            .and_then(|n| match n.fills.first() {
                Some(FigmaPaint::Solid { color }) => Some(*color),
                _ => None,
            })
            .or(page.background_color);
        if primary && let Some(bg) = background {
            self.project.background = bg;
        }
        let backdrop = background.filter(|color| *color != self.project.background);
        let budget = expanded_budget.saturating_sub(usize::from(backdrop.is_some()));
        let (mut layers, mut exp, _) = if let Some(n) = artboard {
            let clip =
                n.clips_content
                    .then_some((n.width.max(1.0), n.height.max(1.0), n.corner_radii));
            self.build_layers_for_children(&n.children, 0.0, 0.0, clip, &n.name, budget, 1)
        } else {
            self.build_layers_for_children(
                &page.children,
                layout.origin[0],
                layout.origin[1],
                None,
                &page.name,
                budget,
                1,
            )
        };
        if self.options.resize_stage_to_artboard {
            layout.fit_elements(&mut layers);
        }
        // The document has a shared stage colour. A page with a different canvas colour
        // carries its own stage-sized backdrop so scene navigation and export agree.
        if let Some(color) = backdrop {
            layers.insert(
                0,
                Layer {
                    id: new_id("layer"),
                    name: "Page background".into(),
                    visible: true,
                    locked: true,
                    keyframes: vec![Keyframe {
                        elements: vec![Element {
                            id: new_id("el"),
                            name: "Page background".into(),
                            kind: ElementKind::Rectangle {
                                width: f64::from(self.project.width),
                                height: f64::from(self.project.height),
                                fill: color,
                                stroke: [0; 4],
                                stroke_width: 0.0,
                            },
                            ..Element::default()
                        }],
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties::default(),
                },
            );
            exp += 1;
            self.authored_elements += 1;
            self.report.statistics.layers += 1;
            self.report.statistics.keyframes += 1;
            self.report.statistics.elements += 1;
        }
        (layers, exp)
    }

    pub(super) fn build_single_layer_for_page(
        &mut self,
        page: &FigmaNode,
        layout: PageLayout,
        page_index: usize,
        update_stage_metrics: bool,
        expanded_budget: usize,
    ) -> (Layer, usize) {
        let raw_title = if page.name.trim().is_empty() {
            format!("Page {}", page_index + 1)
        } else {
            page.name.clone()
        };
        let layer_name = sanitize_layer_name(&raw_title);

        if update_stage_metrics && let Some(bg) = page.background_color {
            self.project.background = bg;
        }

        let visible_top: Vec<&FigmaNode> = page
            .children
            .iter()
            .filter(|n| n.visible || self.options.import_hidden_layers)
            .collect();

        let [base_x, base_y] = layout.origin;

        let mut all_elements = Vec::new();
        let mut all_bfs = Vec::new();
        let mut all_vfs = Vec::new();
        let mut expanded_used = 0usize;

        let has_canvas_root_mask =
            self.options.preserve_masks && visible_top.iter().any(|child| child.is_mask);

        if has_canvas_root_mask && self.project.symbols.len() < MAX_PROJECT_SYMBOLS {
            let (sub_layers, exp, _) = self.build_layers_for_children(
                &page.children,
                base_x,
                base_y,
                None,
                &layer_name,
                expanded_budget,
                2,
            );
            if !sub_layers.is_empty() {
                let sym_id = new_id("figpage");
                self.project.symbols.push(Symbol {
                    id: sym_id.clone(),
                    name: sanitize_symbol_name(&layer_name),
                    folder: "Figma Pages".into(),
                    kind: SymbolKind::MovieClip,
                    timeline: Timeline {
                        frame_count: 1,
                        layers: sub_layers,
                        scripts: Vec::new(),
                        guides: Vec::new(),
                    },
                    class_name: None,
                    linkage_id: None,
                });
                self.report.statistics.symbols = self.project.symbols.len();
                all_elements.push(Element {
                    id: new_id("el"),
                    name: sanitize_instance_name(&layer_name),
                    transform: Transform::default(),
                    kind: ElementKind::Instance {
                        symbol_id: sym_id,
                        playback: InstancePlayback::Independent,
                    },
                    ..Element::default()
                });
                self.authored_elements += 1;
                self.report.statistics.elements += 1;
                expanded_used = expanded_used.saturating_add(exp);
            }
        } else {
            for child in visible_top {
                if self.authored_elements >= MAX_AUTHORED_ELEMENTS {
                    self.page_truncated = true;
                    if !self.warned_element_budget {
                        self.warned_element_budget = true;
                        self.report.warning(
                            "figma-geometry-compacted",
                            layer_name.clone(),
                            format!(
                                "Compacted remaining Figma elements after reaching {MAX_AUTHORED_ELEMENTS} authored elements."
                            ),
                        );
                    }
                    break;
                }
                let rem = expanded_budget.saturating_sub(expanded_used);
                if rem == 0 {
                    self.page_truncated = true;
                    if !self.warned_expanded_budget {
                        self.warned_expanded_budget = true;
                        self.report.warning(
                            "figma-expanded-node-budget-exceeded",
                            layer_name.clone(),
                            format!(
                                "Compacted remaining Figma nodes after reaching {MAX_EXPANDED_SCENE_NODES} expanded scene nodes."
                            ),
                        );
                    }
                    break;
                }
                let loc = format!("{layer_name} / {}", child.name);
                let (els, c_exp, _) = self.convert_leaf_to_elements(
                    child,
                    base_x,
                    base_y,
                    &loc,
                    rem,
                    2,
                    &mut all_bfs,
                    &mut all_vfs,
                );
                expanded_used = expanded_used.saturating_add(c_exp);
                all_elements.extend(els);
            }
        }

        let mut layer = Layer {
            id: new_id("layer"),
            name: layer_name,
            visible: if self.options.selected_page_ids.is_some() {
                true
            } else {
                page.visible
            },
            locked: page.locked,
            keyframes: vec![Keyframe {
                frame: 0,
                elements: all_elements,
                bitmap_fills: all_bfs,
                vector_effects: all_vfs,
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        };
        if self.options.resize_stage_to_artboard {
            layout.fit_elements(std::slice::from_mut(&mut layer));
        }
        (layer, expanded_used)
    }
}
