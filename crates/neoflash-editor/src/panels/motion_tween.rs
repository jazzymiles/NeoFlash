//! Properties — Motion tween (NF2 `Panel / Properties — Motion tween`, PR-10 / PP-03; reference
//! `motion-panels.png`) and the motion-span edits it shares with the Motion editor.
//!
//! Values of a motion tween live in its keys: the span start key holds the ease and Orient to path;
//! rotation turns are the difference between the start rotation and the last Rotation ◆ key; the path
//! box is the bounds of the X / Y keys. Edits go through one Undo step (or one per field drag).
use super::ease::TweenSpan;
use crate::app::Editor;
use crate::paint_controls::two_column_row;
use crate::workspace::PanelId;
use eframe::egui::{self, Ui};
use neoflash_core::*;
use neoflash_ui::components as c;

/// Value of a motion property in the units the panels show: px, degrees, or percent for scale,
/// alpha and brightness/tint colour offset.
pub(crate) fn to_display(property: TweenProperty, value: f64) -> f64 {
    match property {
        TweenProperty::ScaleX
        | TweenProperty::ScaleY
        | TweenProperty::Alpha
        | TweenProperty::Color => value * 100.,
        _ => value,
    }
}

/// Inverse of [`to_display`], clamped to the document's valid transform range.
pub(crate) fn from_display(property: TweenProperty, value: f64) -> f64 {
    match property {
        TweenProperty::ScaleX | TweenProperty::ScaleY => (value / 100.).clamp(-1e4, 1e4),
        TweenProperty::Alpha => (value / 100.).clamp(0., 1.),
        TweenProperty::Color => (value / 100.).clamp(-1., 1.),
        TweenProperty::Rotation | TweenProperty::Skew => value.clamp(-1e9, 1e9),
        _ => value.clamp(-1e12, 1e12),
    }
}

fn color_brightness(ct: ColorTransform) -> f64 {
    let avg_off = (ct.offsets[0] + ct.offsets[1] + ct.offsets[2]) / (3.0 * 255.0);
    if avg_off.abs() > 1e-6 {
        avg_off.clamp(-1.0, 1.0)
    } else {
        let avg_mul = (ct.multipliers[0] + ct.multipliers[1] + ct.multipliers[2]) / 3.0;
        (avg_mul - 1.0).clamp(-1.0, 1.0)
    }
}

fn color_transform_from_brightness(
    brightness: f64,
    alpha_mul: f64,
    alpha_off: f64,
) -> ColorTransform {
    let b = brightness.clamp(-1.0, 1.0);
    if b >= 0.0 {
        let m = 1.0 - b;
        let o = 255.0 * b;
        ColorTransform {
            multipliers: [m, m, m, alpha_mul],
            offsets: [o, o, o, alpha_off],
        }
    } else {
        let m = 1.0 + b;
        ColorTransform {
            multipliers: [m, m, m, alpha_mul],
            offsets: [0.0, 0.0, 0.0, alpha_off],
        }
    }
}

fn transform_property_value(transform: &Transform, property: TweenProperty) -> f64 {
    match property {
        TweenProperty::Color => color_brightness(transform.color_transform),
        _ => property_value(transform, property),
    }
}

fn set_value(transform: &mut Transform, property: TweenProperty, value: f64) {
    match property {
        TweenProperty::X => transform.x = value,
        TweenProperty::Y => transform.y = value,
        TweenProperty::ScaleX => transform.scale_x = value,
        TweenProperty::ScaleY => transform.scale_y = value,
        TweenProperty::Rotation => transform.rotation = value,
        TweenProperty::Skew => transform.skew = value,
        TweenProperty::Alpha => transform.alpha = value,
        TweenProperty::Color => {
            transform.color_transform = color_transform_from_brightness(
                value,
                transform.color_transform.multipliers[3],
                transform.color_transform.offsets[3],
            );
        }
    }
}

/// Ease field value (−100 in … +100 out, Flash acceleration) and its unit; curves without an
/// acceleration equivalent show 0 "(custom)".
fn ease_amount(easing: Easing) -> (f64, &'static str) {
    let value = match easing {
        Easing::Linear => Some(0.),
        Easing::EaseIn => Some(-100.),
        Easing::EaseOut => Some(100.),
        Easing::Flash { acceleration } => Some(acceleration),
        Easing::EaseInOut | Easing::Bounce | Easing::Elastic | Easing::CubicBezier { .. } => None,
    };
    match value {
        Some(v) if v < 0. => (v, "(in)"),
        Some(v) if v > 0. => (v, "(out)"),
        Some(v) => (v, ""),
        None => (0., "(custom)"),
    }
}

