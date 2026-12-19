//! SWF character dictionary & timeline display-list compiler (`SwfDictionaryCompiler`).

use super::*;

pub(super) struct SwfDictionaryCompiler<'a> {
    pub(super) project: &'a Project,
    pub(super) options: &'a SwfPublishOptions,
    pub(super) next_char_id: u32,
    pub(super) dictionary_overflow: bool,
    pub(super) root_tags: SwfBitWriter,
    pub(super) bitmap_ids: BTreeMap<String, u16>,
    pub(super) bitmap_meta: BTreeMap<String, (u32, u32, Option<bool>)>,
    pub(super) bitmap_quad_ids: BTreeMap<(String, u32, u32, bool), u16>,
    pub(super) sound_ids: BTreeMap<String, u16>,
    pub(super) sound_durations_44: BTreeMap<String, u64>,
    pub(super) stream_sounds: BTreeMap<String, PreparedSwfStreamSound>,
    pub(super) font_tables: BTreeMap<text::Face, SwfFont3Table>,
    pub(super) font_usage: ProjectFont3Usage,
    pub(super) outline_fonts: SwfOutlineFonts,
    pub(super) shape_characters: HashMap<[u8; 32], u16>,
    pub(super) anonymous_sprites: HashMap<(u16, [u8; 32]), u16>,
    pub(super) symbol_char_ids: BTreeMap<String, u16>,
    pub(super) button_variant_ids: BTreeMap<(String, String), u16>,
    pub(super) sprite_variant_ids: BTreeMap<String, u16>,
    pub(super) graphic_frame_ids: BTreeMap<(String, u32), u16>,
    pub(super) graphic_compile_stack: BTreeSet<(String, u32)>,
    pub(super) avm1_exports: Vec<(u16, String)>,
    pub(super) embedded_video: HashMap<String, embedded_video::VideoCharacter>,
    pub(super) video_players: HashMap<String, video::Component>,
    pub(super) avm2_symbol_classes: Vec<(u16, String)>,
    pub(super) avm2_symbol_kinds: BTreeMap<String, SymbolKind>,
    pub(super) avm2_symbol_frame_scripts: BTreeMap<String, Vec<(u32, String)>>,
    pub(super) avm2_anon_symbol_scripts: Vec<(u16, Vec<(u32, String)>)>,
    pub(super) avm2_classes: Vec<AbcClassSpec>,
}

pub(super) fn element_character_key(
    element: &Element,
    fill: Option<&neoflash_core::AuthoredBitmapFill>,
) -> Option<[u8; 32]> {
    let paint = fill.map(|f| (&f.resource_id, f.matrix, f.repeat, f.smoothing));
    let has_inst_name = !element.name.trim().is_empty();
    serde_json::to_vec(&(
        &element.kind,
        &element.transform.primitive,
        has_inst_name,
        paint,
    ))
    .ok()
    .map(|bytes| crate::sha256_bytes(&bytes))
}

pub(super) fn button_scripts_variant_key(scripts: &[ObjectScript]) -> String {
    if scripts.is_empty() {
        String::new()
    } else {
        serde_json::to_string(scripts).unwrap_or_default()
    }
}

// Layer blends are group operations. Preflight permits a non-normal one
// here only when its whole group is a single placement.
fn placement_blend(layer: &Layer, element: &Element) -> BlendMode {
    if element.blend_mode.is_normal() {
        layer.properties.blend_mode
    } else {
        element.blend_mode
    }
}

// Button records and native morphs bypass sample_layer_in, which already
// appends enabled layer filters after the element filters on normal frames.
fn unsampled_filters(layer: &Layer, element: &Element) -> Vec<FilterSpec> {
    element
        .filters
        .iter()
        .chain(&layer.properties.filters)
        .filter(|filter| filter.is_enabled())
        .cloned()
        .collect()
}

pub(super) fn collect_expanded_as3_frame_scripts(
    project: &Project,
    timeline: &Timeline,
) -> Result<Vec<(u32, String)>, ExportError> {
    let mut frames: BTreeSet<u32> = timeline
        .scripts
        .iter()
        .filter(|fs| fs.script.language == ScriptLanguage::ActionScript3)
        .map(|fs| fs.frame)
        .collect();
    let mut scripts_by_frame: BTreeMap<u32, String> = BTreeMap::new();
    for frame in std::mem::take(&mut frames) {
        for fs in timeline.ordered_frame_scripts(frame) {
            if fs.script.language == ScriptLanguage::ActionScript3 {
                let expanded =
                    expand_swf_includes(project, fs.script.language, "", &fs.script.source)
                        .map_err(|err| {
                            ExportError::Options(format!(
                                "Frame {} AS3 include failed: {err}",
                                fs.frame + 1
                            ))
                        })?;
                scripts_by_frame
                    .entry(fs.frame)
                    .and_modify(|existing| {
                        if !existing.ends_with('\n') {
                            existing.push('\n');
                        }
                        existing.push_str(&expanded);
                    })
                    .or_insert(expanded);
            }
        }
    }
    Ok(scripts_by_frame.into_iter().collect())
}

pub(super) fn spec_qname(spec: &AbcClassSpec) -> String {
    if spec.pkg.is_empty() {
        spec.class_name.clone()
    } else {
        format!("{}.{}", spec.pkg, spec.class_name)
    }
}

fn swf_instance_frame_from_age(playback: InstancePlayback, age: u32, frame_count: u32) -> u32 {
    let count = frame_count.max(1);
    match playback {
        InstancePlayback::Independent | InstancePlayback::Loop => age % count,
        InstancePlayback::LoopFrom(start) => age.saturating_add(start) % count,
        InstancePlayback::PlayOnce => age.min(count - 1),
        InstancePlayback::PlayOnceFrom(start) => age.saturating_add(start).min(count - 1),
        InstancePlayback::SingleFrame(frame) => frame.min(count - 1),
    }
}

fn layer_syncs_symbol_at_frame(
    layer: &Layer,
    active_k_idx: Option<usize>,
    element_id: &str,
) -> bool {
    let Some(k_idx) = active_k_idx else {
        return false;
    };
    let kf = &layer.keyframes[k_idx];
    if kf.keyed_properties.is_some() || (kf.tween.is_some() && kf.tween_kind == TweenKind::Motion) {
        let Some(span_start) = layer.keyframes[..=k_idx]
            .iter()
            .rfind(|k| k.keyed_properties.is_none())
        else {
            return false;
        };
        if span_start.tween.is_none() || span_start.tween_kind != TweenKind::Motion {
            return false;
        }
        if span_start.motion_tracks.is_empty() {
            span_start.sync_symbols
        } else {
            span_start.motion_sync_symbols_for(element_id)
        }
    } else {
        kf.tween.is_some() && kf.tween_kind == TweenKind::Classic && kf.sync_symbols
    }
}

