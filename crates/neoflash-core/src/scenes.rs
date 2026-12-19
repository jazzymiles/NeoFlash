//! Multiple scenes published as one main timeline. Flash concatenates scene
//! timelines when it writes a SWF and keeps scene names and frame offsets as
//! metadata; this module does the same for the HTML5 runtime.
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Rebuild navigable labels from ordered SWF frames. A keyframe can hold one label,
/// so simultaneous names occupy parallel empty layers in their original tag order.
/// The returned count identifies labels omitted by the caller's keyframe budget.
pub fn swf_label_layers<'a>(
    id: &str,
    frames: impl IntoIterator<Item = (u32, &'a [(String, FrameLabelType)])>,
    mut remaining_keys: usize,
) -> (Vec<Layer>, usize) {
    let mut layers = Vec::<Layer>::new();
    let mut omitted = 0;
    for (frame, names) in frames {
        for (index, (name, label_type)) in names.iter().enumerate() {
            let new_layer = index >= layers.len();
            let needs_leading_key = new_layer && frame != 0;
            let cost = 1 + usize::from(needs_leading_key);
            if cost > remaining_keys {
                omitted += 1;
                continue;
            }
            remaining_keys -= cost;
            if new_layer {
                let (layer_id, layer_name) = if index == 0 {
                    (id.to_owned(), "Labels".to_owned())
                } else {
                    (
                        format!("{id}-{}", index + 1),
                        format!("Labels {}", index + 1),
                    )
                };
                layers.push(Layer {
                    id: layer_id,
                    name: layer_name,
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: Vec::new(),
                });
                if needs_leading_key {
                    layers[index].keyframes.push(Keyframe::default());
                }
            }
            layers[index].keyframes.push(Keyframe {
                frame,
                label: name.clone(),
                label_type: *label_type,
                ..Default::default()
            });
        }
    }
    (layers, omitted)
}

/// One scene inside the published main timeline. `start` is the zero-based
/// first frame of the scene in the concatenated timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneRange {
    pub name: String,
    pub start: u32,
    pub frames: u32,
}

impl SceneRange {
    pub fn contains(&self, frame: u32) -> bool {
        frame >= self.start && frame - self.start < self.frames
    }
    /// Exclusive zero-based end frame.
    pub fn end(&self) -> u32 {
        self.start.saturating_add(self.frames)
    }
}

/// Scene metadata as exposed by `MovieClip.scenes`/`currentScene`: label
/// frames are one-based and relative to the scene, as in Flash Player.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneMetadata {
    pub name: String,
    pub num_frames: u32,
    pub labels: Vec<FrameLabel>,
}

/// Frame argument of `gotoAndPlay`/`gotoAndStop`: a one-based frame number or
/// a label (numeric strings are interpreted by the language rules).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GotoFrame {
    Number(f64),
    Label(String),
}

/// A goto request as the browser adapter forwards it. Without `scene`, AS3/JS
/// frame numbers are relative to the current scene and AS2 frame numbers are
/// absolute main-timeline frames, matching the published SWF semantics.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GotoRequest {
    pub frame: GotoFrame,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub as2: bool,
}

/// Scene ranges of the authored document in play order. A document without
/// `scenes` has one unnamed scene and returns an empty list.
pub fn scene_ranges(project: &Project) -> Vec<SceneRange> {
    let mut start = 0u32;
    project
        .scenes
        .iter()
        .filter_map(|id| project.symbol(id))
        .map(|symbol| {
            let range = SceneRange {
                name: symbol.name.clone(),
                start,
                frames: symbol.timeline.frame_count,
            };
            start = start.saturating_add(symbol.timeline.frame_count);
            range
        })
        .collect()
}

/// Concatenate all scenes into the root timeline. Projects with at most one
/// scene are returned unchanged.
pub fn flatten_scenes(project: &Project) -> Project {
    flatten_scenes_with_ranges(project).0
}