/// Remove one object's property entry while preserving every other object's entry on the same
/// physical keyframe. The legacy union remains populated for structural span discovery.
fn remove_object_motion_property(
    key: &mut Keyframe,
    element_id: &str,
    property: TweenProperty,
) -> bool {
    key.materialize_motion_keys();
    let empty = {
        let keys = key.motion_keys.as_mut().expect("materialized motion keys");
        if let Some(object_key) = keys.iter_mut().find(|entry| entry.element_id == element_id) {
            object_key
                .properties
                .retain(|candidate| *candidate != property);
        }
        keys.retain(|entry| !entry.properties.is_empty());
        keys.is_empty()
    };
    key.sync_motion_key_union();
    if empty {
        key.keyed_properties = None;
        key.motion_keys = None;
        key.roving = false;
    }
    empty
}

/// A now-empty generated ◆ may be dropped, but an authored label, sound, accessibility payload,
/// appearance override, element script, distinct non-tweened element, or any future non-motion
/// field keeps the physical keyframe intact (`ED-33`).
fn removable_empty_motion_key(key: &Keyframe, tweened_element_id: Option<&str>) -> bool {
    if key
        .elements
        .iter()
        .any(|el| !el.scripts.is_empty() || tweened_element_id.is_some_and(|id| el.id != id))
    {
        return false;
    }
    let mut payload = key.clone();
    payload.frame = 0;
    payload.elements.clear();
    payload.tween = None;
    payload.tween_kind = TweenKind::Classic;
    payload.keyed_properties = None;
    payload.orient_to_path = false;
    payload.property_eases.clear();
    payload.motion_path = None;
    payload.motion_tracks.clear();
    payload.motion_keys = None;
    payload.sync_symbols = false;
    payload.snap_to_guide = false;
    payload.classic_rotate_turns = 0;
    payload.classic_rotate_dir = ClassicRotateDirection::Auto;
    payload.tween_scale = true;
    payload.roving = false;
    payload == Keyframe::default()
}

impl Editor {
    /// Motion tween span under the playhead on the current layer.
    pub(crate) fn motion_tween_span(&self) -> Option<TweenSpan> {
        self.tween_span()
            .filter(|span| span.kind == TweenKind::Motion && span.motion_element.is_some())
    }

    fn span_layer(&self, span: &TweenSpan) -> Option<&Layer> {
        self.symbol()
            .timeline
            .layers
            .iter()
            .find(|l| l.id == span.layer_id)
    }

    fn span_key_mut(&mut self, span: &TweenSpan, frame: u32) -> Option<&mut Keyframe> {
        self.symbol_mut()
            .timeline
            .layers
            .iter_mut()
            .find(|l| l.id == span.layer_id)?
            .keyframes
            .iter_mut()
            .find(|k| k.frame == frame)
    }

    /// Frames keying `property` in the span: the start key, then the ◆ keys that key it.
    pub(crate) fn motion_key_frames(&self, span: &TweenSpan, property: TweenProperty) -> Vec<u32> {
        let Some(element_id) = span.motion_element.as_deref() else {
            return vec![];
        };
        let Some(layer) = self.span_layer(span) else {
            return vec![];
        };
        let mut frames: Vec<u32> = layer
            .keyframes
            .iter()
            .filter(|k| {
                k.frame == span.start
                    || (k.frame > span.start
                        && k.frame < span.end
                        && k.motion_key_properties_for(element_id).contains(&property))
            })
            .map(|k| k.frame)
            .collect();
        frames.sort_unstable();
        frames
    }

    /// Value of `property` (display units) of the tweened object at `frame`.
    pub(crate) fn motion_value(
        &self,
        span: &TweenSpan,
        property: TweenProperty,
        frame: u32,
    ) -> Option<f64> {
        let element_id = span.motion_element.as_deref()?;
        let layer = self.span_layer(span)?;
        sample_layer_in_at_fps(
            &self.symbol().timeline,
            layer,
            frame,
            f64::from(self.project.fps),
        )
        .iter()
        .find(|element| element.id == element_id)
        .map(|e| to_display(property, transform_property_value(&e.transform, property)))
    }

    /// Stored value of `property` (display units) on the key at `frame`.
    pub(crate) fn motion_key_value(
        &self,
        span: &TweenSpan,
        property: TweenProperty,
        frame: u32,
    ) -> Option<f64> {
        let element_id = span.motion_element.as_deref()?;
        let key = self
            .span_layer(span)?
            .keyframes
            .iter()
            .find(|k| k.frame == frame)?;
        key.elements
            .iter()
            .find(|element| element.id == element_id)
            .map(|e| to_display(property, transform_property_value(&e.transform, property)))
    }

    /// Run a motion edit as one Undo step, or — with `control` — inside the property-edit session
    /// of that control, so a field or curve drag is one Undo step.
    pub(crate) fn motion_edit(&mut self, control: Option<egui::Id>, f: impl FnOnce(&mut Self)) {
        match control {
            Some(control) => {
                self.begin_property_edit(egui::Id::new("motion-tween-edit"), control);
                f(self);
            }
            None => self.transact(f),
        }
    }

