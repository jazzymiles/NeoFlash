//! Keyframes, tweens, sound spans, elements, primitives, transforms, and script units.

use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    /// Internal frame index is zero-based. The editor and goto API display one-based frames.
    pub frame: u32,
    pub elements: Vec<Element>,
    pub tween: Option<Easing>,
    pub label: String,
    /// Classification of `label`: navigable `Name` (default), authoring-only `Comment`, or
    /// browser/bookmark `Anchor` (format 14).
    #[serde(default, skip_serializing_if = "FrameLabelType::is_default")]
    pub label_type: FrameLabelType,
    /// How the span starting here interpolates when `tween` is set.
    #[serde(default, skip_serializing_if = "TweenKind::is_classic")]
    pub tween_kind: TweenKind,
    /// Property keyframe (◆) inside a motion tween span: the properties keyed at
    /// this frame. `None` is an ordinary keyframe that starts a new span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyed_properties: Option<Vec<TweenProperty>>,
    /// Rotate tweened objects to follow the motion guide path.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub orient_to_path: bool,
    /// Per-property easing overrides on a motion tween start keyframe (document version 7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub property_eases: Vec<(TweenProperty, Easing)>,
    /// Open spatial curve of a motion span, in timeline coordinates (format 8).
    /// The first element supplies the reference position; other elements keep their own
    /// track offsets. MoveTo followed by LineTo/CubicTo; position keys control timing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_path: Option<Vec<PathCommand>>,
    /// Sparse per-object Motion Tween settings. Empty keeps the legacy shared settings above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motion_tracks: Vec<MotionTrackOverride>,
    /// Per-object property keys. `None` keeps legacy `keyed_properties`/`roving` semantics;
    /// `Some` is authoritative even when no object is keyed at this frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_keys: Option<Vec<MotionPropertyKey>>,
    /// Keep nested graphic symbol animations synchronized across this tween span
    /// (document version 7).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sync_symbols: bool,
    /// Snap this tween's path to its layer's motion guide (motion: version 7;
    /// classic endpoint snapping: version 8).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub snap_to_guide: bool,
    /// Timeline sound started (or stopped) when the playhead enters this keyframe
    /// (document version 6). The layer then shows as a Sound layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<FrameSound>,
    /// Authoring correspondence hints for a shape tween span starting here (document version 7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shape_hints: Vec<ShapeHint>,
    /// Additional full rotations added during a classic tween span (format 9).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub classic_rotate_turns: u32,
    /// Rotation interpolation mode for a classic tween span (format 9).
    #[serde(default, skip_serializing_if = "ClassicRotateDirection::is_default")]
    pub classic_rotate_dir: ClassicRotateDirection,
    /// Whether a classic tween interpolates scale and dimensions (default `true`, format 9).
    #[serde(default = "bool_true", skip_serializing_if = "is_true")]
    pub tween_scale: bool,
    /// Spatial roving keyframe inside a motion tween span: timing is distributed
    /// proportionally to arc length along the motion path (format 9).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub roving: bool,
    /// Master/Essential property overrides for symbol instances at this keyframe (format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instance_overrides: Vec<InstancePropertyOverride>,
    /// Authored bitmap fills for shapes on this keyframe (format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bitmap_fills: Vec<AuthoredBitmapFill>,
    /// Serializable Asset Warp rigs for elements on this keyframe (T-112, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asset_warps: Vec<AssetWarpRig>,
    /// 2D camera pose at this keyframe (T-113, format 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraPose>,
    /// Parent-child hierarchy links between elements on this keyframe (T-113, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_parents: Vec<ElementParentLink>,
    /// Element IDs marked as authoring Null/Controller objects on this keyframe (T-113, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controller_elements: Vec<Id>,
    /// Bounded Inverse Kinematics (IK) armatures on this keyframe (T-113, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ik_armatures: Vec<IkArmature>,
    /// Extended IK joint constraints, speed, spring strength and damping per bone (`T-501`, format 16).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ik_joint_specs: Vec<crate::IkJointSpec>,
    /// Persisted Bind Tool (`Tool::Bind`) multi-bone shape skin weights (`T-501`, format 16).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ik_skins: Vec<crate::IkShapeSkin>,
    /// Editable appearance/modifier stacks and linked styles for elements on this keyframe (T-114, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appearances: Vec<ElementAppearance>,
    /// Authored timeline video span and cue points on this keyframe (T-118, format 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<crate::TimelineVideoSpan>,
    /// Extended WAI-ARIA role, live region, focus group, and reading-order metadata per element (T-117, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extended_accessibility: Vec<crate::ExtendedAccessibility>,
    /// Non-destructive envelope warps, procedural path effects, blends, freeform gradients, and gradient meshes (T-120, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vector_effects: Vec<crate::ElementVectorEffects>,
    /// Deterministic property expressions modulating transform properties on this keyframe (T-121, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub property_expressions: Vec<crate::PropertyExpression>,
    /// Optional 1/2/3-point perspective grid configuration stored on the timeline's primary keyframe (T-120, format 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perspective_grid: Option<crate::PerspectiveGridSpec>,
    /// Optional preview work area bounds stored on the timeline's primary keyframe (T-121, format 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_area: Option<crate::PreviewWorkArea>,
    /// Rich timeline span markers stored on the timeline's primary keyframe (T-121, format 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<crate::TimelineMarker>,
    /// Keyframe-level display filters applied to content on this keyframe span and interpolated
    /// across tweens (Flash CS5.5+ / Animate, format 11).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<crate::FilterSpec>,
}

impl Default for Keyframe {
    fn default() -> Self {
        Self {
            frame: 0,
            elements: Vec::new(),
            tween: None,
            label: String::new(),
            label_type: FrameLabelType::Name,
            tween_kind: TweenKind::Classic,
            keyed_properties: None,
            orient_to_path: false,
            property_eases: Vec::new(),
            motion_path: None,
            motion_tracks: Vec::new(),
            motion_keys: None,
            sync_symbols: false,
            snap_to_guide: false,
            sound: None,
            shape_hints: Vec::new(),
            classic_rotate_turns: 0,
            classic_rotate_dir: ClassicRotateDirection::Auto,
            tween_scale: true,
            roving: false,
            instance_overrides: Vec::new(),
            bitmap_fills: Vec::new(),
            asset_warps: Vec::new(),
            camera: None,
            element_parents: Vec::new(),
            controller_elements: Vec::new(),
            ik_armatures: Vec::new(),
            ik_joint_specs: Vec::new(),
            ik_skins: Vec::new(),
            appearances: Vec::new(),
            video: None,
            extended_accessibility: Vec::new(),
            vector_effects: Vec::new(),
            property_expressions: Vec::new(),
            perspective_grid: None,
            work_area: None,
            markers: Vec::new(),
            filters: Vec::new(),
        }
    }
}

impl Keyframe {
    pub const MAX_ROTATE_TURNS: u32 = 1000;

    /// True when this keyframe carries a runtime-navigable frame label (`Name` or `Anchor`,
    /// non-empty, and not a legacy `//` authoring comment).
    pub fn is_navigable_label(&self) -> bool {
        !self.label.is_empty()
            && self.label_type != FrameLabelType::Comment
            && !self.label.starts_with("//")
    }

    pub fn motion_track(&self, element_id: &str) -> Option<&MotionTrackOverride> {
        self.motion_tracks
            .iter()
            .find(|track| track.element_id == element_id)
    }

    pub fn motion_track_mut(&mut self, element_id: &str) -> Option<&mut MotionTrackOverride> {
        self.motion_tracks
            .iter_mut()
            .find(|track| track.element_id == element_id)
    }

    /// Return the sparse settings entry for `element_id`, creating it when needed.
    pub fn ensure_motion_track(&mut self, element_id: &str) -> &mut MotionTrackOverride {
        if let Some(index) = self
            .motion_tracks
            .iter()
            .position(|track| track.element_id == element_id)
        {
            return &mut self.motion_tracks[index];
        }
        self.motion_tracks
            .push(MotionTrackOverride::new(element_id));
        self.motion_tracks.last_mut().unwrap()
    }

