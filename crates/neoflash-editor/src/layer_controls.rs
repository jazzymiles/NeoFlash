//! Timeline layer commands commit a complete, valid document in one undo step.
use crate::app::Editor;
use crate::theme::DesignUi as _;
use eframe::egui;
use neoflash_core::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

type SelectedLayerRows = HashMap<(Id, Id), BTreeSet<Id>>;

#[derive(Clone, PartialEq, Eq)]
struct DeselectedLayerState {
    layer_count: usize,
    layer_index: usize,
    stage_selection: Vec<Id>,
}

static SELECTED_LAYER_ROWS: LazyLock<Mutex<SelectedLayerRows>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static DESELECTED_LAYER_SYMBOLS: LazyLock<Mutex<HashMap<(Id, Id), DeselectedLayerState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn prune_closed_session_layer_state(closed_session_key: &str) {
    if let Ok(mut guard) = SELECTED_LAYER_ROWS.lock() {
        guard.retain(|(sess, _), _| sess != closed_session_key);
    }
    if let Ok(mut guard) = DESELECTED_LAYER_SYMBOLS.lock() {
        guard.retain(|(sess, _), _| sess != closed_session_key);
    }
}

#[derive(Clone)]
struct LayerClipboard {
    layers: Vec<Layer>,
    frames: u32,
    source_session: String,
    scripts: Vec<FrameScript>,
    donor_symbols: Vec<Symbol>,
    donor_scene_ids: HashSet<String>,
    donor_resources: Vec<ResourceUnit>,
    donor_sources: Vec<SourceUnit>,
}
fn blank_layer(name: String, role: LayerRole, parent: Option<Id>) -> Layer {
    Layer {
        id: new_id("layer"),
        name,
        visible: true,
        locked: false,
        properties: LayerProperties {
            role,
            parent,
            ..Default::default()
        },
        keyframes: if role == LayerRole::Folder {
            vec![]
        } else {
            vec![Keyframe {
                frame: 0,
                elements: vec![],
                tween: None,
                label: String::new(),
                ..Default::default()
            }]
        },
    }
}
fn group_indices(layers: &[Layer], selected: usize) -> Vec<usize> {
    let mut ids = HashSet::from([layers[selected].id.clone()]);
    loop {
        let before = ids.len();
        for layer in layers {
            if layer
                .properties
                .parent
                .as_ref()
                .is_some_and(|id| ids.contains(id))
                || layer
                    .properties
                    .mask
                    .as_ref()
                    .is_some_and(|id| ids.contains(id))
                || layer
                    .properties
                    .motion_guide
                    .as_ref()
                    .is_some_and(|id| ids.contains(id))
            {
                ids.insert(layer.id.clone());
            }
        }
        if ids.len() == before {
            break;
        }
    }
    layers
        .iter()
        .enumerate()
        .filter_map(|(index, layer)| ids.contains(&layer.id).then_some(index))
        .collect()
}

/// Indices of `targets`, all of their folder/mask/guide descendants, any mask or motion-guide
/// layers referenced by those rows, and every ancestor folder along `properties.parent` up to root.
fn isolate_kept_layer_indices(layers: &[Layer], targets: Vec<usize>) -> HashSet<usize> {
    let by_id: HashMap<&str, usize> = layers
        .iter()
        .enumerate()
        .map(|(idx, layer)| (layer.id.as_str(), idx))
        .collect();
    let mut kept: HashSet<usize> = targets
        .into_iter()
        .filter(|&ti| ti < layers.len())
        .flat_map(|ti| group_indices(layers, ti))
        .collect();
    let aux_indices: Vec<usize> = kept
        .iter()
        .flat_map(|&idx| {
            let props = &layers[idx].properties;
            [props.mask.as_deref(), props.motion_guide.as_deref()]
                .into_iter()
                .flatten()
                .filter_map(|id| by_id.get(id).copied())
        })
        .collect();
    kept.extend(aux_indices);
    let seeds: Vec<usize> = kept.iter().copied().collect();
    for seed in seeds {
        let mut cursor = layers[seed].properties.parent.as_deref();
        let mut visited = HashSet::from([seed]);
        while let Some(parent_id) = cursor {
            let Some(&parent_idx) = by_id.get(parent_id) else {
                break;
            };
            if !visited.insert(parent_idx) {
                break;
            }
            kept.insert(parent_idx);
            cursor = layers[parent_idx].properties.parent.as_deref();
        }
    }
    kept
}
pub(crate) fn layer_group_indices(layers: &[Layer], selected: usize) -> Vec<usize> {
    group_indices(layers, selected)
}
pub(crate) fn visible_layer_indices(timeline: &Timeline) -> Vec<usize> {
    // Serialized layers paint back to front. Display siblings front to back,
    // while keeping folder/mask headers above their children.
    let indices: HashMap<_, _> = timeline
        .layers
        .iter()
        .enumerate()
        .map(|(index, layer)| (layer.id.as_str(), index))
        .collect();
    let mut children = vec![Vec::new(); timeline.layers.len()];
    let mut roots = Vec::new();
    for (index, layer) in timeline.layers.iter().enumerate() {
        let parent = layer
            .properties
            .mask
            .as_ref()
            .or(layer.properties.motion_guide.as_ref())
            .or(layer.properties.parent.as_ref())
            .and_then(|id| indices.get(id.as_str()).copied());
        if let Some(parent) = parent {
            children[parent].push(index);
        } else {
            roots.push(index);
        }
    }
    let mut visible = Vec::with_capacity(timeline.layers.len());
    let mut stack = roots;
    let mut visited = HashSet::new();
    while let Some(index) = stack.pop() {
        if !visited.insert(index) {
            continue;
        }
        visible.push(index);
        let layer = &timeline.layers[index];
        if layer.properties.role != LayerRole::Folder || !layer.properties.collapsed {
            stack.extend(children[index].iter().copied());
        }
    }
    visible
}
/// NF2 `TL Layer` type of a document layer. Folders follow their collapsed state; a normal layer
/// with a mask is Masked; a guide that guides a layer is a Motion guide. The editor has no sound,
/// video or armature layers yet.
pub(crate) fn layer_kind(
    timeline: &Timeline,
    layer: &Layer,
) -> neoflash_ui::components::timeline::LayerKind {
    use neoflash_ui::components::timeline::LayerKind;
    match layer.properties.role {
        LayerRole::Folder if layer.properties.collapsed => LayerKind::FolderClosed,
        LayerRole::Folder => LayerKind::FolderOpen,
        LayerRole::Guide
            if timeline
                .layers
                .iter()
                .any(|l| l.properties.motion_guide.as_ref() == Some(&layer.id)) =>
        {
            LayerKind::MotionGuide
        }
        LayerRole::Guide => LayerKind::Guide,
        LayerRole::Mask => LayerKind::Mask,
        LayerRole::Normal if layer.properties.mask.is_some() => LayerKind::Masked,
        // Keys holding only frame sounds (no artwork) make a Sound layer.
        LayerRole::Normal
            if layer.keyframes.iter().any(|k| k.sound.is_some())
                && layer.keyframes.iter().all(|k| k.elements.is_empty()) =>
        {
            LayerKind::Sound
        }
        LayerRole::Normal => LayerKind::Layer,
    }
}
/// Nesting depth under folders and masks (`Indent 1`, `Indent 2`, …), matching
/// [`visible_layer_indices`]: a mask link wins over the folder parent.
pub(crate) fn layer_depth(timeline: &Timeline, layer: &Layer) -> usize {
    let mut depth = 0;
    let mut seen = HashSet::from([layer.id.as_str()]);
    let mut current = layer;
    while let Some(parent) = current
        .properties
        .mask
        .as_ref()
        .or(current.properties.motion_guide.as_ref())
        .or(current.properties.parent.as_ref())
        .and_then(|id| timeline.layers.iter().find(|l| &l.id == id))
    {
        if !seen.insert(parent.id.as_str()) {
            break;
        }
        depth += 1;
        current = parent;
    }
    depth
}
/// Layer outline colour (document data) as an egui colour for the `TL Toggle` swatch.
pub(crate) fn layer_color(layer: &Layer) -> egui::Color32 {
    let color = layer_outline_color(layer);
    egui::Color32::from_rgb(color[0], color[1], color[2])
}

/// R-040: the 14 Flash layer blend modes in the 6 approved menu groups.
pub(crate) const BLEND_MODE_GROUPS: [&[BlendMode]; 6] = [
    &[BlendMode::Normal, BlendMode::Layer],
    &[BlendMode::Darken, BlendMode::Multiply],
    &[BlendMode::Lighten, BlendMode::Screen, BlendMode::Add],
    &[BlendMode::Overlay, BlendMode::Hardlight],
    &[
        BlendMode::Difference,
        BlendMode::Subtract,
        BlendMode::Invert,
    ],
    &[BlendMode::Alpha, BlendMode::Erase],
];

/// Nearest ancestor folder's non-`Normal` blend mode (`R-040`), if any.
pub(crate) fn inherited_folder_blend_mode(timeline: &Timeline, layer: &Layer) -> Option<BlendMode> {
    let mut seen = HashSet::from([layer.id.as_str()]);
    let mut current = layer;
    while let Some(parent_id) = current.properties.parent.as_deref() {
        if !seen.insert(parent_id) {
            break;
        }
        let Some(parent) = timeline.layers.iter().find(|l| l.id == parent_id) else {
            break;
        };
        if !parent.properties.blend_mode.is_normal() {
            return Some(parent.properties.blend_mode);
        }
        current = parent;
    }
    None
}

/// Select / submenu label for a layer's blend mode (`R-040`): shows
/// `Blending: Inherited (<mode>)` when a parent folder has a non-`Normal` blend mode and the
/// layer's own mode is `Normal`.
pub(crate) fn layer_blending_select_label(
    own_mode: BlendMode,
    inherited_folder_mode: Option<BlendMode>,
) -> String {
    if own_mode.is_normal()
        && let Some(inherited) = inherited_folder_mode.filter(|m| !m.is_normal())
    {
        format!("Blending: Inherited ({})", inherited.label())
    } else {
        format!("Blending: {}", own_mode.label())
    }
}

/// Populate the 6-group 14-mode `R-040` blend-mode menu.
pub(crate) fn populate_blend_mode_menu(
    ui: &mut egui::Ui,
    current: BlendMode,
    mut on_pick: impl FnMut(BlendMode),
) {
    for (gi, group) in BLEND_MODE_GROUPS.iter().enumerate() {
        if gi > 0 {
            neoflash_ui::components::menu_separator(ui);
        }
        for &mode in *group {
            if ui
                .add(neoflash_ui::components::MenuItem::new(mode.label()).checked(current == mode))
                .clicked()
            {
                on_pick(mode);
                ui.close();
            }
        }
    }
}

/// Populate the 3-mode `R-048` / `R-049` mask-mode menu (`Geometry`, `Alpha`, `Luminance`).
pub(crate) fn populate_mask_mode_menu(
    ui: &mut egui::Ui,
    current: MaskMode,
    mut on_pick: impl FnMut(MaskMode),
) {
    for mode in MaskMode::ALL {
        if ui
            .add(neoflash_ui::components::MenuItem::new(mode.label()).checked(current == mode))
            .clicked()
        {
            on_pick(mode);
            ui.close();
        }
    }
}

fn folder_is_descendant_of(layers: &[Layer], candidate_folder_id: &str, ancestor_id: &str) -> bool {
    if candidate_folder_id == ancestor_id {
        return true;
    }
    let mut seen = HashSet::from([candidate_folder_id]);
    let mut current = layers.iter().find(|l| l.id == candidate_folder_id);
    while let Some(layer) = current {
        let Some(parent_id) = layer.properties.parent.as_deref() else {
            break;
        };
        if parent_id == ancestor_id {
            return true;
        }
        if !seen.insert(parent_id) {
            break;
        }
        current = layers.iter().find(|l| l.id == parent_id);
    }
    false
}

#[derive(Clone)]
pub(crate) struct LayerOutlineDraft {
    pub(crate) symbol: Id,
    pub(crate) layer: Id,
    pub(crate) anchor: egui::Rect,
    pub(crate) initial_outline_color: Option<[u8; 3]>,
    pub(crate) color: Color,
    pub(crate) just_opened: bool,
}

impl Editor {
    fn selected_layers_key(&self) -> (Id, Id) {
        (self.clipboard.session.clone(), self.symbol_id().to_owned())
    }

    pub(crate) fn clear_selected_layer_rows(&mut self) {
        if let Ok(mut guard) = SELECTED_LAYER_ROWS.lock() {
            guard.remove(&self.selected_layers_key());
        }
    }

    pub(crate) fn clear_layer_deselection(&self) {
        if let Ok(mut guard) = DESELECTED_LAYER_SYMBOLS.lock() {
            guard.remove(&self.selected_layers_key());
        }
    }

    pub(crate) fn sync_deselected_layer_index(&self) {
        if let Ok(mut guard) = DESELECTED_LAYER_SYMBOLS.lock()
            && let Some(state) = guard.get_mut(&self.selected_layers_key())
        {
            state.layer_index = self.layer;
            state.layer_count = self.symbol().timeline.layers.len();
        }
    }

    pub(crate) fn are_layers_deselected(&self) -> bool {
        let key = self.selected_layers_key();
        let state = DESELECTED_LAYER_SYMBOLS.lock().ok().and_then(|mut guard| {
            let st = guard.get_mut(&key)?;
            if self.selection.targets.is_empty() && !st.stage_selection.is_empty() {
                st.stage_selection.clear();
            }
            Some(st.clone())
        });
        let Some(state) = state else {
            return false;
        };
        let stage_reselected = !self.selection.targets.is_empty()
            && self
                .selection
                .targets
                .iter()
                .map(|t| t.element.as_str())
                .ne(state.stage_selection.iter().map(String::as_str));
        if self.symbol().timeline.layers.len() > state.layer_count
            || self.layer != state.layer_index
            || self.timeline_edit.focused
            || self.frame_range().is_some()
            || stage_reselected
        {
            self.clear_layer_deselection();
            return false;
        }
        true
    }

