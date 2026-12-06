//! Editor import execution & modal workflows for SWC, fonts, audio, video, PSD, SVG, PDF, Figma, and SWF.

use super::*;

impl Editor {
    pub(super) fn file_import_history_label(
        &self,
        prepared: &PreparedFileImport,
        place_on_stage: bool,
    ) -> &'static str {
        if prepared.category_count() > 1 {
            "Import files"
        } else if !prepared.swcs.is_empty() {
            "Link SWC"
        } else if !prepared.fonts.is_empty() {
            "Import font"
        } else if !prepared.audio.is_empty() {
            "Import audio"
        } else if !prepared.videos.is_empty() {
            "Import video"
        } else if prepared.palette_file_count != 0 {
            "Import colour palette"
        } else if prepared.graphics.is_keyframes() {
            "Import Image Sequence"
        } else if place_on_stage {
            "Edit"
        } else {
            "Import to Library"
        }
    }

    pub(super) fn emit_swc_import_reports(&mut self, reports: &[StagedSwcReport]) {
        if reports.is_empty() {
            return;
        }
        let mut total_symbols = 0usize;
        let mut total_sources = 0usize;
        let mut total_resources = 0usize;
        for staged in reports {
            let StagedSwcReport {
                path,
                library_name,
                report,
            } = staged;
            total_symbols += report.linked_symbols;
            total_sources += report.linked_sources;
            total_resources += report.linked_resources;
            let file_loc = crate::output_pipeline::OutputLocation::for_file(path.clone());
            self.push_output_coalesced(
                crate::output_pipeline::OutputEvent::new(
                    crate::output_pipeline::OutputSeverity::Info,
                    crate::output_pipeline::OutputSource::Import,
                    format!(
                        "Linked SWC '{library_name}': {} symbol(s), {} source(s), {} resource(s), {} definition(s).",
                        report.linked_symbols,
                        report.linked_sources,
                        report.linked_resources,
                        report.linked_definitions.len()
                    ),
                )
                .with_location(file_loc.clone()),
            );
            if !report.unresolved_dependencies.is_empty() {
                self.push_output_coalesced(
                    crate::output_pipeline::OutputEvent::new(
                        crate::output_pipeline::OutputSeverity::Warning,
                        crate::output_pipeline::OutputSource::Import,
                        format!(
                            "SWC '{library_name}' has {} unresolved external dependency(ies): {}",
                            report.unresolved_dependencies.len(),
                            report.unresolved_dependencies.join(", ")
                        ),
                    )
                    .with_location(file_loc.clone()),
                );
            }
            for conflict in &report.conflicts {
                self.push_output_coalesced(
                    crate::output_pipeline::OutputEvent::new(
                        crate::output_pipeline::OutputSeverity::Warning,
                        crate::output_pipeline::OutputSource::Import,
                        format!(
                            "SWC conflict on '{}': '{}' vs '{}' (selected '{}').",
                            conflict.definition,
                            conflict.existing_library,
                            conflict.incoming_library,
                            conflict.winner
                        ),
                    )
                    .with_location(file_loc.clone()),
                );
            }
        }
        self.show_panel(crate::workspace::PanelId::Library);
        self.message(format!(
            "Linked {} SWC library(ies) ({total_symbols} symbol(s), {total_sources} source(s), {total_resources} resource(s)).",
            reports.len()
        ));
    }

    pub(crate) fn place_graphic_resource(
        &mut self,
        resource_id: &str,
        point: Option<[f64; 2]>,
    ) -> Result<(), String> {
        self.place_library_resource(resource_id, MediaPlacementMode::Stage { point })
    }

    pub(crate) fn place_library_resource(
        &mut self,
        resource_id: &str,
        mode: MediaPlacementMode,
    ) -> Result<(), String> {
        let unit = self
            .project
            .resources
            .iter()
            .find(|unit| unit.id == resource_id)
            .ok_or("This library resource no longer exists.")?
            .clone();
        let stem = std::path::Path::new(&unit.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Media")
            .to_owned();

        if unit.is_audio() {
            self.finish_edits();
            let mut candidate = self.project.clone();
            let before_pin = candidate.clone();
            let symbol_id = self.symbol_id().to_owned();
            let is_button = candidate
                .symbol(&symbol_id)
                .is_some_and(|s| s.kind == SymbolKind::Button);
            let target_frame = match mode {
                MediaPlacementMode::Timeline(tl) => {
                    if is_button {
                        tl.frame.min(3)
                    } else {
                        tl.frame.min(999_999)
                    }
                }
                _ => {
                    if is_button {
                        self.frame.min(3)
                    } else {
                        self.frame.min(999_999)
                    }
                }
            };
            let candidate_layer = match mode {
                MediaPlacementMode::Timeline(tl) => tl.hovered_layer,
                _ => Some(self.layer),
            };
            let fps = f64::from(candidate.fps.max(1));
            let duration_sec = import_audio_duration(&unit);
            let symbol = candidate
                .symbol_mut(&symbol_id)
                .ok_or("The current symbol was removed.")?;
            let existing_layer =
                compatible_audio_layer(&symbol.timeline, candidate_layer, target_frame);
            let (layer_idx, placed_frame) = stage_audio_attachment(
                symbol,
                existing_layer,
                target_frame,
                fps,
                duration_sec,
                unit.id.clone(),
                &stem,
                false,
            );
            candidate.pin_displaced_frame_script_layers(&before_pin);
            crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
            candidate.validate().map_err(|e| e.to_string())?;
            let set_frame =
                if matches!(mode, MediaPlacementMode::Timeline(_)) || existing_layer.is_none() {
                    Some(placed_frame)
                } else {
                    None
                };
            self.transact_named("Attach sound", |editor| {
                editor.project = candidate;
                editor.layer = layer_idx;
                if let Some(f) = set_frame {
                    editor.frame = f.min(editor.symbol().timeline.frame_count.saturating_sub(1));
                }
                editor.clear_timeline_frame_selection();
            });
            self.show_frame_sound();
            self.message(format!(
                "Attached sound '{}' at frame {}.",
                unit.path,
                placed_frame + 1
            ));
            return Ok(());
        }

        if unit.is_video() {
            self.finish_edits();
            let (duration_sec, vid_w, vid_h, video_span) = self.inspect_existing_video_unit(&unit);
            let mut candidate = self.project.clone();
            let before_pin = candidate.clone();
            let symbol_id = self.symbol_id().to_owned();
            let is_button = candidate
                .symbol(&symbol_id)
                .is_some_and(|s| s.kind == SymbolKind::Button);
            let target_frame = match mode {
                MediaPlacementMode::Timeline(tl) => {
                    if is_button {
                        tl.frame.min(3)
                    } else {
                        tl.frame.min(999_999)
                    }
                }
                _ => {
                    if is_button {
                        self.frame.min(3)
                    } else {
                        self.frame.min(999_999)
                    }
                }
            };
            let candidate_layer = match mode {
                MediaPlacementMode::Timeline(tl) => tl.hovered_layer,
                _ => Some(self.layer),
            };
            let fps = f64::from(candidate.fps.max(1));
            let video_frames = ((duration_sec * fps).ceil() as u32).max(1);
            let center = mode.stage_point().unwrap_or_else(|| self.paste_center());
            let timeline = &mut candidate
                .symbol_mut(&symbol_id)
                .ok_or("The current symbol was removed.")?
                .timeline;
            let existing_layer = compatible_video_layer(timeline, candidate_layer);
            let placed_frame = if existing_layer.is_some() {
                target_frame
            } else {
                0
            };
            let layer_idx = existing_layer.unwrap_or_else(|| {
                timeline.layers.push(Layer {
                    id: new_id("layer"),
                    name: stem.clone(),
                    visible: true,
                    locked: false,
                    properties: Default::default(),
                    keyframes: Vec::new(),
                });
                timeline.layers.len() - 1
            });
            let needed_end = if is_button {
                timeline.frame_count.max(placed_frame + 1).min(4)
            } else {
                placed_frame.saturating_add(video_frames)
            };
            timeline.frame_count = timeline.frame_count.max(needed_end);
            let max_tl = timeline.frame_count;
            let layer = &mut timeline.layers[layer_idx];
            if let Some(end) = &mut layer.properties.end_frame
                && *end < needed_end.min(max_tl)
            {
                *end = needed_end.min(max_tl);
            }
            if !layer.keyframes.iter().any(|k| k.frame == placed_frame) {
                let elems = sample_layer_authored_pose_at_fps(layer, placed_frame, fps);
                layer.keyframes.push(Keyframe {
                    frame: placed_frame,
                    elements: elems,
                    ..Keyframe::default()
                });
                layer.keyframes.sort_by_key(|k| k.frame);
            }
            let layer_id = layer.id.clone();
            let key = layer
                .keyframes
                .iter_mut()
                .find(|k| k.frame == placed_frame)
                .ok_or("Could not create a video keyframe.")?;
            key.keyed_properties = None;
            key.motion_keys = None;
            key.roving = false;
            key.video = Some(video_span);
            let el_id = new_id("video");
            let file_name = std::path::Path::new(&unit.path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&stem)
                .to_owned();
            key.elements.push(Element {
                id: el_id.clone(),
                name: file_name,
                transform: Transform {
                    x: center[0] - vid_w * 0.5,
                    y: center[1] - vid_h * 0.5,
                    ..Transform::default()
                },
                kind: ElementKind::Video {
                    width: vid_w,
                    height: vid_h,
                },
                ..Element::default()
            });
            layer.normalize_motion_keys();
            candidate.pin_displaced_frame_script_layers(&before_pin);
            crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
            candidate.validate().map_err(|e| e.to_string())?;
            self.set_playing(false);
            let selection = Selection {
                symbol: symbol_id,
                targets: vec![SelectionTarget {
                    layer: layer_id,
                    element: el_id,
                }],
            };
            let set_frame =
                if matches!(mode, MediaPlacementMode::Timeline(_)) || existing_layer.is_none() {
                    Some(placed_frame)
                } else {
                    None
                };
            self.transact_named("Place video", |editor| {
                editor.project = candidate;
                editor.layer = layer_idx;
                if let Some(f) = set_frame {
                    editor.frame = f.min(editor.symbol().timeline.frame_count.saturating_sub(1));
                }
                editor.clear_timeline_frame_selection();
                editor.selection = selection;
            });
            self.message(format!(
                "Placed video '{}' at frame {}.",
                unit.path,
                placed_frame + 1
            ));
            return Ok(());
        }

        let graphic = prepare_graphic(unit, stem)?;
        let items = vec![PreparedImportGraphic::from(graphic)];
        self.place_prepared_import_graphics_with_mode(items, Vec::new(), mode)
    }

    pub(super) fn place_prepared_import_graphics_with_mode(
        &mut self,
        items: Vec<PreparedImportGraphic>,
        swatches: Vec<GlobalSwatch>,
        mode: MediaPlacementMode,
    ) -> Result<(), String> {
        let place_on_stage = mode.places_on_timeline_or_stage();
        self.finish_edits();
        let mut candidate = self.project.clone();
        let before_pin = candidate.clone();
        candidate.format_version = candidate.format_version.max(3);
        if !swatches.is_empty() {
            Self::merge_swatches_into_project(&mut candidate, &swatches);
        }
        let is_button = self.symbol().kind == SymbolKind::Button;
        let (target_frame, candidate_layer) = match mode {
            MediaPlacementMode::Timeline(tl) => (
                if is_button {
                    tl.frame.min(3)
                } else {
                    tl.frame.min(999_999)
                },
                tl.hovered_layer,
            ),
            _ => (
                if is_button {
                    self.frame.min(3)
                } else {
                    self.frame.min(999_999)
                },
                Some(self.layer),
            ),
        };
        let staged = self.stage_prepared_import_graphics_at(
            &mut candidate,
            items,
            mode.stage_point(),
            place_on_stage,
            target_frame,
            candidate_layer,
            false,
            false,
        )?;
        candidate.pin_displaced_frame_script_layers(&before_pin);
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        candidate.validate().map_err(|error| error.to_string())?;
        if staged.stops_playback {
            self.set_playing(false);
        }
        let StagedGraphicPlacement {
            layer,
            placed_frame,
            selection,
            library_selected,
            message,
            ..
        } = staged;
        let label = if place_on_stage {
            "Edit"
        } else {
            "Import to Library"
        };
        let set_frame = (matches!(mode, MediaPlacementMode::Timeline(_))
            || (place_on_stage && placed_frame != self.frame))
            .then_some(placed_frame);
        let clears_timeline_range = layer.is_some() || set_frame.is_some();
        self.transact_named(label, |editor| {
            editor.project = candidate;
            if let Some(layer) = layer {
                editor.layer = layer;
            }
            if let Some(f) = set_frame {
                editor.frame = f.min(editor.symbol().timeline.frame_count.saturating_sub(1));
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
        self.message(message);
        Ok(())
    }

    pub(super) fn stage_prepared_import_graphics(
        &self,
        candidate: &mut Project,
        items: Vec<PreparedImportGraphic>,
        point: Option<[f64; 2]>,
        place_on_stage: bool,
    ) -> Result<StagedGraphicPlacement, String> {
        let is_button = self.symbol().kind == SymbolKind::Button;
        let target_frame = if is_button {
            self.frame.min(3)
        } else {
            self.frame.min(999_999)
        };
        self.stage_prepared_import_graphics_at(
            candidate,
            items,
            point,
            place_on_stage,
            target_frame,
            Some(self.layer),
            false,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_prepared_import_graphics_at(
        &self,
        candidate: &mut Project,
        items: Vec<PreparedImportGraphic>,
        point: Option<[f64; 2]>,
        place_on_stage: bool,
        target_frame: u32,
        candidate_layer_idx: Option<usize>,
        one_layer_per_item: bool,
        rename_default_layer: bool,
    ) -> Result<StagedGraphicPlacement, String> {
        candidate.format_version = candidate.format_version.max(3);
        let folder = self.library_panel.selected_folder.clone();
        candidate.add_library_folder(&folder)?;
        let mut placed_tracks: Vec<(String, u32, Element)> = Vec::with_capacity(items.len());
        let mut notices = Vec::new();
        let mut last_symbol = None;
        let mut max_imported_frames = 1u32;
        let exact_position = point.is_some() || self.editing_in_place();
        let at = point.unwrap_or_else(|| self.paste_center());
        for (index, mut item) in items.into_iter().enumerate() {
            merge_import_graphic_resources(candidate, &mut item)?;
            for mut helper in item.helper_symbols.drain(..) {
                helper.folder = folder.clone();
                if let Some(link) = helper.linkage_id.as_deref()
                    && candidate
                        .symbols
                        .iter()
                        .any(|s| s.linkage_id.as_deref() == Some(link))
                {
                    notices.push(format!(
                        "Cleared duplicate linkage identifier '{link}' on imported symbol '{}'.",
                        helper.name
                    ));
                    helper.linkage_id = None;
                }
                if let Some(cls) = helper.class_name.as_deref()
                    && candidate
                        .symbols
                        .iter()
                        .any(|s| s.class_name.as_deref() == Some(cls))
                {
                    notices.push(format!(
                        "Cleared duplicate class binding '{cls}' on imported symbol '{}'.",
                        helper.name
                    ));
                    helper.class_name = None;
                }
                let base_name = helper.name.clone();
                let mut suffix = 2;
                while candidate
                    .symbols
                    .iter()
                    .any(|s| s.name == helper.name && s.folder == folder)
                {
                    helper.name = format!("{base_name} {suffix}");
                    suffix += 1;
                }
                candidate.symbols.push(helper);
            }
            let graphic = &mut item.graphic;
            let symbol_id = new_id("symbol");
            let mut name = graphic.name.clone();
            let mut suffix = 2;
            while candidate
                .symbols
                .iter()
                .any(|s| s.name == name && s.folder == folder)
            {
                name = format!("{} {suffix}", graphic.name);
                suffix += 1;
            }
            let width = graphic.width.max(1.0);
            let height = graphic.height.max(1.0);
            let scale = (candidate.width as f64 * 0.8 / width)
                .min(candidate.height as f64 * 0.8 / height)
                .min(1.);
            let half = [width * scale / 2., height * scale / 2.];
            let page_min = if self.edit_context_is_isolated() {
                [
                    -(candidate.width as f64) / 2.,
                    -(candidate.height as f64) / 2.,
                ]
            } else {
                [0., 0.]
            };
            let requested = [at[0] + index as f64 * 16., at[1] + index as f64 * 16.];
            let center = if exact_position {
                requested
            } else {
                [
                    requested[0].clamp(
                        page_min[0] + half[0],
                        page_min[0] + candidate.width as f64 - half[0],
                    ),
                    requested[1].clamp(
                        page_min[1] + half[1],
                        page_min[1] + candidate.height as f64 - half[1],
                    ),
                ]
            };
            let timeline = item.timeline_override.unwrap_or_else(|| Timeline {
                guides: vec![],
                frame_count: 1,
                layers: vec![Layer {
                    properties: Default::default(),
                    id: new_id("layer"),
                    name: "Artwork".into(),
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: std::mem::take(&mut graphic.elements),
                        vector_effects: std::mem::take(&mut graphic.vector_effects),
                        tween: None,
                        label: String::new(),
                        ..Default::default()
                    }],
                }],
                scripts: vec![],
            });
            let sym_frames = timeline.frame_count.max(1);
            max_imported_frames = max_imported_frames.max(sym_frames);
            if place_on_stage {
                placed_tracks.push((
                    name.clone(),
                    sym_frames,
                    Element {
                        id: new_id("object"),
                        name: name.clone(),
                        transform: Transform {
                            x: center[0] - half[0],
                            y: center[1] - half[1],
                            scale_x: scale,
                            scale_y: scale,
                            ..Default::default()
                        },
                        kind: ElementKind::Instance {
                            symbol_id: symbol_id.clone(),
                            playback: item.playback,
                        },
                        scripts: vec![],
                        accessibility: None,
                        ..Element::default()
                    },
                ));
            }
            candidate.symbols.push(Symbol {
                id: symbol_id.clone(),
                name,
                folder: folder.clone(),
                kind: item.symbol_kind,
                class_name: None,
                linkage_id: None,
                timeline,
            });
            if let Some(notice) = graphic.notice.take() {
                notices.push(notice);
            }
            last_symbol = Some(symbol_id);
        }
        if !place_on_stage {
            let suffix = if notices.is_empty() {
                String::new()
            } else {
                format!(" {}", notices.join(" "))
            };
            return Ok(StagedGraphicPlacement {
                layer: None,
                placed_frame: 0,
                selection: None,
                library_selected: last_symbol,
                message: format!("Imported symbol(s) into Library.{suffix}"),
                stops_playback: false,
            });
        }
        if one_layer_per_item && !placed_tracks.is_empty() {
            let symbol_id = self.symbol_id().to_owned();
            let is_button = candidate
                .symbol(&symbol_id)
                .is_some_and(|s| s.kind == SymbolKind::Button);
            let timeline = &mut candidate
                .symbol_mut(&symbol_id)
                .ok_or("The current symbol was removed.")?
                .timeline;
            let count = placed_tracks.len();
            let mut targets = Vec::with_capacity(count);
            let mut top_layer = 0usize;
            for (layer_name, span, element) in placed_tracks {
                let needed_end = if is_button {
                    timeline.frame_count.clamp(1, 4)
                } else {
                    span.max(1)
                };
                timeline.frame_count = timeline.frame_count.max(needed_end);
                let layer_id = new_id("layer");
                targets.push(SelectionTarget {
                    layer: layer_id.clone(),
                    element: element.id.clone(),
                });
                let keyframes = vec![Keyframe {
                    frame: 0,
                    elements: vec![element],
                    ..Keyframe::default()
                }];
                timeline.layers.push(Layer {
                    id: layer_id,
                    name: layer_name,
                    visible: true,
                    locked: false,
                    properties: Default::default(),
                    keyframes,
                });
                top_layer = timeline.layers.len() - 1;
            }
            let suffix = if notices.is_empty() {
                String::new()
            } else {
                format!(" {}", notices.join(" "))
            };
            return Ok(StagedGraphicPlacement {
                layer: Some(top_layer),
                placed_frame: 0,
                selection: Some(Selection {
                    symbol: symbol_id,
                    targets,
                }),
                library_selected: last_symbol,
                message: format!("Placed {count} graphic(s) on Timeline.{suffix}"),
                stops_playback: true,
            });
        }
        let fallback_layer_name = if placed_tracks.len() == 1 {
            placed_tracks[0].0.clone()
        } else {
            "Imported graphics".into()
        };
        let placed: Vec<Element> = placed_tracks.into_iter().map(|(_, _, el)| el).collect();
        self.stage_graphic_placements_with_span_at(
            candidate,
            placed,
            last_symbol,
            notices,
            max_imported_frames,
            target_frame,
            candidate_layer_idx,
            &fallback_layer_name,
            rename_default_layer,
        )
    }

    pub(crate) fn place_library_symbol(
        &mut self,
        ctx: &egui::Context,
        symbol: &str,
        point: Option<[f64; 2]>,
    ) -> Result<(), String> {
        self.place_library_symbol_with_mode(ctx, symbol, MediaPlacementMode::Stage { point })
    }

    pub(crate) fn place_library_symbol_with_mode(
        &mut self,
        ctx: &egui::Context,
        symbol: &str,
        mode: MediaPlacementMode,
    ) -> Result<(), String> {
        if reaches(
            &self.project,
            symbol,
            self.symbol_id(),
            &mut std::collections::HashSet::new(),
        ) {
            return Err("A symbol cannot contain itself or an ancestor.".into());
        }
        self.finish_edits();
        let source = self
            .project
            .symbol(symbol)
            .ok_or("This library symbol no longer exists.")?;
        let sym_name = source.name.clone();
        let sym_frames = source.timeline.frame_count.max(1);
        let painter = ctx.layer_painter(egui::LayerId::background());
        let bounds = evaluate_scene(&self.project, symbol, 0, false, true)
            .draws
            .iter()
            .fold(Rect::NOTHING, |rect, draw| {
                rect.union(crate::stage::world_bounds(&draw.item, &painter))
            });
        let point = mode.stage_point();
        let exact_position = point.is_some() || self.editing_in_place();
        let mut at = point.unwrap_or_else(|| self.paste_center());
        let center = if bounds.is_finite() {
            bounds.center()
        } else {
            Pos2::ZERO
        };
        let page_size = [self.project.width as f64, self.project.height as f64];
        let page_min = if self.edit_context_is_isolated() {
            [-page_size[0] / 2., -page_size[1] / 2.]
        } else {
            [0., 0.]
        };
        let half = if bounds.is_finite() {
            [bounds.width() as f64 / 2., bounds.height() as f64 / 2.]
        } else {
            [0., 0.]
        };
        if !exact_position {
            for axis in 0..2 {
                let inset = half[axis].min(page_size[axis] / 2.);
                at[axis] = at[axis].clamp(
                    page_min[axis] + inset,
                    page_min[axis] + page_size[axis] - inset,
                );
            }
        }
        let element = Element {
            id: new_id("object"),
            name: String::new(),
            transform: Transform {
                x: at[0] - center.x as f64,
                y: at[1] - center.y as f64,
                ..Default::default()
            },
            kind: ElementKind::Instance {
                symbol_id: source.id.clone(),
                playback: match source.kind {
                    SymbolKind::MovieClip => InstancePlayback::Independent,
                    SymbolKind::Graphic => InstancePlayback::Loop,
                    SymbolKind::Button => InstancePlayback::SingleFrame(0),
                },
            },
            scripts: vec![],
            accessibility: None,
            ..Element::default()
        };
        let is_button = self.symbol().kind == SymbolKind::Button;
        let (target_frame, candidate_layer, min_span) = match mode {
            MediaPlacementMode::Timeline(tl) => (
                if is_button {
                    tl.frame.min(3)
                } else {
                    tl.frame.min(999_999)
                },
                tl.hovered_layer,
                sym_frames,
            ),
            _ => (
                if is_button {
                    self.frame.min(3)
                } else {
                    self.frame.min(999_999)
                },
                Some(self.layer),
                1,
            ),
        };
        let mut candidate = self.project.clone();
        let before_pin = candidate.clone();
        let staged = self.stage_graphic_placements_with_span_at(
            &mut candidate,
            vec![element],
            Some(symbol.into()),
            vec![],
            min_span,
            target_frame,
            candidate_layer,
            &sym_name,
            false,
        )?;
        candidate.pin_displaced_frame_script_layers(&before_pin);
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        candidate.validate().map_err(|error| error.to_string())?;
        if staged.stops_playback {
            self.set_playing(false);
        }
        let StagedGraphicPlacement {
            layer,
            placed_frame,
            selection,
            library_selected,
            message,
            ..
        } = staged;
        let set_frame =
            if matches!(mode, MediaPlacementMode::Timeline(_)) || placed_frame != self.frame {
                Some(placed_frame)
            } else {
                None
            };
        let clears_timeline_range = layer.is_some() || set_frame.is_some();
        self.transact(|editor| {
            editor.project = candidate;
            if let Some(layer) = layer {
                editor.layer = layer;
            }
            if let Some(f) = set_frame {
                editor.frame = f.min(editor.symbol().timeline.frame_count.saturating_sub(1));
            }
            if clears_timeline_range {
                editor.clear_timeline_frame_selection();
            }
            if let Some(selection) = selection {
                editor.selection = selection;
            }
            editor.library_selected = library_selected;
        });
        self.message(message);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_graphic_placements_with_span_at(
        &self,
        candidate: &mut Project,
        placed: Vec<Element>,
        last_symbol: Option<String>,
        notices: Vec<String>,
        min_frame_span: u32,
        target_frame: u32,
        candidate_layer_idx: Option<usize>,
        fallback_layer_name: &str,
        rename_default_layer: bool,
    ) -> Result<StagedGraphicPlacement, String> {
        let count = placed.len();
        let symbol_id = self.symbol_id().to_owned();
        let fps = f64::from(candidate.fps.max(1));
        let symbol = candidate
            .symbol_mut(&symbol_id)
            .ok_or("The current symbol was removed.")?;
        let is_button = symbol.kind == SymbolKind::Button;
        let timeline = &mut symbol.timeline;
        // Import must remain visible even when a folder, mask, guide, hidden, locked,
        // dedicated script/Actions, or sound/video layer is selected. Add a normal top layer
        // starting at Frame 1 (`frame = 0`) without altering the existing layer.
        let existing_layer = compatible_graphic_layer(timeline, candidate_layer_idx);
        let use_current = existing_layer.is_some();
        let placed_frame = if use_current { target_frame } else { 0 };
        let target_layer = existing_layer.unwrap_or_else(|| {
            timeline.layers.push(Layer {
                id: new_id("layer"),
                name: fallback_layer_name.into(),
                visible: true,
                locked: false,
                properties: Default::default(),
                keyframes: Vec::new(),
            });
            timeline.layers.len() - 1
        });
        let needed_end = if is_button {
            timeline.frame_count.max(placed_frame + 1).min(4)
        } else {
            placed_frame.saturating_add(min_frame_span.max(1))
        };
        timeline.frame_count = timeline.frame_count.max(needed_end);
        let max_tl = timeline.frame_count;
        let layer = &mut timeline.layers[target_layer];
        if rename_default_layer && existing_layer == Some(0) && layer.name == "Layer 1" {
            layer.name = fallback_layer_name.into();
        }
        if let Some(end) = &mut layer.properties.end_frame
            && *end < needed_end.min(max_tl)
        {
            *end = needed_end.min(max_tl);
        }
        let layer_id = layer.id.clone();
        if !layer.keyframes.iter().any(|key| key.frame == placed_frame) {
            let elems = sample_layer_authored_pose_at_fps(layer, placed_frame, fps);
            layer.keyframes.push(Keyframe {
                frame: placed_frame,
                elements: elems,
                ..Keyframe::default()
            });
            layer.keyframes.sort_by_key(|key| key.frame);
        }
        let targets = placed
            .iter()
            .map(|element| SelectionTarget {
                layer: layer_id.clone(),
                element: element.id.clone(),
            })
            .collect();
        let key = layer
            .keyframes
            .iter_mut()
            .find(|k| k.frame == placed_frame)
            .ok_or("Could not create an import keyframe.")?;
        key.keyed_properties = None;
        key.motion_keys = None;
        key.roving = false;
        key.elements.extend(placed);
        layer.normalize_motion_keys();
        let selection = Selection {
            symbol: symbol_id,
            targets,
        };
        let suffix = if notices.is_empty() {
            String::new()
        } else {
            format!(" {}", notices.join(" "))
        };
        let target_note = if use_current {
            ""
        } else {
            " Created a visible layer."
        };
        Ok(StagedGraphicPlacement {
            layer: Some(target_layer),
            placed_frame,
            selection: Some(selection),
            library_selected: last_symbol,
            message: format!("Placed {count} graphic(s) on Stage.{target_note}{suffix}"),
            stops_playback: true,
        })
    }

    pub(super) fn stage_sequence_keyframes_at(
        &self,
        candidate: &mut Project,
        mut seq_item: PreparedImportGraphic,
        point: Option<[f64; 2]>,
        base_frame: u32,
        candidate_layer_idx: Option<usize>,
        rename_default_layer: bool,
    ) -> Result<StagedGraphicPlacement, String> {
        candidate.format_version = candidate.format_version.max(3);
        merge_import_graphic_resources(candidate, &mut seq_item)?;

        let seq_timeline = seq_item
            .timeline_override
            .take()
            .ok_or_else(|| "Image sequence import produced no timeline.".to_owned())?;
        let seq_layer = seq_timeline
            .layers
            .into_iter()
            .next()
            .ok_or_else(|| "Image sequence import produced no frames.".to_owned())?;
        let width = seq_item.graphic.width.max(1.0);
        let height = seq_item.graphic.height.max(1.0);
        let scale = (candidate.width as f64 * 0.8 / width)
            .min(candidate.height as f64 * 0.8 / height)
            .min(1.0);
        let half = [width * scale / 2.0, height * scale / 2.0];
        let page_min = if self.edit_context_is_isolated() {
            [
                -(candidate.width as f64) / 2.0,
                -(candidate.height as f64) / 2.0,
            ]
        } else {
            [0.0, 0.0]
        };
        let exact_position = point.is_some() || self.editing_in_place();
        let requested = point.unwrap_or_else(|| self.paste_center());
        let center = if exact_position {
            requested
        } else {
            [
                requested[0].clamp(
                    page_min[0] + half[0],
                    page_min[0] + candidate.width as f64 - half[0],
                ),
                requested[1].clamp(
                    page_min[1] + half[1],
                    page_min[1] + candidate.height as f64 - half[1],
                ),
            ]
        };
        let offset_x = center[0] - half[0];
        let offset_y = center[1] - half[1];

        let symbol_id = self.symbol_id().to_owned();
        let symbol = candidate
            .symbol_mut(&symbol_id)
            .ok_or("The current symbol was removed.")?;
        let is_button = symbol.kind == SymbolKind::Button;
        let timeline = &mut symbol.timeline;
        let existing_layer = compatible_graphic_layer(timeline, candidate_layer_idx);
        let placed_frame = if existing_layer.is_some() {
            base_frame
        } else {
            0
        };
        let target_layer = existing_layer.unwrap_or_else(|| {
            timeline.layers.push(Layer {
                id: new_id("layer"),
                name: seq_item.graphic.name.clone(),
                visible: true,
                locked: false,
                properties: Default::default(),
                keyframes: Vec::new(),
            });
            timeline.layers.len() - 1
        });
        let raw_needed_end = placed_frame.saturating_add(seq_timeline.frame_count.max(1));
        let needed_end = if is_button {
            timeline.frame_count.max(raw_needed_end.min(4)).min(4)
        } else {
            raw_needed_end
        };
        timeline.frame_count = timeline.frame_count.max(needed_end);
        let max_tl = timeline.frame_count;
        let layer = &mut timeline.layers[target_layer];
        if rename_default_layer && existing_layer == Some(0) && layer.name == "Layer 1" {
            layer.name = seq_item.graphic.name.clone();
        }
        if let Some(end) = &mut layer.properties.end_frame
            && *end < needed_end.min(max_tl)
        {
            *end = needed_end.min(max_tl);
        }
        let layer_id = layer.id.clone();
        let mut first_targets = Vec::new();
        let mut keyframe_count = 0usize;
        for (idx, mut kf) in seq_layer.keyframes.into_iter().enumerate() {
            let dest_frame = placed_frame.saturating_add(kf.frame);
            if is_button && dest_frame >= max_tl {
                continue;
            }
            keyframe_count += 1;
            kf.frame = dest_frame;
            kf.keyed_properties = None;
            kf.motion_keys = None;
            kf.roving = false;
            for el in &mut kf.elements {
                el.id = new_id("object");
                el.transform.x = offset_x + el.transform.x * scale;
                el.transform.y = offset_y + el.transform.y * scale;
                el.transform.scale_x *= scale;
                el.transform.scale_y *= scale;
                if idx == 0 {
                    first_targets.push(SelectionTarget {
                        layer: layer_id.clone(),
                        element: el.id.clone(),
                    });
                }
            }
            if let Some(existing) = layer.keyframes.iter_mut().find(|k| k.frame == dest_frame) {
                existing.keyed_properties = None;
                existing.motion_keys = None;
                existing.roving = false;
                existing.elements.extend(kf.elements);
            } else {
                layer.keyframes.push(kf);
            }
        }
        layer.normalize_motion_keys();
        let notice = seq_item.graphic.notice.take();
        let selection = Selection {
            symbol: symbol_id,
            targets: first_targets,
        };
        let suffix = notice.map(|n| format!(" {n}")).unwrap_or_default();
        Ok(StagedGraphicPlacement {
            layer: Some(target_layer),
            placed_frame,
            selection: Some(selection),
            library_selected: None,
            message: format!("Placed {keyframe_count} sequence keyframe(s) on timeline.{suffix}"),
            stops_playback: true,
        })
    }

    pub(crate) fn commit_figma_as_movie_clip_symbol(
        &mut self,
        path: &std::path::Path,
        imported: Project,
        report: &neoflash_import::ImportReport,
        point: Option<[f64; 2]>,
        place_on_stage: bool,
    ) -> Result<(), String> {
        let used = self
            .project
            .resources
            .iter()
            .try_fold(0usize, |total, r| total.checked_add(r.byte_len()))
            .ok_or_else(|| "Project resource byte count overflowed.".to_owned())?;
        let mut remaining = MAX_RESOURCE_TOTAL_BYTES.saturating_sub(used);
        let item = prepare_imported_figma_project(path, imported, report, &mut remaining)?;
        self.finish_edits();
        let mut candidate = self.project.clone();
        let before_pin = candidate.clone();
        candidate.format_version = candidate.format_version.max(3);
        let staged =
            self.stage_prepared_import_graphics(&mut candidate, vec![item], point, place_on_stage)?;
        candidate.pin_displaced_frame_script_layers(&before_pin);
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        candidate.validate().map_err(|e| e.to_string())?;
        if staged.stops_playback {
            self.set_playing(false);
        }
        let StagedGraphicPlacement {
            layer,
            placed_frame,
            selection,
            library_selected,
            message,
            ..
        } = staged;
        let label = if place_on_stage {
            "Import Figma"
        } else {
            "Import Figma to Library"
        };
        self.transact_named(label, |editor| {
            editor.project = candidate;
            if let Some(layer) = layer {
                editor.layer = layer;
                editor.clear_timeline_frame_selection();
            }
            if place_on_stage && placed_frame != editor.frame {
                editor.frame =
                    placed_frame.min(editor.symbol().timeline.frame_count.saturating_sub(1));
                editor.clear_timeline_frame_selection();
            }
            if let Some(selection) = selection {
                editor.selection = selection;
            }
            if let Some(symbol) = library_selected {
                editor.library_selected = Some(symbol);
            }
        });
        if !place_on_stage {
            self.show_panel(crate::workspace::PanelId::Library);
        }
        self.message(message);
        Ok(())
    }

    pub(crate) fn commit_figma_pages_as_separate_library_symbols(
        &mut self,
        path: &std::path::Path,
        imported: Project,
        report: &neoflash_import::ImportReport,
    ) -> Result<(), String> {
        let used = self
            .project
            .resources
            .iter()
            .try_fold(0usize, |total, r| total.checked_add(r.byte_len()))
            .ok_or_else(|| "Project resource byte count overflowed.".to_owned())?;
        let mut remaining = MAX_RESOURCE_TOTAL_BYTES.saturating_sub(used);
        let mut base_item = prepare_imported_figma_project(path, imported, report, &mut remaining)?;
        let page_layers = base_item
            .timeline_override
            .take()
            .map(|tl| tl.layers)
            .unwrap_or_default();
        if page_layers.is_empty() {
            return Err("Selected Figma pages contained no layers to import.".into());
        }

        let mut items = Vec::with_capacity(page_layers.len());
        let shared_resources = std::mem::take(&mut base_item.graphic.resources);
        let shared_helpers = std::mem::take(&mut base_item.helper_symbols);
        let shared_notice = base_item.graphic.notice.take();
        let (w, h) = (base_item.graphic.width, base_item.graphic.height);

        for (idx, page_layer) in page_layers.into_iter().enumerate() {
            let sym_name = if page_layer.name.trim().is_empty() {
                format!("{} Page {}", base_item.graphic.name, idx + 1)
            } else {
                page_layer.name.clone()
            };
            items.push(PreparedImportGraphic {
                graphic: PreparedGraphic {
                    name: sym_name,
                    width: w,
                    height: h,
                    elements: Vec::new(),
                    vector_effects: Vec::new(),
                    resources: shared_resources.clone(),
                    notice: if idx == 0 {
                        shared_notice.clone()
                    } else {
                        None
                    },
                },
                timeline_override: Some(Timeline {
                    frame_count: 1,
                    layers: vec![page_layer],
                    scripts: Vec::new(),
                    guides: Vec::new(),
                }),
                symbol_kind: SymbolKind::MovieClip,
                playback: InstancePlayback::Independent,
                helper_symbols: if idx == 0 {
                    shared_helpers.clone()
                } else {
                    Vec::new()
                },
            });
        }

        self.finish_edits();
        let mut candidate = self.project.clone();
        let before_pin = candidate.clone();
        candidate.format_version = candidate.format_version.max(3);
        let staged = self.stage_prepared_import_graphics(&mut candidate, items, None, false)?;
        candidate.pin_displaced_frame_script_layers(&before_pin);
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        candidate.validate().map_err(|e| e.to_string())?;
        let StagedGraphicPlacement {
            library_selected,
            message,
            ..
        } = staged;
        self.transact_named("Import Figma to Library", |editor| {
            editor.project = candidate;
            if let Some(symbol) = library_selected {
                editor.library_selected = Some(symbol);
            }
        });
        self.show_panel(crate::workspace::PanelId::Library);
        self.message(message);
        Ok(())
    }

    pub(crate) fn commit_figma_pages_directly_as_layers(
        &mut self,
        path: &std::path::Path,
        imported: Project,
        report: &neoflash_import::ImportReport,
        point: Option<[f64; 2]>,
    ) -> Result<(), String> {
        let used = self
            .project
            .resources
            .iter()
            .try_fold(0usize, |total, r| total.checked_add(r.byte_len()))
            .ok_or_else(|| "Project resource byte count overflowed.".to_owned())?;
        let mut remaining = MAX_RESOURCE_TOTAL_BYTES.saturating_sub(used);
        let mut item = prepare_imported_figma_project(path, imported, report, &mut remaining)?;

        self.finish_edits();
        let mut candidate = self.project.clone();
        let before_pin = candidate.clone();
        candidate.format_version = candidate.format_version.max(3);
        let folder = self.library_panel.selected_folder.clone();
        candidate.add_library_folder(&folder)?;

        merge_import_graphic_resources(&mut candidate, &mut item)?;
        let mut notices = Vec::new();
        for mut helper in item.helper_symbols.drain(..) {
            helper.folder = folder.clone();
            if let Some(link) = helper.linkage_id.as_deref()
                && candidate
                    .symbols
                    .iter()
                    .any(|s| s.linkage_id.as_deref() == Some(link))
            {
                notices.push(format!(
                    "Cleared duplicate linkage identifier '{link}' on imported symbol '{}'.",
                    helper.name
                ));
                helper.linkage_id = None;
            }
            if let Some(cls) = helper.class_name.as_deref()
                && candidate
                    .symbols
                    .iter()
                    .any(|s| s.class_name.as_deref() == Some(cls))
            {
                notices.push(format!(
                    "Cleared duplicate class binding '{cls}' on imported symbol '{}'.",
                    helper.name
                ));
                helper.class_name = None;
            }
            let base_name = helper.name.clone();
            let mut suffix = 2;
            while candidate
                .symbols
                .iter()
                .any(|s| s.name == helper.name && s.folder == folder)
            {
                helper.name = format!("{base_name} {suffix}");
                suffix += 1;
            }
            candidate.symbols.push(helper);
        }
        if let Some(n) = item.graphic.notice.take() {
            notices.push(n);
        }

        let width = item.graphic.width.max(1.0);
        let height = item.graphic.height.max(1.0);
        let half = [width * 0.5, height * 0.5];
        let page_min = if self.edit_context_is_isolated() {
            [
                -(candidate.width as f64) * 0.5,
                -(candidate.height as f64) * 0.5,
            ]
        } else {
            [0.0, 0.0]
        };
        let exact_position = point.is_some() || self.editing_in_place();
        let requested = point.unwrap_or_else(|| self.paste_center());
        let clamp_axis = |req: f64, pmin: f64, span: f64, h: f64| -> f64 {
            if exact_position {
                return req;
            }
            let lo = pmin + h;
            let hi = pmin + span - h;
            if lo <= hi {
                req.clamp(lo, hi)
            } else {
                pmin + span * 0.5
            }
        };
        let center_x = clamp_axis(requested[0], page_min[0], candidate.width as f64, half[0]);
        let center_y = clamp_axis(requested[1], page_min[1], candidate.height as f64, half[1]);
        let offset_x = center_x - half[0];
        let offset_y = center_y - half[1];

        let raw_layers = item
            .timeline_override
            .take()
            .map(|tl| tl.layers)
            .unwrap_or_default();
        if raw_layers.is_empty() {
            return Err("Selected Figma pages contained no layers to import.".into());
        }

        let symbol_id = self.symbol_id().to_owned();
        let is_button = candidate
            .symbol(&symbol_id)
            .is_some_and(|s| s.kind == SymbolKind::Button);
        let mut selection_targets = Vec::new();
        let mut prepared_layers = Vec::with_capacity(raw_layers.len());
        let mut max_required_frames = 1u32;

        for mut page_layer in raw_layers {
            if is_button {
                page_layer.keyframes.retain(|kf| kf.frame < 4);
                if let Some(end) = &mut page_layer.properties.end_frame {
                    *end = (*end).min(4);
                }
                page_layer.normalize_motion_keys();
            }
            let lid = page_layer.id.clone();
            for kf in &mut page_layer.keyframes {
                max_required_frames = max_required_frames.max(kf.frame.saturating_add(1));
                for el in &mut kf.elements {
                    el.transform.x = (el.transform.x + offset_x).clamp(-100_000.0, 100_000.0);
                    el.transform.y = (el.transform.y + offset_y).clamp(-100_000.0, 100_000.0);
                    if kf.frame == 0 {
                        selection_targets.push(SelectionTarget {
                            layer: lid.clone(),
                            element: el.id.clone(),
                        });
                    }
                }
            }
            if page_layer.properties.role != LayerRole::Folder
                && !page_layer.keyframes.iter().any(|k| k.frame == 0)
            {
                page_layer.keyframes.insert(0, Keyframe::default());
            }
            page_layer.keyframes.sort_by_key(|k| k.frame);
            prepared_layers.push(page_layer);
        }

        let imported_layer_count = prepared_layers.len();
        let timeline = &mut candidate
            .symbol_mut(&symbol_id)
            .ok_or_else(|| "The current symbol was removed.".to_owned())?
            .timeline;
        if is_button {
            timeline.frame_count = timeline.frame_count.max(max_required_frames).min(4);
        } else {
            timeline.frame_count = timeline.frame_count.max(max_required_frames);
        }

        if crate::panels::figma_import::active_timeline_is_single_blank_layer(timeline, 0) {
            timeline.layers = prepared_layers;
        } else {
            timeline.layers.extend(prepared_layers);
        }
        let target_layer_idx = timeline.layers.len().saturating_sub(1);

        candidate.pin_displaced_frame_script_layers(&before_pin);
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        candidate.validate().map_err(|e| e.to_string())?;

        self.set_playing(false);
        let selection = Selection {
            symbol: symbol_id,
            targets: selection_targets,
        };
        self.transact_named("Import Figma", |editor| {
            editor.project = candidate;
            editor.layer = target_layer_idx;
            editor.frame = 0;
            editor.clear_timeline_frame_selection();
            editor.selection = selection;
        });

        let suffix = if notices.is_empty() {
            String::new()
        } else {
            format!(" {}", notices.join(" "))
        };
        self.message(format!(
            "Imported {imported_layer_count} Figma page layer(s) onto timeline.{suffix}"
        ));
        Ok(())
    }
}
