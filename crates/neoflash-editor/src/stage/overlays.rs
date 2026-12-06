//! Layer masking toggles, edit-in-place parent context rendering, and onion-skin overlays.

use super::*;

impl Editor {
    pub(crate) fn show_layer_masking(&self, ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<bool>(egui::Id::new(("layer-masking", &self.clipboard.session)))
        })
        .unwrap_or(true)
    }
    pub(crate) fn set_layer_masking(&self, ctx: &egui::Context, enabled: bool) {
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new(("layer-masking", &self.clipboard.session)),
                enabled,
            )
        });
    }
    /// Paint the frozen parent timelines behind an active in-place edit. Each parent omits only
    /// the exact placement being edited, so duplicate instances of the same symbol remain visible.
    /// These scenes are presentation-only and never enter picking or tool input.
    pub(super) fn paint_symbol_edit_context(
        &mut self,
        painter: &egui::Painter,
        origin: Pos2,
        show_masking: bool,
    ) -> SymbolContextClips {
        if !self.editing_in_place() {
            return SymbolContextClips::default();
        }
        let Ok(matrices) = self.resolved_edit_matrices() else {
            return SymbolContextClips::default();
        };
        let start = self.edit_context_start();
        let parents: Vec<_> = self
            .edit_session
            .levels
            .iter()
            .enumerate()
            .skip(start + 1)
            .filter_map(|(child_index, level)| {
                let SymbolEditEntry::InPlace {
                    parent_symbol,
                    parent_frame,
                    parent_clip_frames,
                    target,
                } = &level.entry
                else {
                    return None;
                };
                Some((
                    child_index - 1,
                    parent_symbol.clone(),
                    *parent_frame,
                    parent_clip_frames.clone(),
                    target.clone(),
                ))
            })
            .collect();
        let mut inherited = SymbolContextClips::default();
        for (parent_index, parent_symbol, parent_frame, clip_frames, target) in parents {
            let Ok(mapping) = StageMapping::try_new(matrices[parent_index]) else {
                continue;
            };
            let placement = &target.element;
            let (mut scene, mut branch_clip_ids) = {
                let project = self.project_for_symbol_stage_eval(&parent_symbol);
                evaluate_scene_with_frozen_clips(
                    &project,
                    &parent_symbol,
                    parent_frame,
                    &clip_frames,
                    std::slice::from_ref(placement),
                    true,
                    show_masking,
                )
            };
            // Preserve relationships present on rendered descendants too; the
            // structural list above is what keeps an empty current branch clipped.
            branch_clip_ids.extend(
                scene
                    .draws
                    .iter()
                    .filter(|draw| draw.item.instance_path.first() == Some(placement))
                    .flat_map(|draw| draw.clip_ids.iter().cloned()),
            );
            let mapped_full = mapping.map_scene(&scene);
            scene.draws.retain(|draw| {
                draw.item
                    .instance_path
                    .first()
                    .is_none_or(|id| id != placement)
            });
            crate::preview::prepare_stage_path_fingerprints(&mut scene);
            let mut scene = mapping.map_scene(&scene);
            inherited.attach(&mut scene, &format!("parent-{parent_index}"));
            inherited.extend_from_branch(&mapped_full, placement, branch_clip_ids.into_iter());
            self.paint_authored_scene(
                painter,
                &scene,
                DrawStyle {
                    origin,
                    zoom: self.zoom,
                    // Locked `editor-editing-symbol-in-place` reference wraps the parent
                    // artwork in `opacity="0.75"`; keep the implementation on that exact state.
                    opacity: 0.75,
                    tint: None,
                    outlines: false,
                    bitmap_texture: None,
                },
            );
        }
        inherited
    }

    pub(super) fn paint_authored_scene(
        &mut self,
        painter: &egui::Painter,
        scene: &AuthoredScene,
        style: DrawStyle,
    ) {
        self.paint_authored_scene_opts(painter, scene, style, true, false);
    }

    pub(super) fn paint_authored_scene_opts(
        &mut self,
        painter: &egui::Painter,
        scene: &AuthoredScene,
        style: DrawStyle,
        retain_stage_meshes: bool,
        use_library_source: bool,
    ) {
        if !style.outlines
            && (scene
                .clips
                .iter()
                .any(|clip| clip.alpha_components.is_some() || clip.invert)
                || (style.tint.is_none() && scene.has_blend_modes()))
        {
            if let Err(error) = alpha_masks::paint(self, painter, scene, style, use_library_source)
            {
                self.message(error);
            }
            return;
        }
        let DrawStyle {
            origin,
            zoom,
            opacity,
            tint,
            outlines,
            ..
        } = style;
        let clips = match crate::stage_clipping::ClipMeshes::new(&scene.clips, origin, zoom) {
            Ok(clips) => clips,
            Err(error) => {
                self.message(error);
                return;
            }
        };
        let clip_rect = painter.clip_rect();
        let cull_offscreen = scene.draws.len() > 16 && clip_rect.is_finite();
        for draw in &scene.draws {
            if cull_offscreen && draw.clip_ids.is_empty() {
                let wb = world_bounds(&draw.item, painter);
                if wb.is_finite() && wb.is_positive() {
                    let screen_bounds = Rect::from_min_max(
                        origin + wb.min.to_vec2() * zoom,
                        origin + wb.max.to_vec2() * zoom,
                    )
                    .expand(4.0);
                    if !screen_bounds.intersects(clip_rect) {
                        continue;
                    }
                }
            }
            let video_placement =
                if !use_library_source && matches!(draw.item.kind, ElementKind::Video { .. }) {
                    self.resolve_stage_video_placement(&draw.item)
                } else {
                    None
                };
            let bitmap_texture = if let Some(placement) = &video_placement {
                let base_dir = self
                    .tracked_disk_path()
                    .and_then(std::path::Path::parent)
                    .map(std::path::Path::to_path_buf);
                self.video_textures.texture_for_placement(
                    painter.ctx(),
                    &self.project,
                    base_dir.as_deref(),
                    placement,
                    draw.item.color_transform,
                )
            } else {
                let source_project = if use_library_source {
                    match self.library_panel.source {
                        crate::panels::library::LibrarySource::Session(index)
                            if index != self.active_session =>
                        {
                            self.sessions
                                .get(index)
                                .and_then(Option::as_ref)
                                .map_or(&self.project, |s| &s.project)
                        }
                        crate::panels::library::LibrarySource::External => self
                            .library_panel
                            .external_library
                            .as_ref()
                            .map_or(&self.project, |(_, p)| p),
                        _ => &self.project,
                    }
                } else {
                    &self.project
                };
                self.bitmap_textures
                    .texture_transformed(painter.ctx(), source_project, &draw.item)
            };
            let video_status_badge = if matches!(draw.item.kind, ElementKind::Video { .. })
                && bitmap_texture.is_none()
            {
                video_placement
                    .as_ref()
                    .and_then(|p| {
                        self.video_textures
                            .last_error(&p.resource)
                            .map(str::to_owned)
                    })
                    .or_else(|| {
                        self.timeline_video
                            .status_for_path(&draw.item.instance_path)
                            .map(|status| {
                                format!(
                                    "{:?} · {:.2}s{}",
                                    status.sync,
                                    f64::from(status.time_ms) / 1000.0,
                                    if status.playing {
                                        " · LIVE"
                                    } else {
                                        " · PAUSED"
                                    }
                                )
                            })
                    })
            } else {
                None
            };
            let result = clips.paint(painter, &draw.clip_ids, |target| {
                draw_item(
                    target,
                    &draw.item,
                    DrawStyle {
                        origin,
                        zoom,
                        opacity,
                        tint: tint.or_else(|| {
                            draw.outline_color
                                .map(|color| Color32::from_rgb(color[0], color[1], color[2]))
                        }),
                        outlines: outlines || draw.outline_color.is_some(),
                        bitmap_texture,
                    },
                    retain_stage_meshes && draw.clip_ids.is_empty(),
                );
                if let (Some(badge), ElementKind::Video { width, height }) =
                    (&video_status_badge, &draw.item.kind)
                    && !outlines
                    && draw.outline_color.is_none()
                    && *width > 0.0
                    && *height > 0.0
                {
                    let palette = UiPalette::current(target.ctx());
                    let fg = color(
                        draw.item
                            .color_transform
                            .apply(palette.muted_text.to_array()),
                        opacity,
                        tint,
                    );
                    let w = *width as f32;
                    let h = *height as f32;
                    let screen =
                        |pt: Pos2| origin + affine(draw.item.transform, pt).to_vec2() * zoom;
                    let badge_reflected = (draw.item.transform[0] * draw.item.transform[3]
                        - draw.item.transform[1] * draw.item.transform[2])
                        < 0.0;
                    let galley = target.layout_no_wrap(
                        badge.clone(),
                        FontId::proportional((w / 22.).min(h / 11.).clamp(1., 13.)),
                        fg,
                    );
                    let position = Pos2::new((w - galley.size().x) * 0.5, h * 0.84);
                    let primitives = target.ctx().tessellate(
                        vec![egui::epaint::ClippedShape {
                            clip_rect: Rect::EVERYTHING,
                            shape: Shape::Text(egui::epaint::TextShape::new(position, galley, fg)),
                        }],
                        target.ctx().pixels_per_point(),
                    );
                    for primitive in primitives {
                        if let egui::epaint::Primitive::Mesh(mut mesh) = primitive.primitive {
                            for vertex in &mut mesh.vertices {
                                vertex.pos = screen(vertex.pos);
                            }
                            if badge_reflected {
                                reverse_mesh_winding(&mut mesh);
                            }
                            target.add(Shape::mesh(mesh));
                        }
                    }
                }
            });
            if let Err(error) = result {
                self.message(error);
                break;
            }
        }
    }
    /// Paint an evaluated scene opaque at `origin` / `zoom` (timeline thumbnails).
    pub(crate) fn paint_scene_at(
        &mut self,
        painter: &egui::Painter,
        scene: &AuthoredScene,
        origin: Pos2,
        zoom: f32,
    ) {
        self.paint_authored_scene_opts(
            painter,
            scene,
            DrawStyle {
                origin,
                zoom,
                opacity: 1.,
                tint: None,
                outlines: false,
                bitmap_texture: None,
            },
            false,
            false,
        );
    }
    pub(crate) fn paint_library_preview(&mut self, ui: &mut egui::Ui, scene: &AuthoredScene) {
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(
                ui.available_width()
                    .min(ui.clip_rect().right() - ui.cursor().left())
                    .max(1.),
                ui.available_height().clamp(64., 160.),
            ),
            Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2., UiPalette::current(ui.ctx()).window_fill);
        let bounds = scene.draws.iter().fold(Rect::NOTHING, |bounds, draw| {
            bounds.union(world_bounds(&draw.item, &painter))
        });
        if !bounds.is_finite() || !bounds.is_positive() {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Empty first frame",
                FontId::proportional(crate::theme::SECONDARY_FONT),
                UiPalette::current(ui.ctx()).muted_text,
            );
            return;
        }
        let zoom = ((rect.width() - 16.) / bounds.width().max(1.))
            .min((rect.height() - 16.) / bounds.height().max(1.))
            .clamp(0.001, 8.);
        let origin = rect.center() - bounds.center().to_vec2() * zoom;
        self.paint_authored_scene_opts(
            &painter,
            scene,
            DrawStyle {
                origin,
                zoom,
                opacity: 1.,
                tint: None,
                outlines: false,
                bitmap_texture: None,
            },
            false,
            true,
        );
    }

    pub(crate) fn onion_frame_opacity(&self, frame: u32) -> f64 {
        if self.timeline_edit.edit_multiple || frame == self.frame {
            return 1.0;
        }
        let (start, end) = self.onion_range();
        let clamped_end = end.min(self.symbol().timeline.frame_count.saturating_sub(1));
        let distance = frame.abs_diff(self.frame).max(1);
        let range_len = if self.onion_anchor {
            if frame < self.frame {
                self.frame.saturating_sub(start)
            } else {
                clamped_end.saturating_sub(self.frame)
            }
        } else if frame < self.frame {
            self.onion_before
        } else {
            self.onion_after
        };
        onion_ghost_opacity(
            self.workspace.timeline_prefs.onion_falloff,
            distance,
            range_len,
        )
    }
}

/// Linear onion-skin ghost opacity from `falloff_percent`% at `distance == 1` to `15`% at
/// `range_len` (when `range_len <= 1`, the single ghost uses `falloff_percent`%).
pub(crate) fn onion_ghost_opacity(falloff_percent: f32, distance: u32, range_len: u32) -> f64 {
    let near = (f64::from(falloff_percent) / 100.0).clamp(0.15, 1.0);
    let far = 0.15;
    let d = distance.max(1);
    if range_len <= 1 {
        return near;
    }
    let t = (f64::from(d - 1) / f64::from(range_len - 1)).clamp(0.0, 1.0);
    near + (far - near) * t
}
