use crate::app::Editor;
use neoflash_core::*;
use std::collections::HashSet;

/// Authoring selection addresses placements in one symbol, independently of layer order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    pub symbol: Id,
    pub targets: Vec<SelectionTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SelectionTarget {
    pub layer: Id,
    pub element: Id,
}

impl Selection {
    pub fn len(&self) -> usize {
        self.targets.len()
    }
    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }
    pub fn single(&self) -> Option<&SelectionTarget> {
        (self.targets.len() == 1).then(|| &self.targets[0])
    }
}

impl Editor {
    pub(crate) fn layer_is_selectable(&self, layer: &Layer) -> bool {
        layer.properties.role != LayerRole::Folder
            && layer_effectively_visible(&self.symbol().timeline, layer)
            && !layer_effectively_locked(&self.symbol().timeline, layer)
            && self.is_layer_id_effectively_soloed(&layer.id)
    }

    /// Editable `ElementKind::Instance` placements on the active timeline at `self.frame` that
    /// produced 0 visible `DrawItem`s in `scene`, in bottom-to-top painter order.
    pub(crate) fn empty_editable_instances(
        &self,
        scene: &[DrawItem],
    ) -> Vec<(SelectionTarget, Element)> {
        let non_empty: HashSet<&str> = scene
            .iter()
            .filter_map(|item| item.instance_path.first().map(String::as_str))
            .collect();
        let sym = self.symbol();
        let count = sym.timeline.frame_count;
        let fps = f64::from(self.project.fps);
        let mut out = Vec::new();
        for layer in &sym.timeline.layers {
            if !self.layer_is_selectable(layer) || layer.properties.role == LayerRole::Guide {
                continue;
            }
            let layer_end = layer.properties.end_frame.unwrap_or(count).min(count);
            if self.frame >= layer_end {
                continue;
            }
            for element in sample_layer_in_at_fps(&sym.timeline, layer, self.frame, fps) {
                if element.visible
                    && matches!(element.kind, ElementKind::Instance { .. })
                    && !non_empty.contains(element.id.as_str())
                {
                    out.push((
                        SelectionTarget {
                            layer: layer.id.clone(),
                            element: element.id.clone(),
                        },
                        element,
                    ));
                }
            }
        }
        out
    }