    /// Follow a fresh-ID operation for all element, symbol, and resource references on this keyframe (`T-259` / `T-260`).
    pub fn remap_all_ids(
        &mut self,
        elem_map: &HashMap<Id, Id>,
        symbol_map: Option<&std::collections::BTreeMap<Id, Id>>,
        resource_map: Option<&std::collections::BTreeMap<Id, Id>>,
    ) {
        if let Some(rmap) = resource_map {
            if let Some(snd) = &mut self.sound
                && let Some(rid) = rmap.get(&snd.resource)
            {
                snd.resource = rid.clone();
            }
            if let Some(vid) = &mut self.video
                && let Some(rid) = rmap.get(&vid.resource)
            {
                vid.resource = rid.clone();
            }
        }
        self.remap_motion_element_ids(elem_map);
        for ov in &mut self.instance_overrides {
            if let Some(eid) = elem_map.get(&ov.instance_id) {
                ov.instance_id = eid.clone();
            }
        }
        for bf in &mut self.bitmap_fills {
            if let Some(eid) = elem_map.get(&bf.element_id) {
                bf.element_id = eid.clone();
            }
            if let Some(rmap) = resource_map
                && let Some(rid) = rmap.get(&bf.resource_id)
            {
                bf.resource_id = rid.clone();
            }
        }
        for warp in &mut self.asset_warps {
            if let Some(eid) = elem_map.get(&warp.element_id) {
                warp.element_id = eid.clone();
            }
        }
        for pl in &mut self.element_parents {
            if let Some(eid) = elem_map.get(&pl.child_id) {
                pl.child_id = eid.clone();
            }
            if let Some(pid) = elem_map.get(&pl.parent_id) {
                pl.parent_id = pid.clone();
            }
        }
        for cid in &mut self.controller_elements {
            if let Some(eid) = elem_map.get(cid) {
                *cid = eid.clone();
            }
        }
        for arm in &mut self.ik_armatures {
            if let Some(aid) = elem_map.get(&arm.id) {
                arm.id = aid.clone();
            }
            if let Some(bid) = elem_map.get(&arm.effector_bone_id) {
                arm.effector_bone_id = bid.clone();
            }
            for bone in &mut arm.bones {
                if let Some(bid) = elem_map.get(&bone.id) {
                    bone.id = bid.clone();
                }
                if let Some(eid) = elem_map.get(&bone.element_id) {
                    bone.element_id = eid.clone();
                }
                if let Some(pbid) = &mut bone.parent_bone_id
                    && let Some(mapped) = elem_map.get(pbid)
                {
                    *pbid = mapped.clone();
                }
            }
        }
        for js in &mut self.ik_joint_specs {
            if let Some(bid) = elem_map.get(&js.bone_id) {
                js.bone_id = bid.clone();
            }
        }
        for skin in &mut self.ik_skins {
            if let Some(eid) = elem_map.get(&skin.shape_element_id) {
                skin.shape_element_id = eid.clone();
            }
            if let Some(aid) = elem_map.get(&skin.armature_id) {
                skin.armature_id = aid.clone();
            }
            for (bone_id, _, _) in &mut skin.rest_bones {
                if let Some(bid) = elem_map.get(bone_id) {
                    *bone_id = bid.clone();
                }
            }
            for binding in &mut skin.bindings {
                for weight in &mut binding.weights {
                    if let Some(bid) = elem_map.get(&weight.bone_id) {
                        weight.bone_id = bid.clone();
                    }
                }
            }
        }
        for app in &mut self.appearances {
            if let Some(eid) = elem_map.get(&app.element_id) {
                app.element_id = eid.clone();
            }
        }
        for acc in &mut self.extended_accessibility {
            if let Some(eid) = elem_map.get(&acc.element_id) {
                acc.element_id = eid.clone();
            }
            if let Some(lbl) = &mut acc.aria_labelled_by
                && let Some(eid) = elem_map.get(lbl)
            {
                *lbl = eid.clone();
            }
            if let Some(desc) = &mut acc.aria_described_by
                && let Some(eid) = elem_map.get(desc)
            {
                *desc = eid.clone();
            }
            for ctrl in &mut acc.aria_controls {
                if let Some(eid) = elem_map.get(ctrl) {
                    *ctrl = eid.clone();
                }
            }
        }
        for fx in &mut self.vector_effects {
            if let Some(eid) = elem_map.get(&fx.element_id) {
                fx.element_id = eid.clone();
            }
            if let Some(blend) = &mut fx.vector_blend
                && let Some(tid) = elem_map.get(&blend.target_element_id)
            {
                blend.target_element_id = tid.clone();
            }
        }
        for el in &mut self.elements {
            if let Some(eid) = elem_map.get(&el.id) {
                el.id = eid.clone();
            }
            match &mut el.kind {
                ElementKind::Instance { symbol_id, .. } => {
                    if let Some(smap) = symbol_map
                        && let Some(sid) = smap.get(symbol_id)
                    {
                        *symbol_id = sid.clone();
                    }
                }
                ElementKind::Bitmap { resource_id, .. } => {
                    if let Some(rmap) = resource_map
                        && let Some(rid) = rmap.get(resource_id)
                    {
                        *resource_id = rid.clone();
                    }
                }
                _ => {}
            }
        }
    }

    /// Follow a fresh-ID operation for only the object references owned by Motion data.
    /// IDs absent from `remap` are deliberately retained so partial imports cannot retarget
    /// a track to an unrelated object.
    pub fn remap_motion_element_ids(&mut self, remap: &HashMap<Id, Id>) {
        for track in &mut self.motion_tracks {
            if let Some(fresh) = remap.get(&track.element_id) {
                track.element_id = fresh.clone();
            }
        }
        if let Some(keys) = &mut self.motion_keys {
            for key in keys {
                if let Some(fresh) = remap.get(&key.element_id) {
                    key.element_id = fresh.clone();
                }
            }
        }
    }

    pub fn motion_easing_for(&self, element_id: &str) -> Easing {
        self.motion_track(element_id)
            .and_then(|track| track.easing)
            .or(self.tween)
            .unwrap_or(Easing::Linear)
    }

    pub fn motion_property_ease_for(&self, element_id: &str, property: TweenProperty) -> Easing {
        let overrides = self
            .motion_track(element_id)
            .and_then(|track| track.property_eases.as_deref())
            .unwrap_or(&self.property_eases);
        overrides
            .iter()
            .find(|(candidate, _)| *candidate == property)
            .map(|(_, ease)| *ease)
            .unwrap_or_else(|| self.motion_easing_for(element_id))
    }

    pub fn motion_orient_to_path_for(&self, element_id: &str) -> bool {
        self.motion_track(element_id)
            .and_then(|track| track.orient_to_path)
            .unwrap_or(self.orient_to_path)
    }

    pub fn motion_snap_to_guide_for(&self, element_id: &str) -> bool {
        self.motion_track(element_id)
            .and_then(|track| track.snap_to_guide)
            .unwrap_or(self.snap_to_guide)
    }

    pub fn motion_sync_symbols_for(&self, element_id: &str) -> bool {
        self.motion_track(element_id)
            .and_then(|track| track.sync_symbols)
            .unwrap_or(self.sync_symbols)
    }