/// [`flatten_scenes`] plus the scene ranges inside the flattened root
/// timeline, borrowing `project` without cloning when at most one scene is present.
pub fn flatten_scenes_cow(project: &Project) -> (std::borrow::Cow<'_, Project>, Vec<SceneRange>) {
    let ranges = scene_ranges(project);
    if project.scenes.len() <= 1 {
        return (std::borrow::Cow::Borrowed(project), ranges);
    }
    let mut used = identities(project);
    let mut taken = HashSet::new();
    let mut layers = vec![];
    let mut scripts = vec![];
    let mut offset = 0u32;
    for (index, id) in project.scenes.iter().enumerate() {
        let Some(symbol) = project.symbol(id) else {
            continue;
        };
        let count = symbol.timeline.frame_count;
        // Layer IDs are document-unique in a valid project; imported scenes
        // can still repeat one. Rename the later layer and its references.
        let mut renamed: HashMap<&str, Id> = HashMap::new();
        for layer in &symbol.timeline.layers {
            if taken.insert(layer.id.clone()) {
                continue;
            }
            let mut suffix = index + 1;
            let fresh = loop {
                let candidate = format!("{}~scene{suffix}", layer.id);
                if !used.contains(&candidate) && !taken.contains(&candidate) {
                    break candidate;
                }
                suffix += 1;
            };
            used.insert(fresh.clone());
            taken.insert(fresh.clone());
            renamed.insert(layer.id.as_str(), fresh);
        }
        for source in &symbol.timeline.layers {
            let synced = crate::authored_layers::layer_effectively_synced(&symbol.timeline, source);
            let mut layer = source.clone();
            if let Some(fresh) = renamed.get(source.id.as_str()) {
                layer.id = fresh.clone();
            }
            let properties = &mut layer.properties;
            for reference in [
                &mut properties.parent,
                &mut properties.mask,
                &mut properties.motion_guide,
                &mut properties.linked_layer,
            ] {
                if let Some(target) = reference.as_mut()
                    && let Some(fresh) = renamed.get(target.as_str())
                {
                    *target = fresh.clone();
                }
            }
            let end = properties.end_frame.unwrap_or(count).min(count);
            properties.end_frame = Some(offset.saturating_add(end));
            if offset > 0 {
                properties.sync_timeline = false;
                if synced {
                    for key in &mut layer.keyframes {
                        let key_frame = key.frame;
                        for element in &mut key.elements {
                            let force_loop_from =
                                element.instance_behavior == Some(SymbolKind::MovieClip);
                            if let ElementKind::Instance {
                                symbol_id,
                                playback,
                            } = &mut element.kind
                            {
                                let p_local = crate::evaluate::placement_start(
                                    source,
                                    key_frame,
                                    &element.id,
                                );
                                let child_len = project
                                    .symbol(symbol_id)
                                    .map_or(1, |s| s.timeline.frame_count.max(1));
                                *playback = match *playback {
                                    InstancePlayback::Independent | InstancePlayback::Loop => {
                                        let start = p_local % child_len;
                                        if start == 0 && !force_loop_from {
                                            InstancePlayback::Loop
                                        } else {
                                            InstancePlayback::LoopFrom(start)
                                        }
                                    }
                                    InstancePlayback::LoopFrom(start) => {
                                        let start = start.saturating_add(p_local) % child_len;
                                        if start == 0 && !force_loop_from {
                                            InstancePlayback::Loop
                                        } else {
                                            InstancePlayback::LoopFrom(start)
                                        }
                                    }
                                    InstancePlayback::PlayOnce => {
                                        let start = p_local.min(child_len - 1);
                                        if start == 0 {
                                            InstancePlayback::PlayOnce
                                        } else {
                                            InstancePlayback::PlayOnceFrom(start)
                                        }
                                    }
                                    InstancePlayback::PlayOnceFrom(start) => {
                                        let start =
                                            start.saturating_add(p_local).min(child_len - 1);
                                        if start == 0 {
                                            InstancePlayback::PlayOnce
                                        } else {
                                            InstancePlayback::PlayOnceFrom(start)
                                        }
                                    }
                                    InstancePlayback::SingleFrame(f) => {
                                        InstancePlayback::SingleFrame(f)
                                    }
                                };
                            }
                        }
                    }
                }
            }
            // Rename any element IDs that collide with an earlier scene/layer so flattened
            // validation succeeds and runtime placement lifetimes never bleed across scenes.
            let mut elem_map: HashMap<Id, Id> = HashMap::new();
            let mut layer_seen_elems: HashSet<&str> = HashSet::new();
            for key in &source.keyframes {
                for el in &key.elements {
                    if !layer_seen_elems.insert(el.id.as_str()) {
                        continue;
                    }
                    if !taken.insert(el.id.clone()) {
                        let mut suffix = index + 1;
                        let fresh = loop {
                            let candidate = format!("{}~scene{suffix}", el.id);
                            if !used.contains(&candidate) && !taken.contains(&candidate) {
                                break candidate;
                            }
                            suffix += 1;
                        };
                        used.insert(fresh.clone());
                        taken.insert(fresh.clone());
                        elem_map.insert(el.id.clone(), fresh);
                    }
                }
            }
            if !elem_map.is_empty() {
                for group in &mut layer.properties.groups {
                    for member in &mut group.members {
                        if let Some(fresh) = elem_map.get(member) {
                            *member = fresh.clone();
                        }
                    }
                }
                for key in &mut layer.keyframes {
                    key.remap_all_ids(&elem_map, None, None);
                }
            }
            for key in &mut layer.keyframes {
                key.frame = key.frame.saturating_add(offset);
                if offset > 0 {
                    for expr in &mut key.property_expressions {
                        if !expr.expression.trim().is_empty() {
                            expr.expression =
                                crate::motion_tools::wrap_property_expression_scene_offset(
                                    &expr.expression,
                                    offset,
                                );
                        }
                    }
                }
            }
            layers.push(layer);
        }
        scripts.extend(symbol.timeline.scripts.iter().map(|script| FrameScript {
            layer: script.layer.as_ref().map(|id| {
                renamed
                    .get(id.as_str())
                    .cloned()
                    .unwrap_or_else(|| id.clone())
            }),
            frame: script.frame.saturating_add(offset),
            script: script.script.clone(),
        }));
        offset = offset.saturating_add(count);
    }
    let mut flat = project.clone();
    let merged: HashSet<&str> = project
        .scenes
        .iter()
        .map(String::as_str)
        .filter(|id| *id != project.root)
        .collect();
    flat.symbols
        .retain(|symbol| !merged.contains(symbol.id.as_str()));
    if let Some(root) = flat.symbol_mut(&project.root) {
        root.timeline = Timeline {
            frame_count: offset.max(1),
            layers,
            scripts,
            // Ruler guides are authoring-only and never published.
            guides: vec![],
        };
    }
    flat.scenes.clear();
    (std::borrow::Cow::Owned(flat), ranges)
}