    pub(crate) fn deselect_all_layers(&mut self) {
        self.finish_edits();
        self.timeline_key_drag = None;
        let key = self.selected_layers_key();
        if let Ok(mut guard) = SELECTED_LAYER_ROWS.lock() {
            guard.remove(&key);
        }
        self.clear_timeline_frame_selection();
        self.timeline_edit.focused = false;
        let state = DeselectedLayerState {
            layer_count: self.symbol().timeline.layers.len(),
            layer_index: self.layer,
            stage_selection: self
                .selection
                .targets
                .iter()
                .map(|t| t.element.clone())
                .collect(),
        };
        if let Ok(mut guard) = DESELECTED_LAYER_SYMBOLS.lock() {
            guard.insert(key, state);
        }
    }

    pub(crate) fn selected_layer_indices(&self) -> Vec<usize> {
        if self.are_layers_deselected() {
            return Vec::new();
        }
        let layers = &self.symbol().timeline.layers;
        let extra = SELECTED_LAYER_ROWS
            .lock()
            .ok()
            .and_then(|guard| guard.get(&self.selected_layers_key()).cloned())
            .unwrap_or_default();
        let mut indices: Vec<usize> = layers
            .iter()
            .enumerate()
            .filter_map(|(i, l)| (i == self.layer || extra.contains(&l.id)).then_some(i))
            .collect();
        if indices.is_empty() && self.layer < layers.len() {
            indices.push(self.layer);
        }
        indices
    }

    pub(crate) fn is_layer_row_selected(&self, index: usize) -> bool {
        if self.are_layers_deselected() {
            return false;
        }
        if index == self.layer {
            return true;
        }
        let Some(layer) = self.symbol().timeline.layers.get(index) else {
            return false;
        };
        SELECTED_LAYER_ROWS
            .lock()
            .ok()
            .and_then(|guard| {
                guard
                    .get(&self.selected_layers_key())
                    .map(|set| set.contains(&layer.id))
            })
            .unwrap_or(false)
    }

    pub(crate) fn target_layer_indices(&self, index: usize) -> Vec<usize> {
        if self.is_layer_row_selected(index) {
            let sel = self.selected_layer_indices();
            if !sel.is_empty() {
                return sel;
            }
        }
        vec![index]
    }

    /// Select a timeline layer row with optional `Shift` (visual range) or `⌘` / `Ctrl` (toggle).
    pub(crate) fn select_layer_row(&mut self, index: usize, shift: bool, command: bool) {
        let layers = &self.symbol().timeline.layers;
        if index >= layers.len() {
            return;
        }
        let was_deselected = self.are_layers_deselected();
        self.clear_layer_deselection();
        let previous_layer = self.layer;
        let key = self.selected_layers_key();
        if shift && !was_deselected {
            let rows = visible_layer_indices(&self.symbol().timeline);
            let anchor_pos = rows.iter().position(|&i| i == self.layer);
            let target_pos = rows.iter().position(|&i| i == index);
            let mut set = SELECTED_LAYER_ROWS
                .lock()
                .ok()
                .and_then(|guard| guard.get(&key).cloned())
                .unwrap_or_default();
            if let (Some(a), Some(b)) = (anchor_pos, target_pos) {
                for &row_idx in &rows[a.min(b)..=a.max(b)] {
                    set.insert(layers[row_idx].id.clone());
                }
            } else {
                for layer in &layers[self.layer.min(index)..=self.layer.max(index)] {
                    set.insert(layer.id.clone());
                }
            }
            if let Ok(mut guard) = SELECTED_LAYER_ROWS.lock() {
                guard.insert(key, set);
            }
            self.layer = index;
        } else if command && !was_deselected {
            let mut set = SELECTED_LAYER_ROWS
                .lock()
                .ok()
                .and_then(|guard| guard.get(&key).cloned())
                .unwrap_or_default();
            if let Some(current) = layers.get(self.layer) {
                set.insert(current.id.clone());
            }
            let clicked_id = layers[index].id.clone();
            if set.contains(&clicked_id) && set.len() > 1 {
                set.remove(&clicked_id);
                if self.layer == index
                    && let Some(next_idx) = layers.iter().position(|l| set.contains(&l.id))
                {
                    self.layer = next_idx;
                }
            } else {
                set.insert(clicked_id);
                self.layer = index;
            }
            if let Ok(mut guard) = SELECTED_LAYER_ROWS.lock() {
                guard.insert(key, set);
            }
        } else {
            if let Ok(mut guard) = SELECTED_LAYER_ROWS.lock() {
                guard.remove(&key);
            }
            self.layer = index;
        }
        if was_deselected || self.layer != previous_layer {
            self.clear_timeline_frame_selection();
        }
    }

    pub(crate) fn toggle_selected_layers_visibility(&mut self, index: usize) {
        let Some(target_visible) = self.symbol().timeline.layers.get(index).map(|l| !l.visible)
        else {
            return;
        };
        let targets = self.target_layer_indices(index);
        self.layer_change(move |p, id| {
            let layers = &mut p.symbol_mut(id).unwrap().timeline.layers;
            for i in targets {
                if let Some(l) = layers.get_mut(i) {
                    l.visible = target_visible;
                }
            }
        });
    }

    pub(crate) fn toggle_selected_layers_lock(&mut self, index: usize) {
        let Some(target_locked) = self.symbol().timeline.layers.get(index).map(|l| !l.locked)
        else {
            return;
        };
        let targets = self.target_layer_indices(index);
        self.layer_change(move |p, id| {
            let layers = &mut p.symbol_mut(id).unwrap().timeline.layers;
            for i in targets {
                if let Some(l) = layers.get_mut(i)
                    && l.properties.role != LayerRole::Folder
                {
                    l.locked = target_locked;
                }
            }
        });
    }

    pub(crate) fn toggle_selected_layers_outline(&mut self, index: usize) {
        let targets = self.target_layer_indices(index);
        if targets.len() <= 1 {
            if let Some(layer) = self.symbol().timeline.layers.get(index).cloned() {
                self.toggle_layer_outline(&layer);
            }
            return;
        }
        let Some(target_outline) = self
            .symbol()
            .timeline
            .layers
            .get(index)
            .map(|l| !l.properties.outline)
        else {
            return;
        };
        self.layer_change(move |p, id| {
            let layers = &mut p.symbol_mut(id).unwrap().timeline.layers;
            for i in targets {
                if let Some(l) = layers.get_mut(i)
                    && l.properties.role != LayerRole::Folder
                {
                    l.properties.outline = target_outline;
                }
            }
        });
    }

