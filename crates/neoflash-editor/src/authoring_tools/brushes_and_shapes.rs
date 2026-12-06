//! Round, artistic, and shaped brush envelopes, lasso geometry, and magic-wand contours.

use super::*;

pub(super) fn line_gesture_points(g: &Gesture) -> Vec<Pos2> {
    if g.points.len() >= 2 && g.alt {
        let center = g.points[0];
        let end = *g.points.last().unwrap();
        let delta = end - center;
        vec![center - delta, center + delta]
    } else {
        g.points.clone()
    }
}
pub(super) fn polyline(points: &[Pos2], closed: bool) -> Vec<PathCommand> {
    let Some(first) = points.first() else {
        return vec![];
    };
    let mut commands = vec![PathCommand::MoveTo {
        x: first.x as f64,
        y: first.y as f64,
    }];
    commands.extend(points.iter().skip(1).map(|p| PathCommand::LineTo {
        x: p.x as f64,
        y: p.y as f64,
    }));
    if closed {
        commands.push(PathCommand::Close);
    }
    commands
}

/// Exact hit test for either a swept round disk or a swept axis-aligned square (`[-r, r]^2`).
pub(super) fn swept_brush_hits_mesh(
    mesh: &egui::Mesh,
    from: Pos2,
    to: Pos2,
    radius: f32,
    square: bool,
) -> bool {
    if !square {
        return swept_disk_hits_mesh(mesh, from, to, radius);
    }
    fn cross(a: Pos2, b: Pos2, c: Pos2) -> f32 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }
    let hull = neoflash_core::square_sweep_polygon(
        [f64::from(from.x), f64::from(from.y)],
        [f64::from(to.x), f64::from(to.y)],
        f64::from(radius),
    );
    if hull.len() < 3 {
        return false;
    }
    let poly: Vec<Pos2> = hull
        .into_iter()
        .map(|[x, y]| Pos2::new(x as f32, y as f32))
        .collect();
    let swept_bounds = Rect::from_two_pos(from, to).expand(radius);
    let segments_intersect = |p0: Pos2, p1: Pos2, q0: Pos2, q1: Pos2| {
        Rect::from_two_pos(p0, p1).intersects(Rect::from_two_pos(q0, q1))
            && cross(p0, p1, q0) * cross(p0, p1, q1) <= 0.
            && cross(q0, q1, p0) * cross(q0, q1, p1) <= 0.
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|indices| {
        let triangle = indices.map(|index| mesh.vertices[index as usize].pos);
        let bounds = Rect::from_points(&triangle);
        if !swept_bounds.intersects(bounds)
            || cross(triangle[0], triangle[1], triangle[2]).abs() < 1e-8
        {
            return false;
        }
        let inside_tri = |point: Pos2| {
            let sides = [
                cross(triangle[0], triangle[1], point),
                cross(triangle[1], triangle[2], point),
                cross(triangle[2], triangle[0], point),
            ];
            sides.iter().all(|side| *side >= 0.) || sides.iter().all(|side| *side <= 0.)
        };
        triangle.iter().any(|&v| inside_polygon(&poly, v))
            || poly.iter().any(|&v| inside_tri(v))
            || (0..3).any(|ti| {
                let (ta, tb) = (triangle[ti], triangle[(ti + 1) % 3]);
                (0..poly.len()).any(|pi| {
                    let (pa, pb) = (poly[pi], poly[(pi + 1) % poly.len()]);
                    segments_intersect(ta, tb, pa, pb)
                })
            })
    })
}

