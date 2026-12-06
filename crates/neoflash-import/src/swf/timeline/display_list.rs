//! SWF display-list placement, snapshot timeline reconstruction, and scaling grids.

use super::*;

impl SwfBuilder<'_> {
    pub(super) fn apply_scaling_grids(&mut self) {
        let grids = std::mem::take(&mut self.scaling_grids);
        for (cid, tag_offset, cur_frame, grid_opt) in grids {
            let sym_uid = format!("swf-sym-{cid}");
            let applied = if let Some(grid) = grid_opt
                && grid.iter().all(|v| v.is_finite() && v.abs() <= 1e6)
                && let Some(SwfCharacter::Sprite { symbol_id, .. }) = self.characters.get(&cid)
                && let Some(sym) = self.symbols.iter_mut().find(|s| &s.id == symbol_id)
            {
                sym.set_scale9_grid(Some(grid));
                true
            } else {
                false
            };
            if !applied {
                self.warn_unsupported_tag(
                    "swf_scaling_grid_approximated",
                    78,
                    tag_offset,
                    &sym_uid,
                    cur_frame,
                    "DefineScalingGrid targeted a non-MovieClip character or degenerate rectangle and was skipped.",
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_place_object(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        payload: &[u8],
        root_offset: (f64, f64),
        active_slots: &mut BTreeMap<u16, ActiveSlot>,
        next_span_id: &mut u32,
    ) {
        let mut r = SwfSlice::new(payload);
        if tag_code == 4 {
            let Some(character_id) = r.u16() else { return };
            let Some(depth) = r.u16() else { return };
            let Some(mut matrix) = r.matrix_px() else {
                return;
            };
            matrix[4] += root_offset.0;
            matrix[5] += root_offset.1;
            let (color_transform, alpha) = if r.remaining() > 0 {
                r.cxform(false)
                    .unwrap_or_else(|| (ColorTransform::default(), 1.0))
            } else {
                (ColorTransform::default(), 1.0)
            };
            let span_id = *next_span_id;
            *next_span_id += 1;
            active_slots.insert(
                depth,
                ActiveSlot {
                    span_id,
                    character_id,
                    matrix,
                    color_transform,
                    alpha,
                    ratio: None,
                    name: String::new(),
                    clip_depth: None,
                    visible: true,
                    cache_as_bitmap: false,
                    blend_mode: neoflash_core::BlendMode::Normal,
                    filters: Vec::new(),
                    handlers: Vec::new(),
                },
            );
            return;
        }

        let Some(flags1) = r.u8() else { return };
        let flags2 = if tag_code == 70 {
            r.u8().unwrap_or(0)
        } else {
            0
        };
        let Some(depth) = r.u16() else { return };

        let has_clip_actions = (flags1 & 0x80) != 0;
        let has_clip_depth = (flags1 & 0x40) != 0;
        let has_name = (flags1 & 0x20) != 0;
        let has_ratio = (flags1 & 0x10) != 0;
        let has_cxform = (flags1 & 0x08) != 0;
        let has_matrix = (flags1 & 0x04) != 0;
        let has_character = (flags1 & 0x02) != 0;
        let is_move = (flags1 & 0x01) != 0;

        if tag_code == 70 && ((flags2 & 0x08) != 0 || ((flags2 & 0x10) != 0 && has_character)) {
            let _class_name = r.c_string(self.swf_version);
        }
        let new_char = if has_character { r.u16() } else { None };
        let new_matrix = if has_matrix {
            r.matrix_px().map(|mut m| {
                m[4] += root_offset.0;
                m[5] += root_offset.1;
                m
            })
        } else {
            None
        };
        let new_cxform = if has_cxform { r.cxform(true) } else { None };
        let new_ratio = if has_ratio { r.u16() } else { None };
        let new_name = if has_name {
            r.c_string(self.swf_version).map(|(s, cp)| {
                self.legacy_cp_warned |= cp;
                s
            })
        } else {
            None
        };
        let new_clip_depth = if has_clip_depth { r.u16() } else { None };

        let mut new_visible: Option<bool> = None;
        let mut new_filters: Option<Vec<neoflash_core::FilterSpec>> = None;
        let mut new_blend_mode: Option<neoflash_core::BlendMode> = None;
        let mut new_cache_as_bitmap: Option<bool> = None;
        if tag_code == 70 {
            if (flags2 & 0x01) != 0 {
                let (parsed, unmodeled) = parse_swf_filter_list(&mut r);
                new_filters = Some(parsed);
                if unmodeled {
                    self.warn_filter(tag_code, tag_offset, scope_uid, cur_frame);
                }
            }
            if (flags2 & 0x02) != 0 {
                let blend = r.u8().unwrap_or(0);
                if let Some(bm) = parse_swf_blend_mode(blend) {
                    new_blend_mode = Some(bm);
                } else if blend > 1 {
                    self.warn_blend(tag_code, tag_offset, scope_uid, cur_frame, blend);
                }
            }
            if (flags2 & 0x04) != 0 {
                new_cache_as_bitmap = r.u8().map(|v| v != 0);
            }
            if (flags2 & 0x20) != 0 {
                new_visible = r.u8().map(|v| v != 0);
            }
            if (flags2 & 0x40) != 0 {
                let _bg_rgba = r.rgba();
            }
        }

        let new_handlers = if has_clip_actions {
            let hs = parse_and_decompile_clip_actions(
                &mut r,
                self.swf_version,
                &mut self.legacy_cp_warned,
            );
            for h in &hs {
                self.warn_avm1_sites(
                    tag_code,
                    tag_offset,
                    scope_uid,
                    cur_frame,
                    h.unrecognized_opcodes,
                    &h.unrecognized_sites,
                );
                if h.approximated_event && self.clip_event_warnings < MAX_CATEGORY_WARNINGS {
                    self.clip_event_warnings += 1;
                    self.report.warning(
                        "swf_clip_event_approximated",
                        format!(
                            "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}:depth={depth}",
                            self.location
                        ),
                        "AVM1 clip events without direct runtime equivalents (e.g. initialize, construct, or non-ASCII key codes) were preserved with event-header comments on ObjectScript.",
                    );
                }
            }
            Some(hs)
        } else {
            None
        };

        if is_move && let Some(existing) = active_slots.get_mut(&depth) {
            if let Some(cid) = new_char
                && cid != existing.character_id
            {
                existing.character_id = cid;
                existing.span_id = *next_span_id;
                *next_span_id += 1;
            }
            if let Some(m) = new_matrix {
                existing.matrix = m;
            }
            if let Some((ct, a)) = new_cxform {
                existing.color_transform = ct;
                existing.alpha = a;
            }
            if let Some(rat) = new_ratio {
                existing.ratio = Some(rat);
            }
            if let Some(nm) = new_name {
                existing.name = nm;
            }
            if let Some(cd) = new_clip_depth {
                existing.clip_depth = if cd > 0 { Some(cd) } else { None };
            }
            if let Some(vis) = new_visible {
                existing.visible = vis;
            }
            if let Some(cab) = new_cache_as_bitmap {
                existing.cache_as_bitmap = cab;
            }
            if let Some(bm) = new_blend_mode {
                existing.blend_mode = bm;
            }
            if let Some(fl) = new_filters {
                existing.filters = fl;
            }
            if let Some(hs) = new_handlers {
                existing.handlers = hs;
            }
            return;
        }

        let Some(character_id) = new_char else {
            return;
        };
        let matrix = new_matrix.unwrap_or([1.0, 0.0, 0.0, 1.0, root_offset.0, root_offset.1]);
        let (color_transform, alpha) =
            new_cxform.unwrap_or_else(|| (ColorTransform::default(), 1.0));
        let span_id = *next_span_id;
        *next_span_id += 1;
        active_slots.insert(
            depth,
            ActiveSlot {
                span_id,
                character_id,
                matrix,
                color_transform,
                alpha,
                ratio: new_ratio,
                name: new_name.unwrap_or_default(),
                clip_depth: new_clip_depth.filter(|&cd| cd > 0),
                visible: new_visible.unwrap_or(true),
                cache_as_bitmap: new_cache_as_bitmap.unwrap_or(false),
                blend_mode: new_blend_mode.unwrap_or(neoflash_core::BlendMode::Normal),
                filters: new_filters.unwrap_or_default(),
                handlers: new_handlers.unwrap_or_default(),
            },
        );
    }

    pub(super) fn build_timeline_from_snapshots(
        &mut self,
        sym_uid: &str,
        snapshots: &[FrameSnapshot],
        is_button: bool,
    ) -> (Timeline, bool) {
        let frame_count = if is_button {
            4u32
        } else {
            (snapshots.len() as u32).max(1)
        };
        let mut all_depths = std::collections::BTreeSet::new();
        for snap in snapshots {
            for &d in snap.slots.keys() {
                all_depths.insert(d);
            }
        }

        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
        enum DepthTrackKind {
            Mask,
            Normal,
            MaskedBy(u16),
        }

        let mut per_frame_roles: Vec<BTreeMap<u16, DepthTrackKind>> =
            vec![BTreeMap::new(); snapshots.len()];
        let mut approx_nonvec_or_nested: std::collections::BTreeSet<u16> =
            std::collections::BTreeSet::new();
        let mut approx_empty_range: BTreeMap<u16, u16> = BTreeMap::new();

        if !is_button {
            let mut mask_has_any_target: std::collections::BTreeSet<u16> =
                std::collections::BTreeSet::new();
            let mut mask_first_clip_end: BTreeMap<u16, u16> = BTreeMap::new();

            for (f_idx, snap) in snapshots.iter().enumerate() {
                let mut active_mask: Option<(u16, u16)> = None;
                for (&depth, slot) in &snap.slots {
                    if active_mask.is_some_and(|(_, clip_end)| depth > clip_end) {
                        active_mask = None;
                    }
                    if let Some((m_depth, _)) = active_mask {
                        if slot.clip_depth.is_some() {
                            approx_nonvec_or_nested.insert(depth);
                        }
                        per_frame_roles[f_idx].insert(depth, DepthTrackKind::MaskedBy(m_depth));
                        mask_has_any_target.insert(m_depth);
                    } else if let Some(clip_end) = slot.clip_depth {
                        if clip_end <= depth || !self.slot_is_pure_vector(slot) {
                            approx_nonvec_or_nested.insert(depth);
                            per_frame_roles[f_idx].insert(depth, DepthTrackKind::Normal);
                        } else {
                            per_frame_roles[f_idx].insert(depth, DepthTrackKind::Mask);
                            mask_first_clip_end.entry(depth).or_insert(clip_end);
                            active_mask = Some((depth, clip_end));
                        }
                    } else {
                        per_frame_roles[f_idx].insert(depth, DepthTrackKind::Normal);
                    }
                }
            }

            for (&m_depth, &clip_end) in &mask_first_clip_end {
                if !mask_has_any_target.contains(&m_depth) {
                    approx_empty_range.insert(m_depth, clip_end);
                    for roles in &mut per_frame_roles {
                        if roles.get(&m_depth) == Some(&DepthTrackKind::Mask) {
                            roles.insert(m_depth, DepthTrackKind::Normal);
                        }
                    }
                }
            }
        }

        let mut layers: Vec<Layer> = Vec::new();
        let mut all_layers_pure_vector = true;

        for &depth in &all_depths {
            let mut track_kinds: Vec<DepthTrackKind> = Vec::new();
            if is_button {
                track_kinds.push(DepthTrackKind::Normal);
            } else {
                for (f_idx, snap) in snapshots.iter().enumerate() {
                    if snap.slots.contains_key(&depth) {
                        let kind = per_frame_roles[f_idx]
                            .get(&depth)
                            .copied()
                            .unwrap_or(DepthTrackKind::Normal);
                        if !track_kinds.contains(&kind) {
                            track_kinds.push(kind);
                        }
                    }
                }
                if track_kinds.is_empty() {
                    track_kinds.push(DepthTrackKind::Normal);
                }
                // Keep `Mask` first, then `MaskedBy(...)`, then `Normal` so canonical layer IDs
                // stay stable and split masked sub-layers remain adjacent to their mask layer.
                track_kinds.sort_by_key(|k| match k {
                    DepthTrackKind::Mask => (0u8, 0u16),
                    DepthTrackKind::MaskedBy(m) => (1u8, *m),
                    DepthTrackKind::Normal => (2u8, 0u16),
                });
            }

            let multi_track = track_kinds.len() > 1;
            for (tk_idx, &track_kind) in track_kinds.iter().enumerate() {
                let layer_id = if !multi_track || tk_idx == 0 {
                    format!("{sym_uid}-d{depth}")
                } else {
                    match track_kind {
                        DepthTrackKind::Mask => format!("{sym_uid}-d{depth}-mask"),
                        DepthTrackKind::Normal => format!("{sym_uid}-d{depth}-normal"),
                        DepthTrackKind::MaskedBy(m_depth) => {
                            format!("{sym_uid}-d{depth}-m{m_depth}")
                        }
                    }
                };

                let mut keyframes: Vec<Keyframe> = Vec::new();
                let mut prev_slot: Option<&ActiveSlot> = None;
                let mut pending_video_spans: Vec<(usize, Id, u32, u16)> = Vec::new();

                for (f_idx, snap) in snapshots.iter().enumerate() {
                    let frame = f_idx as u32;
                    let cur_slot = snap.slots.get(&depth).filter(|_| {
                        is_button
                            || per_frame_roles[f_idx]
                                .get(&depth)
                                .copied()
                                .unwrap_or(DepthTrackKind::Normal)
                                == track_kind
                    });
                    let unchanged = match (prev_slot, cur_slot) {
                        (None, None) => frame > 0,
                        (Some(a), Some(b)) => {
                            a.same_visual_state(b)
                                || (!is_button
                                    && matches!(
                                        self.characters.get(&b.character_id),
                                        Some(SwfCharacter::InlineVideo { .. })
                                    )
                                    && a.same_visual_state_ignoring_ratio(b)
                                    && b.ratio == Some(a.ratio.unwrap_or(0).saturating_add(1)))
                        }
                        _ => false,
                    };
                    if unchanged {
                        prev_slot = cur_slot;
                        continue;
                    }
                    prev_slot = cur_slot;

                    let mut elements = Vec::new();
                    let mut video_meta: Option<(Id, u32, u16)> = None;
                    if let Some(slot) = cur_slot
                        && self.total_elements < MAX_AUTHORED_ELEMENTS
                        && let Some((el, el_vec)) = self.instantiate_slot_with_layer_id(
                            sym_uid, &layer_id, depth, slot, is_button,
                        )
                    {
                        if !el_vec {
                            all_layers_pure_vector = false;
                        }
                        if matches!(el.kind, ElementKind::Video { .. })
                            && let Some(SwfCharacter::InlineVideo {
                                resource_id: Some(res_id),
                                stream_frame_count,
                                ..
                            }) = self.characters.get(&slot.character_id)
                        {
                            video_meta = Some((
                                res_id.clone(),
                                *stream_frame_count,
                                slot.ratio.unwrap_or(0),
                            ));
                        }
                        self.total_elements += 1;
                        elements.push(el);
                    }

                    let kf_idx = keyframes.len();
                    keyframes.push(Keyframe {
                        frame,
                        elements,
                        tween: None,
                        label: String::new(),
                        ..Default::default()
                    });
                    if let Some((res_id, stream_frames, start_ratio)) = video_meta {
                        pending_video_spans.push((kf_idx, res_id, stream_frames, start_ratio));
                    }
                }

                if keyframes.is_empty() {
                    keyframes.push(Keyframe {
                        frame: 0,
                        ..Default::default()
                    });
                }

                // Connect consecutive 1-frame step poses of the same continuous symbol instance with Classic tweens
                // and collapse smooth linear/eased runs into start + end keyframes with recovered Easing.
                if !is_button {
                    recover_classic_tween_spans(&mut keyframes);
                    let safe_fps = self.fps_f64.max(1.0);
                    for (kf_idx, res_id, stream_frames, start_ratio) in pending_video_spans {
                        if let Some(kf) = keyframes.get(kf_idx) {
                            let kf_frame = kf.frame;
                            let end_frame = keyframes
                                .get(kf_idx + 1)
                                .map_or(frame_count, |next| next.frame);
                            let span_frames = end_frame.saturating_sub(kf_frame).max(1);
                            let in_ms = ((f64::from(start_ratio) * 1000.0) / safe_fps)
                                .round()
                                .clamp(0.0, f64::from(u32::MAX - 1))
                                as u32;
                            let avail_frames =
                                stream_frames.saturating_sub(u32::from(start_ratio)).max(1);
                            let played_frames = span_frames.min(avail_frames).max(1);
                            let raw_out_ms =
                                ((f64::from(u32::from(start_ratio).saturating_add(played_frames))
                                    * 1000.0)
                                    / safe_fps)
                                    .round()
                                    .clamp(1.0, f64::from(u32::MAX))
                                    as u32;
                            let out_ms = raw_out_ms.max(in_ms.saturating_add(1));
                            keyframes[kf_idx].video = Some(
                                TimelineVideoSpan::embedded(res_id)
                                    .with_trim_ms(in_ms, Some(out_ms)),
                            );
                        }
                    }
                }

                let mut properties = LayerProperties::default();
                match track_kind {
                    DepthTrackKind::Mask => {
                        properties.role = LayerRole::Mask;
                    }
                    DepthTrackKind::MaskedBy(m_depth) => {
                        properties.mask = Some(format!("{sym_uid}-d{m_depth}"));
                    }
                    DepthTrackKind::Normal => {}
                }

                let layer_idx = layers.len();
                layers.push(Layer {
                    id: layer_id,
                    name: format!("Layer {}", layer_idx + 1),
                    visible: true,
                    locked: false,
                    keyframes,
                    properties,
                });
            }
        }

        if !is_button {
            for &mask_depth in &approx_nonvec_or_nested {
                self.report.warning(
                    "swf_mask_approximated",
                    format!("{}#{sym_uid}:depth-{mask_depth}", self.location),
                    "Non-vector or nested SWF clip_depth mask imported as a normal layer to satisfy authored mask constraints.",
                );
            }
            for (&mask_depth, &clip_end) in &approx_empty_range {
                if !approx_nonvec_or_nested.contains(&mask_depth) {
                    self.report.warning(
                        "swf_mask_approximated",
                        format!("{}#{sym_uid}:depth-{mask_depth}", self.location),
                        format!(
                            "Empty SWF clip_depth range ({mask_depth}..={clip_end}) matched no unmasked layers and was imported as a normal layer."
                        ),
                    );
                }
            }
        }

        // Dedicated Sound layers for timeline/button sounds
        let max_simultaneous_sounds = snapshots.iter().map(|s| s.sounds.len()).max().unwrap_or(0);
        for track in 0..max_simultaneous_sounds {
            let mut skeys = Vec::new();
            for (f_idx, snap) in snapshots.iter().enumerate() {
                if let Some(fs) = snap.sounds.get(track) {
                    skeys.push(Keyframe {
                        frame: f_idx as u32,
                        sound: Some(fs.clone()),
                        ..Default::default()
                    });
                }
            }
            if !skeys.is_empty() {
                if skeys[0].frame != 0 {
                    skeys.insert(
                        0,
                        Keyframe {
                            frame: 0,
                            ..Default::default()
                        },
                    );
                }
                layers.push(Layer {
                    id: format!("{sym_uid}-sound-{}", track + 1),
                    name: if track == 0 {
                        "Sound".into()
                    } else {
                        format!("Sound {}", track + 1)
                    },
                    visible: true,
                    locked: false,
                    keyframes: skeys,
                    properties: LayerProperties::default(),
                });
            }
        }

        if !is_button {
            let (label_layers, _) = neoflash_core::swf_label_layers(
                &format!("{sym_uid}-labels"),
                snapshots
                    .iter()
                    .enumerate()
                    .map(|(frame, snapshot)| (frame as u32, snapshot.labels.as_slice())),
                usize::MAX,
            );
            layers.extend(label_layers);
        }

        if layers.is_empty() {
            layers.push(Layer {
                id: format!("{sym_uid}-layer-1"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    ..Default::default()
                }],
                properties: LayerProperties::default(),
            });
        }

        // Frame scripts
        let pre_place_layer_id = if !is_button
            && snapshots
                .iter()
                .any(|snap| !snap.actions.is_empty() && snap.actions_before_place)
        {
            let aid = format!("{sym_uid}-actions-top");
            layers.push(Layer {
                id: aid.clone(),
                name: "Actions".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    ..Default::default()
                }],
                properties: LayerProperties::default(),
            });
            Some(aid)
        } else {
            None
        };
        let mut scripts = Vec::new();
        if !is_button {
            let lang = script_language_for_swf(self.swf_version);
            for (f_idx, snap) in snapshots.iter().enumerate() {
                if !snap.actions.is_empty() {
                    let source = snap.actions.join("\n\n");
                    if !source.trim().is_empty() {
                        scripts.push(FrameScript {
                            layer: if snap.actions_before_place {
                                pre_place_layer_id.clone()
                            } else {
                                None
                            },
                            frame: f_idx as u32,
                            script: Script {
                                language: lang,
                                source,
                            },
                        });
                    }
                }
            }
        }

        (
            Timeline {
                frame_count,
                layers,
                scripts,
                guides: Vec::new(),
            },
            all_layers_pure_vector,
        )
    }

    pub(super) fn slot_is_pure_vector(&self, slot: &ActiveSlot) -> bool {
        if Transform::from_matrix(slot.matrix).is_none() {
            return false;
        }
        match self.characters.get(&slot.character_id) {
            Some(SwfCharacter::InlineText { .. } | SwfCharacter::InlineVideo { .. }) => false,
            Some(SwfCharacter::GraphicSymbol { is_pure_vector, .. })
            | Some(SwfCharacter::Button { is_pure_vector, .. })
            | Some(SwfCharacter::Sprite { is_pure_vector, .. }) => *is_pure_vector,
            None => false,
        }
    }

    pub(super) fn instantiate_slot_with_layer_id(
        &mut self,
        sym_uid: &str,
        layer_id: &str,
        depth: u16,
        slot: &ActiveSlot,
        _is_button: bool,
    ) -> Option<(Element, bool)> {
        let mut transform = Transform::from_matrix(slot.matrix)?;
        transform.color_transform = slot.color_transform;
        transform.alpha = if slot.visible {
            slot.alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let elem_id = format!("swf-el-{layer_id}-s{}", slot.span_id);
        let mut scripts: Vec<ObjectScript> =
            slot.handlers.iter().map(|h| h.script.clone()).collect();
        let filters = slot.filters.clone();
        let blend_mode = slot.blend_mode;
        let cache_as_bitmap = slot.cache_as_bitmap;

        if !self.characters.contains_key(&slot.character_id) {
            if self
                .missing_char_warned
                .insert((sym_uid.to_owned(), depth, slot.character_id))
            {
                self.report.warning(
                    "swf_missing_character",
                    format!("{}#{sym_uid}:depth-{depth}", self.location),
                    format!(
                        "SWF display placement at depth {depth} references undefined character ID {} and was skipped.",
                        slot.character_id
                    ),
                );
            }
            return None;
        }

        match self.characters.get(&slot.character_id)? {
            SwfCharacter::InlineText {
                element,
                fallback_symbol_id,
            } => {
                // Compose placement matrix with the TextBox's local transform so text sits directly on the timeline!
                // Multiply placement alpha with local TextColor alpha so non-opaque DefineText2/DefineEditText alpha is preserved.
                let composed = mul_matrix(slot.matrix, transform_to_matrix(element.transform));
                if scripts.is_empty()
                    && let Some(mut tf) = Transform::from_matrix(composed)
                {
                    let local_alpha = element.transform.alpha.clamp(0.0, 1.0);
                    let mut ct = slot.color_transform;
                    if ct.offsets[3] != 0.0 {
                        ct.multipliers[3] = (ct.multipliers[3] * local_alpha).clamp(-1e4, 1e4);
                        tf.alpha = transform.alpha;
                    } else {
                        tf.alpha = if slot.visible {
                            (slot.alpha * local_alpha).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                    }
                    tf.color_transform = ct;
                    let name = if !slot.name.is_empty() {
                        slot.name.clone()
                    } else {
                        element.name.clone()
                    };
                    Some((
                        Element {
                            id: elem_id,
                            name,
                            transform: tf,
                            kind: element.kind.clone(),
                            scripts,
                            visible: slot.visible,
                            cache_as_bitmap,
                            blend_mode,
                            filters,
                            ..Element::default()
                        },
                        false,
                    ))
                } else {
                    fallback_symbol_id.as_ref().map(|fb| {
                        (
                            Element {
                                id: elem_id,
                                name: slot.name.clone(),
                                transform,
                                kind: ElementKind::Instance {
                                    symbol_id: fb.clone(),
                                    playback: InstancePlayback::SingleFrame(0),
                                },
                                scripts,
                                visible: slot.visible,
                                cache_as_bitmap,
                                blend_mode,
                                filters,
                                ..Element::default()
                            },
                            false,
                        )
                    })
                }
            }
            SwfCharacter::InlineVideo {
                width,
                height,
                fallback_symbol_id,
                ..
            } => {
                if scripts.is_empty() {
                    Some((
                        Element {
                            id: elem_id,
                            name: slot.name.clone(),
                            transform,
                            kind: ElementKind::Video {
                                width: *width,
                                height: *height,
                            },
                            scripts,
                            visible: slot.visible,
                            cache_as_bitmap,
                            blend_mode,
                            filters,
                            ..Element::default()
                        },
                        false,
                    ))
                } else {
                    Some((
                        Element {
                            id: elem_id,
                            name: slot.name.clone(),
                            transform,
                            kind: ElementKind::Instance {
                                symbol_id: fallback_symbol_id.clone(),
                                playback: InstancePlayback::Independent,
                            },
                            scripts,
                            visible: slot.visible,
                            cache_as_bitmap,
                            blend_mode,
                            filters,
                            ..Element::default()
                        },
                        false,
                    ))
                }
            }
            SwfCharacter::GraphicSymbol {
                symbol_id,
                is_morph,
                is_pure_vector,
            } => {
                let playback = if *is_morph {
                    let r = u32::from(slot.ratio.unwrap_or(0));
                    let morph_frame = ((r * 100 + 32767) / 65535).min(100);
                    InstancePlayback::SingleFrame(morph_frame)
                } else {
                    InstancePlayback::SingleFrame(0)
                };
                Some((
                    Element {
                        id: elem_id,
                        name: slot.name.clone(),
                        transform,
                        kind: ElementKind::Instance {
                            symbol_id: symbol_id.clone(),
                            playback,
                        },
                        scripts,
                        visible: slot.visible,
                        cache_as_bitmap,
                        blend_mode,
                        filters,
                        ..Element::default()
                    },
                    *is_pure_vector,
                ))
            }
            SwfCharacter::Button {
                symbol_id,
                tag_code,
                tag_offset,
                instance_scripts,
                is_pure_vector,
            } => {
                let btn_tag = *tag_code;
                let btn_off = *tag_offset;
                let btn_sym = symbol_id.clone();
                let btn_pure = *is_pure_vector;
                let btn_handlers = instance_scripts.clone();
                for h in &btn_handlers {
                    if h.approximated_event && self.clip_event_warnings < MAX_CATEGORY_WARNINGS {
                        self.clip_event_warnings += 1;
                        self.report.warning(
                            "swf_clip_event_approximated",
                            format!(
                                "{}#tag={btn_tag}@{btn_off}:symbol={sym_uid}:depth={depth}",
                                self.location
                            ),
                            "Non-core AVM1 clip/button events (e.g. rollOver, keyPress, mouseMove) were preserved with event-header comments on ObjectScript.",
                        );
                    }
                    scripts.push(h.script.clone());
                }
                Some((
                    Element {
                        id: elem_id,
                        name: slot.name.clone(),
                        transform,
                        kind: ElementKind::Instance {
                            symbol_id: btn_sym,
                            playback: InstancePlayback::Independent,
                        },
                        scripts,
                        visible: slot.visible,
                        cache_as_bitmap,
                        blend_mode,
                        filters,
                        ..Element::default()
                    },
                    btn_pure,
                ))
            }
            SwfCharacter::Sprite {
                symbol_id,
                is_pure_vector,
            } => Some((
                Element {
                    id: elem_id,
                    name: slot.name.clone(),
                    transform,
                    kind: ElementKind::Instance {
                        symbol_id: symbol_id.clone(),
                        playback: InstancePlayback::Independent,
                    },
                    scripts,
                    visible: slot.visible,
                    cache_as_bitmap,
                    blend_mode,
                    filters,
                    ..Element::default()
                },
                *is_pure_vector,
            )),
        }
    }

    pub(super) fn warn_filter(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
    ) {
        if self.filter_warnings < MAX_CATEGORY_WARNINGS {
            self.filter_warnings += 1;
            self.report.warning(
                "swf_filter_approximated",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                    self.location
                ),
                "Unrecognized, truncated, or over-budget (>16) SWF filter entry skipped; recognized filters were preserved.",
            );
        }
    }

    pub(super) fn warn_blend(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        blend: u8,
    ) {
        if self.blend_warnings < MAX_CATEGORY_WARNINGS {
            self.blend_warnings += 1;
            self.report.warning(
                "swf_blend_mode_approximated",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                    self.location
                ),
                format!("Unrecognized SWF blend mode code {blend} approximated as Normal."),
            );
        }
    }

    pub(super) fn warn_avm1_sites(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        unrec_count: usize,
        sites: &[(usize, u8)],
    ) {
        if unrec_count == 0 {
            return;
        }
        if sites.is_empty() {
            if self.avm1_warnings < MAX_CATEGORY_WARNINGS {
                self.avm1_warnings += 1;
                self.report.warning(
                    "swf_avm1_partial",
                    format!(
                        "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                        self.location
                    ),
                    format!(
                        "{unrec_count} unrecognized AVM1 action opcode(s) were preserved as diagnostic comments."
                    ),
                );
            }
            return;
        }
        for &(bc_off, op) in sites {
            if self.avm1_warnings >= MAX_CATEGORY_WARNINGS {
                break;
            }
            self.avm1_warnings += 1;
            self.report.warning(
                "swf_avm1_partial",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}:offset=0x{bc_off:x}",
                    self.location
                ),
                format!(
                    "Unrecognized AVM1 action opcode 0x{op:02x} at offset 0x{bc_off:x} preserved as diagnostic comment."
                ),
            );
        }
    }

    pub(super) fn warn_avm2_sites(
        &mut self,
        tag_code: u16,
        tag_offset: usize,
        cur_frame: usize,
        abc_name: &str,
        unrec_count: usize,
        sites: &[(String, usize, usize, u8)],
    ) {
        if unrec_count == 0 {
            return;
        }
        if sites.is_empty() {
            if self.avm2_warnings < MAX_CATEGORY_WARNINGS {
                self.avm2_warnings += 1;
                let sym = if abc_name.is_empty() {
                    "root"
                } else {
                    abc_name
                };
                self.report.warning(
                    "swf_avm2_partial",
                    format!(
                        "{}#tag={tag_code}@{tag_offset}:symbol={sym}:frame={cur_frame}",
                        self.location
                    ),
                    format!(
                        "{unrec_count} unrecognized AVM2 bytecode instruction(s) stopped method body decoding early."
                    ),
                );
            }
            return;
        }
        for (owner, midx, bc_off, op) in sites {
            if self.avm2_warnings >= MAX_CATEGORY_WARNINGS {
                break;
            }
            self.avm2_warnings += 1;
            self.report.warning(
                "swf_avm2_partial",
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={owner}:method={midx}:frame={cur_frame}:offset=0x{bc_off:x}",
                    self.location
                ),
                format!(
                    "Unrecognized AVM2 ABC opcode 0x{op:02x} in {owner} (method #{midx}, offset 0x{bc_off:x}) stopped method body decoding early."
                ),
            );
        }
    }

    pub(super) fn warn_unsupported_tag(
        &mut self,
        code: &str,
        tag_code: u16,
        tag_offset: usize,
        scope_uid: &str,
        cur_frame: usize,
        message: &str,
    ) {
        if self.unsupported_tag_warnings < MAX_CATEGORY_WARNINGS {
            self.unsupported_tag_warnings += 1;
            self.report.warning(
                code,
                format!(
                    "{}#tag={tag_code}@{tag_offset}:symbol={scope_uid}:frame={cur_frame}",
                    self.location
                ),
                message.to_owned(),
            );
        }
    }
}