    /// Reparent `layer_id` (and any other currently selected layer rows when `layer_id` is in the
    /// multi-selection) into `folder_id` (`Some(fid)`) or out to root (`None`) in one Undo step.
    pub(crate) fn reparent_timeline_layer_to_folder(
        &mut self,
        layer_id: &str,
        folder_id: Option<&str>,
    ) {
        let layers = &self.symbol().timeline.layers;
        let Some(primary_idx) = layers.iter().position(|l| l.id == layer_id) else {
            return;
        };
        if let Some(fid) = folder_id
            && !layers
                .iter()
                .any(|l| l.id == fid && l.properties.role == LayerRole::Folder)
        {
            return;
        }
        let active_id = layers.get(self.layer).map(|l| l.id.clone());
        let targets = self.target_layer_indices(primary_idx);
        let target_ids: Vec<Id> = targets
            .into_iter()
            .filter_map(|i| layers.get(i).map(|l| l.id.clone()))
            .collect();
        let new_parent = folder_id.map(str::to_owned);
        self.layer_change(move |project, symbol| {
            let layers = &mut project.symbol_mut(symbol).unwrap().timeline.layers;
            if let Some(fid) = new_parent.as_deref() {
                for tid in &target_ids {
                    if folder_is_descendant_of(layers, fid, tid) {
                        return;
                    }
                }
                if let Some(folder) = layers.iter_mut().find(|l| l.id == fid) {
                    folder.properties.collapsed = false;
                }
            }
            let target_set: HashSet<Id> = target_ids.into_iter().collect();
            let mut reparented_ids: HashSet<Id> = HashSet::new();
            for layer in layers.iter_mut() {
                let linked_to_target = layer
                    .properties
                    .mask
                    .as_ref()
                    .is_some_and(|m| target_set.contains(m))
                    || layer
                        .properties
                        .motion_guide
                        .as_ref()
                        .is_some_and(|g| target_set.contains(g));
                if target_set.contains(&layer.id) || linked_to_target {
                    layer.properties.parent = new_parent.clone();
                    reparented_ids.insert(layer.id.clone());
                    if layer
                        .properties
                        .mask
                        .as_ref()
                        .is_some_and(|m| !target_set.contains(m))
                    {
                        layer.properties.mask = None;
                    }
                    if layer
                        .properties
                        .motion_guide
                        .as_ref()
                        .is_some_and(|g| !target_set.contains(g))
                    {
                        layer.properties.motion_guide = None;
                    }
                }
            }
            if let Some(fid) = new_parent.as_deref()
                && !reparented_ids.is_empty()
            {
                let moved_indices: HashSet<usize> = layers
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| reparented_ids.contains(&l.id))
                    .flat_map(|(i, _)| group_indices(layers, i))
                    .collect();
                let mut moving = Vec::with_capacity(moved_indices.len());
                let mut remaining = Vec::with_capacity(layers.len() - moved_indices.len());
                for (i, layer) in std::mem::take(layers).into_iter().enumerate() {
                    if moved_indices.contains(&i) {
                        moving.push(layer);
                    } else {
                        remaining.push(layer);
                    }
                }
                let insert_at = if let Some(folder_pos) = remaining.iter().position(|l| l.id == fid)
                {
                    let existing_group = group_indices(&remaining, folder_pos);
                    let max_above = existing_group.into_iter().filter(|&i| i > folder_pos).max();
                    max_above.map_or(folder_pos, |top| top + 1)
                } else {
                    remaining.len()
                };
                remaining.splice(insert_at..insert_at, moving);
                *layers = remaining;
            }
        });
        if let Some(aid) = active_id
            && let Some(pos) = self
                .symbol()
                .timeline
                .layers
                .iter()
                .position(|l| l.id == aid)
        {
            self.layer = pos;
        }
    }

    /// Reorder `layer_id` in visual row order and optionally reparent it to `new_parent` in one
    /// Undo step (`new_parent = Some(Some(folder_id))` moves into a folder; `Some(None)` moves to
    /// root; `None` keeps existing parent).
    pub(crate) fn drop_timeline_layer_visual(
        &mut self,
        layer_id: &str,
        before: Option<&str>,
        new_parent: Option<Option<&str>>,
    ) {
        let layers = &self.symbol().timeline.layers;
        let Some(index) = layers.iter().position(|layer| layer.id == layer_id) else {
            return;
        };
        let targets = self.target_layer_indices(index);
        let moved: HashSet<_> = targets
            .into_iter()
            .flat_map(|ti| group_indices(layers, ti))
            .collect();
        let insertion = if let Some(target) = before {
            let Some(target) = layers.iter().position(|layer| layer.id == target) else {
                return;
            };
            if moved.contains(&target) {
                if let Some(parent_opt) = new_parent {
                    self.reparent_timeline_layer_to_folder(layer_id, parent_opt);
                }
                return;
            }
            let end = group_indices(layers, target)
                .into_iter()
                .filter(|i| !moved.contains(i))
                .max()
                .unwrap_or(target);
            layers
                .iter()
                .enumerate()
                .find(|(i, _)| *i > end && !moved.contains(i))
                .map(|(_, layer)| layer.id.clone())
        } else {
            layers
                .iter()
                .enumerate()
                .find(|(i, _)| !moved.contains(i))
                .map(|(_, layer)| layer.id.clone())
        };
        let parent_override = new_parent.map(|opt| opt.map(str::to_owned));
        self.reorder_and_reparent_timeline_layer(layer_id, insertion.as_deref(), parent_override);
    }
    /// A drop above a visual row belongs after that row's group in painter
    /// order. A drop below every visual row belongs at painter index zero.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn reorder_timeline_layer_visual(&mut self, layer_id: &str, before: Option<&str>) {
        let layers = &self.symbol().timeline.layers;
        let Some(index) = layers.iter().position(|layer| layer.id == layer_id) else {
            return;
        };
        let moved: HashSet<_> = group_indices(layers, index).into_iter().collect();
        let insertion = if let Some(target) = before {
            let Some(target) = layers.iter().position(|layer| layer.id == target) else {
                return;
            };
            if moved.contains(&target) {
                return;
            }
            let end = group_indices(layers, target)
                .into_iter()
                .filter(|i| !moved.contains(i))
                .max()
                .unwrap_or(target);
            layers
                .iter()
                .enumerate()
                .find(|(i, _)| *i > end && !moved.contains(i))
                .map(|(_, layer)| layer.id.clone())
        } else {
            layers
                .iter()
                .enumerate()
                .find(|(i, _)| !moved.contains(i))
                .map(|(_, layer)| layer.id.clone())
        };
        self.reorder_timeline_layer(layer_id, insertion.as_deref());
    }

    fn outline_draft_id(&self) -> egui::Id {
        egui::Id::new(("layer-outline-color", &self.clipboard.session))
    }
    /// The outline colour picker is a custom `Area`, not an `egui::Popup`, so shared shortcut
    /// gating must query its document-scoped draft explicitly.
    pub(crate) fn is_layer_outline_color_popover_open(&self, ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<LayerOutlineDraft>(self.outline_draft_id())
                .is_some()
        })
    }
    fn outline_swatch_rect_id(session: &str, symbol_id: &str, layer_id: &str) -> egui::Id {
        egui::Id::new(("layer-outline-swatch-rect", session, symbol_id, layer_id))
    }
    pub(crate) fn record_layer_outline_swatch_rect(
        &self,
        ctx: &egui::Context,
        layer_id: &str,
        rect: egui::Rect,
    ) {
        let symbol_id = self.symbol_id().to_owned();
        let rect_id = Self::outline_swatch_rect_id(&self.clipboard.session, &symbol_id, layer_id);
        let draft_id = self.outline_draft_id();
        ctx.data_mut(|data| {
            data.insert_temp(rect_id, rect);
            if let Some(mut draft) = data.get_temp::<LayerOutlineDraft>(draft_id)
                && draft.symbol == symbol_id
                && draft.layer == layer_id
            {
                draft.anchor = rect;
                data.insert_temp(draft_id, draft);
            }
        });
    }
    pub(crate) fn begin_layer_outline_color(
        &mut self,
        ctx: &egui::Context,
        layer: &Layer,
        anchor: Option<egui::Rect>,
    ) {
        let draft_id = self.outline_draft_id();
        if let Some(previous) = ctx.data_mut(|data| {
            let prev = data.get_temp::<LayerOutlineDraft>(draft_id);
            data.remove::<LayerOutlineDraft>(draft_id);
            prev
        }) {
            self.commit_layer_outline_draft(&previous);
        }
        let symbol_id = self.symbol_id().to_owned();
        let anchor = anchor
            .or_else(|| {
                let rect_id =
                    Self::outline_swatch_rect_id(&self.clipboard.session, &symbol_id, &layer.id);
                ctx.data(|data| data.get_temp::<egui::Rect>(rect_id))
            })
            .unwrap_or_else(|| {
                egui::Rect::from_center_size(
                    ctx.content_rect().center(),
                    egui::Vec2::splat(neoflash_ui::metrics::ICON_UI),
                )
            });
        let color = layer_outline_color(layer);
        let draft = LayerOutlineDraft {
            symbol: symbol_id,
            layer: layer.id.clone(),
            anchor,
            initial_outline_color: layer.properties.outline_color,
            color: [color[0], color[1], color[2], 255],
            just_opened: true,
        };
        ctx.data_mut(|data| {
            data.insert_temp(draft_id, draft);
            data.insert_temp(
                draft_id.with("outline-rgba").with("mode"),
                crate::authoring_modify::PaintFillType::Solid,
            );
        });
    }
    fn set_live_layer_outline_color(
        &mut self,
        symbol: &str,
        layer_id: &str,
        color: Option<[u8; 3]>,
    ) {
        if let Some(layer) = self.project.symbol_mut(symbol).and_then(|symbol| {
            symbol
                .timeline
                .layers
                .iter_mut()
                .find(|layer| layer.id == layer_id)
        }) {
            layer.properties.outline_color = color;
        }
    }
    pub(crate) fn commit_layer_outline_draft(&mut self, draft: &LayerOutlineDraft) {
        self.set_live_layer_outline_color(&draft.symbol, &draft.layer, draft.initial_outline_color);
        let color = [draft.color[0], draft.color[1], draft.color[2]];
        self.apply_layer_outline(&draft.symbol, &draft.layer, None, Some(color));
    }
    pub(crate) fn cancel_layer_outline_draft(&mut self, draft: &LayerOutlineDraft) {
        self.set_live_layer_outline_color(&draft.symbol, &draft.layer, draft.initial_outline_color);
    }
    #[cfg(test)]
    pub(crate) fn layer_outline_draft(&self, ctx: &egui::Context) -> Option<LayerOutlineDraft> {
        ctx.data(|data| data.get_temp::<LayerOutlineDraft>(self.outline_draft_id()))
    }
    pub(crate) fn resolve_visible_active_layer(&self, layer_indices: &[usize]) -> usize {
        if layer_indices.contains(&self.layer) {
            return self.layer;
        }
        let timeline = &self.symbol().timeline;
        let visible_set: HashSet<usize> = layer_indices.iter().copied().collect();
        let mut cur = timeline.layers.get(self.layer);
        let mut visited = HashSet::new();
        while let Some(layer) = cur {
            if !visited.insert(layer.id.as_str()) {
                break;
            }
            let next_id = layer
                .properties
                .parent
                .as_deref()
                .or(layer.properties.mask.as_deref())
                .or(layer.properties.motion_guide.as_deref());
            let Some(pid) = next_id else {
                break;
            };
            if let Some((pidx, player)) = timeline
                .layers
                .iter()
                .enumerate()
                .find(|(_, l)| l.id == pid)
            {
                if visible_set.contains(&pidx) {
                    return pidx;
                }
                cur = Some(player);
            } else {
                break;
            }
        }
        layer_indices
            .iter()
            .copied()
            .filter(|&index| index > self.layer)
            .min()
            .or_else(|| {
                layer_indices
                    .iter()
                    .copied()
                    .filter(|&index| index < self.layer)
                    .max()
            })
            .or_else(|| layer_indices.first().copied())
            .unwrap_or(0)
    }

    pub(crate) fn sync_active_layer_to_visible(&mut self, layer_indices: &[usize]) {
        if layer_indices.contains(&self.layer) {
            return;
        }
        let previous_layer = self.layer;
        let was_deselected = self.are_layers_deselected();
        self.layer = self.resolve_visible_active_layer(layer_indices);
        if was_deselected {
            self.sync_deselected_layer_index();
        } else {
            let visible_ids: HashSet<&str> = layer_indices
                .iter()
                .filter_map(|&i| self.symbol().timeline.layers.get(i).map(|l| l.id.as_str()))
                .collect();
            let key = self.selected_layers_key();
            if let Ok(mut guard) = SELECTED_LAYER_ROWS.lock()
                && let Some(set) = guard.get_mut(&key)
            {
                set.retain(|id| visible_ids.contains(id.as_str()));
                if set.is_empty() {
                    guard.remove(&key);
                }
            }
        }
        if self.layer != previous_layer {
            self.clear_timeline_frame_selection();
        }
        self.clear_selection();
    }

    pub(crate) fn toggle_layer_folder(&mut self, index: usize) {
        self.layer_change(|project, symbol| {
            let layer = &mut project.symbol_mut(symbol).unwrap().timeline.layers[index];
            if layer.properties.role == LayerRole::Folder {
                layer.properties.collapsed = !layer.properties.collapsed;
            }
        });
        let visible = visible_layer_indices(&self.symbol().timeline);
        self.sync_active_layer_to_visible(&visible);
    }
    fn apply_layer_outline(
        &mut self,
        symbol: &str,
        layer_id: &str,
        outline: Option<bool>,
        color: Option<[u8; 3]>,
    ) {
        let Some(layer) = self.project.symbol(symbol).and_then(|symbol| {
            symbol
                .timeline
                .layers
                .iter()
                .find(|layer| layer.id == layer_id)
        }) else {
            return;
        };
        let mut properties = layer.properties.clone();
        if let Some(outline) = outline {
            properties.outline = outline;
        }
        if let Some(color) = color
            && layer_outline_color(layer)[..3] != color
        {
            properties.outline_color = Some(color);
        }
        if properties == layer.properties {
            return;
        }
        let symbol = symbol.to_owned();
        let layer_id = layer_id.to_owned();
        self.finish_edits();
        self.transact(move |editor| {
            editor.project.format_version = editor.project.format_version.max(4);
            if let Some(layer) = editor.project.symbol_mut(&symbol).and_then(|symbol| {
                symbol
                    .timeline
                    .layers
                    .iter_mut()
                    .find(|layer| layer.id == layer_id)
            }) {
                layer.properties = properties;
            }
        });
    }
    /// `TL Toggle` Kind=Outline: solid ↔ outline-only view of one layer (one undo step).
    pub(crate) fn toggle_layer_outline(&mut self, layer: &Layer) {
        let symbol_id = self.symbol_id().to_owned();
        self.apply_layer_outline(&symbol_id, &layer.id, Some(!layer.properties.outline), None);
    }
    /// Right-click menu of the outline swatch: change the layer colour.
    pub(crate) fn layer_outline_menu(&mut self, response: &egui::Response, layer: &Layer) {
        let swatch_rect = response.rect;
        response.context_menu(|ui| {
            crate::ui_icons::menu_contents(ui, neoflash_ui::metrics::menu_width(), |ui| {
                neoflash_ui::components::menu_section(ui, &layer.name);
                if ui
                    .add(neoflash_ui::components::MenuItem::new("Outline color…"))
                    .clicked()
                {
                    self.begin_layer_outline_color(ui.ctx(), layer, Some(swatch_rect));
                    ui.close();
                }
            })
        });
    }
    /// `TL Layers Header` columns: toggle every row. When any row is in the default state the
    /// click moves all rows to the other state (Flash behaviour), otherwise it restores them.
    pub(crate) fn toggle_all_layers(
        &mut self,
        column: neoflash_ui::components::timeline::ToggleKind,
    ) {
        use neoflash_ui::components::timeline::ToggleKind;
        let layers = &self.symbol().timeline.layers;
        let target = match column {
            ToggleKind::Visibility => !layers.iter().any(|l| !l.visible),
            ToggleKind::Lock => layers
                .iter()
                .any(|l| !l.locked && l.properties.role != LayerRole::Folder),
            ToggleKind::Outline => layers
                .iter()
                .any(|l| !l.properties.outline && l.properties.role != LayerRole::Folder),
        };
        self.layer_change(|p, id| {
            for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                match column {
                    ToggleKind::Visibility => l.visible = !target,
                    ToggleKind::Lock if l.properties.role != LayerRole::Folder => l.locked = target,
                    ToggleKind::Outline if l.properties.role != LayerRole::Folder => {
                        l.properties.outline = target
                    }
                    _ => {}
                }
            }
        });
    }
    /// Insert a folder above `index` holding that layer (the Layer menu ▸ Insert Folder command).
    pub(crate) fn insert_layer_folder(&mut self, index: usize) {
        let Some(layer) = self.symbol().timeline.layers.get(index).cloned() else {
            return;
        };
        self.clear_layer_deselection();
        self.layer_change(|p, id| {
            let t = &mut p.symbol_mut(id).unwrap().timeline;
            let folder = blank_layer(
                "Folder".into(),
                LayerRole::Folder,
                layer.properties.parent.clone(),
            );
            t.layers[index].properties.parent = Some(folder.id.clone());
            t.layers.insert(index, folder);
        });
    }

    /// Insert a new `LayerRole::Normal` root layer at the top of the timeline and select it in 1 Undo step.
    pub(crate) fn add_new_layer_at_top(&mut self) {
        let before_len = self.symbol().timeline.layers.len();
        self.layer_change(|p, id| {
            let t = &mut p.symbol_mut(id).unwrap().timeline;
            let name = format!("Layer {}", t.layers.len() + 1);
            t.layers.push(blank_layer(name, LayerRole::Normal, None));
        });
        if self.symbol().timeline.layers.len() > before_len {
            let top = self.symbol().timeline.layers.len() - 1;
            self.select_layer_row(top, false, false);
        }
    }

    /// Insert a new `LayerRole::Folder` root layer at the top of the timeline and select it in 1 Undo step.
    pub(crate) fn add_new_folder_at_top(&mut self) {
        let before_len = self.symbol().timeline.layers.len();
        self.layer_change(|p, id| {
            let t = &mut p.symbol_mut(id).unwrap().timeline;
            let folder_num = t
                .layers
                .iter()
                .filter(|l| l.properties.role == LayerRole::Folder)
                .count()
                + 1;
            t.layers.push(blank_layer(
                format!("Folder {folder_num}"),
                LayerRole::Folder,
                None,
            ));
        });
        if self.symbol().timeline.layers.len() > before_len {
            let top = self.symbol().timeline.layers.len() - 1;
            self.select_layer_row(top, false, false);
        }
    }

    /// Insert a motion-guide / `LayerRole::Guide` layer from the contextless blank-space menu in 1 Undo step.
    pub(crate) fn add_motion_guide_from_blank_menu(&mut self) {
        if !self.are_layers_deselected() && self.can_add_motion_guide_to(self.layer) {
            self.add_motion_guide();
            self.clear_layer_deselection();
            return;
        }
        let before_len = self.symbol().timeline.layers.len();
        self.layer_change(|p, id| {
            let t = &mut p.symbol_mut(id).unwrap().timeline;
            let guide_num = t
                .layers
                .iter()
                .filter(|l| l.properties.role == LayerRole::Guide)
                .count()
                + 1;
            t.layers.push(blank_layer(
                format!("Guide {guide_num}"),
                LayerRole::Guide,
                None,
            ));
        });
        if self.symbol().timeline.layers.len() > before_len {
            let top = self.symbol().timeline.layers.len() - 1;
            self.select_layer_row(top, false, false);
        }
    }
    pub(crate) fn layer_outline_color_popover(&mut self, ctx: &egui::Context) {
        let id = self.outline_draft_id();
        let Some(mut draft) = ctx.data(|data| data.get_temp::<LayerOutlineDraft>(id)) else {
            return;
        };
        if self.project.symbol(&draft.symbol).is_none_or(|symbol| {
            !symbol
                .timeline
                .layers
                .iter()
                .any(|layer| layer.id == draft.layer)
        }) {
            ctx.data_mut(|data| data.remove::<LayerOutlineDraft>(id));
            return;
        }
        let mut changed = false;
        let mut close_now = false;
        let area_resp = egui::Area::new(id.with("outline-popover-area"))
            .order(egui::Order::Foreground)
            .constrain(true)
            .fixed_pos(egui::pos2(
                draft.anchor.left(),
                draft.anchor.bottom() + neoflash_ui::tokens::space::s1(),
            ))
            .show(ctx, |ui| {
                neoflash_ui::components::popover_frame(ctx).show(ui, |ui| {
                    let (c, should_close) = crate::paint_controls::rgba_color_popover(
                        ui,
                        id.with("outline-rgba"),
                        "Outline colour",
                        &mut draft.color,
                    );
                    changed = c;
                    close_now = should_close;
                });
            });
        if changed && draft.color[3] > 0 {
            let live = [draft.color[0], draft.color[1], draft.color[2]];
            self.set_live_layer_outline_color(&draft.symbol, &draft.layer, Some(live));
        } else if changed && draft.color[3] == 0 {
            draft.color[3] = 255;
        }
        let popup_rect = area_resp.response.rect;
        let (pressed, pointer_pos, escape) = ctx.input(|i| {
            (
                i.pointer.any_pressed(),
                i.pointer.interact_pos(),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let clicked_outside = !draft.just_opened
            && pressed
            && pointer_pos.is_some_and(|pos| {
                !popup_rect.contains(pos)
                    && !draft.anchor.contains(pos)
                    && ctx
                        .layer_id_at(pos)
                        .is_none_or(|layer| layer.order < egui::Order::Foreground)
            });
        draft.just_opened = false;
        if escape {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            self.cancel_layer_outline_draft(&draft);
            ctx.data_mut(|data| data.remove::<LayerOutlineDraft>(id));
        } else if close_now || clicked_outside {
            self.commit_layer_outline_draft(&draft);
            ctx.data_mut(|data| data.remove::<LayerOutlineDraft>(id));
        } else {
            ctx.data_mut(|data| data.insert_temp(id, draft));
        }
    }
    /// Reorder document rows in painter order. A folder carries descendants;
    /// a mask carries its targets. Explicit parent/mask IDs are preserved.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn reorder_timeline_layer(&mut self, layer_id: &str, before: Option<&str>) {
        self.reorder_and_reparent_timeline_layer(layer_id, before, None);
    }

    fn reorder_and_reparent_timeline_layer(
        &mut self,
        layer_id: &str,
        before: Option<&str>,
        new_parent: Option<Option<Id>>,
    ) {
        let layers = &self.symbol().timeline.layers;
        let Some(index) = layers.iter().position(|layer| layer.id == layer_id) else {
            return;
        };
        let targets = self.target_layer_indices(index);
        let direct_target_ids: HashSet<Id> = targets
            .iter()
            .filter_map(|&ti| layers.get(ti).map(|l| l.id.clone()))
            .collect();
        let moved_ids: HashSet<_> = targets
            .into_iter()
            .flat_map(|ti| group_indices(layers, ti))
            .map(|i| layers[i].id.clone())
            .collect();
        if before.is_some_and(|id| moved_ids.contains(id)) {
            if let Some(parent_opt) = new_parent {
                self.reparent_timeline_layer_to_folder(layer_id, parent_opt.as_deref());
            }
            return;
        }
        let mut moving: Vec<_> = layers
            .iter()
            .filter(|layer| moved_ids.contains(&layer.id))
            .cloned()
            .collect();
        let mut remaining: Vec<_> = layers
            .iter()
            .filter(|layer| !moved_ids.contains(&layer.id))
            .cloned()
            .collect();
        let insertion = if let Some(id) = before {
            let Some(index) = remaining.iter().position(|layer| layer.id == id) else {
                return;
            };
            index
        } else {
            remaining.len()
        };
        if let Some(parent_opt) = &new_parent {
            if let Some(fid) = parent_opt.as_deref() {
                for tid in &direct_target_ids {
                    if folder_is_descendant_of(layers, fid, tid) {
                        return;
                    }
                }
                if let Some(folder) = remaining.iter_mut().find(|l| l.id == fid) {
                    folder.properties.collapsed = false;
                }
            }
            for layer in &mut moving {
                let linked_to_direct = layer
                    .properties
                    .mask
                    .as_ref()
                    .is_some_and(|m| direct_target_ids.contains(m))
                    || layer
                        .properties
                        .motion_guide
                        .as_ref()
                        .is_some_and(|g| direct_target_ids.contains(g));
                if direct_target_ids.contains(&layer.id) || linked_to_direct {
                    layer.properties.parent = parent_opt.clone();
                    if layer
                        .properties
                        .mask
                        .as_ref()
                        .is_some_and(|m| !moved_ids.contains(m))
                    {
                        layer.properties.mask = None;
                    }
                    if layer
                        .properties
                        .motion_guide
                        .as_ref()
                        .is_some_and(|g| !moved_ids.contains(g))
                    {
                        layer.properties.motion_guide = None;
                    }
                }
            }
        }
        remaining.splice(insertion..insertion, moving);
        if &remaining == layers {
            return;
        }
        let selected = layer_id.to_owned();
        self.layer_change(move |project, symbol| {
            project.symbol_mut(symbol).unwrap().timeline.layers = remaining
        });
        if let Some(index) = self
            .symbol()
            .timeline
            .layers
            .iter()
            .position(|layer| layer.id == selected)
        {
            self.layer = index;
        }
    }

    fn layer_clipboard_id(&self) -> egui::Id {
        egui::Id::new("neoflash-shared-layer-clipboard")
    }
    fn layer_change(&mut self, change: impl FnOnce(&mut Project, &str)) {
        self.finish_edits();
        self.timeline_key_drag = None;
        let symbol = self.symbol_id().to_owned();
        let mut candidate = self.project.clone();
        change(&mut candidate, &symbol);
        crate::timeline_commands::preserve_orphaned_video_resource_sources(
            &self.project,
            &mut candidate,
        );
        candidate.prune_motion_guides();
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        if let Err(error) = candidate.validate() {
            self.message(error.to_string());
            return;
        }
        if candidate != self.project {
            self.transact(move |editor| {
                editor.project = candidate;
                editor.normalize_selection();
                editor.clear_selection();
            });
        }
    }
    pub(crate) fn delete_timeline_layer(&mut self, index: usize) {
        let targets = self.target_layer_indices(index);
        self.clear_selected_layer_rows();
        self.layer_change(move |project, symbol| {
            let timeline = &mut project.symbol_mut(symbol).unwrap().timeline;
            let mut removed = HashSet::new();
            for &target_idx in &targets {
                if target_idx < timeline.layers.len() {
                    for i in group_indices(&timeline.layers, target_idx) {
                        removed.insert(timeline.layers[i].id.clone());
                    }
                }
            }
            let parent = timeline
                .layers
                .get(index)
                .and_then(|l| l.properties.parent.clone())
                .filter(|id| !removed.contains(id));
            timeline.layers.retain(|l| !removed.contains(&l.id));
            timeline
                .scripts
                .retain(|s| !s.layer.as_ref().is_some_and(|id| removed.contains(id)));
            for layer in &mut timeline.layers {
                if layer
                    .properties
                    .parent
                    .as_ref()
                    .is_some_and(|id| removed.contains(id))
                {
                    layer.properties.parent = parent.clone();
                }
                if layer
                    .properties
                    .mask
                    .as_ref()
                    .is_some_and(|id| removed.contains(id))
                {
                    layer.properties.mask = None;
                }
                if layer
                    .properties
                    .linked_layer
                    .as_ref()
                    .is_some_and(|id| removed.contains(id))
                {
                    layer.properties.linked_layer = None;
                }
            }
            if timeline.layers.is_empty() {
                timeline
                    .layers
                    .push(blank_layer("Layer 1".into(), LayerRole::Normal, None));
            }
        });
    }
    fn build_layer_clipboard(&self, index: usize) -> LayerClipboard {
        let timeline = &self.symbol().timeline;
        let targets = self.target_layer_indices(index);
        let mut indices = BTreeSet::new();
        for target_idx in targets {
            if target_idx < timeline.layers.len() {
                for i in group_indices(&timeline.layers, target_idx) {
                    indices.insert(i);
                }
            }
        }
        let layers: Vec<Layer> = indices
            .into_iter()
            .map(|i| timeline.layers[i].clone())
            .collect();
        let copied_layer_ids: HashSet<&str> = layers.iter().map(|l| l.id.as_str()).collect();
        let scripts: Vec<FrameScript> = timeline
            .scripts
            .iter()
            .filter(|s| {
                s.layer
                    .as_deref()
                    .is_some_and(|lid| copied_layer_ids.contains(lid))
            })
            .cloned()
            .collect();

        let mut seeds = crate::clipboard::SeedAssetRefs::default();
        if !scripts.is_empty() {
            seeds.needs_sources = true;
        }
        for layer in &layers {
            for kf in &layer.keyframes {
                seeds.record_keyframe(kf);
            }
        }

        let mut reachable_syms = HashSet::<String>::new();
        let mut stack = seeds.symbol_ids.clone();
        let mut linkage_roots_seeded = false;
        loop {
            while let Some(sid) = stack.pop() {
                if self.project.is_scene(&sid) || !reachable_syms.insert(sid.clone()) {
                    continue;
                }
                if let Some(sym) = self.project.symbol(&sid) {
                    if !sym.timeline.scripts.is_empty()
                        || sym.class_name.is_some()
                        || sym.linkage_id.is_some()
                    {
                        seeds.needs_sources = true;
                    }
                    for sym_layer in &sym.timeline.layers {
                        for kf in &sym_layer.keyframes {
                            let prev = seeds.symbol_ids.len();
                            seeds.record_keyframe(kf);
                            for new_sid in &seeds.symbol_ids[prev..] {
                                stack.push(new_sid.clone());
                            }
                        }
                    }
                }
            }
            if seeds.needs_sources && !linkage_roots_seeded {
                linkage_roots_seeded = true;
                stack.extend(
                    self.project
                        .symbols
                        .iter()
                        .filter(|symbol| {
                            symbol.linkage_id.is_some() && !self.project.is_scene(&symbol.id)
                        })
                        .map(|symbol| symbol.id.clone()),
                );
                continue;
            }
            break;
        }

        let needed_res: HashSet<&str> = seeds.resource_ids.iter().map(String::as_str).collect();
        let donor_resources: Vec<ResourceUnit> = self
            .project
            .resources
            .iter()
            .filter(|r| {
                needed_res.contains(r.id.as_str())
                    || (!seeds.font_families.is_empty()
                        && (neoflash_core::is_font_resource_unit(r)
                            || r.path.eq_ignore_ascii_case("fonts/embedding.json")))
                    || (!seeds.swatch_ids.is_empty()
                        && r.path.eq_ignore_ascii_case(
                            neoflash_core::Project::GLOBAL_SWATCHES_RESOURCE_PATH,
                        ))
                    || (!seeds.style_ids.is_empty()
                        && r.path.eq_ignore_ascii_case(
                            neoflash_core::Project::VECTOR_STYLES_RESOURCE_PATH,
                        ))
                    || (!reachable_syms.is_empty()
                        && r.path.eq_ignore_ascii_case(
                            neoflash_core::Project::SHARED_LIBRARIES_RESOURCE_PATH,
                        ))
            })
            .cloned()
            .collect();

        let mut donor_scene_ids = HashSet::<String>::new();
        donor_scene_ids.insert(self.project.root.clone());
        donor_scene_ids.extend(self.project.scenes.iter().cloned());

        let donor_symbols: Vec<Symbol> = self
            .project
            .symbols
            .iter()
            .filter(|s| reachable_syms.contains(&s.id))
            .cloned()
            .collect();

        LayerClipboard {
            layers,
            frames: timeline.frame_count,
            source_session: self.clipboard.session.clone(),
            scripts,
            donor_symbols,
            donor_scene_ids,
            donor_resources,
            donor_sources: if seeds.needs_sources {
                self.project.sources.clone()
            } else {
                Vec::new()
            },
        }
    }
    pub(crate) fn copy_timeline_layers(&self, ctx: &egui::Context, index: usize) {
        let clip = self.build_layer_clipboard(index);
        ctx.data_mut(|data| data.insert_temp(self.layer_clipboard_id(), clip));
    }
    pub(crate) fn duplicate_timeline_layers(&mut self, index: usize) {
        let copy = self.build_layer_clipboard(index);
        self.paste_timeline_layers(copy, index);
    }
    fn paste_timeline_layers_at(
        &mut self,
        clipboard: LayerClipboard,
        insert_pos: usize,
    ) -> std::ops::Range<usize> {
        let count = clipboard.layers.len();
        let before_len = self.symbol().timeline.layers.len();
        let pos = insert_pos.min(before_len);
        let active_session = self.clipboard.session.clone();
        let mut import_error: Option<String> = None;
        self.layer_change(|project, symbol| {
            let mut seeds = crate::clipboard::SeedAssetRefs::default();
            if !clipboard.scripts.is_empty() {
                seeds.needs_sources = true;
            }
            for layer in &clipboard.layers {
                for kf in &layer.keyframes {
                    seeds.record_keyframe(kf);
                }
            }
            let cross_document = clipboard.source_session != active_session
                || seeds
                    .symbol_ids
                    .iter()
                    .any(|sid| project.symbol(sid).is_none())
                || seeds
                    .resource_ids
                    .iter()
                    .any(|rid| project.resources.iter().all(|r| &r.id != rid));
            let imported_maps = if cross_document {
                let donor_scenes: HashSet<&str> = clipboard
                    .donor_scene_ids
                    .iter()
                    .map(String::as_str)
                    .collect();
                match crate::clipboard::import_cross_document_assets(
                    project,
                    &clipboard.donor_symbols,
                    &donor_scenes,
                    &clipboard.donor_resources,
                    &clipboard.donor_sources,
                    seeds,
                ) {
                    Ok(maps) => Some(maps),
                    Err(err) => {
                        import_error = Some(format!("Layer paste failed: {err}"));
                        return;
                    }
                }
            } else {
                None
            };

            let has_scripts = !clipboard.scripts.is_empty()
                || clipboard
                    .layers
                    .iter()
                    .flat_map(|l| &l.keyframes)
                    .flat_map(|k| &k.elements)
                    .any(|e| !e.scripts.is_empty());
            if has_scripts && !project.has_program() {
                project.enable_program();
            }

            let mut occupied_ids = imported_maps
                .as_ref()
                .map(|m| m.occupied_ids.clone())
                .unwrap_or_else(|| crate::clipboard::collect_occupied_project_ids(project));

            let mut layers = clipboard.layers;
            let mut layer_map = HashMap::<Id, Id>::new();
            for layer in &layers {
                let fresh_lid = crate::clipboard::alloc_unique_id("layer", &mut occupied_ids);
                layer_map.insert(layer.id.clone(), fresh_lid);
            }

            for layer in &mut layers {
                let mut elem_map = HashMap::<Id, Id>::new();
                let mut ik_map = HashMap::<Id, Id>::new();
                let mut bone_map = HashMap::<Id, Id>::new();
                for kf in &layer.keyframes {
                    for element in &kf.elements {
                        elem_map.entry(element.id.clone()).or_insert_with(|| {
                            crate::clipboard::alloc_unique_id("object", &mut occupied_ids)
                        });
                    }
                    for arm in &kf.ik_armatures {
                        ik_map.entry(arm.id.clone()).or_insert_with(|| {
                            crate::clipboard::alloc_unique_id("ik", &mut occupied_ids)
                        });
                        for bone in &arm.bones {
                            bone_map.entry(bone.id.clone()).or_insert_with(|| {
                                crate::clipboard::alloc_unique_id("bone", &mut occupied_ids)
                            });
                        }
                    }
                }

                layer.id = layer_map[&layer.id].clone();
                layer.name = format!("{} copy", layer.name);
                layer.properties.parent = layer
                    .properties
                    .parent
                    .as_ref()
                    .and_then(|id| layer_map.get(id).cloned());
                layer.properties.mask = layer
                    .properties
                    .mask
                    .as_ref()
                    .and_then(|id| layer_map.get(id).cloned());
                layer.properties.motion_guide =
                    layer.properties.motion_guide.as_ref().and_then(|id| {
                        layer_map.get(id).cloned().or_else(|| {
                            project.symbol(symbol).and_then(|s| {
                                s.timeline
                                    .layers
                                    .iter()
                                    .find(|l| &l.id == id && l.properties.role == LayerRole::Guide)
                                    .map(|l| l.id.clone())
                            })
                        })
                    });
                layer.properties.linked_layer = layer
                    .properties
                    .linked_layer
                    .as_ref()
                    .and_then(|id| layer_map.get(id).cloned());

                for group in &mut layer.properties.groups {
                    group.id = crate::clipboard::alloc_unique_id("group", &mut occupied_ids);
                    for member in &mut group.members {
                        if let Some(mapped) = elem_map.get(member) {
                            *member = mapped.clone();
                        }
                    }
                }

                let sym_map = imported_maps.as_ref().map(|m| &m.sym_map);
                let res_map = imported_maps.as_ref().map(|m| &m.res_map);
                for key in &mut layer.keyframes {
                    key.remap_all_ids(&elem_map, sym_map, res_map);
                    for fx in &mut key.vector_effects {
                        if let Some(blend) = &mut fx.vector_blend
                            && let Some(tid) = elem_map.get(&blend.target_element_id)
                        {
                            blend.target_element_id = tid.clone();
                        }
                    }
                    for arm in &mut key.ik_armatures {
                        if let Some(new_arm_id) = ik_map.get(&arm.id) {
                            arm.id = new_arm_id.clone();
                        }
                        if let Some(new_eff) = bone_map.get(&arm.effector_bone_id) {
                            arm.effector_bone_id = new_eff.clone();
                        }
                        for bone in &mut arm.bones {
                            if let Some(new_bid) = bone_map.get(&bone.id) {
                                bone.id = new_bid.clone();
                            }
                            if let Some(pid) = &mut bone.parent_bone_id
                                && let Some(new_pid) = bone_map.get(pid)
                            {
                                *pid = new_pid.clone();
                            }
                        }
                    }
                    for js in &mut key.ik_joint_specs {
                        if let Some(new_bid) = bone_map.get(&js.bone_id) {
                            js.bone_id = new_bid.clone();
                        }
                    }
                    for skin in &mut key.ik_skins {
                        if let Some(new_arm_id) = ik_map.get(&skin.armature_id) {
                            skin.armature_id = new_arm_id.clone();
                        }
                        for (bid, _, _) in &mut skin.rest_bones {
                            if let Some(new_bid) = bone_map.get(bid) {
                                *bid = new_bid.clone();
                            }
                        }
                        for vb in &mut skin.bindings {
                            for bw in &mut vb.weights {
                                if let Some(new_bid) = bone_map.get(&bw.bone_id) {
                                    bw.bone_id = new_bid.clone();
                                }
                            }
                        }
                    }
                    if let Some(maps) = &imported_maps {
                        for app in &mut key.appearances {
                            crate::clipboard::remap_appearance_refs(
                                app,
                                &maps.swatch_map,
                                &maps.style_map,
                            );
                        }
                    }
                }
            }

            let timeline = &mut project.symbol_mut(symbol).unwrap().timeline;
            timeline.frame_count = timeline.frame_count.max(clipboard.frames);
            for mut fs in clipboard.scripts {
                if let Some(old_lid) = &fs.layer
                    && let Some(new_lid) = layer_map.get(old_lid)
                {
                    fs.layer = Some(new_lid.clone());
                    timeline.scripts.push(fs);
                }
            }
            let pos = pos.min(timeline.layers.len());
            timeline.layers.splice(pos..pos, layers);
        });
        if let Some(err) = import_error {
            self.message(err);
            return 0..0;
        }
        let after_len = self.symbol().timeline.layers.len();
        if after_len == before_len + count {
            pos..(pos + count)
        } else {
            0..0
        }
    }

    fn paste_timeline_layers(&mut self, clipboard: LayerClipboard, index: usize) {
        let inserted = self.paste_timeline_layers_at(clipboard, index.saturating_add(1));
        if !inserted.is_empty() {
            self.clear_layer_deselection();
        }
    }

    fn paste_timeline_layers_at_top(&mut self, clipboard: LayerClipboard) {
        let top_pos = self.symbol().timeline.layers.len();
        let inserted = self.paste_timeline_layers_at(clipboard, top_pos);
        if !inserted.is_empty() {
            let mut first = true;
            for idx in inserted.clone() {
                self.select_layer_row(idx, false, !first);
                first = false;
            }
            if let Some(top_visual) = visible_layer_indices(&self.symbol().timeline)
                .into_iter()
                .find(|idx| inserted.contains(idx))
            {
                self.layer = top_visual;
            }
        }
    }
    fn can_merge_timeline_layer(&self, index: usize) -> bool {
        let timeline = &self.symbol().timeline;
        let Some(layer) = timeline.layers.get(index) else {
            return false;
        };
        layer.properties.role == LayerRole::Normal
            && !layer_effectively_locked(timeline, layer)
            && timeline.frame_count <= 10000
            && timeline.layers.get(index + 1).is_some_and(|next| {
                next.properties.role == LayerRole::Normal
                    && !layer_effectively_locked(timeline, next)
                    && next.visible == layer.visible
                    && next.properties.mask == layer.properties.mask
                    && next.properties.parent == layer.properties.parent
                    && next.keyframes.iter().all(|key| key.label.is_empty())
            })
    }

    /// Preserve authored poses and frame sounds when combining two adjacent layers. A single
    /// keyframe cannot carry two sound commands, and adding keys must not truncate a Stream span.
    fn merge_timeline_layer(&mut self, index: usize) {
        self.finish_edits();
        if !self.can_merge_timeline_layer(index) {
            return;
        }
        let fps = f64::from(self.project.fps);
        let timeline = &self.symbol().timeline;
        let first = &timeline.layers[index];
        let next = &timeline.layers[index + 1];
        let end = first
            .properties
            .end_frame
            .unwrap_or(timeline.frame_count)
            .max(next.properties.end_frame.unwrap_or(timeline.frame_count));
        let bake = first
            .keyframes
            .iter()
            .chain(&next.keyframes)
            .any(|key| key.tween.is_some());
        let mut frames: std::collections::BTreeSet<u32> = if bake {
            (0..end).collect()
        } else {
            first
                .keyframes
                .iter()
                .chain(&next.keyframes)
                .map(|key| key.frame)
                .collect()
        };
        // A layer that ends earlier must disappear even when neither layer has a tween.
        for layer in [first, next] {
            if let Some(boundary) = layer
                .properties
                .end_frame
                .filter(|boundary| *boundary < end)
            {
                frames.insert(boundary);
            }
        }
        for key in &first.keyframes {
            if key.sound.is_some()
                && next
                    .keyframes
                    .iter()
                    .any(|other| other.frame == key.frame && other.sound.is_some())
            {
                self.message("Cannot merge layers with two sounds on the same frame. Keep the sounds on separate layers.");
                return;
            }
            if key.video.is_some()
                && next
                    .keyframes
                    .iter()
                    .any(|other| other.frame == key.frame && other.video.is_some())
            {
                self.message("Cannot merge layers with two video clips on the same frame. Keep the videos on separate layers.");
                return;
            }
        }
        let changes_stream_span = [first, next].into_iter().any(|layer| {
            layer.keyframes.iter().any(|key| {
                if !key
                    .sound
                    .as_ref()
                    .is_some_and(|sound| sound.sync == SoundSync::Stream)
                {
                    return false;
                }
                let merged_end = frames
                    .range((
                        std::ops::Bound::Excluded(key.frame),
                        std::ops::Bound::Unbounded,
                    ))
                    .next()
                    .copied()
                    .unwrap_or(end);
                merged_end != sound_span_end(layer, key, timeline.frame_count)
            })
        });
        if changes_stream_span {
            self.message("Cannot merge these layers without shortening a Stream sound. Keep the sound on a separate layer.");
            return;
        }
        let mut merged = first.clone();
        merged.properties.end_frame = (end < timeline.frame_count).then_some(end);
        // Guide transforms are baked below using the original timeline, before either layer moves.
        merged.properties.motion_guide = None;
        let first_blend = first.properties.blend_mode;
        let next_blend = next.properties.blend_mode;
        let differing_layer_blends = first_blend != next_blend;
        if differing_layer_blends {
            merged.properties.blend_mode = BlendMode::Normal;
        }
        let mut group_ids: HashSet<_> = merged
            .properties
            .groups
            .iter()
            .map(|group| group.id.clone())
            .collect();
        for mut group in next.properties.groups.clone() {
            if !group_ids.insert(group.id.clone()) {
                group.id = new_id("group");
                group_ids.insert(group.id.clone());
            }
            merged.properties.groups.push(group);
        }
        merged.keyframes = frames
            .into_iter()
            .map(|frame| {
                let mut elements = sample_layer_in_at_fps(timeline, first, frame, fps);
                if differing_layer_blends && !first_blend.is_normal() {
                    for el in &mut elements {
                        if el.blend_mode.is_normal() {
                            el.blend_mode = first_blend;
                        }
                    }
                }
                let mut next_elements = sample_layer_in_at_fps(timeline, next, frame, fps);
                if differing_layer_blends && !next_blend.is_normal() {
                    for el in &mut next_elements {
                        if el.blend_mode.is_normal() {
                            el.blend_mode = next_blend;
                        }
                    }
                }
                elements.extend(next_elements);
                let first_key = first.keyframes.iter().find(|key| key.frame == frame);
                let next_key = next.keyframes.iter().find(|key| key.frame == frame);
                let mut shape_hints = first_key
                    .map(|key| key.shape_hints.clone())
                    .unwrap_or_default();
                if let Some(nk) = next_key {
                    for hint in &nk.shape_hints {
                        if !shape_hints.iter().any(|h| h.label == hint.label) {
                            shape_hints.push(*hint);
                        }
                    }
                }
                Keyframe {
                    frame,
                    elements,
                    label: first_key.map(|key| key.label.clone()).unwrap_or_default(),
                    sound: first_key
                        .and_then(|key| key.sound.clone())
                        .or_else(|| next_key.and_then(|key| key.sound.clone())),
                    video: first_key
                        .and_then(|key| key.video.clone())
                        .or_else(|| next_key.and_then(|key| key.video.clone())),
                    shape_hints,
                    ..Default::default()
                }
            })
            .collect();
        merged.properties.linked_layer = None;
        let removed_id = next.id.clone();
        let merged_id = merged.id.clone();
        self.layer_change(move |project, symbol| {
            let timeline = &mut project.symbol_mut(symbol).unwrap().timeline;
            timeline.layers[index] = merged;
            timeline.layers.remove(index + 1);
            for layer in &mut timeline.layers {
                if layer
                    .properties
                    .linked_layer
                    .as_deref()
                    .is_some_and(|p| p == removed_id || p == merged_id)
                {
                    layer.properties.linked_layer = None;
                }
            }
        });
    }
    pub(crate) fn set_layer_role(&mut self, index: usize, role: LayerRole) {
        self.layer_change(|project, symbol| {
            let timeline = &mut project.symbol_mut(symbol).unwrap().timeline;
            let id = timeline.layers[index].id.clone();
            timeline.layers[index].properties.role = role;
            timeline.layers[index].properties.mask = None;
            if role != LayerRole::Mask {
                timeline.layers[index].properties.mask_mode = MaskMode::Geometry;
                timeline.layers[index].properties.mask_invert = false;
                for layer in &mut timeline.layers {
                    if layer.properties.mask.as_ref() == Some(&id) {
                        layer.properties.mask = None;
                    }
                }
            } else {
                // Rows are displayed front-to-back, the reverse of serialized paint order.
                // Stay within this folder and never steal another mask/guide's child.
                let parent = timeline.layers[index].properties.parent.clone();
                let rows = visible_layer_indices(timeline);
                let target = rows
                    .iter()
                    .skip_while(|&&row| row != index)
                    .skip(1)
                    .copied()
                    .find(|&row| {
                        let properties = &timeline.layers[row].properties;
                        properties.role == LayerRole::Normal
                            && properties.parent == parent
                            && properties.mask.is_none()
                            && properties.motion_guide.is_none()
                    });
                if let Some(target) = target {
                    timeline.layers[target].properties.mask = Some(id);
                }
            }
        });
    }
    pub(crate) fn set_layer_mask_mode(&mut self, index: usize, mask_mode: MaskMode) {
        self.layer_change(move |project, symbol| {
            let timeline = &mut project.symbol_mut(symbol).unwrap().timeline;
            if let Some(layer) = timeline.layers.get_mut(index)
                && layer.properties.role == LayerRole::Mask
            {
                layer.properties.mask_mode = mask_mode;
            }
        });
    }
    pub(crate) fn set_layer_mask_invert(&mut self, index: usize, mask_invert: bool) {
        self.layer_change(move |project, symbol| {
            let timeline = &mut project.symbol_mut(symbol).unwrap().timeline;
            if let Some(layer) = timeline.layers.get_mut(index)
                && layer.properties.role == LayerRole::Mask
            {
                layer.properties.mask_invert = mask_invert;
            }
        });
    }
    pub(crate) fn set_layer_mask(&mut self, index: usize, mask_id: Option<Id>) {
        let valid_mask = mask_id.as_ref().is_none_or(|id| {
            self.symbol()
                .timeline
                .layers
                .iter()
                .any(|l| &l.id == id && l.properties.role == LayerRole::Mask)
        });
        if !valid_mask {
            return;
        }
        self.layer_change(move |project, symbol| {
            let timeline = &mut project.symbol_mut(symbol).unwrap().timeline;
            if let Some(layer) = timeline.layers.get_mut(index)
                && layer.properties.role == LayerRole::Normal
            {
                layer.properties.mask = mask_id;
            }
        });
    }
    pub(crate) fn lock_other_layers(&mut self, index: usize) {
        let targets = self.target_layer_indices(index);
        self.layer_change(move |p, id| {
            let layers = &mut p.symbol_mut(id).unwrap().timeline.layers;
            let kept = isolate_kept_layer_indices(layers, targets);
            for (i, l) in layers.iter_mut().enumerate() {
                if kept.contains(&i) {
                    l.locked = false;
                } else if l.properties.role != LayerRole::Folder {
                    l.locked = true;
                }
            }
        });
    }
    pub(crate) fn hide_other_layers(&mut self, index: usize) {
        let targets = self.target_layer_indices(index);
        self.layer_change(move |p, id| {
            let layers = &mut p.symbol_mut(id).unwrap().timeline.layers;
            let kept = isolate_kept_layer_indices(layers, targets);
            for (i, l) in layers.iter_mut().enumerate() {
                l.visible = kept.contains(&i);
            }
        });
    }
    /// Returns true when the caller should enter its inline name editor.
    pub(crate) fn timeline_layer_menu(&mut self, ui: &mut egui::Ui, index: usize) -> bool {
        // Layer commands carry long labels: a menu plus one numeric field wide.
        let width = neoflash_ui::metrics::menu_width() + neoflash_ui::metrics::field_num();
        crate::ui_icons::menu_contents(ui, width, |ui| self.timeline_layer_commands(ui, index))
    }

    /// Contextless 10-item menu opened when right-clicking the empty space below the layer rows (`T-385`).
    pub(crate) fn timeline_blank_layers_menu(&mut self, ui: &mut egui::Ui) {
        use crate::ui_icons::{menu_item, menu_item_enabled};
        use neoflash_ui::components as nf;
        let ctx = ui.ctx().clone();
        crate::ui_icons::menu_contents(ui, neoflash_ui::metrics::menu_width(), |ui| {
            if menu_item(ui, "Add new layer", "").clicked() {
                self.add_new_layer_at_top();
                ui.close();
            }
            if menu_item(ui, "Add new folder", "").clicked() {
                self.add_new_folder_at_top();
                ui.close();
            }
            if menu_item(ui, "Add motion guide", "").clicked() {
                self.add_motion_guide_from_blank_menu();
                ui.close();
            }
            nf::menu_separator(ui);
            let clipboard =
                ctx.data(|data| data.get_temp::<LayerClipboard>(self.layer_clipboard_id()));
            if menu_item_enabled(ui, clipboard.is_some(), "Paste layers", "").clicked() {
                if let Some(clipboard) = clipboard {
                    self.paste_timeline_layers_at_top(clipboard);
                }
                ui.close();
            }
            nf::menu_separator(ui);
            if menu_item(ui, "Show all", "").clicked() {
                self.layer_change(|p, id| {
                    for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                        l.visible = true;
                    }
                });
                ui.close();
            }
            if menu_item_enabled(ui, self.has_any_solo_layers(), "Clear all solo", "").clicked() {
                self.clear_all_solo_layers();
                ui.close();
            }
            if menu_item(ui, "Unlock all", "").clicked() {
                self.layer_change(|p, id| {
                    for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                        l.locked = false;
                    }
                });
                ui.close();
            }
            if menu_item(ui, "Show all as solid", "").clicked() {
                self.layer_change(|p, id| {
                    for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                        l.properties.outline = false;
                    }
                });
                ui.close();
            }
            nf::menu_separator(ui);
            let has_collapsed_folder = self
                .symbol()
                .timeline
                .layers
                .iter()
                .any(|l| l.properties.role == LayerRole::Folder && l.properties.collapsed);
            if menu_item_enabled(ui, has_collapsed_folder, "Expand all folders", "").clicked() {
                self.layer_change(|p, id| {
                    for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                        if l.properties.role == LayerRole::Folder {
                            l.properties.collapsed = false;
                        }
                    }
                });
                ui.close();
            }
            let has_expanded_folder = self
                .symbol()
                .timeline
                .layers
                .iter()
                .any(|l| l.properties.role == LayerRole::Folder && !l.properties.collapsed);
            if menu_item_enabled(ui, has_expanded_folder, "Collapse all folders", "").clicked() {
                self.layer_change(|p, id| {
                    for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                        if l.properties.role == LayerRole::Folder {
                            l.properties.collapsed = true;
                        }
                    }
                });
                ui.close();
            }
        });
    }
    /// Layer (right-click) menu: the design §8 commands in order, then the editor's further layer
    /// commands under "More".
    fn timeline_layer_commands(&mut self, ui: &mut egui::Ui, index: usize) -> bool {
        use crate::ui_icons::{menu_item, menu_item_enabled, menu_toggle};
        use neoflash_ui::components as nf;
        let mut rename = false;
        let layer = self.symbol().timeline.layers[index].clone();
        let folder = layer.properties.role == LayerRole::Folder;
        let ctx = ui.ctx().clone();
        macro_rules! action {
            ($label:expr,$body:expr) => {
                if menu_item(ui, $label, "").clicked() {
                    $body;
                    ui.close();
                }
            };
        }
        action!(
            "Show all",
            self.layer_change(
                |p, id| for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                    l.visible = true;
                }
            )
        );
        action!("Lock others", self.lock_other_layers(index));
        action!("Hide others", self.hide_other_layers(index));
        let mut solo = self.is_layer_soloed(index);
        let solo_resp = menu_toggle(ui, &mut solo, "Solo", "");
        if nf::tooltip(
            solo_resp,
            if cfg!(target_os = "macos") {
                "Solo — show only soloed layers (Option-click: only this one)"
            } else {
                "Solo — show only soloed layers (Alt-click: only this one)"
            },
            None,
        )
        .changed()
        {
            let exclusive_alt = ui.input(|i| i.modifiers.alt);
            self.toggle_layer_solo(index, exclusive_alt);
            ui.close();
        }
        if menu_item_enabled(ui, self.has_any_solo_layers(), "Clear all solo", "").clicked() {
            self.clear_all_solo_layers();
            ui.close();
        }
        nf::menu_separator(ui);
        action!(
            "Insert layer",
            self.layer_change(|p, id| {
                let t = &mut p.symbol_mut(id).unwrap().timeline;
                let parent = if layer.properties.role == LayerRole::Folder {
                    Some(layer.id.clone())
                } else {
                    layer.properties.parent.clone()
                };
                t.layers.insert(
                    index + 1,
                    blank_layer(
                        format!("Layer {}", t.layers.len() + 1),
                        LayerRole::Normal,
                        parent,
                    ),
                );
            })
        );
        if menu_item_enabled(ui, !folder, "Delete layer", "").clicked() {
            self.delete_timeline_layer(index);
            ui.close();
        }
        action!("Duplicate layers", {
            self.duplicate_timeline_layers(index);
        });
        action!("Cut layers", {
            self.copy_timeline_layers(&ctx, index);
            self.delete_timeline_layer(index);
        });
        action!("Copy layers", self.copy_timeline_layers(&ctx, index));
        let clipboard = ctx.data(|data| data.get_temp::<LayerClipboard>(self.layer_clipboard_id()));
        if menu_item_enabled(ui, clipboard.is_some(), "Paste layers", "").clicked() {
            if let Some(clipboard) = clipboard {
                self.paste_timeline_layers(clipboard, index);
            }
            ui.close();
        }
        nf::menu_separator(ui);
        let mut guide = layer.properties.role == LayerRole::Guide;
        if ui
            .add_enabled_ui(!folder, |ui| menu_toggle(ui, &mut guide, "Guide", ""))
            .inner
            .changed()
        {
            let role = if guide {
                LayerRole::Guide
            } else {
                LayerRole::Normal
            };
            self.set_layer_role(index, role);
            ui.close();
        }
        if menu_item_enabled(
            ui,
            self.can_add_motion_guide_to(index),
            "Add classic motion guide",
            "",
        )
        .clicked()
        {
            self.layer = index;
            self.add_motion_guide();
            ui.close();
        }
        let mut mask = layer.properties.role == LayerRole::Mask;
        if ui
            .add_enabled_ui(!folder, |ui| menu_toggle(ui, &mut mask, "Mask", ""))
            .inner
            .changed()
        {
            self.set_layer_role(
                index,
                if mask {
                    LayerRole::Mask
                } else {
                    LayerRole::Normal
                },
            );
            ui.close();
        }
        if layer.properties.role == LayerRole::Mask {
            let mode_label = format!("Mask mode: {}", layer.properties.mask_mode.label());
            crate::ui_icons::menu_submenu(ui, &mode_label, |ui| {
                let mut picked = None;
                populate_mask_mode_menu(ui, layer.properties.mask_mode, |mode| {
                    picked = Some(mode);
                });
                if let Some(mode) = picked {
                    self.set_layer_mask_mode(index, mode);
                }
            });
            let mut invert = layer.properties.mask_invert;
            if menu_toggle(ui, &mut invert, "Invert mask", "").changed() {
                self.set_layer_mask_invert(index, invert);
                ui.close();
            }
        }
        let mut masking = self.show_layer_masking(&ctx);
        if menu_toggle(ui, &mut masking, "Show masking", "").changed() {
            self.set_layer_masking(&ctx, masking);
        }
        let non_guide = layer.properties.role != LayerRole::Guide;
        let mut sync_timeline = layer.properties.sync_timeline;
        if ui
            .add_enabled_ui(non_guide, |ui| {
                menu_toggle(ui, &mut sync_timeline, "Sync layer to timeline", "")
            })
            .inner
            .changed()
        {
            self.set_layer_sync_timeline(index, sync_timeline);
            ui.close();
        }
        ui.add_enabled_ui_semantic(non_guide, |ui| {
            let inherited = inherited_folder_blend_mode(&self.symbol().timeline, &layer);
            let blend_label = layer_blending_select_label(layer.properties.blend_mode, inherited);
            crate::ui_icons::menu_submenu(ui, &blend_label, |ui| {
                let mut picked = None;
                populate_blend_mode_menu(ui, layer.properties.blend_mode, |mode| {
                    picked = Some(mode);
                });
                if let Some(mode) = picked {
                    self.set_layer_blend_mode(index, mode);
                }
            });
        });
        nf::menu_separator(ui);
        action!("Insert folder", self.insert_layer_folder(index));
        if menu_item_enabled(ui, folder, "Delete folder", "").clicked() {
            self.delete_timeline_layer(index);
            ui.close();
        }
        if menu_item_enabled(
            ui,
            folder && layer.properties.collapsed,
            "Expand folder",
            "",
        )
        .clicked()
        {
            self.layer_change(|p, id| {
                p.symbol_mut(id).unwrap().timeline.layers[index]
                    .properties
                    .collapsed = false
            });
            ui.close();
        }
        action!(
            "Collapse all folders",
            self.layer_change(
                |p, id| for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                    if l.properties.role == LayerRole::Folder {
                        l.properties.collapsed = true;
                    }
                }
            )
        );
        nf::menu_separator(ui);
        action!("Properties…", self.open_layer_properties(&ctx, index));
        nf::menu_separator(ui);
        nf::menu_section(ui, "More");
        action!("Rename layer", rename = true);
        action!(
            "Unlock all",
            self.layer_change(
                |p, id| for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                    l.locked = false;
                }
            )
        );
        if menu_item(ui, "Outline color…", "").clicked() {
            self.begin_layer_outline_color(&ctx, &layer, None);
            ui.close();
        }
        action!(
            "Others transparent",
            self.layer_change(|p, id| {
                let layers = &mut p.symbol_mut(id).unwrap().timeline.layers;
                let selected = group_indices(layers, index);
                for (i, layer) in layers.iter_mut().enumerate() {
                    layer.properties.outline =
                        layer.properties.role != LayerRole::Folder && !selected.contains(&i);
                }
            })
        );
        action!(
            "Show all as solid",
            self.layer_change(
                |p, id| for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                    l.properties.outline = false;
                }
            )
        );
        if folder
            && menu_item_enabled(ui, !layer.properties.collapsed, "Collapse folder", "").clicked()
        {
            self.layer_change(|p, id| {
                p.symbol_mut(id).unwrap().timeline.layers[index]
                    .properties
                    .collapsed = true
            });
            ui.close();
        }
        action!(
            "Expand all folders",
            self.layer_change(
                |p, id| for l in &mut p.symbol_mut(id).unwrap().timeline.layers {
                    l.properties.collapsed = false;
                }
            )
        );
        let can_merge = self.can_merge_timeline_layer(index);
        let merge_resp = crate::ui_icons::hover_tooltip(
            menu_item_enabled(ui, can_merge, "Merge with next layer", ""),
            "Preserve both layers' animation; tweened frames are sampled into keys",
            None,
            (!can_merge).then_some("Requires an adjacent layer with no conflicting sounds"),
        );
        if merge_resp.clicked() {
            self.merge_timeline_layer(index);
            ui.close();
        }
        let group = group_indices(&self.symbol().timeline.layers, index);
        let contiguous = group.last().copied().unwrap_or(index) - index + 1 == group.len();
        let convert_resp = crate::ui_icons::hover_tooltip(
            menu_item_enabled(ui, contiguous, "Convert layers to symbol…", ""),
            "Convert layers to symbol",
            None,
            (!contiguous).then_some("Select a contiguous folder or mask group to convert"),
        );
        if convert_resp.clicked() {
            self.begin_layers_to_symbol_conversion(index);
            ui.close();
        }
        let layers_snapshot = self.symbol().timeline.layers.clone();
        crate::ui_icons::menu_submenu(ui, "Move to folder", |ui| {
            if ui
                .add(
                    neoflash_ui::components::MenuItem::new("No folder")
                        .checked(layer.properties.parent.is_none()),
                )
                .clicked()
            {
                self.reparent_timeline_layer_to_folder(&layer.id, None);
                ui.close();
            }
            for folder_layer in layers_snapshot.iter().filter(|l| {
                l.properties.role == LayerRole::Folder
                    && l.id != layer.id
                    && !folder_is_descendant_of(&layers_snapshot, &l.id, &layer.id)
            }) {
                if ui
                    .add(
                        neoflash_ui::components::MenuItem::new(&folder_layer.name).checked(
                            layer.properties.parent.as_deref() == Some(folder_layer.id.as_str()),
                        ),
                    )
                    .clicked()
                {
                    self.reparent_timeline_layer_to_folder(&layer.id, Some(&folder_layer.id));
                    ui.close();
                }
            }
        });
        if layer.properties.role == LayerRole::Normal {
            crate::ui_icons::menu_submenu(ui, "Mask", |ui| {
                if ui
                    .add(
                        neoflash_ui::components::MenuItem::new("No mask")
                            .checked(layer.properties.mask.is_none()),
                    )
                    .clicked()
                {
                    self.set_layer_mask(index, None);
                    ui.close();
                }
                for mask_layer in layers_snapshot
                    .iter()
                    .filter(|l| l.properties.role == LayerRole::Mask)
                {
                    if ui
                        .add(
                            neoflash_ui::components::MenuItem::new(&mask_layer.name).checked(
                                layer.properties.mask.as_deref() == Some(mask_layer.id.as_str()),
                            ),
                        )
                        .clicked()
                    {
                        self.set_layer_mask(index, Some(mask_layer.id.clone()));
                        ui.close();
                    }
                }
            });
        }
        rename
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn convert_timeline_layers_with(
        &mut self,
        index: usize,
        kind: SymbolKind,
        name: String,
        folder: String,
        linkage_id: Option<String>,
        class_name: Option<String>,
        scale9_grid: Option<[f64; 4]>,
    ) -> Result<Id, String> {
        let mut project = self.project.clone();
        let symbol_id_active = self.symbol_id().to_owned();
        let symbol_id = {
            let timeline = &mut project.symbol_mut(&symbol_id_active).unwrap().timeline;
            if index >= timeline.layers.len() {
                return Err("The selected layer no longer exists.".into());
            }
            let indices = group_indices(&timeline.layers, index);
            if indices.last().copied().unwrap_or(index) - index + 1 != indices.len() {
                return Err(
                    "Select a contiguous folder or mask group before converting to a symbol."
                        .into(),
                );
            }
            let selected: HashSet<_> = indices
                .iter()
                .map(|i| timeline.layers[*i].id.clone())
                .collect();
            let mut layers: Vec<_> = indices
                .iter()
                .map(|i| timeline.layers[*i].clone())
                .collect();
            for layer in &mut layers {
                if !layer
                    .properties
                    .parent
                    .as_ref()
                    .is_some_and(|id| selected.contains(id))
                {
                    layer.properties.parent = None;
                }
                if !layer
                    .properties
                    .mask
                    .as_ref()
                    .is_some_and(|id| selected.contains(id))
                {
                    layer.properties.mask = None;
                }
            }
            if let Some(grid) = scale9_grid
                && let Some(first_non_folder) = layers
                    .iter_mut()
                    .find(|l| l.properties.role != LayerRole::Folder)
            {
                first_non_folder.properties.scale9_grid = Some(grid);
            }
            let symbol_id = new_id("symbol");
            let frame_count =
                timeline
                    .frame_count
                    .max(if kind == SymbolKind::Button { 4 } else { 1 });
            let playback = match kind {
                SymbolKind::MovieClip => InstancePlayback::Independent,
                SymbolKind::Graphic => InstancePlayback::Loop,
                SymbolKind::Button => InstancePlayback::SingleFrame(0),
            };
            let mut replacement = blank_layer(
                name.clone(),
                LayerRole::Normal,
                timeline.layers[index].properties.parent.clone(),
            );
            replacement.properties.mask = timeline.layers[index].properties.mask.clone();
            replacement.keyframes[0].elements.push(Element {
                id: new_id("instance"),
                name: name.clone(),
                transform: Transform::default(),
                kind: ElementKind::Instance {
                    symbol_id: symbol_id.clone(),
                    playback,
                },
                scripts: vec![],
                accessibility: None,
                ..Element::default()
            });
            timeline.layers.retain(|l| !selected.contains(&l.id));
            timeline.layers.insert(index, replacement);
            project.add_library_folder(&folder)?;
            project.symbols.push(Symbol {
                id: symbol_id.clone(),
                name,
                folder,
                kind,
                timeline: Timeline {
                    guides: vec![],
                    frame_count,
                    layers,
                    scripts: vec![],
                },
                class_name,
                linkage_id: linkage_id.clone(),
            });
            if linkage_id.is_some() {
                project.enable_program();
            }
            symbol_id
        };
        project.validate().map_err(|error| error.to_string())?;
        self.transact(|editor| {
            editor.project = project;
        });
        Ok(symbol_id)
    }
}

