use super::*;

/// The renderer rasterizes the group's complete subtree before applying its
/// filters. clip_ids are deferred until the filtered group is composited;
/// descendants' additional clips stay inside the source raster.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuntimeFilterGroup {
    pub id: String,
    pub owner_ref: ObjectRef,
    pub parent_id: Option<String>,
    pub filters: Vec<FilterSpec>,
    pub clip_ids: Vec<String>,
    pub composite_operation: String,
    pub opaque_background: Option<Color>,
    pub cache_as_bitmap: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alpha_masks: Vec<crate::runtime_graph::clipping::RuntimeAlphaMask>,
}
impl Player {
    pub fn object_filters(&self, reference: &ObjectRef) -> Result<Vec<FilterSpec>, FilterError> {
        if !self.graph.alive(reference) {
            return Err(FilterError(
                "display reference is stale or belongs to another player".into(),
            ));
        }
        Ok(self
            .graph
            .filters
            .get(reference)
            .cloned()
            .unwrap_or_default())
    }
    pub fn object_set_filters(
        &mut self,
        reference: &ObjectRef,
        filters: &[FilterSpec],
    ) -> Result<(), FilterError> {
        if !self.graph.alive(reference) {
            return Err(FilterError(
                "display reference is stale or belongs to another player".into(),
            ));
        }
        validate_filters(filters)?;
        let old = self.graph.filters.get(reference).map_or(0, Vec::len);
        let existing: BTreeSet<_> = self
            .graph
            .filters
            .keys()
            .chain(self.graph.as2_render_states.keys())
            .filter(|id| *id != reference)
            .collect();
        let groups = existing.len()
            + usize::from(
                !filters.is_empty() || self.graph.as2_render_states.contains_key(reference),
            );
        let total = self.graph.filters.values().map(Vec::len).sum::<usize>() - old + filters.len();
        if groups > 128 || total > 512 {
            return Err(FilterError(
                "runtime supports at most 128 filtered objects and 512 filter specifications"
                    .into(),
            ));
        }
        if filters.is_empty() {
            self.graph.filters.remove(reference);
        } else {
            self.graph
                .filters
                .insert(reference.clone(), filters.to_vec());
        }
        self.graph.filters_overridden.insert(reference.clone());
        Ok(())
    }
    pub fn filter_rgba(
        &self,
        width: u32,
        height: u32,
        rgba: &[u8],
        filters: &[FilterSpec],
    ) -> Result<Vec<u8>, FilterError> {
        let mut map_cache: HashMap<PixelRef, (u32, u32, std::sync::Arc<[u8]>)> = HashMap::new();
        let mut resolved = Vec::with_capacity(filters.len());
        for spec in filters {
            if let Some(mut disp) = spec.as_displacement()
                && let Some(ref pixel_ref) = disp.map_bitmap
                && disp.map_rgba.is_empty()
            {
                let cached = if let Some(entry) = map_cache.get(pixel_ref) {
                    Some(entry.clone())
                } else if let Ok(info) = self.bitmap_info(pixel_ref)
                    && !info.disposed
                    && let Ok(bytes) = self.bitmap_pixels(pixel_ref)
                {
                    let arc: std::sync::Arc<[u8]> = bytes.into();
                    map_cache.insert(pixel_ref.clone(), (info.width, info.height, arc.clone()));
                    Some((info.width, info.height, arc))
                } else {
                    None
                };
                if let Some((mw, mh, map_rgba)) = cached {
                    disp.map_width = mw;
                    disp.map_height = mh;
                    resolved.push(crate::filters::RuntimeFilter::Displacement {
                        enabled: spec.is_enabled(),
                        spec: disp,
                        map_rgba,
                    });
                    continue;
                }
            }
            resolved.push(crate::filters::RuntimeFilter::Spec(spec));
        }
        crate::filters::filter_rgba_resolved(width, height, rgba, &resolved)
    }
}
impl RuntimeGraph {
    pub(super) fn retire_filters(&mut self, retired: &BTreeSet<ObjectRef>) {
        self.filters.retain(|id, _| !retired.contains(id));
        self.filters_overridden.retain(|id| !retired.contains(id));
        self.as2_render_states.retain(|id, _| !retired.contains(id));
        self.blend_overridden.retain(|id| !retired.contains(id));
        self.cache_overridden.retain(|id| !retired.contains(id));
    }

