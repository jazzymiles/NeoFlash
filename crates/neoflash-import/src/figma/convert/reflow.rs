//! Auto Layout and constraint reflow pass for Figma documents and component overrides.

use super::*;

pub(super) fn master_uses_layout_or_constraints(node: &FigmaNode) -> bool {
    if node.auto_layout.layout_mode != FigmaLayoutMode::None {
        return true;
    }
    node.children.iter().any(|c| {
        c.auto_layout.constraint_h != FigmaConstraintH::Left
            || c.auto_layout.constraint_v != FigmaConstraintV::Top
            || c.auto_layout.layout_mode != FigmaLayoutMode::None
            || master_uses_layout_or_constraints(c)
    })
}

pub(super) fn set_node_rel_xy(node: &mut FigmaNode, nx: f64, ny: f64) {
    let sx = if nx.is_finite() {
        nx.clamp(-1e7, 1e7)
    } else {
        0.0
    };
    let sy = if ny.is_finite() {
        ny.clamp(-1e7, 1e7)
    } else {
        0.0
    };
    node.x = sx;
    node.y = sy;
    if let Some([a, b, c, d, _, _]) = node.relative_transform {
        node.relative_transform = Some([a, b, c, d, sx, sy]);
    } else if node.rotation_deg == 0.0 {
        node.relative_transform = Some([1.0, 0.0, 0.0, 1.0, sx, sy]);
    }
    node.auto_layout.has_explicit_position = true;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_child_constraints_for_parent_resize<M: MasterNodeRef>(
    child: &mut FigmaNode,
    old_pw: f64,
    old_ph: f64,
    new_pw: f64,
    new_ph: f64,
    masters: &HashMap<String, M>,
    ctx: &mut ReflowCtx,
    depth: usize,
) {
    if depth > 64 || ctx.remaining_steps == 0 {
        return;
    }
    ctx.remaining_steps -= 1;

    let dw = new_pw - old_pw;
    let dh = new_ph - old_ph;
    let mut nx = if child.x.is_finite() {
        child.x.clamp(-1e7, 1e7)
    } else {
        0.0
    };
    let mut ny = if child.y.is_finite() {
        child.y.clamp(-1e7, 1e7)
    } else {
        0.0
    };
    let mut nw = clamp_opt_dim(child.width, None, None);
    let mut nh = clamp_opt_dim(child.height, None, None);

    if dw.is_finite() && dw.abs() > 1e-4 {
        match child.auto_layout.constraint_h {
            FigmaConstraintH::Left => {}
            FigmaConstraintH::Right => nx += dw,
            FigmaConstraintH::LeftAndRight => {
                nw = clamp_opt_dim(
                    nw + dw,
                    child.auto_layout.min_width,
                    child.auto_layout.max_width,
                );
            }
            FigmaConstraintH::Center => nx += dw * 0.5,
            FigmaConstraintH::Scale => {
                if old_pw > 1e-6 && new_pw.is_finite() {
                    let sx = (new_pw / old_pw).clamp(0.0, 1e4);
                    nx *= sx;
                    nw = clamp_opt_dim(
                        nw * sx,
                        child.auto_layout.min_width,
                        child.auto_layout.max_width,
                    );
                }
            }
        }
    }
    if dh.is_finite() && dh.abs() > 1e-4 {
        match child.auto_layout.constraint_v {
            FigmaConstraintV::Top => {}
            FigmaConstraintV::Bottom => ny += dh,
            FigmaConstraintV::TopAndBottom => {
                nh = clamp_opt_dim(
                    nh + dh,
                    child.auto_layout.min_height,
                    child.auto_layout.max_height,
                );
            }
            FigmaConstraintV::Center => ny += dh * 0.5,
            FigmaConstraintV::Scale => {
                if old_ph > 1e-6 && new_ph.is_finite() {
                    let sy = (new_ph / old_ph).clamp(0.0, 1e4);
                    ny *= sy;
                    nh = clamp_opt_dim(
                        nh * sy,
                        child.auto_layout.min_height,
                        child.auto_layout.max_height,
                    );
                }
            }
        }
    }

    let size_changed = (nw - child.width).abs() > 1e-4 || (nh - child.height).abs() > 1e-4;
    let old_cw = child.width;
    let old_ch = child.height;
    set_node_rel_xy(child, nx, ny);
    child.width = nw;
    child.height = nh;

    if size_changed && depth < 64 && ctx.remaining_steps > 0 {
        child.auto_layout.has_explicit_size = true;
        if let Some(td) = &child.text
            && td.auto_resize == "HEIGHT"
            && (nw - old_cw).abs() > 1e-4
        {
            let (_, th) = measure_figma_text_intrinsic(td, Some(nw));
            child.height = clamp_opt_dim(
                th,
                child.auto_layout.min_height,
                child.auto_layout.max_height,
            );
        } else if child.auto_layout.layout_mode != FigmaLayoutMode::None {
            if (nw - old_cw).abs() > 1e-4
                && child.auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug
            {
                child.auto_layout.sizing_horizontal = FigmaLayoutSizing::Fixed;
            }
            if (nh - old_ch).abs() > 1e-4
                && child.auto_layout.sizing_vertical == FigmaLayoutSizing::Hug
            {
                child.auto_layout.sizing_vertical = FigmaLayoutSizing::Fixed;
            }
            let _ = reflow_figma_node_inner(child, masters, ctx, true, depth + 1);
        } else if !child.children.is_empty() {
            for grand in &mut child.children {
                if ctx.remaining_steps == 0 {
                    break;
                }
                apply_child_constraints_for_parent_resize(
                    grand,
                    old_cw,
                    old_ch,
                    nw,
                    nh,
                    masters,
                    ctx,
                    depth + 1,
                );
            }
        }
    }
}

pub(super) fn resize_container_to_dimensions<M: MasterNodeRef>(
    node: &mut FigmaNode,
    target_w: f64,
    target_h: f64,
    masters: &HashMap<String, M>,
    ctx: &mut ReflowCtx,
    depth: usize,
) {
    if depth > 64 || ctx.remaining_steps == 0 {
        return;
    }
    ctx.remaining_steps -= 1;

    let nw = clamp_opt_dim(
        target_w,
        node.auto_layout.min_width,
        node.auto_layout.max_width,
    );
    let nh = clamp_opt_dim(
        target_h,
        node.auto_layout.min_height,
        node.auto_layout.max_height,
    );
    let old_w = node.width;
    let old_h = node.height;
    if (nw - old_w).abs() <= 1e-4 && (nh - old_h).abs() <= 1e-4 {
        return;
    }
    node.width = nw;
    node.height = nh;
    node.auto_layout.has_explicit_size = true;

    if node.auto_layout.layout_mode != FigmaLayoutMode::None {
        if (nw - old_w).abs() > 1e-4 {
            node.auto_layout.sizing_horizontal = FigmaLayoutSizing::Fixed;
        }
        if (nh - old_h).abs() > 1e-4 {
            node.auto_layout.sizing_vertical = FigmaLayoutSizing::Fixed;
        }
        for child in &mut node.children {
            if ctx.remaining_steps == 0 {
                break;
            }
            if child.auto_layout.layout_positioning == FigmaLayoutPositioning::Absolute {
                apply_child_constraints_for_parent_resize(
                    child,
                    old_w,
                    old_h,
                    nw,
                    nh,
                    masters,
                    ctx,
                    depth + 1,
                );
            }
        }
        let _ = reflow_figma_node_inner(node, masters, ctx, true, depth + 1);
    } else {
        for child in &mut node.children {
            if ctx.remaining_steps == 0 {
                break;
            }
            apply_child_constraints_for_parent_resize(
                child,
                old_w,
                old_h,
                nw,
                nh,
                masters,
                ctx,
                depth + 1,
            );
        }
    }
}

pub(super) fn child_stroke_outset(child: &FigmaNode, include_strokes: bool) -> f64 {
    if !include_strokes || child.strokes.is_empty() {
        return 0.0;
    }
    let w = if let Some([bt, br, bb, bl]) = child.border_weights {
        bt.max(br).max(bb).max(bl)
    } else {
        child.stroke_weight
    };
    if !w.is_finite() || w <= 0.0 {
        return 0.0;
    }
    match child.auto_layout.stroke_align.as_str() {
        "OUTSIDE" => w,
        "CENTER" => w * 0.5,
        _ => 0.0,
    }
}

pub(super) fn parent_inside_border_pads(node: &FigmaNode) -> [f64; 4] {
    if !node.auto_layout.strokes_included_in_layout || node.strokes.is_empty() {
        return [0.0; 4];
    }
    let factor = match node.auto_layout.stroke_align.as_str() {
        "INSIDE" => 1.0,
        "CENTER" => 0.5,
        _ => 0.0,
    };
    if factor <= 0.0 {
        return [0.0; 4];
    }
    if let Some([bt, br, bb, bl]) = node.border_weights {
        [
            bt.max(0.0) * factor,
            br.max(0.0) * factor,
            bb.max(0.0) * factor,
            bl.max(0.0) * factor,
        ]
    } else {
        let w = node.stroke_weight.max(0.0) * factor;
        [w; 4]
    }
}

pub(super) fn child_fills_primary(child: &FigmaNode, is_row: bool) -> bool {
    let axis_sz = if is_row {
        child.auto_layout.sizing_horizontal
    } else {
        child.auto_layout.sizing_vertical
    };
    axis_sz == FigmaLayoutSizing::Fill || child.auto_layout.layout_grow >= 1.0
}

pub(super) fn child_fills_counter(child: &FigmaNode, is_row: bool) -> bool {
    let axis_sz = if is_row {
        child.auto_layout.sizing_vertical
    } else {
        child.auto_layout.sizing_horizontal
    };
    axis_sz == FigmaLayoutSizing::Fill || child.auto_layout.layout_align == "STRETCH"
}

pub(super) fn auto_layout_should_reflow(
    node: &FigmaNode,
    any_child_changed: bool,
    force: bool,
) -> bool {
    if force || any_child_changed {
        return true;
    }
    let is_row = node.auto_layout.layout_mode == FigmaLayoutMode::Horizontal;
    let primary_hug = if is_row {
        node.auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug
    } else {
        node.auto_layout.sizing_vertical == FigmaLayoutSizing::Hug
    };
    let counter_hug = if is_row {
        node.auto_layout.sizing_vertical == FigmaLayoutSizing::Hug
    } else {
        node.auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug
    };
    if (primary_hug || counter_hug) && !node.auto_layout.has_explicit_size {
        return true;
    }

    let flow: Vec<&FigmaNode> = node
        .children
        .iter()
        .filter(|c| c.visible && c.auto_layout.layout_positioning == FigmaLayoutPositioning::Auto)
        .collect();
    if flow.is_empty() {
        return primary_hug || counter_hug;
    }
    if flow.iter().any(|c| !c.auto_layout.has_explicit_position) {
        return true;
    }

    // Detect unpositioned `[0, 0]` children when layout offsets should place at least one child away from `[0, 0]`.
    let all_at_zero = flow.iter().all(|c| c.x.abs() <= 1e-4 && c.y.abs() <= 1e-4);
    if all_at_zero
        && (flow.len() >= 2
            || node.auto_layout.padding_left > 0.5
            || node.auto_layout.padding_top > 0.5
            || node.auto_layout.primary_axis_align_items != FigmaPrimaryAlign::Min
            || node.auto_layout.counter_axis_align_items != FigmaCounterAlign::Min)
    {
        return true;
    }

    // Detect unapplied `FILL`, `HUG`, `WRAP`, or min/max constraints on authored JSON/Kiwi nodes.
    let [bt, br, bb, bl] = parent_inside_border_pads(node);
    let pad_p = if is_row {
        node.auto_layout.padding_left + node.auto_layout.padding_right + bl + br
    } else {
        node.auto_layout.padding_top + node.auto_layout.padding_bottom + bt + bb
    };
    let pad_c = if is_row {
        node.auto_layout.padding_top + node.auto_layout.padding_bottom + bt + bb
    } else {
        node.auto_layout.padding_left + node.auto_layout.padding_right + bl + br
    };
    let parent_p = if is_row { node.width } else { node.height };
    let parent_c = if is_row { node.height } else { node.width };
    let avail_p = (parent_p - pad_p).max(0.0);
    let avail_c = (parent_c - pad_c).max(0.0);

    let sum_p: f64 = flow
        .iter()
        .map(|c| if is_row { c.width } else { c.height })
        .sum::<f64>()
        + (flow.len().saturating_sub(1) as f64) * node.auto_layout.item_spacing;
    let max_c: f64 = flow
        .iter()
        .map(|c| if is_row { c.height } else { c.width })
        .fold(0.0, f64::max);

    if node.auto_layout.layout_wrap == FigmaLayoutWrap::Wrap
        && !primary_hug
        && sum_p > avail_p + 2.0
    {
        let same_cross = flow.windows(2).all(|w| {
            let c0 = if is_row { w[0].y } else { w[0].x };
            let c1 = if is_row { w[1].y } else { w[1].x };
            (c0 - c1).abs() <= 1.0
        });
        if same_cross {
            return true;
        }
    }
    if node.auto_layout.layout_wrap == FigmaLayoutWrap::NoWrap {
        if primary_hug && (parent_p - (sum_p + pad_p)).abs() > 2.0 {
            return true;
        }
        if !primary_hug
            && flow.iter().any(|c| child_fills_primary(c, is_row))
            && (avail_p - sum_p).abs() > 2.0
        {
            return true;
        }
        if counter_hug && (parent_c - (max_c + pad_c)).abs() > 2.0 {
            return true;
        }
        if !counter_hug {
            for c in &flow {
                if child_fills_counter(c, is_row) {
                    let cc = if is_row { c.height } else { c.width };
                    if (cc - avail_c).abs() > 2.0 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub(super) fn collect_owned_masters(
    node: &FigmaNode,
    out: &mut HashMap<String, FigmaNode>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    if matches!(node.node_type.as_str(), "COMPONENT" | "SYMBOL")
        && !node.is_state_group
        && !out.contains_key(&node.id)
    {
        out.insert(node.id.clone(), node.clone());
    }
    for child in &node.children {
        collect_owned_masters(child, out, depth + 1);
    }
}

pub(super) fn reflow_figma_doc(doc: &mut FigmaDoc) {
    let mut ctx = ReflowCtx::new();
    // Pass 1: Reflow any Auto Layout inside master `COMPONENT` / `SYMBOL` definitions first.
    let mut seed_masters = HashMap::new();
    for page in &doc.pages {
        collect_owned_masters(page, &mut seed_masters, 0);
    }
    for page in &mut doc.pages {
        if ctx.remaining_steps == 0 {
            break;
        }
        reflow_masters_in_subtree(page, &seed_masters, &mut ctx, 0);
    }
    let mut masters = HashMap::new();
    for page in &doc.pages {
        collect_owned_masters(page, &mut masters, 0);
    }
    // Pass 2: Reflow all pages (sharing cycle guard + memo + step budget).
    ctx.remaining_steps = MAX_REFLOW_STEPS;
    ctx.visiting_masters.clear();
    for page in &mut doc.pages {
        let _ = reflow_figma_node_inner(page, &masters, &mut ctx, false, 0);
        apply_reverse_z_order_recursive(page, 0);
    }
}

pub(super) fn reflow_masters_in_subtree<M: MasterNodeRef>(
    node: &mut FigmaNode,
    masters: &HashMap<String, M>,
    ctx: &mut ReflowCtx,
    depth: usize,
) {
    if depth > 64 || ctx.remaining_steps == 0 {
        return;
    }
    if matches!(node.node_type.as_str(), "COMPONENT" | "SYMBOL") && !node.is_state_group {
        let mid = node.id.clone();
        if !ctx.visiting_masters.insert(mid.clone()) {
            return;
        }
        let _ = reflow_figma_node_inner(node, masters, ctx, false, depth);
        ctx.visiting_masters.remove(&mid);
        return;
    }
    for child in &mut node.children {
        if ctx.remaining_steps == 0 {
            break;
        }
        reflow_masters_in_subtree(child, masters, ctx, depth + 1);
    }
}

pub(super) fn apply_reverse_z_order_recursive(node: &mut FigmaNode, depth: usize) {
    if depth > 64 {
        return;
    }
    for child in &mut node.children {
        apply_reverse_z_order_recursive(child, depth + 1);
    }
    if node.auto_layout.layout_mode != FigmaLayoutMode::None
        && node.auto_layout.item_reverse_z_index
    {
        let flow_indices: Vec<usize> = node
            .children
            .iter()
            .enumerate()
            .filter(|(_, c)| c.auto_layout.layout_positioning == FigmaLayoutPositioning::Auto)
            .map(|(i, _)| i)
            .collect();
        let n = flow_indices.len();
        for k in 0..(n / 2) {
            node.children.swap(flow_indices[k], flow_indices[n - 1 - k]);
        }
        node.auto_layout.item_reverse_z_index = false;
    }
}

pub(super) fn reflow_figma_node_inner<M: MasterNodeRef>(
    node: &mut FigmaNode,
    masters: &HashMap<String, M>,
    ctx: &mut ReflowCtx,
    force_self: bool,
    depth: usize,
) -> bool {
    if depth > 64 || ctx.remaining_steps == 0 {
        return false;
    }
    ctx.remaining_steps -= 1;

    node.width = clamp_opt_dim(node.width, None, None);
    node.height = clamp_opt_dim(node.height, None, None);
    let old_self_w = node.width;
    let old_self_h = node.height;

    // 1. Intrinsic text measurement when a `TEXT` leaf has no explicit size (or was marked dirty by override).
    if let Some(td) = &node.text
        && !node.auto_layout.has_explicit_size
    {
        let (tw, th) = match td.auto_resize.as_str() {
            "HEIGHT" => measure_figma_text_intrinsic(td, Some(node.width.max(1.0))),
            "WIDTH_AND_HEIGHT" => measure_figma_text_intrinsic(td, None),
            _ => (node.width, node.height),
        };
        node.width = clamp_opt_dim(tw, node.auto_layout.min_width, node.auto_layout.max_width);
        node.height = clamp_opt_dim(th, node.auto_layout.min_height, node.auto_layout.max_height);
        node.auto_layout.has_explicit_size = true;
    }

    // 2. If `INSTANCE` has overrides without pre-baked `instance_text_layouts` and references a `HUG`
    //    Auto Layout master, update its intrinsic `HUG` dimensions (breaking cycles via `visiting_masters`,
    //    memoizing DAG nodes in `hug_memo`, and enforcing `remaining_steps`).
    if node.node_type == "INSTANCE"
        && !node.symbol_overrides.is_empty()
        && node.instance_text_layouts.is_empty()
        && let Some(cid) = node.component_id.clone()
        && !ctx.visiting_masters.contains(&cid)
        && let Some(master_entry) = masters.get(&cid)
    {
        let master = master_entry.as_figma_node();
        if master.auto_layout.layout_mode != FigmaLayoutMode::None {
            let hug_h = node.auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug
                || (!node.auto_layout.has_explicit_size
                    && master.auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug)
                || ((node.width - master.width).abs() < 0.5
                    && master.auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug);
            let hug_v = node.auto_layout.sizing_vertical == FigmaLayoutSizing::Hug
                || (!node.auto_layout.has_explicit_size
                    && master.auto_layout.sizing_vertical == FigmaLayoutSizing::Hug)
                || ((node.height - master.height).abs() < 0.5
                    && master.auto_layout.sizing_vertical == FigmaLayoutSizing::Hug);
            if hug_h || hug_v {
                let memo_key = hash_instance_overrides(&cid, node, false);
                let resolved_dims = if let Some(&cached) = ctx.hug_memo.get(&memo_key) {
                    Some(cached)
                } else if ctx.remaining_steps > 0 {
                    let mut spec = master.clone();
                    let mut any_ov = false;
                    for ov in &node.symbol_overrides {
                        if apply_override_at_path(&mut spec, &ov.guid_path, ov, true) {
                            any_ov = true;
                        }
                    }
                    if any_ov {
                        ctx.visiting_masters.insert(cid.clone());
                        let _ = reflow_figma_node_inner(&mut spec, masters, ctx, true, depth + 1);
                        ctx.visiting_masters.remove(&cid);
                        let dims = (spec.width, spec.height);
                        if ctx.remaining_steps > 0 && ctx.hug_memo.len() < 8_192 {
                            ctx.hug_memo.insert(memo_key, dims);
                        }
                        Some(dims)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((sw, sh)) = resolved_dims {
                    if hug_h {
                        node.width = clamp_opt_dim(
                            sw,
                            node.auto_layout.min_width,
                            node.auto_layout.max_width,
                        );
                    }
                    if hug_v {
                        node.height = clamp_opt_dim(
                            sh,
                            node.auto_layout.min_height,
                            node.auto_layout.max_height,
                        );
                    }
                }
            }
        }
    }

    // 3. Bottom-up recursive reflow of children first.
    let mut any_child_changed = false;
    for child in &mut node.children {
        if ctx.remaining_steps == 0 {
            break;
        }
        if reflow_figma_node_inner(child, masters, ctx, false, depth + 1) {
            any_child_changed = true;
        }
    }

    if node.auto_layout.layout_mode == FigmaLayoutMode::None {
        return (node.width - old_self_w).abs() > 1e-3 || (node.height - old_self_h).abs() > 1e-3;
    }

    if !auto_layout_should_reflow(node, any_child_changed, force_self) {
        return (node.width - old_self_w).abs() > 1e-3 || (node.height - old_self_h).abs() > 1e-3;
    }

    let is_row = node.auto_layout.layout_mode == FigmaLayoutMode::Horizontal;
    let include_strokes = node.auto_layout.strokes_included_in_layout;
    let [bt, br, bb, bl] = parent_inside_border_pads(node);
    let (pad_p_start, pad_p_end, pad_c_start, pad_c_end) = if is_row {
        (
            node.auto_layout.padding_left + bl,
            node.auto_layout.padding_right + br,
            node.auto_layout.padding_top + bt,
            node.auto_layout.padding_bottom + bb,
        )
    } else {
        (
            node.auto_layout.padding_top + bt,
            node.auto_layout.padding_bottom + bb,
            node.auto_layout.padding_left + bl,
            node.auto_layout.padding_right + br,
        )
    };
    let (primary_sizing, counter_sizing) = if is_row {
        (
            node.auto_layout.sizing_horizontal,
            node.auto_layout.sizing_vertical,
        )
    } else {
        (
            node.auto_layout.sizing_vertical,
            node.auto_layout.sizing_horizontal,
        )
    };
    let (min_p, max_p, min_c, max_c) = if is_row {
        (
            node.auto_layout.min_width,
            node.auto_layout.max_width,
            node.auto_layout.min_height,
            node.auto_layout.max_height,
        )
    } else {
        (
            node.auto_layout.min_height,
            node.auto_layout.max_height,
            node.auto_layout.min_width,
            node.auto_layout.max_width,
        )
    };

    let flow_indices: Vec<usize> = node
        .children
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.visible && c.auto_layout.layout_positioning == FigmaLayoutPositioning::Auto
        })
        .map(|(i, _)| i)
        .collect();

    if flow_indices.is_empty() {
        let mut new_p = if is_row { node.width } else { node.height };
        let mut new_c = if is_row { node.height } else { node.width };
        if primary_sizing == FigmaLayoutSizing::Hug {
            new_p = pad_p_start + pad_p_end;
        }
        if counter_sizing == FigmaLayoutSizing::Hug {
            new_c = pad_c_start + pad_c_end;
        }
        new_p = clamp_opt_dim(new_p, min_p, max_p);
        new_c = clamp_opt_dim(new_c, min_c, max_c);
        let (nw, nh) = if is_row {
            (new_p, new_c)
        } else {
            (new_c, new_p)
        };
        let prev_w = node.width;
        let prev_h = node.height;
        node.width = nw;
        node.height = nh;
        node.auto_layout.has_explicit_size = true;
        if (nw - prev_w).abs() > 1e-4 || (nh - prev_h).abs() > 1e-4 {
            for child in &mut node.children {
                if ctx.remaining_steps == 0 {
                    break;
                }
                if child.auto_layout.layout_positioning == FigmaLayoutPositioning::Absolute {
                    apply_child_constraints_for_parent_resize(
                        child,
                        prev_w,
                        prev_h,
                        nw,
                        nh,
                        masters,
                        ctx,
                        depth + 1,
                    );
                }
            }
        }
        return (node.width - old_self_w).abs() > 1e-3 || (node.height - old_self_h).abs() > 1e-3;
    }

    let gap_p = node.auto_layout.item_spacing;
    let gap_for_wrap =
        if node.auto_layout.primary_axis_align_items == FigmaPrimaryAlign::SpaceBetween {
            gap_p.max(0.0)
        } else {
            gap_p
        };

    // Base primary box size (including optional stroke outset) for line breaking.
    let child_p_bounds = |c: &FigmaNode| -> (Option<f64>, Option<f64>) {
        if is_row {
            (c.auto_layout.min_width, c.auto_layout.max_width)
        } else {
            (c.auto_layout.min_height, c.auto_layout.max_height)
        }
    };
    let child_c_bounds = |c: &FigmaNode| -> (Option<f64>, Option<f64>) {
        if is_row {
            (c.auto_layout.min_height, c.auto_layout.max_height)
        } else {
            (c.auto_layout.min_width, c.auto_layout.max_width)
        }
    };

    let mut base_p_box = vec![0.0_f64; node.children.len()];
    for &ci in &flow_indices {
        let c = &node.children[ci];
        let out = child_stroke_outset(c, include_strokes);
        let (lo, hi) = child_p_bounds(c);
        let raw = if is_row { c.width } else { c.height };
        let inner = if child_fills_primary(c, is_row)
            && node.auto_layout.layout_wrap == FigmaLayoutWrap::Wrap
        {
            clamp_opt_dim(lo.unwrap_or(raw), lo, hi)
        } else {
            clamp_opt_dim(raw, lo, hi)
        };
        base_p_box[ci] = (inner + 2.0 * out).max(0.0);
    }

    let authored_p = if is_row { node.width } else { node.height };
    let wrap_avail: Option<f64> = if node.auto_layout.layout_wrap == FigmaLayoutWrap::Wrap {
        if primary_sizing != FigmaLayoutSizing::Hug {
            let eff_p = clamp_opt_dim(authored_p, min_p, max_p);
            Some((eff_p - pad_p_start - pad_p_end).max(0.0))
        } else {
            max_p.map(|mp| (mp - pad_p_start - pad_p_end).max(0.0))
        }
    } else {
        None
    };

    let mut lines: Vec<Vec<usize>> = Vec::new();
    if let Some(limit_p) = wrap_avail {
        let mut cur_line: Vec<usize> = Vec::new();
        let mut cur_used = 0.0_f64;
        for &ci in &flow_indices {
            let b = base_p_box[ci];
            let next_used = if cur_line.is_empty() {
                b
            } else {
                cur_used + gap_for_wrap + b
            };
            if !cur_line.is_empty() && next_used > limit_p + 1e-4 {
                lines.push(cur_line);
                cur_line = vec![ci];
                cur_used = b;
            } else {
                cur_line.push(ci);
                cur_used = next_used;
            }
        }
        if !cur_line.is_empty() {
            lines.push(cur_line);
        }
    } else {
        lines.push(flow_indices.clone());
    }

    // Measure natural primary span across lines and resolve container primary dimension.
    let natural_max_line_p = lines
        .iter()
        .map(|line| {
            line.iter().map(|&ci| base_p_box[ci]).sum::<f64>()
                + (line.len().saturating_sub(1) as f64) * gap_p
        })
        .fold(0.0_f64, f64::max);

    let container_p = if primary_sizing == FigmaLayoutSizing::Hug {
        clamp_opt_dim(natural_max_line_p + pad_p_start + pad_p_end, min_p, max_p)
    } else {
        clamp_opt_dim(authored_p, min_p, max_p)
    };
    let avail_p = (container_p - pad_p_start - pad_p_end).max(0.0);

    // Resolve per-item primary sizes on each line (including `FILL` distribution with min/max clamping).
    let can_distribute_fill_p = primary_sizing != FigmaLayoutSizing::Hug
        || container_p > natural_max_line_p + pad_p_start + pad_p_end + 1e-4;
    let mut solved_p_box = base_p_box.clone();
    if can_distribute_fill_p {
        for line in &lines {
            let gaps_total = if node.auto_layout.primary_axis_align_items
                == FigmaPrimaryAlign::SpaceBetween
                && line.len() > 1
            {
                0.0
            } else {
                (line.len().saturating_sub(1) as f64) * gap_p
            };
            let mut frozen = vec![false; line.len()];
            let mut sizes = vec![0.0_f64; line.len()];
            for (k, &ci) in line.iter().enumerate() {
                if !child_fills_primary(&node.children[ci], is_row) {
                    frozen[k] = true;
                    sizes[k] = base_p_box[ci];
                }
            }
            for _ in 0..4 {
                let unfrozen_count = frozen.iter().filter(|&&f| !f).count();
                if unfrozen_count == 0 {
                    break;
                }
                let frozen_sum: f64 = sizes
                    .iter()
                    .zip(&frozen)
                    .filter(|(_, f)| **f)
                    .map(|(s, _)| *s)
                    .sum();
                let rem = (avail_p - gaps_total - frozen_sum).max(0.0);
                let share = rem / (unfrozen_count as f64);
                let mut any_clamped = false;
                for (k, &ci) in line.iter().enumerate() {
                    if frozen[k] {
                        continue;
                    }
                    let c = &node.children[ci];
                    let out = child_stroke_outset(c, include_strokes);
                    let (lo, hi) = child_p_bounds(c);
                    let target_inner = (share - 2.0 * out).max(0.0);
                    let clamped_inner = clamp_opt_dim(target_inner, lo, hi);
                    let clamped_box = clamped_inner + 2.0 * out;
                    sizes[k] = clamped_box;
                    if (clamped_inner - target_inner).abs() > 1e-4 {
                        frozen[k] = true;
                        any_clamped = true;
                    }
                }
                if !any_clamped {
                    break;
                }
            }
            for (k, &ci) in line.iter().enumerate() {
                solved_p_box[ci] = sizes[k];
            }
        }
    }

    // Apply primary widths first when `is_row`, so `HEIGHT`-wrapping text and nested `Wrap` frames
    // update their cross-axis height before we measure line heights!
    if is_row {
        for &ci in &flow_indices {
            if ctx.remaining_steps == 0 {
                break;
            }
            let out = child_stroke_outset(&node.children[ci], include_strokes);
            let new_w = (solved_p_box[ci] - 2.0 * out).max(0.0);
            if (new_w - node.children[ci].width).abs() > 1e-4 {
                let prev_cw = node.children[ci].width;
                let prev_ch = node.children[ci].height;
                node.children[ci].width = new_w;
                node.children[ci].auto_layout.has_explicit_size = true;
                if let Some(td) = &node.children[ci].text
                    && td.auto_resize == "HEIGHT"
                {
                    let (_, th) = measure_figma_text_intrinsic(td, Some(new_w));
                    node.children[ci].height = clamp_opt_dim(
                        th,
                        node.children[ci].auto_layout.min_height,
                        node.children[ci].auto_layout.max_height,
                    );
                } else if node.children[ci].auto_layout.layout_mode != FigmaLayoutMode::None {
                    if node.children[ci].auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug {
                        node.children[ci].auto_layout.sizing_horizontal = FigmaLayoutSizing::Fixed;
                    }
                    let _ = reflow_figma_node_inner(
                        &mut node.children[ci],
                        masters,
                        ctx,
                        true,
                        depth + 1,
                    );
                } else if !node.children[ci].children.is_empty() {
                    let c_children = &mut node.children[ci];
                    for grand in &mut c_children.children {
                        if ctx.remaining_steps == 0 {
                            break;
                        }
                        apply_child_constraints_for_parent_resize(
                            grand,
                            prev_cw,
                            prev_ch,
                            new_w,
                            prev_ch,
                            masters,
                            ctx,
                            depth + 1,
                        );
                    }
                }
            }
        }
    } else {
        for &ci in &flow_indices {
            if ctx.remaining_steps == 0 {
                break;
            }
            let out = child_stroke_outset(&node.children[ci], include_strokes);
            let new_h = (solved_p_box[ci] - 2.0 * out).max(0.0);
            if (new_h - node.children[ci].height).abs() > 1e-4 {
                let prev_cw = node.children[ci].width;
                let prev_ch = node.children[ci].height;
                node.children[ci].height = new_h;
                node.children[ci].auto_layout.has_explicit_size = true;
                if node.children[ci].auto_layout.layout_mode != FigmaLayoutMode::None {
                    if node.children[ci].auto_layout.sizing_vertical == FigmaLayoutSizing::Hug {
                        node.children[ci].auto_layout.sizing_vertical = FigmaLayoutSizing::Fixed;
                    }
                    let _ = reflow_figma_node_inner(
                        &mut node.children[ci],
                        masters,
                        ctx,
                        true,
                        depth + 1,
                    );
                } else if !node.children[ci].children.is_empty() {
                    let c_children = &mut node.children[ci];
                    for grand in &mut c_children.children {
                        if ctx.remaining_steps == 0 {
                            break;
                        }
                        apply_child_constraints_for_parent_resize(
                            grand,
                            prev_cw,
                            prev_ch,
                            prev_cw,
                            new_h,
                            masters,
                            ctx,
                            depth + 1,
                        );
                    }
                }
            }
        }
    }

    // Measure counter-axis line metrics (supporting `BASELINE` alignment in horizontal rows).
    let item_baseline = |c: &FigmaNode, box_h: f64| -> f64 {
        if let Some(td) = &c.text {
            let fs = td.font_size.clamp(1.0, 1024.0);
            let lh = td.line_height.unwrap_or(fs * 1.2).max(fs);
            ((lh - fs) * 0.5 + fs * 0.8).clamp(0.0, box_h)
        } else {
            box_h
        }
    };

    let mut line_cross_sizes = Vec::with_capacity(lines.len());
    let mut line_max_ascents = Vec::with_capacity(lines.len());
    for line in &lines {
        if is_row && node.auto_layout.counter_axis_align_items == FigmaCounterAlign::Baseline {
            let mut max_asc = 0.0_f64;
            let mut max_desc = 0.0_f64;
            for &ci in line {
                let c = &node.children[ci];
                let out = child_stroke_outset(c, include_strokes);
                let (lo, hi) = child_c_bounds(c);
                let bh = clamp_opt_dim(c.height, lo, hi) + 2.0 * out;
                let asc = item_baseline(c, bh);
                max_asc = max_asc.max(asc);
                max_desc = max_desc.max((bh - asc).max(0.0));
            }
            line_cross_sizes.push(max_asc + max_desc);
            line_max_ascents.push(max_asc);
        } else {
            let mut mc = 0.0_f64;
            for &ci in line {
                let c = &node.children[ci];
                let out = child_stroke_outset(c, include_strokes);
                let (lo, hi) = child_c_bounds(c);
                let raw_c = if is_row { c.height } else { c.width };
                mc = mc.max(clamp_opt_dim(raw_c, lo, hi) + 2.0 * out);
            }
            line_cross_sizes.push(mc);
            line_max_ascents.push(mc);
        }
    }

    let counter_gap = node
        .auto_layout
        .counter_axis_spacing
        .unwrap_or_else(|| gap_p.max(0.0));
    let sum_line_cross: f64 = line_cross_sizes.iter().sum();
    let total_lines_cross = sum_line_cross + (lines.len().saturating_sub(1) as f64) * counter_gap;

    let authored_c = if is_row { node.height } else { node.width };
    let mut container_c = if counter_sizing == FigmaLayoutSizing::Hug {
        clamp_opt_dim(total_lines_cross + pad_c_start + pad_c_end, min_c, max_c)
    } else {
        clamp_opt_dim(authored_c, min_c, max_c)
    };
    let mut avail_c = (container_c - pad_c_start - pad_c_end).max(0.0);

    // Stretch counter-axis `FILL` / `STRETCH` items; in Vertical layout (`!is_row`), stretching
    // a child's width may change its `HEIGHT` text or wrapped height, so re-evaluate primary if needed!
    let mut vertical_height_changed_after_stretch = false;
    for (li, line) in lines.iter().enumerate() {
        let stretch_target = if lines.len() == 1
            && (counter_sizing != FigmaLayoutSizing::Hug || avail_c > line_cross_sizes[li])
        {
            avail_c
        } else {
            line_cross_sizes[li]
        };
        for &ci in line {
            if ctx.remaining_steps == 0 {
                break;
            }
            if !child_fills_counter(&node.children[ci], is_row) {
                continue;
            }
            let out = child_stroke_outset(&node.children[ci], include_strokes);
            let (lo, hi) = child_c_bounds(&node.children[ci]);
            let new_inner_c = clamp_opt_dim((stretch_target - 2.0 * out).max(0.0), lo, hi);
            if is_row {
                if (new_inner_c - node.children[ci].height).abs() > 1e-4 {
                    let prev_cw = node.children[ci].width;
                    let prev_ch = node.children[ci].height;
                    node.children[ci].height = new_inner_c;
                    node.children[ci].auto_layout.has_explicit_size = true;
                    if node.children[ci].auto_layout.layout_mode != FigmaLayoutMode::None {
                        if node.children[ci].auto_layout.sizing_vertical == FigmaLayoutSizing::Hug {
                            node.children[ci].auto_layout.sizing_vertical =
                                FigmaLayoutSizing::Fixed;
                        }
                        let _ = reflow_figma_node_inner(
                            &mut node.children[ci],
                            masters,
                            ctx,
                            true,
                            depth + 1,
                        );
                    } else if !node.children[ci].children.is_empty() {
                        let c_children = &mut node.children[ci];
                        for grand in &mut c_children.children {
                            if ctx.remaining_steps == 0 {
                                break;
                            }
                            apply_child_constraints_for_parent_resize(
                                grand,
                                prev_cw,
                                prev_ch,
                                prev_cw,
                                new_inner_c,
                                masters,
                                ctx,
                                depth + 1,
                            );
                        }
                    }
                }
            } else if (new_inner_c - node.children[ci].width).abs() > 1e-4 {
                let prev_cw = node.children[ci].width;
                let prev_ch = node.children[ci].height;
                node.children[ci].width = new_inner_c;
                node.children[ci].auto_layout.has_explicit_size = true;
                if let Some(td) = &node.children[ci].text
                    && td.auto_resize == "HEIGHT"
                {
                    let (_, th) = measure_figma_text_intrinsic(td, Some(new_inner_c));
                    let nh = clamp_opt_dim(
                        th,
                        node.children[ci].auto_layout.min_height,
                        node.children[ci].auto_layout.max_height,
                    );
                    if !child_fills_primary(&node.children[ci], false) {
                        node.children[ci].height = nh;
                        solved_p_box[ci] = nh + 2.0 * out;
                        vertical_height_changed_after_stretch = true;
                    }
                } else if node.children[ci].auto_layout.layout_mode != FigmaLayoutMode::None {
                    if node.children[ci].auto_layout.sizing_horizontal == FigmaLayoutSizing::Hug {
                        node.children[ci].auto_layout.sizing_horizontal = FigmaLayoutSizing::Fixed;
                    }
                    let _ = reflow_figma_node_inner(
                        &mut node.children[ci],
                        masters,
                        ctx,
                        true,
                        depth + 1,
                    );
                    if !child_fills_primary(&node.children[ci], false) {
                        solved_p_box[ci] = node.children[ci].height + 2.0 * out;
                        vertical_height_changed_after_stretch = true;
                    }
                } else if !node.children[ci].children.is_empty() {
                    let c_children = &mut node.children[ci];
                    for grand in &mut c_children.children {
                        if ctx.remaining_steps == 0 {
                            break;
                        }
                        apply_child_constraints_for_parent_resize(
                            grand,
                            prev_cw,
                            prev_ch,
                            new_inner_c,
                            prev_ch,
                            masters,
                            ctx,
                            depth + 1,
                        );
                    }
                }
            }
        }
        line_cross_sizes[li] = line_cross_sizes[li].max(
            line.iter()
                .map(|&ci| {
                    let c = &node.children[ci];
                    let out = child_stroke_outset(c, include_strokes);
                    (if is_row { c.height } else { c.width }) + 2.0 * out
                })
                .fold(0.0_f64, f64::max),
        );
    }

    let mut final_container_p = container_p;
    if !is_row && vertical_height_changed_after_stretch && primary_sizing == FigmaLayoutSizing::Hug
    {
        let updated_line_p = lines
            .iter()
            .map(|line| {
                line.iter().map(|&ci| solved_p_box[ci]).sum::<f64>()
                    + (line.len().saturating_sub(1) as f64) * gap_p
            })
            .fold(0.0_f64, f64::max);
        final_container_p = clamp_opt_dim(updated_line_p + pad_p_start + pad_p_end, min_p, max_p);
    }
    if counter_sizing == FigmaLayoutSizing::Hug {
        let updated_sum_c: f64 = line_cross_sizes.iter().sum();
        let updated_tot_c = updated_sum_c + (lines.len().saturating_sub(1) as f64) * counter_gap;
        container_c = clamp_opt_dim(updated_tot_c + pad_c_start + pad_c_end, min_c, max_c);
        avail_c = (container_c - pad_c_start - pad_c_end).max(0.0);
    }
    let final_avail_p = (final_container_p - pad_p_start - pad_p_end).max(0.0);

    // Compute counter-axis starting coordinate for each line.
    let mut line_c_starts = Vec::with_capacity(lines.len());
    if lines.len() == 1 {
        let lc = line_cross_sizes[0];
        let start_c = match node.auto_layout.counter_axis_align_items {
            FigmaCounterAlign::Min | FigmaCounterAlign::Baseline => {
                if node.auto_layout.counter_axis_align_items == FigmaCounterAlign::Baseline
                    && counter_sizing != FigmaLayoutSizing::Hug
                {
                    pad_c_start + (avail_c - lc) * 0.5
                } else {
                    pad_c_start
                }
            }
            FigmaCounterAlign::Center => pad_c_start + (avail_c - lc) * 0.5,
            FigmaCounterAlign::Max => pad_c_start + (avail_c - lc),
        };
        line_c_starts.push((
            start_c,
            if counter_sizing == FigmaLayoutSizing::Hug {
                lc
            } else {
                lc.max(avail_c)
            },
        ));
    } else {
        let sum_lc: f64 = line_cross_sizes.iter().sum();
        let (mut cur_c, step_gap) = if node.auto_layout.counter_axis_align_content
            == FigmaCounterAlignContent::SpaceBetween
            && avail_c > sum_lc
        {
            (pad_c_start, (avail_c - sum_lc) / ((lines.len() - 1) as f64))
        } else {
            let block_h = sum_lc + ((lines.len() - 1) as f64) * counter_gap;
            let offset = match node.auto_layout.counter_axis_align_items {
                FigmaCounterAlign::Min | FigmaCounterAlign::Baseline => 0.0,
                FigmaCounterAlign::Center => (avail_c - block_h) * 0.5,
                FigmaCounterAlign::Max => avail_c - block_h,
            };
            (pad_c_start + offset, counter_gap)
        };
        for &lc in &line_cross_sizes {
            line_c_starts.push((cur_c, lc));
            cur_c += lc + step_gap;
        }
    }

    // Place every flow item on its line!
    for (li, line) in lines.iter().enumerate() {
        let (line_c0, line_span_c) = if lines.len() == 1 {
            // For single-line layout, items align directly within `avail_c` (except Baseline).
            if node.auto_layout.counter_axis_align_items == FigmaCounterAlign::Baseline {
                line_c_starts[0]
            } else {
                (pad_c_start, avail_c)
            }
        } else {
            line_c_starts[li]
        };
        let used_p: f64 = line.iter().map(|&ci| solved_p_box[ci]).sum();
        let (mut cur_p, step_p) = match node.auto_layout.primary_axis_align_items {
            FigmaPrimaryAlign::SpaceBetween
                if line.len() > 1 && primary_sizing != FigmaLayoutSizing::Hug =>
            {
                (
                    pad_p_start,
                    (final_avail_p - used_p) / ((line.len() - 1) as f64),
                )
            }
            FigmaPrimaryAlign::Center => {
                let tot = used_p + (line.len().saturating_sub(1) as f64) * gap_p;
                (pad_p_start + (final_avail_p - tot) * 0.5, gap_p)
            }
            FigmaPrimaryAlign::Max => {
                let tot = used_p + (line.len().saturating_sub(1) as f64) * gap_p;
                (pad_p_start + (final_avail_p - tot), gap_p)
            }
            _ => (pad_p_start, gap_p),
        };

        let max_asc = line_max_ascents[li];
        for &ci in line {
            let out = child_stroke_outset(&node.children[ci], include_strokes);
            let item_c_box = (if is_row {
                node.children[ci].height
            } else {
                node.children[ci].width
            }) + 2.0 * out;
            let align_self = node.children[ci].auto_layout.layout_align.as_str();
            let pos_c_box = match align_self {
                "MIN" | "STRETCH" => line_c0,
                "CENTER" => line_c0 + (line_span_c - item_c_box) * 0.5,
                "MAX" => line_c0 + (line_span_c - item_c_box),
                "BASELINE" if is_row => {
                    let asc = item_baseline(&node.children[ci], item_c_box);
                    line_c0 + (max_asc - asc)
                }
                _ => match node.auto_layout.counter_axis_align_items {
                    FigmaCounterAlign::Min => line_c0,
                    FigmaCounterAlign::Center => line_c0 + (line_span_c - item_c_box) * 0.5,
                    FigmaCounterAlign::Max => line_c0 + (line_span_c - item_c_box),
                    FigmaCounterAlign::Baseline => {
                        if is_row {
                            let asc = item_baseline(&node.children[ci], item_c_box);
                            line_c0 + (max_asc - asc)
                        } else {
                            line_c0
                        }
                    }
                },
            };

            let final_p = cur_p + out;
            let final_c = pos_c_box + out;
            let (nx, ny) = if is_row {
                (final_p, final_c)
            } else {
                (final_c, final_p)
            };
            set_node_rel_xy(&mut node.children[ci], nx, ny);
            cur_p += solved_p_box[ci] + step_p;
        }
    }

    let (new_w, new_h) = if is_row {
        (final_container_p, container_c)
    } else {
        (container_c, final_container_p)
    };
    let prev_w = node.width;
    let prev_h = node.height;
    node.width = new_w;
    node.height = new_h;
    node.auto_layout.has_explicit_size = true;

    // Update `ABSOLUTE` children according to their horizontal & vertical constraints when container resized!
    if (new_w - prev_w).abs() > 1e-4 || (new_h - prev_h).abs() > 1e-4 {
        for child in &mut node.children {
            if ctx.remaining_steps == 0 {
                break;
            }
            if child.auto_layout.layout_positioning == FigmaLayoutPositioning::Absolute {
                apply_child_constraints_for_parent_resize(
                    child,
                    prev_w,
                    prev_h,
                    new_w,
                    new_h,
                    masters,
                    ctx,
                    depth + 1,
                );
            }
        }
    }

    (node.width - old_self_w).abs() > 1e-3 || (node.height - old_self_h).abs() > 1e-3
}