pub(super) fn samples_movie_clip(
    layer: &Layer,
    key: Option<usize>,
    element: &Element,
    playback: InstancePlayback,
) -> bool {
    // A tween can synchronize the artwork of a Graphic without taking
    // ownership of an independent MovieClip's playhead, events or scripts.
    (playback != InstancePlayback::Independent
        && layer_syncs_symbol_at_frame(layer, key, &element.id))
        || matches!(
            playback,
            InstancePlayback::SingleFrame(_)
                | InstancePlayback::PlayOnce
                | InstancePlayback::PlayOnceFrom(_)
        )
}

impl<'a> SwfDictionaryCompiler<'a> {
    pub(super) fn new(project: &'a Project, options: &'a SwfPublishOptions) -> Self {
        Self {
            project,
            options,
            next_char_id: 1,
            dictionary_overflow: false,
            root_tags: SwfBitWriter::new(),
            bitmap_ids: BTreeMap::new(),
            bitmap_meta: BTreeMap::new(),
            bitmap_quad_ids: BTreeMap::new(),
            sound_ids: BTreeMap::new(),
            sound_durations_44: BTreeMap::new(),
            stream_sounds: BTreeMap::new(),
            font_tables: BTreeMap::new(),
            font_usage: collect_project_font3_usage(project, options),
            outline_fonts: SwfOutlineFonts::default(),
            shape_characters: HashMap::new(),
            anonymous_sprites: HashMap::new(),
            symbol_char_ids: BTreeMap::new(),
            button_variant_ids: BTreeMap::new(),
            sprite_variant_ids: BTreeMap::new(),
            graphic_frame_ids: BTreeMap::new(),
            graphic_compile_stack: BTreeSet::new(),
            avm1_exports: Vec::new(),
            embedded_video: HashMap::new(),
            video_players: HashMap::new(),
            avm2_symbol_classes: Vec::new(),
            avm2_symbol_kinds: BTreeMap::new(),
            avm2_symbol_frame_scripts: BTreeMap::new(),
            avm2_anon_symbol_scripts: Vec::new(),
            avm2_classes: Vec::new(),
        }
    }

    pub(super) fn alloc_char_id(&mut self) -> u16 {
        if self.next_char_id > u32::from(u16::MAX) {
            self.dictionary_overflow = true;
            return 0;
        }
        let id = self.next_char_id as u16;
        self.next_char_id += 1;
        id
    }

    pub(super) fn ensure_media_resources(&mut self) -> Result<(), ExportError> {
        let (used_bitmaps, used_sounds, avm1_linked_resources) =
            used_swf_media_resources(self.project, self.options);
        for res in &self.project.resources {
            if !used_bitmaps.contains(&res.id) && !used_sounds.contains_key(&res.id) {
                continue;
            }
            let raw = res.decoded_slice().map_err(|error| {
                ExportError::Options(format!("Cannot read SWF media '{}': {error}", res.path))
            })?;
            if used_bitmaps.contains(&res.id) {
                let bid = self.alloc_char_id();
                let image = res
                    .decode_image()
                    .map_err(|e| ExportError::Options(e.to_string()))?;
                let encoding = jpeg::encoding(res, &self.options.movie);
                if matches!(encoding, jpeg::Encoding::Lossless) {
                    let payload =
                        build_define_bits_lossless2_payload(bid, &image).ok_or_else(|| {
                            ExportError::Options(format!(
                                "Failed to compress SWF bitmap '{}'",
                                res.path
                            ))
                        })?;
                    self.root_tags.write_tag(36, &payload);
                } else {
                    let mut jpeg = SwfBitWriter::new();
                    jpeg.u16(bid);
                    if let jpeg::Encoding::Quality(quality) = encoding {
                        jpeg.bytes(&jpeg::recompress(&image, quality)?);
                    } else {
                        jpeg.bytes(raw);
                    }
                    self.root_tags.write_tag(21, &jpeg.buf);
                }
                self.bitmap_ids.insert(res.id.clone(), bid);
                self.bitmap_meta.insert(
                    res.id.clone(),
                    (
                        image.width,
                        image.height,
                        res.bitmap_export.map(|s| s.allow_smoothing),
                    ),
                );
                if avm1_linked_resources.contains(&res.id) {
                    self.avm1_exports.extend(
                        swf_resource_linkage_aliases(res)
                            .into_iter()
                            .map(|alias| (bid, alias)),
                    );
                }
            }
            if let Some(usage) = used_sounds.get(&res.id) {
                let mut mp3_frames = Vec::new();
                let movie = &self.options.movie;
                let stream_mp3 = usage.stream && movie.audio_stream != SwfAudioEncoding::Original;
                let event_mp3 = usage.event && movie.audio_event != SwfAudioEncoding::Original;
                let info = audio_settings::inspect_source(
                    &res.media_type,
                    raw,
                    audio_settings::all_transcoded(usage, movie),
                    |frame| {
                        if usage.stream && !stream_mp3 {
                            mp3_frames.push(frame);
                        }
                    },
                )
                .map_err(|issue| {
                    ExportError::Options(format!(
                        "Frame sound '{}' cannot be encoded as SWF audio: {issue}",
                        res.path
                    ))
                })?;
                let audio = info.audio_bytes(raw);
                let decoded = (info.mp3 && (event_mp3 || stream_mp3))
                    .then(|| audio_settings::decode_mp3(&info, raw))
                    .transpose()?;
                if usage.event {
                    let (event_info, event_audio) = decoded
                        .as_ref()
                        .filter(|_| event_mp3)
                        .map_or((&info, audio.as_ref()), |s| {
                            (&s.info, s.audio_bytes.as_slice())
                        });
                    let sid = self.alloc_char_id();
                    let (payload, duration_44) =
                        audio_settings::event(sid, event_info, event_audio, movie.audio_event)?;
                    self.root_tags.write_tag(14, &payload);
                    self.sound_ids.insert(res.id.clone(), sid);
                    self.sound_durations_44
                        .insert(res.id.clone(), duration_44.max(1));
                    if avm1_linked_resources.contains(&res.id) {
                        self.avm1_exports.extend(
                            swf_resource_linkage_aliases(res)
                                .into_iter()
                                .map(|alias| (sid, alias)),
                        );
                    }
                }
                if usage.stream {
                    self.stream_sounds.insert(
                        res.id.clone(),
                        decoded
                            .filter(|_| stream_mp3)
                            .unwrap_or_else(|| PreparedSwfStreamSound {
                                info,
                                audio_bytes: audio.into_owned(),
                                mp3_frames,
                            }),
                    );
                }
            }
        }
        Ok(())
    }

