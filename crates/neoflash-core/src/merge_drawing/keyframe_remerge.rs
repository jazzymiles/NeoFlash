use super::*;

pub(super) fn has_normalized_merge_part_kind(el: &Element) -> bool {
    if !el.merge {
        return false;
    }
    let (ElementKind::Path {
        commands,
        stroke_width,
        ..
    }
    | ElementKind::PaintedPath {
        commands,
        stroke_width,
        ..
    }) = &el.kind
    else {
        return false;
    };
    if commands.is_empty() {
        return false;
    }
    let has_fill = extract_fill_paint(&el.kind).is_some();
    let has_stroke = extract_stroke_paint(&el.kind).is_some();
    if has_fill && !has_stroke && *stroke_width == 0.0 {
        return true;
    }
    if !has_fill && has_stroke {
        let move_tos = commands
            .iter()
            .filter(|c| matches!(c, PathCommand::MoveTo { .. }))
            .count();
        return move_tos <= 1;
    }
    false
}

pub(super) fn is_already_normalized_merge_part(el: &Element) -> bool {
    is_identity_transform(&el.transform) && has_normalized_merge_part_kind(el)
}

pub(super) fn ensure_existing_merge_normalized(elements: &mut Vec<Element>) {
    if elements
        .iter()
        .all(|el| !el.merge || is_already_normalized_merge_part(el))
    {
        return;
    }
    let mut normalized = Vec::with_capacity(elements.len());
    for el in elements.drain(..) {
        if !el.merge || is_already_normalized_merge_part(&el) {
            normalized.push(el);
            continue;
        }
        if let Some((fill_opt, stroke_els)) = decompose_element_to_merge_parts(&el) {
            if let Some(f) = fill_opt {
                normalized.push(f);
            }
            normalized.extend(stroke_els);
        } else {
            normalized.push(el);
        }
    }
    *elements = normalized;
}

/// Apply a newly drawn shape (`new_element`) in Merge Drawing mode to the keyframe's `elements`,
/// performing planar fill union/difference, stroke slicing of fills, and stroke intersection
/// splitting against existing `merge == true` elements on the keyframe.
///
/// Returns the IDs of the newly created Merge element(s).
pub fn apply_merge_shape_to_keyframe(elements: &mut Vec<Element>, new_element: Element) -> Vec<Id> {
    apply_merge_shape_to_keyframe_inner(elements, new_element, false, false)
}