    pub(super) fn sync_authored_render(
        &mut self,
        reference: &ObjectRef,
        blend_mode: BlendMode,
        cache_as_bitmap: bool,
        filters: &[FilterSpec],
    ) {
        if !self.filters_overridden.contains(reference) {
            if filters.is_empty() {
                self.filters.remove(reference);
            } else if validate_filters(filters).is_ok() {
                let old = self.filters.get(reference).map_or(0, Vec::len);
                let existing = self
                    .filters
                    .keys()
                    .chain(self.as2_render_states.keys())
                    .filter(|id| *id != reference)
                    .collect::<BTreeSet<_>>()
                    .len();
                let total =
                    self.filters.values().map(Vec::len).sum::<usize>() - old + filters.len();
                if existing < 128 && total <= 512 {
                    self.filters.insert(reference.clone(), filters.to_vec());
                }
            }
        }
        let mut state = self
            .as2_render_states
            .get(reference)
            .cloned()
            .unwrap_or_default();
        if !self.blend_overridden.contains(reference) {
            state.blend_mode = if blend_mode.is_normal() {
                String::new()
            } else {
                blend_mode.as_str().into()
            };
        }
        if !self.cache_overridden.contains(reference) {
            state.cache_as_bitmap = cache_as_bitmap;
        }
        if state.isolated() || state.scale9_grid.is_some() {
            let existing = self
                .filters
                .keys()
                .chain(self.as2_render_states.keys())
                .filter(|id| *id != reference)
                .collect::<BTreeSet<_>>()
                .len();
            let has_filters = self.filters.contains_key(reference);
            if has_filters || existing < 128 {
                self.as2_render_states.insert(reference.clone(), state);
            }
        } else {
            self.as2_render_states.remove(reference);
        }
    }
    pub(super) fn apply_filters(&self, snapshot: &mut RuntimeSnapshot) {
        // Objects are emitted parent-first. A single optional ID per object/draw
        // avoids cloning an inherited chain into every descendant primitive.
        let mut nearest: HashMap<ObjectRef, Option<String>> = HashMap::new();
        for object in &snapshot.objects {
            let parent = object
                .parent_ref
                .as_ref()
                .and_then(|id| nearest.get(id))
                .cloned()
                .flatten();
            let render = self
                .as2_render_states
                .get(&object.object_ref)
                .cloned()
                .unwrap_or_default();
            let current = if object.filters.is_empty() && !render.isolated() {
                parent
            } else {
                let id = format!(
                    "filter-{}-{}",
                    object.object_ref.generation, object.object_ref.id
                );
                let alpha_masks = object
                    .clip_ids
                    .iter()
                    .filter_map(|id| {
                        let clip = snapshot.clips.iter().find(|clip| &clip.id == id)?;
                        Some(RuntimeAlphaMask {
                            clip_id: id.clone(),
                            components: clip.alpha_components.clone()?,
                        })
                    })
                    .collect();
                let composite_operation = if render.blend() == "alpha" && parent.is_none() {
                    // Flash BlendMode.ALPHA masks an enclosing BlendMode.LAYER group; without an
                    // enclosing isolated parent group, do not wipe the root stage outside bounds.
                    "source-over".into()
                } else {
                    render.operation().into()
                };
                snapshot.filter_groups.push(RuntimeFilterGroup {
                    id: id.clone(),
                    owner_ref: object.object_ref.clone(),
                    parent_id: parent,
                    filters: object.filters.clone(),
                    clip_ids: object.clip_ids.clone(),
                    composite_operation,
                    opaque_background: render.opaque_background.map(|rgb| {
                        object.concatenated_color_transform.apply([
                            (rgb >> 16) as u8,
                            (rgb >> 8) as u8,
                            rgb as u8,
                            255,
                        ])
                    }),
                    cache_as_bitmap: render.cache_as_bitmap || !object.filters.is_empty(),
                    alpha_masks,
                });
                Some(id)
            };
            nearest.insert(object.object_ref.clone(), current);
        }
        for draw in &mut snapshot.draws {
            draw.filter_id = nearest.get(&draw.owner_ref).cloned().flatten();
        }
    }
}