/// [`flatten_scenes`] plus the scene ranges inside the flattened root
/// timeline. The result is idempotent: a flattened project has no `scenes`.
pub fn flatten_scenes_with_ranges(project: &Project) -> (Project, Vec<SceneRange>) {
    let (flat, ranges) = flatten_scenes_cow(project);
    (flat.into_owned(), ranges)
}

fn identities(project: &Project) -> HashSet<Id> {
    let mut used = HashSet::new();
    for symbol in &project.symbols {
        used.insert(symbol.id.clone());
        for layer in &symbol.timeline.layers {
            used.insert(layer.id.clone());
            for element in layer.keyframes.iter().flat_map(|key| &key.elements) {
                used.insert(element.id.clone());
            }
        }
    }
    used
}

/// Ensure host-supplied scene ranges describe the whole root timeline.
pub(crate) fn validate_ranges(ranges: &[SceneRange], frame_count: u32) -> Result<(), String> {
    let mut start = 0u32;
    for range in ranges {
        if range.start != start || range.frames == 0 {
            return Err(format!(
                "Scene '{}' must start at frame {} and contain at least one frame.",
                range.name,
                start + 1
            ));
        }
        start = range.end();
    }
    if !ranges.is_empty() && start != frame_count {
        return Err(format!(
            "Scenes cover {start} frames, but the main timeline has {frame_count}."
        ));
    }
    Ok(())
}

/// Navigable labels in authored order (layer order, then keyframe order) with
/// zero-based frames of the timeline that owns them.
#[cfg(test)]
fn timeline_labels(timeline: &Timeline) -> Vec<(&str, u32)> {
    timeline.navigable_labels()
}