pub(super) fn apply_merge_shape_to_keyframe_inner(
    elements: &mut Vec<Element>,
    new_element: Element,
    already_dissolved: bool,
    already_normalized: bool,
) -> Vec<Id> {
    if !already_normalized {
        ensure_existing_merge_normalized(elements);
    }
    let Some((mut new_fill_opt, new_strokes)) = decompose_element_to_merge_parts(&new_element)
    else {
        let id = new_element.id.clone();
        elements.push(new_element);
        return vec![id];
    };

    let has_own_stroke = !new_strokes.is_empty();
    let mut created_ids = Vec::new();

    // 1. Fill interaction against existing Merge elements.
    if let Some(mut new_fill) = new_fill_opt.take() {
        let Some((mut new_cmds, mut new_rule)) = element_world_commands(&new_fill) else {
            return Vec::new();
        };
        let mut new_rings = flatten_closed_rings(&new_cmds);
        let new_paint = extract_fill_paint(&new_fill.kind);

        if !new_rings.is_empty()
            && let Some(new_fp) = &new_paint
        {
            // Dissolve internal overlaps of compound / Brush strokes up front so the stroke
            // stores and tests only its clean exterior boundary and holes.
            if new_rings.len() > 1 && !already_dissolved {
                let dissolved = dissolve_rings_to_islands(&new_rings, new_rule);
                if !dissolved.is_empty() {
                    new_cmds = dissolved.into_iter().flatten().collect();
                    new_rule = FillRule::NonZero;
                    new_rings = flatten_closed_rings(&new_cmds);
                }
            }
            let new_bbox_opt = rings_bounds(&new_rings);
            let mut cached_trim_fill: Option<PreparedMergeRings> = None;
            let mut pending_union_rings: Vec<Vec<[f64; 2]>> = Vec::new();

            let mut next_elements = Vec::with_capacity(elements.len() + 2);
            for existing in elements.drain(..) {
                if !existing.merge {
                    next_elements.push(existing);
                    continue;
                }
                let Some(new_bbox) = new_bbox_opt else {
                    next_elements.push(existing);
                    continue;
                };
                if is_merge_fill(&existing) {
                    let Some(ex_fast_bbox) = element_fast_world_bounds(&existing) else {
                        next_elements.push(existing);
                        continue;
                    };
                    if !bounds_overlap(ex_fast_bbox, new_bbox, SNAP_EPS * 2.0) {
                        next_elements.push(existing);
                        continue;
                    }
                    let Some((ex_cmds, ex_rule)) = element_world_commands(&existing) else {
                        next_elements.push(existing);
                        continue;
                    };
                    let ex_rings = flatten_closed_rings(&ex_cmds);
                    let Some(ex_bbox) = rings_bounds(&ex_rings) else {
                        next_elements.push(existing);
                        continue;
                    };
                    if !bounds_overlap(ex_bbox, new_bbox, SNAP_EPS * 2.0) {
                        next_elements.push(existing);
                        continue;
                    }
                    let prepared_fill = cached_trim_fill
                        .get_or_insert_with(|| PreparedMergeRings::new(&new_rings, new_rule));
                    if !rings_interact_with_prepared(
                        &ex_rings,
                        ex_rule,
                        ex_bbox,
                        &prepared_fill.segments,
                        &prepared_fill.segment_bvh,
                        &prepared_fill.fill,
                    ) {
                        next_elements.push(existing);
                        continue;
                    }
                    let same_paint = extract_fill_paint(&existing.kind).as_ref() == Some(new_fp);
                    if !has_own_stroke && same_paint {
                        if ex_rule == FillRule::NonZero {
                            pending_union_rings.extend(ex_rings);
                        } else {
                            for island in dissolve_rings_to_islands(&ex_rings, ex_rule) {
                                pending_union_rings.extend(flatten_closed_rings(&island));
                            }
                        }
                        continue;
                    }
                    // Different colour (or separated by new shape's outline stroke): subtract
                    // `new_fill` from `existing`.
                    let local_new_rings =
                        prepared_fill.rings_overlapping(&new_rings, ex_bbox, SNAP_EPS * 4.0);
                    let Some(local_new_bbox) = rings_bounds(&local_new_rings) else {
                        next_elements.push(existing);
                        continue;
                    };
                    let (mut diff, interacted) = boolean_rings_with_interaction(
                        &ex_rings,
                        ex_rule,
                        &local_new_rings,
                        new_rule,
                        BooleanOp::Difference,
                    );
                    if !interacted {
                        next_elements.push(existing);
                        continue;
                    }
                    let extends_outside_new = ex_bbox.0[0] < local_new_bbox.0[0] - SNAP_EPS * 8.0
                        || ex_bbox.0[1] < local_new_bbox.0[1] - SNAP_EPS * 8.0
                        || ex_bbox.1[0] > local_new_bbox.1[0] + SNAP_EPS * 8.0
                        || ex_bbox.1[1] > local_new_bbox.1[1] + SNAP_EPS * 8.0;
                    if diff.is_empty() && extends_outside_new {
                        diff = boolean_rings_full(
                            &ex_rings,
                            ex_rule,
                            &local_new_rings,
                            new_rule,
                            BooleanOp::Difference,
                        )
                        .0;
                        if diff.is_empty() {
                            next_elements.push(existing);
                            continue;
                        }
                    }
                    if let Some(ex_fp) = extract_fill_paint(&existing.kind) {
                        for (idx, piece_cmds) in diff.into_iter().enumerate() {
                            let piece_id = if idx == 0 {
                                existing.id.clone()
                            } else {
                                new_id("element")
                            };
                            next_elements.push(build_fill_element(
                                &existing,
                                piece_id,
                                piece_cmds,
                                FillRule::NonZero,
                                &ex_fp,
                                true,
                            ));
                        }
                    }
                } else if is_merge_stroke(&existing) {
                    let Some(ex_fast_bbox) = element_fast_world_bounds(&existing) else {
                        next_elements.push(existing);
                        continue;
                    };
                    if !bounds_overlap(ex_fast_bbox, new_bbox, SNAP_EPS * 2.0) {
                        next_elements.push(existing);
                        continue;
                    }
                    let Some((ex_cmds, _)) = element_world_commands(&existing) else {
                        next_elements.push(existing);
                        continue;
                    };
                    let polylines = flatten_stroke_polylines(&ex_cmds);
                    let Some(sp) = extract_stroke_paint(&existing.kind) else {
                        next_elements.push(existing);
                        continue;
                    };
                    let prepared_fill = cached_trim_fill
                        .get_or_insert_with(|| PreparedMergeRings::new(&new_rings, new_rule));
                    let mut piece_idx = 0usize;
                    for poly in polylines {
                        for trimmed in trim_polyline_inside_prepared_fill(
                            &poly,
                            &prepared_fill.segments,
                            &prepared_fill.segment_bvh,
                            &prepared_fill.fill,
                        ) {
                            let cmds = polyline_to_commands(&trimmed);
                            if cmds.len() >= 2 {
                                let piece_id = if piece_idx == 0 {
                                    existing.id.clone()
                                } else {
                                    new_id("element")
                                };
                                piece_idx += 1;
                                next_elements.push(build_stroke_element(
                                    &existing, piece_id, cmds, &sp, true,
                                ));
                            }
                        }
                    }
                } else {
                    next_elements.push(existing);
                }
            }
            if !pending_union_rings.is_empty() {
                let (unioned, _) = boolean_rings_with_interaction(
                    &pending_union_rings,
                    FillRule::NonZero,
                    &new_rings,
                    new_rule,
                    BooleanOp::Union,
                );
                if !unioned.is_empty() {
                    new_cmds = unioned.into_iter().flatten().collect();
                    new_rule = FillRule::NonZero;
                }
            }
            *elements = next_elements;
            new_fill = build_fill_element(
                &new_fill,
                new_fill.id.clone(),
                new_cmds,
                new_rule,
                new_fp,
                true,
            );
            created_ids.push(new_fill.id.clone());
            elements.push(new_fill);
        }
    }

    // 2. Stroke interaction against existing Merge fills and strokes.
    if !new_strokes.is_empty() {
        let own_fill_id = created_ids.first().cloned();
        let mut stroke_polylines_all = Vec::new();
        for ns in &new_strokes {
            if let Some((cmds, _)) = element_world_commands(ns) {
                stroke_polylines_all.extend(flatten_stroke_polylines(&cmds));
            }
        }
        let new_stroke_segs = polylines_to_segments(&stroke_polylines_all);
        let new_strokes_bbox = segments_bounds(&new_stroke_segs);

        // 2a. Slice any existing Merge fills crossed by the new stroke(s).
        if !stroke_polylines_all.is_empty()
            && let Some(strokes_bbox) = new_strokes_bbox
        {
            let mut next_elements = Vec::with_capacity(elements.len() + 2);
            for existing in elements.drain(..) {
                if !existing.merge
                    || !is_merge_fill(&existing)
                    || own_fill_id.as_deref() == Some(existing.id.as_str())
                {
                    next_elements.push(existing);
                    continue;
                }
                let Some(ex_fast_bbox) = element_fast_world_bounds(&existing) else {
                    next_elements.push(existing);
                    continue;
                };
                if !bounds_overlap(ex_fast_bbox, strokes_bbox, SNAP_EPS * 2.0) {
                    next_elements.push(existing);
                    continue;
                }
                let Some((ex_cmds, ex_rule)) = element_world_commands(&existing) else {
                    next_elements.push(existing);
                    continue;
                };
                let ex_rings = flatten_closed_rings(&ex_cmds);
                let sliced =
                    slice_fill_rings_with_polylines(&ex_rings, ex_rule, &stroke_polylines_all);
                if sliced.len() <= 1 {
                    next_elements.push(existing);
                } else if let Some(ex_fp) = extract_fill_paint(&existing.kind) {
                    for (idx, piece_cmds) in sliced.into_iter().enumerate() {
                        let piece_id = if idx == 0 {
                            existing.id.clone()
                        } else {
                            new_id("element")
                        };
                        next_elements.push(build_fill_element(
                            &existing,
                            piece_id,
                            piece_cmds,
                            FillRule::NonZero,
                            &ex_fp,
                            true,
                        ));
                    }
                }
            }
            *elements = next_elements;
        }

        // 2b. Split existing Merge strokes at intersections with the new stroke(s), and split
        // the new stroke(s) at intersections with existing Merge strokes & fill boundaries.
        let mut existing_stroke_segs: Vec<([f64; 2], [f64; 2])> = Vec::new();
        let mut existing_fill_segs: Vec<([f64; 2], [f64; 2])> = Vec::new();

        let mut next_elements = Vec::with_capacity(elements.len() + new_strokes.len());
        for existing in elements.drain(..) {
            if !existing.merge {
                next_elements.push(existing);
                continue;
            }
            let overlaps_new_strokes = new_strokes_bbox
                .zip(element_fast_world_bounds(&existing))
                .is_some_and(|(sb, eb)| bounds_overlap(eb, sb, SNAP_EPS * 2.0));
            if !overlaps_new_strokes {
                next_elements.push(existing);
                continue;
            }
            if is_merge_fill(&existing) {
                if own_fill_id.as_deref() != Some(existing.id.as_str())
                    && let Some((ex_cmds, ex_rule)) = element_world_commands(&existing)
                {
                    let rings = flatten_closed_rings(&ex_cmds);
                    existing_fill_segs.extend(fill_boundary_segments(&rings, ex_rule));
                }
                next_elements.push(existing);
            } else if is_merge_stroke(&existing) {
                let Some((ex_cmds, _)) = element_world_commands(&existing) else {
                    next_elements.push(existing);
                    continue;
                };
                let polys = flatten_stroke_polylines(&ex_cmds);
                existing_stroke_segs.extend(polylines_to_segments(&polys));
                let Some(sp) = extract_stroke_paint(&existing.kind) else {
                    next_elements.push(existing);
                    continue;
                };
                let mut piece_idx = 0usize;
                for poly in polys {
                    for piece in split_polyline_with_segments(&poly, &new_stroke_segs, false) {
                        let cmds = polyline_to_commands(&piece);
                        if cmds.len() >= 2 {
                            let piece_id = if piece_idx == 0 {
                                existing.id.clone()
                            } else {
                                new_id("element")
                            };
                            piece_idx += 1;
                            next_elements
                                .push(build_stroke_element(&existing, piece_id, cmds, &sp, true));
                        }
                    }
                }
            } else {
                next_elements.push(existing);
            }
        }
        *elements = next_elements;

        for ns in new_strokes {
            let Some((ns_cmds, _)) = element_world_commands(&ns) else {
                continue;
            };
            let Some(sp) = extract_stroke_paint(&ns.kind) else {
                continue;
            };
            let polys = flatten_stroke_polylines(&ns_cmds);
            let mut piece_idx = 0usize;
            for poly in polys {
                let poly_bbox = ring_bounds(&poly);
                let mut cutters: Vec<([f64; 2], [f64; 2])> = existing_stroke_segs
                    .iter()
                    .copied()
                    .filter(|&(a, b)| {
                        poly_bbox.is_some_and(|pb| {
                            bounds_overlap(
                                pb,
                                (
                                    [a[0].min(b[0]), a[1].min(b[1])],
                                    [a[0].max(b[0]), a[1].max(b[1])],
                                ),
                                SNAP_EPS * 2.0,
                            )
                        })
                    })
                    .collect();
                cutters.extend(existing_fill_segs.iter().copied().filter(|&(a, b)| {
                    poly_bbox.is_some_and(|pb| {
                        bounds_overlap(
                            pb,
                            (
                                [a[0].min(b[0]), a[1].min(b[1])],
                                [a[0].max(b[0]), a[1].max(b[1])],
                            ),
                            SNAP_EPS * 2.0,
                        )
                    }) && !segment_lies_on_polyline((a, b), &poly)
                }));
                for piece in split_polyline_with_segments(&poly, &cutters, true) {
                    let cmds = polyline_to_commands(&piece);
                    if cmds.len() >= 2 {
                        let piece_id = if piece_idx == 0 {
                            ns.id.clone()
                        } else {
                            new_id("element")
                        };
                        piece_idx += 1;
                        created_ids.push(piece_id.clone());
                        elements.push(build_stroke_element(&ns, piece_id, cmds, &sp, true));
                    }
                }
            }
        }
    }

    created_ids
}