    /// Set `property` of the tweened object at `frame` (display units). Inside the span this keys the
    /// property on a ◆ key (created when the frame has none); the start frame edits the start key.
    pub(crate) fn set_motion_value(
        &mut self,
        span: &TweenSpan,
        property: TweenProperty,
        frame: u32,
        value: f64,
        control: Option<egui::Id>,
    ) {
        if frame < span.start || frame >= span.end || !self.layer_editable() {
            return;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return;
        };
        let value = from_display(property, value);
        let span = span.clone();
        self.motion_edit(control, |s| {
            if frame != span.start {
                s.ensure_key_at(&span.layer_id, frame, false);
            }
            if let Some(key) = s.span_key_mut(&span, frame) {
                if let Some(element) = key.elements.iter_mut().find(|e| e.id == element_id) {
                    set_value(&mut element.transform, property, value);
                }
                if frame != span.start {
                    let object_key = key.ensure_motion_property_key(&element_id);
                    if !object_key.properties.contains(&property) {
                        object_key.properties.push(property);
                    }
                    key.sync_motion_key_union();
                }
            }
            s.project.upgrade_format_for_features();
        });
    }

    /// Add the ◆ key of `property` at the playhead, or remove it when it exists (a ◆ key that keys
    /// nothing else is removed). The span's first frame always keys every property. One Undo step.
    pub(crate) fn toggle_motion_key(&mut self, span: &TweenSpan, property: TweenProperty) {
        let frame = self.frame;
        if frame == span.start {
            self.message("The first frame of a motion tween keys every property.");
            return;
        }
        if frame < span.start || frame >= span.end || !self.layer_editable() {
            return;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return;
        };
        let keyed = self.motion_key_frames(span, property).contains(&frame);
        let span = span.clone();
        self.finish_edits();
        self.transact(|s| {
            if keyed {
                let remove = s.span_key_mut(&span, frame).is_some_and(|key| {
                    remove_object_motion_property(key, &element_id, property)
                        && removable_empty_motion_key(key, Some(element_id.as_str()))
                });
                if remove
                    && let Some(layer) = s
                        .symbol_mut()
                        .timeline
                        .layers
                        .iter_mut()
                        .find(|l| l.id == span.layer_id)
                {
                    layer.keyframes.retain(|k| k.frame != frame);
                }
            } else {
                s.ensure_key_at(&span.layer_id, frame, false);
                if let Some(key) = s.span_key_mut(&span, frame) {
                    let object_key = key.ensure_motion_property_key(&element_id);
                    if !object_key.properties.contains(&property) {
                        object_key.properties.push(property);
                    }
                    key.sync_motion_key_union();
                }
            }
            s.project.upgrade_format_for_features();
        });
    }

    /// Rotation turns of the span: whole turns between the start rotation and the last Rotation
    /// ◆ key, and whether they run clockwise.
    pub(crate) fn motion_rotation(&self, span: &TweenSpan) -> (u32, bool) {
        let frames = self.motion_key_frames(span, TweenProperty::Rotation);
        let start = self.motion_key_value(span, TweenProperty::Rotation, span.start);
        let end = frames
            .last()
            .filter(|f| **f != span.start)
            .and_then(|f| self.motion_key_value(span, TweenProperty::Rotation, *f));
        match (start, end) {
            (Some(start), Some(end)) => {
                let delta = end - start;
                ((delta.abs() / 360. + 1e-9).floor() as u32, delta >= 0.)
            }
            _ => (0, true),
        }
    }

    /// Set the rotation turns and direction: the last Rotation ◆ key (created on the span's last
    /// frame when there is none) becomes start ± (360 × turns + the remaining angle).
    pub(crate) fn set_motion_rotation(
        &mut self,
        span: &TweenSpan,
        turns: u32,
        clockwise: bool,
        control: Option<egui::Id>,
    ) {
        let Some(start) = self.motion_key_value(span, TweenProperty::Rotation, span.start) else {
            return;
        };
        let frames = self.motion_key_frames(span, TweenProperty::Rotation);
        let target = frames
            .last()
            .copied()
            .filter(|f| *f != span.start)
            .unwrap_or(span.end - 1);
        if target <= span.start {
            self.message("Extend the motion tween to more than one frame to rotate it.");
            return;
        }
        let end = self
            .motion_key_value(span, TweenProperty::Rotation, target)
            .filter(|_| frames.contains(&target))
            .unwrap_or(start);
        let (old_turns, _) = self.motion_rotation(span);
        let rest = ((end - start).abs() - 360. * old_turns as f64).max(0.);
        let sign = if clockwise { 1. } else { -1. };
        let value = start + sign * (360. * turns as f64 + rest);
        self.set_motion_value(span, TweenProperty::Rotation, target, value, control);
    }