/// A swept disk is a capsule. Its intersection with a triangle is either an
/// endpoint inside the triangle or an edge within the radius of the sweep.
pub(super) fn swept_disk_hits_mesh(mesh: &egui::Mesh, from: Pos2, to: Pos2, radius: f32) -> bool {
    fn cross(a: Pos2, b: Pos2, c: Pos2) -> f32 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }
    fn point_segment_distance_sq(point: Pos2, a: Pos2, b: Pos2) -> f32 {
        let edge = b - a;
        let t = if edge.length_sq() > 0. {
            ((point - a).dot(edge) / edge.length_sq()).clamp(0., 1.)
        } else {
            0.
        };
        point.distance_sq(a + edge * t)
    }
    let swept_bounds = Rect::from_two_pos(from, to).expand(radius);
    mesh.indices.as_chunks::<3>().0.iter().any(|indices| {
        let triangle = indices.map(|index| mesh.vertices[index as usize].pos);
        let bounds = Rect::from_points(&triangle);
        if !swept_bounds.intersects(bounds)
            || cross(triangle[0], triangle[1], triangle[2]).abs() < 1e-8
        {
            return false;
        }
        let inside = |point| {
            let sides = [
                cross(triangle[0], triangle[1], point),
                cross(triangle[1], triangle[2], point),
                cross(triangle[2], triangle[0], point),
            ];
            sides.iter().all(|side| *side >= 0.) || sides.iter().all(|side| *side <= 0.)
        };
        inside(from)
            || inside(to)
            || (0..3).any(|i| {
                let (a, b) = (triangle[i], triangle[(i + 1) % 3]);
                let intersects = Rect::from_two_pos(from, to).intersects(Rect::from_two_pos(a, b))
                    && cross(from, to, a) * cross(from, to, b) <= 0.
                    && cross(a, b, from) * cross(a, b, to) <= 0.;
                intersects
                    || [
                        point_segment_distance_sq(from, a, b),
                        point_segment_distance_sq(to, a, b),
                        point_segment_distance_sq(a, from, to),
                        point_segment_distance_sq(b, from, to),
                    ]
                    .into_iter()
                    .any(|distance| distance <= radius * radius)
            })
    })
}
pub(super) fn simplify_round_spine(
    points: &[Pos2],
    radii: &[f32],
    pos_tol: f32,
    rad_tol: f32,
) -> (Vec<Pos2>, Vec<f32>) {
    let mut dedup_pts: Vec<Pos2> = Vec::with_capacity(points.len());
    let mut dedup_rad: Vec<f32> = Vec::with_capacity(points.len());
    // Preserve the established 0.2-local-unit cap while allowing an affine screen tolerance to
    // make de-duplication stricter for visibly separated samples.
    let dedup_tolerance_sq = pos_tol.clamp(1e-4, 0.2).powi(2);
    for (&pt, &r) in points.iter().zip(radii.iter()) {
        if let Some(last_pt) = dedup_pts.last().copied()
            && pt.distance_sq(last_pt) < dedup_tolerance_sq
        {
            if let Some(last_r) = dedup_rad.last_mut() {
                *last_r = last_r.max(r);
            }
            continue;
        }
        dedup_pts.push(pt);
        dedup_rad.push(r);
    }
    let n = dedup_pts.len();
    if n <= 2 {
        return (dedup_pts, dedup_rad);
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let a = dedup_pts[start];
        let b = dedup_pts[end];
        let r_a = dedup_rad[start];
        let r_b = dedup_rad[end];
        let ab = b - a;
        let len_sq = ab.length_sq();
        let mut worst_idx = start;
        let mut worst_score = 0.0_f32;
        for i in (start + 1)..end {
            let p = dedup_pts[i];
            let t = if len_sq > 1e-8 {
                ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let proj = a + ab * t;
            let pos_err = p.distance(proj);
            let rad_err = (dedup_rad[i] - (r_a + (r_b - r_a) * t)).abs();
            if pos_err > pos_tol || rad_err > rad_tol {
                let score = (pos_err / pos_tol.max(1e-4)).max(rad_err / rad_tol.max(1e-4));
                if score > worst_score {
                    worst_score = score;
                    worst_idx = i;
                }
            }
        }
        if worst_score > 1.0 && worst_idx > start && worst_idx < end {
            keep[worst_idx] = true;
            stack.push((start, worst_idx));
            stack.push((worst_idx, end));
        }
    }
    let mut out_pts = Vec::new();
    let mut out_rad = Vec::new();
    for i in 0..n {
        if keep[i] {
            out_pts.push(dedup_pts[i]);
            out_rad.push(dedup_rad[i]);
        }
    }
    (out_pts, out_rad)
}

#[derive(Default)]
pub(super) struct RectSweepCounts {
    pub(super) tree: Vec<usize>,
}

impl RectSweepCounts {
    pub(super) fn with_len(len: usize) -> Self {
        Self {
            tree: vec![0; len + 1],
        }
    }

    pub(super) fn update(&mut self, index: usize, add: bool) {
        let mut index = index + 1;
        while index < self.tree.len() {
            if add {
                self.tree[index] += 1;
            } else {
                self.tree[index] -= 1;
            }
            index += index.isolate_lowest_one();
        }
    }

    /// Number of entries whose compressed coordinate is below `end`.
    pub(super) fn prefix(&self, end: usize) -> usize {
        let mut index = end;
        let mut count = 0;
        while index > 0 {
            count += self.tree[index];
            index &= index - 1;
        }
        count
    }
}

pub(super) fn nonadjacent_rects_overlap_bruteforce(boxes: &[Rect]) -> bool {
    (0..boxes.len()).any(|i| ((i + 2)..boxes.len()).any(|j| boxes[i].intersects(boxes[j])))
}

/// Detect the same non-adjacent expanded-box intersections as the quadratic scan, using an X
/// sweep and two Fenwick indexes over active Y interval endpoints. Touching bounds still count.
pub(super) fn nonadjacent_rects_overlap(boxes: &[Rect]) -> bool {
    if boxes.len() < 3 {
        return false;
    }
    if boxes.iter().any(|rect| {
        [rect.min.x, rect.min.y, rect.max.x, rect.max.y]
            .into_iter()
            .any(|value| !value.is_finite())
            || rect.min.x > rect.max.x
            || rect.min.y > rect.max.y
    }) {
        return nonadjacent_rects_overlap_bruteforce(boxes);
    }

    let mut y_values: Vec<f32> = boxes
        .iter()
        .flat_map(|rect| [rect.min.y, rect.max.y])
        .collect();
    y_values.sort_by(f32::total_cmp);
    y_values.dedup_by(|a, b| a.total_cmp(b).is_eq());

    let coordinate = |value: f32| {
        y_values
            .binary_search_by(|candidate| candidate.total_cmp(&value))
            .expect("rectangle endpoint was collected before the sweep")
    };
    let mut starts: Vec<usize> = (0..boxes.len()).collect();
    starts.sort_by(|&a, &b| boxes[a].min.x.total_cmp(&boxes[b].min.x).then(a.cmp(&b)));
    let mut ends: Vec<usize> = (0..boxes.len()).collect();
    ends.sort_by(|&a, &b| boxes[a].max.x.total_cmp(&boxes[b].max.x).then(a.cmp(&b)));

    let mut active = vec![false; boxes.len()];
    let mut min_y = RectSweepCounts::with_len(y_values.len());
    let mut max_y = RectSweepCounts::with_len(y_values.len());
    let mut end_cursor = 0;
    for index in starts {
        let current = boxes[index];
        while end_cursor < ends.len() && boxes[ends[end_cursor]].max.x < current.min.x {
            let expired = ends[end_cursor];
            if active[expired] {
                min_y.update(coordinate(boxes[expired].min.y), false);
                max_y.update(coordinate(boxes[expired].max.y), false);
                active[expired] = false;
            }
            end_cursor += 1;
        }

        // Active X intervals already intersect `current`. Among them, Y intervals overlap when
        // min_y <= current.max_y and max_y >= current.min_y. The two excluded sets are disjoint.
        let mins_at_or_below = y_values.partition_point(|value| *value <= current.max.y);
        let maxes_below = y_values.partition_point(|value| *value < current.min.y);
        let mut overlaps = min_y.prefix(mins_at_or_below) - max_y.prefix(maxes_below);

        // Consecutive spine segments share an endpoint and were deliberately excluded by the old
        // `j = i + 2` scan. At most two such intervals can be active, so remove them from the count.
        for neighbour in [
            index.checked_sub(1),
            (index + 1 < boxes.len()).then_some(index + 1),
        ]
        .into_iter()
        .flatten()
        {
            if active[neighbour] && current.intersects(boxes[neighbour]) {
                overlaps -= 1;
            }
        }
        if overlaps > 0 {
            return true;
        }

        min_y.update(coordinate(current.min.y), true);
        max_y.update(coordinate(current.max.y), true);
        active[index] = true;
    }
    false
}

#[cfg(test)]
pub(super) fn round_brush_envelope(
    points: &[Pos2],
    pressures: &[f32],
    width: f32,
) -> Vec<PathCommand> {
    round_brush_envelope_with_position_tolerance(points, pressures, width, 0.22)
}

pub(super) fn round_brush_envelope_with_position_tolerance(
    points: &[Pos2],
    pressures: &[f32],
    width: f32,
    position_tolerance: f32,
) -> Vec<PathCommand> {
    round_brush_envelope_with_overlap_check(
        points,
        pressures,
        width,
        position_tolerance,
        nonadjacent_rects_overlap,
    )
}

pub(super) fn round_brush_envelope_with_overlap_check(
    points: &[Pos2],
    pressures: &[f32],
    width: f32,
    position_tolerance: f32,
    overlaps: fn(&[Rect]) -> bool,
) -> Vec<PathCommand> {
    if points.is_empty() || !width.is_finite() || width <= 0. {
        return vec![];
    }
    let raw_radii: Vec<f32> = if pressures.len() == points.len() {
        pressures
            .iter()
            .map(|&p| width * brush_force(Some(p)) * 0.5)
            .collect()
    } else {
        vec![width * 0.5; points.len()]
    };
    let (pts, radii) = simplify_round_spine(
        points,
        &raw_radii,
        position_tolerance,
        (width * 0.015).max(0.08),
    );
    if pts.len() == 1 {
        let r = radii[0];
        return polyline(
            &(0..24)
                .map(|n| pts[0] + Vec2::angled(n as f32 * std::f32::consts::TAU / 24.) * r)
                .collect::<Vec<_>>(),
            true,
        );
    }

    // Check if the simplified spine can be emitted as a single non-self-folding perimeter contour.
    let m = pts.len();
    let mut dirs = Vec::with_capacity(m - 1);
    let mut clean_single_contour = true;
    for i in 0..(m - 1) {
        let d = pts[i + 1] - pts[i];
        let len = d.length();
        let max_r = radii[i].max(radii[i + 1]);
        if len <= 0.25
            || (radii[i + 1] - radii[i]).abs() >= len * 0.85
            || (m > 2 && len < max_r * 0.45)
        {
            clean_single_contour = false;
            break;
        }
        dirs.push(d / len);
    }
    if clean_single_contour {
        for i in 1..(m - 1) {
            if dirs[i - 1].dot(dirs[i]) < 0.35 {
                clean_single_contour = false;
                break;
            }
        }
    }
    if clean_single_contour && m > 3 {
        // Reject self-intersecting simplified spines so they take the disk+quad union path.
        let boxes: Vec<_> = (0..(m - 1))
            .map(|i| Rect::from_two_pos(pts[i], pts[i + 1]).expand(radii[i].max(radii[i + 1])))
            .collect();
        if overlaps(&boxes) {
            clean_single_contour = false;
        }
    }

    if clean_single_contour {
        let perp = |v: Vec2| Vec2::new(-v.y, v.x);
        let mut normals = Vec::with_capacity(m);
        normals.push(perp(dirs[0]));
        for i in 1..(m - 1) {
            let n0 = perp(dirs[i - 1]);
            let n1 = perp(dirs[i]);
            let bis = (n0 + n1).normalized();
            let scale = (1.0 / bis.dot(n1).max(0.75)).min(1.35);
            normals.push(bis * scale);
        }
        normals.push(perp(dirs[m - 2]));

        let cap_steps = 12usize;
        let mut boundary = Vec::with_capacity(m * 2 + cap_steps * 2 + 2);
        for i in 0..m {
            boundary.push(pts[i] + normals[i] * radii[i]);
        }
        let end_n = perp(dirs[m - 2]);
        let end_angle0 = end_n.angle();
        for step in 1..cap_steps {
            let t = step as f32 / cap_steps as f32;
            let ang = end_angle0 - t * std::f32::consts::PI;
            boundary.push(pts[m - 1] + Vec2::angled(ang) * radii[m - 1]);
        }
        for i in (0..m).rev() {
            boundary.push(pts[i] - normals[i] * radii[i]);
        }
        let start_n = -perp(dirs[0]);
        let start_angle0 = start_n.angle();
        for step in 1..cap_steps {
            let t = step as f32 / cap_steps as f32;
            let ang = start_angle0 - t * std::f32::consts::PI;
            boundary.push(pts[0] + Vec2::angled(ang) * radii[0]);
        }
        boundary.reverse();
        return polyline(&boundary, true);
    }

    // Fallback for sharp reversals or self-overlapping hooks: emit disks + quads on the simplified spine.
    let mut commands = Vec::with_capacity(pts.len() * 23);
    for (i, &point) in pts.iter().enumerate() {
        commands.extend(polyline(
            &(0..16)
                .map(|n| point + Vec2::angled(n as f32 * std::f32::consts::TAU / 16.) * radii[i])
                .collect::<Vec<_>>(),
            true,
        ));
        if i == 0 {
            continue;
        }
        let delta = point - pts[i - 1];
        if delta.length_sq() <= 1e-8 {
            continue;
        }
        let normal = Vec2::new(-delta.y, delta.x).normalized();
        commands.extend(polyline(
            &[
                pts[i - 1] - normal * radii[i - 1],
                point - normal * radii[i],
                point + normal * radii[i],
                pts[i - 1] + normal * radii[i - 1],
            ],
            true,
        ));
    }
    commands
}

#[cfg(test)]
pub(super) fn brush_outline(points: &[Pos2], width: f32) -> Vec<PathCommand> {
    round_brush_envelope(points, &[], width)
}

/// Round, variable-width vector ink. Overlapping disks and connecting quads have
/// the same winding and are tessellated as one fill, including sharp reversals.
#[cfg(test)]
pub(crate) fn brush_outline_with_pressure(
    points: &[Pos2],
    pressures: &[f32],
    width: f32,
) -> Vec<PathCommand> {
    if points.is_empty() || !width.is_finite() || width <= 0. {
        return vec![];
    }
    if pressures.len() != points.len() || pressures.iter().all(|&p| brush_force(Some(p)) == 1.) {
        return brush_outline(points, width);
    }
    let radii: Vec<_> = pressures
        .iter()
        .map(|&p| width * brush_force(Some(p)) * 0.5)
        .collect();
    let mut commands = Vec::with_capacity(points.len() * 23);
    for (i, &point) in points.iter().enumerate() {
        commands.extend(polyline(
            &(0..16)
                .map(|n| point + Vec2::angled(n as f32 * std::f32::consts::TAU / 16.) * radii[i])
                .collect::<Vec<_>>(),
            true,
        ));
        if i == 0 {
            continue;
        }
        let delta = point - points[i - 1];
        if delta.length_sq() <= 1e-8 {
            continue;
        }
        let normal = Vec2::new(-delta.y, delta.x).normalized();
        commands.extend(polyline(
            &[
                points[i - 1] - normal * radii[i - 1],
                point - normal * radii[i],
                point + normal * radii[i],
                points[i - 1] + normal * radii[i - 1],
            ],
            true,
        ));
    }
    commands
}

pub(super) fn inside_polygon(points: &[Pos2], point: Pos2) -> bool {
    let mut inside = false;
    for (a, b) in points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
    {
        if (a.y > point.y) != (b.y > point.y)
            && point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x
        {
            inside = !inside;
        }
    }
    inside
}
pub(super) fn lasso_rect(points: &[Pos2], rect: Rect, contact: bool) -> bool {
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    if !contact {
        return corners.iter().all(|p| inside_polygon(points, *p));
    }
    if corners.iter().any(|p| inside_polygon(points, *p))
        || points.iter().any(|p| rect.contains(*p))
    {
        return true;
    }
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
        .any(|(a, b)| {
            corners
                .iter()
                .zip(corners.iter().cycle().skip(1))
                .take(4)
                .any(|(c, d)| {
                    cross(*a, *b, *c) * cross(*a, *b, *d) <= 0.
                        && cross(*c, *d, *a) * cross(*c, *d, *b) <= 0.
                        && Rect::from_two_pos(*a, *b).intersects(Rect::from_two_pos(*c, *d))
                })
        })
}
pub(super) struct GradientHandlePositions {
    pub(super) center: Pos2,
    pub(super) width: Pos2,
    pub(super) rotate: Pos2,
    pub(super) radius: Option<Pos2>,
    pub(super) focal: Option<(Pos2, f64)>,
    pub(super) left_line: [Pos2; 2],
    pub(super) right_line: [Pos2; 2],
}

impl GradientHandlePositions {
    pub(super) fn hit(&self, pos: Pos2, alt: bool) -> Option<GradientHandleKind> {
        const HIT_R: f32 = 12.0;
        if self.rotate.distance(pos) < HIT_R {
            return Some(GradientHandleKind::Rotate);
        }
        if let Some(rad_pos) = self.radius
            && rad_pos.distance(pos) < HIT_R
        {
            return Some(GradientHandleKind::Radius);
        }
        if self.width.distance(pos) < HIT_R {
            return Some(GradientHandleKind::Width);
        }
        if let Some((focal_pos, focal_ratio)) = self.focal {
            let tri_center = focal_pos + Vec2::new(0.0, -5.0);
            let near_focal = focal_pos.distance(pos) < HIT_R || tri_center.distance(pos) < HIT_R;
            if near_focal
                && (alt
                    || pos.y < self.center.y - 2.0
                    || (focal_ratio.abs() > 0.03
                        && focal_pos.distance(pos) < self.center.distance(pos)))
            {
                return Some(GradientHandleKind::Focal);
            }
        }
        if self.center.distance(pos) < HIT_R {
            return Some(GradientHandleKind::Center);
        }
        None
    }
}

pub(super) fn gradient_handle_positions(
    origin: Pos2,
    zoom: f32,
    mapping: StageMapping,
    element: [f64; 6],
    gradient: [f64; 6],
    radial_focal_ratio: Option<f64>,
) -> GradientHandlePositions {
    let screen =
        |local| mapping.edit_to_screen(origin, zoom, affine(element, affine(gradient, local)));
    let center = screen(Pos2::ZERO);
    let left_mid = screen(Pos2::new(-819.2, 0.0));
    let right_mid = screen(Pos2::new(819.2, 0.0));
    let raw_perp = screen(Pos2::new(0.0, 819.2)) - center;
    let axis = right_mid - center;
    let perp = if raw_perp.length() >= 48.0 {
        raw_perp
    } else if axis.length() > 1e-3 {
        let dir = axis.normalized();
        Vec2::new(-dir.y, dir.x) * 64.0
    } else {
        Vec2::new(0.0, 64.0)
    };
    let left_line = [left_mid - perp, left_mid + perp];
    let right_line = [right_mid - perp, right_mid + perp];
    if let Some(focal_ratio) = radial_focal_ratio {
        let theta_rad = 0.35_f32;
        let theta_rot = 0.70_f32;
        let radius_pos = screen(Pos2::new(819.2 * theta_rad.cos(), 819.2 * theta_rad.sin()));
        let rotate_pos = screen(Pos2::new(819.2 * theta_rot.cos(), 819.2 * theta_rot.sin()));
        let focal_pos = screen(Pos2::new((focal_ratio * 819.2) as f32, 0.0));
        GradientHandlePositions {
            center,
            width: right_mid,
            rotate: rotate_pos,
            radius: Some(radius_pos),
            focal: Some((focal_pos, focal_ratio)),
            left_line,
            right_line,
        }
    } else {
        GradientHandlePositions {
            center,
            width: right_mid,
            rotate: right_line[0],
            radius: None,
            focal: None,
            left_line,
            right_line,
        }
    }
}

pub(super) fn gradient_focal_ratio(g: &Gesture, gradient: &GradientGesture) -> Option<f64> {
    let start_elem = inverse(gradient.element_matrix, g.local(g.start))?;
    let curr_elem = inverse(gradient.element_matrix, g.local(g.latest))?;
    let start_grad = inverse(gradient.matrix, start_elem)?;
    let curr_grad = inverse(gradient.matrix, curr_elem)?;
    let delta = f64::from(curr_grad.x - start_grad.x) / 819.2;
    Some((gradient.focal_point_ratio + delta).clamp(-0.98, 0.98))
}

pub(super) fn gradient_matrix(g: &Gesture, gradient: &GradientGesture) -> Option<[f64; 6]> {
    let start = inverse(gradient.element_matrix, g.local(g.start))?;
    let current = inverse(gradient.element_matrix, g.local(g.latest))?;
    let mut matrix = gradient.matrix;
    let center = Pos2::new(matrix[4] as f32, matrix[5] as f32);
    match gradient.handle_kind {
        GradientHandleKind::Center => {
            matrix[4] += (current.x - start.x) as f64;
            matrix[5] += (current.y - start.y) as f64;
        }
        GradientHandleKind::Width => {
            let start_grad = inverse(gradient.matrix, start)?;
            let curr_grad = inverse(gradient.matrix, current)?;
            let denom = f64::from(start_grad.x).abs().max(1e-3);
            let scale_x = (f64::from(curr_grad.x).abs() / denom).clamp(0.01, 100.0);
            matrix[0] = gradient.matrix[0] * scale_x;
            matrix[1] = gradient.matrix[1] * scale_x;
        }
        GradientHandleKind::Radius => {
            let from = start - center;
            let to = current - center;
            if from.length() < 0.001 || to.length() < 0.001 {
                return None;
            }
            let scale = (to.length() / from.length()).clamp(0.01, 100.) as f64;
            for v in &mut matrix[0..4] {
                *v *= scale;
            }
        }
        GradientHandleKind::Rotate => {
            let from = start - center;
            let to = current - center;
            if from.length() < 0.001 || to.length() < 0.001 {
                return None;
            }
            let angle = to.angle() - from.angle();
            let angle = if g.shift {
                (angle / std::f32::consts::FRAC_PI_4).round() * std::f32::consts::FRAC_PI_4
            } else {
                angle
            };
            let (sin, cos) = (angle as f64).sin_cos();
            for offset in [0, 2] {
                let x = gradient.matrix[offset];
                let y = gradient.matrix[offset + 1];
                matrix[offset] = x * cos - y * sin;
                matrix[offset + 1] = x * sin + y * cos;
            }
        }
        GradientHandleKind::Focal => {}
    }
    Some(matrix)
}

pub(super) fn paint_gradient_handles(
    p: &egui::Painter,
    origin: Pos2,
    zoom: f32,
    mapping: StageMapping,
    element: [f64; 6],
    gradient: [f64; 6],
    radial_focal_ratio: Option<f64>,
) {
    let screen =
        |local| mapping.edit_to_screen(origin, zoom, affine(element, affine(gradient, local)));
    let handles =
        gradient_handle_positions(origin, zoom, mapping, element, gradient, radial_focal_ratio);
    let palette = UiPalette::current(p.ctx());
    let halo = Stroke::new(3.0_f32, palette.overlay_halo);
    let line = Stroke::new(1.25_f32, palette.overlay);
    let handle_stroke = Stroke::new(1.5_f32, palette.overlay);

    if radial_focal_ratio.is_some() {
        // Radial gradient: elliptical boundary ring + horizontal diameter axis line.
        const SEGMENTS: usize = 64;
        let ring: Vec<Pos2> = (0..SEGMENTS)
            .map(|i| {
                let theta = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
                screen(Pos2::new(819.2 * theta.cos(), 819.2 * theta.sin()))
            })
            .collect();
        p.add(Shape::closed_line(ring.clone(), halo));
        p.add(Shape::closed_line(ring, line));
        let left_edge = screen(Pos2::new(-819.2, 0.0));
        p.line_segment([left_edge, handles.width], halo);
        p.line_segment([left_edge, handles.width], line);
    } else {
        // Linear gradient: two parallel perpendicular boundary lines at x = -819.2 and x = +819.2.
        p.line_segment(handles.left_line, halo);
        p.line_segment(handles.left_line, line);
        p.line_segment(handles.right_line, halo);
        p.line_segment(handles.right_line, line);
    }

    // A. Center point handle (circle with center dot).
    p.circle(handles.center, 5.5, palette.handle_fill, handle_stroke);
    p.circle_filled(handles.center, 1.5, palette.overlay);

    // E. Focal point handle (inverted triangle `▽` on the axis line for Radial gradients).
    if let Some((focal, _)) = handles.focal {
        p.circle(focal, 3.5, palette.handle_fill, handle_stroke);
        let tri = vec![
            focal + Vec2::new(0., -2.),
            focal + Vec2::new(5., -10.),
            focal + Vec2::new(-5., -10.),
        ];
        p.add(Shape::convex_polygon(
            tri,
            palette.handle_fill,
            handle_stroke,
        ));
    }

    // B. Width adjustment handle (square with `[→]` arrow).
    let width_rect = Rect::from_center_size(handles.width, Vec2::splat(10.0));
    p.rect(
        width_rect,
        0,
        palette.handle_fill,
        handle_stroke,
        StrokeKind::Inside,
    );
    let axis_vec = handles.width - handles.center;
    let axis_dir = if axis_vec.length() > 1e-3 {
        axis_vec.normalized()
    } else {
        Vec2::RIGHT
    };
    let axis_perp = Vec2::new(-axis_dir.y, axis_dir.x);
    let a0 = handles.width - axis_dir * 2.8;
    let a1 = handles.width + axis_dir * 2.8;
    p.line_segment([a0, a1], Stroke::new(1.2_f32, palette.overlay));
    p.line_segment(
        [a1, a1 - axis_dir * 2.2 + axis_perp * 1.8],
        Stroke::new(1.2_f32, palette.overlay),
    );
    p.line_segment(
        [a1, a1 - axis_dir * 2.2 - axis_perp * 1.8],
        Stroke::new(1.2_f32, palette.overlay),
    );

    // D. Size / Radius handle (Radial only: circle with inward arrow toward center).
    if let Some(rad_pos) = handles.radius {
        p.circle(rad_pos, 5.5, palette.handle_fill, handle_stroke);
        let in_vec = handles.center - rad_pos;
        let inward = if in_vec.length() > 1e-3 {
            in_vec.normalized()
        } else {
            Vec2::LEFT
        };
        let in_perp = Vec2::new(-inward.y, inward.x);
        let r0 = rad_pos - inward * 2.5;
        let r1 = rad_pos + inward * 2.5;
        p.line_segment([r0, r1], Stroke::new(1.2_f32, palette.overlay));
        p.line_segment(
            [r1, r1 - inward * 2.0 + in_perp * 1.6],
            Stroke::new(1.2_f32, palette.overlay),
        );
        p.line_segment(
            [r1, r1 - inward * 2.0 - in_perp * 1.6],
            Stroke::new(1.2_f32, palette.overlay),
        );
    }

    // C. Rotation handle (circle with curved rotation arrows).
    p.circle(handles.rotate, 5.5, palette.handle_fill, handle_stroke);
    for base_ang in [0.2_f32, 2.3_f32, 4.4_f32] {
        let p0 = handles.rotate + Vec2::angled(base_ang) * 3.0;
        let p1 = handles.rotate + Vec2::angled(base_ang + 1.1) * 3.0;
        p.line_segment([p0, p1], Stroke::new(1.1_f32, palette.overlay));
    }
}

#[cfg(test)]
pub(crate) fn artistic_brush_outline(
    points: &[Pos2],
    pressures: &[f32],
    size: f32,
    preset: ArtisticBrushPreset,
    tilt_controls_angle: bool,
    position_tolerance: f32,
) -> Vec<PathCommand> {
    artistic_brush_outline_with_tilt(
        points,
        pressures,
        size,
        preset,
        tilt_controls_angle,
        None,
        position_tolerance,
    )
}

pub(crate) fn artistic_brush_outline_with_tilt(
    points: &[Pos2],
    pressures: &[f32],
    size: f32,
    preset: ArtisticBrushPreset,
    tilt_controls_angle: bool,
    hardware_nib_angle_rad: Option<f32>,
    position_tolerance: f32,
) -> Vec<PathCommand> {
    if points.is_empty() || !size.is_finite() || size <= 0. {
        return vec![];
    }
    let raw_forces: Vec<f32> = (0..points.len())
        .map(|i| brush_force(pressures.get(i).copied()))
        .collect();
    let (base_pts, base_forces) =
        simplify_round_spine(points, &raw_forces, position_tolerance, 0.02);
    if base_pts.is_empty() {
        return vec![];
    }

    // Subdivide long segments when tapering so straight mouse strokes still form a smooth belly.
    let (pts, forces) = if matches!(
        preset,
        ArtisticBrushPreset::TaperedInk | ArtisticBrushPreset::CalligraphicNib
    ) && base_pts.len() >= 2
    {
        let max_seg = (size * 0.45).max(3.0);
        let mut dense_pts = Vec::with_capacity(base_pts.len() * 4);
        let mut dense_forces = Vec::with_capacity(base_forces.len() * 4);
        dense_pts.push(base_pts[0]);
        dense_forces.push(base_forces[0]);
        for i in 0..(base_pts.len() - 1) {
            let d = base_pts[i + 1].distance(base_pts[i]);
            let divs = ((d / max_seg).ceil() as usize).clamp(1, 64);
            for k in 1..=divs {
                let t = k as f32 / divs as f32;
                dense_pts.push(base_pts[i].lerp(base_pts[i + 1], t));
                dense_forces.push(base_forces[i] + (base_forces[i + 1] - base_forces[i]) * t);
            }
        }
        (dense_pts, dense_forces)
    } else {
        (base_pts, base_forces)
    };

    // Cumulative arc-length parameterization for taper & bristle modulation.
    let mut cum_len = vec![0.0_f32; pts.len()];
    for i in 1..pts.len() {
        cum_len[i] = cum_len[i - 1] + pts[i].distance(pts[i - 1]);
    }
    let total_len = (*cum_len.last().unwrap_or(&0.0)).max(1e-4);

    match preset {
        ArtisticBrushPreset::TaperedInk => {
            let tapered_pressures: Vec<f32> = (0..pts.len())
                .map(|i| {
                    let u = if pts.len() == 1 {
                        0.5
                    } else {
                        (cum_len[i] / total_len).clamp(0.0, 1.0)
                    };
                    let envelope =
                        0.12 + 0.88 * (u * std::f32::consts::PI).sin().max(0.0).powf(0.65);
                    (forces[i] * envelope).clamp(0.1, 1.0)
                })
                .collect();
            round_brush_envelope_with_position_tolerance(
                &pts,
                &tapered_pressures,
                size,
                position_tolerance,
            )
        }
        ArtisticBrushPreset::CalligraphicNib | ArtisticBrushPreset::RibbonFlat => {
            let (base_angle, aspect, end_taper) = if preset == ArtisticBrushPreset::CalligraphicNib
            {
                (-35.0_f32.to_radians(), 0.13_f32, 0.72_f32)
            } else {
                (22.0_f32.to_radians(), 0.16_f32, 0.92_f32)
            };
            let tips: Vec<Vec<Pos2>> = pts
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    let u = if pts.len() == 1 {
                        0.5
                    } else {
                        (cum_len[i] / total_len).clamp(0.0, 1.0)
                    };
                    let taper =
                        end_taper + (1.0 - end_taper) * (u * std::f32::consts::PI).sin().max(0.0);
                    let w = (size * forces[i] * taper).max(0.5);
                    let half = Vec2::new(w * 0.5, (w * 0.5 * aspect).max(0.4));
                    let tangent_mod = if tilt_controls_angle && pts.len() >= 2 {
                        let d = if i + 1 < pts.len() {
                            pts[i + 1] - pts[i]
                        } else {
                            pts[i] - pts[i - 1]
                        };
                        if d.length_sq() > 1e-6 {
                            0.18 * d.angle()
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    let rot = if let Some(hw_angle) = hardware_nib_angle_rad {
                        egui::emath::Rot2::from_angle(hw_angle)
                    } else {
                        egui::emath::Rot2::from_angle(base_angle + tangent_mod)
                    };
                    [(-1.0_f32, -1.0_f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                        .into_iter()
                        .map(|(sx, sy)| p + rot * Vec2::new(sx * half.x, sy * half.y))
                        .collect()
                })
                .collect();
            if tips.len() == 1 {
                return polyline(&tips[0], true);
            }
            tips.windows(2)
                .flat_map(|pair| {
                    polyline(
                        &convex_tip_hull(pair.iter().flatten().copied().collect()),
                        true,
                    )
                })
                .collect()
        }
        ArtisticBrushPreset::BristleStipple => {
            let mut out = Vec::new();
            let step = (size * 0.35).max(1.5);
            if pts.len() == 1 || total_len <= 0.5 {
                let r = (size * forces[0] * 0.45).max(0.5);
                for b in 0..4u32 {
                    let ang = b as f32 * 1.57 + 0.3;
                    let off = Vec2::angled(ang) * (r * 0.35);
                    let br = (r * (0.45 + 0.1 * (b % 2) as f32)).max(0.35);
                    out.extend(polyline(
                        &(0..10)
                            .map(|n| {
                                pts[0]
                                    + off
                                    + Vec2::angled(n as f32 * std::f32::consts::TAU / 10.0) * br
                            })
                            .collect::<Vec<_>>(),
                        true,
                    ));
                }
                return out;
            }
            let steps = ((total_len / step).ceil() as usize).clamp(2, 512);
            let mut seg = 0usize;
            for idx in 0..=steps {
                let s = (idx as f32 / steps as f32) * total_len;
                while seg + 2 < pts.len() && cum_len[seg + 1] < s {
                    seg += 1;
                }
                let seg_len = (cum_len[seg + 1] - cum_len[seg]).max(1e-5);
                let t = ((s - cum_len[seg]) / seg_len).clamp(0.0, 1.0);
                let base = pts[seg].lerp(pts[seg + 1], t);
                let force = forces[seg] + (forces[seg + 1] - forces[seg]) * t;
                let dir = (pts[seg + 1] - pts[seg]).normalized();
                let normal = Vec2::new(-dir.y, dir.x);
                let hw = (size * force * 0.5).max(0.5);
                for lane in [-0.62_f32, 0.0, 0.62] {
                    let hash = (idx as u32)
                        .wrapping_mul(2_654_435_761)
                        .wrapping_add(((lane + 1.0) * 97.0) as u32);
                    let jitter_n = (((hash & 0xFF) as f32 / 255.0) - 0.5) * 0.32;
                    let jitter_t = ((((hash >> 8) & 0xFF) as f32 / 255.0) - 0.5) * step * 0.45;
                    let r_scale = 0.28 + 0.18 * (((hash >> 16) & 0xFF) as f32 / 255.0);
                    let center = base + normal * ((lane + jitter_n) * hw) + dir * jitter_t;
                    let rx = (hw * r_scale * 1.35).max(0.35);
                    let ry = (hw * r_scale * 0.85).max(0.3);
                    let rot = egui::emath::Rot2::from_angle(dir.angle());
                    out.extend(polyline(
                        &(0..10)
                            .map(|n| {
                                let a = n as f32 * std::f32::consts::TAU / 10.0;
                                center + rot * Vec2::new(rx * a.cos(), ry * a.sin())
                            })
                            .collect::<Vec<_>>(),
                        true,
                    ));
                }
            }
            out
        }
    }
}

/// Sweep the exact same convex tip used by the shared cursor. Adjacent hulls overlap, so
/// nonzero fill produces a continuous stroke even at corners and with stationary pressure.
#[cfg(test)]
pub(crate) fn shaped_brush_outline(
    points: &[Pos2],
    pressures: &[f32],
    size: f32,
    shape: neoflash_ui::components::BrushShapeKind,
) -> Vec<PathCommand> {
    shaped_brush_outline_with_position_tolerance(points, pressures, size, shape, 0.22)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mapped_brush_cursor_screen_outline(
    origin: Pos2,
    zoom: f32,
    mapping: StageMapping,
    centre: Pos2,
    shape: neoflash_ui::components::BrushShapeKind,
    local_size: f32,
) -> Vec<Pos2> {
    let local_centre = mapping.screen_to_edit(origin, zoom, centre);
    let foot = shape.footprint(local_size.max(0.25));
    foot.outline(local_centre)
        .into_iter()
        .map(|pt| mapping.edit_to_screen(origin, zoom, pt))
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_mapped_brush_cursor(
    painter: &egui::Painter,
    origin: Pos2,
    zoom: f32,
    mapping: StageMapping,
    centre: Pos2,
    shape: neoflash_ui::components::BrushShapeKind,
    local_size: f32,
    state: neoflash_ui::components::BrushCursorState,
    value: Option<&str>,
) {
    use neoflash_ui::components::brushes::{BRUSH_CURSOR_MAX, BRUSH_CURSOR_MIN};
    if mapping.matrix() == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] {
        neoflash_ui::components::brush_cursor(
            painter,
            centre,
            shape,
            local_size * zoom,
            state,
            value,
        );
        return;
    }
    let mut pts =
        mapped_brush_cursor_screen_outline(origin, zoom, mapping, centre, shape, local_size);
    let bounds = Rect::from_points(&pts);
    let screen_diam = bounds.width().max(bounds.height());
    if !screen_diam.is_finite() || screen_diam > BRUSH_CURSOR_MAX {
        neoflash_ui::components::brush_cursor(
            painter,
            centre,
            shape,
            BRUSH_CURSOR_MAX + 1.0,
            state,
            value,
        );
        return;
    }
    if screen_diam < BRUSH_CURSOR_MIN {
        let scale = BRUSH_CURSOR_MIN / screen_diam.max(1e-4);
        pts = mapped_brush_cursor_screen_outline(
            origin,
            zoom,
            mapping,
            centre,
            shape,
            local_size * scale,
        );
    }
    let dark = Color32::from_black_alpha(217);
    let light = Color32::from_white_alpha(230);
    let dashed = state == neoflash_ui::components::BrushCursorState::Resize;
    for (grow, col) in [(0.5_f32, dark), (-0.5_f32, light)] {
        let mut ring: Vec<Pos2> = pts
            .iter()
            .map(|&p| {
                let v = p - centre;
                let len = v.length();
                if len > 1e-4 {
                    centre + v * ((len + grow).max(0.25) / len)
                } else {
                    p
                }
            })
            .collect();
        let stroke = Stroke::new(1.0_f32, col);
        if dashed && !ring.is_empty() {
            ring.push(ring[0]);
            painter.extend(Shape::dashed_line(&ring, stroke, 3.0, 2.0));
        } else {
            painter.add(Shape::closed_line(ring, stroke));
        }
    }
    painter.circle(
        centre,
        0.75,
        Color32::WHITE,
        Stroke::new(0.5_f32, Color32::BLACK),
    );
    if let Some(v) = value {
        let bottom = Rect::from_points(&pts).bottom() + 0.5;
        let p = neoflash_ui::palette(painter.ctx());
        let g = painter.layout_no_wrap(
            v.to_owned(),
            neoflash_ui::typography::font(neoflash_ui::tokens::TextStyle::MonoSmall),
            p.text_inverse,
        );
        let pad_x = neoflash_ui::tokens::space::s1() * 1.5;
        let pad_y = neoflash_ui::tokens::space::s1() * 0.5;
        let size = g.size() + Vec2::new(pad_x * 2.0, pad_y * 2.0);
        let top_y = bottom + neoflash_ui::tokens::space::s1();
        let rect = Rect::from_min_size(Pos2::new(centre.x - size.x * 0.5, top_y), size);
        painter.rect_filled(rect, neoflash_ui::tokens::radius::sm(), p.tooltip_bg);
        painter.galley(rect.min + Vec2::new(pad_x, pad_y), g, p.text_inverse);
    }
}

pub(super) fn shaped_brush_outline_with_position_tolerance(
    points: &[Pos2],
    pressures: &[f32],
    size: f32,
    shape: neoflash_ui::components::BrushShapeKind,
    position_tolerance: f32,
) -> Vec<PathCommand> {
    use neoflash_ui::components::BrushShapeKind;
    if shape == BrushShapeKind::Round {
        return round_brush_envelope_with_position_tolerance(
            points,
            pressures,
            size,
            position_tolerance,
        );
    }
    if points.is_empty() || !size.is_finite() || size <= 0. {
        return vec![];
    }
    let raw_forces: Vec<f32> = (0..points.len())
        .map(|i| brush_force(pressures.get(i).copied()))
        .collect();
    let (pts, forces) = simplify_round_spine(points, &raw_forces, position_tolerance, 0.02);
    let tips: Vec<_> = pts
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            let tip = shape.footprint(size * forces[i]);
            if tip.ellipse {
                let rotation = egui::emath::Rot2::from_angle(tip.angle);
                (0..24)
                    .map(|n| {
                        let angle = n as f32 * std::f32::consts::TAU / 24.;
                        p + rotation * Vec2::new(tip.half.x * angle.cos(), tip.half.y * angle.sin())
                    })
                    .collect()
            } else {
                tip.outline(p)
            }
        })
        .collect();
    if tips.len() == 1 {
        return polyline(&tips[0], true);
    }
    tips.windows(2)
        .flat_map(|pair| {
            polyline(
                &convex_tip_hull(pair.iter().flatten().copied().collect()),
                true,
            )
        })
        .collect()
}
pub(super) fn convex_tip_hull(mut points: Vec<Pos2>) -> Vec<Pos2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let mut hull = Vec::new();
    for &p in &points {
        while hull.len() >= 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0. {
            hull.pop();
        }
        hull.push(p);
    }
    let lower = hull.len();
    for &p in points.iter().rev().skip(1) {
        while hull.len() > lower && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0. {
            hull.pop();
        }
        hull.push(p);
    }
    hull.pop();
    hull
}

pub(super) fn color_within_threshold(a: [u8; 4], b: [u8; 4], threshold: u8) -> bool {
    let dr = a[0].abs_diff(b[0]);
    let dg = a[1].abs_diff(b[1]);
    let db = a[2].abs_diff(b[2]);
    let da = a[3].abs_diff(b[3]);
    dr.max(dg).max(db).max(da) <= threshold
}

pub(super) fn magic_wand_bitmap_contour(
    rgba: &[u8],
    w: usize,
    h: usize,
    sx: usize,
    sy: usize,
    threshold: u8,
    smoothing: MagicWandSmoothing,
) -> (Vec<[f64; 2]>, bool) {
    if w == 0 || h == 0 || sx >= w || sy >= h || rgba.len() < w * h * 4 {
        return (Vec::new(), false);
    }
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let idx = (y * w + x) * 4;
        [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
    };
    let seed = pixel(sx, sy);
    let mut mask = vec![false; w * h];
    let mut queue = std::collections::VecDeque::new();
    mask[sy * w + sx] = true;
    queue.push_back((sx, sy));
    let mut filled_count = 1usize;
    let mut top_left = (sx, sy);
    while let Some((x, y)) = queue.pop_front() {
        if (y, x) < (top_left.1, top_left.0) {
            top_left = (x, y);
        }
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w
                && ny < h
                && !mask[ny * w + nx]
                && color_within_threshold(pixel(nx, ny), seed, threshold)
            {
                mask[ny * w + nx] = true;
                filled_count += 1;
                queue.push_back((nx, ny));
            }
        }
    }
    let covers_all_pixels = filled_count == w * h;

    let is_filled = |px: isize, py: isize| -> bool {
        px >= 0
            && py >= 0
            && (px as usize) < w
            && (py as usize) < h
            && mask[(py as usize) * w + (px as usize)]
    };

    // Trace outer boundary of the 4-connected component starting at the top edge of `top_left`.
    // Directions: 0 = East (+1, 0), 1 = South (0, +1), 2 = West (-1, 0), 3 = North (0, -1).
    let step_delta = [(1isize, 0isize), (0, 1), (-1, 0), (0, -1)];
    let edge_has_boundary = |vx: isize, vy: isize, d: usize| -> bool {
        let (rx, ry, lx, ly) = match d {
            0 => (vx, vy, vx, vy - 1),
            1 => (vx - 1, vy, vx, vy),
            2 => (vx - 1, vy - 1, vx - 1, vy),
            _ => (vx, vy - 1, vx - 1, vy - 1),
        };
        is_filled(rx, ry) && !is_filled(lx, ly)
    };

    let start_vx = top_left.0 as isize;
    let start_vy = top_left.1 as isize;
    let mut vx = start_vx + 1;
    let mut vy = start_vy;
    let mut dir = 0usize;
    let mut raw_vertices = vec![[start_vx as f64, start_vy as f64]];
    let max_steps = 4 * (w * h + 2);
    for _ in 0..max_steps {
        if vx == start_vx && vy == start_vy {
            break;
        }
        raw_vertices.push([vx as f64, vy as f64]);
        let mut next_dir = None;
        for cand in [(dir + 3) % 4, dir, (dir + 1) % 4, (dir + 2) % 4] {
            if edge_has_boundary(vx, vy, cand) {
                next_dir = Some(cand);
                break;
            }
        }
        let Some(d) = next_dir else {
            break;
        };
        dir = d;
        vx += step_delta[d].0;
        vy += step_delta[d].1;
    }

    // Drop collinear intermediate grid points along horizontal/vertical runs.
    let mut corners = Vec::with_capacity(raw_vertices.len());
    let n = raw_vertices.len();
    for i in 0..n {
        let prev = raw_vertices[(i + n - 1) % n];
        let curr = raw_vertices[i];
        let next = raw_vertices[(i + 1) % n];
        let dx1 = curr[0] - prev[0];
        let dy1 = curr[1] - prev[1];
        let dx2 = next[0] - curr[0];
        let dy2 = next[1] - curr[1];
        if (dx1 * dy2 - dy1 * dx2).abs() > 1e-6 {
            corners.push(curr);
        }
    }
    if corners.len() < 3 {
        return (raw_vertices, covers_all_pixels);
    }

    let poly = match smoothing {
        MagicWandSmoothing::Pixels => corners,
        MagicWandSmoothing::Rough => simplify_closed_polygon_rdp(&corners, 1.4),
        MagicWandSmoothing::Normal => {
            let simplified = simplify_closed_polygon_rdp(&corners, 1.0);
            chaikin_smooth_closed(&simplified, 1)
        }
        MagicWandSmoothing::Smooth => {
            let simplified = simplify_closed_polygon_rdp(&corners, 1.6);
            chaikin_smooth_closed(&simplified, 2)
        }
    };
    (poly, covers_all_pixels)
}