/// Re-apply Merge Drawing planar interactions after existing Merge-mode elements (`moved_ids`)
/// have been moved or transformed on the stage.
pub fn remerge_moved_elements_in_keyframe(
    elements: &mut Vec<Element>,
    moved_ids: &[Id],
) -> Vec<Id> {
    if moved_ids.is_empty() {
        return Vec::new();
    }
    let moved_set: std::collections::HashSet<&str> = moved_ids.iter().map(String::as_str).collect();
    let original_moved_ids: Vec<Id> = elements
        .iter()
        .filter(|element| element.merge && moved_set.contains(element.id.as_str()))
        .map(|element| element.id.clone())
        .collect();
    if original_moved_ids.is_empty() {
        return Vec::new();
    }

    // Merge mutates several existing shapes while it works. Keep the operation atomic: a geometry
    // limit or malformed path must leave the already-moved artwork intact instead of deleting the
    // selected elements (the former unbounded batch did exactly that above the flattening budget).
    let before = elements.clone();
    if let Some(ids) = remerge_moved_elements_inner(elements, &moved_set) {
        ids
    } else {
        *elements = before;
        original_moved_ids
    }
}

type Bounds2d = ([f64; 2], [f64; 2]);

pub(super) fn batch_flattened_info(commands: &[PathCommand]) -> Option<(Bounds2d, usize)> {
    let rings = flatten_closed_rings(commands);
    if rings.is_empty() || rings.iter().any(|ring| signed_ring_area(ring) <= 0.0) {
        return None;
    }
    let bbox = rings_bounds(&rings)?;
    // Concatenating NonZero paths is a union only when every candidate contributes non-negative
    // winding everywhere. Strictly positive rings prove that cheaply. Any hole, clockwise shell,
    // or degenerate contour takes the exact sequential path; containment alone is insufficient
    // because two overlapping negative rings can create negative winding that a later positive
    // candidate would cancel.
    let pts = rings
        .iter()
        .try_fold(0usize, |total, ring| total.checked_add(ring.len()))?;
    Some((bbox, pts))
}