    fn ensure_font_table(&mut self, key: text::Face) -> Result<(), ExportError> {
        if self.font_tables.contains_key(&key) {
            return Ok(());
        }
        let fid = self.alloc_char_id();
        let (name, bold, italic) = (&key.0, key.1, key.2);
        let (table, payload) = if let Some(chars) = self.font_usage.required_chars.get(&key) {
            let req_chars = chars.iter().copied().collect::<Vec<_>>();
            let sfnt = resolve_swf_font3_sfnt_bytes(
                self.project,
                name,
                bold,
                italic,
                &req_chars,
                &mut self.outline_fonts,
            )
            .map_err(ExportError::Options)?;
            // The resolver has verified that each character fits the BMP CodeTable.
            let codes = chars.iter().map(|&ch| ch as u16).collect();
            let repertoire = self.font_usage.dynamic_faces.contains(&key).then(|| {
                if sfnt.from_project {
                    crate::fonts::embedded_face_repertoire(self.project, name, bold, italic)
                        .unwrap_or_default()
                } else {
                    // A substituted system face has no project-supplied ranges.
                    (0x20..=0x7e).collect()
                }
            });
            build_define_font3_with_glyphs_payload(
                fid,
                name,
                bold,
                italic,
                &sfnt.bytes,
                &codes,
                repertoire,
            )
            .map_err(ExportError::Options)?
        } else {
            // Device-only faces have no glyph table by design. Never silently
            // substitute one after an embedded-font compilation failure.
            (
                SwfFont3Table {
                    font_id: fid,
                    ..Default::default()
                },
                build_define_font3_payload(fid, name, bold, italic),
            )
        };
        self.root_tags.write_tag(75, &payload);
        self.font_tables.insert(key, table);
        Ok(())
    }

    pub(super) fn ensure_timeline_element_character(
        &mut self,
        element: &Element,
        fill: Option<&neoflash_core::AuthoredBitmapFill>,
    ) -> Result<Option<u16>, ExportError> {
        if matches!(element.kind, ElementKind::Instance { .. }) {
            return self.ensure_element_character(element, fill);
        }
        // An unnamed field with listeners must remain a native TextField.
        let mut named_text;
        let element = if element.name.is_empty()
            && matches!(
                element.kind,
                ElementKind::Text { .. } | ElementKind::TextBox { .. }
            )
            && self.options.profile.is_avm2()
            && !self.options.scriptless_mode
            && avm2_events::scripted(element)
        {
            named_text = element.clone();
            named_text.name = "__nfField".into();
            &named_text
        } else {
            element
        };
        // Character definitions are immutable throughout the movie. Reuse the same outline or
        // brush across sprites, preserving independent placement, blend, mask and transform tags.
        let Some(character_key) = element_character_key(element, fill) else {
            return self.ensure_element_character(element, fill);
        };
        if let Some(&cached) = self.shape_characters.get(&character_key) {
            return Ok(Some(cached));
        }
        let cid = self.ensure_element_character(element, fill)?;
        if let Some(cid) = cid {
            self.shape_characters.insert(character_key, cid);
        }
        Ok(cid)
    }

    pub(super) fn ensure_element_character(
        &mut self,
        element: &Element,
        fill: Option<&neoflash_core::AuthoredBitmapFill>,
    ) -> Result<Option<u16>, ExportError> {
        match &element.kind {
            ElementKind::Instance { symbol_id, .. } => {
                if let Some(sym) = self.project.symbol(symbol_id).cloned() {
                    let eff_kind = element.effective_symbol_kind_for(&sym);
                    if eff_kind == SymbolKind::Button
                        && (sym.kind != SymbolKind::Button
                            || (!self.options.profile.is_avm2()
                                && !self.options.scriptless_mode
                                && !element.scripts.is_empty()))
                    {
                        let scripts =
                            if self.options.profile.is_avm2() || self.options.scriptless_mode {
                                &[][..]
                            } else {
                                &element.scripts[..]
                            };
                        let key = button_scripts_variant_key(scripts);
                        if let Some(&cid) = self
                            .button_variant_ids
                            .get(&(symbol_id.clone(), key.clone()))
                        {
                            return Ok(Some(cid));
                        }
                        let cid = self.compile_button_symbol(&sym, scripts)?;
                        self.button_variant_ids
                            .insert((symbol_id.clone(), key), cid);
                        return Ok(Some(cid));
                    }
                    if eff_kind == SymbolKind::MovieClip && sym.kind != SymbolKind::MovieClip {
                        if let Some(&sid) = self.sprite_variant_ids.get(symbol_id) {
                            return Ok(Some(sid));
                        }
                        let (sprite_tags, frame_count) =
                            self.build_timeline_tags(&sym.timeline, false)?;
                        let sid = self.alloc_char_id();
                        let mut w = SwfBitWriter::new();
                        w.u16(sid);
                        w.u16(frame_count);
                        w.bytes(&sprite_tags);
                        self.root_tags.write_tag(39, &w.buf);
                        self.sprite_variant_ids.insert(symbol_id.clone(), sid);
                        return Ok(Some(sid));
                    }
                }
                Ok(self.symbol_char_ids.get(symbol_id).copied())
            }
            ElementKind::Video { width, height } => {
                let (width, height) =
                    video::dimensions(*width, *height).map_err(ExportError::Options)?;
                let id = self.alloc_char_id();
                video::define_viewport(&mut self.root_tags, id, width, height);
                Ok(Some(id))
            }
            ElementKind::Bitmap {
                resource_id,
                width,
                height,
                smoothing,
            } => {
                let Some(&bid) = self.bitmap_ids.get(resource_id) else {
                    return Ok(None);
                };
                let (bw, bh, override_smooth) = self
                    .bitmap_meta
                    .get(resource_id)
                    .copied()
                    .unwrap_or(((*width).max(1), (*height).max(1), None));
                let eff_smooth = override_smooth.unwrap_or(*smoothing);
                let quad_key = (resource_id.clone(), *width, *height, eff_smooth);
                if let Some(&existing) = self.bitmap_quad_ids.get(&quad_key) {
                    return Ok(Some(existing));
                }
                let sid = self.alloc_char_id();
                let payload = build_define_bitmap_quad_shape_payload(
                    sid, bid, bw, bh, *width, *height, eff_smooth,
                );
                self.root_tags.write_tag(32, &payload);
                self.bitmap_quad_ids.insert(quad_key, sid);
                Ok(Some(sid))
            }
            ElementKind::TextBox { .. } | ElementKind::Text { .. }
                if !text::outline(element, self.options) =>
            {
                let plan = text::TextPlan::new(element);
                for face in plan.faces() {
                    self.ensure_font_table(face)?;
                }
                let tid = self.alloc_char_id();
                let table = &self.font_tables[&plan.base];
                if plan.editable {
                    let payload = build_define_edit_text_payload(tid, table.font_id, &plan);
                    self.root_tags.write_tag(37, &payload);
                } else {
                    let payload = build_define_text2_payload(tid, table, &plan)?;
                    self.root_tags.write_tag(33, &payload);
                }
                if let Some(settings) = plan.csm_settings(tid) {
                    self.root_tags.write_tag(74, &settings);
                }
                Ok(Some(tid))
            }
            _ => {
                let sid = self.alloc_char_id();
                let bitmap = fill
                    .map(|f| {
                        self.bitmap_ids
                            .get(&f.resource_id)
                            .map(|&character| SwfBitmapBrush {
                                character,
                                matrix: f.matrix,
                                repeat: f.repeat,
                                smoothing: f.smoothing,
                            })
                            .ok_or_else(|| {
                                ExportError::Options(format!(
                                    "Missing SWF bitmap fill resource '{}'",
                                    f.resource_id
                                ))
                            })
                    })
                    .transpose()?;
                let Some((tag_code, payload)) = build_define_shape_for_element(
                    self.project,
                    sid,
                    element,
                    &mut self.outline_fonts,
                    bitmap,
                    self.options,
                )?
                else {
                    return Ok(None);
                };
                self.root_tags.write_tag(tag_code, &payload);
                Ok(Some(sid))
            }
        }
    }