    pub fn motion_path_for(&self, element_id: &str) -> MotionPathSource<'_> {
        match self
            .motion_track(element_id)
            .and_then(|track| track.motion_path.as_ref())
        {
            Some(MotionPathOverride::Disabled) => MotionPathSource::None,
            Some(MotionPathOverride::Path { commands }) => {
                MotionPathSource::Object(commands.as_slice())
            }
            None => self
                .motion_path
                .as_deref()
                .map_or(MotionPathSource::None, MotionPathSource::Legacy),
        }
    }

    /// Properties keyed for one object. Explicit format-10 keys are authoritative;
    /// absent format-10 data retains the legacy broadcast semantics.
    pub fn motion_key_properties_for(&self, element_id: &str) -> &[TweenProperty] {
        match &self.motion_keys {
            Some(keys) => keys
                .iter()
                .find(|key| key.element_id == element_id)
                .map_or(&[], |key| key.properties.as_slice()),
            None => self.keyed_properties.as_deref().unwrap_or(&[]),
        }
    }

    pub fn motion_key_roving_for(&self, element_id: &str) -> bool {
        match &self.motion_keys {
            Some(keys) => keys
                .iter()
                .find(|key| key.element_id == element_id)
                .is_some_and(|key| key.roving),
            None => self.roving,
        }
    }

    /// Convert one legacy broadcast property key into explicit per-object entries without
    /// changing its behavior. New object-specific edits can then modify only their entry.
    pub fn materialize_motion_keys(&mut self) {
        if self.motion_keys.is_some() {
            return;
        }
        let properties = self.keyed_properties.clone().unwrap_or_default();
        let roving = self.roving
            && (properties.contains(&TweenProperty::X) || properties.contains(&TweenProperty::Y));
        let keys = if properties.is_empty() {
            Vec::new()
        } else {
            self.elements
                .iter()
                .map(|element| MotionPropertyKey {
                    element_id: element.id.clone(),
                    properties: properties.clone(),
                    roving,
                })
                .collect()
        };
        self.motion_keys = Some(keys);
        self.roving = false;
        self.sync_motion_key_union();
    }

    pub fn ensure_motion_property_key(&mut self, element_id: &str) -> &mut MotionPropertyKey {
        self.materialize_motion_keys();
        let keys = self.motion_keys.as_mut().unwrap();
        if let Some(index) = keys.iter().position(|key| key.element_id == element_id) {
            return &mut keys[index];
        }
        keys.push(MotionPropertyKey {
            element_id: element_id.to_owned(),
            properties: Vec::new(),
            roving: false,
        });
        keys.last_mut().unwrap()
    }

    /// Rebuild the legacy structural union used to identify a Motion property key.
    pub fn sync_motion_key_union(&mut self) {
        let Some(keys) = &self.motion_keys else {
            return;
        };
        let union = TweenProperty::ALL
            .into_iter()
            .filter(|property| keys.iter().any(|key| key.properties.contains(property)))
            .collect();
        self.keyed_properties = Some(union);
    }

    pub fn bitmap_fill(&self, element_id: &str) -> Option<&AuthoredBitmapFill> {
        self.bitmap_fills
            .iter()
            .find(|bf| bf.element_id == element_id)
    }

    pub fn set_bitmap_fill(&mut self, fill: AuthoredBitmapFill) {
        if let Some(slot) = self
            .bitmap_fills
            .iter_mut()
            .find(|bf| bf.element_id == fill.element_id)
        {
            *slot = fill;
        } else {
            self.bitmap_fills.push(fill);
        }
    }

    pub fn clear_bitmap_fill(&mut self, element_id: &str) {
        self.bitmap_fills.retain(|bf| bf.element_id != element_id);
    }

    pub fn instance_override(
        &self,
        instance_id: &str,
        target_name: &str,
    ) -> Option<&InstancePropertyOverride> {
        self.instance_overrides
            .iter()
            .find(|ov| ov.instance_id == instance_id && ov.target_name == target_name)
    }

    pub fn set_instance_override(&mut self, ov: InstancePropertyOverride) {
        if let Some(slot) = self
            .instance_overrides
            .iter_mut()
            .find(|item| item.instance_id == ov.instance_id && item.target_name == ov.target_name)
        {
            *slot = ov;
        } else {
            self.instance_overrides.push(ov);
        }
    }

    pub fn asset_warp(&self, element_id: &str) -> Option<&AssetWarpRig> {
        self.asset_warps.iter().find(|w| w.element_id == element_id)
    }

    pub fn asset_warp_mut(&mut self, element_id: &str) -> Option<&mut AssetWarpRig> {
        self.asset_warps
            .iter_mut()
            .find(|w| w.element_id == element_id)
    }

    pub fn set_asset_warp(&mut self, rig: AssetWarpRig) {
        if let Some(slot) = self
            .asset_warps
            .iter_mut()
            .find(|w| w.element_id == rig.element_id)
        {
            *slot = rig;
        } else {
            self.asset_warps.push(rig);
        }
    }

    /// Reset all movable pins in the element's Asset Warp rig back to their rest positions and zero rotation (T-112).
    pub fn reset_asset_warp(&mut self, element_id: &str) -> bool {
        let Some(rig) = self.asset_warp_mut(element_id) else {
            return false;
        };
        for pin in &mut rig.pins {
            pin.pos = pin.rest_pos;
            pin.rotation = 0.0;
        }
        true
    }

    /// Fallibly bake/expand the element's Asset Warp rig into its geometry, returning
    /// `Err(GeometryError)` and keeping both the original element and rig intact when subdivision
    /// would exceed [`crate::MAX_PATH_COMMANDS`] (`ED-30`).
    pub fn try_bake_asset_warp(&mut self, element_id: &str) -> Result<bool, crate::GeometryError> {
        let Some(rig) = self.asset_warp(element_id).cloned() else {
            return Ok(false);
        };
        let Some(idx) = self.elements.iter().position(|e| e.id == element_id) else {
            return Ok(false);
        };
        let baked = crate::geometry::try_apply_asset_warp_to_element(&self.elements[idx], &rig)?;
        self.elements[idx] = baked;
        self.asset_warps.retain(|w| w.element_id != element_id);
        Ok(true)
    }

    /// Deterministically bake/expand the element's Asset Warp rig into its geometry and remove the
    /// rig (`T-112`, `ED-30`). Returns `false` without mutating the element or removing the rig if
    /// baking would exceed [`crate::MAX_PATH_COMMANDS`].
    pub fn bake_asset_warp(&mut self, element_id: &str) -> bool {
        matches!(self.try_bake_asset_warp(element_id), Ok(true))
    }

    pub fn parent_of(&self, child_id: &str) -> Option<&str> {
        self.element_parents
            .iter()
            .find(|p| p.child_id == child_id)
            .map(|p| p.parent_id.as_str())
    }

    /// Set or clear an element's parent on this keyframe, rejecting self-parenting and cycles (T-113).
    pub fn set_element_parent(
        &mut self,
        child_id: Id,
        parent_id: Option<Id>,
    ) -> Result<(), &'static str> {
        let Some(parent_id) = parent_id else {
            self.element_parents.retain(|p| p.child_id != child_id);
            return Ok(());
        };
        if child_id == parent_id {
            return Err("an element cannot be parented to itself");
        }
        if !self.elements.iter().any(|e| e.id == child_id)
            || !self.elements.iter().any(|e| e.id == parent_id)
        {
            return Err("both child and parent elements must exist on the keyframe");
        }
        let mut cursor = Some(parent_id.as_str());
        let mut steps = 0usize;
        while let Some(cur) = cursor {
            if cur == child_id {
                return Err("parenting cycle detected");
            }
            steps += 1;
            if steps > self.elements.len() + 1 {
                return Err("parenting cycle detected");
            }
            cursor = self.parent_of(cur);
        }
        if let Some(slot) = self
            .element_parents
            .iter_mut()
            .find(|p| p.child_id == child_id)
        {
            slot.parent_id = parent_id;
        } else {
            self.element_parents.push(ElementParentLink {
                child_id,
                parent_id,
            });
        }
        Ok(())
    }

    /// Effective 2D affine matrix `[a, b, c, d, tx, ty]` of `element_id` in layer coordinates after walking its parent chain (T-113).
    pub fn element_world_matrix(&self, element_id: &str) -> Option<[f64; 6]> {
        let el = self.elements.iter().find(|e| e.id == element_id)?;
        let mut m = crate::evaluate::transform_matrix(el.transform);
        let mut cursor = self.parent_of(element_id);
        let mut depth = 0usize;
        while let Some(pid) = cursor {
            if depth >= 64 {
                break;
            }
            let Some(parent) = self.elements.iter().find(|e| e.id == pid) else {
                break;
            };
            m = crate::evaluate::affine_multiply(
                crate::evaluate::transform_matrix(parent.transform),
                m,
            );
            cursor = self.parent_of(pid);
            depth += 1;
        }
        Some(m)
    }

    /// Reparent `child_id` to `new_parent_id` while adjusting `child.transform` so its world matrix on stage is preserved (T-113).
    pub fn reparent_preserving_world_transform(
        &mut self,
        child_id: &str,
        new_parent_id: Option<&str>,
    ) -> Result<(), &'static str> {
        let world = self
            .element_world_matrix(child_id)
            .ok_or("child element does not exist on keyframe")?;
        let new_parent_world = match new_parent_id {
            Some(pid) => self
                .element_world_matrix(pid)
                .ok_or("parent element does not exist on keyframe")?,
            None => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        self.set_element_parent(child_id.to_owned(), new_parent_id.map(str::to_owned))?;
        let inv_parent = crate::geometry::invert_affine_matrix(new_parent_world)
            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let local_matrix = crate::evaluate::affine_multiply(inv_parent, world);
        if let Some(new_t) = Transform::from_matrix(local_matrix)
            && let Some(child) = self.elements.iter_mut().find(|e| e.id == child_id)
        {
            child.transform.x = new_t.x;
            child.transform.y = new_t.y;
            child.transform.scale_x = new_t.scale_x;
            child.transform.scale_y = new_t.scale_y;
            child.transform.rotation = new_t.rotation;
            child.transform.skew = new_t.skew;
        }
        Ok(())
    }

    pub fn appearance(&self, element_id: &str) -> Option<&ElementAppearance> {
        self.appearances.iter().find(|a| a.element_id == element_id)
    }

    pub fn set_appearance(&mut self, appearance: ElementAppearance) {
        if let Some(slot) = self
            .appearances
            .iter_mut()
            .find(|a| a.element_id == appearance.element_id)
        {
            *slot = appearance;
        } else {
            self.appearances.push(appearance);
        }
    }

    /// Deterministically expand/bake the appearance stack and modifiers of `element_id` into
    /// concrete elements on this keyframe while reserving generated IDs against all existing
    /// keyframe element IDs (`T-114`, `ED-44`).
    /// Prune element-keyed side tables on this keyframe so only entries referencing present
    /// `self.elements` (and valid remaining IK armatures/bones) are retained (`ED-120`).
    pub fn prune_element_side_tables(&mut self) {
        let present: std::collections::HashSet<Id> =
            self.elements.iter().map(|e| e.id.clone()).collect();
        self.instance_overrides
            .retain(|ov| present.contains(&ov.instance_id));
        self.bitmap_fills
            .retain(|bf| present.contains(&bf.element_id));
        self.asset_warps.retain(|w| present.contains(&w.element_id));
        self.element_parents
            .retain(|pl| present.contains(&pl.child_id) && present.contains(&pl.parent_id));
        self.controller_elements.retain(|id| present.contains(id));
        self.appearances
            .retain(|app| present.contains(&app.element_id));
        self.extended_accessibility
            .retain(|acc| present.contains(&acc.element_id));
        for fx in &mut self.vector_effects {
            if fx
                .vector_blend
                .as_ref()
                .is_some_and(|b| !present.contains(&b.target_element_id))
            {
                fx.vector_blend = None;
            }
        }
        self.vector_effects
            .retain(|fx| present.contains(&fx.element_id) && !fx.is_empty());
        self.motion_tracks
            .retain(|mt| present.contains(&mt.element_id));
        self.ik_armatures.retain(|arm| {
            !arm.bones.is_empty() && arm.bones.iter().all(|b| present.contains(&b.element_id))
        });
        let arm_ids: std::collections::HashSet<&str> =
            self.ik_armatures.iter().map(|a| a.id.as_str()).collect();
        let bone_ids: std::collections::HashSet<&str> = self
            .ik_armatures
            .iter()
            .flat_map(|a| a.bones.iter().map(|b| b.id.as_str()))
            .collect();
        self.ik_skins.retain(|skin| {
            present.contains(&skin.shape_element_id) && arm_ids.contains(skin.armature_id.as_str())
        });
        self.ik_joint_specs
            .retain(|js| bone_ids.contains(js.bone_id.as_str()));
    }

    pub fn expand_element_appearance(&mut self, element_id: &str) -> Vec<Id> {
        let mut occupied: std::collections::HashSet<Id> =
            self.elements.iter().map(|e| e.id.clone()).collect();
        self.expand_element_appearance_with_occupied(element_id, &mut occupied)
    }

    /// Expand/bake the appearance stack of `element_id` while reserving generated IDs against a
    /// caller-supplied project-wide `occupied_ids` set (`ED-44`, `ED-83`).
    pub fn expand_element_appearance_with_occupied(
        &mut self,
        element_id: &str,
        occupied_ids: &mut std::collections::HashSet<Id>,
    ) -> Vec<Id> {
        let Some(app) = self.appearance(element_id).cloned() else {
            return Vec::new();
        };
        let Some(idx) = self.elements.iter().position(|e| e.id == element_id) else {
            return Vec::new();
        };
        for el in &self.elements {
            occupied_ids.insert(el.id.clone());
        }
        let orig_base = self.elements[idx].clone();
        let veff_opt = self.vector_effects(element_id).cloned();
        let resolved_mesh = veff_opt
            .as_ref()
            .and_then(|fx| fx.resolved_vector_mesh(&orig_base))
            .filter(|mesh| mesh.validate().is_ok());
        let base = if let Some(veff) = &veff_opt {
            crate::vector_effects::expand_vector_effects(&orig_base, veff)
        } else {
            orig_base
        };
        let raw_expanded = crate::geometry::evaluate_element_appearance(&base, &app);
        if raw_expanded.is_empty() {
            return Vec::new();
        }
        for item in &raw_expanded {
            if let Some((cmds, _)) = item.to_path_commands()
                && crate::geometry::validate_path_commands(&cmds).is_err()
            {
                return Vec::new();
            }
        }
        let mut raw_blend_steps = Vec::new();
        if let Some(veff) = &veff_opt
            && let Some(blend_spec) = &veff.vector_blend
            && let Some(target_el) = self
                .elements
                .iter()
                .find(|cand| cand.id == blend_spec.target_element_id)
        {
            for step in
                crate::vector_effects::generate_vector_blend_steps(&base, target_el, blend_spec)
            {
                if let Some((cmds, _)) = step.to_path_commands()
                    && crate::geometry::validate_path_commands(&cmds).is_err()
                {
                    return Vec::new();
                }
                raw_blend_steps.push(step);
            }
        }
        let mut kept_input_id = false;
        let mut expanded = Vec::with_capacity(raw_expanded.len() + raw_blend_steps.len());
        for mut item in raw_expanded {
            if item.id == base.id && !kept_input_id {
                kept_input_id = true;
            } else {
                item.id = reserve_synthetic_id(occupied_ids, item.id);
            }
            expanded.push(item);
        }
        for mut step in raw_blend_steps {
            step.id = reserve_synthetic_id(occupied_ids, step.id);
            expanded.push(step);
        }
        self.appearances.retain(|a| a.element_id != element_id);
        self.vector_effects.retain(|v| v.element_id != element_id);
        let ids: Vec<Id> = expanded.iter().map(|e| e.id.clone()).collect();
        let mesh_target_id = expanded
            .iter()
            .find(|e| e.to_path_commands().is_some())
            .map(|e| e.id.clone());
        self.elements.splice(idx..=idx, expanded);
        if let (Some(mesh), Some(target_id)) = (resolved_mesh, mesh_target_id) {
            self.set_vector_effects(crate::ElementVectorEffects {
                element_id: target_id,
                vector_mesh: Some(mesh),
                ..Default::default()
            });
        }
        ids
    }
}