    /// Set or clear (`None` = inherit span ease) the per-property ease override of `property` on
    /// the motion tween's start keyframe. One Undo step.
    pub(crate) fn set_motion_property_ease(
        &mut self,
        span: &TweenSpan,
        property: TweenProperty,
        easing: Option<Easing>,
    ) -> bool {
        if span.kind != TweenKind::Motion || !self.layer_editable() {
            return false;
        }
        if span.motion_element.is_none() {
            return false;
        }
        let mut next = span.property_eases.clone();
        match easing {
            Some(ease) => {
                if let Some((_, existing)) = next.iter_mut().find(|(p, _)| *p == property) {
                    *existing = ease;
                } else {
                    next.push((property, ease));
                }
            }
            None => next.retain(|(p, _)| *p != property),
        }
        self.set_tween_eases(span, span.easing, next)
    }

    /// Move a ◆ property key of `property` from `from_frame` to `to_frame` within the motion span's
    /// interior `(span.start + 1)..=(span.end - 1)`. The start key at `span.start` is never moved.
    /// Returns the resulting frame when `from_frame` was a valid ◆ key for `property`.
    pub(crate) fn move_motion_key(
        &mut self,
        span: &TweenSpan,
        property: TweenProperty,
        from_frame: u32,
        to_frame: u32,
        control: Option<egui::Id>,
    ) -> Option<u32> {
        if span.kind != TweenKind::Motion
            || !self.layer_editable()
            || from_frame <= span.start
            || from_frame >= span.end
            || span.end <= span.start + 1
        {
            return None;
        }
        let element_id = span.motion_element.clone()?;
        let to_frame = to_frame.clamp(span.start + 1, span.end - 1);
        let source_element = {
            let layer = self.span_layer(span)?;
            let key = layer.keyframes.iter().find(|k| k.frame == from_frame)?;
            if !key
                .motion_key_properties_for(&element_id)
                .contains(&property)
            {
                return None;
            }
            key.elements
                .iter()
                .find(|element| element.id == element_id)?
                .clone()
        };
        if to_frame == from_frame {
            return Some(from_frame);
        }
        let span = span.clone();
        self.motion_edit(control, |s| {
            s.ensure_key_at(&span.layer_id, to_frame, false);
            if let Some(target_key) = s.span_key_mut(&span, to_frame) {
                if let Some(element) = target_key
                    .elements
                    .iter_mut()
                    .find(|element| element.id == element_id)
                {
                    match property {
                        TweenProperty::Color => {
                            element.transform.color_transform =
                                source_element.transform.color_transform;
                        }
                        _ => set_value(
                            &mut element.transform,
                            property,
                            property_value(&source_element.transform, property),
                        ),
                    }
                }
                let object_key = target_key.ensure_motion_property_key(&element_id);
                if !object_key.properties.contains(&property) {
                    object_key.properties.push(property);
                }
                target_key.sync_motion_key_union();
            }
            let remove_source = s.span_key_mut(&span, from_frame).is_some_and(|key| {
                remove_object_motion_property(key, &element_id, property)
                    && removable_empty_motion_key(key, Some(element_id.as_str()))
            });
            if remove_source
                && let Some(layer) = s
                    .symbol_mut()
                    .timeline
                    .layers
                    .iter_mut()
                    .find(|l| l.id == span.layer_id)
            {
                layer.keyframes.retain(|k| k.frame != from_frame);
            }
            s.project.upgrade_format_for_features();
        });
        Some(to_frame)
    }

    /// Toggle `Sync graphic symbols` on the motion span's start key; when enabled, immediately
    /// synchronizes graphic symbol instances across the span in the same Undo step.
    pub(crate) fn set_motion_sync_symbols(&mut self, span: &TweenSpan, on: bool) {
        if !self.layer_editable() {
            return;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return;
        };
        let span = span.clone();
        self.finish_edits();
        self.transact_named("Sync graphic symbols", |s| {
            if let Some(key) = s.span_key_mut(&span, span.start) {
                key.ensure_motion_track(&element_id).sync_symbols = Some(on);
            }
            if on {
                let snapshot = s.project.clone();
                if let Some(layer) = s
                    .symbol_mut()
                    .timeline
                    .layers
                    .iter_mut()
                    .find(|l| l.id == span.layer_id)
                {
                    neoflash_core::sync_layer_symbol(
                        &snapshot,
                        layer,
                        span.start,
                        span.end,
                        &element_id,
                    );
                }
            }
            s.project.upgrade_format_for_features();
        });
    }