#[allow(dead_code)]
impl Editor {
    /// Set `LayerProperties.z_depth` (`-10_000.0..=10_000.0`) on layer at `index` in 1 Undo step (`T-233`).
    pub fn set_layer_z_depth_at(&mut self, index: usize, z_depth: f64) -> bool {
        if !z_depth.is_finite() {
            return false;
        }
        let clamped = z_depth.clamp(-10_000.0, 10_000.0);
        let Some(layer) = self.symbol().timeline.layers.get(index) else {
            return false;
        };
        if (layer.properties.z_depth - clamped).abs() <= 1e-6 {
            return false;
        }
        self.layer_change(move |project, symbol_id| {
            if let Some(symbol) = project.symbol_mut(symbol_id)
                && let Some(layer) = symbol.timeline.layers.get_mut(index)
            {
                layer.properties.z_depth = clamped;
            }
        });
        true
    }

    /// Set `LayerProperties.z_depth` (`-10_000.0..=10_000.0`) by layer ID in 1 Undo step (`T-233`).
    pub fn set_layer_z_depth_by_id(&mut self, layer_id: &str, z_depth: f64) -> bool {
        let Some(index) = self
            .symbol()
            .timeline
            .layers
            .iter()
            .position(|l| l.id == layer_id)
        else {
            return false;
        };
        self.set_layer_z_depth_at(index, z_depth)
    }

