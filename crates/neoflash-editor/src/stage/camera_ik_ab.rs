//! Stage Camera pose authoring, IK bone constraints, and Stage A/B comparison overlays.

use super::*;

#[allow(dead_code, clippy::too_many_arguments)]
impl Editor {
    // =========================================================================
    // Stage Camera, IK Bone Constraints & Stage A/B Comparison (`T-233`)
    // =========================================================================

    /// Return the sampled `CameraPose` on the active timeline at `self.frame` (`T-233`).
    pub fn active_timeline_camera_pose(&self) -> Option<CameraPose> {
        sample_timeline_camera(&self.symbol().timeline, self.frame)
    }

    /// Set or clear the `CameraPose` on the active keyframe in 1 Undo step (`T-233`).
    pub fn set_stage_camera_pose(&mut self, pose: Option<CameraPose>) -> bool {
        let clean = pose.map(|mut cam| {
            cam.x = if cam.x.is_finite() {
                cam.x.clamp(-1e6, 1e6)
            } else {
                0.0
            };
            cam.y = if cam.y.is_finite() {
                cam.y.clamp(-1e6, 1e6)
            } else {
                0.0
            };
            cam.rotation = if cam.rotation.is_finite() {
                cam.rotation.clamp(-1e6, 1e6)
            } else {
                0.0
            };
            cam.zoom = if cam.zoom.is_finite() {
                cam.zoom.clamp(0.01, 100.0)
            } else {
                1.0
            };
            cam.focal_length = if cam.focal_length.is_finite() {
                cam.focal_length.clamp(10.0, 1e6)
            } else {
                500.0
            };
            cam
        });
        let layer_idx = self.layer;
        let frame = self.frame;
        let Some(existing_cam) = self
            .symbol()
            .timeline
            .layers
            .get(layer_idx)
            .and_then(|l| l.key_at(frame))
            .map(|k| k.camera)
        else {
            return false;
        };
        if existing_cam == clean {
            return false;
        }
        self.transact_named("Set Stage Camera", |editor| {
            let symbol = editor.symbol_mut();
            let Some(layer) = symbol.timeline.layers.get_mut(layer_idx) else {
                return;
            };
            let key_frame = layer.key_at(frame).map(|k| k.frame).unwrap_or(frame);
            if let Some(key) = layer.keyframes.iter_mut().find(|k| k.frame == key_frame) {
                key.camera = clean;
            }
        });
        true
    }