/// Scene metadata with labels scoped to each scene and sorted by frame. When
/// several layers label one frame, the first authored layer stays first.
pub(crate) fn scene_metadata(scenes: &[SceneRange], labels: &[(&str, u32)]) -> Vec<SceneMetadata> {
    scenes
        .iter()
        .map(|scene| {
            let mut scoped: Vec<_> = labels
                .iter()
                .filter(|(_, frame)| scene.contains(*frame))
                .map(|(name, frame)| {
                    FrameLabel::new((*name).into(), (frame - scene.start + 1) as i32)
                })
                .collect();
            scoped.sort_by_key(|label| label.frame);
            SceneMetadata {
                name: scene.name.clone(),
                num_frames: scene.frames,
                labels: scoped,
            }
        })
        .collect()
}

fn scene_suffix(scene: &SceneRange) -> String {
    if scene.name.is_empty() {
        String::new()
    } else {
        format!(" in scene '{}'", scene.name)
    }
}

/// AVM1 parses numeric strings before consulting labels.
pub(crate) fn as2_number(text: &str) -> Option<f64> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    match unsigned {
        "Infinity" => Some(if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }),
        "NaN" => Some(f64::NAN),
        _ if !unsigned.is_empty()
            && unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            && unsigned
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) =>
        {
            text.parse().ok()
        }
        _ => None,
    }
}

/// Resolve a goto request against a timeline split into `scenes` (one
/// unnamed scene for ordinary clips). Returns the zero-based target frame,
/// `Ok(None)` for an AS2 label that does not exist (AVM1 ignores it), or an
/// actionable error. Unknown scenes are always errors.
pub fn resolve_goto(
    scenes: &[SceneRange],
    labels: &[(&str, u32)],
    current: u32,
    request: &GotoRequest,
) -> Result<Option<u32>, String> {
    let as2 = request.as2;
    let whole = SceneRange {
        name: String::new(),
        start: 0,
        frames: scenes.last().map_or(1, SceneRange::end),
    };
    let target = match &request.scene {
        Some(name) => scenes
            .iter()
            .find(|scene| {
                if as2 {
                    scene.name.eq_ignore_ascii_case(name)
                } else {
                    scene.name == *name
                }
            })
            .ok_or_else(|| {
                let names: Vec<_> = scenes
                    .iter()
                    .filter(|scene| !scene.name.is_empty())
                    .map(|scene| format!("'{}'", scene.name))
                    .collect();
                if names.is_empty() {
                    format!("Scene '{name}' was not found; this timeline has no named scenes.")
                } else {
                    format!(
                        "Scene '{name}' was not found. Available scenes: {}.",
                        names.join(", ")
                    )
                }
            })?,
        // AS2 numbers and labels address the published main timeline.
        None if as2 => &whole,
        None => scenes
            .iter()
            .find(|scene| scene.contains(current))
            .unwrap_or(&whole),
    };
    let number = match &request.frame {
        GotoFrame::Number(value) => Some(*value),
        GotoFrame::Label(text) if as2 => as2_number(text),
        GotoFrame::Label(_) => None,
    };
    let in_range = |value: f64| {
        (value.fract() == 0. && value >= 1. && value <= target.frames as f64)
            .then(|| target.start + value as u32 - 1)
    };
    if let Some(value) = number {
        if as2 {
            if !value.is_finite() || value < 1.0 {
                return Ok(None);
            }
            let max_offset = u64::from(target.frames.saturating_sub(1));
            let offset = ((value.trunc() as u64).saturating_sub(1)).min(max_offset) as u32;
            return Ok(Some(target.start + offset));
        }
        return in_range(value).map(Some).ok_or_else(|| {
            format!(
                "Frame must be between 1 and {}{}.",
                target.frames,
                scene_suffix(target)
            )
        });
    }
    let GotoFrame::Label(label) = &request.frame else {
        unreachable!("numbers returned above");
    };
    if as2 {
        return Ok(labels
            .iter()
            .filter(|(name, frame)| {
                !label.is_empty() && name.eq_ignore_ascii_case(label) && target.contains(*frame)
            })
            .map(|(_, frame)| *frame)
            .min());
    }
    let find = |scope: &SceneRange| {
        labels
            .iter()
            .find(|(name, frame)| *name == label && scope.contains(*frame))
            .map(|(_, frame)| *frame)
    };
    if let Some(frame) = find(target) {
        return Ok(Some(frame));
    }
    // Without an explicit scene, a label elsewhere in the main timeline still
    // resolves, as published SWF label tables are timeline-wide.
    if request.scene.is_none()
        && let Some(frame) = find(&whole)
    {
        return Ok(Some(frame));
    }
    if label.bytes().all(|b| b.is_ascii_digit()) && !label.is_empty() {
        return in_range(label.parse().unwrap_or(f64::NAN))
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "Frame must be between 1 and {}{}.",
                    target.frames,
                    scene_suffix(target)
                )
            });
    }
    Err(format!(
        "Frame label '{label}' does not exist{}.",
        scene_suffix(target)
    ))
}