    /// Toggle `Snap to motion guide` on the motion span's start key; when enabled on a guided
    /// layer, snaps the span's X/Y key poses onto the guide stroke in the same Undo step.
    pub(crate) fn set_motion_snap_to_guide(&mut self, span: &TweenSpan, on: bool) {
        if !self.layer_editable() {
            return;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return;
        };
        let span = span.clone();
        self.finish_edits();
        self.transact_named("Snap to motion guide", |s| {
            let guide_path = on
                .then(|| {
                    let timeline = &s.symbol().timeline;
                    let layer = timeline.layers.iter().find(|l| l.id == span.layer_id)?;
                    let guide_id = layer.properties.motion_guide.as_deref()?;
                    let guide = timeline
                        .layers
                        .iter()
                        .find(|l| l.id == guide_id && l.properties.role == LayerRole::Guide)?;
                    guide_polyline(guide, span.start)
                })
                .flatten();
            if let Some(layer) = s
                .symbol_mut()
                .timeline
                .layers
                .iter_mut()
                .find(|l| l.id == span.layer_id)
            {
                for key in &mut layer.keyframes {
                    if key.frame == span.start {
                        key.ensure_motion_track(&element_id).snap_to_guide = Some(on);
                    }
                    let keys_xy = key.frame == span.start
                        || (key.frame > span.start && key.frame < span.end && {
                            let kp = key.motion_key_properties_for(&element_id);
                            kp.contains(&TweenProperty::X) || kp.contains(&TweenProperty::Y)
                        });
                    if keys_xy && let Some(path) = &guide_path {
                        if let Some(element) = key
                            .elements
                            .iter_mut()
                            .find(|element| element.id == element_id)
                        {
                            let snapped = path
                                .point_at(path.nearest([element.transform.x, element.transform.y]));
                            element.transform.x = snapped[0];
                            element.transform.y = snapped[1];
                        }
                        if key.frame != span.start {
                            let kp = key.ensure_motion_property_key(&element_id);
                            for prop in [TweenProperty::X, TweenProperty::Y] {
                                if !kp.properties.contains(&prop) {
                                    kp.properties.push(prop);
                                }
                            }
                            key.sync_motion_key_union();
                        }
                    }
                }
            }
            s.project.upgrade_format_for_features();
        });
    }

    /// Orient to path of the span (stored on its start key). One Undo step.
    pub(crate) fn set_orient_to_path(&mut self, span: &TweenSpan, on: bool) {
        if !self.layer_editable() {
            return;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return;
        };
        let span = span.clone();
        self.finish_edits();
        self.transact(|s| {
            if let Some(key) = s.span_key_mut(&span, span.start) {
                key.ensure_motion_track(&element_id).orient_to_path = Some(on);
            }
            s.project.upgrade_format_for_features();
        });
    }

    /// Ensure `property` has an active ◆ key track in `span` (at the playhead when inside the span,
    /// or at `span.end - 1` when on `span.start` of a multi-frame span). One Undo step.
    pub(crate) fn ensure_motion_property_track(
        &mut self,
        span: &TweenSpan,
        property: TweenProperty,
    ) -> bool {
        if span.kind != TweenKind::Motion || !self.layer_editable() {
            return false;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return false;
        };
        let existing = self.motion_key_frames(span, property);
        let target_frame = if self.frame > span.start && self.frame < span.end {
            self.frame
        } else if span.end > span.start + 1 {
            span.end - 1
        } else {
            return !existing.is_empty();
        };
        if existing.contains(&target_frame) {
            return true;
        }
        let span = span.clone();
        self.finish_edits();
        self.transact(move |s| {
            s.ensure_key_at(&span.layer_id, target_frame, false);
            if let Some(key) = s.span_key_mut(&span, target_frame) {
                let object_key = key.ensure_motion_property_key(&element_id);
                if !object_key.properties.contains(&property) {
                    object_key.properties.push(property);
                }
                key.sync_motion_key_union();
            }
            s.project.upgrade_format_for_features();
        });
        true
    }

    /// Add a display filter to the tweened element on `span` in one Undo step.
    pub(crate) fn add_motion_span_filter(
        &mut self,
        span: &TweenSpan,
        filter: neoflash_core::FilterSpec,
    ) -> bool {
        if span.kind != TweenKind::Motion || !self.layer_editable() {
            return false;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return false;
        };
        let Some(start_key) = self
            .span_layer(span)
            .and_then(|l| l.keyframes.iter().find(|k| k.frame == span.start))
        else {
            return false;
        };
        let Some(start_element) = start_key
            .elements
            .iter()
            .find(|element| element.id == element_id)
        else {
            return false;
        };
        if start_element.filters.len() >= neoflash_core::MAX_OBJECT_FILTERS {
            self.message("An object can have at most 8 filters.");
            return false;
        }
        let span = span.clone();
        self.finish_edits();
        self.transact(move |s| {
            if let Some(layer) = s
                .symbol_mut()
                .timeline
                .layers
                .iter_mut()
                .find(|l| l.id == span.layer_id)
            {
                for key in &mut layer.keyframes {
                    if key.frame >= span.start
                        && key.frame < span.end
                        && let Some(element) = key
                            .elements
                            .iter_mut()
                            .find(|element| element.id == element_id)
                        && element.filters.len() < neoflash_core::MAX_OBJECT_FILTERS
                    {
                        element.filters.push(filter.clone());
                    }
                }
            }
            s.project.format_version = s.project.format_version.max(7);
        });
        true
    }