pub(super) fn simplify_closed_polygon_rdp(poly: &[[f64; 2]], tolerance: f64) -> Vec<[f64; 2]> {
    if poly.len() <= 4 || tolerance <= 0.0 {
        return poly.to_vec();
    }
    let pts: Vec<Pos2> = poly
        .iter()
        .chain(std::iter::once(&poly[0]))
        .map(|&[x, y]| Pos2::new(x as f32, y as f32))
        .collect();
    let radii = vec![1.0_f32; pts.len()];
    let (mut simplified, _) = simplify_round_spine(&pts, &radii, tolerance as f32, 1.0);
    if simplified.len() > 1 && simplified.first() == simplified.last() {
        simplified.pop();
    }
    if simplified.len() < 3 {
        return poly.to_vec();
    }
    simplified
        .into_iter()
        .map(|p| [f64::from(p.x), f64::from(p.y)])
        .collect()
}

pub(super) fn chaikin_smooth_closed(poly: &[[f64; 2]], passes: usize) -> Vec<[f64; 2]> {
    let mut current = poly.to_vec();
    for _ in 0..passes {
        if current.len() < 3 {
            break;
        }
        let mut next = Vec::with_capacity(current.len() * 2);
        let n = current.len();
        for i in 0..n {
            let a = current[i];
            let b = current[(i + 1) % n];
            next.push([0.75 * a[0] + 0.25 * b[0], 0.75 * a[1] + 0.25 * b[1]]);
            next.push([0.25 * a[0] + 0.75 * b[0], 0.25 * a[1] + 0.75 * b[1]]);
        }
        current = next;
    }
    current
}