/// Bake a Stage transform once so the existing normalized-fill batch can actually accept real
/// drag results. Merge fills are already planar parts; an affine transform preserves that fact.
pub(super) fn bake_batchable_moved_fill(element: Element) -> Element {
    if is_already_normalized_merge_part(&element)
        || !has_normalized_merge_part_kind(&element)
        || !is_merge_fill(&element)
    {
        return element;
    }
    if let Some((Some(fill), strokes)) = decompose_element_to_merge_parts(&element)
        && strokes.is_empty()
    {
        return fill;
    }
    element
}

/// Compatibility for a temporary compound cutter. The compound output is removed after it updates
/// other paint, so authored IDs and names may differ; presentation and dormant paint state must
/// still agree because they affect that one-pass interaction.
pub(super) fn merge_fill_batch_compatible(template: &Element, candidate: &Element) -> bool {
    // Filters, object scripts and accessibility operate at element boundaries; even identical
    // values on two disconnected shapes are not equivalent to one combined display object.
    let has_default_presentation = |element: &Element| {
        element.transform == Transform::default()
            && element.scripts.is_empty()
            && element.accessibility.is_none()
            && element.visible
            && !element.cache_as_bitmap
            && element.blend_mode.is_normal()
            && element.filters.is_empty()
    };
    if !has_default_presentation(template) || !has_default_presentation(candidate) {
        return false;
    }
    match (&template.kind, &candidate.kind) {
        (
            ElementKind::Path {
                fill_rule: template_rule,
                fill: template_fill,
                stroke: template_stroke,
                stroke_width: template_stroke_width,
                ..
            },
            ElementKind::Path {
                fill_rule: candidate_rule,
                fill: candidate_fill,
                stroke: candidate_stroke,
                stroke_width: candidate_stroke_width,
                ..
            },
        ) => {
            template_rule == candidate_rule
                && template_fill == candidate_fill
                && template_stroke == candidate_stroke
                && template_stroke_width == candidate_stroke_width
        }
        (
            ElementKind::PaintedPath {
                fill_rule: template_rule,
                fill: template_fill,
                stroke: template_stroke,
                fill_gradient: template_fill_gradient,
                stroke_gradient: template_stroke_gradient,
                stroke_width: template_stroke_width,
                ..
            },
            ElementKind::PaintedPath {
                fill_rule: candidate_rule,
                fill: candidate_fill,
                stroke: candidate_stroke,
                fill_gradient: candidate_fill_gradient,
                stroke_gradient: candidate_stroke_gradient,
                stroke_width: candidate_stroke_width,
                ..
            },
        ) => {
            template_rule == candidate_rule
                && template_fill == candidate_fill
                && template_stroke == candidate_stroke
                && template_fill_gradient == candidate_fill_gradient
                && template_stroke_gradient == candidate_stroke_gradient
                && template_stroke_width == candidate_stroke_width
        }
        _ => false,
    }
}