    /// Set `LayerProperties.attach_to_camera` on layer at `index` in 1 Undo step (`T-233`).
    pub fn set_layer_attach_to_camera_at(&mut self, index: usize, attach: bool) -> bool {
        let Some(layer) = self.symbol().timeline.layers.get(index) else {
            return false;
        };
        if layer.properties.attach_to_camera == attach {
            return false;
        }
        self.layer_change(move |project, symbol_id| {
            if let Some(symbol) = project.symbol_mut(symbol_id)
                && let Some(layer) = symbol.timeline.layers.get_mut(index)
            {
                layer.properties.attach_to_camera = attach;
            }
        });
        true
    }

    /// Set `LayerProperties.attach_to_camera` by layer ID in 1 Undo step (`T-233`).
    pub fn set_layer_attach_to_camera_by_id(&mut self, layer_id: &str, attach: bool) -> bool {
        let Some(index) = self
            .symbol()
            .timeline
            .layers
            .iter()
            .position(|l| l.id == layer_id)
        else {
            return false;
        };
        self.set_layer_attach_to_camera_at(index, attach)
    }

    /// Assign or clear `LayerProperties.parent` (folder hierarchy) for `layer_id` with cycle
    /// prevention and 1-step Undo (`T-233`).
    pub fn set_layer_parent_with_cycle_check(
        &mut self,
        layer_id: &str,
        parent_id: Option<&str>,
    ) -> bool {
        let layers = &self.symbol().timeline.layers;
        let Some(layer_idx) = layers.iter().position(|l| l.id == layer_id) else {
            return false;
        };
        if let Some(pid) = parent_id {
            if pid == layer_id {
                return false;
            }
            let Some(parent_layer) = layers.iter().find(|l| l.id == pid) else {
                return false;
            };
            if parent_layer.properties.role != LayerRole::Folder {
                return false;
            }
            if folder_is_descendant_of(layers, pid, layer_id) {
                return false;
            }
        }
        if layers[layer_idx].properties.parent.as_deref() == parent_id {
            return false;
        }
        let new_parent = parent_id.map(ToOwned::to_owned);
        self.layer_change(move |project, symbol_id| {
            if let Some(symbol) = project.symbol_mut(symbol_id)
                && let Some(layer) = symbol.timeline.layers.get_mut(layer_idx)
            {
                layer.properties.parent = new_parent;
            }
        });
        true
    }