    /// Resize the motion tween span `span` to `target_frames` frames (`>= 1`) in one Undo step.
    pub(crate) fn set_motion_span_frames(
        &mut self,
        span: &TweenSpan,
        target_frames: u32,
        control: Option<egui::Id>,
    ) -> bool {
        let target_frames = target_frames.clamp(1, 10_000);
        let current_frames = span.frames();
        if span.kind != TweenKind::Motion
            || !self.layer_editable()
            || target_frames == current_frames
        {
            return false;
        }
        let new_end = span.start + target_frames;
        let delta = new_end as i64 - span.end as i64;
        let span = span.clone();
        self.motion_edit(control, move |s| {
            let timeline = &mut s.symbol_mut().timeline;
            // Shift layer-owned FrameScripts attached to post-span keyframes (`ED-33`) while
            // avoiding duplicate `(layer, frame)` script collisions.
            let occupied_script_frames: std::collections::HashSet<u32> = timeline
                .scripts
                .iter()
                .filter(|sc| {
                    sc.layer.as_deref() == Some(span.layer_id.as_str()) && sc.frame < span.end
                })
                .map(|sc| sc.frame)
                .collect();
            let mut seen_shifted_frames = occupied_script_frames;
            for sc in &mut timeline.scripts {
                if sc.layer.as_deref() == Some(span.layer_id.as_str()) && sc.frame >= span.end {
                    let mut candidate_frame =
                        (sc.frame as i64 + delta).clamp(new_end as i64, 999_999) as u32;
                    while !seen_shifted_frames.insert(candidate_frame) && candidate_frame < 999_999
                    {
                        candidate_frame += 1;
                    }
                    sc.frame = candidate_frame;
                }
            }
            timeline.scripts.sort_by_key(|sc| sc.frame);
            let scripts_max = timeline
                .scripts
                .iter()
                .map(|sc| sc.frame + 1)
                .max()
                .unwrap_or(1);
            let other_layers_max = timeline
                .layers
                .iter()
                .filter(|l| l.id != span.layer_id)
                .flat_map(|l| {
                    l.keyframes
                        .iter()
                        .map(|k| k.frame + 1)
                        .chain(l.properties.end_frame)
                })
                .max()
                .unwrap_or(1)
                .max(scripts_max);
            if let Some(layer) = timeline.layers.iter_mut().find(|l| l.id == span.layer_id) {
                let tweened_el_id = span.motion_element.as_deref();
                let had_following_key = layer.keyframes.iter().any(|k| k.frame >= span.end);
                if delta < 0 {
                    let mut retained = Vec::with_capacity(layer.keyframes.len());
                    for mut key in std::mem::take(&mut layer.keyframes) {
                        if key.frame >= new_end
                            && key.frame < span.end
                            && key.keyed_properties.is_some()
                        {
                            let frame_has_layer_script = timeline.scripts.iter().any(|sc| {
                                sc.frame == key.frame
                                    && (sc.layer.as_deref() == Some(span.layer_id.as_str())
                                        || sc.layer.is_none())
                            });
                            if removable_empty_motion_key(&key, tweened_el_id)
                                && !frame_has_layer_script
                            {
                                continue;
                            }
                            // Preserve payload-bearing interior keyframes outside the shortened
                            // motion span by converting them to ordinary keyframes (`ED-33`).
                            key.keyed_properties = None;
                            key.motion_keys = None;
                            key.roving = false;
                            key.tween = None;
                        }
                        retained.push(key);
                    }
                    layer.keyframes = retained;
                }
                for key in &mut layer.keyframes {
                    if key.frame >= span.end {
                        key.frame =
                            (key.frame as i64 + delta).clamp(new_end as i64, 999_999) as u32;
                    }
                }
                layer.keyframes.sort_by_key(|k| k.frame);
                let has_post_end_key = layer.keyframes.iter().any(|k| k.frame >= new_end);
                let layer_max = layer
                    .keyframes
                    .iter()
                    .map(|k| k.frame + 1)
                    .max()
                    .unwrap_or(1)
                    .max(new_end);
                if had_following_key || has_post_end_key {
                    if let Some(end) = &mut layer.properties.end_frame {
                        if *end >= span.end {
                            *end = (*end as i64 + delta).max(layer_max as i64) as u32;
                        } else if *end < layer_max {
                            *end = layer_max;
                        }
                    }
                    timeline.frame_count =
                        timeline.frame_count.max(layer_max).max(other_layers_max);
                } else if new_end >= other_layers_max {
                    layer.properties.end_frame = None;
                    timeline.frame_count = layer_max.max(other_layers_max).max(1);
                } else {
                    timeline.frame_count =
                        timeline.frame_count.max(layer_max).max(other_layers_max);
                    layer.properties.end_frame =
                        (new_end < timeline.frame_count).then_some(new_end);
                }
                layer.normalize_motion_keys();
            }
            if s.frame >= new_end && s.frame < span.end {
                s.frame = new_end.saturating_sub(1);
            }
            s.project.upgrade_format_for_features();
        });
        true
    }