/// First frame of the scene `step` scenes away from the one containing
/// `current`; `None` past the first or last scene.
pub fn scene_step(scenes: &[SceneRange], current: u32, step: i32) -> Option<u32> {
    let index = scenes.iter().position(|scene| scene.contains(current))?;
    let target = index.checked_add_signed(step as isize)?;
    scenes.get(target).map(|scene| scene.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(frame: u32, label: &str) -> Keyframe {
        Keyframe {
            frame,
            label: label.into(),
            ..Default::default()
        }
    }

    fn layer(id: &str, keys: Vec<Keyframe>) -> Layer {
        Layer {
            id: id.into(),
            name: id.into(),
            visible: true,
            locked: false,
            keyframes: keys,
            properties: Default::default(),
        }
    }

    fn script(frame: u32, source: &str) -> FrameScript {
        FrameScript {
            layer: None,
            frame,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: source.into(),
            },
        }
    }

    fn scene(id: &str, name: &str, frame_count: u32, layers: Vec<Layer>) -> Symbol {
        Symbol {
            id: id.into(),
            name: name.into(),
            folder: String::new(),
            kind: SymbolKind::MovieClip,
            timeline: Timeline {
                frame_count,
                layers,
                scripts: vec![],
                guides: vec![],
            },
            class_name: None,
            linkage_id: None,
        }
    }

    fn two_scenes() -> Project {
        let mut project = Project::blank();
        project.format_version = 6;
        let root = project.root.clone();
        let mut first = scene(
            &root,
            "Intro",
            5,
            vec![
                layer("intro-art", vec![key(0, "start"), key(3, "")]),
                layer("intro-labels", vec![key(0, ""), key(4, "outro")]),
            ],
        );
        first.timeline.scripts = vec![script(0, "trace('intro')"), script(4, "trace('intro end')")];
        let mut second = scene(
            "scene-2",
            "Main",
            3,
            vec![layer("main-art", vec![key(1, "middle")])],
        );
        second.timeline.layers[0].properties.end_frame = Some(2);
        second.timeline.scripts = vec![script(0, "trace('main')")];
        project.symbols = vec![first, second];
        project.scenes = vec![root, "scene-2".into()];
        project.validate().unwrap();
        project
    }

    #[test]
    fn two_scenes_flatten_into_one_main_timeline() {
        let project = two_scenes();
        let (flat, ranges) = flatten_scenes_with_ranges(&project);
        assert_eq!(
            ranges,
            vec![
                SceneRange {
                    name: "Intro".into(),
                    start: 0,
                    frames: 5
                },
                SceneRange {
                    name: "Main".into(),
                    start: 5,
                    frames: 3
                },
            ]
        );
        assert!(flat.scenes.is_empty());
        assert_eq!(
            flat.symbols.len(),
            1,
            "merged scene symbols leave the library"
        );
        let root = flat.symbol(&flat.root).unwrap();
        assert_eq!(root.name, "Intro");
        assert_eq!(root.timeline.frame_count, 8);
        let ids: Vec<_> = root.timeline.layers.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["intro-art", "intro-labels", "main-art"]);
        let ends: Vec<_> = root
            .timeline
            .layers
            .iter()
            .map(|l| l.properties.end_frame)
            .collect();
        assert_eq!(ends, [Some(5), Some(5), Some(7)]);
        let main = &root.timeline.layers[2];
        assert_eq!(main.keyframes[0].frame, 6);
        assert_eq!(main.keyframes[0].label, "middle");
        assert!(main.key_at(5).is_none(), "empty before its first key");
        assert!(
            main.key_at(4).is_none(),
            "nothing from scene 2 shows in scene 1"
        );
        assert!(main.key_at(6).is_some());
        assert!(main.key_at(7).is_none(), "authored exposure end is kept");
        assert!(
            root.timeline.layers[0].key_at(5).is_none(),
            "scene 1 ends at its last frame"
        );
        let frames: Vec<_> = root.timeline.scripts.iter().map(|s| s.frame).collect();
        assert_eq!(frames, [0, 4, 5]);
        assert_eq!(root.timeline.scripts[2].script.source, "trace('main')");
        assert!(
            crate::evaluate(&flat, &flat.root, 6).is_empty(),
            "label-only keys draw nothing"
        );
        flat.validate().unwrap();
        assert_eq!(flatten_scenes(&flat), flat, "flattening is idempotent");
    }

    #[test]
    fn single_scene_projects_are_unchanged() {
        let project = Project::blank();
        assert_eq!(flatten_scenes(&project), project);
        assert!(scene_ranges(&project).is_empty());
        let mut one = Project::blank();
        one.format_version = 6;
        one.scenes = vec![one.root.clone()];
        let (flat, ranges) = flatten_scenes_with_ranges(&one);
        assert_eq!(flat, one);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].name, "Scene 1");
    }

    #[test]
    fn colliding_layer_ids_are_renamed_with_their_references() {
        let mut project = two_scenes();
        let second = project.symbol_mut("scene-2").unwrap();
        second.timeline.layers[0].id = "intro-art".into();
        second
            .timeline
            .layers
            .push(layer("intro-labels", vec![key(0, "")]));
        second.timeline.layers[1].properties.parent = Some("intro-art".into());
        second.timeline.layers[1].properties.mask = Some("intro-art".into());
        let flat = flatten_scenes(&project);
        let layers = &flat.symbol(&flat.root).unwrap().timeline.layers;
        let ids: Vec<_> = layers.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "intro-art",
                "intro-labels",
                "intro-art~scene2",
                "intro-labels~scene2"
            ]
        );
        assert_eq!(
            layers[3].properties.parent.as_deref(),
            Some("intro-art~scene2")
        );
        assert_eq!(
            layers[3].properties.mask.as_deref(),
            Some("intro-art~scene2")
        );
        assert_eq!(layers[0].properties.parent, None);
    }

    #[test]
    fn goto_resolves_scene_names_labels_and_language_rules() {
        let project = two_scenes();
        let (flat, ranges) = flatten_scenes_with_ranges(&project);
        let labels = timeline_labels(&flat.symbol(&flat.root).unwrap().timeline);
        let request = |frame: GotoFrame, scene: Option<&str>, as2| GotoRequest {
            frame,
            scene: scene.map(Into::into),
            as2,
        };
        let go = |frame, scene, as2, current| {
            resolve_goto(&ranges, &labels, current, &request(frame, scene, as2))
        };
        use GotoFrame::{Label, Number};
        assert_eq!(go(Number(1.), Some("Main"), false, 0), Ok(Some(5)));
        assert_eq!(
            go(Number(2.), None, false, 6),
            Ok(Some(6)),
            "AS3 numbers are scene-relative"
        );
        assert_eq!(
            go(Number(2.), None, true, 6),
            Ok(Some(1)),
            "AS2 numbers are absolute"
        );
        assert_eq!(
            go(Label("Main".into()), Some("Main"), false, 0).unwrap_err(),
            "Frame label 'Main' does not exist in scene 'Main'."
        );
        assert_eq!(
            go(Label("middle".into()), Some("Main"), false, 0),
            Ok(Some(6))
        );
        assert_eq!(
            go(Label("middle".into()), None, false, 0),
            Ok(Some(6)),
            "timeline-wide fallback"
        );
        assert_eq!(
            go(Label("2".into()), Some("main"), true, 0),
            Ok(Some(6)),
            "AS2 scene names fold ASCII case"
        );
        assert_eq!(
            go(Label("MIDDLE".into()), Some("Main"), true, 0),
            Ok(Some(6))
        );
        assert_eq!(
            go(Label("start".into()), Some("Main"), true, 0),
            Ok(None),
            "AS2 missing label is a no-op"
        );
        assert_eq!(
            go(Number(4.), Some("Main"), false, 0).unwrap_err(),
            "Frame must be between 1 and 3 in scene 'Main'."
        );
        let missing = go(Number(1.), Some("Outro"), false, 0).unwrap_err();
        assert_eq!(
            missing,
            "Scene 'Outro' was not found. Available scenes: 'Intro', 'Main'."
        );
        assert!(
            go(Number(1.), Some("Outro"), true, 0).is_err(),
            "AS2 unknown scenes fail too"
        );
        assert_eq!(
            go(Number(0.), None, true, 0),
            Ok(None),
            "AS2 non-positive numeric goto is a no-op"
        );
        assert_eq!(
            go(Number(99.), Some("Main"), true, 0),
            Ok(Some(7)),
            "AS2 numeric goto clamps to the end of the target range"
        );
        assert_eq!(
            go(Number(2.9), None, true, 0),
            Ok(Some(1)),
            "AS2 fractional numeric goto truncates toward zero"
        );
        assert_eq!(scene_step(&ranges, 2, 1), Some(5));
        assert_eq!(scene_step(&ranges, 6, 1), None);
        assert_eq!(scene_step(&ranges, 6, -1), Some(0));
        assert_eq!(scene_step(&ranges, 0, -1), None);
        let metadata = scene_metadata(&ranges, &labels);
        assert_eq!(
            metadata[1].labels,
            vec![FrameLabel::new("middle".into(), 2)]
        );
        assert_eq!(metadata[0].labels.len(), 2);
    }

    #[test]
    fn flatten_scenes_preserves_scene_local_time_for_synced_layers() {
        let rect = |frame: u32| Element {
            id: "dot".into(),
            name: "dot".into(),
            transform: Transform {
                x: frame as f64 * 10.0,
                ..Default::default()
            },
            kind: ElementKind::Rectangle {
                width: 10.0,
                height: 10.0,
                fill: [0, 0, 0, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Default::default()
        };
        let mut p = Project::blank();
        p.symbols[0].name = "Scene 1".into();
        p.symbols[0].timeline.frame_count = 3;
        let mut child = p.symbols[0].clone();
        child.id = "child".into();
        child.name = "Child".into();
        child.kind = SymbolKind::MovieClip;
        child.timeline = Timeline {
            frame_count: 10,
            layers: vec![layer(
                "child-layer",
                (0..10)
                    .map(|f| Keyframe {
                        frame: f,
                        elements: vec![rect(f)],
                        ..Default::default()
                    })
                    .collect(),
            )],
            scripts: vec![],
            guides: vec![],
        };
        let mut scene = p.symbols[0].clone();
        scene.id = "scene2".into();
        scene.name = "Scene 2".into();
        let instance = Element {
            id: "instance".into(),
            kind: ElementKind::Instance {
                symbol_id: "child".into(),
                playback: InstancePlayback::Independent,
            },
            ..Default::default()
        };
        let delayed = Element {
            id: "delayed".into(),
            transform: Transform {
                y: 50.0,
                ..Default::default()
            },
            kind: ElementKind::Instance {
                symbol_id: "child".into(),
                playback: InstancePlayback::Loop,
            },
            ..Default::default()
        };
        let mut sync = layer(
            "scene2-layer",
            vec![Keyframe {
                frame: 0,
                elements: vec![instance],
                ..Default::default()
            }],
        );
        sync.properties.sync_timeline = true;
        let mut sync_delayed = layer(
            "scene2-delayed",
            vec![
                key(0, ""),
                Keyframe {
                    frame: 2,
                    elements: vec![delayed],
                    ..Default::default()
                },
            ],
        );
        sync_delayed.properties.sync_timeline = true;
        scene.timeline = Timeline {
            frame_count: 6,
            layers: vec![sync, sync_delayed],
            scripts: vec![],
            guides: vec![],
        };
        p.scenes = vec![p.root.clone(), scene.id.clone()];
        p.symbols.push(scene);
        p.symbols.push(child);
        p.upgrade_format_for_features();
        p.validate().unwrap();

        let (flat, ranges) = flatten_scenes_with_ranges(&p);
        flat.validate().unwrap();
        for f in 0..6 {
            let authored = evaluate(&p, "scene2", f);
            let flattened = evaluate(&flat, &flat.root, ranges[1].start + f);
            assert_eq!(authored.len(), flattened.len(), "frame {f} item count");
            for (a, b) in authored.iter().zip(flattened.iter()) {
                assert_eq!(
                    a.transform, b.transform,
                    "scene2 frame {f} transform mismatch"
                );
            }
        }
    }

    #[test]
    fn flatten_scenes_cow_borrows_single_scene_and_clones_multi_scene() {
        let mut p = Project::blank();
        assert!(p.scenes.is_empty());
        let (cow_empty, ranges_empty) = flatten_scenes_cow(&p);
        assert!(matches!(cow_empty, std::borrow::Cow::Borrowed(_)));
        assert!(ranges_empty.is_empty());

        p.scenes = vec![p.root.clone()];
        let (cow_one, ranges_one) = flatten_scenes_cow(&p);
        assert!(matches!(cow_one, std::borrow::Cow::Borrowed(_)));
        assert_eq!(ranges_one.len(), 1);

        let multi = two_scenes();
        let (cow_multi, ranges_multi) = flatten_scenes_cow(&multi);
        assert!(matches!(cow_multi, std::borrow::Cow::Owned(_)));
        assert_eq!(ranges_multi.len(), 2);
    }

    #[test]
    fn flatten_scenes_preserves_and_remaps_frame_script_layer_ids() {
        let mut p = two_scenes();
        let s1_id = p.scenes[0].clone();
        let s2_id = p.scenes[1].clone();
        p.symbol_mut(&s1_id).unwrap().timeline.layers.push(Layer {
            id: "s1-actions-layer".into(),
            name: "Actions".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        });
        p.symbol_mut(&s1_id).unwrap().timeline.scripts = vec![FrameScript {
            layer: Some("s1-actions-layer".into()),
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "trace('s1');".into(),
            },
        }];
        p.symbol_mut(&s2_id).unwrap().timeline.layers.push(Layer {
            id: "s2-actions-layer".into(),
            name: "Actions".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        });
        p.symbol_mut(&s2_id).unwrap().timeline.scripts = vec![FrameScript {
            layer: Some("s2-actions-layer".into()),
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "trace('s2');".into(),
            },
        }];
        p.upgrade_format_for_features();
        p.validate().unwrap();

        let (flat, ranges) = flatten_scenes_with_ranges(&p);
        flat.validate().unwrap();
        let root = flat.symbol(&flat.root).unwrap();
        assert_eq!(root.timeline.scripts.len(), 2);
        assert_eq!(
            root.timeline.scripts[0].layer.as_deref(),
            Some("s1-actions-layer")
        );
        assert_eq!(
            root.timeline.scripts[1].layer.as_deref(),
            Some("s2-actions-layer")
        );
        assert_eq!(root.timeline.scripts[1].frame, ranges[1].start);

        // Also verify colliding layer IDs across scenes remap the owning script layer ID.
        p.symbol_mut(&s2_id)
            .unwrap()
            .timeline
            .layers
            .last_mut()
            .unwrap()
            .id = "s1-actions-layer".into();
        p.symbol_mut(&s2_id).unwrap().timeline.scripts[0].layer = Some("s1-actions-layer".into());
        let (flat_dup, _) = flatten_scenes_with_ranges(&p);
        flat_dup.validate().unwrap();
        let dup_root = flat_dup.symbol(&flat_dup.root).unwrap();
        let remapped = dup_root.timeline.scripts[1]
            .layer
            .as_deref()
            .expect("remapped script layer");
        assert_ne!(remapped, "s1-actions-layer");
        assert!(dup_root.timeline.layers.iter().any(|l| l.id == remapped));
    }
}