    /// Assign or clear an element's parent (`Keyframe.element_parents`) on the active keyframe with
    /// cycle prevention and optional world-transform preservation in 1 Undo step (`T-233`).
    pub fn set_element_parent_with_cycle_check(
        &mut self,
        child_id: &str,
        parent_id: Option<&str>,
        preserve_world: bool,
    ) -> bool {
        let layer_idx = self.layer;
        let frame = self.frame;
        let Some(key) = self
            .symbol()
            .timeline
            .layers
            .get(layer_idx)
            .and_then(|l| l.key_at(frame))
        else {
            return false;
        };
        let mut test_key = key.clone();
        let check = if preserve_world {
            test_key.reparent_preserving_world_transform(child_id, parent_id)
        } else {
            test_key.set_element_parent(child_id.to_owned(), parent_id.map(ToOwned::to_owned))
        };
        if check.is_err() {
            return false;
        }
        let key_frame = key.frame;
        let child_owned = child_id.to_owned();
        let parent_owned = parent_id.map(ToOwned::to_owned);
        self.transact_named("Set Element Parent", |editor| {
            let symbol = editor.symbol_mut();
            let Some(layer) = symbol.timeline.layers.get_mut(layer_idx) else {
                return;
            };
            let Some(key) = layer.keyframes.iter_mut().find(|k| k.frame == key_frame) else {
                return;
            };
            if preserve_world {
                let _ =
                    key.reparent_preserving_world_transform(&child_owned, parent_owned.as_deref());
            } else {
                let _ = key.set_element_parent(child_owned, parent_owned);
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(id: &str, x: f64) -> Element {
        Element {
            id: id.into(),
            transform: Transform {
                x,
                ..Default::default()
            },
            kind: ElementKind::Rectangle {
                width: 10.,
                height: 10.,
                fill: [0, 0, 0, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.,
            },
            ..Default::default()
        }
    }

    fn sound_project() -> Project {
        let mut project = Project::blank();
        project.format_version = 6;
        project.resources.push(
            ResourceUnit::from_bytes("sound", "sound.wav", "audio/wav", b"RIFF0000WAVE").unwrap(),
        );
        let timeline = &mut project.symbols[0].timeline;
        timeline.frame_count = 6;
        timeline
            .layers
            .push(blank_layer("Second".into(), LayerRole::Normal, None));
        project
    }

    fn sound_trace(project: &Project) -> Vec<Vec<SoundCommand>> {
        let mut playback = AuthoredPlayback::new(project, &project.root, 0);
        let mut trace = vec![playback.drain_sound_commands()];
        for _ in 1..project.symbols[0].timeline.frame_count {
            playback.tick(project);
            trace.push(playback.drain_sound_commands());
        }
        trace
    }

    #[test]
    fn merging_layers_preserves_sound_and_rejects_unrepresentable_sound_spans() {
        let ctx = egui::Context::default();
        let mut project = sound_project();
        let timeline = &mut project.symbols[0].timeline;
        timeline.layers[0].keyframes = vec![
            Keyframe {
                elements: vec![shape("moving", 0.)],
                tween: Some(Easing::Linear),
                sound: Some(FrameSound::new("sound")),
                ..Default::default()
            },
            Keyframe {
                frame: 5,
                elements: vec![shape("moving", 100.)],
                sound: Some(FrameSound {
                    sync: SoundSync::Stop,
                    ..FrameSound::new("sound")
                }),
                ..Default::default()
            },
        ];
        timeline.layers[1].keyframes.push(Keyframe {
            frame: 2,
            sound: Some(FrameSound {
                sync: SoundSync::Start,
                loops: 3,
                effect: SoundEffect::FadeOut,
                ..FrameSound::new("sound")
            }),
            ..Default::default()
        });
        project.validate().unwrap();
        let before = project.clone();
        let trace = sound_trace(&before);
        let mut editor = Editor::from_project(&ctx, project);
        editor.merge_timeline_layer(0);
        assert_eq!(editor.symbol().timeline.layers.len(), 1);
        assert_eq!(sound_trace(&editor.project), trace);
        assert_eq!(
            editor.symbol().timeline.layers[0]
                .keyframes
                .iter()
                .filter(|key| key.sound.is_some())
                .count(),
            3
        );
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);

        // Two independent commands on the same frame cannot fit in one keyframe.
        let mut conflict = sound_project();
        for layer in &mut conflict.symbols[0].timeline.layers {
            layer.keyframes[0].sound = Some(FrameSound::new("sound"));
        }
        let mut editor = Editor::from_project(&ctx, conflict.clone());
        editor.merge_timeline_layer(0);
        assert_eq!(editor.project, conflict);
        assert!(!editor.history.can_undo());
        assert!(editor.status.contains("two sounds"));
        editor.project.validate().unwrap();

        // A Stream with unchanged key boundaries is preserved. Inserting another
        // layer's key halfway through its span must instead refuse the merge.
        let mut stream = sound_project();
        stream.symbols[0].timeline.layers[0].keyframes[0].sound = Some(FrameSound {
            sync: SoundSync::Stream,
            ..FrameSound::new("sound")
        });
        let before = stream.clone();
        let mut editor = Editor::from_project(&ctx, stream.clone());
        editor.merge_timeline_layer(0);
        assert_eq!(sound_trace(&editor.project), sound_trace(&before));
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);
        stream.symbols[0].timeline.layers[1]
            .keyframes
            .push(Keyframe {
                frame: 2,
                ..Default::default()
            });
        let mut editor = Editor::from_project(&ctx, stream.clone());
        editor.merge_timeline_layer(0);
        assert_eq!(editor.project, stream);
        assert!(!editor.history.can_undo());
        assert!(editor.status.contains("Stream sound"));
        editor.project.validate().unwrap();
    }

    #[test]
    fn copied_guides_are_relinked_and_merged_animation_keeps_guided_poses_and_exposure() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 6;
        let folder = blank_layer("Folder".into(), LayerRole::Folder, None);
        let mut guide = blank_layer("Guide".into(), LayerRole::Guide, Some(folder.id.clone()));
        guide.keyframes[0].elements.push(Element {
            id: "path".into(),
            kind: ElementKind::Path {
                commands: vec![
                    PathCommand::MoveTo { x: 0., y: 0. },
                    PathCommand::LineTo { x: 0., y: 100. },
                    PathCommand::LineTo { x: 100., y: 100. },
                ],
                fill: [0, 0, 0, 0],
                stroke: [0, 0, 0, 255],
                stroke_width: 1.,
                fill_rule: FillRule::NonZero,
            },
            ..Default::default()
        });
        let mut guided = blank_layer("Guided".into(), LayerRole::Normal, Some(folder.id.clone()));
        guided.properties.motion_guide = Some(guide.id.clone());
        guided.keyframes = vec![
            Keyframe {
                elements: vec![shape("moving", 0.)],
                tween: Some(Easing::Linear),
                ..Default::default()
            },
            Keyframe {
                frame: 4,
                elements: vec![Element {
                    transform: Transform {
                        x: 100.,
                        y: 100.,
                        ..Default::default()
                    },
                    ..shape("moving", 0.)
                }],
                ..Default::default()
            },
        ];
        let mut other = blank_layer("Other".into(), LayerRole::Normal, Some(folder.id.clone()));
        other.properties.end_frame = Some(3);
        other.keyframes[0].elements.push(shape("still", 200.));
        project.symbols[0].timeline.frame_count = 6;
        project.symbols[0].timeline.layers = vec![folder, guide, guided, other];
        project.validate().unwrap();
        let before = project.clone();
        let mut editor = Editor::from_project(&ctx, project);
        editor.copy_timeline_layers(&ctx, 0);
        let clipboard = ctx
            .data(|data| data.get_temp::<LayerClipboard>(editor.layer_clipboard_id()))
            .unwrap();
        editor.paste_timeline_layers(clipboard, 0);
        let timeline = &editor.symbol().timeline;
        let guide = timeline
            .layers
            .iter()
            .find(|layer| layer.name == "Guide copy")
            .unwrap();
        let guided = timeline
            .layers
            .iter()
            .find(|layer| layer.name == "Guided copy")
            .unwrap();
        assert_eq!(guided.properties.motion_guide.as_ref(), Some(&guide.id));
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);

        let timeline = &before.symbols[0].timeline;
        let expected: Vec<_> = (0..6)
            .map(|frame| {
                let mut elements = sample_layer_in(timeline, &timeline.layers[2], frame);
                elements.extend(sample_layer_in(timeline, &timeline.layers[3], frame));
                elements
            })
            .collect();
        assert!(
            expected[2][0].transform.y > 0.,
            "the fixture must exercise a curved guide"
        );
        editor.merge_timeline_layer(2);
        assert_eq!(editor.symbol().timeline.layers.len(), 3);
        let merged = &editor.symbol().timeline.layers[2];
        assert!(merged.properties.motion_guide.is_none());
        for (frame, expected) in expected.iter().enumerate() {
            assert_eq!(&sample_layer(merged, frame as u32), expected);
        }
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);
    }