    /// Bounds `[x, y, w, h]` of the motion path: the X and Y key values of the span.
    pub(crate) fn motion_path_bounds(&self, span: &TweenSpan) -> Option<[f64; 4]> {
        let axis = |property| {
            let values: Vec<f64> = self
                .motion_key_frames(span, property)
                .into_iter()
                .filter_map(|f| self.motion_key_value(span, property, f))
                .collect();
            let min = values.iter().copied().fold(f64::INFINITY, f64::min);
            let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            min.is_finite().then_some((min, max - min))
        };
        let (x, w) = axis(TweenProperty::X)?;
        let (y, h) = axis(TweenProperty::Y)?;
        Some([x, y, w, h])
    }

    /// Move / scale the motion path to the bounds `[x, y, w, h]`: every X and Y key is mapped from
    /// the current bounds (a zero-size axis only moves).
    pub(crate) fn set_motion_path_bounds(
        &mut self,
        span: &TweenSpan,
        bounds: [f64; 4],
        control: Option<egui::Id>,
    ) {
        let Some(old) = self.motion_path_bounds(span) else {
            return;
        };
        if !self.layer_editable() || !bounds.iter().all(|v| v.is_finite()) {
            return;
        }
        let Some(element_id) = span.motion_element.clone() else {
            return;
        };
        let axes = [
            (TweenProperty::X, old[0], old[2], bounds[0], bounds[2]),
            (TweenProperty::Y, old[1], old[3], bounds[1], bounds[3]),
        ];
        let keys: Vec<(TweenProperty, u32)> = axes
            .iter()
            .flat_map(|(p, ..)| {
                self.motion_key_frames(span, *p)
                    .into_iter()
                    .map(|f| (*p, f))
            })
            .collect();
        let span = span.clone();
        self.motion_edit(control, |s| {
            for (property, frame) in keys {
                let (_, min, size, new_min, new_size) =
                    axes.into_iter().find(|a| a.0 == property).unwrap();
                let scale = if size > 1e-9 {
                    new_size.max(0.) / size
                } else {
                    1.
                };
                if let Some(key) = s.span_key_mut(&span, frame)
                    && let Some(element) = key
                        .elements
                        .iter_mut()
                        .find(|element| element.id == element_id)
                {
                    let v = property_value(&element.transform, property);
                    set_value(
                        &mut element.transform,
                        property,
                        new_min + (v - min) * scale,
                    );
                }
            }
            s.project.upgrade_format_for_features();
        });
    }

