//! Validate the graph that is actually compiled. A SWF has one flattened
//! root and non-recursive dictionary definitions for the library symbols.

use super::*;

pub(super) fn check(project: &Project, report: &mut FlaCompatibilityReport) {
    use crate::fla_preflight::FlaFeatureCategory::{
        AnimationAndRigging, DocumentSettings, SymbolsAndLibrary,
    };
    use crate::fla_preflight::FlaFeatureDisposition::Blocking;

    if project.symbol(&project.root).is_none() {
        report.push(
            "swf_missing_root",
            DocumentSettings,
            Blocking,
            "project.root",
            format!("The root timeline '{}' does not exist.", project.root),
        );
    }
    let mut scene_ids = HashSet::new();
    let mut frames = 0u64;
    for (index, id) in project.scenes.iter().enumerate() {
        if (index == 0 && id != &project.root)
            || !scene_ids.insert(id.as_str())
            || !project
                .symbol(id)
                .is_some_and(|s| s.kind == SymbolKind::MovieClip)
        {
            report.push(
                "swf_invalid_scene",
                DocumentSettings,
                Blocking,
                format!("project.scenes[{index}]"),
                format!("Invalid scene '{id}'. List each MovieClip scene once, starting with the root timeline."),
            );
        } else if let Some(scene) = project.symbol(id) {
            frames += u64::from(scene.timeline.frame_count);
        }
    }
    if project.scenes.len() > 1 && frames > u64::from(u16::MAX) {
        report.push(
            "swf_flattened_scene_frame_limit",
            AnimationAndRigging,
            Blocking,
            "project.scenes",
            format!("Flattened scenes need {frames} frames. SWF declares at most 65535 frames."),
        );
    }
    scene_ids.insert(&project.root);
    let mut resource_ids = HashSet::new();
    for resource in &project.resources {
        if !resource_ids.insert(&resource.id) {
            report.push(
                "swf_duplicate_resource_id",
                SymbolsAndLibrary,
                Blocking,
                format!("resource:{}", resource.id),
                "Duplicate resource ID. Each bitmap, sound and linked file needs its own resource ID.",
            );
        }
    }
    let mut by_id = HashMap::new();
    for symbol in &project.symbols {
        let location = format!("symbol:{}", symbol.name);
        if by_id.insert(symbol.id.as_str(), symbol).is_some() {
            report.push(
                "swf_duplicate_symbol_id",
                SymbolsAndLibrary,
                Blocking,
                &location,
                format!(
                    "Duplicate symbol ID '{}'. Assign each library symbol a unique ID.",
                    symbol.id
                ),
            );
        }
        let count = symbol.timeline.frame_count;
        if !(1..=u32::from(u16::MAX)).contains(&count) {
            report.push(
                "swf_timeline_frame_limit",
                AnimationAndRigging,
                Blocking,
                &location,
                format!("Timeline has {count} frames. SWF requires between 1 and 65535."),
            );
        }
        for script in &symbol.timeline.scripts {
            if script.frame >= count {
                report.push(
                    "swf_frame_script_out_of_range",
                    FlaCompatibilityCategory::Scripts,
                    Blocking,
                    format!("{location}:frame[{}].script", script.frame),
                    format!("Frame script is outside the {count}-frame timeline."),
                );
            }
        }
        for layer in &symbol.timeline.layers {
            // Frame labels belong to the timeline, including labels on
            // hidden and guide layers that do not place artwork.
            for key in layer
                .keyframes
                .iter()
                .filter(|key| key.is_navigable_label())
            {
                if key.label.contains('\0') {
                    report.push(
                        "swf_invalid_frame_label",
                        AnimationAndRigging,
                        Blocking,
                        format!("{location}:layer:{}:frame[{}]", layer.name, key.frame),
                        "Remove NUL characters from this SWF frame label.",
                    );
                }
            }
            if !layer_emitted(layer) {
                continue;
            }
            if layer.keyframes.last().is_some_and(|key| key.frame >= count)
                || layer
                    .keyframes
                    .windows(2)
                    .any(|pair| pair[0].frame >= pair[1].frame)
            {
                report.push("swf_invalid_keyframe_order", AnimationAndRigging, Blocking,
                    format!("{location}:layer:{}", layer.name),
                    format!("Keyframes must be in strictly increasing order within the {count}-frame timeline."));
            }
        }
    }
    // Stop before flattening, iterating frame ranges or descending into
    // unbounded input. The dictionary compiler requires children first.
    if report.has_blocking() {
        return;
    }
    let mut seen = HashMap::new();
    for symbol in &project.symbols {
        if let Err(message) = depth(symbol, &by_id, &scene_ids, &mut seen, 0) {
            report.push(
                "swf_symbol_dependency",
                SymbolsAndLibrary,
                Blocking,
                format!("symbol:{}", symbol.name),
                message,
            );
            break;
        }
    }
}

fn depth<'a>(
    symbol: &'a Symbol,
    by_id: &HashMap<&str, &'a Symbol>,
    scenes: &HashSet<&str>,
    seen: &mut HashMap<&'a str, Option<usize>>,
    level: usize,
) -> Result<usize, String> {
    // Match the core evaluator's supported nesting depth.
    const MAX_DEPTH: usize = 64;
    if let Some(depth) = seen.get(symbol.id.as_str()) {
        return depth.ok_or_else(|| format!("Cyclic symbol reference through '{}'.", symbol.name));
    }
    if level > MAX_DEPTH {
        return Err(format!("Symbol nesting exceeds {MAX_DEPTH} levels."));
    }
    seen.insert(&symbol.id, None);
    let mut longest = 0;
    for layer in &symbol.timeline.layers {
        if !layer_emitted(layer) {
            continue;
        }
        for element in layer.keyframes.iter().flat_map(|k| &k.elements) {
            let ElementKind::Instance { symbol_id, .. } = &element.kind else {
                continue;
            };
            if scenes.contains(symbol_id.as_str()) {
                return Err(format!(
                    "Scene '{symbol_id}' cannot be a library instance. Convert it to a separate symbol before publishing."
                ));
            }
            if let Some(child) = by_id.get(symbol_id.as_str()) {
                longest = longest.max(1 + depth(child, by_id, scenes, seen, level + 1)?);
                if longest > MAX_DEPTH {
                    return Err(format!("Symbol nesting exceeds {MAX_DEPTH} levels."));
                }
            }
        }
    }
    seen.insert(&symbol.id, Some(longest));
    Ok(longest)
}