    fn element_in_edit_scope<'a>(&self, layer: &'a Layer, id: &str) -> Option<&'a Element> {
        let count = self.symbol().timeline.frame_count;
        let layer_end = layer.properties.end_frame.unwrap_or(count).min(count);
        if self.frame < layer_end
            && let Some(el) = layer
                .key_at(self.frame)
                .and_then(|key| key.elements.iter().find(|element| element.id == id))
        {
            return Some(el);
        }
        if !self.timeline_edit.edit_multiple {
            return None;
        }
        let (start, end) = self.onion_range();
        let mut keys: Vec<&Keyframe> = layer
            .keyframes
            .iter()
            .filter(|k| (start..=end).contains(&k.frame))
            .collect();
        keys.sort_by_key(|k| (k.frame.abs_diff(self.frame), k.frame));
        keys.into_iter()
            .find_map(|key| key.elements.iter().find(|element| element.id == id))
    }

    pub(crate) fn clear_selection(&mut self) {
        self.selection = Selection {
            symbol: self.symbol_id().to_owned(),
            targets: vec![],
        };
        self.sync_active_actions_context();
    }
    pub(crate) fn target_for_id(&self, id: &str) -> Option<SelectionTarget> {
        self.symbol().timeline.layers.iter().find_map(|layer| {
            (self.layer_is_selectable(layer) && self.element_in_edit_scope(layer, id).is_some())
                .then(|| SelectionTarget {
                    layer: layer.id.clone(),
                    element: id.to_owned(),
                })
        })
    }
    pub(crate) fn target_layer_index(&self, target: &SelectionTarget) -> Option<usize> {
        self.symbol()
            .timeline
            .layers
            .iter()
            .position(|layer| layer.id == target.layer)
    }
    pub(crate) fn target_editable(&self, target: &SelectionTarget) -> bool {
        self.target_layer_index(target).is_some_and(|index| {
            let layer = &self.symbol().timeline.layers[index];
            self.layer_is_selectable(layer)
                && self.element_in_edit_scope(layer, &target.element).is_some()
        })
    }
    pub(crate) fn editable_targets(&self) -> Vec<SelectionTarget> {
        let multiple = self.timeline_edit.edit_multiple;
        let (start, end) = if multiple {
            self.onion_range()
        } else {
            (self.frame, self.frame)
        };
        let mut targets = Vec::new();
        for layer in self
            .symbol()
            .timeline
            .layers
            .iter()
            .filter(|layer| self.layer_is_selectable(layer))
        {
            let mut seen = HashSet::new();
            if let Some(key) = layer.key_at(self.frame) {
                for element in &key.elements {
                    if seen.insert(element.id.clone()) {
                        targets.push(SelectionTarget {
                            layer: layer.id.clone(),
                            element: element.id.clone(),
                        });
                    }
                }
            }
            if multiple {
                let mut keys: Vec<&Keyframe> = layer
                    .keyframes
                    .iter()
                    .filter(|k| (start..=end).contains(&k.frame))
                    .collect();
                keys.sort_by_key(|k| (k.frame.abs_diff(self.frame), k.frame));
                for key in keys {
                    for element in &key.elements {
                        if seen.insert(element.id.clone()) {
                            targets.push(SelectionTarget {
                                layer: layer.id.clone(),
                                element: element.id.clone(),
                            });
                        }
                    }
                }
            }
        }
        targets
    }
    pub(crate) fn set_selection(&mut self, targets: Vec<SelectionTarget>) {
        if targets.is_empty() {
            self.clear_selection();
            return;
        }
        let allowed: HashSet<_> = self.editable_targets().into_iter().collect();
        let mut seen = HashSet::new();
        let unique: Vec<_> = targets
            .into_iter()
            .flat_map(|target| self.grouped_targets(&target))
            .filter(|target| allowed.contains(target) && seen.insert(target.clone()))
            .collect();
        if let Some(primary) = unique.last()
            && let Some(index) = self.target_layer_index(primary)
        {
            self.layer = index;
        }
        self.selection = Selection {
            symbol: self.symbol_id().to_owned(),
            targets: unique,
        };
        self.sync_active_actions_context();
    }
    pub(crate) fn grouped_targets(&self, target: &SelectionTarget) -> Vec<SelectionTarget> {
        let Some(layer) = self
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|layer| layer.id == target.layer)
        else {
            return vec![target.clone()];
        };
        let Some(group) = layer
            .properties
            .groups
            .iter()
            .find(|group| group.members.contains(&target.element))
        else {
            return vec![target.clone()];
        };
        group
            .members
            .iter()
            .map(|element| SelectionTarget {
                layer: target.layer.clone(),
                element: element.clone(),
            })
            .filter(|target| self.target_editable(target))
            .collect()
    }

    pub(crate) fn prune_authoring_groups(&mut self) {
        for layer in &mut self.symbol_mut().timeline.layers {
            let existing: HashSet<_> = layer
                .keyframes
                .iter()
                .flat_map(|key| &key.elements)
                .map(|element| element.id.clone())
                .collect();
            layer.properties.groups.retain_mut(|group| {
                let before_len = group.members.len();
                group.members.retain(|id| existing.contains(id));
                !group.members.is_empty() && !(before_len > 1 && group.members.len() == 1)
            });
        }
    }
    pub(crate) fn select_single_id(&mut self, id: Id) {
        self.set_selection(self.target_for_id(&id).into_iter().collect());
    }
    pub(crate) fn select_all(&mut self) {
        self.finish_edits();
        self.set_selection(self.editable_targets());
    }
    pub(crate) fn normalize_targets(&mut self) {
        if let Some(active_text) = self.stage_text_edit.active_target.clone()
            && (self.stage_text_edit.symbol_id != self.symbol_id()
                || !self.target_editable(&active_text))
        {
            self.stage_text_edit.active_target = None;
            self.stage_text_edit.pointer_dragging = false;
            self.stage_text_edit.ime_preedit = None;
        }
        if self.selection.symbol != self.symbol_id() {
            self.clear_selection();
            self.vector.selected_anchors = None;
            return;
        }
        if let Some((ref anchor_el, _)) = self.vector.selected_anchors {
            let owner_layer = self
                .symbol()
                .timeline
                .layers
                .iter()
                .find(|layer| self.element_in_edit_scope(layer, anchor_el).is_some());
            let should_clear = match owner_layer {
                Some(layer) => {
                    !self.layer_is_selectable(layer)
                        || !sample_layer_at_fps(layer, self.frame, f64::from(self.project.fps))
                            .iter()
                            .any(|el| &el.id == anchor_el)
                }
                None => {
                    self.tool == crate::app::Tool::Subselect
                        || self
                            .selection
                            .targets
                            .iter()
                            .any(|t| &t.element == anchor_el)
                }
            };
            if should_clear {
                self.vector.selected_anchors = None;
            }
        }
        if self.selection.is_empty() {
            return;
        }
        let allowed: HashSet<_> = self.editable_targets().into_iter().collect();
        // Active timeline layer remains an insertion target; normalization must not move it.
        let mut seen = HashSet::new();
        let next_targets: Vec<_> = self
            .selection
            .targets
            .iter()
            .flat_map(|target| self.grouped_targets(target))
            .filter(|target| allowed.contains(target) && seen.insert(target.clone()))
            .collect();
        if self.selection.targets != next_targets {
            self.selection.targets = next_targets;
            self.sync_active_actions_context();
        }
    }
    pub(crate) fn selected_editable(&self) -> bool {
        self.selection.symbol == self.symbol_id()
            && self
                .selection
                .single()
                .is_some_and(|target| self.target_editable(target))
    }
    pub fn selected_element(&self) -> Option<&Element> {
        if self.selection.symbol != self.symbol_id() {
            return None;
        }
        let target = self.selection.single()?;
        if !self.target_editable(target) {
            return None;
        }
        let layer = self
            .symbol()
            .timeline
            .layers
            .get(self.target_layer_index(target)?)?;
        self.element_in_edit_scope(layer, &target.element)
    }
    pub fn selected_sampled(&self) -> Option<Element> {
        self.selected_sampled_impl(true)
    }
    pub(crate) fn selected_authored_pose(&self) -> Option<Element> {
        self.selected_sampled_impl(false)
    }
    fn selected_sampled_impl(&self, evaluate_derived: bool) -> Option<Element> {
        if self.selection.symbol != self.symbol_id() {
            return None;
        }
        let target = self.selection.single()?;
        if !self.target_editable(target) {
            return None;
        }
        let layer = &self.symbol().timeline.layers[self.target_layer_index(target)?];
        let sampled = if evaluate_derived {
            sample_layer_at_fps(layer, self.frame, f64::from(self.project.fps))
        } else {
            sample_layer_authored_pose_at_fps(layer, self.frame, f64::from(self.project.fps))
        };
        sampled
            .into_iter()
            .find(|element| element.id == target.element)
            .or_else(|| {
                self.timeline_edit
                    .edit_multiple
                    .then(|| self.element_in_edit_scope(layer, &target.element).cloned())
                    .flatten()
            })
    }
    pub fn selected_element_mut(&mut self) -> Option<&mut Element> {
        if self.selection.symbol != self.symbol_id() {
            return None;
        }
        let target = self.selection.single()?.clone();
        if !self.target_editable(&target) {
            return None;
        }
        let index = self.target_layer_index(&target)?;
        let frame = self.frame;
        let multiple = self.timeline_edit.edit_multiple;
        let (start, end) = if multiple {
            self.onion_range()
        } else {
            (frame, frame)
        };
        let count = self.symbol().timeline.frame_count;
        let layer = &mut self.symbol_mut().timeline.layers[index];
        let layer_end = layer.properties.end_frame.unwrap_or(count).min(count);
        let in_current = frame < layer_end
            && layer
                .key_at(frame)
                .is_some_and(|k| k.elements.iter().any(|e| e.id == target.element));
        if in_current {
            return layer
                .key_at_mut(frame)?
                .elements
                .iter_mut()
                .find(|element| element.id == target.element);
        }
        if !multiple {
            return None;
        }
        let best_frame = layer
            .keyframes
            .iter()
            .filter(|k| {
                (start..=end).contains(&k.frame)
                    && k.elements.iter().any(|e| e.id == target.element)
            })
            .min_by_key(|k| (k.frame.abs_diff(frame), k.frame))
            .map(|k| k.frame)?;
        layer
            .keyframes
            .iter_mut()
            .find(|k| k.frame == best_frame)?
            .elements
            .iter_mut()
            .find(|element| element.id == target.element)
    }
    pub(crate) fn sampled_targets(&self) -> Vec<(SelectionTarget, Element)> {
        if self.selection.symbol != self.symbol_id() || self.selection.is_empty() {
            return vec![];
        }
        let multiple = self.timeline_edit.edit_multiple;
        let (start, end) = if multiple {
            self.onion_range()
        } else {
            (self.frame, self.frame)
        };
        let count = self.symbol().timeline.frame_count;
        let selected: HashSet<_> = self.selection.targets.iter().collect();
        let mut sampled = Vec::new();
        for layer in self
            .symbol()
            .timeline
            .layers
            .iter()
            .filter(|layer| self.layer_is_selectable(layer))
        {
            let mut seen = HashSet::new();
            let layer_end = layer.properties.end_frame.unwrap_or(count).min(count);
            if self.frame < layer_end {
                for element in sample_layer_at_fps(layer, self.frame, f64::from(self.project.fps)) {
                    let target = SelectionTarget {
                        layer: layer.id.clone(),
                        element: element.id.clone(),
                    };
                    if selected.contains(&target) && seen.insert(element.id.clone()) {
                        sampled.push((target, element));
                    }
                }
            }
            if multiple {
                let mut keys: Vec<&Keyframe> = layer
                    .keyframes
                    .iter()
                    .filter(|k| (start..=end).contains(&k.frame))
                    .collect();
                keys.sort_by_key(|k| (k.frame.abs_diff(self.frame), k.frame));
                for key in keys {
                    for element in &key.elements {
                        let target = SelectionTarget {
                            layer: layer.id.clone(),
                            element: element.id.clone(),
                        };
                        if selected.contains(&target) && seen.insert(element.id.clone()) {
                            sampled.push((target, element.clone()));
                        }
                    }
                }
            }
        }
        sampled
    }
    pub(crate) fn ensure_key_for(&mut self, layer_id: &str, blank: bool) {
        let symbol_id = self.symbol_id().to_owned();
        Self::ensure_key_for_project(
            &mut self.project,
            &symbol_id,
            layer_id,
            self.frame,
            blank,
            self.workspace.timeline_prefs.auto_keyframe,
        );
    }

    /// Apply `ensure_key_for` semantics to a detached project candidate. Stage tools use this to
    /// keep an automatically inserted keyframe inside the same Undo transaction as the gesture.
    pub(crate) fn ensure_key_for_project(
        project: &mut Project,
        symbol_id: &str,
        layer_id: &str,
        frame: u32,
        blank: bool,
        auto_keyframe: bool,
    ) {
        if !blank && !auto_keyframe {
            let Some(timeline) = project.symbol(symbol_id).map(|symbol| &symbol.timeline) else {
                return;
            };
            let count = timeline.frame_count;
            let keep_span_key = timeline
                .layers
                .iter()
                .find(|layer| layer.id == layer_id)
                .is_some_and(|layer| {
                    let layer_end = layer.properties.end_frame.unwrap_or(count).min(count);
                    frame < layer_end
                        && motion_span(layer, frame).is_none()
                        && layer.key_at(frame).is_some_and(|key| {
                            key.tween.is_none() || layer.properties.motion_guide.is_some()
                        })
                });
            if keep_span_key {
                return;
            }
        }
        Self::ensure_key_at_project(project, symbol_id, layer_id, frame, blank);
    }

    /// Make `frame` a keyframe of the layer (a ◆ property key inside a motion tween).
    pub(crate) fn ensure_key_at(&mut self, layer_id: &str, frame: u32, blank: bool) {
        let symbol_id = self.symbol_id().to_owned();
        Self::ensure_key_at_project(&mut self.project, &symbol_id, layer_id, frame, blank);
    }

    /// Make `frame` an ordinary key that can visibly own a frame Actions marker.
    ///
    /// A generic F6-style insertion inside a Motion span creates a ◆ property key. Frame Actions
    /// cannot use that marker slot, so isolate the single frame through the range engine instead;
    /// it splits the tween around the sampled pose and preserves the authored animation. Ordinary
    /// held exposures keep the cheaper direct key insertion path.
    pub(crate) fn ensure_frame_script_key_at(&mut self, layer_id: &str, frame: u32) {
        let symbol_id = self.symbol_id().to_owned();
        let needs_motion_split = self
            .project
            .symbol(&symbol_id)
            .and_then(|symbol| {
                symbol
                    .timeline
                    .layers
                    .iter()
                    .find(|layer| layer.id == layer_id)
            })
            .is_some_and(|layer| {
                layer
                    .keyframes
                    .iter()
                    .find(|key| key.frame == frame)
                    .is_some_and(|key| key.keyed_properties.is_some())
                    || motion_span(layer, frame).is_some()
            });
        if needs_motion_split
            && edit_frames(
                &mut self.project,
                &symbol_id,
                TimelineEdit::ConvertToKeyframes {
                    range: FrameRange {
                        layers: vec![layer_id.to_owned()],
                        start: frame,
                        end: frame,
                    },
                    blank: false,
                },
            )
            .is_ok()
        {
            return;
        }
        Self::ensure_key_at_project(&mut self.project, &symbol_id, layer_id, frame, false);
    }

    fn ensure_key_at_project(
        project: &mut Project,
        symbol_id: &str,
        layer_id: &str,
        frame: u32,
        blank: bool,
    ) {
        if frame >= 1_000_000 {
            return;
        }
        let fps = f64::from(project.fps);
        let Some(old_count) = project
            .symbol(symbol_id)
            .map(|symbol| symbol.timeline.frame_count)
        else {
            return;
        };
        if frame >= old_count {
            let new_count = frame + 1;
            let mut pinned_other = false;
            {
                let Some(timeline) = project
                    .symbol_mut(symbol_id)
                    .map(|symbol| &mut symbol.timeline)
                else {
                    return;
                };
                for other in &mut timeline.layers {
                    if other.id == layer_id {
                        continue;
                    }
                    if other.properties.role == LayerRole::Folder {
                        if other.properties.end_frame.is_some() {
                            other.properties.end_frame = Some(new_count);
                        }
                    } else if other.properties.end_frame.is_none() {
                        other.properties.end_frame = Some(old_count);
                        pinned_other = true;
                    }
                }
                timeline.frame_count = new_count;
            }
            if pinned_other {
                project.format_version = project.format_version.max(5);
            }
        }
        let Some(symbol) = project.symbol_mut(symbol_id) else {
            return;
        };
        let Some(layer) = symbol
            .timeline
            .layers
            .iter_mut()
            .find(|layer| layer.id == layer_id)
        else {
            return;
        };
        if let Some(end) = &mut layer.properties.end_frame {
            *end = (*end).max(frame + 1);
        }
        if layer.keyframes.is_empty() && frame > 0 {
            layer.keyframes.push(Keyframe::default());
        }
        if let Some(key) = layer.keyframes.iter_mut().find(|key| key.frame == frame) {
            if blank {
                key.elements.clear();
                key.tween = None;
                key.video = None;
            }
            return;
        }
        let sampled = sample_layer_authored_pose_at_fps(layer, frame, fps);
        let motion = motion_span(layer, frame).map(|(start, ..)| (start.tween, start.tween_kind));
        let mut key = if blank {
            Keyframe {
                frame,
                elements: vec![],
                tween: None,
                label: String::new(),
                ..Default::default()
            }
        } else {
            layer.key_at(frame).cloned().unwrap_or(Keyframe {
                frame,
                elements: vec![],
                tween: None,
                label: String::new(),
                ..Default::default()
            })
        };
        if !blank {
            key.elements = sampled;
        }
        key.keyed_properties = None;
        key.motion_keys = None;
        if let Some((tween, kind)) = motion.filter(|_| !blank) {
            // Inside a motion tween the new key is a ◆ property key; the edit that follows
            // keys exactly the properties it changes (`record_motion_property_keys`).
            key.tween = tween;
            key.tween_kind = kind;
            key.keyed_properties = Some(vec![]);
            key.motion_keys = Some(vec![]);
            // These settings belong only to the span start. A cloned ◆ must not accidentally
            // become a second source of object tracks, paths, eases, guide options or rotation.
            key.motion_tracks.clear();
            key.motion_path = None;
            key.property_eases.clear();
            key.orient_to_path = false;
            key.sync_symbols = false;
            key.snap_to_guide = false;
            key.classic_rotate_turns = 0;
            key.classic_rotate_dir = ClassicRotateDirection::Auto;
            key.tween_scale = true;
            key.roving = false;
        }
        key.frame = frame;
        key.label.clear();
        // A frame sound belongs to the keyframe it was attached to; copying it would play twice.
        key.sound = None;
        let prev_video = layer
            .key_at(frame)
            .and_then(|prev| prev.video.clone().map(|span| (prev.frame, span)));
        key.video = if blank {
            None
        } else if let Some((prev_frame, span)) = prev_video {
            match span.sync {
                neoflash_core::VideoSyncMode::Stream => {
                    if let Ok((left, right)) =
                        neoflash_core::split_video_span_at(&span, prev_frame, frame, fps.max(1.0))
                    {
                        if let Some(prev_key) =
                            layer.keyframes.iter_mut().find(|k| k.frame == prev_frame)
                        {
                            prev_key.video = Some(left);
                        }
                        Some(right)
                    } else {
                        None
                    }
                }
                neoflash_core::VideoSyncMode::Event | neoflash_core::VideoSyncMode::Stop => None,
            }
        } else {
            None
        };
        layer.keyframes.push(key);
        layer.keyframes.sort_by_key(|key| key.frame);
    }
    pub(crate) fn ensure_selected_key(&mut self) {
        if let Some(target) = self.selection.single().cloned() {
            self.ensure_key_for(&target.layer, false);
        }
    }
    pub fn delete_selected(&mut self) {
        self.finish_edits();
        if self.tool == crate::app::Tool::Subselect && self.delete_selected_vector_points() {
            return;
        }
        let targets = self.sampled_targets();
        if targets.is_empty() {
            return;
        }
        let mut layer_order = Vec::<Id>::new();
        let mut by_layer = std::collections::HashMap::<Id, std::collections::HashSet<Id>>::new();
        for (target, _) in targets {
            let entry = by_layer.entry(target.layer.clone()).or_insert_with(|| {
                layer_order.push(target.layer);
                std::collections::HashSet::new()
            });
            entry.insert(target.element);
        }
        self.playing = false;
        self.transact(|editor| {
            let frame = editor.frame;
            for layer_id in &layer_order {
                let Some(remove_ids) = by_layer.get(layer_id) else {
                    continue;
                };
                editor.ensure_key_for(layer_id, false);
                if let Some(layer) = editor
                    .symbol_mut()
                    .timeline
                    .layers
                    .iter_mut()
                    .find(|l| &l.id == layer_id)
                    && let Some(key) = layer.key_at_mut(frame)
                {
                    key.elements
                        .retain(|element| !remove_ids.contains(&element.id));
                }
            }
            editor.prune_authoring_groups();
            editor.clear_selection();
        });
    }
    pub fn duplicate(&mut self) {
        self.finish_edits();
        let targets = self.sampled_targets();
        if targets.is_empty() {
            return;
        }
        self.playing = false;
        self.transact(|editor| {
            editor.duplicate_targets_with_offset(targets, 16., 16.);
        });
    }

    pub(crate) fn duplicate_targets_with_offset(
        &mut self,
        targets: Vec<(SelectionTarget, Element)>,
        dx: f64,
        dy: f64,
    ) -> Vec<(SelectionTarget, Transform)> {
        let mut copies = Vec::with_capacity(targets.len());
        let mut copy_transforms = Vec::with_capacity(targets.len());
        let mut remap = std::collections::HashMap::new();
        for (target, mut element) in targets {
            self.ensure_key_for(&target.layer, false);
            element.id = new_id("object");
            remap.insert(
                (target.layer.clone(), target.element.clone()),
                element.id.clone(),
            );
            element.name = format!(
                "{}_copy_{}",
                element.name,
                element.id.rsplit('-').next().unwrap_or("1")
            );
            element.transform.x += dx;
            element.transform.y += dy;
            let copy_target = SelectionTarget {
                layer: target.layer.clone(),
                element: element.id.clone(),
            };
            copy_transforms.push((copy_target.clone(), element.transform));
            copies.push(copy_target);
            let index = self.target_layer_index(&target).unwrap();
            let frame = self.frame;
            self.symbol_mut().timeline.layers[index]
                .key_at_mut(frame)
                .unwrap()
                .elements
                .push(element);
        }
        for layer in &mut self.symbol_mut().timeline.layers {
            let group_copies = layer
                .properties
                .groups
                .iter()
                .filter_map(|group| {
                    let members = group
                        .members
                        .iter()
                        .filter_map(|id| remap.get(&(layer.id.clone(), id.clone())).cloned())
                        .collect::<Vec<_>>();
                    (!members.is_empty()).then(|| AuthoringGroup {
                        id: new_id("group"),
                        name: group.name.clone(),
                        members,
                    })
                })
                .collect::<Vec<_>>();
            layer.properties.groups.extend(group_copies);
        }
        self.set_selection(copies);
        copy_transforms
    }

    /// Nudge all editable selected placements by `(dx, dy)` in stage coordinates as one Undo step.
    pub(crate) fn nudge_selection(&mut self, dx: f64, dy: f64) -> bool {
        if (dx == 0.0 && dy == 0.0) || !dx.is_finite() || !dy.is_finite() {
            return false;
        }
        let [dx, dy] = self.stage_mapping().stage_delta_to_local([dx, dy]);
        if (dx == 0.0 && dy == 0.0) || !dx.is_finite() || !dy.is_finite() {
            return false;
        }
        self.finish_edits();
        let targets = self.sampled_targets();
        if targets.is_empty() {
            return false;
        }
        if targets.iter().any(|(_, el)| {
            let nx = el.transform.x + dx;
            let ny = el.transform.y + dy;
            !nx.is_finite() || !ny.is_finite() || nx.abs() > 1e12 || ny.abs() > 1e12
        }) {
            return false;
        }
        self.playing = false;
        let selected_set: std::collections::HashSet<SelectionTarget> =
            targets.iter().map(|(t, _)| t.clone()).collect();
        self.transact(|editor| {
            let multiple = editor.timeline_edit.edit_multiple;
            let (start, end) = if multiple {
                editor.onion_range()
            } else {
                (editor.frame, editor.frame)
            };
            let mut split_layers = Vec::new();
            for (target, _) in &targets {
                if split_layers.contains(&target.layer) {
                    continue;
                }
                let should_split = if !multiple {
                    true
                } else {
                    editor
                        .symbol()
                        .timeline
                        .layers
                        .iter()
                        .find(|l| l.id == target.layer)
                        .and_then(|l| l.key_at(editor.frame))
                        .is_some_and(|k| {
                            !(start..=end).contains(&k.frame)
                                && k.elements.iter().any(|e| e.id == target.element)
                        })
                };
                if should_split {
                    split_layers.push(target.layer.clone());
                }
            }
            for layer_id in &split_layers {
                editor.ensure_key_for(layer_id, false);
            }
            let frame = editor.frame;
            let sym = editor.symbol().clone();
            let soloed_ids: std::collections::HashSet<String> = sym
                .timeline
                .layers
                .iter()
                .filter(|l| editor.is_layer_id_effectively_soloed(&l.id))
                .map(|l| l.id.clone())
                .collect();
            for layer in &mut editor.symbol_mut().timeline.layers {
                if layer.properties.role == LayerRole::Folder
                    || !layer_effectively_visible(&sym.timeline, layer)
                    || layer_effectively_locked(&sym.timeline, layer)
                    || !soloed_ids.contains(&layer.id)
                {
                    continue;
                }
                let layer_id = layer.id.clone();
                if multiple {
                    for key in &mut layer.keyframes {
                        if !(start..=end).contains(&key.frame) {
                            continue;
                        }
                        for elem in &mut key.elements {
                            if selected_set.contains(&SelectionTarget {
                                layer: layer_id.clone(),
                                element: elem.id.clone(),
                            }) {
                                let nx = elem.transform.x + dx;
                                let ny = elem.transform.y + dy;
                                if nx.is_finite()
                                    && ny.is_finite()
                                    && nx.abs() <= 1e12
                                    && ny.abs() <= 1e12
                                {
                                    elem.transform.x = nx;
                                    elem.transform.y = ny;
                                }
                            }
                        }
                    }
                } else if let Some(key) = layer.key_at_mut(frame) {
                    for elem in &mut key.elements {
                        if selected_set.contains(&SelectionTarget {
                            layer: layer_id.clone(),
                            element: elem.id.clone(),
                        }) {
                            elem.transform.x += dx;
                            elem.transform.y += dy;
                        }
                    }
                }
            }
            if let Some((pivot_targets, gp)) = &mut editor.authoring_modify.group_pivot
                && *pivot_targets == editor.selection.targets
            {
                gp[0] += dx;
                gp[1] += dy;
            }
        });
        true
    }
}