    #[test]
    fn copied_motion_layer_remaps_only_its_format10_object_references() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        let timeline = &mut project.symbols[0].timeline;
        timeline.frame_count = 3;
        let mut track = MotionTrackOverride::new("moving");
        track.easing = Some(Easing::EaseOut);
        timeline.layers[0].keyframes = vec![
            Keyframe {
                elements: vec![shape("moving", 0.)],
                tween: Some(Easing::Linear),
                tween_kind: TweenKind::Motion,
                motion_tracks: vec![track],
                ..Default::default()
            },
            Keyframe {
                frame: 1,
                elements: vec![shape("moving", 50.)],
                tween: Some(Easing::Linear),
                tween_kind: TweenKind::Motion,
                keyed_properties: Some(vec![TweenProperty::X]),
                motion_keys: Some(vec![MotionPropertyKey {
                    element_id: "moving".into(),
                    properties: vec![TweenProperty::X],
                    roving: false,
                }]),
                ..Default::default()
            },
            Keyframe {
                frame: 2,
                elements: vec![shape("moving", 100.)],
                ..Default::default()
            },
        ];
        project.upgrade_format_for_features();
        project.validate().unwrap();
        let mut editor = Editor::from_project(&ctx, project);
        editor.copy_timeline_layers(&ctx, 0);
        let clipboard = ctx
            .data(|data| data.get_temp::<LayerClipboard>(editor.layer_clipboard_id()))
            .unwrap();
        editor.paste_timeline_layers(clipboard, 0);