const SLOT_SENTINEL_PREFIX: &str = "\0__nf_slot_";

fn make_slot_sentinel(slot_idx: usize) -> Element {
    Element {
        id: format!("{SLOT_SENTINEL_PREFIX}{slot_idx}"),
        merge: false,
        ..Element::default()
    }
}

fn parse_slot_sentinel(el: &Element) -> Option<usize> {
    (!el.merge)
        .then(|| el.id.strip_prefix(SLOT_SENTINEL_PREFIX))
        .flatten()
        .and_then(|s| s.parse::<usize>().ok())
}

/// Apply one or more already-normalized moved elements sequentially against `elements` while
/// restricting frame scans to stationary `merge == true` elements inside the transitive AABB
/// closure of `items` (`ED-20`). Preserves exact back-to-front z-order and fragment IDs.
fn apply_remerged_elements_localized(
    elements: &mut Vec<Element>,
    items: Vec<Element>,
) -> Option<(Vec<Vec<Id>>, Vec<Element>)> {
    if items.is_empty() {
        return Some((Vec::new(), Vec::new()));
    }
    let mut union_bbox: Option<([f64; 2], [f64; 2])> = None;
    let mut all_have_bounds = true;
    for el in &items {
        if let Some(b) = element_fast_world_bounds(el) {
            union_bbox = Some(match union_bbox {
                Some(acc) => (
                    [acc.0[0].min(b.0[0]), acc.0[1].min(b.0[1])],
                    [acc.1[0].max(b.1[0]), acc.1[1].max(b.1[1])],
                ),
                None => b,
            });
        } else {
            all_have_bounds = false;
            break;
        }
    }

    if !all_have_bounds || elements.len() <= 64 {
        let sentinel = make_slot_sentinel(0);
        elements.push(sentinel);
        let mut created_per_item = Vec::with_capacity(items.len());
        for element in items {
            let already_dissolved = is_already_normalized_merge_part(&element)
                && matches!(
                    element_world_commands(&element),
                    Some((_, FillRule::NonZero))
                );
            let ids =
                apply_merge_shape_to_keyframe_inner(elements, element, already_dissolved, true);
            if ids.is_empty() {
                return None;
            }
            created_per_item.push(ids);
        }
        let split_pos = elements
            .iter()
            .position(|el| parse_slot_sentinel(el) == Some(0))?;
        let mut tail: Vec<Element> = elements.drain(split_pos..).collect();
        tail.remove(0);
        return Some((created_per_item, tail));
    }

    let mut active_bbox = union_bbox.unwrap();
    let pad = SNAP_EPS * 4.0;
    let stat_bounds: Vec<Option<([f64; 2], [f64; 2])>> = elements
        .iter()
        .map(|el| {
            if el.merge {
                element_fast_world_bounds(el)
            } else {
                None
            }
        })
        .collect();
    let mut stat_boxes = Vec::new();
    let mut box_to_elem = Vec::new();
    for (idx, b_opt) in stat_bounds.iter().enumerate() {
        if let Some(b) = *b_opt {
            stat_boxes.push(b);
            box_to_elem.push(idx);
        }
    }
    let stat_bvh = SegmentBvh::from_segments(&stat_boxes);
    let mut included = vec![false; elements.len()];
    let mut extracted_indices = Vec::new();
    loop {
        let mut grew = false;
        for box_idx in stat_bvh.bounds_overlap_indices(&stat_boxes, active_bbox, pad) {
            let elem_idx = box_to_elem[box_idx];
            if !included[elem_idx] {
                included[elem_idx] = true;
                extracted_indices.push(elem_idx);
                let b = stat_boxes[box_idx];
                let next_min = [active_bbox.0[0].min(b.0[0]), active_bbox.0[1].min(b.0[1])];
                let next_max = [active_bbox.1[0].max(b.1[0]), active_bbox.1[1].max(b.1[1])];
                if next_min != active_bbox.0 || next_max != active_bbox.1 {
                    active_bbox = (next_min, next_max);
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    extracted_indices.sort_unstable();

    let mut slots: Vec<Option<Element>> = std::mem::take(elements).into_iter().map(Some).collect();
    let mut local_elements = Vec::with_capacity(extracted_indices.len() * 2 + items.len() + 2);
    for (slot_pos, &elem_idx) in extracted_indices.iter().enumerate() {
        if let Some(el) = slots[elem_idx].take() {
            local_elements.push(el);
            local_elements.push(make_slot_sentinel(slot_pos));
        }
    }
    if extracted_indices.is_empty() {
        local_elements.push(make_slot_sentinel(0));
    }

    let mut created_per_item = Vec::with_capacity(items.len());
    for element in items {
        let already_dissolved = is_already_normalized_merge_part(&element)
            && matches!(
                element_world_commands(&element),
                Some((_, FillRule::NonZero))
            );
        let ids = apply_merge_shape_to_keyframe_inner(
            &mut local_elements,
            element,
            already_dissolved,
            true,
        );
        if ids.is_empty() {
            return None;
        }
        created_per_item.push(ids);
    }

    let mut slot_replacements: Vec<Vec<Element>> = vec![Vec::new(); extracted_indices.len().max(1)];
    let mut current_bucket: Vec<Element> = Vec::new();
    for el in local_elements {
        if let Some(slot_pos) = parse_slot_sentinel(&el) {
            slot_replacements[slot_pos] = std::mem::take(&mut current_bucket);
        } else {
            current_bucket.push(el);
        }
    }
    let surviving_tail = current_bucket;

    let mut rebuilt = Vec::with_capacity(slots.len() + 4);
    let mut slot_cursor = 0usize;
    for (idx, opt_el) in slots.into_iter().enumerate() {
        if let Some(untouched) = opt_el {
            rebuilt.push(untouched);
        } else {
            debug_assert_eq!(extracted_indices[slot_cursor], idx);
            rebuilt.append(&mut slot_replacements[slot_cursor]);
            slot_cursor += 1;
        }
    }
    *elements = rebuilt;
    Some((created_per_item, surviving_tail))
}

pub(super) fn remerge_moved_elements_inner(
    elements: &mut Vec<Element>,
    moved_set: &std::collections::HashSet<&str>,
) -> Option<Vec<Id>> {
    let mut moved = Vec::new();
    let mut remaining = Vec::with_capacity(elements.len());
    for el in elements.drain(..) {
        if el.merge && moved_set.contains(el.id.as_str()) {
            moved.push(bake_batchable_moved_fill(el));
        } else {
            remaining.push(el);
        }
    }
    *elements = remaining;
    if moved.is_empty() {
        return Some(Vec::new());
    }
    // The first exact application would normalize these parts too. Doing it once up front makes
    // the same-paint interaction preflight match the subsequent compound pass without changing
    // the atomic outer transaction.
    ensure_existing_merge_normalized(elements);
    let batch_same_paint = moved.len() > 16;
    let mut result_ids = Vec::new();
    let mut idx = 0;
    while idx < moved.len() {
        if batch_same_paint
            && is_already_normalized_merge_part(&moved[idx])
            && is_merge_fill(&moved[idx])
            && let Some(fp) = extract_fill_paint(&moved[idx].kind)
            && let Some((first_cmds, FillRule::NonZero)) = element_world_commands(&moved[idx])
            && first_cmds.len() <= REMERGE_BATCH_MAX_COMMANDS
            && let Some((first_bbox, mut combined_points)) = batch_flattened_info(&first_cmds)
            && combined_points <= REMERGE_BATCH_MAX_POINTS
        {
            let mut per_item_cmds: Vec<Vec<PathCommand>> = vec![first_cmds];
            let mut moved_boxes: Vec<([f64; 2], [f64; 2])> = vec![first_bbox];
            let mut combined_cmd_len = per_item_cmds[0].len();
            let mut end = idx + 1;
            while end < moved.len() {
                if !is_already_normalized_merge_part(&moved[end])
                    || !is_merge_fill(&moved[end])
                    || extract_fill_paint(&moved[end].kind).as_ref() != Some(&fp)
                    || !merge_fill_batch_compatible(&moved[idx], &moved[end])
                {
                    break;
                }
                let Some((cmds, FillRule::NonZero)) = element_world_commands(&moved[end]) else {
                    break;
                };
                let Some((bbox, points)) = batch_flattened_info(&cmds) else {
                    break;
                };
                if combined_cmd_len.saturating_add(cmds.len()) > REMERGE_BATCH_MAX_COMMANDS
                    || combined_points.saturating_add(points) > REMERGE_BATCH_MAX_POINTS
                {
                    break;
                }
                combined_cmd_len += cmds.len();
                combined_points += points;
                per_item_cmds.push(cmds);
                moved_boxes.push(bbox);
                end += 1;
            }
            let batch_len = end - idx;
            if batch_len > 1 {
                let pad = SNAP_EPS * 2.0;
                let moved_bvh = SegmentBvh::from_segments(&moved_boxes);
                let mut same_paint_stat_boxes = Vec::new();
                for ex in elements.iter() {
                    if is_merge_fill(ex)
                        && extract_fill_paint(&ex.kind).as_ref() == Some(&fp)
                        && let Some(b) = element_fast_world_bounds(ex)
                    {
                        same_paint_stat_boxes.push(b);
                    }
                }
                let stat_bvh = SegmentBvh::from_segments(&same_paint_stat_boxes);

                // Partition batch items into `needs_exact` (transitively overlapping any
                // same-paint stationary fill or another moved fill in `idx..end`) vs disjoint
                // non-unioning items (`ED-20`).
                let mut needs_exact = vec![false; batch_len];
                let mut stat_visited = vec![false; same_paint_stat_boxes.len()];
                let mut queue_moved: std::collections::VecDeque<usize> =
                    std::collections::VecDeque::new();
                let mut queue_stat: std::collections::VecDeque<usize> =
                    std::collections::VecDeque::new();

                for (s_idx, &s_box) in same_paint_stat_boxes.iter().enumerate() {
                    let hits = moved_bvh.bounds_overlap_indices(&moved_boxes, s_box, pad);
                    if !hits.is_empty() {
                        stat_visited[s_idx] = true;
                        queue_stat.push_back(s_idx);
                        for k in hits {
                            if !needs_exact[k] {
                                needs_exact[k] = true;
                                queue_moved.push_back(k);
                            }
                        }
                    }
                }
                for (k, &m_box) in moved_boxes.iter().enumerate() {
                    let hits = moved_bvh.bounds_overlap_indices(&moved_boxes, m_box, pad);
                    if hits.iter().any(|&other| other != k) && !needs_exact[k] {
                        needs_exact[k] = true;
                        queue_moved.push_back(k);
                    }
                }
                while !queue_moved.is_empty() || !queue_stat.is_empty() {
                    while let Some(k) = queue_moved.pop_front() {
                        let m_box = moved_boxes[k];
                        for other_k in moved_bvh.bounds_overlap_indices(&moved_boxes, m_box, pad) {
                            if !needs_exact[other_k] {
                                needs_exact[other_k] = true;
                                queue_moved.push_back(other_k);
                            }
                        }
                        for s_idx in
                            stat_bvh.bounds_overlap_indices(&same_paint_stat_boxes, m_box, pad)
                        {
                            if !stat_visited[s_idx] {
                                stat_visited[s_idx] = true;
                                queue_stat.push_back(s_idx);
                            }
                        }
                    }
                    while let Some(s_idx) = queue_stat.pop_front() {
                        let s_box = same_paint_stat_boxes[s_idx];
                        for k in moved_bvh.bounds_overlap_indices(&moved_boxes, s_box, pad) {
                            if !needs_exact[k] {
                                needs_exact[k] = true;
                                queue_moved.push_back(k);
                            }
                        }
                        for other_s in
                            stat_bvh.bounds_overlap_indices(&same_paint_stat_boxes, s_box, pad)
                        {
                            if !stat_visited[other_s] {
                                stat_visited[other_s] = true;
                                queue_stat.push_back(other_s);
                            }
                        }
                    }
                }

                let exact_count = needs_exact.iter().filter(|&&b| b).count();
                let non_exact_count = batch_len - exact_count;

                if exact_count == 0 {
                    let combined_cmds: Vec<PathCommand> =
                        per_item_cmds.into_iter().flatten().collect();
                    let batched = build_fill_element(
                        &moved[idx],
                        moved[idx].id.clone(),
                        combined_cmds,
                        FillRule::NonZero,
                        &fp,
                        true,
                    );
                    let compound_id = batched.id.clone();
                    let ids = apply_merge_shape_to_keyframe_inner(elements, batched, true, true);
                    if ids.len() != 1 || ids[0] != compound_id {
                        return None;
                    }
                    let compound_position = elements
                        .iter()
                        .rposition(|element| element.id == compound_id)?;
                    elements.remove(compound_position);
                    for element in &mut moved[idx..end] {
                        let element = std::mem::take(element);
                        result_ids.push(element.id.clone());
                        elements.push(element);
                    }
                    idx = end;
                    continue;
                }

                if non_exact_count >= 2 {
                    let first_non_exact = needs_exact.iter().position(|&b| !b).unwrap();
                    let mut non_exact_cmds = Vec::new();
                    for (k, cmds) in per_item_cmds.into_iter().enumerate() {
                        if !needs_exact[k] {
                            non_exact_cmds.extend(cmds);
                        }
                    }
                    let cutter_tpl = &moved[idx + first_non_exact];
                    let compound_id = format!("\0__nf_compound_{idx}");
                    let batched = build_fill_element(
                        cutter_tpl,
                        compound_id.clone(),
                        non_exact_cmds,
                        FillRule::NonZero,
                        &fp,
                        true,
                    );
                    let ids = apply_merge_shape_to_keyframe_inner(elements, batched, true, true);
                    if ids.len() != 1 || ids[0] != compound_id {
                        return None;
                    }
                    let compound_position = elements
                        .iter()
                        .rposition(|element| element.id == compound_id)?;
                    elements.remove(compound_position);

                    let mut exact_items = Vec::with_capacity(exact_count);
                    for k in 0..batch_len {
                        if needs_exact[k] {
                            exact_items.push(std::mem::take(&mut moved[idx + k]));
                        }
                    }
                    let (exact_created, exact_tail) =
                        apply_remerged_elements_localized(elements, exact_items)?;
                    let mut surviving_by_id: std::collections::HashMap<Id, Element> = exact_tail
                        .into_iter()
                        .map(|el| (el.id.clone(), el))
                        .collect();
                    let mut exact_iter = exact_created.into_iter();
                    for k in 0..batch_len {
                        if !needs_exact[k] {
                            let element = std::mem::take(&mut moved[idx + k]);
                            result_ids.push(element.id.clone());
                            elements.push(element);
                        } else if let Some(c_ids) = exact_iter.next() {
                            for cid in c_ids {
                                if let Some(surviving) = surviving_by_id.remove(&cid) {
                                    elements.push(surviving);
                                }
                                result_ids.push(cid);
                            }
                        }
                    }
                    idx = end;
                    continue;
                }

                // Mostly/all interacting batch: run exact localized remerge.
                let batch_items: Vec<Element> =
                    moved[idx..end].iter_mut().map(std::mem::take).collect();
                let (created_lists, tail) =
                    apply_remerged_elements_localized(elements, batch_items)?;
                for c_ids in created_lists {
                    result_ids.extend(c_ids);
                }
                elements.extend(tail);
                idx = end;
                continue;
            }
        }
        let element = std::mem::take(&mut moved[idx]);
        let (created_lists, tail) = apply_remerged_elements_localized(elements, vec![element])?;
        for c_ids in created_lists {
            result_ids.extend(c_ids);
        }
        elements.extend(tail);
        idx += 1;
    }
    Some(result_ids)
}

/// Find all Merge-mode stroke IDs on `elements` that lie along or touch the boundary of the
/// Merge-mode fill `fill_id` (used when double-clicking a Merge fill on stage).
pub fn merge_fill_adjacent_stroke_ids(elements: &[Element], fill_id: &str) -> Vec<Id> {
    let Some(fill_el) = elements
        .iter()
        .find(|e| e.id == fill_id && is_merge_fill(e))
    else {
        return Vec::new();
    };
    let Some((fill_cmds, fill_rule)) = element_world_commands(fill_el) else {
        return Vec::new();
    };
    let fill_rings = flatten_closed_rings(&fill_cmds);
    let fill_segs = fill_boundary_segments(&fill_rings, fill_rule);
    if fill_segs.is_empty() {
        return Vec::new();
    }
    let Some(fill_bbox) = segments_bounds(&fill_segs) else {
        return Vec::new();
    };
    let fill_bvh = SegmentBvh::from_segments(&fill_segs);

    let mut result = vec![fill_id.to_string()];
    for el in elements {
        if !is_merge_stroke(el) {
            continue;
        }
        let Some(el_bbox) = element_fast_world_bounds(el) else {
            continue;
        };
        if !bounds_overlap(el_bbox, fill_bbox, ADJACENT_TOL) {
            continue;
        }
        let Some((s_cmds, _)) = element_world_commands(el) else {
            continue;
        };
        let polys = flatten_stroke_polylines(&s_cmds);
        let touches = polys.iter().any(|poly| {
            poly.iter()
                .all(|&pt| fill_bvh.any_within_distance(&fill_segs, pt, ADJACENT_TOL))
        });
        if touches {
            result.push(el.id.clone());
        }
    }
    result
}

/// Find all Merge-mode stroke IDs on `elements` of the same stroke color/gradient connected to
/// `stroke_id` by shared endpoints (used when double-clicking a Merge stroke on stage).
pub fn merge_connected_stroke_ids(elements: &[Element], stroke_id: &str) -> Vec<Id> {
    let Some(target_paint) = elements
        .iter()
        .find(|el| el.id == stroke_id && is_merge_stroke(el))
        .and_then(|el| extract_stroke_paint(&el.kind))
        .map(|sp| (sp.color, sp.gradient))
    else {
        return Vec::new();
    };
    let mut strokes: Vec<(Id, Vec<[f64; 2]>)> = Vec::new();
    for el in elements {
        if !is_merge_stroke(el) {
            continue;
        }
        let Some(sp) = extract_stroke_paint(&el.kind) else {
            continue;
        };
        if (sp.color, sp.gradient) != target_paint {
            continue;
        }
        let Some((cmds, _)) = element_world_commands(el) else {
            continue;
        };
        let mut endpoints = Vec::new();
        for poly in flatten_stroke_polylines(&cmds) {
            if let (Some(&first), Some(&last)) = (poly.first(), poly.last()) {
                endpoints.push(first);
                endpoints.push(last);
            }
        }
        strokes.push((el.id.clone(), endpoints));
    }

    let Some(start_idx) = strokes.iter().position(|(id, _)| id == stroke_id) else {
        return Vec::new();
    };
    let inv_cell = 1.0 / ADJACENT_TOL;
    let mut cell_grid: std::collections::HashMap<(i64, i64), Vec<usize>> =
        std::collections::HashMap::with_capacity(strokes.len() * 2);
    for (s_idx, (_, endpoints)) in strokes.iter().enumerate() {
        for &pt in endpoints {
            let cell = (
                (pt[0] * inv_cell).floor() as i64,
                (pt[1] * inv_cell).floor() as i64,
            );
            let bucket = cell_grid.entry(cell).or_default();
            if bucket.last().copied() != Some(s_idx) {
                bucket.push(s_idx);
            }
        }
    }

    let mut visited = vec![false; strokes.len()];
    visited[start_idx] = true;
    let mut queue = std::collections::VecDeque::from([start_idx]);
    let mut result = Vec::with_capacity(strokes.len());
    let mut neighbors = Vec::new();
    let tol_sq = ADJACENT_TOL * ADJACENT_TOL;

    while let Some(curr) = queue.pop_front() {
        result.push(strokes[curr].0.clone());
        neighbors.clear();
        for &a in &strokes[curr].1 {
            let gx = (a[0] * inv_cell).floor() as i64;
            let gy = (a[1] * inv_cell).floor() as i64;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(bucket) = cell_grid.get(&(gx + dx, gy + dy)) {
                        for &other in bucket {
                            if !visited[other]
                                && strokes[other].1.iter().any(|&b| dist_sq(a, b) <= tol_sq)
                            {
                                neighbors.push(other);
                            }
                        }
                    }
                }
            }
        }
        neighbors.sort_unstable();
        neighbors.dedup();
        for &other in &neighbors {
            visited[other] = true;
            queue.push_back(other);
        }
    }
    result
}