/// Authoring correspondence marker for a shape tween span (document version 7).
/// Maps a normalized `[0.0..=1.0, 0.0..=1.0]` UV position on the start shape's bounds
/// to a normalized `[0.0..=1.0, 0.0..=1.0]` UV position on the end shape's bounds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShapeHint {
    pub label: char,
    pub start_uv: [f64; 2],
    pub end_uv: [f64; 2],
}

impl ShapeHint {
    pub const MAX_HINTS: usize = 26;
}

/// A library audio resource attached to a keyframe (Flash frame sound).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameSound {
    /// `ResourceUnit` ID of an `audio/*` resource.
    pub resource: Id,
    #[serde(default, skip_serializing_if = "SoundSync::is_event")]
    pub sync: SoundSync,
    /// Number of plays (Flash "Repeat"); at least 1.
    #[serde(
        default = "FrameSound::one",
        skip_serializing_if = "FrameSound::is_one"
    )]
    pub loops: u32,
    /// Flash "Loop": repeat until stopped (Event/Start) or until the span ends (Stream).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loop_forever: bool,
    #[serde(default, skip_serializing_if = "SoundEffect::is_none")]
    pub effect: SoundEffect,
    /// Custom stereo volume envelope points `[position, left, right]` (`0.0..=1.0`, format 7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<Vec<[f64; 3]>>,
    /// Playback trim start in seconds within the audio resource (format 7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_point: Option<f64>,
    /// Playback trim end in seconds within the audio resource (format 7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_point: Option<f64>,
}