    /// Pan the Stage camera on the active keyframe by `(dx, dy)` in 1 Undo step (`T-233`).
    pub fn pan_stage_camera(&mut self, dx: f64, dy: f64) -> bool {
        if !dx.is_finite() || !dy.is_finite() || (dx.abs() <= 1e-6 && dy.abs() <= 1e-6) {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.x = (cam.x + dx).clamp(-1e6, 1e6);
        cam.y = (cam.y + dy).clamp(-1e6, 1e6);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Zoom the Stage camera on the active keyframe by `factor` in 1 Undo step (`T-233`).
    pub fn zoom_stage_camera(&mut self, factor: f64) -> bool {
        if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() <= 1e-6 {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.zoom = (cam.zoom * factor).clamp(0.01, 100.0);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Rotate the Stage camera on the active keyframe by `delta_deg` in 1 Undo step (`T-233`).
    pub fn rotate_stage_camera(&mut self, delta_deg: f64) -> bool {
        if !delta_deg.is_finite() || delta_deg.abs() <= 1e-6 {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.rotation = (cam.rotation + delta_deg).clamp(-1e6, 1e6);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Set the Stage camera `focal_length` (`10.0..=1e6`) on the active keyframe in 1 Undo step (`T-233`).
    pub fn set_stage_camera_focal_length(&mut self, focal_length: f64) -> bool {
        if !focal_length.is_finite() {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.focal_length = focal_length.clamp(10.0, 1e6);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Reset (clear) the Stage camera on the active keyframe in 1 Undo step (`T-233`).
    pub fn reset_stage_camera(&mut self) -> bool {
        self.set_stage_camera_pose(None)
    }

    /// Return the session's `IkJointSpec` for `bone_id`, if configured (`T-233`).
    pub fn stage_bone_joint_spec(&self, bone_id: &str) -> Option<IkJointSpec> {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions.get(&self.clipboard.session).and_then(|s| {
            s.joint_specs
                .iter()
                .find(|sp| sp.bone_id == bone_id)
                .cloned()
        })
    }

    /// Store or update the session's `IkJointSpec` for its `bone_id` (`T-233`).
    pub fn set_stage_bone_joint_spec(&mut self, spec: IkJointSpec) {
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        if let Some(slot) = state
            .joint_specs
            .iter_mut()
            .find(|s| s.bone_id == spec.bone_id)
        {
            *slot = spec;
        } else {
            state.joint_specs.push(spec);
        }
    }

    /// Update an IK bone's joint angle constraints (`constrain_angle`, `min_angle_deg`,
    /// `max_angle_deg`), `stiffness` (`0.0..=1.0`), and `pinned` state on the active keyframe in 1
    /// Undo step (`T-233`).
    pub fn stage_set_ik_bone_constraints(
        &mut self,
        armature_id: &str,
        bone_id: &str,
        constrain_angle: bool,
        min_angle_deg: f64,
        max_angle_deg: f64,
        stiffness: f64,
        pinned: bool,
    ) -> bool {
        if !min_angle_deg.is_finite() || !max_angle_deg.is_finite() || !stiffness.is_finite() {
            return false;
        }
        let clean_min = min_angle_deg.min(max_angle_deg).clamp(-360.0, 360.0);
        let clean_max = max_angle_deg.max(min_angle_deg).clamp(-360.0, 360.0);
        let clean_stiffness = if pinned {
            1.0
        } else {
            stiffness.clamp(0.0, 1.0)
        };
        let (min_opt, max_opt) = if constrain_angle {
            (Some(clean_min), Some(clean_max))
        } else {
            (None, None)
        };
        let layer_idx = self.layer;
        let frame = self.frame;
        let has_bone = self
            .symbol()
            .timeline
            .layers
            .get(layer_idx)
            .and_then(|l| l.key_at(frame))
            .and_then(|k| k.ik_armatures.iter().find(|a| a.id == armature_id))
            .is_some_and(|a| a.bones.iter().any(|b| b.id == bone_id));
        if !has_bone {
            return false;
        }
        let arm_owned = armature_id.to_owned();
        let bone_owned = bone_id.to_owned();
        self.transact_named("Set IK Bone Constraints", |editor| {
            let symbol = editor.symbol_mut();
            let Some(layer) = symbol.timeline.layers.get_mut(layer_idx) else {
                return;
            };
            let key_frame = layer.key_at(frame).map(|k| k.frame).unwrap_or(frame);
            let Some(key) = layer.keyframes.iter_mut().find(|k| k.frame == key_frame) else {
                return;
            };
            let Some(arm) = key.ik_armatures.iter_mut().find(|a| a.id == arm_owned) else {
                return;
            };
            if let Some(bone) = arm.bones.iter_mut().find(|b| b.id == bone_owned) {
                bone.min_angle = min_opt;
                bone.max_angle = max_opt;
                bone.stiffness = clean_stiffness;
            }
        });
        let mut spec = self
            .stage_bone_joint_spec(bone_id)
            .unwrap_or_else(|| IkJointSpec {
                bone_id: bone_id.to_owned(),
                ..IkJointSpec::default()
            });
        spec.constrain_rotation = constrain_angle;
        spec.min_angle_deg = clean_min;
        spec.max_angle_deg = clean_max;
        spec.pinned = pinned;
        self.set_stage_bone_joint_spec(spec);
        true
    }

    /// Update an IK bone's X/Y translation constraints on the session's `IkJointSpec` (`T-233`).
    pub fn stage_set_ik_bone_translation_constraints(
        &mut self,
        bone_id: &str,
        enable_x: bool,
        constrain_x: bool,
        min_x: f64,
        max_x: f64,
        enable_y: bool,
        constrain_y: bool,
        min_y: f64,
        max_y: f64,
    ) {
        let mut spec = self
            .stage_bone_joint_spec(bone_id)
            .unwrap_or_else(|| IkJointSpec {
                bone_id: bone_id.to_owned(),
                ..IkJointSpec::default()
            });
        spec.enable_x_translation = enable_x;
        spec.constrain_x_translation = constrain_x;
        spec.min_x_offset = min_x.min(max_x);
        spec.max_x_offset = max_x.max(min_x);
        spec.enable_y_translation = enable_y;
        spec.constrain_y_translation = constrain_y;
        spec.min_y_offset = min_y.min(max_y);
        spec.max_y_offset = max_y.max(min_y);
        self.set_stage_bone_joint_spec(spec);
    }

    /// Capture a `StageSnapshotAB` in slot A from the current frame (`T-233`).
    pub fn capture_stage_snapshot_a(
        &mut self,
        label: impl Into<String>,
    ) -> Option<StageSnapshotAB> {
        let label_str = label.into();
        let snap = self.capture_stage_snapshot_ab(&label_str);
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.snapshot_a = Some(snap.clone());
        Some(snap)
    }

    /// Capture a `StageSnapshotAB` in slot B from the current frame (`T-233`).
    pub fn capture_stage_snapshot_b(
        &mut self,
        label: impl Into<String>,
    ) -> Option<StageSnapshotAB> {
        let label_str = label.into();
        let snap = self.capture_stage_snapshot_ab(&label_str);
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.snapshot_b = Some(snap.clone());
        Some(snap)
    }

    /// Capture `StageSnapshotAB` reference snapshots from `frame_a` and `frame_b` on the active
    /// timeline (`T-233`).
    pub fn set_stage_ab_reference_frames(&mut self, frame_a: u32, frame_b: u32) -> bool {
        let fps = f64::from(self.project.fps);
        let tl = &self.symbol().timeline;
        let last = tl.frame_count.saturating_sub(1);
        let fa = frame_a.min(last);
        let fb = frame_b.min(last);
        let snap_a = capture_snapshot_at_frame(self, tl, fa, fps, format!("A (F{})", fa + 1));
        let snap_b = capture_snapshot_at_frame(self, tl, fb, fps, format!("B (F{})", fb + 1));
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.snapshot_a = Some(snap_a);
        state.snapshot_b = Some(snap_b);
        true
    }

    /// Set the active `StageAbComparisonMode` (`Off`, `ShowA`, `ShowB`, `SplitVertical`) (`T-233`).
    pub fn set_stage_ab_mode(&mut self, mode: StageAbComparisonMode) {
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.mode = mode;
    }

    /// Return the active `StageAbComparisonMode` (`T-233`).
    pub fn stage_ab_mode(&self) -> StageAbComparisonMode {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions
            .get(&self.clipboard.session)
            .map(|s| s.mode)
            .unwrap_or_default()
    }

    /// Set the vertical split ratio (`0.05..=0.95`) for `StageAbComparisonMode::SplitVertical` (`T-233`).
    pub fn set_stage_ab_split_ratio(&mut self, ratio: f32) {
        if !ratio.is_finite() {
            return;
        }
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.split_ratio = ratio.clamp(0.05, 0.95);
    }

    /// Alias for [`Self::set_stage_ab_split_ratio`] (`T-264`).
    pub fn set_stage_ab_split(&mut self, ratio: f32) {
        self.set_stage_ab_split_ratio(ratio);
    }

    /// Toggle `StageAbComparisonMode::SplitVertical` on/off, capturing Snapshot A if empty (`T-264`).
    pub fn toggle_stage_ab_split(&mut self) -> StageAbComparisonMode {
        if self.stage_ab_mode() == StageAbComparisonMode::SplitVertical {
            self.set_stage_ab_mode(StageAbComparisonMode::Off);
            StageAbComparisonMode::Off
        } else {
            if self.stage_ab_snapshots().0.is_none() {
                let label = format!("A (F{})", self.frame + 1);
                let _ = self.capture_stage_snapshot_a(label);
            }
            self.set_stage_ab_mode(StageAbComparisonMode::SplitVertical);
            StageAbComparisonMode::SplitVertical
        }
    }

    /// Return the vertical split ratio for `Stage A/B` comparison (`T-233`).
    pub fn stage_ab_split_ratio(&self) -> f32 {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions
            .get(&self.clipboard.session)
            .map(|s| s.split_ratio)
            .unwrap_or(0.5)
    }

    /// Return the captured `(snapshot_a, snapshot_b)` pair for the current session (`T-233`).
    pub fn stage_ab_snapshots(&self) -> (Option<StageSnapshotAB>, Option<StageSnapshotAB>) {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions
            .get(&self.clipboard.session)
            .map(|s| (s.snapshot_a.clone(), s.snapshot_b.clone()))
            .unwrap_or((None, None))
    }

    /// Return `(only_in_a, only_in_b, modified_count)` between captured `Stage A` and `Stage B`
    /// snapshots (`T-233`).
    pub fn stage_ab_diff_counts(&self) -> Option<(usize, usize, usize)> {
        let (a, b) = self.stage_ab_snapshots();
        let a = a?;
        let b = b?;
        let (only_a, only_b, modified) = diff_stage_snapshots(&a, &b);
        Some((only_a.len(), only_b.len(), modified.len()))
    }

    /// Handle interactive dragging of the vertical split divider on Stage when in
    /// `StageAbComparisonMode::SplitVertical` (`T-264`).
    pub(crate) fn stage_ab_split_input(
        &mut self,
        ui: &egui::Ui,
        canvas_rect: Rect,
        stage_rect: Rect,
    ) {
        if self.stage_ab_mode() != StageAbComparisonMode::SplitVertical || stage_rect.width() <= 1.0
        {
            let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
            if let Some(state) = sessions.get_mut(&self.clipboard.session) {
                state.dragging_split = false;
            }
            return;
        }
        let split_x = stage_rect.left() + stage_rect.width() * self.stage_ab_split_ratio();
        let pointer_pos = ui.input(|i| i.pointer.latest_pos());
        let near_line = pointer_pos.is_some_and(|p| {
            canvas_rect.contains(p)
                && stage_rect.y_range().contains(p.y)
                && (p.x - split_x).abs() <= 6.0
        });
        let primary_pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
        let primary_down = ui.input(|i| i.pointer.primary_down());

        let mut is_dragging = {
            let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
            let state = sessions.entry(self.clipboard.session.clone()).or_default();
            if primary_pressed && near_line {
                state.dragging_split = true;
            }
            if !primary_down {
                state.dragging_split = false;
            }
            state.dragging_split
        };
        if is_dragging {
            if let Some(p) = pointer_pos {
                let ratio = ((p.x - stage_rect.left()) / stage_rect.width()).clamp(0.05, 0.95);
                self.set_stage_ab_split(ratio);
            } else {
                is_dragging = false;
            }
        }
        if near_line || is_dragging {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }

    pub(super) fn paint_stage_snapshot_in_rect(
        &self,
        painter: &egui::Painter,
        stage_rect: Rect,
        clip_rect: Rect,
        zoom: f32,
        snap: &StageSnapshotAB,
    ) {
        let effective_clip = clip_rect.intersect(painter.clip_rect());
        if !effective_clip.is_positive() {
            return;
        }
        let clipped = painter.with_clip_rect(effective_clip);
        let bg = Color32::from_rgba_unmultiplied(
            self.project.background[0],
            self.project.background[1],
            self.project.background[2],
            self.project.background[3],
        );
        clipped.rect_filled(effective_clip, 0.0, bg);
        let origin = if self.edit_context_is_isolated() {
            stage_rect.center()
        } else {
            stage_rect.min
        };
        for el in &snap.elements {
            if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                let parent_mat = transform_matrix(el.transform);
                for mut child in evaluate(&self.project, symbol_id, snap.frame) {
                    let c = child.transform;
                    child.transform = [
                        parent_mat[0] * c[0] + parent_mat[2] * c[1],
                        parent_mat[1] * c[0] + parent_mat[3] * c[1],
                        parent_mat[0] * c[2] + parent_mat[2] * c[3],
                        parent_mat[1] * c[2] + parent_mat[3] * c[3],
                        parent_mat[0] * c[4] + parent_mat[2] * c[5] + parent_mat[4],
                        parent_mat[1] * c[4] + parent_mat[3] * c[5] + parent_mat[5],
                    ];
                    let alpha = (el.transform.alpha * child.alpha).clamp(0.0, 1.0);
                    draw_item(
                        &clipped,
                        &child,
                        DrawStyle {
                            origin,
                            zoom,
                            opacity: alpha,
                            tint: None,
                            outlines: false,
                            bitmap_texture: None,
                        },
                        false,
                    );
                }
            } else {
                let item = DrawItem {
                    element_id: el.id.clone(),
                    name: el.name.clone(),
                    instance_path: vec![el.id.clone()],
                    layer_id: String::new(),
                    transform: transform_matrix(el.transform),
                    alpha: el.transform.alpha,
                    color_transform: el.transform.color_transform,
                    bitmap_fill: None,
                    mesh_fill: None,
                    path_fingerprint: None,
                    kind: el.kind.clone(),
                };
                draw_item(
                    &clipped,
                    &item,
                    DrawStyle {
                        origin,
                        zoom,
                        opacity: el.transform.alpha.clamp(0.0, 1.0),
                        tint: None,
                        outlines: false,
                        bitmap_texture: None,
                    },
                    false,
                );
            }
        }
    }

    pub(super) fn paint_stage_ab_badge(
        &self,
        painter: &egui::Painter,
        center_top: Pos2,
        text: &str,
    ) {
        let nf = neoflash_ui::palette(painter.ctx());
        let font = neoflash_ui::typography::font(neoflash_ui::TextStyle::Small);
        let galley = painter.layout_no_wrap(text.to_owned(), font, nf.text_primary);
        let pad = Vec2::new(
            neoflash_ui::tokens::space::s2(),
            neoflash_ui::tokens::space::s1() * 0.5,
        );
        let pill = Rect::from_min_size(
            Pos2::new(center_top.x - galley.size().x * 0.5 - pad.x, center_top.y),
            galley.size() + pad * 2.0,
        );
        painter.rect_filled(pill, neoflash_ui::tokens::radius::sm(), nf.bg_raised);
        painter.rect_stroke(
            pill,
            neoflash_ui::tokens::radius::sm(),
            Stroke::new(1.0_f32, nf.border_subtle),
            StrokeKind::Inside,
        );
        painter.galley(pill.min + pad, galley, nf.text_primary);
    }

    /// Paint the `Stage A/B` split/toggle reference frame comparison overlay on the Stage (`T-233` / `T-264`).
    pub fn paint_stage_ab_comparison_overlay(
        &self,
        painter: &egui::Painter,
        stage_rect: Rect,
        zoom: f32,
    ) {
        let mode = self.stage_ab_mode();
        if mode == StageAbComparisonMode::Off {
            return;
        }
        let (snap_a, snap_b) = self.stage_ab_snapshots();
        let nf = neoflash_ui::palette(painter.ctx());
        let badge_y = stage_rect.top() + neoflash_ui::tokens::space::s2();
        match mode {
            StageAbComparisonMode::Off => {}
            StageAbComparisonMode::ShowA => {
                if let Some(a) = &snap_a {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, stage_rect, zoom, a);
                }
                self.paint_stage_ab_badge(
                    painter,
                    Pos2::new(
                        stage_rect.left() + neoflash_ui::tokens::space::s5(),
                        badge_y,
                    ),
                    "A",
                );
            }
            StageAbComparisonMode::ShowB => {
                if let Some(b) = &snap_b {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, stage_rect, zoom, b);
                }
                self.paint_stage_ab_badge(
                    painter,
                    Pos2::new(
                        stage_rect.left() + neoflash_ui::tokens::space::s5(),
                        badge_y,
                    ),
                    "B",
                );
            }
            StageAbComparisonMode::SplitVertical => {
                let ratio = self.stage_ab_split_ratio();
                let split_x = stage_rect.left() + stage_rect.width() * ratio;
                let left_rect =
                    Rect::from_min_max(stage_rect.min, Pos2::new(split_x, stage_rect.max.y));
                let right_rect =
                    Rect::from_min_max(Pos2::new(split_x, stage_rect.min.y), stage_rect.max);
                if let Some(a) = &snap_a {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, left_rect, zoom, a);
                }
                if let Some(b) = &snap_b {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, right_rect, zoom, b);
                }
                painter.vline(
                    split_x,
                    stage_rect.y_range(),
                    Stroke::new(1.5_f32, nf.guide),
                );
                let offset_x = neoflash_ui::tokens::space::s4();
                self.paint_stage_ab_badge(painter, Pos2::new(split_x - offset_x, badge_y), "A");
                self.paint_stage_ab_badge(painter, Pos2::new(split_x + offset_x, badge_y), "B");
            }
        }
    }

    // =========================================================================
    // Live Stage Gizmos & Gestures: Envelope (4x4), Perspective (2x2),
    // Asset Warp Pins, and IK Bone/Bind (`T-271`)
    // =========================================================================

    pub(crate) fn stage_live_deform_gizmos_and_gestures(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        canvas_rect: Rect,
        _scene: &[DrawItem],
    ) -> bool {
        use crate::vector::{FreeTransformSubmode, StageLiveDeformDrag, StageLiveDeformKind};

        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let to_stage = |pos: Pos2| -> [f64; 2] {
            let local = mapping.screen_to_edit(origin, zoom, pos);
            [f64::from(local.x), f64::from(local.y)]
        };
        if ui.input(|i| i.key_pressed(egui::Key::Escape))
            && let Some(drag) = self.vector.live_deform_drag.take()
        {
            if !matches!(drag.kind, StageLiveDeformKind::IkBoneCreate { .. }) {
                self.history.cancel(&mut self.project);
            }
            return true;
        }
        let selection_editable = self.selection.is_empty()
            || (self.selection.symbol == self.symbol_id()
                && self
                    .selection
                    .targets
                    .iter()
                    .all(|t| self.target_editable(t)));
        if !self.layer_editable() || !selection_editable {
            if let Some(drag) = self.vector.live_deform_drag.take()
                && !matches!(drag.kind, StageLiveDeformKind::IkBoneCreate { .. })
            {
                self.history.cancel(&mut self.project);
            }
            return matches!(self.tool, Tool::AssetWarp | Tool::Bone | Tool::Bind);
        }
        let hit_radius_px = 10.0_f32;
        let events = ui.input(|i| i.events.clone());

        // 1. Free Transform (`Tool::Transform` / `Tool::FreeTransform`) Envelope (4x4) & Perspective (2x2)
        if self.tool == Tool::Transform {
            let submode = self.free_transform_submode();
            let mode = self.authoring_tools.transform_mode;
            let envelope_active = submode == FreeTransformSubmode::Envelope
                || mode == crate::authoring_tools::FreeTransformMode::Envelope
                || self.selected_envelope_warp().is_some();
            let perspective_active = submode == FreeTransformSubmode::Perspective;

            if envelope_active {
                self.paint_envelope_4x4_stage_gizmo(painter, origin, mapping);
            } else if perspective_active {
                self.paint_perspective_2x2_stage_gizmo(painter, origin, mapping);
            }

            if envelope_active || perspective_active {
                let mut consumed = false;
                for event in &events {
                    match *event {
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            ..
                        } if canvas_rect.contains(pos) => {
                            let stage_pt = to_stage(pos);
                            if envelope_active {
                                let hit = self
                                    .envelope_warp_handles()
                                    .into_iter()
                                    .filter_map(|(r, c, pt)| {
                                        let d = to_screen(pt).distance(pos);
                                        (d <= hit_radius_px).then_some((r, c, d))
                                    })
                                    .min_by(|a, b| a.2.total_cmp(&b.2))
                                    .map(|(r, c, _)| (r, c));
                                let accept_hit = match hit {
                                    Some((r, c)) => {
                                        submode == FreeTransformSubmode::Envelope
                                            || (1..3).contains(&r)
                                            || (1..3).contains(&c)
                                    }
                                    None => false,
                                };
                                if let Some((row, col)) = hit
                                    && accept_hit
                                {
                                    self.history.begin(&self.project);
                                    self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                        kind: StageLiveDeformKind::EnvelopeHandle { row, col },
                                        before_project: self.project.clone(),
                                        press_stage: stage_pt,
                                        last_stage: stage_pt,
                                        changed: false,
                                    });
                                    consumed = true;
                                }
                            } else if perspective_active
                                && let Some(corner) = self
                                    .perspective_corners()
                                    .into_iter()
                                    .flat_map(|cs| cs.into_iter().enumerate())
                                    .filter_map(|(i, pt)| {
                                        let d = to_screen(pt).distance(pos);
                                        (d <= hit_radius_px).then_some((i, d))
                                    })
                                    .min_by(|a, b| a.1.total_cmp(&b.1))
                                    .map(|(i, _)| i)
                            {
                                self.history.begin(&self.project);
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::PerspectiveCorner { corner },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                                consumed = true;
                            }
                        }
                        egui::Event::PointerMoved(pos) => {
                            let stage_pt = to_stage(pos);
                            let shift = ui.input(|i| i.modifiers.shift);
                            let active_drag = self
                                .vector
                                .live_deform_drag
                                .as_ref()
                                .map(|d| (d.kind.clone(), d.press_stage));
                            if let Some((active_kind, press_stage)) = active_drag
                                && to_screen(stage_pt).distance(to_screen(press_stage)) > 1.0
                            {
                                match active_kind {
                                    StageLiveDeformKind::EnvelopeHandle { row, col } => {
                                        let did_change = self.apply_envelope_warp_handle_in_place(
                                            row, col, stage_pt,
                                        );
                                        if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                            drag.last_stage = stage_pt;
                                            drag.changed |= did_change;
                                        }
                                        consumed = true;
                                    }
                                    StageLiveDeformKind::PerspectiveCorner { corner } => {
                                        let did_change = self.apply_perspective_corner_in_place(
                                            corner, stage_pt, shift,
                                        );
                                        if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                            drag.last_stage = stage_pt;
                                            drag.changed |= did_change;
                                        }
                                        consumed = true;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers,
                        } => {
                            let is_ft_drag =
                                self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                                    matches!(
                                        d.kind,
                                        StageLiveDeformKind::EnvelopeHandle { .. }
                                            | StageLiveDeformKind::PerspectiveCorner { .. }
                                    )
                                });
                            if is_ft_drag
                                && let Some(mut drag) = self.vector.live_deform_drag.take()
                            {
                                let stage_pt = to_stage(pos);
                                match drag.kind {
                                    StageLiveDeformKind::EnvelopeHandle { row, col } => {
                                        if (stage_pt[0] - drag.last_stage[0])
                                            .hypot(stage_pt[1] - drag.last_stage[1])
                                            > 1e-4
                                        {
                                            drag.changed |= self
                                                .apply_envelope_warp_handle_in_place(
                                                    row, col, stage_pt,
                                                );
                                        }
                                        if drag.changed {
                                            self.commit_history();
                                        } else {
                                            self.history.cancel(&mut self.project);
                                        }
                                    }
                                    StageLiveDeformKind::PerspectiveCorner { corner } => {
                                        if (stage_pt[0] - drag.last_stage[0])
                                            .hypot(stage_pt[1] - drag.last_stage[1])
                                            > 1e-4
                                        {
                                            drag.changed |= self.apply_perspective_corner_in_place(
                                                corner,
                                                stage_pt,
                                                modifiers.shift,
                                            );
                                        }
                                        if drag.changed {
                                            self.commit_history();
                                        } else {
                                            self.history.cancel(&mut self.project);
                                        }
                                    }
                                    _ => {}
                                }
                                consumed = true;
                            }
                        }
                        _ => {}
                    }
                }
                if self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                    matches!(
                        d.kind,
                        StageLiveDeformKind::EnvelopeHandle { .. }
                            | StageLiveDeformKind::PerspectiveCorner { .. }
                    )
                }) {
                    consumed = true;
                }
                if envelope_active {
                    self.paint_envelope_4x4_stage_gizmo(painter, origin, mapping);
                } else if perspective_active {
                    self.paint_perspective_2x2_stage_gizmo(painter, origin, mapping);
                }
                if consumed || perspective_active || submode == FreeTransformSubmode::Envelope {
                    return true;
                }
            }
        }

        // 2. Asset Warp (`Tool::AssetWarp`) direct Stage pin creation, selection, dragging & mesh overlay
        if self.tool == Tool::AssetWarp {
            let allow_delete = !self.blocks_unmodified_shortcuts(ui.ctx());
            for event in &events {
                match *event {
                    egui::Event::Key {
                        key: egui::Key::Delete | egui::Key::Backspace,
                        pressed: true,
                        ..
                    } if allow_delete => {
                        if let Some(pin_id) = self.vector.selected_warp_pin.clone() {
                            let _ = self.remove_asset_warp_pin(&pin_id);
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers,
                    } if canvas_rect.contains(pos) => {
                        let stage_pt = to_stage(pos);
                        let screen_hit_pin = self
                            .asset_warp_stage_pins()
                            .into_iter()
                            .filter_map(|(id, pt, _)| {
                                let d = to_screen(pt).distance(pos);
                                (d <= hit_radius_px).then_some((id, d))
                            })
                            .min_by(|a, b| a.1.total_cmp(&b.1))
                            .map(|(id, _)| id);
                        if let Some(hit_pin_id) = screen_hit_pin {
                            if modifiers.alt {
                                let _ = self.remove_asset_warp_pin(&hit_pin_id);
                            } else {
                                self.history.begin(&self.project);
                                self.vector.selected_warp_pin = Some(hit_pin_id.clone());
                                let element_id = self
                                    .selected_element()
                                    .map(|e| e.id.clone())
                                    .unwrap_or_default();
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::AssetWarpPin {
                                        pin_id: hit_pin_id,
                                        element_id,
                                        created_on_press: false,
                                    },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                            }
                        } else if !modifiers.alt {
                            let before_project = self.project.clone();
                            self.history.begin(&self.project);
                            if let Some(new_pin_id) = self.add_asset_warp_pin_in_place(stage_pt) {
                                let element_id = self
                                    .selected_element()
                                    .map(|e| e.id.clone())
                                    .unwrap_or_default();
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::AssetWarpPin {
                                        pin_id: new_pin_id,
                                        element_id,
                                        created_on_press: true,
                                    },
                                    before_project,
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: true,
                                });
                            } else {
                                self.history.cancel(&mut self.project);
                            }
                        }
                    }
                    egui::Event::PointerMoved(pos) => {
                        let stage_pt = to_stage(pos);
                        let pin_drag = self.vector.live_deform_drag.as_ref().and_then(|d| match &d
                            .kind
                        {
                            StageLiveDeformKind::AssetWarpPin {
                                pin_id,
                                created_on_press,
                                ..
                            } => Some((pin_id.clone(), *created_on_press, d.press_stage)),
                            _ => None,
                        });
                        if let Some((pin_id, created_on_press, press_stage)) = pin_drag {
                            let moved_dist = to_screen(stage_pt).distance(to_screen(press_stage));
                            if !created_on_press || moved_dist > 2.0 {
                                let did_move =
                                    self.apply_asset_warp_pin_in_place(&pin_id, stage_pt);
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.last_stage = stage_pt;
                                    drag.changed |= did_move;
                                }
                            }
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    } => {
                        let is_pin_drag = self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                            matches!(d.kind, StageLiveDeformKind::AssetWarpPin { .. })
                        });
                        if is_pin_drag
                            && let Some(mut drag) = self.vector.live_deform_drag.take()
                            && let StageLiveDeformKind::AssetWarpPin {
                                pin_id,
                                created_on_press,
                                ..
                            } = drag.kind
                        {
                            let stage_pt = to_stage(pos);
                            let moved_dist =
                                to_screen(stage_pt).distance(to_screen(drag.press_stage));
                            if (!created_on_press || moved_dist > 2.0)
                                && (stage_pt[0] - drag.last_stage[0])
                                    .hypot(stage_pt[1] - drag.last_stage[1])
                                    > 1e-4
                            {
                                drag.changed |=
                                    self.apply_asset_warp_pin_in_place(&pin_id, stage_pt);
                            }
                            if drag.changed {
                                self.commit_history();
                            } else {
                                self.history.cancel(&mut self.project);
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.paint_asset_warp_stage_gizmos(painter, origin, mapping);
            return true;
        }

        // 3. IK Bone (`Tool::Bone`) & Bind (`Tool::Bind`) live Stage gizmos and gestures
        if self.tool == Tool::Bone || self.tool == Tool::Bind {
            for event in &events {
                match *event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers,
                    } if canvas_rect.contains(pos) => {
                        let stage_pt = to_stage(pos);
                        if self.tool == Tool::Bone {
                            let poses = self.ik_bone_stage_poses();
                            let screen_bone_hit = poses
                                .iter()
                                .filter_map(|(arm_id, bone_id, _, tail, _)| {
                                    let d = to_screen(*tail).distance(pos);
                                    (d <= hit_radius_px).then_some((
                                        arm_id.clone(),
                                        bone_id.clone(),
                                        d,
                                    ))
                                })
                                .min_by(|a, b| a.2.total_cmp(&b.2))
                                .or_else(|| {
                                    poses
                                        .iter()
                                        .filter_map(|(arm_id, bone_id, head, _, _)| {
                                            let d = to_screen(*head).distance(pos);
                                            (d <= hit_radius_px).then_some((
                                                arm_id.clone(),
                                                bone_id.clone(),
                                                d,
                                            ))
                                        })
                                        .min_by(|a, b| a.2.total_cmp(&b.2))
                                })
                                .or_else(|| {
                                    poses
                                        .into_iter()
                                        .filter_map(|(arm_id, bone_id, head, tail, _)| {
                                            let hs = to_screen(head);
                                            let ts = to_screen(tail);
                                            let v = ts - hs;
                                            let len_sq = v.length_sq();
                                            let t = if len_sq > 1e-6 {
                                                ((pos - hs).dot(v) / len_sq).clamp(0.0, 1.0)
                                            } else {
                                                0.0
                                            };
                                            let d = (hs + v * t).distance(pos);
                                            (d <= hit_radius_px).then_some((arm_id, bone_id, d))
                                        })
                                        .min_by(|a, b| a.2.total_cmp(&b.2))
                                });
                            if let Some((arm_id, bone_id, _)) = screen_bone_hit {
                                self.history.begin(&self.project);
                                self.vector.selected_ik_bone = Some(bone_id.clone());
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::IkBoneEffector {
                                        armature_id: arm_id,
                                        bone_id,
                                    },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                            } else {
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::IkBoneCreate {
                                        start_stage: stage_pt,
                                        current_stage: stage_pt,
                                    },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                            }
                        } else {
                            // Tool::Bind: bind or unbind shape contour points / instances
                            let before_project = self.project.clone();
                            self.history.begin(&self.project);
                            let did_bind =
                                self.apply_bind_stage_point_in_place(stage_pt, modifiers.alt);
                            self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                kind: StageLiveDeformKind::IkBindSweep {
                                    unbind: modifiers.alt,
                                },
                                before_project,
                                press_stage: stage_pt,
                                last_stage: stage_pt,
                                changed: did_bind,
                            });
                        }
                    }
                    egui::Event::PointerMoved(pos) => {
                        let stage_pt = to_stage(pos);
                        let active_drag = self
                            .vector
                            .live_deform_drag
                            .as_ref()
                            .map(|d| (d.kind.clone(), d.press_stage));
                        match active_drag {
                            Some((
                                StageLiveDeformKind::IkBoneEffector {
                                    armature_id,
                                    bone_id,
                                },
                                press_stage,
                            )) if to_screen(stage_pt).distance(to_screen(press_stage)) > 1.0 => {
                                let did_pose = self.apply_ik_bone_effector_in_place(
                                    &armature_id,
                                    &bone_id,
                                    stage_pt,
                                );
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.last_stage = stage_pt;
                                    drag.changed |= did_pose;
                                }
                            }
                            Some((StageLiveDeformKind::IkBoneCreate { start_stage, .. }, _)) => {
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.kind = StageLiveDeformKind::IkBoneCreate {
                                        start_stage,
                                        current_stage: stage_pt,
                                    };
                                    drag.last_stage = stage_pt;
                                }
                            }
                            Some((StageLiveDeformKind::IkBindSweep { unbind }, _)) => {
                                let did_bind =
                                    self.apply_bind_stage_point_in_place(stage_pt, unbind);
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.last_stage = stage_pt;
                                    drag.changed |= did_bind;
                                }
                            }
                            _ => {}
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    } => {
                        let is_ik_drag = self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                            matches!(
                                d.kind,
                                StageLiveDeformKind::IkBoneEffector { .. }
                                    | StageLiveDeformKind::IkBoneCreate { .. }
                                    | StageLiveDeformKind::IkBindSweep { .. }
                            )
                        });
                        if is_ik_drag && let Some(mut drag) = self.vector.live_deform_drag.take() {
                            let stage_pt = to_stage(pos);
                            match drag.kind {
                                StageLiveDeformKind::IkBoneEffector {
                                    armature_id,
                                    bone_id,
                                } => {
                                    if (stage_pt[0] - drag.last_stage[0])
                                        .hypot(stage_pt[1] - drag.last_stage[1])
                                        > 1e-4
                                    {
                                        drag.changed |= self.apply_ik_bone_effector_in_place(
                                            &armature_id,
                                            &bone_id,
                                            stage_pt,
                                        );
                                    }
                                    if drag.changed {
                                        self.commit_history();
                                    } else {
                                        self.history.cancel(&mut self.project);
                                    }
                                }
                                StageLiveDeformKind::IkBoneCreate { start_stage, .. } => {
                                    if pos.distance(to_screen(start_stage)) >= 4.0 {
                                        let _ = self.create_ik_bone_on_stage(start_stage, stage_pt);
                                    }
                                }
                                StageLiveDeformKind::IkBindSweep { .. } => {
                                    if drag.changed {
                                        self.commit_history();
                                    } else {
                                        self.history.cancel(&mut self.project);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.paint_ik_bone_and_bind_stage_gizmos(painter, origin, mapping, to_screen);
            return true;
        }

        false
    }

    pub(super) fn paint_envelope_4x4_stage_gizmo(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        let handles = self.envelope_warp_handles();
        if handles.len() != 16 {
            return;
        }
        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let nf = neoflash_ui::palette(painter.ctx());
        let grid_stroke = Stroke::new(1.0_f32, nf.accent_default);
        for r in 0..4 {
            for c in 0..3 {
                let p0 = to_screen(handles[r * 4 + c].2);
                let p1 = to_screen(handles[r * 4 + c + 1].2);
                crate::theme::stage_gizmo::line_segment(painter, [p0, p1], grid_stroke);
            }
        }
        for c in 0..4 {
            for r in 0..3 {
                let p0 = to_screen(handles[r * 4 + c].2);
                let p1 = to_screen(handles[(r + 1) * 4 + c].2);
                crate::theme::stage_gizmo::line_segment(painter, [p0, p1], grid_stroke);
            }
        }
        for (r, c, pos) in handles {
            let sp = to_screen(pos);
            let is_interior = (1..3).contains(&r) && (1..3).contains(&c);
            if is_interior {
                crate::theme::stage_gizmo::handle_circle(painter, sp, 4.0, nf.accent_default);
            } else {
                let handle_rect = Rect::from_center_size(sp, Vec2::splat(7.0));
                crate::theme::stage_gizmo::handle_rect(
                    painter,
                    handle_rect,
                    1.0,
                    nf.accent_default,
                );
            }
        }
    }

    pub(super) fn paint_perspective_2x2_stage_gizmo(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        let Some(corners) = self.perspective_corners() else {
            return;
        };
        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let nf = neoflash_ui::palette(painter.ctx());
        let pts = corners.map(to_screen);
        let edge_stroke = Stroke::new(1.5_f32, nf.accent_default);
        let diag_stroke = Stroke::new(1.0_f32, nf.guide);
        for i in 0..4 {
            crate::theme::stage_gizmo::line_segment(
                painter,
                [pts[i], pts[(i + 1) % 4]],
                edge_stroke,
            );
        }
        crate::theme::stage_gizmo::line_segment(painter, [pts[0], pts[2]], diag_stroke);
        crate::theme::stage_gizmo::line_segment(painter, [pts[1], pts[3]], diag_stroke);
        for sp in pts {
            let handle_rect = Rect::from_center_size(sp, Vec2::splat(7.0));
            crate::theme::stage_gizmo::handle_rect(painter, handle_rect, 1.0, nf.accent_default);
        }
    }

    pub(super) fn paint_asset_warp_stage_gizmos(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let nf = neoflash_ui::palette(painter.ctx());
        let pins = self.asset_warp_stage_pins();
        if let Some(el) = self.selected_element()
            && let Some(rig) = self
                .symbol()
                .timeline
                .layers
                .get(self.layer)
                .and_then(|l| l.key_at(self.frame))
                .and_then(|k| k.asset_warp(&el.id))
            && let Some(mesh) = neoflash_core::ik_puppet_3d::build_asset_warp_mesh(el, rig)
        {
            let mat = neoflash_core::transform_matrix(el.transform);
            let apply_mat = |v: [f64; 2]| -> [f64; 2] {
                [
                    mat[0] * v[0] + mat[2] * v[1] + mat[4],
                    mat[1] * v[0] + mat[3] * v[1] + mat[5],
                ]
            };
            let mesh_stroke = Stroke::new(1.0_f32, nf.border_subtle);
            for tri in &mesh.triangles {
                let p0 = to_screen(apply_mat(mesh.deformed_vertices[tri[0]]));
                let p1 = to_screen(apply_mat(mesh.deformed_vertices[tri[1]]));
                let p2 = to_screen(apply_mat(mesh.deformed_vertices[tri[2]]));
                painter.line_segment([p0, p1], mesh_stroke);
                painter.line_segment([p1, p2], mesh_stroke);
                painter.line_segment([p2, p0], mesh_stroke);
            }
        }
        let selected_pin = self.vector.selected_warp_pin.as_deref();
        for (id, pos, _kind) in &pins {
            let sp = to_screen(*pos);
            let is_sel = selected_pin == Some(id.as_str());
            let radius = if is_sel { 6.5 } else { 5.0 };
            crate::theme::stage_gizmo::handle_circle(
                painter,
                sp,
                radius,
                crate::theme::stage_gizmo::VANISHING_AND_PIN,
            );
        }
    }

    pub(super) fn paint_ik_bone_and_bind_stage_gizmos(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        to_screen: impl Fn([f64; 2]) -> Pos2,
    ) {
        let nf = neoflash_ui::palette(painter.ctx());
        let selected_bone = self.vector.selected_ik_bone.as_deref();
        let poses = self.ik_bone_stage_poses();
        for (_arm_id, bone_id, head, tail, _angle) in &poses {
            let hs = to_screen(*head);
            let ts = to_screen(*tail);
            let is_sel = selected_bone == Some(bone_id.as_str());
            let stroke = Stroke::new(if is_sel { 2.2_f32 } else { 1.6_f32 }, nf.accent_default);
            let dir = ts - hs;
            let len = dir.length();
            if len > 4.0 {
                let unit = dir / len;
                let perp = Vec2::new(-unit.y, unit.x);
                let wing = (len * 0.14).clamp(3.0, 9.0);
                let mid = hs + dir * 0.25;
                let left = mid + perp * wing;
                let right = mid - perp * wing;
                crate::theme::stage_gizmo::line_segment(painter, [hs, left], stroke);
                crate::theme::stage_gizmo::line_segment(painter, [left, ts], stroke);
                crate::theme::stage_gizmo::line_segment(painter, [ts, right], stroke);
                crate::theme::stage_gizmo::line_segment(painter, [right, hs], stroke);
            } else {
                crate::theme::stage_gizmo::line_segment(painter, [hs, ts], stroke);
            }
            crate::theme::stage_gizmo::handle_circle(painter, hs, 5.0, nf.accent_default);
            crate::theme::stage_gizmo::handle_circle(
                painter,
                ts,
                if is_sel { 5.5 } else { 4.5 },
                crate::theme::stage_gizmo::VANISHING_AND_PIN,
            );
        }

        if let Some(drag) = &self.vector.live_deform_drag
            && let crate::vector::StageLiveDeformKind::IkBoneCreate {
                start_stage,
                current_stage,
            } = drag.kind
        {
            let hs = to_screen(start_stage);
            let ts = to_screen(current_stage);
            let guide_col = crate::theme::stage_gizmo::VANISHING_AND_PIN;
            let preview_stroke = Stroke::new(1.5_f32, guide_col);
            crate::theme::stage_gizmo::line_segment(painter, [hs, ts], preview_stroke);
            crate::theme::stage_gizmo::handle_circle(painter, hs, 4.5, guide_col);
            crate::theme::stage_gizmo::handle_circle(painter, ts, 4.0, guide_col);
        }

        if self.tool == Tool::Bind
            && let Some(el) = self.selected_element()
            && let Some(cmds) = crate::vector::editable_element_commands(el)
                .or_else(|| el.to_path_commands().map(|(c, _)| c))
        {
            let mat = transform_matrix(el.transform);
            let zoom = self.zoom.max(0.01);
            let bound_bone_id =
                selected_bone.or_else(|| poses.first().map(|(_, b, _, _, _)| b.as_str()));
            let bound_indices = bound_bone_id
                .map(|bid| self.bound_vertices_for_bone(&el.id, bid))
                .unwrap_or_default();
            let mut v_idx = 0_usize;
            for cmd in cmds {
                let pt = match cmd {
                    PathCommand::MoveTo { x, y }
                    | PathCommand::LineTo { x, y }
                    | PathCommand::QuadraticTo { x, y, .. }
                    | PathCommand::CubicTo { x, y, .. } => Some(Pos2::new(x as f32, y as f32)),
                    PathCommand::Close => None,
                };
                if let Some(local_pt) = pt {
                    let sp = mapping.edit_to_screen(origin, zoom, affine(mat, local_pt));
                    let is_bound = bound_indices.contains(&v_idx);
                    if is_bound {
                        crate::theme::stage_gizmo::handle_rect(
                            painter,
                            Rect::from_center_size(sp, Vec2::splat(7.0)),
                            1.0,
                            crate::theme::stage_gizmo::VANISHING_AND_PIN,
                        );
                    } else {
                        crate::theme::stage_gizmo::handle_rect(
                            painter,
                            Rect::from_center_size(sp, Vec2::splat(6.0)),
                            1.0,
                            nf.accent_default,
                        );
                    }
                    v_idx += 1;
                }
            }
        }
    }
}

#[allow(dead_code)]
pub(super) fn capture_snapshot_at_frame(
    editor: &Editor,
    tl: &Timeline,
    frame: u32,
    fps: f64,
    label: String,
) -> StageSnapshotAB {
    let mut elements = Vec::new();
    for layer in &tl.layers {
        if layer.properties.role != neoflash_core::LayerRole::Folder
            && layer.properties.role != neoflash_core::LayerRole::Guide
            && neoflash_core::layer_effectively_visible(tl, layer)
            && editor.is_layer_id_effectively_soloed(&layer.id)
        {
            elements.extend(sample_layer_in_at_fps(tl, layer, frame, fps));
        }
    }
    StageSnapshotAB {
        label,
        frame,
        elements,
    }
}

#[allow(dead_code)]
pub(super) fn diff_stage_snapshots(
    a: &StageSnapshotAB,
    b: &StageSnapshotAB,
) -> (Vec<Id>, Vec<Id>, Vec<Id>) {
    let mut only_a = Vec::new();
    let mut only_b = Vec::new();
    let mut modified = Vec::new();
    for el_a in &a.elements {
        if let Some(el_b) = b.elements.iter().find(|e| e.id == el_a.id) {
            if el_a != el_b {
                modified.push(el_a.id.clone());
            }
        } else {
            only_a.push(el_a.id.clone());
        }
    }
    for el_b in &b.elements {
        if !a.elements.iter().any(|e| e.id == el_b.id) {
            only_b.push(el_b.id.clone());
        }
    }
    (only_a, only_b, modified)
}

/// Stage A/B reference comparison mode (`T-233`).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StageAbComparisonMode {
    #[default]
    Off,
    ShowA,
    ShowB,
    SplitVertical,
}

/// Alias for [`StageAbComparisonMode`] (`T-264`).
#[allow(dead_code)]
pub type StageAbMode = StageAbComparisonMode;

#[allow(dead_code)]
#[derive(Clone)]
pub(super) struct StageAbSessionState {
    pub(super) mode: StageAbComparisonMode,
    pub(super) split_ratio: f32,
    pub(super) dragging_split: bool,
    pub(super) snapshot_a: Option<StageSnapshotAB>,
    pub(super) snapshot_b: Option<StageSnapshotAB>,
    pub(super) joint_specs: Vec<IkJointSpec>,
}

impl Default for StageAbSessionState {
    fn default() -> Self {
        Self {
            mode: StageAbComparisonMode::Off,
            split_ratio: 0.5,
            dragging_split: false,
            snapshot_a: None,
            snapshot_b: None,
            joint_specs: Vec::new(),
        }
    }
}

#[allow(dead_code)]
pub(super) static STAGE_AB_SESSIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, StageAbSessionState>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));