    /// Properties — Motion tween sections (moved from the planned preview), shown in the frame
    /// Properties while the playhead is inside a motion tween.
    pub(crate) fn motion_tween_properties(&mut self, ui: &mut Ui, span: &TweenSpan) {
        let editable = self.layer_editable();
        ui.add_enabled_ui(editable, |ui| {
            c::SectionHeader::new("Ease")
                .id_salt("motion-tween-ease")
                .show(ui, |ui| {
                    // Two equal columns of the inspector grid: the amount and the curve editor.
                    let (mut value, unit) = ease_amount(span.easing);
                    let (response, edit_curve) = two_column_row(
                        ui,
                        |ui, width| {
                            ui.add(
                                c::Field::new(&mut value, "Ease")
                                    .prefix("Ease")
                                    .unit(unit)
                                    .decimals(0)
                                    .range(-100.0..=100.0)
                                    .stepper()
                                    .width(width),
                            )
                        },
                        |ui, width| ui.add(c::Button::ghost("Edit curve…").width(width)),
                    );
                    if response.changed() {
                        self.set_selected_motion_tween_ease(
                            span,
                            Easing::Flash {
                                acceleration: value.round(),
                            },
                            Some(response.id),
                        );
                    }
                    if edit_curve.clicked() {
                        self.show_panel(PanelId::Ease);
                    }
                });
            c::SectionHeader::new("Rotation")
                .id_salt("motion-tween-rotation")
                .show(ui, |ui| {
                    let (turns, clockwise) = self.motion_rotation(span);
                    let mut value = turns as f64;
                    let mut picked = None;
                    let label = if clockwise {
                        "Direction: CW"
                    } else {
                        "Direction: CCW"
                    };
                    let (response, _) = two_column_row(
                        ui,
                        |ui, width| {
                            ui.add(
                                c::Field::new(&mut value, "Rotate")
                                    .prefix("Rotate")
                                    .unit("×")
                                    .decimals(0)
                                    .range(0.0..=1000.0)
                                    .stepper()
                                    .width(width),
                            )
                        },
                        |ui, width| {
                            c::Select::new("motion-tween-direction", label)
                                .width(width)
                                .show(ui, |ui| {
                                    for (cw, name) in [(true, "CW"), (false, "CCW")] {
                                        if ui
                                            .add(c::MenuItem::new(name).checked(cw == clockwise))
                                            .clicked()
                                        {
                                            picked = Some(cw);
                                        }
                                    }
                                })
                        },
                    );
                    if response.changed() {
                        self.set_motion_rotation(
                            span,
                            value.round() as u32,
                            clockwise,
                            Some(response.id),
                        );
                    }
                    if let Some(cw) = picked.filter(|cw| *cw != clockwise) {
                        self.set_motion_rotation(span, turns, cw, None);
                    }
                    let mut orient = self
                        .span_layer(span)
                        .and_then(|l| l.keyframes.iter().find(|k| k.frame == span.start))
                        .is_some_and(|k| {
                            span.motion_element
                                .as_deref()
                                .is_some_and(|element_id| k.motion_orient_to_path_for(element_id))
                        });
                    if ui
                        .add(c::Checkbox::new(&mut orient, "Orient to path"))
                        .changed()
                    {
                        self.set_orient_to_path(span, orient);
                    }
                });
            c::SectionHeader::new("Path")
                .id_salt("motion-tween-path")
                .show(ui, |ui| {
                    let mut bounds = self.motion_path_bounds(span).unwrap_or_default();
                    let mut control = None;
                    let [x, y, w, h] = bounds.each_mut();
                    let (rx, ry) = two_column_row(
                        ui,
                        |ui, width| {
                            ui.add(
                                c::Field::new(x, "X")
                                    .prefix("X")
                                    .decimals(1)
                                    .range(-1e6..=1e6)
                                    .stepper()
                                    .width(width),
                            )
                        },
                        |ui, width| {
                            ui.add(
                                c::Field::new(y, "Y")
                                    .prefix("Y")
                                    .decimals(1)
                                    .range(-1e6..=1e6)
                                    .stepper()
                                    .width(width),
                            )
                        },
                    );
                    let (rw, rh) = two_column_row(
                        ui,
                        |ui, width| {
                            ui.add(
                                c::Field::new(w, "W")
                                    .prefix("W")
                                    .decimals(1)
                                    .range(0.0..=1e6)
                                    .stepper()
                                    .width(width),
                            )
                        },
                        |ui, width| {
                            ui.add(
                                c::Field::new(h, "H")
                                    .prefix("H")
                                    .decimals(1)
                                    .range(0.0..=1e6)
                                    .stepper()
                                    .width(width),
                            )
                        },
                    );
                    for response in [rx, ry, rw, rh] {
                        if response.changed() {
                            control = Some(response.id);
                        }
                    }
                    if let Some(control) = control {
                        self.set_motion_path_bounds(span, bounds, Some(control));
                    }
                    ui.horizontal(|ui| {
                        let mut show_path = self.workspace.timeline.show_motion_path;
                        if ui
                            .add(c::Checkbox::new(&mut show_path, "Show path"))
                            .changed()
                        {
                            self.workspace.timeline.show_motion_path = show_path;
                        }
                        let mut show_dots = self.workspace.timeline.show_motion_frame_dots;
                        if ui
                            .add_enabled(
                                self.workspace.timeline.show_motion_path,
                                c::Checkbox::new(&mut show_dots, "Show frame dots"),
                            )
                            .changed()
                        {
                            self.workspace.timeline.show_motion_frame_dots = show_dots;
                        }
                    });
                });
            c::SectionHeader::new("Options")
                .id_salt("motion-tween-options")
                .show(ui, |ui| {
                    let start_key = self
                        .span_layer(span)
                        .and_then(|l| l.keyframes.iter().find(|k| k.frame == span.start));
                    let mut sync = start_key.is_some_and(|k| {
                        span.motion_element
                            .as_deref()
                            .is_some_and(|element_id| k.motion_sync_symbols_for(element_id))
                    });
                    let mut snap = start_key.is_some_and(|k| {
                        span.motion_element
                            .as_deref()
                            .is_some_and(|element_id| k.motion_snap_to_guide_for(element_id))
                    });
                    if ui
                        .add(c::Checkbox::new(&mut sync, "Sync graphic symbols"))
                        .changed()
                    {
                        self.set_motion_sync_symbols(span, sync);
                    }
                    if ui
                        .add(c::Checkbox::new(&mut snap, "Snap to motion guide"))
                        .changed()
                    {
                        self.set_motion_snap_to_guide(span, snap);
                    }
                    let mut sketch = self.is_motion_sketch_armed();
                    if ui
                        .add(c::Checkbox::new(&mut sketch, "Motion Sketch on Stage"))
                        .changed()
                    {
                        self.set_motion_sketch_armed(sketch);
                    }
                    ui.horizontal(|ui| {
                        if ui.add(c::Button::new("Apply Wiggler")).clicked() {
                            if let Some(el_id) = span.motion_element.clone() {
                                self.select_single_id(el_id);
                            }
                            let cfg = self.timeline_motion.wiggler.clone();
                            let _ = self.apply_motion_wiggler(
                                cfg,
                                Some((span.start, span.end.saturating_sub(1).max(span.start))),
                            );
                        }
                        if ui.add(c::Button::new("Smooth Path")).clicked() {
                            if let Some(el_id) = span.motion_element.clone() {
                                self.select_single_id(el_id);
                            }
                            let _ = self.smooth_selected_motion_span(0.5);
                        }
                    });
                });
        });
    }
}