impl FrameSound {
    /// Largest repeat count, as in Flash.
    pub const MAX_LOOPS: u32 = 10_000;
    /// Largest number of custom stereo envelope control points.
    pub const MAX_ENVELOPE_POINTS: usize = 32;
    /// Largest frame-sound trim timestamp in seconds (24 hours).
    pub const MAX_SOUND_TRIM_SECONDS: f64 = 86_400.0;

    pub fn new(resource: impl Into<Id>) -> Self {
        Self {
            resource: resource.into(),
            sync: SoundSync::Event,
            loops: 1,
            loop_forever: false,
            effect: SoundEffect::None,
            envelope: None,
            in_point: None,
            out_point: None,
        }
    }
    /// Effective stereo volume envelope as `[position, left, right]` points (`0.0..=1.0`).
    pub fn envelope_points(&self) -> Vec<[f64; 3]> {
        if let Some(points) = &self.envelope
            && !points.is_empty()
        {
            return points.clone();
        }
        self.effect
            .envelope()
            .iter()
            .map(|&(position, left, right)| [position, left, right])
            .collect()
    }
    /// Left and right gain at `position` (`0.0..=1.0`) of the played length.
    pub fn gains_at(&self, position: f64) -> (f64, f64) {
        crate::timeline_sound::envelope_gains(&self.envelope_points(), position)
    }
    pub(super) fn one() -> u32 {
        1
    }
    pub(super) fn is_one(value: &u32) -> bool {
        *value == 1
    }
}

/// How a frame sound relates to the timeline (Flash "Sync").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundSync {
    /// Play to the end on every entry, overlapping earlier instances.
    #[default]
    Event,
    /// Like Event, but not while an instance of the same sound is still playing.
    Start,
    /// Stop every playing instance of the sound.
    Stop,
    /// Locked to the timeline: plays only while the playhead runs through the span.
    Stream,
}

impl SoundSync {
    pub const ALL: [Self; 4] = [Self::Event, Self::Start, Self::Stop, Self::Stream];
    pub fn is_event(&self) -> bool {
        *self == Self::Event
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Event => "Event",
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Stream => "Stream",
        }
    }
}

/// Flash preset volume envelopes of a frame sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundEffect {
    #[default]
    None,
    LeftChannel,
    RightChannel,
    FadeLeftToRight,
    FadeRightToLeft,
    FadeIn,
    FadeOut,
    Custom,
}

impl SoundEffect {
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::LeftChannel,
        Self::RightChannel,
        Self::FadeLeftToRight,
        Self::FadeRightToLeft,
        Self::FadeIn,
        Self::FadeOut,
        Self::Custom,
    ];
    pub fn is_none(&self) -> bool {
        *self == Self::None
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::LeftChannel => "Left channel",
            Self::RightChannel => "Right channel",
            Self::FadeLeftToRight => "Fade left to right",
            Self::FadeRightToLeft => "Fade right to left",
            Self::FadeIn => "Fade in",
            Self::FadeOut => "Fade out",
            Self::Custom => "Custom",
        }
    }
    /// Volume envelope as `(position, left, right)` points; `position` is the fraction
    /// 0..=1 of the played length, levels are 0..=1 and linear between points.
    pub fn envelope(self) -> &'static [(f64, f64, f64)] {
        match self {
            Self::None | Self::Custom => &[(0.0, 1.0, 1.0)],
            Self::LeftChannel => &[(0.0, 1.0, 0.0)],
            Self::RightChannel => &[(0.0, 0.0, 1.0)],
            Self::FadeLeftToRight => &[(0.0, 1.0, 0.0), (1.0, 0.0, 1.0)],
            Self::FadeRightToLeft => &[(0.0, 0.0, 1.0), (1.0, 1.0, 0.0)],
            Self::FadeIn => &[(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)],
            Self::FadeOut => &[(0.0, 1.0, 1.0), (1.0, 0.0, 0.0)],
        }
    }
    /// Left and right gain at `position` (0..=1) of the played length.
    pub fn gains_at(self, position: f64) -> (f64, f64) {
        let points: Vec<[f64; 3]> = self
            .envelope()
            .iter()
            .map(|&(position, left, right)| [position, left, right])
            .collect();
        crate::timeline_sound::envelope_gains(&points, position)
    }
}

/// Interpolation used by a tweened span.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TweenKind {
    /// Pose interpolation between two keyframes, matching objects by identity.
    #[default]
    Classic,
    /// Morph the layer's shapes between two keyframes, pairing shapes by order.
    Shape,
    /// Object tween with independent property tracks keyed by ◆ property keyframes.
    Motion,
}

impl TweenKind {
    pub fn is_classic(&self) -> bool {
        *self == Self::Classic
    }
}

/// One independently keyed track of a motion tween.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TweenProperty {
    X,
    Y,
    ScaleX,
    ScaleY,
    Rotation,
    Skew,
    Alpha,
    /// Color transform multipliers and offsets as one track.
    Color,
}

impl TweenProperty {
    pub const ALL: [Self; 8] = [
        Self::X,
        Self::Y,
        Self::ScaleX,
        Self::ScaleY,
        Self::Rotation,
        Self::Skew,
        Self::Alpha,
        Self::Color,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Bounce,
    Elastic,
    CubicBezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    /// Classic Flash acceleration: -100 is quadratic ease-in, +100 ease-out.
    Flash {
        acceleration: f64,
    },
}

/// Display-object compositing blend mode (Flash 8+ authoring set).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Layer,
    Multiply,
    Screen,
    Lighten,
    Darken,
    Difference,
    Add,
    Subtract,
    Invert,
    Alpha,
    Erase,
    Overlay,
    Hardlight,
}

impl BlendMode {
    pub const ALL: [Self; 14] = [
        Self::Normal,
        Self::Layer,
        Self::Multiply,
        Self::Screen,
        Self::Lighten,
        Self::Darken,
        Self::Difference,
        Self::Add,
        Self::Subtract,
        Self::Invert,
        Self::Alpha,
        Self::Erase,
        Self::Overlay,
        Self::Hardlight,
    ];

    pub fn is_normal(&self) -> bool {
        matches!(self, Self::Normal)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Layer => "layer",
            Self::Multiply => "multiply",
            Self::Screen => "screen",
            Self::Lighten => "lighten",
            Self::Darken => "darken",
            Self::Difference => "difference",
            Self::Add => "add",
            Self::Subtract => "subtract",
            Self::Invert => "invert",
            Self::Alpha => "alpha",
            Self::Erase => "erase",
            Self::Overlay => "overlay",
            Self::Hardlight => "hardlight",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Layer => "Layer",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Lighten => "Lighten",
            Self::Darken => "Darken",
            Self::Difference => "Difference",
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Invert => "Invert",
            Self::Alpha => "Alpha",
            Self::Erase => "Erase",
            Self::Overlay => "Overlay",
            Self::Hardlight => "Hard Light",
        }
    }

    /// True when the HTML5 Canvas 2D compositing profile supports this mode natively.
    pub fn has_canvas_compositing(self) -> bool {
        !matches!(
            self,
            Self::Subtract | Self::Invert | Self::Alpha | Self::Erase
        )
    }

    /// Standardized Canvas 2D / runtime compositor operation string for this blend mode.
    pub fn canvas_operation(self) -> &'static str {
        match self {
            Self::Normal | Self::Layer => "source-over",
            Self::Add => "lighter",
            Self::Hardlight => "hard-light",
            Self::Erase => "destination-out",
            Self::Alpha => "destination-in",
            Self::Subtract => "subtract",
            Self::Invert => "invert",
            other => other.as_str(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub id: Id,
    pub name: String,
    pub transform: Transform,
    pub kind: ElementKind,
    #[serde(default)]
    pub scripts: Vec<ObjectScript>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<Accessibility>,
    #[serde(default = "bool_true", skip_serializing_if = "is_true")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cache_as_bitmap: bool,
    #[serde(default, skip_serializing_if = "BlendMode::is_normal")]
    pub blend_mode: BlendMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<crate::FilterSpec>,
    /// True when this element is a raw Merge Drawing shape rather than a self-contained
    /// Object Drawing shape (document version 7).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge: bool,
    /// Optional per-instance behavior override (`MovieClip` | `Graphic` | `Button`) independent
    /// of the referenced Library `Symbol.kind` (format 14). `None` inherits `Symbol.kind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_behavior: Option<SymbolKind>,
}

impl Default for Element {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            transform: Transform::default(),
            kind: ElementKind::Path {
                commands: Vec::new(),
                fill_rule: FillRule::NonZero,
                fill: [0; 4],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            scripts: Vec::new(),
            accessibility: None,
            visible: true,
            cache_as_bitmap: false,
            blend_mode: BlendMode::Normal,
            filters: Vec::new(),
            merge: false,
            instance_behavior: None,
        }
    }
}