    pub(super) fn initial_button_scripts_for_symbol(&self, sym: &Symbol) -> Vec<ObjectScript> {
        if self.options.profile.is_avm2() || self.options.scriptless_mode {
            return Vec::new();
        }
        let has_exported_name = sym
            .linkage_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || sym
                .class_name
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
        if has_exported_name {
            return Vec::new();
        }
        let mut seen_unscripted = false;
        let mut first_scripted: Option<Vec<ObjectScript>> = None;
        for timeline in
            std::iter::once(&sym.timeline).chain(self.project.symbols.iter().map(|s| &s.timeline))
        {
            for layer in &timeline.layers {
                if !layer_emitted(layer) {
                    continue;
                }
                for kf in &layer.keyframes {
                    for el in &kf.elements {
                        if let ElementKind::Instance { symbol_id, .. } = &el.kind
                            && symbol_id == &sym.id
                        {
                            if el.scripts.is_empty() {
                                seen_unscripted = true;
                            } else if first_scripted.is_none() {
                                first_scripted = Some(el.scripts.clone());
                            }
                        }
                    }
                }
            }
        }
        if seen_unscripted {
            Vec::new()
        } else {
            first_scripted.unwrap_or_default()
        }
    }

    pub(super) fn compile_button_symbol(
        &mut self,
        sym: &Symbol,
        scripts: &[ObjectScript],
    ) -> Result<u16, ExportError> {
        type ButtonStateRecord = (
            u8,
            u16,
            u16,
            [f64; 6],
            ColorTransform,
            f64,
            BlendMode,
            Vec<FilterSpec>,
        );
        let mut state_records: Vec<ButtonStateRecord> = Vec::new();
        let depth_bands = compute_swf_timeline_layout(&sym.timeline)
            .map_err(|issue| {
                ExportError::Options(format!(
                    "Button '{}' timeline cannot be laid out in SWF: {issue:?}",
                    sym.name
                ))
            })?
            .depth_bands;

        for (l_idx, layer) in sym.timeline.layers.iter().enumerate() {
            if !layer.visible
                || matches!(layer.properties.role, LayerRole::Folder | LayerRole::Guide)
            {
                continue;
            }
            for state_frame in 0..4u32 {
                if layer
                    .properties
                    .end_frame
                    .is_some_and(|end| state_frame >= end)
                {
                    continue;
                }
                let state_bit = 1u8 << state_frame;
                let Some(kf) = layer.keyframes.iter().rfind(|k| k.frame <= state_frame) else {
                    continue;
                };
                for (element_offset, el) in kf.elements.iter().enumerate() {
                    let synced_cid = if let ElementKind::Instance {
                        symbol_id,
                        playback,
                    } = &el.kind
                        && let Some(child_sym) = self.project.symbol(symbol_id)
                        && el.effective_symbol_kind_for(child_sym) == SymbolKind::Graphic
                    {
                        let count = child_sym.timeline.frame_count.max(1);
                        let age = state_frame.saturating_sub(neoflash_core::placement_start(
                            layer,
                            state_frame,
                            &el.id,
                        ));
                        let child_frame = swf_instance_frame_from_age(*playback, age, count);
                        Some(self.ensure_synced_graphic_frame_character(symbol_id, child_frame)?)
                    } else {
                        None
                    };
                    let Some(cid) = (match synced_cid {
                        Some(res) => res,
                        None => {
                            self.ensure_timeline_element_character(el, kf.bitmap_fill(&el.id))?
                        }
                    }) else {
                        continue;
                    };
                    // Button states may use different characters at the same depth as long as
                    // their state masks are disjoint. Reuse the timeline's checked layer bands
                    // instead of the former `layer * 16` arithmetic, which collided for wide
                    // layers and overflowed for large but valid button timelines.
                    let depth = depth_bands[l_idx]
                        .0
                        .checked_add(
                            u16::try_from(element_offset)
                                .expect("button element offset is checked by depth preflight"),
                        )
                        .expect("button depth is checked by preflight");
                    state_records.push((
                        state_bit,
                        cid,
                        depth,
                        video::placement_matrix(el),
                        el.transform.color_transform,
                        el.transform.alpha,
                        placement_blend(layer, el),
                        unsampled_filters(layer, el),
                    ));
                }
            }
        }

        // Ensure a valid DefineButton2 has at least one state record
        if state_records.is_empty() {
            let dummy_el = Element {
                id: "btn-fallback".to_owned(),
                kind: ElementKind::Rectangle {
                    width: 20.0,
                    height: 20.0,
                    fill: [0, 0, 0, 0],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Element::default()
            };
            if let Some(cid) = self.ensure_element_character(&dummy_el, None)? {
                state_records.push((
                    0x0F,
                    cid,
                    1,
                    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    ColorTransform::default(),
                    1.0,
                    BlendMode::Normal,
                    Vec::new(),
                ));
            }
        }
        state_records.sort_by_key(|(state_mask, _, depth, ..)| (*depth, *state_mask));

        let button_id = self.alloc_char_id();
        let mut rec_writer = SwfBitWriter::new();
        for (state_mask, cid, depth, mat, ct, alpha, blend, filters) in state_records {
            let has_filters = !filters.is_empty();
            let has_blend = blend != BlendMode::Normal;
            let flags: u8 = (state_mask & 0x0F)
                | (if has_filters { 0x10 } else { 0 })
                | (if has_blend { 0x20 } else { 0 });
            rec_writer.u8(flags);
            rec_writer.u16(cid);
            rec_writer.u16(depth);
            rec_writer.matrix_px(mat);
            rec_writer.cxform_with_alpha(&ct, alpha);
            if has_filters {
                write_swf_filter_list(&mut rec_writer, &filters);
            }
            if has_blend {
                rec_writer.u8(encode_swf_blend_mode(blend));
            }
        }
        rec_writer.u8(0); // End of button records

        let cond_bytes = if !self.options.profile.is_avm2()
            && !self.options.scriptless_mode
            && !scripts.is_empty()
        {
            encode_button2_cond_actions(self.project, scripts, self.options.movie.omit_trace)
                .map_err(|error| {
                    ExportError::Options(format!(
                        "Button '{}' cannot encode its AVM1 actions: {error}",
                        sym.name
                    ))
                })?
        } else {
            Vec::new()
        };

        let mut w = SwfBitWriter::new();
        w.u16(button_id);
        w.u8(0); // flags (trackAsMenu = 0)
        if cond_bytes.is_empty() {
            w.u16(0); // action_offset = 0
            w.bytes(&rec_writer.buf);
        } else {
            let action_offset = rec_writer
                .buf
                .len()
                .checked_add(2)
                .and_then(|len| u16::try_from(len).ok())
                .ok_or_else(|| {
                    ExportError::Options(format!(
                        "Button '{}' state records occupy {} bytes; DefineButton2 with AVM1 actions supports at most {} bytes before its action block",
                        sym.name,
                        rec_writer.buf.len(),
                        usize::from(u16::MAX) - 2
                    ))
                })?;
            w.u16(action_offset);
            w.bytes(&rec_writer.buf);
            w.bytes(&cond_bytes);
        }
        self.root_tags.write_tag(34, &w.buf);

        let mut button_sound_slots: [Option<(u16, &FrameSound, u64)>; 4] = [None; 4];
        let mut has_button_sound = false;
        for (slot_idx, slot_out) in button_sound_slots.iter_mut().enumerate() {
            let state_frame = slot_idx as u32;
            for layer in &sym.timeline.layers {
                if !layer_emitted(layer) {
                    continue;
                }
                if layer
                    .properties
                    .end_frame
                    .is_some_and(|end| state_frame >= end)
                {
                    continue;
                }
                if let Some(kf) = layer.keyframes.iter().find(|k| k.frame == state_frame)
                    && let Some(snd) = kf.sound.as_ref()
                    && snd.sync != SoundSync::Stream
                    && let Some(&sid) = self.sound_ids.get(&snd.resource)
                {
                    let duration_44 = self
                        .sound_durations_44
                        .get(&snd.resource)
                        .copied()
                        .unwrap_or(44_100);
                    *slot_out = Some((sid, snd, duration_44));
                    has_button_sound = true;
                    break;
                }
            }
        }
        if has_button_sound {
            let mut bs = SwfBitWriter::new();
            bs.u16(button_id);
            for slot in button_sound_slots {
                if let Some((sid, snd, duration_44)) = slot {
                    bs.bytes(&build_start_sound_payload(sid, snd, duration_44));
                } else {
                    bs.u16(0);
                }
            }
            self.root_tags.write_tag(17, &bs.buf); // DefineButtonSound
        }

        Ok(button_id)
    }

    pub(super) fn ensure_synced_graphic_frame_character(
        &mut self,
        symbol_id: &str,
        child_frame: u32,
    ) -> Result<Option<u16>, ExportError> {
        let Some(sym) = self.project.symbol(symbol_id).cloned() else {
            return Ok(None);
        };
        let count = sym.timeline.frame_count.max(1);
        let clamped_frame = child_frame.min(count - 1);
        let cache_key = (symbol_id.to_owned(), clamped_frame);
        if let Some(&existing) = self.graphic_frame_ids.get(&cache_key) {
            return Ok(Some(existing));
        }
        if !self.graphic_compile_stack.insert(cache_key.clone()) {
            return Ok(self.symbol_char_ids.get(symbol_id).copied());
        }
        let res = self.build_timeline_tags_inner(&sym.timeline, false, Some(clamped_frame));
        self.graphic_compile_stack.remove(&cache_key);
        let (sprite_tags, frame_count) = res?;
        let sprite_key = (frame_count, crate::sha256_bytes(&sprite_tags));
        if let Some(&existing) = self.anonymous_sprites.get(&sprite_key) {
            self.graphic_frame_ids.insert(cache_key, existing);
            return Ok(Some(existing));
        }
        let sid = self.alloc_char_id();
        self.anonymous_sprites.insert(sprite_key, sid);
        let mut w = SwfBitWriter::new();
        w.u16(sid);
        w.u16(frame_count);
        w.bytes(&sprite_tags);
        self.root_tags.write_tag(39, &w.buf);
        self.graphic_frame_ids.insert(cache_key, sid);
        Ok(Some(sid))
    }

    pub(super) fn build_timeline_tags(
        &mut self,
        timeline: &Timeline,
        is_root: bool,
    ) -> Result<(Vec<u8>, u16), ExportError> {
        self.build_timeline_tags_inner(timeline, is_root, None)
    }

    fn build_timeline_tags_inner(
        &mut self,
        timeline: &Timeline,
        is_root: bool,
        single_frame: Option<u32>,
    ) -> Result<(Vec<u8>, u16), ExportError> {
        let total_frames = timeline.frame_count.max(1);
        let visual_only = single_frame.is_some();
        let avm2_events = !visual_only
            && self.options.profile.is_avm2()
            && !self.options.scriptless_mode
            && avm2_events::has_events(timeline);
        let anonymous_names = if avm2_events {
            avm2_events::anonymous_names(timeline)
        } else {
            HashMap::new()
        };
        let layout = compute_swf_timeline_layout(timeline).map_err(|issue| {
            ExportError::Options(format!(
                "SWF timeline layout is not representable: {issue:?}"
            ))
        })?;
        let event_depths = if avm2_events {
            avm2_events::EventDepths::new(timeline, &layout).map_err(|issue| {
                ExportError::Options(format!("AVM2 listener placement depth: {issue:?}"))
            })?
        } else {
            avm2_events::EventDepths::default()
        };
        let depth_bands = layout.depth_bands;
        let mask_clip_depths = layout.mask_clip_depths;

        // Pre-allocate morph shapes for compatible shape tween spans
        let mut morph_spans: BTreeMap<(usize, usize), (u16, u32, u32, Easing)> = BTreeMap::new();

        for (l_idx, layer) in timeline.layers.iter().enumerate() {
            if !layer.visible
                || matches!(layer.properties.role, LayerRole::Folder | LayerRole::Guide)
            {
                continue;
            }
            let effective_end = layer
                .properties
                .end_frame
                .unwrap_or(total_frames)
                .min(total_frames);
            for (k_idx, kf) in layer.keyframes.iter().enumerate() {
                if kf.frame >= effective_end {
                    break;
                }
                if let Some(easing) = kf.tween
                    && kf.tween_kind == TweenKind::Shape
                    && let Some(next_kf) = layer.keyframes.get(k_idx + 1)
                    && next_kf.frame < effective_end
                    && single_frame.is_none_or(|tf| kf.frame <= tf && tf <= next_kf.frame)
                    && (!avm2_events || !kf.elements.iter().any(avm2_events::scripted))
                    && let Some(morph) = prepare_morph_keys(kf, next_kf)
                {
                    let morph_id = self.alloc_char_id();
                    let (morph_tag, payload) = build_define_morph_shape_tag(morph_id, morph);
                    self.root_tags.write_tag(morph_tag, &payload);
                    morph_spans.insert((l_idx, k_idx), (morph_id, kf.frame, next_kf.frame, easing));
                    continue;
                }
                if !visual_only && kf.video.is_none() {
                    for el in &kf.elements {
                        if let ElementKind::Instance { symbol_id, .. } = &el.kind
                            && self.project.symbol(symbol_id).is_some_and(|s| {
                                el.effective_symbol_kind_for(s) == SymbolKind::Graphic
                            })
                        {
                            continue;
                        }
                        let _ =
                            self.ensure_timeline_element_character(el, kf.bitmap_fill(&el.id))?;
                    }
                }
            }
        }

        let stream_plan = if visual_only {
            TimelineStreamPlan::default()
        } else {
            plan_timeline_stream_sounds(
                timeline,
                total_frames,
                self.project.fps.clamp(1, 255),
                &self.stream_sounds,
                self.options.movie.audio_stream,
            )?
        };
        // Ensure fallback DefineSound entries exist if overlapping Stream sounds fell back to StartSound.
        for &(l_idx, f_idx) in &stream_plan.fallback_event_frames {
            if let Some(snd) = timeline
                .layers
                .get(l_idx)
                .and_then(|l| l.keyframes.iter().find(|k| k.frame == f_idx))
                .and_then(|k| k.sound.as_ref())
                && !self.sound_ids.contains_key(&snd.resource)
            {
                let sid = self.alloc_char_id();
                let stream = &self.stream_sounds[&snd.resource];
                let (payload, duration_44) = audio_settings::event(
                    sid,
                    &stream.info,
                    &stream.audio_bytes,
                    self.options.movie.audio_stream,
                )?;
                self.root_tags.write_tag(14, &payload);
                self.sound_ids.insert(snd.resource.clone(), sid);
                self.sound_durations_44
                    .insert(snd.resource.clone(), duration_44.max(1));
            }
        }

        let mut stream_tags = SwfBitWriter::new();
        let mut active_slots: BTreeMap<u16, SlotPlacement> = BTreeMap::new();
        let layer_idx_by_id: HashMap<&str, usize> = timeline
            .layers
            .iter()
            .enumerate()
            .map(|(idx, layer)| (layer.id.as_str(), idx))
            .collect();

        let frame_range = if let Some(tf) = single_frame {
            let clamped = tf.min(total_frames - 1);
            clamped..(clamped + 1)
        } else {
            0..total_frames
        };

        for frame in frame_range {
            let mut next_slots: BTreeMap<u16, SlotPlacement> = BTreeMap::new();
            let mut frame_labels: Vec<(&str, bool)> = Vec::new();
            let mut frame_sounds: Vec<&FrameSound> = Vec::new();
            let mut max_placed_layer_idx: Option<usize> = None;

            for (l_idx, layer) in timeline.layers.iter().enumerate() {
                let effective_end = layer
                    .properties
                    .end_frame
                    .unwrap_or(total_frames)
                    .min(total_frames);
                if !visual_only && frame < effective_end {
                    for kf in &layer.keyframes {
                        if kf.frame == frame {
                            if kf.is_navigable_label() {
                                frame_labels.push((
                                    kf.label.as_str(),
                                    kf.label_type == FrameLabelType::Anchor,
                                ));
                            }
                            if layer_emitted(layer)
                                && let Some(snd) = &kf.sound
                                && (snd.sync != SoundSync::Stream
                                    || stream_plan.fallback_event_frames.contains(&(l_idx, frame)))
                            {
                                frame_sounds.push(snd);
                            }
                        }
                    }
                }

                if !layer.visible
                    || matches!(layer.properties.role, LayerRole::Folder | LayerRole::Guide)
                    || frame >= effective_end
                {
                    continue;
                }
                if let Some(mask_id) = &layer.properties.mask {
                    let mask_active = layer_idx_by_id
                        .get(mask_id.as_str())
                        .and_then(|&m_idx| timeline.layers.get(m_idx))
                        .is_some_and(|m_layer| {
                            m_layer.properties.role == LayerRole::Mask
                                && layer_has_active_elements_on_frame(
                                    timeline,
                                    m_layer,
                                    frame,
                                    total_frames,
                                )
                        });
                    if !mask_active {
                        continue;
                    }
                }

                let base_depth = depth_bands[l_idx].0;
                let clip_depth = mask_clip_depths
                    .get(&l_idx)
                    .map(|&end| event_depths.clip_end(end));

                // Check if frame falls inside a DefineMorphShape span
                let active_k_idx = layer.keyframes.iter().rposition(|k| k.frame <= frame);
                if let Some(k_idx) = active_k_idx
                    && let Some(&(morph_id, s_frame, e_frame, ease)) =
                        morph_spans.get(&(l_idx, k_idx))
                    && frame >= s_frame
                    && frame <= e_frame
                {
                    let span = (e_frame - s_frame).max(1) as f64;
                    let raw_t = f64::from(frame - s_frame) / span;
                    let eased_t = neoflash_core::easing(raw_t, ease).clamp(0.0, 1.0);
                    let ratio = (eased_t * 65535.0).round() as u16;
                    let start_el = &layer.keyframes[k_idx].elements[0];
                    let end_el = layer
                        .keyframes
                        .get(k_idx + 1)
                        .and_then(|nk| nk.elements.first())
                        .unwrap_or(start_el);
                    let interp_alpha = start_el.transform.alpha
                        + (end_el.transform.alpha - start_el.transform.alpha) * eased_t;
                    max_placed_layer_idx =
                        Some(max_placed_layer_idx.map_or(l_idx, |prev| prev.max(l_idx)));
                    next_slots.insert(
                        event_depths.placement(base_depth, active_k_idx),
                        SlotPlacement {
                            element_id: start_el.id.clone(),
                            character_id: morph_id,
                            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                            color_transform: start_el.transform.color_transform,
                            alpha: interp_alpha,
                            ratio: Some(ratio),
                            name: String::new(),
                            clip_depth,
                            visible: start_el.visible,
                            cache_as_bitmap: start_el.cache_as_bitmap,
                            blend_mode: placement_blend(layer, start_el),
                            filters: unsampled_filters(layer, start_el),
                            clip_actions: None,
                        },
                    );
                    continue;
                }

                // Evaluate layer at `frame`
                let sampled_elements = neoflash_core::sample_layer_in_at_fps(
                    timeline,
                    layer,
                    frame,
                    f64::from(self.project.fps),
                );
                for (e_offset, el) in sampled_elements.iter().enumerate() {
                    let scripted = avm2_events && avm2_events::scripted(el);
                    let synced_cid = if let ElementKind::Instance {
                        symbol_id,
                        playback,
                    } = &el.kind
                        && let Some(child_sym) = self.project.symbol(symbol_id)
                    {
                        let eff_kind = el.effective_symbol_kind_for(child_sym);
                        let synced_layer = layer_syncs_symbol_at_frame(layer, active_k_idx, &el.id);
                        let sync_instance = eff_kind == SymbolKind::Graphic
                            || (eff_kind == SymbolKind::MovieClip
                                && samples_movie_clip(layer, active_k_idx, el, *playback));
                        if sync_instance {
                            let count = child_sym.timeline.frame_count.max(1);
                            let age = if synced_layer {
                                frame
                            } else {
                                frame.saturating_sub(neoflash_core::placement_start(
                                    layer, frame, &el.id,
                                ))
                            };
                            let child_frame = swf_instance_frame_from_age(*playback, age, count);
                            Some(
                                self.ensure_synced_graphic_frame_character(symbol_id, child_frame)?,
                            )
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let (cid, matrix, ratio) = if let Some(key) =
                        active_k_idx.map(|k| &layer.keyframes[k])
                        && let Some(span) = &key.video
                        && matches!(el.kind, ElementKind::Video { .. })
                    {
                        let stream = self.embedded_video.get(&span.resource).ok_or_else(|| {
                            ExportError::Options(format!(
                                "No compiled video stream for '{}'",
                                span.resource
                            ))
                        })?;
                        let (ratio, matrix) = stream.placement(
                            el,
                            span,
                            frame.saturating_sub(key.frame),
                            self.project.fps,
                        );
                        (stream.id, matrix, Some(ratio))
                    } else {
                        let Some(cid) = (match synced_cid {
                            Some(res) => res,
                            None => self.ensure_timeline_element_character(
                                el,
                                active_k_idx.and_then(|k| layer.keyframes[k].bitmap_fill(&el.id)),
                            )?,
                        }) else {
                            continue;
                        };
                        (cid, video::placement_matrix(el), None)
                    };
                    let cid = if scripted
                        && !matches!(
                            el.kind,
                            ElementKind::Instance { .. }
                                | ElementKind::Text { .. }
                                | ElementKind::TextBox { .. }
                                | ElementKind::Video { .. }
                        ) {
                        self.interactive_art(cid)
                    } else {
                        cid
                    };
                    let depth = base_depth
                        .checked_add(
                            u16::try_from(e_offset)
                                .expect("element offset is checked by SWF depth preflight"),
                        )
                        .expect("display depth is checked by SWF preflight");
                    let depth = event_depths.placement(depth, active_k_idx);
                    let kind = el.effective_symbol_kind(self.project);
                    // A tween's end key may omit the name of a continuing clip.
                    // Replacing it would restart its timeline and discard any
                    // loaded movie or script state at the end of the fade.
                    let placement_name = if el.name.is_empty()
                        && kind == Some(SymbolKind::MovieClip)
                        && synced_cid.is_none()
                        && active_k_idx
                            .and_then(|k| k.checked_sub(1))
                            .is_some_and(|k| layer.keyframes[k].tween.is_some())
                        && let Some(prev) = active_slots.get(&depth)
                        && prev.character_id == cid
                        && prev.element_id == el.id
                    {
                        &prev.name
                    } else if scripted && el.name.is_empty() {
                        anonymous_names.get(&el.id).unwrap_or(&el.name)
                    } else {
                        &el.name
                    };
                    let clip_actions = if !visual_only
                        && !self.options.profile.is_avm2()
                        && !self.options.scriptless_mode
                        && kind != Some(SymbolKind::Button)
                    {
                        self.placement_actions(el).map_err(|error| {
                            ExportError::Options(format!(
                                "MovieClip instance '{}' cannot encode its AVM1 actions: {error}",
                                el.name
                            ))
                        })?
                    } else {
                        None
                    };
                    max_placed_layer_idx =
                        Some(max_placed_layer_idx.map_or(l_idx, |prev| prev.max(l_idx)));
                    next_slots.insert(
                        depth,
                        SlotPlacement {
                            element_id: el.id.clone(),
                            character_id: cid,
                            matrix,
                            color_transform: el.transform.color_transform,
                            alpha: el.transform.alpha,
                            ratio,
                            name: placement_name.clone(),
                            clip_depth: if e_offset == 0 { clip_depth } else { None },
                            visible: el.visible,
                            cache_as_bitmap: el.cache_as_bitmap,
                            blend_mode: placement_blend(layer, el),
                            filters: el.filters.clone(),
                            clip_actions,
                        },
                    );
                }
            }

            // Emit RemoveObject2 for depths no longer present
            let removed_depths: Vec<u16> = active_slots
                .keys()
                .copied()
                .filter(|d| !next_slots.contains_key(d))
                .collect();
            for d in removed_depths {
                active_slots.remove(&d);
                stream_tags.write_tag(28, &d.to_le_bytes());
            }

            for &(lbl, is_anchor) in &frame_labels {
                let mut lw = SwfBitWriter::new();
                lw.c_string(lbl);
                if is_anchor && self.options.profile.swf_version() >= 6 {
                    lw.u8(1);
                }
                stream_tags.write_tag(43, &lw.buf);
            }

            // Pre-placement DoAction: scripts owned by a top Actions layer above all placed art
            // on this frame (such as SWF frames where DoAction preceded PlaceObject2).
            if !visual_only && !self.options.profile.is_avm2() && !self.options.scriptless_mode {
                for fs in &timeline.scripts {
                    let is_pre_place = fs
                        .layer
                        .as_deref()
                        .and_then(|lid| layer_idx_by_id.get(lid).copied())
                        .is_some_and(|fs_idx| {
                            max_placed_layer_idx.is_some_and(|max_placed| fs_idx > max_placed)
                        });
                    if is_pre_place
                        && fs.frame == frame
                        && matches!(
                            fs.script.language,
                            ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2
                        )
                    {
                        let expanded = expand_swf_includes(
                            self.project,
                            fs.script.language,
                            "",
                            &fs.script.source,
                        )
                        .map_err(|err| {
                            ExportError::Options(format!(
                                "Frame {} AVM1 include failed: {err}",
                                frame + 1
                            ))
                        })?;
                        let actions = compile_avm1_actions_mode(
                            &expanded,
                            false,
                            self.options.movie.omit_trace,
                        )
                        .map_err(|err| {
                            ExportError::Options(format!(
                                "Frame {} AVM1 script failed to compile: {err}",
                                frame + 1
                            ))
                        })?;
                        if actions.len() > 1 {
                            stream_tags.write_tag(12, &actions);
                        }
                    }
                }
            }

            // Emit PlaceObject2 / PlaceObject3 for new or changed slots
            let mut place = |depth: u16, slot: &SlotPlacement| match active_slots.get(&depth) {
                None => {
                    write_place_object_tag(&mut stream_tags, depth, slot, None);
                }
                Some(prev) if !prev.same_state(slot) => {
                    let is_move = prev.element_id == slot.element_id
                        && prev.character_id == slot.character_id
                        && prev.name == slot.name
                        && prev.clip_depth == slot.clip_depth
                        && prev.clip_actions == slot.clip_actions
                        && !(prev.ratio.is_some() && slot.ratio.is_none());
                    if is_move {
                        write_place_object_tag(&mut stream_tags, depth, slot, Some(prev));
                    } else {
                        stream_tags.write_tag(28, &depth.to_le_bytes());
                        write_place_object_tag(&mut stream_tags, depth, slot, None);
                    }
                }
                Some(_) => {}
            };
            if is_root && frame == 0 && self.options.movie.top_down {
                // Flash's Load Order controls the first frame's layer traversal.
                // Keep final depths, mask boundaries and within-layer ordering.
                for &(base, end) in depth_bands.iter().rev() {
                    if base != 0 {
                        let range = event_depths.placement(base, None)..=event_depths.clip_end(end);
                        for (&depth, slot) in next_slots.range(range) {
                            place(depth, slot);
                        }
                    }
                }
            } else {
                for (&depth, slot) in &next_slots {
                    place(depth, slot);
                }
            }
            active_slots = next_slots;

            if let Some(head_payload) = stream_plan.head_by_frame.get(&frame) {
                stream_tags.write_tag(45, head_payload); // SoundStreamHead2
            }
            if let Some(block_payload) = stream_plan.block_by_frame.get(&frame) {
                stream_tags.write_tag(19, block_payload); // SoundStreamBlock
            }

            for snd in frame_sounds {
                if let Some(&sid) = self.sound_ids.get(&snd.resource) {
                    let duration_44 = self
                        .sound_durations_44
                        .get(&snd.resource)
                        .copied()
                        .unwrap_or(44_100);
                    let payload = build_start_sound_payload(sid, snd, duration_44);
                    stream_tags.write_tag(15, &payload);
                }
            }

            if !visual_only && !self.options.profile.is_avm2() && !self.options.scriptless_mode {
                for fs in &timeline.scripts {
                    let is_pre_place = fs
                        .layer
                        .as_deref()
                        .and_then(|lid| layer_idx_by_id.get(lid).copied())
                        .is_some_and(|fs_idx| {
                            max_placed_layer_idx.is_some_and(|max_placed| fs_idx > max_placed)
                        });
                    if !is_pre_place
                        && fs.frame == frame
                        && matches!(
                            fs.script.language,
                            ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2
                        )
                    {
                        let expanded = expand_swf_includes(
                            self.project,
                            fs.script.language,
                            "",
                            &fs.script.source,
                        )
                        .map_err(|err| {
                            ExportError::Options(format!(
                                "Frame {} AVM1 include failed: {err}",
                                frame + 1
                            ))
                        })?;
                        let actions = compile_avm1_actions_mode(
                            &expanded,
                            false,
                            self.options.movie.omit_trace,
                        )
                        .map_err(|err| {
                            ExportError::Options(format!(
                                "Frame {} AVM1 script failed to compile: {err}",
                                frame + 1
                            ))
                        })?;
                        if actions.len() > 1 {
                            stream_tags.write_tag(12, &actions);
                        }
                    }
                }
            }

            // Flush any newly defined root dictionary tags before this frame's stream tags + ShowFrame
            if is_root {
                self.root_tags.bytes(&stream_tags.buf);
                stream_tags.buf.clear();
                self.root_tags.write_tag(1, &[]); // ShowFrame
            } else {
                stream_tags.write_tag(1, &[]); // ShowFrame
            }
        }

        let emitted_frames = if single_frame.is_some() {
            1
        } else {
            total_frames
        };
        let frame_count = u16::try_from(emitted_frames)
            .map_err(|_| ExportError::Options("SWF timeline exceeds 65535 frames".to_owned()))?;
        if is_root {
            Ok((Vec::new(), frame_count))
        } else {
            stream_tags.write_tag(0, &[]); // End tag inside DefineSprite
            Ok((stream_tags.buf, frame_count))
        }
    }

    pub(super) fn compile_symbol_in_order(
        &mut self,
        sym_id: &str,
        visited: &mut BTreeSet<String>,
    ) -> Result<(), ExportError> {
        if visited.contains(sym_id) {
            return Ok(());
        }
        visited.insert(sym_id.to_owned());
        let Some(sym) = self.project.symbol(sym_id).cloned() else {
            return Ok(());
        };

        // Compile child symbol dependencies first so every DefineSprite / DefineButton2 is at root level before use!
        for layer in sym.timeline.layers.iter().filter(|l| layer_emitted(l)) {
            for kf in &layer.keyframes {
                for el in &kf.elements {
                    if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                        self.compile_symbol_in_order(symbol_id, visited)?;
                    }
                }
            }
        }

        if sym.kind == SymbolKind::Graphic
            && sym
                .linkage_id
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && sym
                .class_name
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Ok(());
        }

        self.register_video_player(&sym);
        let char_id = if sym.kind == SymbolKind::Button {
            let initial_scripts = self.initial_button_scripts_for_symbol(&sym);
            let bid = self.compile_button_symbol(&sym, &initial_scripts)?;
            let key = button_scripts_variant_key(&initial_scripts);
            self.button_variant_ids.insert((sym.id.clone(), key), bid);
            bid
        } else {
            let (sprite_tags, frame_count) = self.build_timeline_tags(&sym.timeline, false)?;
            // Separate placements still create separate runtime MovieClips. A compiled sprite
            // needs its own dictionary identity only when it has an external binding or metadata.
            let shareable = sym.linkage_id.is_none()
                && sym.class_name.is_none()
                && sym.scale9_grid().is_none()
                && sym.timeline.scripts.is_empty()
                && !avm2_events::has_events(&sym.timeline);
            let sprite_key = shareable.then(|| (frame_count, crate::sha256_bytes(&sprite_tags)));
            if let Some(existing) = sprite_key.and_then(|key| self.anonymous_sprites.get(&key)) {
                self.symbol_char_ids.insert(sym.id.clone(), *existing);
                return Ok(());
            }
            let sid = self.alloc_char_id();
            if let Some(key) = sprite_key {
                self.anonymous_sprites.insert(key, sid);
            }
            let mut w = SwfBitWriter::new();
            w.u16(sid);
            w.u16(frame_count);
            w.bytes(&sprite_tags);
            self.root_tags.write_tag(39, &w.buf); // DefineSprite
            if sym.kind == SymbolKind::MovieClip
                && let Some([gx, gy, gw, gh]) = sym.scale9_grid()
                && gw > 0.0
                && gh > 0.0
                && [gx, gy, gw, gh]
                    .iter()
                    .all(|v| v.is_finite() && v.abs() <= 1e6)
            {
                let xmin = (gx * 20.0).round() as i32;
                let ymin = (gy * 20.0).round() as i32;
                let xmax = ((gx + gw) * 20.0).round() as i32;
                let ymax = ((gy + gh) * 20.0).round() as i32;
                if xmax > xmin && ymax > ymin {
                    let mut gw_buf = SwfBitWriter::new();
                    gw_buf.u16(sid);
                    gw_buf.rect_twips([xmin, xmax, ymin, ymax]);
                    self.root_tags.write_tag(78, &gw_buf.buf); // DefineScalingGrid
                }
            }
            sid
        };

        self.symbol_char_ids.insert(sym.id.clone(), char_id);

        if !self.options.profile.is_avm2() {
            if let Some(linkage) = &sym.linkage_id
                && !linkage.is_empty()
            {
                self.avm1_exports.push((char_id, linkage.clone()));
            }
        } else if !self.options.scriptless_mode {
            let as3_scripts = collect_expanded_as3_frame_scripts(self.project, &sym.timeline)?;
            let explicit_cls = sym
                .class_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    sym.linkage_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                });
            if let Some(cls_name) = explicit_cls {
                self.avm2_symbol_classes
                    .push((char_id, cls_name.to_owned()));
                self.avm2_symbol_kinds.insert(cls_name.to_owned(), sym.kind);
                if !as3_scripts.is_empty() {
                    self.avm2_symbol_frame_scripts
                        .insert(cls_name.to_owned(), as3_scripts);
                }
            } else if !as3_scripts.is_empty() || avm2_events::has_events(&sym.timeline) {
                self.avm2_anon_symbol_scripts.push((char_id, as3_scripts));
            }
        }
        Ok(())
    }
}