        let copied = editor
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|layer| layer.name.ends_with(" copy"))
            .unwrap();
        let copied_id = copied.keyframes[0].elements[0].id.clone();
        assert_ne!(copied_id, "moving");
        assert_eq!(copied.keyframes[0].motion_tracks[0].element_id, copied_id);
        assert_eq!(
            copied.keyframes[1].motion_keys.as_ref().unwrap()[0].element_id,
            copied_id
        );
        editor.project.validate().unwrap();
    }

    #[test]
    fn folder_hide_others_and_lock_others_preserve_folder_descendants() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 6;
        let folder = blank_layer("Folder".into(), LayerRole::Folder, None);
        let mut child = blank_layer("Inside".into(), LayerRole::Normal, Some(folder.id.clone()));
        child.keyframes[0].elements.push(shape("blue", 20.));
        let mut outside = blank_layer("Outside".into(), LayerRole::Normal, None);
        outside.keyframes[0].elements.push(shape("orange", 80.));
        project.symbols[0].timeline.layers = vec![outside, child, folder];
        project.validate().unwrap();
        let before = project.clone();

        let mut editor = Editor::from_project(&ctx, project);
        editor.hide_other_layers(2);
        let layers = &editor.symbol().timeline.layers;
        assert!(!layers[0].visible, "outside layer should be hidden");
        assert!(layers[1].visible, "folder child should stay visible");
        assert!(layers[2].visible, "folder should stay visible");
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);

        editor.lock_other_layers(2);
        let layers = &editor.symbol().timeline.layers;
        assert!(layers[0].locked, "outside layer should be locked");
        assert!(!layers[1].locked, "folder child should stay unlocked");
        assert!(!layers[2].locked, "folder should stay unlocked");
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);
    }

    #[test]
    fn t295_layer_outline_popover_live_preview_commit_and_escape_cancel() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 6;
        project.symbols[0].timeline.layers[0]
            .properties
            .outline_color = Some([0x10, 0x20, 0x30]);
        let before = project.clone();
        let mut editor = Editor::from_project(&ctx, project);
        let layer = editor.symbol().timeline.layers[0].clone();
        let anchor = egui::Rect::from_min_size(egui::pos2(120., 420.), egui::vec2(14., 14.));

        // Opening the anchored outline popover creates a draft with live preview and zero Undo steps.
        editor.begin_layer_outline_color(&ctx, &layer, Some(anchor));
        assert!(editor.layer_outline_draft(&ctx).is_some());
        let sym = editor.symbol_id().to_owned();
        editor.set_live_layer_outline_color(&sym, &layer.id, Some([0xAA, 0xBB, 0xCC]));
        assert_eq!(
            editor.symbol().timeline.layers[0].properties.outline_color,
            Some([0xAA, 0xBB, 0xCC])
        );
        assert!(!editor.history.can_undo());

        // Pressing Escape cancels live preview back to the original color with 0 Undo entries.
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920., 1080.),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| editor.layer_outline_color_popover(ctx),
        );
        assert!(editor.layer_outline_draft(&ctx).is_none());
        assert_eq!(editor.project, before);
        assert!(!editor.history.can_undo());

        // Reopen, edit draft color, and commit by clicking outside: 1 Undo entry.
        let layer = editor.symbol().timeline.layers[0].clone();
        editor.begin_layer_outline_color(&ctx, &layer, Some(anchor));
        let mut draft = editor.layer_outline_draft(&ctx).unwrap();
        draft.color = [0x11, 0x22, 0x33, 0xFF];
        draft.just_opened = false;
        ctx.data_mut(|d| d.insert_temp(editor.outline_draft_id(), draft));
        // Prime one frame so the popover computes its Area bounds, then click outside.
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920., 1080.),
                )),
                ..Default::default()
            },
            |ctx| editor.layer_outline_color_popover(ctx),
        );
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920., 1080.),
                )),
                events: vec![egui::Event::PointerButton {
                    pos: egui::pos2(1600., 80.),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| editor.layer_outline_color_popover(ctx),
        );
        assert!(editor.layer_outline_draft(&ctx).is_none());
        assert_eq!(
            editor.symbol().timeline.layers[0].properties.outline_color,
            Some([0x11, 0x22, 0x33])
        );
        assert_eq!(editor.history.undo_len(), 1);
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);
    }

    #[test]
    fn t295_convert_layers_to_symbol_dialog_folder_move_and_mask_commands() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 6;
        let folder = blank_layer("Props".into(), LayerRole::Folder, None);
        let mask = blank_layer("Spotlight".into(), LayerRole::Mask, None);
        let mut art = blank_layer("Art".into(), LayerRole::Normal, None);
        art.keyframes[0].elements.push(shape("hero", 42.));
        project.symbols[0].timeline.layers = vec![art, mask, folder];
        project.validate().unwrap();
        let before = project.clone();

        let mut editor = Editor::from_project(&ctx, project);
        // Reparent via Move to folder submenu command (1 Undo).
        let art_id = editor.symbol().timeline.layers[0].id.clone();
        let folder_id = editor.symbol().timeline.layers[2].id.clone();
        editor.reparent_timeline_layer_to_folder(&art_id, Some(&folder_id));
        let moved_art = editor
            .symbol()
            .timeline
            .layers
            .iter()
            .position(|l| l.id == art_id)
            .unwrap();
        assert_eq!(
            editor.symbol().timeline.layers[moved_art]
                .properties
                .parent
                .as_deref(),
            Some(folder_id.as_str())
        );
        assert_eq!(editor.history.undo_len(), 1);
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);

        // Apply Mask submenu command (1 Undo).
        let mask_id = editor.symbol().timeline.layers[1].id.clone();
        editor.set_layer_mask(0, Some(mask_id.clone()));
        assert_eq!(
            editor.symbol().timeline.layers[0]
                .properties
                .mask
                .as_deref(),
            Some(mask_id.as_str())
        );
        assert_eq!(editor.history.undo_len(), 1);
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before);

        // Convert layers to symbol… opens dialog defaulted to MovieClip and "<layer> symbol".
        editor.begin_layers_to_symbol_conversion(0);
        let draft = editor
            .symbol_conversion_draft()
            .expect("convert layers opens dialog");
        assert_eq!(draft.kind, SymbolKind::MovieClip);
        assert_eq!(draft.name, "Art symbol");
        let name = draft.name.clone();
        let kind = draft.kind;
        editor
            .convert_timeline_layers_with(0, kind, name, String::new(), None, None, None)
            .unwrap();
        assert!(
            editor
                .project
                .symbols
                .iter()
                .any(|s| s.name == "Art symbol" && s.kind == SymbolKind::MovieClip)
        );
        editor.project.validate().unwrap();
    }

    #[test]
    fn t511_ed66_layer_paste_cross_tab_assets_scripts_side_tables_and_duplicate_preserves_clipboard()
     {
        let ctx = egui::Context::default();
        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let mut donor = Project::blank();
        donor.enable_program();
        donor.resources.push(
            ResourceUnit::from_bytes("donor-bmp", "star.png", "image/png", TINY_PNG).unwrap(),
        );
        donor.symbols.push(Symbol {
            id: "badge-sym".into(),
            name: "Badge".into(),
            folder: String::new(),
            kind: SymbolKind::Graphic,
            timeline: Timeline {
                guides: Vec::new(),
                frame_count: 1,
                layers: vec![Layer {
                    id: "badge-layer".into(),
                    name: "Art".into(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: vec![shape("badge-shape", 0.0)],
                        ..Default::default()
                    }],
                }],
                scripts: Vec::new(),
            },
            class_name: None,
            linkage_id: None,
        });
        let donor_lid = donor.symbols[0].timeline.layers[0].id.clone();
        donor.symbols[0].timeline.layers[0].name = "DonorHero".into();
        donor.symbols[0].timeline.layers[0].keyframes[0].elements = vec![
            Element {
                id: "inst-1".into(),
                name: "badge_inst".into(),
                kind: ElementKind::Instance {
                    symbol_id: "badge-sym".into(),
                    playback: InstancePlayback::Loop,
                },
                ..Default::default()
            },
            Element {
                id: "bmp-el".into(),
                name: "star_bmp".into(),
                kind: ElementKind::Bitmap {
                    resource_id: "donor-bmp".into(),
                    width: 1,
                    height: 1,
                    smoothing: false,
                },
                ..Default::default()
            },
        ];
        donor.symbols[0].timeline.layers[0].keyframes[0]
            .element_parents
            .push(ElementParentLink {
                child_id: "bmp-el".into(),
                parent_id: "inst-1".into(),
            });
        donor.symbols[0].timeline.scripts.push(FrameScript {
            frame: 0,
            layer: Some(donor_lid),
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: "stop();".into(),
            },
        });
        donor.upgrade_format_for_features();
        donor.validate().unwrap();

        let mut editor = Editor::from_project(&ctx, donor);
        editor.copy_timeline_layers(&ctx, 0);

        // Switch to a blank second tab, duplicate its own layer first (must NOT clobber LayerClipboard!),
        // then paste the copied donor layer from Tab 0!
        editor.open_new_session_tab(&ctx, Project::blank(), None);
        editor.duplicate_timeline_layers(0);
        assert_eq!(editor.symbol().timeline.layers.len(), 2);

        let clip = ctx
            .data(|d| d.get_temp::<LayerClipboard>(editor.layer_clipboard_id()))
            .expect("Duplicate layers must not overwrite LayerClipboard");
        assert_eq!(clip.layers[0].name, "DonorHero");
        editor.paste_timeline_layers_at_top(clip);

        let pasted = editor
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|l| l.name == "DonorHero copy")
            .expect("cross-tab layer pasted");
        let new_inst_id = pasted.keyframes[0].elements[0].id.clone();
        let new_bmp_id = pasted.keyframes[0].elements[1].id.clone();
        assert_ne!(new_inst_id, "inst-1");
        assert_eq!(
            pasted.keyframes[0].element_parents,
            vec![ElementParentLink {
                child_id: new_bmp_id,
                parent_id: new_inst_id,
            }]
        );
        assert!(
            editor
                .symbol()
                .timeline
                .scripts
                .iter()
                .any(|s| s.layer.as_deref() == Some(pasted.id.as_str())
                    && s.script.source == "stop();"),
            "layer-owned FrameScript carried and remapped to pasted layer"
        );
        assert!(
            editor.project.symbols.iter().any(|s| s.name == "Badge"),
            "donor symbol imported across tabs"
        );
        assert!(
            editor
                .project
                .resources
                .iter()
                .any(|r| r.path == "star.png"),
            "donor bitmap resource imported across tabs"
        );
        editor.project.validate().unwrap();
    }
}