impl Element {
    /// Effective symbol behavior for a `SymbolInstance`: returns `self.instance_behavior` when set,
    /// otherwise the referenced `Symbol`'s `kind` (`None` for non-instances or missing symbols).
    pub fn effective_symbol_kind(&self, project: &Project) -> Option<SymbolKind> {
        let ElementKind::Instance { symbol_id, .. } = &self.kind else {
            return None;
        };
        let symbol = project.symbol(symbol_id)?;
        Some(self.instance_behavior.unwrap_or(symbol.kind))
    }

    /// Effective symbol behavior given an already-resolved `Symbol` reference.
    pub fn effective_symbol_kind_for(&self, symbol: &Symbol) -> SymbolKind {
        self.instance_behavior.unwrap_or(symbol.kind)
    }

    pub fn pivot(&self) -> Option<[f64; 2]> {
        self.transform.pivot
    }

    pub fn set_pivot(&mut self, pivot: Option<[f64; 2]>) {
        self.transform.pivot = pivot;
    }

    pub fn rectangle_options(&self) -> RectangleOptions {
        match self.transform.primitive {
            Some(PrimitiveOptions::Rectangle(options)) => options,
            _ => RectangleOptions::default(),
        }
    }

    pub fn set_rectangle_options(&mut self, options: RectangleOptions) {
        self.transform.primitive =
            (!options.is_default()).then_some(PrimitiveOptions::Rectangle(options));
    }

    pub fn oval_options(&self) -> OvalOptions {
        match self.transform.primitive {
            Some(PrimitiveOptions::Oval(options)) => options,
            _ => OvalOptions::default(),
        }
    }

    pub fn set_oval_options(&mut self, options: OvalOptions) {
        self.transform.primitive =
            (!options.is_default()).then_some(PrimitiveOptions::Oval(options));
    }

    pub fn scale9_grid(&self) -> Option<[f64; 4]> {
        match self.transform.primitive {
            Some(PrimitiveOptions::Scale9Grid(grid)) => Some(grid),
            _ => None,
        }
    }

    pub fn set_scale9_grid(&mut self, grid: Option<[f64; 4]>) {
        self.transform.primitive = grid.map(PrimitiveOptions::Scale9Grid);
    }

    pub fn stroke_width_profile(&self) -> StrokeWidthProfile {
        match self.transform.primitive {
            Some(PrimitiveOptions::StrokeProfile(profile)) => profile,
            _ => StrokeWidthProfile::default(),
        }
    }

    pub fn set_stroke_width_profile(&mut self, profile: StrokeWidthProfile) {
        self.transform.primitive =
            (!profile.is_default()).then_some(PrimitiveOptions::StrokeProfile(profile));
    }

    /// True when this element is a `Rectangle`, `Ellipse`, or stroked `Path` with active parametric geometry.
    pub fn has_parametric_options(&self) -> bool {
        match &self.kind {
            ElementKind::Rectangle { .. } => self.rectangle_options().has_rounded_corners(),
            ElementKind::Ellipse { .. } => !self.oval_options().is_default(),
            ElementKind::Path {
                fill, stroke_width, ..
            }
            | ElementKind::PaintedPath {
                fill, stroke_width, ..
            } => {
                *stroke_width > 0.0
                    && *fill == [0, 0, 0, 0]
                    && !self.stroke_width_profile().is_default()
            }
            _ => false,
        }
    }

    /// Local vector contour and fill rule for `Rectangle`, `Ellipse`, `Path` or `PaintedPath`.
    pub fn to_path_commands(&self) -> Option<(Vec<PathCommand>, FillRule)> {
        match &self.kind {
            ElementKind::Rectangle { width, height, .. } => {
                if *width <= 0.0 || *height <= 0.0 {
                    return None;
                }
                Some((
                    crate::geometry::rectangle_path_commands(
                        *width,
                        *height,
                        self.rectangle_options(),
                    ),
                    FillRule::NonZero,
                ))
            }
            ElementKind::Ellipse { width, height, .. } => {
                if *width <= 0.0 || *height <= 0.0 {
                    return None;
                }
                Some((
                    crate::geometry::oval_path_commands(*width, *height, self.oval_options()),
                    FillRule::NonZero,
                ))
            }
            ElementKind::Path {
                commands,
                fill_rule,
                ..
            }
            | ElementKind::PaintedPath {
                commands,
                fill_rule,
                ..
            } => Some((commands.clone(), *fill_rule)),
            _ => None,
        }
    }

    /// Evaluated `ElementKind::Path` when a `Rectangle` or `Ellipse` uses parametric options;
    /// `None` for plain shapes so existing `Rectangle`/`Ellipse` rendering stays unchanged.
    pub fn parametric_path_kind(&self) -> Option<ElementKind> {
        if !self.has_parametric_options() {
            return None;
        }
        let (commands, fill_rule) = self.to_path_commands()?;
        match &self.kind {
            ElementKind::Rectangle {
                fill,
                stroke,
                stroke_width,
                ..
            } => Some(ElementKind::Path {
                commands,
                fill_rule,
                fill: *fill,
                stroke: *stroke,
                stroke_width: *stroke_width,
            }),
            ElementKind::Ellipse {
                fill,
                stroke,
                stroke_width,
                ..
            } => {
                let close_path = self.oval_options().close_path;
                Some(ElementKind::Path {
                    commands,
                    fill_rule,
                    fill: if close_path { *fill } else { [0, 0, 0, 0] },
                    stroke: *stroke,
                    stroke_width: *stroke_width,
                })
            }
            ElementKind::Path {
                stroke,
                stroke_width,
                ..
            } => {
                let profile = self.stroke_width_profile();
                let expanded = crate::geometry::expand_variable_width_stroke(
                    &commands,
                    *stroke_width,
                    &profile,
                );
                if expanded.is_empty() {
                    None
                } else {
                    Some(ElementKind::Path {
                        commands: expanded,
                        fill_rule: FillRule::NonZero,
                        fill: *stroke,
                        stroke: [0, 0, 0, 0],
                        stroke_width: 0.0,
                    })
                }
            }
            ElementKind::PaintedPath {
                stroke,
                stroke_gradient,
                stroke_width,
                ..
            } => {
                let profile = self.stroke_width_profile();
                let expanded = crate::geometry::expand_variable_width_stroke(
                    &commands,
                    *stroke_width,
                    &profile,
                );
                if expanded.is_empty() {
                    None
                } else {
                    Some(ElementKind::PaintedPath {
                        commands: expanded,
                        fill_rule: FillRule::NonZero,
                        fill: *stroke,
                        stroke: [0, 0, 0, 0],
                        fill_gradient: stroke_gradient.clone(),
                        stroke_gradient: None,
                        stroke_width: 0.0,
                    })
                }
            }
            _ => None,
        }
    }
}

/// Authored semantics are attached to a placement, including symbol instances.
/// Hosts derive current visibility and lifetime from the shared runtime.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accessibility {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub role: AccessibleRole,
    #[serde(default)]
    pub tab_order: u32,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessibleRole {
    Button,
    Image,
}