#[cfg(test)]
mod round_brush_overlap_tests {
    use super::*;

    fn random_unit(state: &mut u64) -> f32 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state as u32) as f32 / u32::MAX as f32
    }

    #[test]
    fn contour_hit_slop_stays_constant_in_screen_space_under_anisotropic_mapping() {
        let commands = vec![
            PathCommand::MoveTo { x: 0., y: 0. },
            PathCommand::LineTo { x: 0., y: 100. },
        ];
        let mapping = [100., 0., 0., 1., 0., 0.];
        assert!(contour_hit_in_screen_metric(
            &commands,
            FillRule::NonZero,
            0.,
            mapping,
            Pos2::new(2., 50.),
            1.,
        ));
        assert!(!contour_hit_in_screen_metric(
            &commands,
            FillRule::NonZero,
            0.,
            mapping,
            Pos2::new(100., 50.),
            1.,
        ));
    }

    #[test]
    fn polystar_preview_and_commit_share_the_screen_space_creation_threshold() {
        let mapping = StageMapping::try_new([100., 0., 0., 1., 40., -20.]).unwrap();
        let origin = Pos2::new(80., 120.);
        let center = Pos2::new(1., 1.);
        assert!(!polystar_drag_is_large_enough(
            mapping,
            origin,
            1.,
            center,
            Pos2::new(1.02, 1.),
        ));
        assert!(polystar_drag_is_large_enough(
            mapping,
            origin,
            1.,
            center,
            Pos2::new(1.021, 1.),
        ));
    }

    #[test]
    fn brush_spine_simplification_preserves_screen_visible_affine_zigzags() {
        let mapping = StageMapping::try_new([100., 0., 0., 1., 0., 0.]).unwrap();
        let tolerance = local_position_tolerance(mapping, 1., 0.8);
        let points = [Pos2::new(0., 0.), Pos2::new(0.1, 0.1), Pos2::new(0., 0.2)];
        let (simplified, _) = simplify_round_spine(&points, &[1.; 3], tolerance, 0.025);
        assert_eq!(simplified, points);
        assert!(
            mapping
                .edit_to_stage_pos(points[1])
                .distance(mapping.edit_to_stage_pos(Pos2::new(0., 0.1)))
                > 0.8,
            "the retained local bend must be visibly larger than the screen-space tolerance"
        );
    }

    #[test]
    fn indexed_overlap_matches_the_previous_scan_including_touching_and_adjacency() {
        let explicit = [
            vec![],
            vec![Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.))],
            vec![
                Rect::from_min_max(Pos2::new(0., 0.), Pos2::new(1., 1.)),
                Rect::from_min_max(Pos2::new(1., 0.), Pos2::new(2., 1.)),
                Rect::from_min_max(Pos2::new(2., 0.), Pos2::new(3., 1.)),
            ],
            vec![
                Rect::from_min_max(Pos2::new(0., 0.), Pos2::new(1., 1.)),
                Rect::from_min_max(Pos2::new(4., 4.), Pos2::new(5., 5.)),
                Rect::from_min_max(Pos2::new(1., 1.), Pos2::new(2., 2.)),
            ],
        ];
        for boxes in explicit {
            assert_eq!(
                nonadjacent_rects_overlap(&boxes),
                nonadjacent_rects_overlap_bruteforce(&boxes)
            );
        }

        let mut state = 0x8f37_14c2_9d05_6ab1_u64;
        for len in 0..96 {
            let boxes: Vec<_> = (0..len)
                .map(|_| {
                    // Quantised coordinates deliberately create equal and just-touching bounds.
                    let x = (random_unit(&mut state) * 48.).floor() - 24.;
                    let y = (random_unit(&mut state) * 48.).floor() - 24.;
                    let width = (random_unit(&mut state) * 9.).floor();
                    let height = (random_unit(&mut state) * 9.).floor();
                    Rect::from_min_max(Pos2::new(x, y), Pos2::new(x + width, y + height))
                })
                .collect();
            assert_eq!(
                nonadjacent_rects_overlap(&boxes),
                nonadjacent_rects_overlap_bruteforce(&boxes),
                "rectangle count {len}"
            );
        }
    }

    #[test]
    fn indexed_overlap_keeps_round_brush_commands_byte_for_byte() {
        let mut state = 0x51a9_b20d_78e4_c633_u64;
        for case in 0..64 {
            let count = 4 + case % 61;
            let mut points = Vec::with_capacity(count);
            let mut pressures = Vec::with_capacity(count);
            let mut point = Pos2::ZERO;
            for index in 0..count {
                if index > 0 {
                    let angle = (random_unit(&mut state) - 0.5) * std::f32::consts::PI;
                    let distance = 0.3 + random_unit(&mut state) * 8.;
                    point += Vec2::angled(angle) * distance;
                    if index % 13 == 0 {
                        point = points[index / 3];
                    }
                }
                points.push(point);
                pressures.push(0.1 + random_unit(&mut state) * 0.9);
            }
            let width = 1. + random_unit(&mut state) * 60.;
            let indexed = round_brush_envelope_with_overlap_check(
                &points,
                &pressures,
                width,
                0.22,
                nonadjacent_rects_overlap,
            );
            let previous = round_brush_envelope_with_overlap_check(
                &points,
                &pressures,
                width,
                0.22,
                nonadjacent_rects_overlap_bruteforce,
            );
            assert_eq!(indexed, previous, "round Brush case {case}");
        }
    }

    #[test]
    fn indexed_overlap_handles_the_maximum_disjoint_sweep_without_pair_scanning() {
        // All X intervals overlap, but all Y intervals are disjoint. The previous scan considers
        // 2,092,035 candidate pairs at the Brush's 2,048-point limit; the indexed result is false.
        let count = 2047_usize;
        let mut boxes: Vec<_> = (0..count)
            .map(|index| {
                let y = index as f32 * 3.;
                Rect::from_min_max(Pos2::new(0., y), Pos2::new(10_000., y + 1.))
            })
            .collect();
        let old_candidate_pairs = (count - 1) * (count - 2) / 2;
        assert!(old_candidate_pairs > 2_000_000);
        assert!(!nonadjacent_rects_overlap(&boxes));

        // Touching is inclusive in egui::Rect::intersects and must still select the fallback.
        boxes[count - 1] = Rect::from_min_max(Pos2::new(10_000., 1.), Pos2::new(10_001., 2.));
        assert!(nonadjacent_rects_overlap(&boxes));
    }

    #[test]
    fn classic_flash_8_tool_and_info_panel_mechanics_work() {
        let ctx = egui::Context::default();
        let mut editor = Editor::from_project(&ctx, Project::blank());
        let layer_id = editor.symbol().timeline.layers[0].id.clone();

        // 1. Accessibility panel is closed by default in PanelVisibility::default().
        assert!(
            !crate::workspace::PanelVisibility::default().accessibility,
            "Accessibility panel must be closed by default"
        );
        assert!(!editor.workspace.panels.accessibility);

        // 2. Selection Tool double-click on a Merge stroke selects only connected segments of the
        // same stroke color, stopping at segments with a different stroke color.
        let seg_a = Element {
            id: "seg-a".into(),
            merge: true,
            kind: ElementKind::Path {
                commands: vec![
                    PathCommand::MoveTo { x: 0.0, y: 0.0 },
                    PathCommand::LineTo { x: 50.0, y: 0.0 },
                ],
                fill_rule: FillRule::NonZero,
                fill: [0; 4],
                stroke: [255, 0, 0, 255],
                stroke_width: 2.0,
            },
            ..Element::default()
        };
        let seg_b = Element {
            id: "seg-b".into(),
            merge: true,
            kind: ElementKind::Path {
                commands: vec![
                    PathCommand::MoveTo { x: 50.0, y: 0.0 },
                    PathCommand::LineTo { x: 50.0, y: 50.0 },
                ],
                fill_rule: FillRule::NonZero,
                fill: [0; 4],
                stroke: [255, 0, 0, 255],
                stroke_width: 2.0,
            },
            ..Element::default()
        };
        let seg_diff_color = Element {
            id: "seg-c".into(),
            merge: true,
            kind: ElementKind::Path {
                commands: vec![
                    PathCommand::MoveTo { x: 50.0, y: 50.0 },
                    PathCommand::LineTo { x: 100.0, y: 50.0 },
                ],
                fill_rule: FillRule::NonZero,
                fill: [0; 4],
                stroke: [0, 0, 255, 255],
                stroke_width: 2.0,
            },
            ..Element::default()
        };
        let connected = merge_connected_stroke_ids(&[seg_a, seg_b, seg_diff_color], "seg-a");
        assert_eq!(connected, vec!["seg-a".to_owned(), "seg-b".to_owned()]);

        // 3. Alt-Line draws symmetrically from the center out.
        let mut line_g = Gesture {
            tool: Tool::Line,
            symbol: "root".into(),
            frame: 0,
            layer: layer_id.clone(),
            origin: Pos2::ZERO,
            zoom: 1.0,
            mapping: StageMapping::identity(),
            pan: Vec2::ZERO,
            start: Pos2::new(100.0, 100.0),
            latest: Pos2::new(130.0, 110.0),
            points: vec![Pos2::new(100.0, 100.0), Pos2::new(130.0, 110.0)],
            pressures: vec![1.0, 1.0],
            tilts: vec![[0.0, 0.0], [0.0, 0.0]],
            shift: false,
            alt: true,
            targets: Vec::new(),
            eraser_state: None,
            gradient: None,
        };
        assert_eq!(
            line_gesture_points(&line_g),
            vec![Pos2::new(70.0, 90.0), Pos2::new(130.0, 110.0)]
        );
        line_g.alt = false;
        assert_eq!(
            line_gesture_points(&line_g),
            vec![Pos2::new(100.0, 100.0), Pos2::new(130.0, 110.0)]
        );

        // 4. Paint Bucket click-and-drag defines linear and radial gradient matrices.
        editor.authoring_modify.drawing_fill_gradient = Some(GradientPaint {
            kind: GradientKind::Linear,
            stops: vec![
                GradientStop {
                    ratio: 0,
                    color: [255, 0, 0, 255],
                },
                GradientStop {
                    ratio: 255,
                    color: [0, 0, 255, 255],
                },
            ],
            matrix: [0.1, 0.0, 0.0, 0.1, 0.0, 0.0],
            spread: GradientSpread::Extend,
            linear_rgb: false,
            focal_point_ratio: 0.0,
        });
        editor.authoring_tools.brush_lock_fill = false;
        let mut rect_el = Element {
            id: "bucket-rect".into(),
            kind: ElementKind::Path {
                commands: rectangle_path_commands(100.0, 100.0, RectangleOptions::default()),
                fill_rule: FillRule::NonZero,
                fill: [255, 255, 255, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        };
        editor.apply_bucket_gradient_to_element(
            &mut rect_el,
            Pos2::new(10.0, 50.0),
            Some(Pos2::new(90.0, 50.0)),
        );
        let ElementKind::PaintedPath {
            fill_gradient: Some(grad),
            ..
        } = &rect_el.kind
        else {
            panic!("expected gradient fill from bucket drag");
        };
        assert!((grad.matrix[4] - 50.0).abs() < 1e-3);
        assert!((grad.matrix[5] - 50.0).abs() < 1e-3);

        // 5. Eraser shape (Round vs Square) and Magic Wand smoothing labels/contours.
        assert_eq!(MagicWandSmoothing::Pixels.label(), "Pixels");
        assert_eq!(MagicWandSmoothing::Rough.label(), "Rough");
        assert_eq!(MagicWandSmoothing::Normal.label(), "Normal");
        assert_eq!(MagicWandSmoothing::Smooth.label(), "Smooth");
        assert_eq!(
            EraserShape::Round.brush_shape(),
            neoflash_ui::components::BrushShapeKind::Round
        );
        assert_eq!(
            EraserShape::Square.brush_shape(),
            neoflash_ui::components::BrushShapeKind::Square
        );

        // 6. Magic Wand bitmap contour extraction + vector fill threshold selection.
        let mut bmp_rgba = vec![0u8; 4 * 4 * 4];
        for y in 1..3 {
            for x in 1..3 {
                let i = (y * 4 + x) * 4;
                bmp_rgba[i..i + 4].copy_from_slice(&[200, 50, 50, 255]);
            }
        }
        let (contour, full_cov) =
            magic_wand_bitmap_contour(&bmp_rgba, 4, 4, 1, 1, 10, MagicWandSmoothing::Pixels);
        assert_eq!(contour.len(), 4);
        assert!(!full_cov);

        // 7. Info panel 9-point registration anchor (`TopLeft` vs `Center` vs `BottomRight`).
        editor.symbol_mut().timeline.layers[0].keyframes[0].elements = vec![Element {
            id: "info-rect".into(),
            transform: Transform {
                x: 20.0,
                y: 30.0,
                ..Transform::default()
            },
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 20.0,
                fill: [255, 0, 0, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        }];
        editor.set_selection(vec![SelectionTarget {
            layer: layer_id.clone(),
            element: "info-rect".into(),
        }]);
        let old_bounds = Rect::from_min_size(Pos2::new(20.0, 30.0), Vec2::new(40.0, 20.0));
        // Resizing W from 40 -> 80 with Center anchor shifts top-left X from 20 -> 0 so center stays at 40.
        editor.apply_info_bounds_edit_with_anchor(
            old_bounds,
            40.0,
            40.0,
            80.0,
            20.0,
            neoflash_ui::components::RegistrationPoint::Center,
        );
        let updated = &editor.symbol().timeline.layers[0].keyframes[0].elements[0];
        assert!((updated.transform.x - 0.0).abs() < 1e-3);
        editor.project.validate().unwrap();
    }

    #[test]
    fn object_drawing_partial_erase_carves_fills_and_strokes_for_round_and_square_brushes() {
        use crate::tests::{pen_click, rectangle_stage};

        let fill_contains = |el: &Element, pt: [f64; 2]| -> bool {
            let Some((fill, _, _)) = paint_parts(&el.kind) else {
                return false;
            };
            if fill[3] == 0 && paint_gradient(&el.kind).is_none() {
                return false;
            }
            let Some((cmds, rule)) = neoflash_core::element_world_commands(el) else {
                return false;
            };
            hit_test_path(&cmds, rule, pt, true, 0.0, FlattenOptions::default()).unwrap()
        };
        let stroke_contains = |el: &Element, pt: [f64; 2]| -> bool {
            let Some((_, stroke, width)) = paint_parts(&el.kind) else {
                return false;
            };
            if width <= 0.0 || stroke[3] == 0 {
                return false;
            }
            let Some((cmds, rule)) = neoflash_core::element_world_commands(el) else {
                return false;
            };
            hit_test_path(&cmds, rule, pt, false, width, FlattenOptions::default()).unwrap()
        };

        // 1. Erase fills: Square vs Round stamp at (100, 100) with size=20 (radius=10) on an
        // Object Drawing shape (`merge == false`, `Transform { x: 50, y: 50 }`, 100x100).
        // Corner (109, 109) is erased by Square and kept by Round; border stroke stays intact!
        for (shape, corner_erased) in [(EraserShape::Square, true), (EraserShape::Round, false)] {
            let (mut editor, ctx, page) = rectangle_stage();
            editor.workspace.drawing.object_drawing = true;
            editor.add_element(
                ElementKind::Rectangle {
                    width: 100.0,
                    height: 100.0,
                    fill: [60, 140, 220, 255],
                    stroke: [20, 30, 40, 255],
                    stroke_width: 4.0,
                },
                50.0,
                50.0,
            );
            let orig_id = editor.selected_element().unwrap().id.clone();
            editor.symbol_mut().timeline.layers[0].keyframes[0].elements[0].name =
                "hero_box".into();
            editor.history.clear();
            let before = editor.project.clone();

            editor.set_tool(Tool::Eraser);
            editor.authoring_tools.eraser_mode = EraserMode::Fills;
            editor.authoring_tools.eraser_shape = shape;
            editor.authoring_tools.eraser_size = 20.0;

            let stamp = page.min + Vec2::new(100.0, 100.0);
            pen_click(&mut editor, &ctx, 0.2, stamp, stamp);

            let els = &editor.symbol().timeline.layers[0].keyframes[0].elements;
            assert!(
                els.iter().all(|e| !e.merge),
                "Object Drawing partial erase must keep merge == false"
            );
            assert_eq!(els[0].id, orig_id);
            assert_eq!(els[0].name, "hero_box");
            assert!(
                !els.iter().any(|e| fill_contains(e, [100.0, 100.0])),
                "stamp center must be carved out of Object Drawing fill"
            );
            assert_eq!(
                !els.iter().any(|e| fill_contains(e, [109.0, 109.0])),
                corner_erased,
                "{shape:?} corner check at (109, 109)"
            );
            assert!(
                els.iter().any(|e| fill_contains(e, [65.0, 65.0])),
                "untouched Object Drawing fill region must remain intact"
            );
            assert!(
                els.iter().any(|e| stroke_contains(e, [50.0, 100.0]))
                    && els.iter().any(|e| stroke_contains(e, [150.0, 100.0])),
                "Erase fills must preserve the Object Drawing stroke"
            );
            assert_eq!(editor.history.undo_len(), 1);
            editor.project.validate().unwrap();
            editor.undo();
            assert_eq!(editor.project, before);
        }

        // 2. Erase lines (`EraserMode::Strokes`): cuts a gap in the Object Drawing stroke while
        // keeping the entire Object Drawing fill intact.
        {
            let (mut editor, ctx, page) = rectangle_stage();
            editor.workspace.drawing.object_drawing = true;
            editor.add_element(
                ElementKind::Rectangle {
                    width: 100.0,
                    height: 100.0,
                    fill: [60, 140, 220, 255],
                    stroke: [20, 30, 40, 255],
                    stroke_width: 4.0,
                },
                50.0,
                50.0,
            );
            editor.history.clear();
            let before = editor.project.clone();

            editor.set_tool(Tool::Eraser);
            editor.authoring_tools.eraser_mode = EraserMode::Strokes;
            editor.authoring_tools.eraser_size = 20.0;
            let top_mid = page.min + Vec2::new(100.0, 50.0);
            pen_click(&mut editor, &ctx, 0.2, top_mid, top_mid);

            let els = &editor.symbol().timeline.layers[0].keyframes[0].elements;
            assert!(els.iter().all(|e| !e.merge));
            assert!(
                !els.iter().any(|e| stroke_contains(e, [100.0, 50.0])),
                "Erase lines must carve the stroke at (100, 50)"
            );
            assert!(
                els.iter().any(|e| stroke_contains(e, [60.0, 50.0]))
                    && els.iter().any(|e| stroke_contains(e, [140.0, 50.0])),
                "Erase lines must keep untouched stroke segments"
            );
            assert!(
                els.iter().any(|e| fill_contains(e, [100.0, 55.0])),
                "Erase lines must leave Object Drawing fill untouched right under the brush"
            );
            assert_eq!(editor.history.undo_len(), 1);
            editor.project.validate().unwrap();
            editor.undo();
            assert_eq!(editor.project, before);
        }

        // 3. Erase normal (`EraserMode::StrokeSegments`): bisects BOTH fill and stroke of an
        // Object Drawing shape into `merge == false` fragments, preserving identity on primary!
        {
            let (mut editor, ctx, page) = rectangle_stage();
            editor.workspace.drawing.object_drawing = true;
            editor.add_element(
                ElementKind::Rectangle {
                    width: 120.0,
                    height: 80.0,
                    fill: [200, 80, 60, 255],
                    stroke: [20, 20, 20, 255],
                    stroke_width: 4.0,
                },
                100.0,
                100.0,
            );
            let orig_id = editor.selected_element().unwrap().id.clone();
            editor.symbol_mut().timeline.layers[0].keyframes[0].elements[0].name =
                "split_me".into();
            editor.history.clear();
            let before = editor.project.clone();

            editor.set_tool(Tool::Eraser);
            editor.authoring_tools.eraser_mode = EraserMode::StrokeSegments;
            editor.authoring_tools.eraser_size = 18.0;
            pen_click(
                &mut editor,
                &ctx,
                0.2,
                page.min + Vec2::new(160.0, 80.0),
                page.min + Vec2::new(160.0, 200.0),
            );

            let els = &editor.symbol().timeline.layers[0].keyframes[0].elements;
            assert!(els.iter().all(|e| !e.merge));
            assert_eq!(els[0].id, orig_id);
            assert_eq!(els[0].name, "split_me");
            assert!(
                els[1..]
                    .iter()
                    .all(|e| e.id != orig_id && e.name.is_empty())
            );
            assert!(!els.iter().any(|e| fill_contains(e, [160.0, 140.0])));
            assert!(els.iter().any(|e| fill_contains(e, [120.0, 140.0])));
            assert!(els.iter().any(|e| fill_contains(e, [200.0, 140.0])));
            assert!(!els.iter().any(|e| stroke_contains(e, [160.0, 100.0])));
            assert!(els.iter().any(|e| stroke_contains(e, [120.0, 100.0])));
            assert_eq!(editor.history.undo_len(), 1);
            editor.project.validate().unwrap();
            editor.undo();
            assert_eq!(editor.project, before);
        }

        // 4. Erase inside (`EraserMode::Inside`): carves ONLY the Object Drawing fill where the
        // stroke began, leaving an adjacent Object Drawing fill untouched.
        {
            let (mut editor, ctx, page) = rectangle_stage();
            editor.workspace.drawing.object_drawing = true;
            editor.add_element(
                ElementKind::Rectangle {
                    width: 60.0,
                    height: 60.0,
                    fill: [80, 180, 90, 255],
                    stroke: [0; 4],
                    stroke_width: 0.0,
                },
                80.0,
                100.0,
            );
            editor.add_element(
                ElementKind::Rectangle {
                    width: 60.0,
                    height: 60.0,
                    fill: [180, 80, 190, 255],
                    stroke: [0; 4],
                    stroke_width: 0.0,
                },
                150.0,
                100.0,
            );
            editor.history.clear();
            let before = editor.project.clone();

            editor.set_tool(Tool::Eraser);
            editor.authoring_tools.eraser_mode = EraserMode::Inside;
            editor.authoring_tools.eraser_size = 18.0;
            pen_click(
                &mut editor,
                &ctx,
                0.2,
                page.min + Vec2::new(110.0, 130.0),
                page.min + Vec2::new(180.0, 130.0),
            );

            let els = &editor.symbol().timeline.layers[0].keyframes[0].elements;
            assert!(els.iter().all(|e| !e.merge));
            assert!(
                !els.iter().any(|e| fill_contains(e, [110.0, 130.0])),
                "starting Object Drawing fill must be carved along the stroke"
            );
            assert!(
                els.iter().any(|e| fill_contains(e, [95.0, 110.0])),
                "untouched corner of starting Object Drawing fill remains"
            );
            assert!(
                els.iter().any(|e| fill_contains(e, [180.0, 130.0])),
                "second Object Drawing fill must remain completely untouched in Erase inside mode"
            );
            assert_eq!(editor.history.undo_len(), 1);
            editor.project.validate().unwrap();
            editor.undo();
            assert_eq!(editor.project, before);
        }
    }

    #[test]
    fn artistic_brush_presets_generate_distinct_valid_calligraphic_and_tapered_contours() {
        let spine: Vec<Pos2> = (0..=16)
            .map(|i| Pos2::new(40.0 + i as f32 * 10.0, 100.0))
            .collect();
        let pressures = vec![1.0_f32; spine.len()];

        for (preset, label, size, _, _) in ArtisticBrushPreset::ALL {
            let cmds = artistic_brush_outline(&spine, &pressures, size, preset, true, 0.22);
            assert!(
                !cmds.is_empty(),
                "{label} must emit non-empty vector fill commands"
            );
            validate_path_commands(&cmds).expect("valid PathCommand stream");
        }

        // Tapered Ink is measurably narrower near its tips than at its mid-stroke belly.
        let tapered = artistic_brush_outline(
            &spine,
            &pressures,
            24.0,
            ArtisticBrushPreset::TaperedInk,
            false,
            0.22,
        );
        assert!(
            hit_test_path(
                &tapered,
                FillRule::NonZero,
                [120.0, 110.0],
                true,
                0.0,
                FlattenOptions::default(),
            )
            .unwrap(),
            "mid-stroke of 24px Tapered Ink reaches y=110 (radius ~12)"
        );
        assert!(
            !hit_test_path(
                &tapered,
                FillRule::NonZero,
                [42.0, 110.0],
                true,
                0.0,
                FlattenOptions::default(),
            )
            .unwrap(),
            "tapered tip at x=42 must be much thinner than y=110"
        );

        // Calligraphic Nib (-35 deg) produces a markedly thicker stroke perpendicular to the nib
        // (+55 deg) than parallel to the nib (-35 deg).
        let along_nib = [
            Pos2::new(100.0, 100.0),
            Pos2::new(
                100.0 + 80.0 * (-35.0_f32).to_radians().cos(),
                100.0 + 80.0 * (-35.0_f32).to_radians().sin(),
            ),
        ];
        let across_nib = [
            Pos2::new(100.0, 100.0),
            Pos2::new(
                100.0 + 80.0 * (55.0_f32).to_radians().cos(),
                100.0 + 80.0 * (55.0_f32).to_radians().sin(),
            ),
        ];
        let thin_cmds = artistic_brush_outline(
            &along_nib,
            &[1.0, 1.0],
            20.0,
            ArtisticBrushPreset::CalligraphicNib,
            false,
            0.22,
        );
        let thick_cmds = artistic_brush_outline(
            &across_nib,
            &[1.0, 1.0],
            20.0,
            ArtisticBrushPreset::CalligraphicNib,
            false,
            0.22,
        );
        let area_of = |cmds: &[PathCommand]| -> f64 {
            flatten_path(cmds, FlattenOptions::default())
                .unwrap()
                .iter()
                .map(|c| {
                    let mut a = 0.0;
                    for i in 0..c.points.len() {
                        let p = c.points[i];
                        let q = c.points[(i + 1) % c.points.len()];
                        a += p[0] * q[1] - q[0] * p[1];
                    }
                    a.abs() * 0.5
                })
                .sum()
        };
        assert!(
            area_of(&thick_cmds) > area_of(&thin_cmds) * 2.2,
            "Calligraphic Nib cross-stroke area ({:.1}) must exceed along-nib area ({:.1}) by >2.2x",
            area_of(&thick_cmds),
            area_of(&thin_cmds)
        );

        // Bristle Stipple emits multiple textured bristle contours.
        let bristle = artistic_brush_outline(
            &spine,
            &pressures,
            16.0,
            ArtisticBrushPreset::BristleStipple,
            false,
            0.22,
        );
        let move_count = bristle
            .iter()
            .filter(|c| matches!(c, PathCommand::MoveTo { .. }))
            .count();
        assert!(
            move_count >= 12,
            "expected textured multi-contour bristle dabs"
        );
    }
}