/// Parametric options for a `Rectangle` primitive: corner radii `[top_left, top_right,
/// bottom_left, bottom_right]` matching the NF2 `↖`, `↗`, `↙`, `↘` fields, plus corner linking.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RectangleOptions {
    #[serde(default, skip_serializing_if = "is_zero_corners")]
    pub corner_radii: [f64; 4],
    #[serde(default = "bool_true", skip_serializing_if = "is_true")]
    pub corners_locked: bool,
}

impl Default for RectangleOptions {
    fn default() -> Self {
        Self {
            corner_radii: [0.0; 4],
            corners_locked: true,
        }
    }
}

impl RectangleOptions {
    pub fn is_default(&self) -> bool {
        self.corner_radii == [0.0; 4] && self.corners_locked
    }
    pub fn has_rounded_corners(&self) -> bool {
        self.corner_radii.iter().any(|r| *r > 0.0)
    }
}

/// Parametric options for an `Ellipse` (Oval) primitive.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OvalOptions {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start_angle: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub end_angle: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub inner_radius: f64,
    #[serde(default = "bool_true", skip_serializing_if = "is_true")]
    pub close_path: bool,
}

impl Default for OvalOptions {
    fn default() -> Self {
        Self {
            start_angle: 0.0,
            end_angle: 0.0,
            inner_radius: 0.0,
            close_path: true,
        }
    }
}

impl OvalOptions {
    pub fn is_default(&self) -> bool {
        self.start_angle == 0.0
            && self.end_angle == 0.0
            && self.inner_radius == 0.0
            && self.close_path
    }
    pub fn is_partial_sweep(&self) -> bool {
        let sweep = (self.end_angle - self.start_angle).rem_euclid(360.0);
        sweep > 1e-6 && (360.0 - sweep) > 1e-6
    }
}

/// Preset variable-width stroke profiles (Flash CS5.5+ / Animate width profiles).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeProfilePreset {
    #[default]
    Uniform,
    TaperBoth,
    TaperStart,
    TaperEnd,
    Wave,
    Bell,
    Custom,
}

impl StrokeProfilePreset {
    pub const ALL: [Self; 7] = [
        Self::Uniform,
        Self::TaperBoth,
        Self::TaperStart,
        Self::TaperEnd,
        Self::Wave,
        Self::Bell,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Uniform => "Uniform",
            Self::TaperBoth => "Width Profile 1 (Taper Both)",
            Self::TaperStart => "Width Profile 2 (Taper Start)",
            Self::TaperEnd => "Width Profile 3 (Taper End)",
            Self::Wave => "Width Profile 4 (Wave)",
            Self::Bell => "Width Profile 5 (Bell)",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StrokeWidthStop {
    pub offset: f64,
    pub scale: f64,
}

/// Variable-width stroke profile with up to 8 control stops in `[0.0..=1.0]` along the stroke.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeWidthProfile {
    #[serde(default)]
    pub preset: StrokeProfilePreset,
    #[serde(default)]
    pub stop_count: u8,
    #[serde(default)]
    pub stops: [StrokeWidthStop; 8],
}

impl Default for StrokeWidthProfile {
    fn default() -> Self {
        Self {
            preset: StrokeProfilePreset::Uniform,
            stop_count: 0,
            stops: [StrokeWidthStop::default(); 8],
        }
    }
}

impl StrokeWidthProfile {
    pub fn from_preset(preset: StrokeProfilePreset) -> Self {
        Self {
            preset,
            stop_count: 0,
            stops: [StrokeWidthStop::default(); 8],
        }
    }

    pub fn from_stops(stops: &[(f64, f64)]) -> Self {
        let mut arr = [StrokeWidthStop::default(); 8];
        let count = stops.len().min(8);
        for (i, &(offset, scale)) in stops.iter().take(count).enumerate() {
            arr[i] = StrokeWidthStop {
                offset: offset.clamp(0.0, 1.0),
                scale: scale.clamp(0.0, 10.0),
            };
        }
        Self {
            preset: StrokeProfilePreset::Custom,
            stop_count: count as u8,
            stops: arr,
        }
    }

    pub fn is_default(&self) -> bool {
        self.preset == StrokeProfilePreset::Uniform && self.stop_count == 0
    }

    /// Evaluate the width multiplier at normalized arc-length parameter `t` in `[0.0..=1.0]`.
    pub fn sample_scale(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        if self.stop_count > 0 {
            let count = (self.stop_count as usize).min(8);
            let slice = &self.stops[..count];
            if t <= slice[0].offset {
                return slice[0].scale;
            }
            for pair in slice.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if t <= b.offset {
                    let span = b.offset - a.offset;
                    if span <= 1e-9 {
                        return b.scale;
                    }
                    let u = (t - a.offset) / span;
                    return a.scale + (b.scale - a.scale) * u;
                }
            }
            return slice[count - 1].scale;
        }
        match self.preset {
            StrokeProfilePreset::Uniform | StrokeProfilePreset::Custom => 1.0,
            StrokeProfilePreset::TaperBoth => (4.0 * t * (1.0 - t)).max(0.08),
            StrokeProfilePreset::TaperStart => t.max(0.08),
            StrokeProfilePreset::TaperEnd => (1.0 - t).max(0.08),
            StrokeProfilePreset::Wave => 0.6 + 0.4 * (t * std::f64::consts::TAU * 2.0).sin().abs(),
            StrokeProfilePreset::Bell => {
                let d = (t - 0.5) * 2.0;
                (1.0 - d * d).max(0.15)
            }
        }
    }
}

/// Format-7/9 parametric shape and placement options attached to `Transform::primitive`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrimitiveOptions {
    Rectangle(RectangleOptions),
    Oval(OvalOptions),
    Scale9Grid([f64; 4]),
    StrokeProfile(StrokeWidthProfile),
}

impl PrimitiveOptions {
    pub fn is_default(&self) -> bool {
        match self {
            Self::Rectangle(r) => r.is_default(),
            Self::Oval(o) => o.is_default(),
            Self::Scale9Grid(g) => *g == [0.0; 4],
            Self::StrokeProfile(p) => p.is_default(),
        }
    }
}

fn is_zero_corners(corners: &[f64; 4]) -> bool {
    *corners == [0.0; 4]
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub rotation: f64,
    pub alpha: f64,
    /// Angle of the y axis relative to the x-axis rotation, in degrees.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skew: f64,
    #[serde(default, skip_serializing_if = "crate::ColorTransform::is_identity")]
    pub color_transform: crate::ColorTransform,
    /// Custom authoring transformation point in the element's local space (format 7).
    /// `None` uses the element's local geometric center.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<[f64; 2]>,
    /// Parametric options for `Rectangle` and `Ellipse` primitives (format 7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primitive: Option<PrimitiveOptions>,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.,
            y: 0.,
            scale_x: 1.,
            scale_y: 1.,
            rotation: 0.,
            alpha: 1.,
            skew: 0.,
            color_transform: crate::ColorTransform::default(),
            pivot: None,
            primitive: None,
        }
    }
}

impl Transform {
    /// Preserve both matrix axis angles, including reflection and shear.
    pub fn from_matrix(matrix: [f64; 6]) -> Option<Self> {
        if matrix
            .iter()
            .enumerate()
            .any(|(i, v)| !v.is_finite() || v.abs() > if i < 4 { 1e4 } else { 1e9 })
        {
            return None;
        }
        let [a, b, c, d, x, y] = matrix;
        let rotation = b.atan2(a);
        Some(Self {
            x,
            y,
            scale_x: a.hypot(b),
            scale_y: c.hypot(d),
            rotation: rotation.to_degrees(),
            skew: ((-c).atan2(d) - rotation).to_degrees(),
            ..Self::default()
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ElementKind {
    /// Authored video viewport. Decoder/NetStream state belongs to the browser
    /// backend and is never embedded in the authoring document.
    Video { width: f64, height: f64 },
    Bitmap {
        resource_id: Id,
        width: u32,
        height: u32,
        #[serde(default)]
        smoothing: bool,
    },
    Rectangle {
        width: f64,
        height: f64,
        fill: Color,
        stroke: Color,
        stroke_width: f64,
    },
    Ellipse {
        width: f64,
        height: f64,
        fill: Color,
        stroke: Color,
        stroke_width: f64,
    },
    /// Compound vector geometry. Initial stroke semantics are round caps/joins.
    Path {
        commands: Vec<PathCommand>,
        #[serde(default)]
        fill_rule: FillRule,
        fill: Color,
        stroke: Color,
        stroke_width: f64,
    },
    /// Authored path paints share the runtime gradient representation.
    #[serde(rename = "gradient_path")]
    PaintedPath {
        commands: Vec<PathCommand>,
        #[serde(default)]
        fill_rule: FillRule,
        fill: Color,
        stroke: Color,
        fill_gradient: Option<crate::GradientPaint>,
        stroke_gradient: Option<crate::GradientPaint>,
        stroke_width: f64,
    },
    TextBox {
        text: String,
        width: f64,
        height: f64,
        format: crate::TextFormat,
        #[serde(default)]
        word_wrap: bool,
        #[serde(default)]
        multiline: bool,
    },
    Text {
        text: String,
        font_family: String,
        font_size: f64,
        color: Color,
    },
    Instance {
        symbol_id: Id,
        playback: InstancePlayback,
    },
}

impl ElementKind {
    pub fn is_text(&self) -> bool {
        matches!(self, Self::Text { .. } | Self::TextBox { .. })
    }

    pub fn text_utf16_len(&self) -> Option<usize> {
        crate::TextFieldState::from_kind(self).map(|s| s.utf16_len())
    }

    pub fn format_at_utf16(&self, offset_utf16: usize) -> Option<crate::TextFormat> {
        crate::TextFieldState::from_kind(self).map(|s| s.format_at_utf16_offset(offset_utf16))
    }

    pub fn format_at_utf16_caret(&self, caret_utf16: usize) -> Option<crate::TextFormat> {
        crate::TextFieldState::from_kind(self).map(|s| s.format_at_utf16_caret(caret_utf16))
    }

    pub fn format_for_utf16_selection(
        &self,
        start_utf16: usize,
        end_utf16: usize,
    ) -> Option<crate::TextFormat> {
        crate::TextFieldState::from_kind(self)
            .map(|s| s.format_for_utf16_selection(start_utf16, end_utf16))
    }

    pub fn apply_format_to_utf16_range(
        &mut self,
        start_utf16: usize,
        end_utf16: usize,
        patch: &crate::TextFormatPatch,
    ) -> Result<(), crate::TextError> {
        let mut state = crate::TextFieldState::from_kind(self)
            .ok_or_else(|| crate::TextError("Element is not a text field".into()))?;
        state.apply_format_to_utf16_range(start_utf16, end_utf16, patch)?;
        state.write_to_kind(self);
        Ok(())
    }

    pub fn replace_utf16_range(
        &mut self,
        start_utf16: usize,
        end_utf16: usize,
        inserted: &str,
        typing_style: Option<&crate::TextFormat>,
    ) -> Result<usize, crate::TextError> {
        let mut state = crate::TextFieldState::from_kind(self)
            .ok_or_else(|| crate::TextError("Element is not a text field".into()))?;
        let new_caret =
            state.replace_utf16_range(start_utf16, end_utf16, inserted, typing_style)?;
        state.write_to_kind(self);
        Ok(new_caret)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstancePlayback {
    Independent,
    Loop,
    /// Parent-synchronized graphic playback starting at a zero-based frame.
    LoopFrom(u32),
    PlayOnce,
    PlayOnceFrom(u32),
    SingleFrame(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptLanguage {
    JavaScript,
    TypeScript,
    ActionScript1,
    ActionScript2,
    ActionScript3,
}

impl ScriptLanguage {
    /// Canonical `R-102` dropdown and tie-break order.
    pub const PROJECT_ORDER: [Self; 5] = [
        Self::ActionScript3,
        Self::ActionScript2,
        Self::ActionScript1,
        Self::TypeScript,
        Self::JavaScript,
    ];

    /// Plain `R-102` display label without any suffix.
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::ActionScript3 => "ActionScript 3.0",
            Self::ActionScript2 => "ActionScript 2.0",
            Self::ActionScript1 => "ActionScript 1.0",
            Self::TypeScript => "TypeScript",
            Self::JavaScript => "JavaScript",
        }
    }

    /// VM-compatible companion language (`AS2 ↔ AS1`, `TS ↔ JS`, `AS3 -> None`) per `R-102`.
    pub const fn compatible_language(self) -> Option<Self> {
        match self {
            Self::ActionScript2 => Some(Self::ActionScript1),
            Self::ActionScript1 => Some(Self::ActionScript2),
            Self::TypeScript => Some(Self::JavaScript),
            Self::JavaScript => Some(Self::TypeScript),
            Self::ActionScript3 => None,
        }
    }

    pub const fn is_actionscript(self) -> bool {
        matches!(
            self,
            Self::ActionScript1 | Self::ActionScript2 | Self::ActionScript3
        )
    }

    pub const fn short_slug(self) -> &'static str {
        match self {
            Self::ActionScript3 => "as3",
            Self::ActionScript2 => "as2",
            Self::ActionScript1 => "as1",
            Self::TypeScript => "ts",
            Self::JavaScript => "js",
        }
    }
}

/// Compile/publish disposition of an individual script under a project's `R-102` policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScriptDisposition {
    CompiledPrimary,
    CompiledCompatibleWithWarning,
    SkippedForeign,
}

impl ScriptDisposition {
    pub const fn is_compiled(self) -> bool {
        matches!(
            self,
            Self::CompiledPrimary | Self::CompiledCompatibleWithWarning
        )
    }
}

/// Aggregate count of scripts in a document whose language differs from the project language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignScriptCounts {
    pub compiled_with_warning: usize,
    pub skipped: usize,
    pub compatible_language: Option<ScriptLanguage>,
}

impl ForeignScriptCounts {
    pub const fn total(&self) -> usize {
        self.compiled_with_warning + self.skipped
    }

    /// Exact `R-102` item 3 `InlineMessage` text and whether its severity is `Warning` (`true`)
    /// rather than `Info` (`false`). Returns `None` when no scripts are in other languages.
    pub fn count_message(&self) -> Option<(bool, String)> {
        let c = self.compiled_with_warning;
        let s = self.skipped;
        if c == 0 && s == 0 {
            return None;
        }
        if c > 0 && s > 0 {
            let total = c + s;
            let head = if total == 1 {
                "1 script is in another language and stays in the document".to_owned()
            } else {
                format!("{total} scripts are in other languages and stay in the document")
            };
            let compiled_part = if c == 1 {
                "1 compiles with a warning".to_owned()
            } else {
                format!("{c} compile with a warning")
            };
            let skipped_part = if s == 1 {
                "1 is skipped when publishing".to_owned()
            } else {
                format!("{s} are skipped when publishing")
            };
            return Some((true, format!("{head}: {compiled_part}, {skipped_part}.")));
        }
        if s > 0 {
            let msg = if s == 1 {
                "1 script is in another language and stays in the document. It is skipped when publishing."
                    .to_owned()
            } else {
                format!(
                    "{s} scripts are in other languages and stay in the document. They are skipped when publishing."
                )
            };
            return Some((true, msg));
        }
        let compat_name = self
            .compatible_language
            .map_or("compatible languages", ScriptLanguage::display_label);
        let msg = if c == 1 {
            format!("1 script is in {compat_name} and compiles with a warning.")
        } else {
            format!("{c} scripts are in {compat_name} and compile with a warning.")
        };
        Some((false, msg))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Script {
    pub language: ScriptLanguage,
    pub source: String,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            language: ScriptLanguage::JavaScript,
            source: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameScript {
    /// Authoring layer whose ordinary keyframe owns this Actions marker. Runtime execution stays
    /// timeline-wide. `None` is the legacy representation and uses deterministic row inference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Id>,
    pub frame: u32,
    pub script: Script,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectEvent {
    Load,
    Click,
    EnterFrame,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObjectScript {
    pub event: ObjectEvent,
    pub script: Script,
}

/// Shared Library linkage metadata for a symbol (`T-128`, `editor-symbols :: shared-libraries`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLibraryLinkage {
    #[serde(default)]
    pub symbol_id: Id,
    pub url: String,
    #[serde(default)]
    pub export_for_runtime: bool,
    #[serde(default)]
    pub import_for_runtime: bool,
    #[serde(default = "bool_true")]
    pub always_update: bool,
}
