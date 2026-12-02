#[path = "stage_alpha_masks.rs"]
mod alpha_masks;
#[path = "panels/appearance.rs"]
pub(crate) mod appearance;
#[path = "../../neoflash-core/src/deco_spray.rs"]
pub(crate) mod deco_spray;
#[path = "../../neoflash-core/src/ik.rs"]
pub(crate) mod ik;
#[path = "panels/properties_movie_clip.rs"]
pub(crate) mod properties_movie_clip;
#[path = "panels/properties_tool.rs"]
pub(crate) mod properties_tool;

use crate::app::{Editor, Tool};
use crate::stage_mapping::StageMapping;
use crate::symbol_edit::SymbolEditEntry;
use crate::theme::UiPalette;
use eframe::egui::{
    self, Color32, FontFamily, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use neoflash_core::*;
use serde::Deserialize;
use std::collections::HashSet;

/// R-085: Paint Stage error text inside an NF2 plate so unthemed canvas artwork never hurts contrast.
pub(crate) fn paint_stage_error_plate(painter: &egui::Painter, origin: Pos2, message: &str) {
    let p = neoflash_ui::palette(painter.ctx());
    let font = neoflash_ui::typography::font(neoflash_ui::TextStyle::Small);
    let galley = painter.layout_no_wrap(message.to_owned(), font, p.danger_default);
    let pad = egui::vec2(
        neoflash_ui::tokens::space::s2(),
        neoflash_ui::tokens::space::s1(),
    );
    let rect = Rect::from_min_size(origin, galley.size() + pad * 2.0);
    let corner = egui::CornerRadius::same(neoflash_ui::tokens::radius::sm() as u8);
    painter.rect(
        rect,
        corner,
        p.bg_raised,
        Stroke::new(1.0_f32, p.border_subtle),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + pad, galley, p.danger_default);
}

/// Small enough to fit large imported documents into a laptop viewport.
pub(crate) const MIN_STAGE_ZOOM: f32 = 0.001;

#[derive(Clone, Default)]
struct SymbolContextClips {
    ids: Vec<String>,
    clips: Vec<RuntimeClip>,
}

impl SymbolContextClips {
    fn attach(&self, scene: &mut AuthoredScene, group_suffix: &str) {
        if self.ids.is_empty() {
            return;
        }
        for clip in &self.clips {
            if !scene.clips.iter().any(|existing| existing.id == clip.id) {
                scene.clips.push(clip.clone());
            }
        }
        for draw in &mut scene.draws {
            for id in &self.ids {
                if !draw.clip_ids.contains(id) {
                    draw.clip_ids.push(id.clone());
                }
            }
        }

        // Alpha/luminance masks must apply after the edited instance has composited its own
        // children. Wrap existing root groups instead of multiplying mask coverage per draw.
        if self
            .clips
            .iter()
            .any(|clip| clip.alpha_components.is_some() || clip.invert)
        {
            let group_id = format!("@symbol-edit-context:{group_suffix}");
            for group in &mut scene.mask_groups {
                if group.parent_id.is_none() {
                    group.parent_id = Some(group_id.clone());
                }
            }
            for draw in &mut scene.draws {
                if draw.mask_group.is_none() {
                    draw.mask_group = Some(group_id.clone());
                }
            }
            scene.mask_groups.push(AuthoredMaskGroup {
                id: group_id,
                parent_id: None,
                clip_ids: self.ids.clone(),
                blend_mode: BlendMode::Normal,
            });
        }
    }

    fn extend_from_branch(
        &mut self,
        scene: &AuthoredScene,
        placement: &str,
        branch_ids: impl Iterator<Item = String>,
    ) {
        let mut needed: HashSet<String> = branch_ids
            .filter(|id| !clip_is_inside_placement(id, placement))
            .collect();
        loop {
            let before = needed.len();
            let mut dependencies = Vec::new();
            for clip in scene.clips.iter().filter(|clip| needed.contains(&clip.id)) {
                dependencies.extend(
                    clip.components
                        .iter()
                        .flat_map(|component| component.clip_ids.iter().cloned()),
                );
                dependencies.extend(
                    clip.alpha_components
                        .iter()
                        .flatten()
                        .flat_map(|component| component.clip_ids.iter().cloned()),
                );
            }
            needed.extend(dependencies);
            if needed.len() == before {
                break;
            }
        }
        for id in needed {
            if !self.ids.contains(&id) {
                self.ids.push(id.clone());
            }
            if let Some(clip) = scene.clips.iter().find(|clip| clip.id == id)
                && !self.clips.iter().any(|existing| existing.id == id)
            {
                self.clips.push(clip.clone());
            }
        }
    }
}

fn clip_is_inside_placement(id: &str, placement: &str) -> bool {
    let Some(start) = id.find('[') else {
        return false;
    };
    let mut deserializer = serde_json::Deserializer::from_str(&id[start..]);
    Vec::<Id>::deserialize(&mut deserializer)
        .ok()
        .and_then(|path| path.into_iter().next())
        .is_some_and(|first| first == placement)
}

pub(crate) fn affine(m: [f64; 6], p: Pos2) -> Pos2 {
    Pos2::new(
        (m[0] * p.x as f64 + m[2] * p.y as f64 + m[4]) as f32,
        (m[1] * p.x as f64 + m[3] * p.y as f64 + m[5]) as f32,
    )
}
pub(crate) fn inverse(m: [f64; 6], p: Pos2) -> Option<Pos2> {
    if !p.is_finite() || m.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let d = m[0] * m[3] - m[1] * m[2];
    if !d.is_finite() || d.abs() < 1e-10 {
        return None;
    }
    let x = f64::from(p.x) - m[4];
    let y = f64::from(p.y) - m[5];
    let out = Pos2::new(
        ((m[3] * x - m[2] * y) / d) as f32,
        ((-m[1] * x + m[0] * y) / d) as f32,
    );
    out.is_finite().then_some(out)
}

fn reverse_mesh_winding(mesh: &mut egui::Mesh) {
    for tri in mesh.indices.as_chunks_mut::<3>().0 {
        tri.swap(1, 2);
    }
}
pub(crate) type StageInstanceMarkers = (Vec<(Id, Pos2, bool)>, Vec<(Id, Pos2)>);

fn color(c: Color, alpha: f64, tint: Option<Color32>) -> Color32 {
    let a = (c[3] as f64 * alpha).clamp(0., 255.) as u8;
    if let Some(t) = tint {
        Color32::from_rgba_unmultiplied(t.r(), t.g(), t.b(), a)
    } else {
        Color32::from_rgba_unmultiplied(c[0], c[1], c[2], a)
    }
}
fn text_galley(
    p: &egui::Painter,
    text: &str,
    font: &str,
    size: f64,
    c: Color32,
) -> std::sync::Arc<egui::Galley> {
    let named = FontFamily::Name(font.to_owned().into());
    let family = if p.ctx().fonts(|f| f.families().contains(&named)) {
        named
    } else {
        FontFamily::Proportional
    };
    p.layout_no_wrap(text.to_owned(), FontId::new(size as f32, family), c)
}
pub(crate) fn local_bounds(item: &DrawItem, p: &egui::Painter) -> Rect {
    match &item.kind {
        ElementKind::Rectangle { width, height, .. }
        | ElementKind::Ellipse { width, height, .. }
        | ElementKind::TextBox { width, height, .. }
        | ElementKind::Video { width, height } => {
            Rect::from_min_size(Pos2::ZERO, Vec2::new(*width as f32, *height as f32))
        }
        ElementKind::Bitmap { width, height, .. } => {
            Rect::from_min_size(Pos2::ZERO, Vec2::new(*width as f32, *height as f32))
        }
        ElementKind::Text {
            text,
            font_family,
            font_size,
            ..
        } => Rect::from_min_size(
            Pos2::ZERO,
            text_galley(p, text, font_family, *font_size, Color32::BLACK).size(),
        ),
        ElementKind::Instance { .. } => Rect::NOTHING,
        ElementKind::Path {
            commands,
            stroke_width,
            ..
        }
        | ElementKind::PaintedPath {
            commands,
            stroke_width,
            ..
        } => crate::vector::path_bounds_cached(commands, item.path_fingerprint)
            .map(|b| {
                let pad = if crate::vector::vector_paint_visibility(item)
                    .is_some_and(|v| v.stroke || !v.fill)
                {
                    *stroke_width as f32 / 2.
                } else {
                    0.
                };
                Rect::from_min_max(
                    Pos2::new(b.x_min as f32, b.y_min as f32),
                    Pos2::new(b.x_max as f32, b.y_max as f32),
                )
                .expand(pad)
            })
            .unwrap_or(Rect::NOTHING),
    }
}
pub(crate) fn world_bounds(item: &DrawItem, p: &egui::Painter) -> Rect {
    let [a, b, c, d, tx, ty] = item.transform;
    if b.abs() > 1e-9 || c.abs() > 1e-9 {
        match &item.kind {
            ElementKind::Path {
                commands,
                stroke_width,
                ..
            }
            | ElementKind::PaintedPath {
                commands,
                stroke_width,
                ..
            } => {
                return crate::vector::transformed_path_bounds_cached(
                    commands,
                    item.path_fingerprint,
                    item.transform,
                )
                .map(|bounds| {
                    let pad = if crate::vector::vector_paint_visibility(item)
                        .is_some_and(|v| v.stroke || !v.fill)
                    {
                        let half = (*stroke_width * 0.5).max(0.0);
                        let sx = a.hypot(c);
                        let sy = b.hypot(d);
                        Vec2::new((half * sx) as f32, (half * sy) as f32)
                    } else {
                        Vec2::ZERO
                    };
                    Rect::from_min_max(
                        Pos2::new(bounds.x_min as f32, bounds.y_min as f32),
                        Pos2::new(bounds.x_max as f32, bounds.y_max as f32),
                    )
                    .expand2(pad)
                })
                .unwrap_or(Rect::NOTHING);
            }
            ElementKind::Ellipse { width, height, .. }
                if *width >= 0.0 && *height >= 0.0 && width.is_finite() && height.is_finite() =>
            {
                let rx = *width * 0.5;
                let ry = *height * 0.5;
                let wx = a * rx + c * ry + tx;
                let wy = b * rx + d * ry + ty;
                let ex = (a * rx).hypot(c * ry);
                let ey = (b * rx).hypot(d * ry);
                return Rect::from_min_max(
                    Pos2::new((wx - ex) as f32, (wy - ey) as f32),
                    Pos2::new((wx + ex) as f32, (wy + ey) as f32),
                );
            }
            _ => {}
        }
    }
    let r = local_bounds(item, p);
    let mut bounds = Rect::NOTHING;
    for pt in [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
    ] {
        bounds.extend_with(affine(item.transform, pt));
    }
    bounds
}
pub(crate) fn hit_item(item: &DrawItem, painter: &egui::Painter, point: Pos2, zoom: f32) -> bool {
    hit_item_with_slop(item, painter, point, zoom, 0.0)
}
pub(crate) fn hit_item_with_slop(
    item: &DrawItem,
    painter: &egui::Painter,
    point: Pos2,
    zoom: f32,
    slop_px: f32,
) -> bool {
    hit_item_mapped_with_slop(item, item.transform, painter, point, zoom, slop_px)
}

pub(crate) fn hit_item_mapped_with_slop(
    item: &DrawItem,
    transform: [f64; 6],
    painter: &egui::Painter,
    point: Pos2,
    zoom: f32,
    slop_px: f32,
) -> bool {
    let Some(local) = inverse(transform, point) else {
        return false;
    };
    let bounds = local_bounds(item, painter);
    if bounds.is_negative() {
        return false;
    }
    let zoom = zoom.max(1e-3);
    let [a, b, c, d, _, _] = transform;
    let det_abs = (a * d - b * c).abs().max(1e-6);
    let trace = a * a + b * b + c * c + d * d;
    let disc = (trace * trace - 4.0 * det_abs * det_abs).max(0.0).sqrt();
    let min_sigma = ((trace - disc) * 0.5).max(0.0).sqrt().max(0.001);
    let max_scale = ((trace + disc) * 0.5).max(0.0).sqrt().max(0.001);
    let inv_x = (d.hypot(c) / det_abs).min(1e3);
    let inv_y = (b.hypot(a) / det_abs).min(1e3);
    let slop = slop_px.max(0.0);
    let slop_x = (f64::from(slop) * inv_x / f64::from(zoom)) as f32;
    let slop_y = (f64::from(slop) * inv_y / f64::from(zoom)) as f32;
    if !bounds.expand2(Vec2::new(slop_x, slop_y)).contains(local) {
        return false;
    }
    match &item.kind {
        ElementKind::Path {
            commands,
            fill_rule,
            stroke_width,
            ..
        }
        | ElementKind::PaintedPath {
            commands,
            fill_rule,
            stroke_width,
            ..
        } => {
            let Some(visibility) = crate::vector::vector_paint_visibility(item) else {
                return false;
            };
            let local_slop = f64::from(slop) / (min_sigma * f64::from(zoom));
            let base_stroke = if visibility.stroke { *stroke_width } else { 0. };
            let effective_stroke = if visibility.stroke || (visibility.fill && local_slop > 0.) {
                base_stroke + 2. * local_slop
            } else {
                0.
            };
            hit_test_path(
                commands,
                *fill_rule,
                [local.x as f64, local.y as f64],
                visibility.fill,
                effective_stroke,
                FlattenOptions {
                    tolerance: 0.25 / (max_scale * zoom as f64),
                    ..Default::default()
                },
            )
            .unwrap_or(false)
        }
        ElementKind::Ellipse { .. } => {
            let rx = (bounds.width() / 2. + slop_x).max(1e-6);
            let ry = (bounds.height() / 2. + slop_y).max(1e-6);
            let nx = (local.x - bounds.center().x) / rx;
            let ny = (local.y - bounds.center().y) / ry;
            nx * nx + ny * ny <= 1.
        }
        _ => true,
    }
}
#[derive(Clone, Copy)]
struct DrawStyle {
    origin: Pos2,
    zoom: f32,
    opacity: f64,
    tint: Option<Color32>,
    outlines: bool,
    bitmap_texture: Option<egui::TextureId>,
}
fn draw_item(p: &egui::Painter, item: &DrawItem, style: DrawStyle, retain_solid_paths: bool) {
    let DrawStyle {
        origin,
        zoom,
        opacity,
        tint,
        outlines,
        bitmap_texture,
    } = style;
    let screen = |pt: Pos2| origin + affine(item.transform, pt).to_vec2() * zoom;
    let reflected =
        (item.transform[0] * item.transform[3] - item.transform[1] * item.transform[2]) < 0.0;
    let alpha = opacity;
    let color = |value: Color, alpha: f64, tint: Option<Color32>| {
        color(item.color_transform.apply(value), alpha, tint)
    };
    let bitmap_fill = bitmap_texture.filter(|_| !outlines).and_then(|id| {
        crate::bitmaps::BitmapFillPaint::new(p.ctx(), item, id, self::color([255; 4], alpha, tint))
    });
    let has_mesh_fill = !outlines
        && bitmap_fill.is_none()
        && item
            .mesh_fill
            .as_ref()
            .is_some_and(VectorMeshPaint::has_visible_alpha);
    if let Some(paint) = bitmap_fill
        && let ElementKind::Path {
            commands,
            fill_rule,
            ..
        }
        | ElementKind::PaintedPath {
            commands,
            fill_rule,
            ..
        } = &item.kind
    {
        let scale = item.transform[0]
            .hypot(item.transform[1])
            .max(item.transform[2].hypot(item.transform[3]))
            .max(0.001);
        let tolerance = (0.25 / (scale * zoom as f64)).clamp(0.001, 1.) as f32;
        match crate::vector::tessellate_cached_with_fingerprint(
            commands,
            item.path_fingerprint,
            *fill_rule,
            None,
            tolerance,
        ) {
            Ok(geometry) => {
                p.add(Shape::mesh(paint.mesh(&geometry, screen)));
            }
            Err(error) => paint_stage_error_plate(p, screen(Pos2::ZERO), &error),
        }
    } else if has_mesh_fill && let Some(mesh_paint) = item.mesh_fill.as_ref() {
        let generated_cmds;
        let (cmds, rule): (&[PathCommand], FillRule) = match &item.kind {
            ElementKind::Path {
                commands,
                fill_rule,
                ..
            }
            | ElementKind::PaintedPath {
                commands,
                fill_rule,
                ..
            } => (commands, *fill_rule),
            ElementKind::Rectangle { width, height, .. } if *width > 0.0 && *height > 0.0 => {
                generated_cmds = rectangle_path_commands(*width, *height, Default::default());
                (&generated_cmds, FillRule::NonZero)
            }
            ElementKind::Ellipse { width, height, .. } if *width > 0.0 && *height > 0.0 => {
                generated_cmds = oval_path_commands(*width, *height, Default::default());
                (&generated_cmds, FillRule::NonZero)
            }
            _ => (&[], FillRule::NonZero),
        };
        if !cmds.is_empty() {
            let tess = mesh_paint.tessellate(None, item.color_transform);
            for batch in tess.partition_u16_batches() {
                let mut raw_mesh = egui::Mesh::default();
                raw_mesh.vertices.reserve(batch.vertices.len());
                for (pt, col) in &batch.vertices {
                    raw_mesh.colored_vertex(
                        screen(Pos2::new(pt[0] as f32, pt[1] as f32)),
                        self::color(*col, alpha, tint),
                    );
                }
                raw_mesh.indices.clone_from(&batch.indices);
                if reflected {
                    reverse_mesh_winding(&mut raw_mesh);
                }
                match crate::stage_clipping::clip_mesh_to_fill_commands(
                    &raw_mesh,
                    cmds,
                    item.path_fingerprint,
                    rule,
                    item.transform,
                    origin,
                    zoom,
                ) {
                    Ok(clipped) if !clipped.indices.is_empty() => {
                        p.add(Shape::mesh(clipped));
                    }
                    Ok(_) => {}
                    Err(error) => {
                        paint_stage_error_plate(p, screen(Pos2::ZERO), &error);
                        break;
                    }
                }
            }
        }
    }
    match &item.kind {
        ElementKind::Rectangle { fill, stroke, .. } | ElementKind::Ellipse { fill, stroke, .. } => {
            let stroke = if outlines {
                [90, 110, 130, 255]
            } else {
                *stroke
            };
            crate::stage_primitives::paint_primitive(
                p,
                item,
                origin,
                zoom,
                [
                    if has_mesh_fill {
                        Color32::TRANSPARENT
                    } else {
                        color(*fill, alpha, tint)
                    },
                    color(stroke, alpha, tint),
                ],
                outlines,
                bitmap_fill,
            );
        }
        ElementKind::Text {
            text,
            font_family,
            font_size,
            color: c,
        } => {
            let c = color(*c, alpha, tint);
            let galley = text_galley(p, text, font_family, *font_size, c);
            if outlines {
                let r = Rect::from_min_size(Pos2::ZERO, galley.size());
                let points = vec![
                    screen(r.left_top()),
                    screen(r.right_top()),
                    screen(r.right_bottom()),
                    screen(r.left_bottom()),
                ];
                p.add(Shape::closed_line(points, Stroke::new(1.0_f32, c)));
            } else {
                let shape = Shape::Text(egui::epaint::TextShape::new(Pos2::ZERO, galley, c));
                let primitives = p.ctx().tessellate(
                    vec![egui::epaint::ClippedShape {
                        clip_rect: Rect::EVERYTHING,
                        shape,
                    }],
                    p.ctx().pixels_per_point(),
                );
                for primitive in primitives {
                    if let egui::epaint::Primitive::Mesh(mut mesh) = primitive.primitive {
                        for vertex in &mut mesh.vertices {
                            vertex.pos = screen(vertex.pos);
                        }
                        if reflected {
                            reverse_mesh_winding(&mut mesh);
                        }
                        p.add(Shape::mesh(mesh));
                    }
                }
            }
        }
        ElementKind::TextBox {
            width,
            height,
            format,
            ..
        } => {
            let c = color(
                [
                    (format.color >> 16) as u8,
                    (format.color >> 8) as u8,
                    format.color as u8,
                    255,
                ],
                alpha,
                tint,
            );
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(*width as f32, *height as f32));
            let points = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
            ]
            .map(screen);
            if outlines {
                p.add(Shape::closed_line(points.to_vec(), Stroke::new(1.0_f32, c)));
            } else if let Err(error) = crate::text_boxes::paint(p, &item.kind, c, reflected, screen)
            {
                p.add(Shape::closed_line(
                    points.to_vec(),
                    Stroke::new(1.0_f32, neoflash_ui::palette(p.ctx()).danger_default),
                ));
                paint_stage_error_plate(p, points[0], &format!("Text preview: {error}"));
            }
        }
        ElementKind::Video { width, height } => {
            if *width <= 0. || *height <= 0. {
                return;
            }
            let palette = UiPalette::current(p.ctx());
            let foreground = color(palette.muted_text.to_array(), alpha, tint);
            let background = color(palette.window_fill.to_array(), alpha, tint);
            let w = *width as f32;
            let h = *height as f32;
            let mut points = [
                Pos2::ZERO,
                Pos2::new(w, 0.),
                Pos2::new(w, h),
                Pos2::new(0., h),
            ]
            .map(screen);
            let ppp = p.ctx().pixels_per_point();
            let matrix = item.transform;
            let scale = zoom as f64 * ppp as f64;
            if (matrix[0] * scale - 1.).abs() <= 0.001
                && (matrix[3] * scale - 1.).abs() <= 0.001
                && (matrix[1] * scale).abs() <= 0.001
                && (matrix[2] * scale).abs() <= 0.001
            {
                let top_left = (points[0].to_vec2() * ppp).round() / ppp;
                points = [
                    top_left.to_pos2(),
                    (top_left + Vec2::new(w / ppp, 0.)).to_pos2(),
                    (top_left + Vec2::new(w / ppp, h / ppp)).to_pos2(),
                    (top_left + Vec2::new(0., h / ppp)).to_pos2(),
                ];
            }
            if outlines {
                p.add(Shape::closed_line(
                    points.to_vec(),
                    Stroke::new(1.0_f32, foreground),
                ));
            } else if let Some(texture) = bitmap_texture {
                let mut mesh = egui::Mesh::with_texture(texture);
                let uvs = [
                    Pos2::new(0., 0.),
                    Pos2::new(1., 0.),
                    Pos2::new(1., 1.),
                    Pos2::new(0., 1.),
                ];
                let c = self::color([255, 255, 255, 255], alpha, tint);
                for (pos, uv) in points.into_iter().zip(uvs) {
                    mesh.vertices
                        .push(egui::epaint::Vertex { pos, uv, color: c });
                }
                mesh.indices.extend_from_slice(if reflected {
                    &[0, 2, 1, 0, 3, 2]
                } else {
                    &[0, 1, 2, 0, 2, 3]
                });
                p.add(Shape::mesh(mesh));
            } else {
                let mut quad_poly = points.to_vec();
                if reflected {
                    quad_poly.reverse();
                }
                p.add(Shape::convex_polygon(
                    quad_poly,
                    background,
                    Stroke::new(1.0_f32, foreground),
                ));
                let r = w.min(h) * 0.12;
                let center = Pos2::new(w * 0.5, h * 0.4);
                let mut tri_poly = [
                    Pos2::new(center.x - r * 0.6, center.y - r),
                    Pos2::new(center.x + r, center.y),
                    Pos2::new(center.x - r * 0.6, center.y + r),
                ]
                .map(screen)
                .to_vec();
                if reflected {
                    tri_poly.reverse();
                }
                p.add(Shape::convex_polygon(tri_poly, foreground, Stroke::NONE));
                let galley = p.layout_no_wrap(
                    "VIDEO · browser playback".into(),
                    FontId::proportional((w / 18.).min(h / 9.).clamp(1., 16.)),
                    foreground,
                );
                let position = Pos2::new((w - galley.size().x) * 0.5, h * 0.7);
                let primitives = p.ctx().tessellate(
                    vec![egui::epaint::ClippedShape {
                        clip_rect: Rect::EVERYTHING,
                        shape: Shape::Text(egui::epaint::TextShape::new(
                            position, galley, foreground,
                        )),
                    }],
                    p.ctx().pixels_per_point(),
                );
                for primitive in primitives {
                    if let egui::epaint::Primitive::Mesh(mut mesh) = primitive.primitive {
                        for vertex in &mut mesh.vertices {
                            vertex.pos = screen(vertex.pos);
                        }
                        if reflected {
                            reverse_mesh_winding(&mut mesh);
                        }
                        p.add(Shape::mesh(mesh));
                    }
                }
            }
        }
        ElementKind::Bitmap { width, height, .. } => {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(*width as f32, *height as f32));
            let mut points = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
            ]
            .map(screen);
            // AUTO snapping only applies to a unit mapping into physical preview pixels.
            let ppp = p.ctx().pixels_per_point();
            let matrix = item.transform;
            let scale = zoom as f64 * ppp as f64;
            if (matrix[0] * scale - 1.).abs() <= 0.001
                && (matrix[3] * scale - 1.).abs() <= 0.001
                && (matrix[1] * scale).abs() <= 0.001
                && (matrix[2] * scale).abs() <= 0.001
            {
                let top_left = (points[0].to_vec2() * ppp).round() / ppp;
                points = [
                    top_left.to_pos2(),
                    (top_left + Vec2::new(*width as f32 / ppp, 0.)).to_pos2(),
                    (top_left + Vec2::new(*width as f32 / ppp, *height as f32 / ppp)).to_pos2(),
                    (top_left + Vec2::new(0., *height as f32 / ppp)).to_pos2(),
                ];
            }
            if outlines {
                p.add(Shape::closed_line(
                    points.to_vec(),
                    Stroke::new(1.0_f32, color([90, 110, 130, 255], alpha, tint)),
                ));
            } else if let Some(texture) = bitmap_texture {
                let mut mesh = egui::Mesh::with_texture(texture);
                let uvs = [
                    Pos2::new(0., 0.),
                    Pos2::new(1., 0.),
                    Pos2::new(1., 1.),
                    Pos2::new(0., 1.),
                ];
                let c = self::color([255, 255, 255, 255], alpha, tint);
                for (pos, uv) in points.into_iter().zip(uvs) {
                    mesh.vertices
                        .push(egui::epaint::Vertex { pos, uv, color: c });
                }
                mesh.indices.extend_from_slice(if reflected {
                    &[0, 2, 1, 0, 3, 2]
                } else {
                    &[0, 1, 2, 0, 2, 3]
                });
                p.add(Shape::mesh(mesh));
            } else {
                p.add(Shape::closed_line(
                    points.to_vec(),
                    Stroke::new(
                        1.0_f32,
                        crate::theme::UiPalette::current(p.ctx()).error_text,
                    ),
                ));
                p.line_segment(
                    [points[0], points[2]],
                    Stroke::new(
                        1.0_f32,
                        crate::theme::UiPalette::current(p.ctx()).error_text,
                    ),
                );
                p.line_segment(
                    [points[1], points[3]],
                    Stroke::new(
                        1.0_f32,
                        crate::theme::UiPalette::current(p.ctx()).error_text,
                    ),
                );
            }
        }
        ElementKind::Instance { .. } => {}
        ElementKind::PaintedPath {
            commands,
            fill_rule,
            fill,
            stroke,
            stroke_width,
            fill_gradient,
            stroke_gradient,
        } if !outlines => {
            crate::vector::paint_gradient_path(
                p,
                commands,
                item.path_fingerprint,
                *fill_rule,
                *stroke_width,
                if bitmap_fill.is_some() || has_mesh_fill {
                    (&[0; 4], None)
                } else {
                    (fill, fill_gradient.as_ref())
                },
                (stroke, stroke_gradient.as_ref()),
                screen,
                |c| color(c, alpha, tint),
            );
        }
        ElementKind::Path {
            commands,
            fill_rule,
            fill,
            stroke,
            stroke_width,
        }
        | ElementKind::PaintedPath {
            commands,
            fill_rule,
            fill,
            stroke,
            stroke_width,
            ..
        } => {
            let scale = (item.transform[0].hypot(item.transform[1]))
                .max(item.transform[2].hypot(item.transform[3]))
                .max(0.001);
            let paint = crate::vector::PathPaint {
                rule: *fill_rule,
                fill: if outlines || bitmap_fill.is_some() || has_mesh_fill {
                    Color32::TRANSPARENT
                } else {
                    color(*fill, alpha, tint)
                },
                stroke: if outlines {
                    color([90, 110, 130, 255], alpha, tint)
                } else {
                    color(*stroke, alpha, tint)
                },
                width: if outlines {
                    1. / (scale * zoom as f64)
                } else {
                    *stroke_width
                },
                tolerance: (0.25 / (scale * zoom as f64)).clamp(0.001, 1.) as f32,
                fingerprint: item.path_fingerprint,
            };
            if retain_solid_paths {
                crate::vector::paint_retained_stage_path(
                    p,
                    item,
                    commands,
                    paint,
                    origin,
                    zoom,
                    if outlines {
                        crate::vector::RetainedPathStyle::Outline
                    } else {
                        crate::vector::RetainedPathStyle::Artwork
                    },
                );
            } else {
                crate::vector::paint_path(p, commands, paint, screen);
            }
        }
    }
}

impl Editor {
    pub fn stage(&mut self, ctx: &egui::Context) {
        self.handle_stage_accesskit_actions(ctx);
        let palette = UiPalette::current(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette.pasteboard))
            .show(ctx, |ui| {
                // Stage toolbar docked as an edit bar (R-053): a strip above the canvas, so the
                // toolbar and breadcrumb never cover artwork.
                ui.spacing_mut().item_spacing.y = 0.;
                let edit_bar = (self.workspace.stage_toolbar
                    == crate::workspace::StageToolbarMode::EditBar)
                    .then(|| {
                        let height =
                            neoflash_ui::metrics::control() + neoflash_ui::tokens::space::s2();
                        ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), height),
                            Sense::hover(),
                        )
                        .0
                    });
                let avail = ui.available_size();
                let (rect, response) =
                    ui.allocate_exact_size(avail.max(Vec2::splat(1.)), Sense::click_and_drag());
                let stage_press = ui.input(|input| {
                    input.events.iter().find_map(|event| match event {
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            ..
                        } if rect.contains(*pos) => Some(*pos),
                        _ => None,
                    })
                });
                if stage_press.is_some_and(|pos| {
                    ui.ctx()
                        .layer_id_at(pos)
                        .is_none_or(|layer| layer == ui.layer_id())
                }) {
                    self.timeline_edit.focused = false;
                }
                let size = Vec2::new(self.project.width as f32, self.project.height as f32);
                let startup_default = self.stage_view.fitted_zoom.is_none()
                    && self.stage_view.last_stage_size.is_none()
                    && (self.zoom - 0.75).abs() < 1e-6
                    && self.pan == Vec2::ZERO;
                if self.zoom != 0.
                    && !startup_default
                    && self.stage_view.auto_fit
                    && (self
                        .stage_view
                        .fitted_zoom
                        .is_none_or(|fit| (self.zoom - fit).abs() > 1e-4)
                        || self.pan != Vec2::ZERO)
                {
                    self.stage_view.auto_fit = false;
                }
                let stage_resized = self
                    .stage_view
                    .last_stage_size
                    .is_none_or(|prev| (prev - rect.size()).length_sq() > 0.25);
                if self.zoom == 0. || (self.stage_view.auto_fit && stage_resized) {
                    let fit = ((rect.width() - 60.) / size.x)
                        .min((rect.height() - 60.) / size.y)
                        .clamp(MIN_STAGE_ZOOM, 2.);
                    self.zoom = fit;
                    self.pan = Vec2::ZERO;
                    self.stage_view.auto_fit = true;
                    self.stage_view.fitted_zoom = Some(fit);
                    self.stage_view.last_stage_size = Some(rect.size());
                }
                // Tools and hover targets refine this during the frame; `show_stage_cursor` paints it.
                self.stage_cursor = Some(crate::stage_cursor::tool_cursor_precise(
                    self.tool,
                    self.workspace.drawing.precise_cursors,
                ));
                if response.hovered() {
                    let zoom_delta = ctx.input(|input| input.zoom_delta());
                    if (zoom_delta - 1.0).abs() > 1e-4 {
                        self.end_vector_pointer_phase();
                        self.cancel_selection_gesture();
                        self.shape_draft = None;
                        if self.vector.point_drag.is_some() {
                            self.cancel_vector();
                        }
                        let old_zoom = self.zoom;
                        let new_zoom = (old_zoom * zoom_delta).clamp(MIN_STAGE_ZOOM, 8.0);
                        if let Some(pointer) = ctx.input(|i| i.pointer.latest_pos()) {
                            let rel = pointer - rect.center() - self.pan;
                            self.pan -= rel * (new_zoom / old_zoom - 1.0);
                        }
                        self.zoom = new_zoom;
                        self.mark_manual_stage_view();
                    }
                    let delta = ctx.input(|input| input.smooth_scroll_delta);
                    if delta != Vec2::ZERO {
                        self.end_vector_pointer_phase();
                        self.cancel_selection_gesture();
                        self.shape_draft = None;
                        if self.vector.point_drag.is_some() {
                            self.cancel_vector();
                        }
                        if ctx.input(|input| input.modifiers.command) {
                            self.zoom = (self.zoom * (1. + delta.y * 0.002)).clamp(MIN_STAGE_ZOOM, 4.);
                        } else {
                            self.pan += delta;
                        }
                        self.mark_manual_stage_view();
                    }
                }
                let isolated = self.edit_context_is_isolated();
                let page = Rect::from_center_size(rect.center() + self.pan, size * self.zoom);
                let origin = if isolated { page.center() } else { page.min };
                let mapping = match self.edit_local_to_context_matrix() {
                    Ok(matrix) => match StageMapping::try_new(matrix) {
                        Ok(mapping) => mapping,
                        Err(error) => {
                            self.message(format!(
                                "In-place symbol context became invalid: {error}. Returned to the nearest valid level."
                            ));
                            self.normalize_symbol_edit_session();
                            StageMapping::identity()
                        }
                    },
                    Err(error) => {
                        self.message(error.message());
                        self.normalize_symbol_edit_session();
                        StageMapping::identity()
                    }
                };
                self.stage_view_input(ui, rect, mapping, origin);
                self.scale9_guide_input(ui, rect, origin, mapping);
                self.shape_hint_input(ui, rect, page, origin, mapping);
                self.motion_curve_input(ui, rect, origin, mapping);
                self.motion_path_input(ui, rect, origin, mapping);
                self.stage_ab_split_input(ui, rect, page);
                let had_library_drag = self.library_panel.drag.is_some();
                let prev_selection = self.selection.targets.clone();
                self.stage_file_drop(ui, rect, origin, mapping);
                self.stage_library_drop(ui, rect, origin, mapping);
                if !self.selection.is_empty()
                    && (self.selection.targets != prev_selection
                        || (had_library_drag && self.library_panel.drag.is_none()))
                {
                    self.timeline_edit.focused = false;
                    if self
                        .selected_frame_range()
                        .is_some_and(|(start, end, _)| start == end)
                    {
                        self.clear_timeline_frame_selection();
                    }
                }
                let visible_page = page.intersect(rect);
                let center = if visible_page.is_positive() {
                    visible_page.center()
                } else {
                    page.center()
                };
                let paste_center = mapping.screen_to_edit(origin, self.zoom, center);
                self.remember_paste_view([
                    f64::from(paste_center.x),
                    f64::from(paste_center.y),
                ]);
                let p = ui.painter_at(rect);
                p.rect_filled(page.translate(Vec2::new(3., 4.)), 0, palette.stage_shadow);
                p.rect_filled(page, 0, color(self.project.background, 1., None));
                if !self.stage_view.prefs.grid_over_objects {
                    self.paint_stage_grid(&p, page, mapping, origin);
                }
                let content = p.with_clip_rect(rect);
                if self.edit_depth() > 1 {
                    let registration = mapping.edit_to_screen(origin, self.zoom, Pos2::ZERO);
                    content.line_segment(
                        [
                            registration - Vec2::new(8., 0.),
                            registration + Vec2::new(8., 0.),
                        ],
                        Stroke::new(1.0_f32, palette.origin_cross),
                    );
                    content.line_segment(
                        [
                            registration - Vec2::new(0., 8.),
                            registration + Vec2::new(0., 8.),
                        ],
                        Stroke::new(1.0_f32, palette.origin_cross),
                    );
                }
                let id = self.symbol_id().to_owned();
                let simple_button_consumed =
                    self.update_simple_buttons_stage(ui, &p, rect, mapping, origin);
                let mut authored_scene = self.current_authored_scene(self.show_layer_masking(ctx));
                let (live_preview_consumed, live_preview_changed) = self
                    .update_live_preview_stage(ui, &p, rect, mapping, origin, &authored_scene);
                if live_preview_changed {
                    authored_scene = self.current_authored_scene(self.show_layer_masking(ctx));
                }
                let preview_consumed = simple_button_consumed || live_preview_consumed;
                let symbol_context_clips = self.paint_symbol_edit_context(
                    &content,
                    origin,
                    self.show_layer_masking(ctx),
                );
                let mut displayed_scene = mapping.map_scene(&authored_scene);
                symbol_context_clips.attach(&mut displayed_scene, "active");
                // Edit multiple frames shows every keyframe in the onion range opaque.
                let multiple = self.timeline_edit.edit_multiple;
                if self.onion || multiple {
                    let (start, end) = self.onion_range();
                    let last = self.symbol().timeline.frame_count.saturating_sub(1);
                    let frames: Vec<u32> = if multiple {
                        self.edit_multiple_key_frames()
                    } else {
                        (start..=end.min(last)).collect()
                    };
                    let eval_project = self.project_for_stage_eval();
                    let masking = self.show_layer_masking(ctx);
                    let raw_ghosts: Vec<(u32, AuthoredScene)> = frames
                        .into_iter()
                        .filter(|&frame| frame != self.frame)
                        .map(|frame| {
                            let mut scene =
                                evaluate_scene(&eval_project, &id, frame, true, masking);
                            crate::preview::prepare_stage_path_fingerprints(&mut scene);
                            (frame, scene)
                        })
                        .collect();
                    let outlines = self.onion_outlines && !multiple;
                    type AuthoredKey<'a> = (&'a [Id], &'a [Id]);
                    type AuthoredEntries<'a> = Vec<(usize, &'a DrawItem)>;
                    let mut authored_by_key: std::collections::HashMap<
                        AuthoredKey<'_>,
                        AuthoredEntries<'_>,
                    > = std::collections::HashMap::new();
                    if !multiple && !raw_ghosts.is_empty() {
                        authored_by_key.reserve(authored_scene.draws.len());
                        for (idx, cur) in authored_scene.draws.iter().enumerate() {
                            authored_by_key
                                .entry((cur.item.instance_path.as_slice(), cur.clip_ids.as_slice()))
                                .or_default()
                                .push((idx, &cur.item));
                        }
                    }
                    let backdrop_len = if outlines || multiple || raw_ghosts.is_empty() {
                        0
                    } else {
                        let mut matched_authored = vec![false; authored_scene.draws.len()];
                        for (_, g) in &raw_ghosts {
                            for d in &g.draws {
                                if let Some(entries) = authored_by_key
                                    .get(&(d.item.instance_path.as_slice(), d.clip_ids.as_slice()))
                                {
                                    for &(idx, cur_item) in entries {
                                        if !matched_authored[idx] && *cur_item == d.item {
                                            matched_authored[idx] = true;
                                        }
                                    }
                                }
                            }
                        }
                        let count = matched_authored.iter().take_while(|&&m| m).count();
                        if count < authored_scene.draws.len() {
                            count
                        } else {
                            0
                        }
                    };
                    if outlines {
                        self.paint_authored_scene(
                            &content,
                            &displayed_scene,
                            DrawStyle {
                                origin,
                                zoom: self.zoom,
                                opacity: 1.,
                                tint: None,
                                outlines: false,
                                bitmap_texture: None,
                            },
                        );
                    } else if backdrop_len > 0 {
                        let mut backdrop_scene = mapping.map_scene(&AuthoredScene {
                            draws: authored_scene.draws[..backdrop_len].to_vec(),
                            clips: authored_scene.clips.clone(),
                            mask_groups: authored_scene.mask_groups.clone(),
                        });
                        symbol_context_clips.attach(&mut backdrop_scene, "onion-backdrop");
                        self.paint_authored_scene(
                            &content,
                            &backdrop_scene,
                            DrawStyle {
                                origin,
                                zoom: self.zoom,
                                opacity: 1.,
                                tint: None,
                                outlines: false,
                                bitmap_texture: None,
                            },
                        );
                    }
                    for (frame, mut ghost) in raw_ghosts {
                        if !multiple {
                            let filtered: Vec<_> = ghost
                                .draws
                                .iter()
                                .filter(|d| {
                                    !authored_by_key
                                        .get(&(
                                            d.item.instance_path.as_slice(),
                                            d.clip_ids.as_slice(),
                                        ))
                                        .is_some_and(|entries| {
                                            entries.iter().any(|(_, cur_item)| *cur_item == &d.item)
                                        })
                                })
                                .cloned()
                                .collect();
                            if !filtered.is_empty() {
                                ghost.draws = filtered;
                            }
                        }
                        let opacity = self.onion_frame_opacity(frame);
                        let tint = if multiple {
                            None
                        } else if frame < self.frame {
                            Some(palette.onion_before)
                        } else {
                            Some(palette.onion_after)
                        };
                        let mut ghost = mapping.map_scene(&ghost);
                        symbol_context_clips.attach(&mut ghost, &format!("onion-{frame}"));
                        self.paint_authored_scene(
                            &content,
                            &ghost,
                            DrawStyle {
                                origin,
                                zoom: self.zoom,
                                opacity,
                                tint,
                                outlines,
                                bitmap_texture: None,
                            },
                        );
                    }
                    if !outlines {
                        let fg_scene = if backdrop_len > 0 {
                            AuthoredScene {
                                draws: authored_scene.draws[backdrop_len..].to_vec(),
                                clips: authored_scene.clips.clone(),
                                mask_groups: authored_scene.mask_groups.clone(),
                            }
                        } else {
                            authored_scene.clone()
                        };
                        let mut fg_scene = mapping.map_scene(&fg_scene);
                        symbol_context_clips.attach(&mut fg_scene, "onion-foreground");
                        self.paint_authored_scene(
                            &content,
                            &fg_scene,
                            DrawStyle {
                                origin,
                                zoom: self.zoom,
                                opacity: 1.,
                                tint: None,
                                outlines: false,
                                bitmap_texture: None,
                            },
                        );
                    }
                } else {
                    self.paint_authored_scene(
                        &content,
                        &displayed_scene,
                        DrawStyle {
                            origin,
                            zoom: self.zoom,
                            opacity: 1.,
                            tint: None,
                            outlines: false,
                            bitmap_texture: None,
                        },
                    );
                }
                self.paint_stage_ab_comparison_overlay(&content, page, self.zoom);
                let interactive_scene =
                    self.interactive_authored_scene(authored_scene, self.show_layer_masking(ctx));
                let scene: Vec<_> = interactive_scene
                    .draws
                    .into_iter()
                    .map(|draw| draw.item)
                    .collect();
                if let Some(warning) = self.bitmap_textures.take_warning() {
                    self.message(warning);
                }
                if let Some(warning) = self.video_textures.take_warning() {
                    self.message(warning);
                }
                if self.stage_view.prefs.grid_over_objects {
                    self.paint_stage_grid(&p, page, mapping, origin);
                }
                p.rect_stroke(
                    page,
                    0,
                    Stroke::new(1.0_f32, palette.stage_border),
                    StrokeKind::Outside,
                );
                self.paint_motion_path(&p, origin, mapping);
                self.paint_scale9_guides(&p, rect, origin, mapping);
                self.paint_stage_guides(&p, rect, mapping, origin);
                let quick_stage_exit = !preview_consumed
                    && (self.take_empty_stage_double_click(
                        ui, &p, origin, mapping, &scene, &response,
                    ) || self.take_empty_stage_exit_release(ui, &response));
                if !preview_consumed && !quick_stage_exit {
                    let live_deform_consumed = self.stage_live_deform_gizmos_and_gestures(
                        ui, &p, origin, mapping, rect, &scene,
                    );
                    let sticky_consumed = live_deform_consumed
                        || self.stage_sticky_workflow_step(ui, &p, origin, mapping, rect, &scene);
                    let extended_tool = sticky_consumed
                        || self.authoring_tool_stage(ui, &p, origin, mapping, rect, &scene);
                    if self.tool == Tool::Lasso {
                        // Lasso owns its input, but its completed selection still needs the
                        // shared selection chrome. This path paints only for non-arrow tools.
                        self.selection_stage(ui, &p, mapping, origin, &scene, &response);
                    }
                    if !extended_tool {
                        let zoom = self.zoom;
                        let to_local = |pos: Pos2| mapping.screen_to_edit(origin, zoom, pos);
                        let on_path_handle = self.tool == Tool::Subselect
                            && (self.selected_sampled().is_some_and(|e| {
                                if let Some(commands) = crate::vector::editable_element_commands(&e)
                                {
                                    let matrix = transform_matrix(e.transform);
                                    response.interact_pointer_pos().is_some_and(|pos| {
                                        crate::vector::handles(&commands).iter().any(|h| {
                                            mapping
                                                .edit_to_screen(
                                                    origin,
                                                    zoom,
                                                    affine(matrix, h.point),
                                                )
                                                .distance(pos)
                                                < 8.
                                        })
                                    })
                                } else {
                                    false
                                }
                            }) || ((ui.input(|i| {
                                i.modifiers.alt
                                    || i.events.iter().any(|e| {
                                        matches!(
                                            e,
                                            egui::Event::PointerButton {
                                                pressed: true,
                                                modifiers,
                                                ..
                                            } if modifiers.alt
                                        )
                                    })
                            }) || response.double_clicked())
                                && response.interact_pointer_pos().is_some_and(|pos| {
                                    self.on_selected_path_segment(origin, mapping, pos)
                                })));
                        let clicked = response.clicked() && !self.stage_view.guide_pointer;
                        if clicked
                            && self.tool == Tool::Subselect
                            && !on_path_handle
                            && self.vector.point_drag.is_none()
                            && let Some(pos) = response.interact_pointer_pos()
                        {
                            if let Some(target) =
                                self.pick_placement(&scene, &p, to_local(pos), mapping)
                            {
                                if self
                                    .selected_frame_range()
                                    .is_some_and(|(start, end, _)| start == end)
                                {
                                    self.clear_timeline_frame_selection();
                                }
                                self.set_selection(vec![target]);
                            } else {
                                self.clear_selection();
                                self.clear_timeline_frame_selection();
                            }
                        }
                        self.selection_stage(ui, &p, mapping, origin, &scene, &response);
                        let text_edit_consumed =
                            self.stage_text_edit_stage(ui, &p, mapping, origin, rect, &scene);
                        self.shape_stage(ui, &p, mapping, origin, page, rect);
                        if !text_edit_consumed
                            && clicked
                            && self.tool == Tool::Text
                            && let Some(pos) = response.interact_pointer_pos()
                            && rect.contains(pos)
                        {
                            let local = to_local(pos);
                            self.create_stage_text(ctx, local, None);
                        }
                        self.paint_stage_text_edit_overlay(&p, mapping, origin);
                        self.vector_stage(ui, &content, origin, mapping, page, &response);
                    }
                }
                if !preview_consumed && !quick_stage_exit {
                    self.remember_empty_stage_click(ui, &p, origin, mapping, &scene, &response);
                }
                if !self.playing {
                    self.paint_stage_instance_markers(&p, origin, mapping, &scene);
                }
                self.paint_shape_hints(&p, origin, mapping);
                self.paint_snap_ring(&p);
                self.stage_context_menu(&response, &scene, &p, mapping, origin);
                self.stage_rulers(ctx, rect, mapping, origin);
                if let Some(bar) = edit_bar {
                    self.stage_edit_bar(ui, bar);
                }
                self.stage_chrome(ui, rect);
                self.emit_stage_accesskit_tree(
                    ctx,
                    &p,
                    rect,
                    origin,
                    mapping,
                    response.id,
                    &displayed_scene.draws,
                );
                self.show_stage_cursor(ctx, rect, ui.layer_id());
            });
    }

    /// Screen positions of authoring-only `(empty_instance_markers, selected_registration_crosshairs)`
    /// on the active edited timeline when `!self.playing`. Never emitted into published exports.
    pub(crate) fn stage_instance_markers(
        &self,
        scene: &[DrawItem],
        origin: Pos2,
        mapping: StageMapping,
    ) -> StageInstanceMarkers {
        if self.playing {
            return (Vec::new(), Vec::new());
        }
        let mut empty_markers = Vec::new();
        for (target, element) in self.empty_editable_instances(scene) {
            if !element.transform.x.is_finite() || !element.transform.y.is_finite() {
                continue;
            }
            let center = mapping.edit_to_screen(
                origin,
                self.zoom,
                Pos2::new(element.transform.x as f32, element.transform.y as f32),
            );
            let is_selected = self.selection.targets.contains(&target);
            empty_markers.push((element.id, center, is_selected));
        }
        let mut reg_crosshairs = Vec::new();
        for (_target, element) in self.sampled_targets() {
            if matches!(element.kind, ElementKind::Instance { .. })
                && element.transform.x.is_finite()
                && element.transform.y.is_finite()
            {
                let center = mapping.edit_to_screen(
                    origin,
                    self.zoom,
                    Pos2::new(element.transform.x as f32, element.transform.y as f32),
                );
                reg_crosshairs.push((element.id, center));
            }
        }
        (empty_markers, reg_crosshairs)
    }

    fn paint_stage_instance_markers(
        &self,
        p: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        scene: &[DrawItem],
    ) {
        let (empty_markers, reg_crosshairs) = self.stage_instance_markers(scene, origin, mapping);
        if empty_markers.is_empty() && reg_crosshairs.is_empty() {
            return;
        }
        let pal = neoflash_ui::palette(p.ctx());
        let halo_stroke = Stroke::new(2.5_f32, pal.bg_panel.gamma_multiply(0.9));
        let empty_ids: HashSet<&str> = empty_markers.iter().map(|(id, _, _)| id.as_str()).collect();

        for (_id, center, is_selected) in &empty_markers {
            let stroke_color = if *is_selected {
                pal.accent_default
            } else {
                pal.text_secondary
            };
            let fill_color = if *is_selected {
                pal.accent_default.gamma_multiply(0.22)
            } else {
                pal.bg_panel.gamma_multiply(0.55)
            };
            p.line_segment(
                [
                    Pos2::new(center.x - 7.5, center.y),
                    Pos2::new(center.x + 7.5, center.y),
                ],
                halo_stroke,
            );
            p.line_segment(
                [
                    Pos2::new(center.x, center.y - 7.5),
                    Pos2::new(center.x, center.y + 7.5),
                ],
                halo_stroke,
            );
            p.circle_filled(*center, 4.5, fill_color);
            p.circle_stroke(*center, 4.5, Stroke::new(1.0_f32, stroke_color));
            p.line_segment(
                [
                    Pos2::new(center.x - 7.5, center.y),
                    Pos2::new(center.x + 7.5, center.y),
                ],
                Stroke::new(1.0_f32, stroke_color),
            );
            p.line_segment(
                [
                    Pos2::new(center.x, center.y - 7.5),
                    Pos2::new(center.x, center.y + 7.5),
                ],
                Stroke::new(1.0_f32, stroke_color),
            );
        }

        for (id, center) in &reg_crosshairs {
            if empty_ids.contains(id.as_str()) {
                // Empty selected instances already painted their accented ○+ registration marker;
                // reinforce with the ±6.5 pt high-contrast registration crosshair strokes.
                p.line_segment(
                    [
                        Pos2::new(center.x - 6.5, center.y),
                        Pos2::new(center.x + 6.5, center.y),
                    ],
                    Stroke::new(1.25_f32, pal.accent_default),
                );
                p.line_segment(
                    [
                        Pos2::new(center.x, center.y - 6.5),
                        Pos2::new(center.x, center.y + 6.5),
                    ],
                    Stroke::new(1.25_f32, pal.accent_default),
                );
                continue;
            }
            p.line_segment(
                [
                    Pos2::new(center.x - 6.5, center.y),
                    Pos2::new(center.x + 6.5, center.y),
                ],
                halo_stroke,
            );
            p.line_segment(
                [
                    Pos2::new(center.x, center.y - 6.5),
                    Pos2::new(center.x, center.y + 6.5),
                ],
                halo_stroke,
            );
            p.line_segment(
                [
                    Pos2::new(center.x - 6.5, center.y),
                    Pos2::new(center.x + 6.5, center.y),
                ],
                Stroke::new(1.25_f32, pal.accent_default),
            );
            p.line_segment(
                [
                    Pos2::new(center.x, center.y - 6.5),
                    Pos2::new(center.x, center.y + 6.5),
                ],
                Stroke::new(1.25_f32, pal.accent_default),
            );
        }
    }

    /// Treat two clean clicks on genuinely empty canvas as the classic one-level exit from symbol
    /// editing. Tracking the first click ourselves lets the second press be intercepted before a
    /// sticky drawing tool starts another gesture; active Pen/shape/paint gestures keep ownership.
    fn take_empty_stage_double_click(
        &mut self,
        ui: &egui::Ui,
        p: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        scene: &[DrawItem],
        response: &egui::Response,
    ) -> bool {
        let click_id = egui::Id::new("nf2-empty-stage-click");
        let (pressed, pos, now) = ui.input(|input| {
            (
                input.pointer.primary_pressed(),
                input.pointer.interact_pos(),
                input.time,
            )
        });
        if !pressed {
            return false;
        }
        let previous = ui
            .ctx()
            .data_mut(|data| data.remove_temp::<(String, f64, Pos2)>(click_id));
        let Some(pos) = pos else {
            return false;
        };
        if self.edit_depth() <= 1
            || self.stage_view.guide_pointer
            || self.object_gesture.is_some()
            || self.authoring_tools.is_drawing()
            || self.shape_draft.is_some()
            || self.vector.point_drag.is_some()
            || self.vector.live_deform_drag.is_some()
            || self.vector.draft.is_some()
            || !response.rect.contains(pos)
            || ui
                .ctx()
                .layer_id_at(pos)
                .is_some_and(|layer| layer != response.layer_id)
            || self.hits_active_stage_gizmo_handle(pos, origin, mapping)
            || self
                .pick_placement(
                    scene,
                    p,
                    mapping.screen_to_edit(origin, self.zoom, pos),
                    mapping,
                )
                .is_some()
        {
            return false;
        }
        let symbol = self.symbol_id();
        let double = previous.is_some_and(|(previous_symbol, time, previous_pos)| {
            previous_symbol == symbol
                && now >= time
                && now - time <= 0.45
                && previous_pos.distance(pos) <= 8.0
        });
        if double {
            self.finish_edits();
            self.playing = false;
            let parent = self.edit_depth().saturating_sub(2);
            self.leave_symbol_to_level(parent);
            // The transition happens on the second press so a sticky authoring tool cannot claim
            // it. egui reports `double_clicked()` on the following release frame; keep that
            // matching release owned by the exit gesture or Select could immediately reopen the
            // root MovieClip underneath the same screen position.
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    egui::Id::new("nf2-empty-stage-exit-release"),
                    (now + 0.6, pos),
                );
            });
        }
        double
    }

    fn hits_active_stage_gizmo_handle(
        &self,
        pos: Pos2,
        origin: Pos2,
        mapping: StageMapping,
    ) -> bool {
        if matches!(self.tool, Tool::Translate3D | Tool::Rotate3D)
            && self
                .selected_3d_gizmo_screen_geometry(origin, mapping)
                .is_some_and(|(_, _, geom)| {
                    geom.hit_test(pos, self.tool == Tool::Rotate3D).is_some()
                })
        {
            return true;
        }
        let zoom = self.zoom.max(0.01);
        let min_map_scale = mapping.scale_bounds().0.max(1e-3);
        let local = mapping.screen_to_edit(origin, zoom, pos);
        let pt = [f64::from(local.x), f64::from(local.y)];
        let tol = f64::from(10.0 / zoom) / min_map_scale;
        if self.tool == Tool::Bone && self.hit_test_ik_bone_gizmo(pt, tol * 1.4).is_some() {
            return true;
        }
        if self.tool == Tool::AssetWarp && self.hit_test_asset_warp_pin(pt, tol).is_some() {
            return true;
        }
        false
    }

    fn take_empty_stage_exit_release(&self, ui: &egui::Ui, response: &egui::Response) -> bool {
        let id = egui::Id::new("nf2-empty-stage-exit-release");
        let Some((deadline, press_pos)) = ui.ctx().data(|data| data.get_temp::<(f64, Pos2)>(id))
        else {
            return false;
        };
        let (now, pointer_down, released_pos) = ui.input(|input| {
            let released = input.events.iter().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } => Some(*pos),
                _ => None,
            });
            (input.time, input.pointer.primary_down(), released)
        });
        if now > deadline {
            ui.ctx().data_mut(|data| {
                data.remove_temp::<(f64, Pos2)>(id);
            });
            return false;
        }
        let same_pointer = released_pos
            .or_else(|| response.interact_pointer_pos())
            .is_some_and(|pos| pos.distance(press_pos) <= 8.0);
        let owns_frame = same_pointer
            && (pointer_down
                || released_pos.is_some()
                || response.clicked()
                || response.double_clicked());
        if released_pos.is_some() || response.clicked() || response.double_clicked() {
            ui.ctx().data_mut(|data| {
                data.remove_temp::<(f64, Pos2)>(id);
            });
        }
        owns_frame
    }

    fn remember_empty_stage_click(
        &self,
        ui: &egui::Ui,
        p: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        scene: &[DrawItem],
        response: &egui::Response,
    ) {
        let raw_clean_click = ui.input(|input| {
            input.pointer.primary_clicked()
                && !input.pointer.is_decidedly_dragging()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|pos| response.rect.contains(pos))
        });
        if self.edit_depth() <= 1
            || self.stage_view.guide_pointer
            || (!response.clicked() && !raw_clean_click)
            || self.object_gesture.is_some()
            || self.authoring_tools.is_drawing()
            || self.shape_draft.is_some()
            || self.vector.point_drag.is_some()
            || self.vector.draft.is_some()
        {
            return;
        }
        let Some(pos) = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|input| input.pointer.interact_pos()))
        else {
            return;
        };
        if !response.rect.contains(pos)
            || ui
                .ctx()
                .layer_id_at(pos)
                .is_some_and(|layer| layer != response.layer_id)
        {
            return;
        }
        if self
            .pick_placement(
                scene,
                p,
                mapping.screen_to_edit(origin, self.zoom, pos),
                mapping,
            )
            .is_some()
        {
            return;
        }
        let now = ui.input(|input| input.time);
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::new("nf2-empty-stage-click"),
                (self.symbol_id().to_owned(), now, pos),
            );
        });
    }

    /// Stage object (right-click) menu, design §8. Right-clicking an unselected object selects it
    /// under any sticky tool so context actions (`Actions…`, `Trace bitmap…`, `Bitmap properties…`)
    /// target the clicked Stage placement directly.
    fn stage_context_menu(
        &mut self,
        response: &egui::Response,
        scene: &[DrawItem],
        p: &egui::Painter,
        mapping: StageMapping,
        origin: Pos2,
    ) {
        if response.secondary_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            self.select_stage_context_target(
                scene,
                p,
                mapping.screen_to_edit(origin, self.zoom, pos),
                mapping,
            );
        }
        response.context_menu(|ui| {
            crate::ui_icons::menu_contents(ui, 260., |ui| self.stage_object_commands(ui));
        });
    }

    /// Hit-test `stage_point` and update the Stage selection for right-click context menus under
    /// any sticky tool (`T-190`, `T-177`).
    ///
    /// - Clicking an unselected placement selects that single placement.
    /// - Clicking inside an existing selection preserves the selection deterministically.
    pub(crate) fn select_stage_context_target(
        &mut self,
        scene: &[DrawItem],
        p: &egui::Painter,
        stage_point: Pos2,
        mapping: StageMapping,
    ) -> Option<Id> {
        let target = self.pick_placement(scene, p, stage_point, mapping)?;
        self.finish_edits();
        self.timeline_edit.focused = false;
        if self
            .selected_frame_range()
            .is_some_and(|(start, end, _)| start == end)
        {
            self.clear_timeline_frame_selection();
        }
        if !self.selection.targets.contains(&target) {
            self.set_selection(vec![target.clone()]);
        }
        Some(target.element)
    }

    /// Return the resource ID of the selected Stage bitmap when the selection is a single editable
    /// placed `ElementKind::Bitmap` on an unlocked, visible `Normal` layer (`T-177`).
    pub(crate) fn selected_stage_bitmap_resource_id(&self) -> Option<Id> {
        if self.selection.targets.len() != 1 || self.can_ungroup_selection() {
            return None;
        }
        let target = self.selection.targets.first()?;
        if !self.target_editable(target) {
            return None;
        }
        let timeline = &self.symbol().timeline;
        for layer in &timeline.layers {
            if layer.id != target.layer
                || layer.properties.role != LayerRole::Normal
                || layer_effectively_locked(timeline, layer)
                || !layer_effectively_visible(timeline, layer)
                || !self.is_layer_id_effectively_soloed(&layer.id)
            {
                continue;
            }
            for el in
                sample_layer_in_at_fps(timeline, layer, self.frame, f64::from(self.project.fps))
            {
                if el.id == target.element {
                    if let ElementKind::Bitmap { resource_id, .. } = &el.kind {
                        return Some(resource_id.clone());
                    }
                    return None;
                }
            }
        }
        None
    }

    /// Open the Trace Bitmap dialog targeting the currently selected placed Stage bitmap (`T-177`).
    pub(crate) fn open_trace_bitmap_dialog(&mut self, ctx: &egui::Context) {
        if self.selected_stage_bitmap_resource_id().is_some() && self.can_trace_bitmap() {
            self.open_trace_bitmap(ctx);
        }
    }

    /// Open the Bitmap Properties dialog for a placed Stage bitmap's resource (`T-177`).
    pub(crate) fn open_bitmap_properties_dialog(
        &mut self,
        ctx: &egui::Context,
        resource_id: Option<Id>,
    ) {
        let res_id = resource_id.or_else(|| self.selected_stage_bitmap_resource_id());
        if res_id.is_some() {
            self.open_bitmap_properties(ctx, res_id);
        }
    }

    fn stage_object_commands(&mut self, ui: &mut egui::Ui) {
        use crate::clipboard::ClipboardCommand;
        use crate::commands::CommandId as C;
        use crate::ui_icons::menu_item_enabled;
        use neoflash_ui::components as nf;
        let ctx = ui.ctx().clone();
        let selected = !self.selection.is_empty();
        for (label, cmd_id, command, enabled) in [
            ("Cut", C::EditCut, ClipboardCommand::Cut, selected),
            ("Copy", C::EditCopy, ClipboardCommand::Copy, selected),
            (
                "Paste in place",
                C::EditPasteInPlace,
                ClipboardCommand::PasteInPlace,
                self.layer_editable(),
            ),
        ] {
            if menu_item_enabled(ui, enabled, label, &self.sc(cmd_id)).clicked() {
                self.request_clipboard(&ctx, command);
                ui.close();
            }
        }
        nf::menu_separator(ui);
        if menu_item_enabled(
            ui,
            self.can_convert_selection(),
            "Convert to symbol…",
            &self.sc(C::ModifyConvertToSymbol),
        )
        .clicked()
        {
            self.convert_to_symbol();
            ui.close();
        }
        if menu_item_enabled(
            ui,
            self.can_break_apart_selection(),
            "Break apart",
            &self.sc(C::ModifyBreakApart),
        )
        .clicked()
        {
            self.break_apart_selection();
            ui.close();
        }
        let instance = self.selected_instance_symbol();
        if menu_item_enabled(ui, instance.is_some(), "Edit in place", "").clicked() {
            self.enter_selected_symbol_in_place();
            ui.close();
        }
        if self.can_enter_graphic_at_current_frame()
            && menu_item_enabled(ui, true, "Edit in place at current frame", "").clicked()
        {
            self.enter_graphic_at_current_frame();
            ui.close();
        }
        if self.has_selected_graphic_instance() {
            if menu_item_enabled(ui, true, "Graphic: Loop", "").clicked() {
                self.set_selected_graphic_playback(InstancePlayback::Loop, false);
                ui.close();
            }
            if menu_item_enabled(ui, true, "Graphic: Play once", "").clicked() {
                self.set_selected_graphic_playback(InstancePlayback::PlayOnce, false);
                ui.close();
            }
            if menu_item_enabled(ui, true, "Graphic: Single frame (current)", "").clicked() {
                self.set_selected_graphic_playback(InstancePlayback::SingleFrame(0), true);
                ui.close();
            }
        }
        Self::unavailable_item(ui, "Edit in new window", "");
        if menu_item_enabled(ui, instance.is_some(), "Swap symbol…", "").clicked() {
            let _ = self.swap_selected_instance_with_library_or_next();
            ui.close();
        }
        if instance.is_some()
            && menu_item_enabled(ui, true, "Swap symbol across span", "").clicked()
        {
            if let Some(target_sym) = self.library_selected.clone().or_else(|| {
                let current_sym = instance.as_deref()?;
                self.project
                    .symbols
                    .iter()
                    .find(|s| !self.project.is_scene(&s.id) && s.id != current_sym)
                    .map(|s| s.id.clone())
            }) {
                let _ = self.swap_symbol_across_selection_or_range(&target_sym, true);
            }
            ui.close();
        }
        if menu_item_enabled(ui, instance.is_some(), "Duplicate symbol…", "").clicked() {
            let _ = self.duplicate_selected_instance_symbol();
            ui.close();
        }
        let actions_sc = {
            let sc = self.sc(C::WindowActions);
            if sc.is_empty() { "F9".to_owned() } else { sc }
        };
        if menu_item_enabled(
            ui,
            self.can_open_selected_object_actions(),
            "Actions…",
            &actions_sc,
        )
        .clicked()
        {
            let _ = self.open_selected_object_actions();
            ui.close();
        }
        let selected_bitmap_res = self.selected_stage_bitmap_resource_id();
        nf::menu_separator(ui);
        if menu_item_enabled(
            ui,
            selected_bitmap_res.is_some() && self.can_trace_bitmap(),
            "Trace bitmap…",
            &self.sc(C::ModifyTraceBitmap),
        )
        .clicked()
        {
            self.open_trace_bitmap_dialog(&ctx);
            ui.close();
        }
        if menu_item_enabled(ui, selected_bitmap_res.is_some(), "Bitmap properties…", "").clicked()
        {
            self.open_bitmap_properties_dialog(&ctx, selected_bitmap_res);
            ui.close();
        }
        nf::menu_separator(ui);
        if crate::ui_icons::menu_item_enabled(
            ui,
            self.can_create_tween(),
            "Create motion tween",
            &self.sc(C::InsertMotionTween),
        )
        .clicked()
        {
            self.create_tween(TweenKind::Motion);
            ui.close();
        }
        if menu_item_enabled(
            ui,
            self.can_distribute_to_layers(),
            "Distribute to layers",
            "⇧⌘D",
        )
        .clicked()
        {
            self.distribute_to_layers();
            ui.close();
        }
        if menu_item_enabled(
            ui,
            self.can_distribute_to_keyframes(),
            "Distribute to keyframes",
            "",
        )
        .clicked()
        {
            self.distribute_selection_to_keyframes();
            ui.close();
        }
        nf::menu_separator(ui);
        self.arrange_menu(ui);
        if self.can_reverse_selected_elements_order()
            && menu_item_enabled(ui, true, "Reverse stacking order", "").clicked()
        {
            self.reverse_selected_elements_order();
            ui.close();
        }
        self.align_menu(ui);
        self.transform_menu(ui);
        if menu_item_enabled(
            ui,
            !self.editable_targets().is_empty(),
            "Pixel snap (round to whole pixels)",
            "",
        )
        .clicked()
        {
            self.pixel_snap_selection();
            ui.close();
        }
        if menu_item_enabled(
            ui,
            instance.is_some() || !self.editable_targets().is_empty(),
            "Auto Instance Namer…",
            "",
        )
        .clicked()
        {
            self.open_auto_instance_namer_modal(&ctx);
            ui.close();
        }
        if menu_item_enabled(
            ui,
            !self.editable_targets().is_empty(),
            "Randomize Selection…",
            "",
        )
        .clicked()
        {
            self.open_randomize_selection_modal(&ctx);
            ui.close();
        }
        nf::menu_separator(ui);
        if menu_item_enabled(
            ui,
            self.can_group_selection(),
            "Group",
            &self.sc(C::ModifyGroup),
        )
        .clicked()
        {
            self.group_selection();
            ui.close();
        }
        if menu_item_enabled(
            ui,
            self.can_ungroup_selection(),
            "Ungroup",
            &self.sc(C::ModifyUngroup),
        )
        .clicked()
        {
            self.ungroup_selection();
            ui.close();
        }
        nf::menu_separator(ui);
        if menu_item_enabled(ui, instance.is_some(), "Show in library", "").clicked() {
            self.library_selected = instance;
            self.show_panel(crate::workspace::PanelId::Library);
            ui.close();
        }
    }

    /// Hit-test top-level visible `SymbolKind::Button` instances on `self.frame` front-to-back,
    /// using frame `3` (`Hit`) when present and non-empty, otherwise falling back to frame `0` (`Up`).
    pub(crate) fn hit_test_simple_button(
        &self,
        painter: &egui::Painter,
        stage_point: Pos2,
    ) -> Option<Id> {
        let timeline = &self.symbol().timeline;
        let zoom = self.zoom.max(MIN_STAGE_ZOOM);
        for layer in timeline.layers.iter().rev() {
            if layer.properties.role != LayerRole::Normal
                || !layer_effectively_visible(timeline, layer)
                || !self.is_layer_id_effectively_soloed(&layer.id)
            {
                continue;
            }
            for el in
                sample_layer_in_at_fps(timeline, layer, self.frame, f64::from(self.project.fps))
                    .into_iter()
                    .rev()
            {
                let ElementKind::Instance { symbol_id, .. } = &el.kind else {
                    continue;
                };
                let Some(btn_sym) = self.project.symbol(symbol_id) else {
                    continue;
                };
                if el.effective_symbol_kind_for(btn_sym) != SymbolKind::Button {
                    continue;
                }
                let Some(local_pt) = inverse(transform_matrix(el.transform), stage_point) else {
                    continue;
                };
                let hit_items = if btn_sym.timeline.frame_count > 3 {
                    let hit = evaluate(&self.project, symbol_id, 3);
                    if hit.is_empty() {
                        evaluate(&self.project, symbol_id, 0)
                    } else {
                        hit
                    }
                } else {
                    evaluate(&self.project, symbol_id, 0)
                };
                if hit_items
                    .iter()
                    .rev()
                    .any(|item| hit_item(item, painter, local_pt, zoom))
                {
                    return Some(el.id);
                }
            }
        }
        None
    }

    fn update_simple_buttons_stage(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        rect: Rect,
        mapping: StageMapping,
        origin: Pos2,
    ) -> bool {
        if !self.enable_simple_buttons
            || self.playing
            || self.stage_view.guide_pointer
            || self.scale9_guide_drag.is_some()
            || self.timeline_motion.drag.is_some()
            || self.timeline_motion.curve_drag.is_some()
            || self.timeline_shape_hints.drag.is_some()
        {
            self.clear_simple_button_state();
            return false;
        }
        let pointer_pos = ui.input(|i| i.pointer.latest_pos());
        let over_canvas = pointer_pos.is_some_and(|pos| {
            rect.contains(pos) && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
        });
        let hit = if over_canvas {
            let pos = pointer_pos.unwrap();
            let stage_pt = mapping.screen_to_edit(origin, self.zoom.max(0.01), pos);
            self.hit_test_simple_button(painter, stage_pt)
        } else {
            None
        };
        let (primary_pressed, primary_down, primary_released) = ui.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Primary),
                i.pointer.primary_down(),
                i.pointer.button_released(egui::PointerButton::Primary),
            )
        });
        self.hovered_simple_button = hit.clone();
        if primary_pressed {
            if let Some(id) = hit {
                self.finish_edits();
                self.pressed_simple_button = Some(id);
                self.simple_button_capturing = true;
            } else {
                self.pressed_simple_button = None;
                self.simple_button_capturing = false;
            }
        }
        let consumed = self.simple_button_capturing;
        if !primary_down || primary_released {
            self.pressed_simple_button = None;
            self.simple_button_capturing = false;
        }
        if self.pressed_simple_button.is_some() || self.hovered_simple_button.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        consumed
    }

    pub(crate) fn hit_test_live_preview_target(
        &self,
        painter: &egui::Painter,
        stage_point: Pos2,
        mapping: StageMapping,
        authored_scene: &AuthoredScene,
    ) -> Option<Vec<Id>> {
        let preview = self.authored_preview.as_ref()?;
        let zoom = self.zoom.max(MIN_STAGE_ZOOM);
        let context_point = mapping.edit_to_stage_pos(stage_point);

        let hit_index = authored_scene.hit_index_with_coverage(&self.project);
        type ButtonCandidateMap = std::collections::HashMap<Vec<Id>, (Id, [f64; 6])>;
        let mut button_candidates_cache: Option<ButtonCandidateMap> = None;

        // 1. Front-to-back hit-test against presented draws (covers MovieClips, Buttons with visible
        //    Up/Over/Down geometry, and nested interactive clips respecting active layer masks).
        for draw in authored_scene.draws.iter().rev() {
            let Some(target_path) = preview
                .playback
                .interactive_ancestor_path(&self.project, &draw.item.instance_path)
            else {
                continue;
            };
            if !hit_index.contains_draw(draw, [stage_point.x as f64, stage_point.y as f64]) {
                continue;
            }
            // If `target_path` is a Button with a dedicated Frame 3 (`Hit`) shape, prefer Frame 3
            // hit geometry over visual Up/Over/Down geometry.
            let candidates = button_candidates_cache.get_or_insert_with(|| {
                preview
                    .playback
                    .button_hit_candidates(&self.project)
                    .into_iter()
                    .map(|(p, sym_id, world)| (p, (sym_id, world)))
                    .collect()
            });
            if let Some((btn_sym_id, world)) = candidates.get(&target_path)
                && let Some(btn_sym) = self.project.symbol(btn_sym_id)
                && btn_sym.timeline.frame_count > 3
            {
                let hit_items = evaluate(&self.project, btn_sym_id, 3);
                if !hit_items.is_empty() {
                    if let Some(local_pt) = inverse(*world, stage_point)
                        && hit_items
                            .iter()
                            .rev()
                            .any(|item| hit_item(item, painter, local_pt, zoom))
                    {
                        return Some(target_path);
                    }
                    continue;
                }
            }
            let mapped_transform = mapping.map_matrix(draw.item.transform);
            if hit_item_mapped_with_slop(
                &draw.item,
                mapped_transform,
                painter,
                context_point,
                zoom,
                0.0,
            ) {
                return Some(target_path);
            }
        }

        // 2. Invisible hotspot Buttons (empty Up frame 0, shapes only on Frame 3 `Hit`).
        for (btn_path, btn_sym_id, world) in preview
            .playback
            .button_hit_candidates(&self.project)
            .into_iter()
            .rev()
        {
            let Some(btn_sym) = self.project.symbol(&btn_sym_id) else {
                continue;
            };
            if btn_sym.timeline.frame_count <= 3 {
                continue;
            }
            let hit_items = evaluate(&self.project, &btn_sym_id, 3);
            if hit_items.is_empty() {
                continue;
            }
            let Some(local_pt) = inverse(world, stage_point) else {
                continue;
            };
            if hit_items
                .iter()
                .rev()
                .any(|item| hit_item(item, painter, local_pt, zoom))
            {
                return Some(btn_path);
            }
        }

        // 3. Stage / root click listener (`stage.addEventListener("click", ...)`), active only while playing.
        if self.playing && preview.playback.has_root_click_handler() {
            return Some(Vec::new());
        }
        None
    }

    fn update_live_preview_stage(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        rect: Rect,
        mapping: StageMapping,
        origin: Pos2,
        authored_scene: &AuthoredScene,
    ) -> (bool, bool) {
        let preview_active = self.live_script_preview
            && !self.stage_view.guide_pointer
            && self.scale9_guide_drag.is_none()
            && self.timeline_motion.drag.is_none()
            && self.timeline_motion.curve_drag.is_none()
            && self.timeline_shape_hints.drag.is_none()
            && self.authored_preview.as_ref().is_some_and(|p| {
                self.playing || (self.tool == Tool::Select && p.playback.is_root_halted_by_script())
            });
        if !preview_active {
            let had_button_state = self.hovered_live_preview_target.take();
            self.pressed_live_preview_target = None;
            self.live_preview_capturing = false;
            let mut changed = false;
            if let (Some(prev), Some(preview)) = (had_button_state, &mut self.authored_preview) {
                changed = preview.playback.set_button_state(&self.project, &prev, 0);
            }
            return (false, changed);
        }

        let pointer_pos = ui.input(|i| i.pointer.latest_pos());
        let over_canvas = pointer_pos.is_some_and(|pos| {
            rect.contains(pos) && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
        });
        let hit = if over_canvas {
            let pos = pointer_pos.unwrap();
            let stage_pt = mapping.screen_to_edit(origin, self.zoom.max(0.01), pos);
            self.hit_test_live_preview_target(painter, stage_pt, mapping, authored_scene)
        } else {
            None
        };

        let (primary_pressed, primary_down, primary_released) = ui.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Primary),
                i.pointer.primary_down(),
                i.pointer.button_released(egui::PointerButton::Primary),
            )
        });

        let prev_hover = self.hovered_live_preview_target.clone();
        let prev_press = self.pressed_live_preview_target.clone();
        self.hovered_live_preview_target = hit.clone();

        if primary_pressed {
            if let Some(target) = hit.clone() {
                self.finish_edits();
                self.pressed_live_preview_target = Some(target);
                self.live_preview_capturing = true;
            } else {
                self.pressed_live_preview_target = None;
                self.live_preview_capturing = false;
            }
        }

        let mut scene_changed = false;
        // Update Button visual Up (0) / Over (1) / Down (2) states when pointer state changes.
        if prev_hover != self.hovered_live_preview_target
            || prev_press != self.pressed_live_preview_target
        {
            let mut reset_paths = Vec::new();
            if let Some(p) = prev_hover {
                reset_paths.push(p);
            }
            if let Some(p) = prev_press
                && !reset_paths.contains(&p)
            {
                reset_paths.push(p);
            }
            if let Some(preview) = &mut self.authored_preview {
                for path in &reset_paths {
                    if !path.is_empty() {
                        scene_changed |= preview.playback.set_button_state(&self.project, path, 0);
                    }
                }
                if let Some(pressed) = &self.pressed_live_preview_target {
                    if !pressed.is_empty() {
                        let btn_state =
                            if self.hovered_live_preview_target.as_ref() == Some(pressed) {
                                2
                            } else {
                                1
                            };
                        scene_changed |=
                            preview
                                .playback
                                .set_button_state(&self.project, pressed, btn_state);
                    }
                } else if let Some(hovered) = &self.hovered_live_preview_target
                    && !hovered.is_empty()
                {
                    scene_changed |= preview.playback.set_button_state(&self.project, hovered, 1);
                }
            }
        }

        let consumed = self.live_preview_capturing;
        if primary_released {
            if let Some(pressed) = self.pressed_live_preview_target.take()
                && hit.as_ref() == Some(&pressed)
            {
                if let Some(preview) = &mut self.authored_preview
                    && !pressed.is_empty()
                {
                    let _ = preview
                        .playback
                        .set_button_state(&self.project, &pressed, 1);
                }
                self.click_authored_preview(&pressed);
                scene_changed = true;
            }
            self.live_preview_capturing = false;
        } else if !primary_down {
            self.pressed_live_preview_target = None;
            self.live_preview_capturing = false;
        }

        if self
            .pressed_live_preview_target
            .as_ref()
            .is_some_and(|p| !p.is_empty())
            || self
                .hovered_live_preview_target
                .as_ref()
                .is_some_and(|p| !p.is_empty())
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        (consumed, scene_changed)
    }
}

impl Editor {
    pub(crate) fn show_layer_masking(&self, ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<bool>(egui::Id::new(("layer-masking", &self.clipboard.session)))
        })
        .unwrap_or(true)
    }
    pub(crate) fn set_layer_masking(&self, ctx: &egui::Context, enabled: bool) {
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new(("layer-masking", &self.clipboard.session)),
                enabled,
            )
        });
    }
    /// Paint the frozen parent timelines behind an active in-place edit. Each parent omits only
    /// the exact placement being edited, so duplicate instances of the same symbol remain visible.
    /// These scenes are presentation-only and never enter picking or tool input.
    fn paint_symbol_edit_context(
        &mut self,
        painter: &egui::Painter,
        origin: Pos2,
        show_masking: bool,
    ) -> SymbolContextClips {
        if !self.editing_in_place() {
            return SymbolContextClips::default();
        }
        let Ok(matrices) = self.resolved_edit_matrices() else {
            return SymbolContextClips::default();
        };
        let start = self.edit_context_start();
        let parents: Vec<_> = self
            .edit_session
            .levels
            .iter()
            .enumerate()
            .skip(start + 1)
            .filter_map(|(child_index, level)| {
                let SymbolEditEntry::InPlace {
                    parent_symbol,
                    parent_frame,
                    parent_clip_frames,
                    target,
                } = &level.entry
                else {
                    return None;
                };
                Some((
                    child_index - 1,
                    parent_symbol.clone(),
                    *parent_frame,
                    parent_clip_frames.clone(),
                    target.clone(),
                ))
            })
            .collect();
        let mut inherited = SymbolContextClips::default();
        for (parent_index, parent_symbol, parent_frame, clip_frames, target) in parents {
            let Ok(mapping) = StageMapping::try_new(matrices[parent_index]) else {
                continue;
            };
            let placement = &target.element;
            let (mut scene, mut branch_clip_ids) = {
                let project = self.project_for_symbol_stage_eval(&parent_symbol);
                evaluate_scene_with_frozen_clips(
                    &project,
                    &parent_symbol,
                    parent_frame,
                    &clip_frames,
                    std::slice::from_ref(placement),
                    true,
                    show_masking,
                )
            };
            // Preserve relationships present on rendered descendants too; the
            // structural list above is what keeps an empty current branch clipped.
            branch_clip_ids.extend(
                scene
                    .draws
                    .iter()
                    .filter(|draw| draw.item.instance_path.first() == Some(placement))
                    .flat_map(|draw| draw.clip_ids.iter().cloned()),
            );
            let mapped_full = mapping.map_scene(&scene);
            scene.draws.retain(|draw| {
                draw.item
                    .instance_path
                    .first()
                    .is_none_or(|id| id != placement)
            });
            crate::preview::prepare_stage_path_fingerprints(&mut scene);
            let mut scene = mapping.map_scene(&scene);
            inherited.attach(&mut scene, &format!("parent-{parent_index}"));
            inherited.extend_from_branch(&mapped_full, placement, branch_clip_ids.into_iter());
            self.paint_authored_scene(
                painter,
                &scene,
                DrawStyle {
                    origin,
                    zoom: self.zoom,
                    // Locked `editor-editing-symbol-in-place` reference wraps the parent
                    // artwork in `opacity="0.75"`; keep the implementation on that exact state.
                    opacity: 0.75,
                    tint: None,
                    outlines: false,
                    bitmap_texture: None,
                },
            );
        }
        inherited
    }

    fn paint_authored_scene(
        &mut self,
        painter: &egui::Painter,
        scene: &AuthoredScene,
        style: DrawStyle,
    ) {
        self.paint_authored_scene_opts(painter, scene, style, true, false);
    }

    fn paint_authored_scene_opts(
        &mut self,
        painter: &egui::Painter,
        scene: &AuthoredScene,
        style: DrawStyle,
        retain_stage_meshes: bool,
        use_library_source: bool,
    ) {
        if !style.outlines
            && (scene
                .clips
                .iter()
                .any(|clip| clip.alpha_components.is_some() || clip.invert)
                || (style.tint.is_none() && scene.has_blend_modes()))
        {
            if let Err(error) = alpha_masks::paint(self, painter, scene, style, use_library_source)
            {
                self.message(error);
            }
            return;
        }
        let DrawStyle {
            origin,
            zoom,
            opacity,
            tint,
            outlines,
            ..
        } = style;
        let clips = match crate::stage_clipping::ClipMeshes::new(&scene.clips, origin, zoom) {
            Ok(clips) => clips,
            Err(error) => {
                self.message(error);
                return;
            }
        };
        let clip_rect = painter.clip_rect();
        let cull_offscreen = scene.draws.len() > 16 && clip_rect.is_finite();
        for draw in &scene.draws {
            if cull_offscreen && draw.clip_ids.is_empty() {
                let wb = world_bounds(&draw.item, painter);
                if wb.is_finite() && wb.is_positive() {
                    let screen_bounds = Rect::from_min_max(
                        origin + wb.min.to_vec2() * zoom,
                        origin + wb.max.to_vec2() * zoom,
                    )
                    .expand(4.0);
                    if !screen_bounds.intersects(clip_rect) {
                        continue;
                    }
                }
            }
            let video_placement =
                if !use_library_source && matches!(draw.item.kind, ElementKind::Video { .. }) {
                    self.resolve_stage_video_placement(&draw.item)
                } else {
                    None
                };
            let bitmap_texture = if let Some(placement) = &video_placement {
                let base_dir = self
                    .tracked_disk_path()
                    .and_then(std::path::Path::parent)
                    .map(std::path::Path::to_path_buf);
                self.video_textures.texture_for_placement(
                    painter.ctx(),
                    &self.project,
                    base_dir.as_deref(),
                    placement,
                    draw.item.color_transform,
                )
            } else {
                let source_project = if use_library_source {
                    match self.library_panel.source {
                        crate::panels::library::LibrarySource::Session(index)
                            if index != self.active_session =>
                        {
                            self.sessions
                                .get(index)
                                .and_then(Option::as_ref)
                                .map_or(&self.project, |s| &s.project)
                        }
                        crate::panels::library::LibrarySource::External => self
                            .library_panel
                            .external_library
                            .as_ref()
                            .map_or(&self.project, |(_, p)| p),
                        _ => &self.project,
                    }
                } else {
                    &self.project
                };
                self.bitmap_textures
                    .texture_transformed(painter.ctx(), source_project, &draw.item)
            };
            let video_status_badge = if matches!(draw.item.kind, ElementKind::Video { .. })
                && bitmap_texture.is_none()
            {
                video_placement
                    .as_ref()
                    .and_then(|p| {
                        self.video_textures
                            .last_error(&p.resource)
                            .map(str::to_owned)
                    })
                    .or_else(|| {
                        self.timeline_video
                            .status_for_path(&draw.item.instance_path)
                            .map(|status| {
                                format!(
                                    "{:?} · {:.2}s{}",
                                    status.sync,
                                    f64::from(status.time_ms) / 1000.0,
                                    if status.playing {
                                        " · LIVE"
                                    } else {
                                        " · PAUSED"
                                    }
                                )
                            })
                    })
            } else {
                None
            };
            let result = clips.paint(painter, &draw.clip_ids, |target| {
                draw_item(
                    target,
                    &draw.item,
                    DrawStyle {
                        origin,
                        zoom,
                        opacity,
                        tint: tint.or_else(|| {
                            draw.outline_color
                                .map(|color| Color32::from_rgb(color[0], color[1], color[2]))
                        }),
                        outlines: outlines || draw.outline_color.is_some(),
                        bitmap_texture,
                    },
                    retain_stage_meshes && draw.clip_ids.is_empty(),
                );
                if let (Some(badge), ElementKind::Video { width, height }) =
                    (&video_status_badge, &draw.item.kind)
                    && !outlines
                    && draw.outline_color.is_none()
                    && *width > 0.0
                    && *height > 0.0
                {
                    let palette = UiPalette::current(target.ctx());
                    let fg = color(
                        draw.item
                            .color_transform
                            .apply(palette.muted_text.to_array()),
                        opacity,
                        tint,
                    );
                    let w = *width as f32;
                    let h = *height as f32;
                    let screen =
                        |pt: Pos2| origin + affine(draw.item.transform, pt).to_vec2() * zoom;
                    let badge_reflected = (draw.item.transform[0] * draw.item.transform[3]
                        - draw.item.transform[1] * draw.item.transform[2])
                        < 0.0;
                    let galley = target.layout_no_wrap(
                        badge.clone(),
                        FontId::proportional((w / 22.).min(h / 11.).clamp(1., 13.)),
                        fg,
                    );
                    let position = Pos2::new((w - galley.size().x) * 0.5, h * 0.84);
                    let primitives = target.ctx().tessellate(
                        vec![egui::epaint::ClippedShape {
                            clip_rect: Rect::EVERYTHING,
                            shape: Shape::Text(egui::epaint::TextShape::new(position, galley, fg)),
                        }],
                        target.ctx().pixels_per_point(),
                    );
                    for primitive in primitives {
                        if let egui::epaint::Primitive::Mesh(mut mesh) = primitive.primitive {
                            for vertex in &mut mesh.vertices {
                                vertex.pos = screen(vertex.pos);
                            }
                            if badge_reflected {
                                reverse_mesh_winding(&mut mesh);
                            }
                            target.add(Shape::mesh(mesh));
                        }
                    }
                }
            });
            if let Err(error) = result {
                self.message(error);
                break;
            }
        }
    }
    /// Paint an evaluated scene opaque at `origin` / `zoom` (timeline thumbnails).
    pub(crate) fn paint_scene_at(
        &mut self,
        painter: &egui::Painter,
        scene: &AuthoredScene,
        origin: Pos2,
        zoom: f32,
    ) {
        self.paint_authored_scene_opts(
            painter,
            scene,
            DrawStyle {
                origin,
                zoom,
                opacity: 1.,
                tint: None,
                outlines: false,
                bitmap_texture: None,
            },
            false,
            false,
        );
    }
    pub(crate) fn paint_library_preview(&mut self, ui: &mut egui::Ui, scene: &AuthoredScene) {
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(
                ui.available_width()
                    .min(ui.clip_rect().right() - ui.cursor().left())
                    .max(1.),
                ui.available_height().clamp(64., 160.),
            ),
            Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2., UiPalette::current(ui.ctx()).window_fill);
        let bounds = scene.draws.iter().fold(Rect::NOTHING, |bounds, draw| {
            bounds.union(world_bounds(&draw.item, &painter))
        });
        if !bounds.is_finite() || !bounds.is_positive() {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Empty first frame",
                FontId::proportional(crate::theme::SECONDARY_FONT),
                UiPalette::current(ui.ctx()).muted_text,
            );
            return;
        }
        let zoom = ((rect.width() - 16.) / bounds.width().max(1.))
            .min((rect.height() - 16.) / bounds.height().max(1.))
            .clamp(0.001, 8.);
        let origin = rect.center() - bounds.center().to_vec2() * zoom;
        self.paint_authored_scene_opts(
            &painter,
            scene,
            DrawStyle {
                origin,
                zoom,
                opacity: 1.,
                tint: None,
                outlines: false,
                bitmap_texture: None,
            },
            false,
            true,
        );
    }

    pub(crate) fn onion_frame_opacity(&self, frame: u32) -> f64 {
        if self.timeline_edit.edit_multiple || frame == self.frame {
            return 1.0;
        }
        let (start, end) = self.onion_range();
        let clamped_end = end.min(self.symbol().timeline.frame_count.saturating_sub(1));
        let distance = frame.abs_diff(self.frame).max(1);
        let range_len = if self.onion_anchor {
            if frame < self.frame {
                self.frame.saturating_sub(start)
            } else {
                clamped_end.saturating_sub(self.frame)
            }
        } else if frame < self.frame {
            self.onion_before
        } else {
            self.onion_after
        };
        onion_ghost_opacity(
            self.workspace.timeline_prefs.onion_falloff,
            distance,
            range_len,
        )
    }
}

#[allow(dead_code, clippy::too_many_arguments)]
impl Editor {
    // =========================================================================
    // Stage Camera, IK Bone Constraints & Stage A/B Comparison (`T-233`)
    // =========================================================================

    /// Return the sampled `CameraPose` on the active timeline at `self.frame` (`T-233`).
    pub fn active_timeline_camera_pose(&self) -> Option<CameraPose> {
        sample_timeline_camera(&self.symbol().timeline, self.frame)
    }

    /// Set or clear the `CameraPose` on the active keyframe in 1 Undo step (`T-233`).
    pub fn set_stage_camera_pose(&mut self, pose: Option<CameraPose>) -> bool {
        let clean = pose.map(|mut cam| {
            cam.x = if cam.x.is_finite() {
                cam.x.clamp(-1e6, 1e6)
            } else {
                0.0
            };
            cam.y = if cam.y.is_finite() {
                cam.y.clamp(-1e6, 1e6)
            } else {
                0.0
            };
            cam.rotation = if cam.rotation.is_finite() {
                cam.rotation.clamp(-1e6, 1e6)
            } else {
                0.0
            };
            cam.zoom = if cam.zoom.is_finite() {
                cam.zoom.clamp(0.01, 100.0)
            } else {
                1.0
            };
            cam.focal_length = if cam.focal_length.is_finite() {
                cam.focal_length.clamp(10.0, 1e6)
            } else {
                500.0
            };
            cam
        });
        let layer_idx = self.layer;
        let frame = self.frame;
        let Some(existing_cam) = self
            .symbol()
            .timeline
            .layers
            .get(layer_idx)
            .and_then(|l| l.key_at(frame))
            .map(|k| k.camera)
        else {
            return false;
        };
        if existing_cam == clean {
            return false;
        }
        self.transact_named("Set Stage Camera", |editor| {
            let symbol = editor.symbol_mut();
            let Some(layer) = symbol.timeline.layers.get_mut(layer_idx) else {
                return;
            };
            let key_frame = layer.key_at(frame).map(|k| k.frame).unwrap_or(frame);
            if let Some(key) = layer.keyframes.iter_mut().find(|k| k.frame == key_frame) {
                key.camera = clean;
            }
        });
        true
    }

    /// Pan the Stage camera on the active keyframe by `(dx, dy)` in 1 Undo step (`T-233`).
    pub fn pan_stage_camera(&mut self, dx: f64, dy: f64) -> bool {
        if !dx.is_finite() || !dy.is_finite() || (dx.abs() <= 1e-6 && dy.abs() <= 1e-6) {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.x = (cam.x + dx).clamp(-1e6, 1e6);
        cam.y = (cam.y + dy).clamp(-1e6, 1e6);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Zoom the Stage camera on the active keyframe by `factor` in 1 Undo step (`T-233`).
    pub fn zoom_stage_camera(&mut self, factor: f64) -> bool {
        if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() <= 1e-6 {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.zoom = (cam.zoom * factor).clamp(0.01, 100.0);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Rotate the Stage camera on the active keyframe by `delta_deg` in 1 Undo step (`T-233`).
    pub fn rotate_stage_camera(&mut self, delta_deg: f64) -> bool {
        if !delta_deg.is_finite() || delta_deg.abs() <= 1e-6 {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.rotation = (cam.rotation + delta_deg).clamp(-1e6, 1e6);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Set the Stage camera `focal_length` (`10.0..=1e6`) on the active keyframe in 1 Undo step (`T-233`).
    pub fn set_stage_camera_focal_length(&mut self, focal_length: f64) -> bool {
        if !focal_length.is_finite() {
            return false;
        }
        let mut cam = self.active_timeline_camera_pose().unwrap_or_default();
        cam.focal_length = focal_length.clamp(10.0, 1e6);
        self.set_stage_camera_pose(Some(cam))
    }

    /// Reset (clear) the Stage camera on the active keyframe in 1 Undo step (`T-233`).
    pub fn reset_stage_camera(&mut self) -> bool {
        self.set_stage_camera_pose(None)
    }

    /// Return the session's `IkJointSpec` for `bone_id`, if configured (`T-233`).
    pub fn stage_bone_joint_spec(&self, bone_id: &str) -> Option<IkJointSpec> {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions.get(&self.clipboard.session).and_then(|s| {
            s.joint_specs
                .iter()
                .find(|sp| sp.bone_id == bone_id)
                .cloned()
        })
    }

    /// Store or update the session's `IkJointSpec` for its `bone_id` (`T-233`).
    pub fn set_stage_bone_joint_spec(&mut self, spec: IkJointSpec) {
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        if let Some(slot) = state
            .joint_specs
            .iter_mut()
            .find(|s| s.bone_id == spec.bone_id)
        {
            *slot = spec;
        } else {
            state.joint_specs.push(spec);
        }
    }

    /// Update an IK bone's joint angle constraints (`constrain_angle`, `min_angle_deg`,
    /// `max_angle_deg`), `stiffness` (`0.0..=1.0`), and `pinned` state on the active keyframe in 1
    /// Undo step (`T-233`).
    pub fn stage_set_ik_bone_constraints(
        &mut self,
        armature_id: &str,
        bone_id: &str,
        constrain_angle: bool,
        min_angle_deg: f64,
        max_angle_deg: f64,
        stiffness: f64,
        pinned: bool,
    ) -> bool {
        if !min_angle_deg.is_finite() || !max_angle_deg.is_finite() || !stiffness.is_finite() {
            return false;
        }
        let clean_min = min_angle_deg.min(max_angle_deg).clamp(-360.0, 360.0);
        let clean_max = max_angle_deg.max(min_angle_deg).clamp(-360.0, 360.0);
        let clean_stiffness = if pinned {
            1.0
        } else {
            stiffness.clamp(0.0, 1.0)
        };
        let (min_opt, max_opt) = if constrain_angle {
            (Some(clean_min), Some(clean_max))
        } else {
            (None, None)
        };
        let layer_idx = self.layer;
        let frame = self.frame;
        let has_bone = self
            .symbol()
            .timeline
            .layers
            .get(layer_idx)
            .and_then(|l| l.key_at(frame))
            .and_then(|k| k.ik_armatures.iter().find(|a| a.id == armature_id))
            .is_some_and(|a| a.bones.iter().any(|b| b.id == bone_id));
        if !has_bone {
            return false;
        }
        let arm_owned = armature_id.to_owned();
        let bone_owned = bone_id.to_owned();
        self.transact_named("Set IK Bone Constraints", |editor| {
            let symbol = editor.symbol_mut();
            let Some(layer) = symbol.timeline.layers.get_mut(layer_idx) else {
                return;
            };
            let key_frame = layer.key_at(frame).map(|k| k.frame).unwrap_or(frame);
            let Some(key) = layer.keyframes.iter_mut().find(|k| k.frame == key_frame) else {
                return;
            };
            let Some(arm) = key.ik_armatures.iter_mut().find(|a| a.id == arm_owned) else {
                return;
            };
            if let Some(bone) = arm.bones.iter_mut().find(|b| b.id == bone_owned) {
                bone.min_angle = min_opt;
                bone.max_angle = max_opt;
                bone.stiffness = clean_stiffness;
            }
        });
        let mut spec = self
            .stage_bone_joint_spec(bone_id)
            .unwrap_or_else(|| IkJointSpec {
                bone_id: bone_id.to_owned(),
                ..IkJointSpec::default()
            });
        spec.constrain_rotation = constrain_angle;
        spec.min_angle_deg = clean_min;
        spec.max_angle_deg = clean_max;
        spec.pinned = pinned;
        self.set_stage_bone_joint_spec(spec);
        true
    }

    /// Update an IK bone's X/Y translation constraints on the session's `IkJointSpec` (`T-233`).
    pub fn stage_set_ik_bone_translation_constraints(
        &mut self,
        bone_id: &str,
        enable_x: bool,
        constrain_x: bool,
        min_x: f64,
        max_x: f64,
        enable_y: bool,
        constrain_y: bool,
        min_y: f64,
        max_y: f64,
    ) {
        let mut spec = self
            .stage_bone_joint_spec(bone_id)
            .unwrap_or_else(|| IkJointSpec {
                bone_id: bone_id.to_owned(),
                ..IkJointSpec::default()
            });
        spec.enable_x_translation = enable_x;
        spec.constrain_x_translation = constrain_x;
        spec.min_x_offset = min_x.min(max_x);
        spec.max_x_offset = max_x.max(min_x);
        spec.enable_y_translation = enable_y;
        spec.constrain_y_translation = constrain_y;
        spec.min_y_offset = min_y.min(max_y);
        spec.max_y_offset = max_y.max(min_y);
        self.set_stage_bone_joint_spec(spec);
    }

    /// Capture a `StageSnapshotAB` in slot A from the current frame (`T-233`).
    pub fn capture_stage_snapshot_a(
        &mut self,
        label: impl Into<String>,
    ) -> Option<StageSnapshotAB> {
        let label_str = label.into();
        let snap = self.capture_stage_snapshot_ab(&label_str);
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.snapshot_a = Some(snap.clone());
        Some(snap)
    }

    /// Capture a `StageSnapshotAB` in slot B from the current frame (`T-233`).
    pub fn capture_stage_snapshot_b(
        &mut self,
        label: impl Into<String>,
    ) -> Option<StageSnapshotAB> {
        let label_str = label.into();
        let snap = self.capture_stage_snapshot_ab(&label_str);
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.snapshot_b = Some(snap.clone());
        Some(snap)
    }

    /// Capture `StageSnapshotAB` reference snapshots from `frame_a` and `frame_b` on the active
    /// timeline (`T-233`).
    pub fn set_stage_ab_reference_frames(&mut self, frame_a: u32, frame_b: u32) -> bool {
        let fps = f64::from(self.project.fps);
        let tl = &self.symbol().timeline;
        let last = tl.frame_count.saturating_sub(1);
        let fa = frame_a.min(last);
        let fb = frame_b.min(last);
        let snap_a = capture_snapshot_at_frame(self, tl, fa, fps, format!("A (F{})", fa + 1));
        let snap_b = capture_snapshot_at_frame(self, tl, fb, fps, format!("B (F{})", fb + 1));
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.snapshot_a = Some(snap_a);
        state.snapshot_b = Some(snap_b);
        true
    }

    /// Set the active `StageAbComparisonMode` (`Off`, `ShowA`, `ShowB`, `SplitVertical`) (`T-233`).
    pub fn set_stage_ab_mode(&mut self, mode: StageAbComparisonMode) {
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.mode = mode;
    }

    /// Return the active `StageAbComparisonMode` (`T-233`).
    pub fn stage_ab_mode(&self) -> StageAbComparisonMode {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions
            .get(&self.clipboard.session)
            .map(|s| s.mode)
            .unwrap_or_default()
    }

    /// Set the vertical split ratio (`0.05..=0.95`) for `StageAbComparisonMode::SplitVertical` (`T-233`).
    pub fn set_stage_ab_split_ratio(&mut self, ratio: f32) {
        if !ratio.is_finite() {
            return;
        }
        let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
        let state = sessions.entry(self.clipboard.session.clone()).or_default();
        state.split_ratio = ratio.clamp(0.05, 0.95);
    }

    /// Alias for [`Self::set_stage_ab_split_ratio`] (`T-264`).
    pub fn set_stage_ab_split(&mut self, ratio: f32) {
        self.set_stage_ab_split_ratio(ratio);
    }

    /// Toggle `StageAbComparisonMode::SplitVertical` on/off, capturing Snapshot A if empty (`T-264`).
    pub fn toggle_stage_ab_split(&mut self) -> StageAbComparisonMode {
        if self.stage_ab_mode() == StageAbComparisonMode::SplitVertical {
            self.set_stage_ab_mode(StageAbComparisonMode::Off);
            StageAbComparisonMode::Off
        } else {
            if self.stage_ab_snapshots().0.is_none() {
                let label = format!("A (F{})", self.frame + 1);
                let _ = self.capture_stage_snapshot_a(label);
            }
            self.set_stage_ab_mode(StageAbComparisonMode::SplitVertical);
            StageAbComparisonMode::SplitVertical
        }
    }

    /// Return the vertical split ratio for `Stage A/B` comparison (`T-233`).
    pub fn stage_ab_split_ratio(&self) -> f32 {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions
            .get(&self.clipboard.session)
            .map(|s| s.split_ratio)
            .unwrap_or(0.5)
    }

    /// Return the captured `(snapshot_a, snapshot_b)` pair for the current session (`T-233`).
    pub fn stage_ab_snapshots(&self) -> (Option<StageSnapshotAB>, Option<StageSnapshotAB>) {
        let sessions = STAGE_AB_SESSIONS.lock().unwrap();
        sessions
            .get(&self.clipboard.session)
            .map(|s| (s.snapshot_a.clone(), s.snapshot_b.clone()))
            .unwrap_or((None, None))
    }

    /// Return `(only_in_a, only_in_b, modified_count)` between captured `Stage A` and `Stage B`
    /// snapshots (`T-233`).
    pub fn stage_ab_diff_counts(&self) -> Option<(usize, usize, usize)> {
        let (a, b) = self.stage_ab_snapshots();
        let a = a?;
        let b = b?;
        let (only_a, only_b, modified) = diff_stage_snapshots(&a, &b);
        Some((only_a.len(), only_b.len(), modified.len()))
    }

    /// Handle interactive dragging of the vertical split divider on Stage when in
    /// `StageAbComparisonMode::SplitVertical` (`T-264`).
    pub(crate) fn stage_ab_split_input(
        &mut self,
        ui: &egui::Ui,
        canvas_rect: Rect,
        stage_rect: Rect,
    ) {
        if self.stage_ab_mode() != StageAbComparisonMode::SplitVertical || stage_rect.width() <= 1.0
        {
            let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
            if let Some(state) = sessions.get_mut(&self.clipboard.session) {
                state.dragging_split = false;
            }
            return;
        }
        let split_x = stage_rect.left() + stage_rect.width() * self.stage_ab_split_ratio();
        let pointer_pos = ui.input(|i| i.pointer.latest_pos());
        let near_line = pointer_pos.is_some_and(|p| {
            canvas_rect.contains(p)
                && stage_rect.y_range().contains(p.y)
                && (p.x - split_x).abs() <= 6.0
        });
        let primary_pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
        let primary_down = ui.input(|i| i.pointer.primary_down());

        let mut is_dragging = {
            let mut sessions = STAGE_AB_SESSIONS.lock().unwrap();
            let state = sessions.entry(self.clipboard.session.clone()).or_default();
            if primary_pressed && near_line {
                state.dragging_split = true;
            }
            if !primary_down {
                state.dragging_split = false;
            }
            state.dragging_split
        };
        if is_dragging {
            if let Some(p) = pointer_pos {
                let ratio = ((p.x - stage_rect.left()) / stage_rect.width()).clamp(0.05, 0.95);
                self.set_stage_ab_split(ratio);
            } else {
                is_dragging = false;
            }
        }
        if near_line || is_dragging {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }

    fn paint_stage_snapshot_in_rect(
        &self,
        painter: &egui::Painter,
        stage_rect: Rect,
        clip_rect: Rect,
        zoom: f32,
        snap: &StageSnapshotAB,
    ) {
        let effective_clip = clip_rect.intersect(painter.clip_rect());
        if !effective_clip.is_positive() {
            return;
        }
        let clipped = painter.with_clip_rect(effective_clip);
        let bg = Color32::from_rgba_unmultiplied(
            self.project.background[0],
            self.project.background[1],
            self.project.background[2],
            self.project.background[3],
        );
        clipped.rect_filled(effective_clip, 0.0, bg);
        let origin = if self.edit_context_is_isolated() {
            stage_rect.center()
        } else {
            stage_rect.min
        };
        for el in &snap.elements {
            if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                let parent_mat = transform_matrix(el.transform);
                for mut child in evaluate(&self.project, symbol_id, snap.frame) {
                    let c = child.transform;
                    child.transform = [
                        parent_mat[0] * c[0] + parent_mat[2] * c[1],
                        parent_mat[1] * c[0] + parent_mat[3] * c[1],
                        parent_mat[0] * c[2] + parent_mat[2] * c[3],
                        parent_mat[1] * c[2] + parent_mat[3] * c[3],
                        parent_mat[0] * c[4] + parent_mat[2] * c[5] + parent_mat[4],
                        parent_mat[1] * c[4] + parent_mat[3] * c[5] + parent_mat[5],
                    ];
                    let alpha = (el.transform.alpha * child.alpha).clamp(0.0, 1.0);
                    draw_item(
                        &clipped,
                        &child,
                        DrawStyle {
                            origin,
                            zoom,
                            opacity: alpha,
                            tint: None,
                            outlines: false,
                            bitmap_texture: None,
                        },
                        false,
                    );
                }
            } else {
                let item = DrawItem {
                    element_id: el.id.clone(),
                    name: el.name.clone(),
                    instance_path: vec![el.id.clone()],
                    layer_id: String::new(),
                    transform: transform_matrix(el.transform),
                    alpha: el.transform.alpha,
                    color_transform: el.transform.color_transform,
                    bitmap_fill: None,
                    mesh_fill: None,
                    path_fingerprint: None,
                    kind: el.kind.clone(),
                };
                draw_item(
                    &clipped,
                    &item,
                    DrawStyle {
                        origin,
                        zoom,
                        opacity: el.transform.alpha.clamp(0.0, 1.0),
                        tint: None,
                        outlines: false,
                        bitmap_texture: None,
                    },
                    false,
                );
            }
        }
    }

    fn paint_stage_ab_badge(&self, painter: &egui::Painter, center_top: Pos2, text: &str) {
        let nf = neoflash_ui::palette(painter.ctx());
        let font = neoflash_ui::typography::font(neoflash_ui::TextStyle::Small);
        let galley = painter.layout_no_wrap(text.to_owned(), font, nf.text_primary);
        let pad = Vec2::new(
            neoflash_ui::tokens::space::s2(),
            neoflash_ui::tokens::space::s1() * 0.5,
        );
        let pill = Rect::from_min_size(
            Pos2::new(center_top.x - galley.size().x * 0.5 - pad.x, center_top.y),
            galley.size() + pad * 2.0,
        );
        painter.rect_filled(pill, neoflash_ui::tokens::radius::sm(), nf.bg_raised);
        painter.rect_stroke(
            pill,
            neoflash_ui::tokens::radius::sm(),
            Stroke::new(1.0_f32, nf.border_subtle),
            StrokeKind::Inside,
        );
        painter.galley(pill.min + pad, galley, nf.text_primary);
    }

    /// Paint the `Stage A/B` split/toggle reference frame comparison overlay on the Stage (`T-233` / `T-264`).
    pub fn paint_stage_ab_comparison_overlay(
        &self,
        painter: &egui::Painter,
        stage_rect: Rect,
        zoom: f32,
    ) {
        let mode = self.stage_ab_mode();
        if mode == StageAbComparisonMode::Off {
            return;
        }
        let (snap_a, snap_b) = self.stage_ab_snapshots();
        let nf = neoflash_ui::palette(painter.ctx());
        let badge_y = stage_rect.top() + neoflash_ui::tokens::space::s2();
        match mode {
            StageAbComparisonMode::Off => {}
            StageAbComparisonMode::ShowA => {
                if let Some(a) = &snap_a {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, stage_rect, zoom, a);
                }
                self.paint_stage_ab_badge(
                    painter,
                    Pos2::new(
                        stage_rect.left() + neoflash_ui::tokens::space::s5(),
                        badge_y,
                    ),
                    "A",
                );
            }
            StageAbComparisonMode::ShowB => {
                if let Some(b) = &snap_b {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, stage_rect, zoom, b);
                }
                self.paint_stage_ab_badge(
                    painter,
                    Pos2::new(
                        stage_rect.left() + neoflash_ui::tokens::space::s5(),
                        badge_y,
                    ),
                    "B",
                );
            }
            StageAbComparisonMode::SplitVertical => {
                let ratio = self.stage_ab_split_ratio();
                let split_x = stage_rect.left() + stage_rect.width() * ratio;
                let left_rect =
                    Rect::from_min_max(stage_rect.min, Pos2::new(split_x, stage_rect.max.y));
                let right_rect =
                    Rect::from_min_max(Pos2::new(split_x, stage_rect.min.y), stage_rect.max);
                if let Some(a) = &snap_a {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, left_rect, zoom, a);
                }
                if let Some(b) = &snap_b {
                    self.paint_stage_snapshot_in_rect(painter, stage_rect, right_rect, zoom, b);
                }
                painter.vline(
                    split_x,
                    stage_rect.y_range(),
                    Stroke::new(1.5_f32, nf.guide),
                );
                let offset_x = neoflash_ui::tokens::space::s4();
                self.paint_stage_ab_badge(painter, Pos2::new(split_x - offset_x, badge_y), "A");
                self.paint_stage_ab_badge(painter, Pos2::new(split_x + offset_x, badge_y), "B");
            }
        }
    }

    // =========================================================================
    // Live Stage Gizmos & Gestures: Envelope (4x4), Perspective (2x2),
    // Asset Warp Pins, and IK Bone/Bind (`T-271`)
    // =========================================================================

    pub(crate) fn stage_live_deform_gizmos_and_gestures(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        canvas_rect: Rect,
        _scene: &[DrawItem],
    ) -> bool {
        use crate::vector::{FreeTransformSubmode, StageLiveDeformDrag, StageLiveDeformKind};

        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let to_stage = |pos: Pos2| -> [f64; 2] {
            let local = mapping.screen_to_edit(origin, zoom, pos);
            [f64::from(local.x), f64::from(local.y)]
        };
        if ui.input(|i| i.key_pressed(egui::Key::Escape))
            && let Some(drag) = self.vector.live_deform_drag.take()
        {
            if !matches!(drag.kind, StageLiveDeformKind::IkBoneCreate { .. }) {
                self.history.cancel(&mut self.project);
            }
            return true;
        }
        let selection_editable = self.selection.is_empty()
            || (self.selection.symbol == self.symbol_id()
                && self
                    .selection
                    .targets
                    .iter()
                    .all(|t| self.target_editable(t)));
        if !self.layer_editable() || !selection_editable {
            if let Some(drag) = self.vector.live_deform_drag.take()
                && !matches!(drag.kind, StageLiveDeformKind::IkBoneCreate { .. })
            {
                self.history.cancel(&mut self.project);
            }
            return matches!(self.tool, Tool::AssetWarp | Tool::Bone | Tool::Bind);
        }
        let hit_radius_px = 10.0_f32;
        let events = ui.input(|i| i.events.clone());

        // 1. Free Transform (`Tool::Transform` / `Tool::FreeTransform`) Envelope (4x4) & Perspective (2x2)
        if self.tool == Tool::Transform {
            let submode = self.free_transform_submode();
            let mode = self.authoring_tools.transform_mode;
            let envelope_active = submode == FreeTransformSubmode::Envelope
                || mode == crate::authoring_tools::FreeTransformMode::Envelope
                || self.selected_envelope_warp().is_some();
            let perspective_active = submode == FreeTransformSubmode::Perspective;

            if envelope_active {
                self.paint_envelope_4x4_stage_gizmo(painter, origin, mapping);
            } else if perspective_active {
                self.paint_perspective_2x2_stage_gizmo(painter, origin, mapping);
            }

            if envelope_active || perspective_active {
                let mut consumed = false;
                for event in &events {
                    match *event {
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            ..
                        } if canvas_rect.contains(pos) => {
                            let stage_pt = to_stage(pos);
                            if envelope_active {
                                let hit = self
                                    .envelope_warp_handles()
                                    .into_iter()
                                    .filter_map(|(r, c, pt)| {
                                        let d = to_screen(pt).distance(pos);
                                        (d <= hit_radius_px).then_some((r, c, d))
                                    })
                                    .min_by(|a, b| a.2.total_cmp(&b.2))
                                    .map(|(r, c, _)| (r, c));
                                let accept_hit = match hit {
                                    Some((r, c)) => {
                                        submode == FreeTransformSubmode::Envelope
                                            || (1..3).contains(&r)
                                            || (1..3).contains(&c)
                                    }
                                    None => false,
                                };
                                if let Some((row, col)) = hit
                                    && accept_hit
                                {
                                    self.history.begin(&self.project);
                                    self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                        kind: StageLiveDeformKind::EnvelopeHandle { row, col },
                                        before_project: self.project.clone(),
                                        press_stage: stage_pt,
                                        last_stage: stage_pt,
                                        changed: false,
                                    });
                                    consumed = true;
                                }
                            } else if perspective_active
                                && let Some(corner) = self
                                    .perspective_corners()
                                    .into_iter()
                                    .flat_map(|cs| cs.into_iter().enumerate())
                                    .filter_map(|(i, pt)| {
                                        let d = to_screen(pt).distance(pos);
                                        (d <= hit_radius_px).then_some((i, d))
                                    })
                                    .min_by(|a, b| a.1.total_cmp(&b.1))
                                    .map(|(i, _)| i)
                            {
                                self.history.begin(&self.project);
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::PerspectiveCorner { corner },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                                consumed = true;
                            }
                        }
                        egui::Event::PointerMoved(pos) => {
                            let stage_pt = to_stage(pos);
                            let shift = ui.input(|i| i.modifiers.shift);
                            let active_drag = self
                                .vector
                                .live_deform_drag
                                .as_ref()
                                .map(|d| (d.kind.clone(), d.press_stage));
                            if let Some((active_kind, press_stage)) = active_drag
                                && to_screen(stage_pt).distance(to_screen(press_stage)) > 1.0
                            {
                                match active_kind {
                                    StageLiveDeformKind::EnvelopeHandle { row, col } => {
                                        let did_change = self.apply_envelope_warp_handle_in_place(
                                            row, col, stage_pt,
                                        );
                                        if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                            drag.last_stage = stage_pt;
                                            drag.changed |= did_change;
                                        }
                                        consumed = true;
                                    }
                                    StageLiveDeformKind::PerspectiveCorner { corner } => {
                                        let did_change = self.apply_perspective_corner_in_place(
                                            corner, stage_pt, shift,
                                        );
                                        if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                            drag.last_stage = stage_pt;
                                            drag.changed |= did_change;
                                        }
                                        consumed = true;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers,
                        } => {
                            let is_ft_drag =
                                self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                                    matches!(
                                        d.kind,
                                        StageLiveDeformKind::EnvelopeHandle { .. }
                                            | StageLiveDeformKind::PerspectiveCorner { .. }
                                    )
                                });
                            if is_ft_drag
                                && let Some(mut drag) = self.vector.live_deform_drag.take()
                            {
                                let stage_pt = to_stage(pos);
                                match drag.kind {
                                    StageLiveDeformKind::EnvelopeHandle { row, col } => {
                                        if (stage_pt[0] - drag.last_stage[0])
                                            .hypot(stage_pt[1] - drag.last_stage[1])
                                            > 1e-4
                                        {
                                            drag.changed |= self
                                                .apply_envelope_warp_handle_in_place(
                                                    row, col, stage_pt,
                                                );
                                        }
                                        if drag.changed {
                                            self.commit_history();
                                        } else {
                                            self.history.cancel(&mut self.project);
                                        }
                                    }
                                    StageLiveDeformKind::PerspectiveCorner { corner } => {
                                        if (stage_pt[0] - drag.last_stage[0])
                                            .hypot(stage_pt[1] - drag.last_stage[1])
                                            > 1e-4
                                        {
                                            drag.changed |= self.apply_perspective_corner_in_place(
                                                corner,
                                                stage_pt,
                                                modifiers.shift,
                                            );
                                        }
                                        if drag.changed {
                                            self.commit_history();
                                        } else {
                                            self.history.cancel(&mut self.project);
                                        }
                                    }
                                    _ => {}
                                }
                                consumed = true;
                            }
                        }
                        _ => {}
                    }
                }
                if self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                    matches!(
                        d.kind,
                        StageLiveDeformKind::EnvelopeHandle { .. }
                            | StageLiveDeformKind::PerspectiveCorner { .. }
                    )
                }) {
                    consumed = true;
                }
                if envelope_active {
                    self.paint_envelope_4x4_stage_gizmo(painter, origin, mapping);
                } else if perspective_active {
                    self.paint_perspective_2x2_stage_gizmo(painter, origin, mapping);
                }
                if consumed || perspective_active || submode == FreeTransformSubmode::Envelope {
                    return true;
                }
            }
        }

        // 2. Asset Warp (`Tool::AssetWarp`) direct Stage pin creation, selection, dragging & mesh overlay
        if self.tool == Tool::AssetWarp {
            let allow_delete = !self.blocks_unmodified_shortcuts(ui.ctx());
            for event in &events {
                match *event {
                    egui::Event::Key {
                        key: egui::Key::Delete | egui::Key::Backspace,
                        pressed: true,
                        ..
                    } if allow_delete => {
                        if let Some(pin_id) = self.vector.selected_warp_pin.clone() {
                            let _ = self.remove_asset_warp_pin(&pin_id);
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers,
                    } if canvas_rect.contains(pos) => {
                        let stage_pt = to_stage(pos);
                        let screen_hit_pin = self
                            .asset_warp_stage_pins()
                            .into_iter()
                            .filter_map(|(id, pt, _)| {
                                let d = to_screen(pt).distance(pos);
                                (d <= hit_radius_px).then_some((id, d))
                            })
                            .min_by(|a, b| a.1.total_cmp(&b.1))
                            .map(|(id, _)| id);
                        if let Some(hit_pin_id) = screen_hit_pin {
                            if modifiers.alt {
                                let _ = self.remove_asset_warp_pin(&hit_pin_id);
                            } else {
                                self.history.begin(&self.project);
                                self.vector.selected_warp_pin = Some(hit_pin_id.clone());
                                let element_id = self
                                    .selected_element()
                                    .map(|e| e.id.clone())
                                    .unwrap_or_default();
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::AssetWarpPin {
                                        pin_id: hit_pin_id,
                                        element_id,
                                        created_on_press: false,
                                    },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                            }
                        } else if !modifiers.alt {
                            let before_project = self.project.clone();
                            self.history.begin(&self.project);
                            if let Some(new_pin_id) = self.add_asset_warp_pin_in_place(stage_pt) {
                                let element_id = self
                                    .selected_element()
                                    .map(|e| e.id.clone())
                                    .unwrap_or_default();
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::AssetWarpPin {
                                        pin_id: new_pin_id,
                                        element_id,
                                        created_on_press: true,
                                    },
                                    before_project,
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: true,
                                });
                            } else {
                                self.history.cancel(&mut self.project);
                            }
                        }
                    }
                    egui::Event::PointerMoved(pos) => {
                        let stage_pt = to_stage(pos);
                        let pin_drag = self.vector.live_deform_drag.as_ref().and_then(|d| match &d
                            .kind
                        {
                            StageLiveDeformKind::AssetWarpPin {
                                pin_id,
                                created_on_press,
                                ..
                            } => Some((pin_id.clone(), *created_on_press, d.press_stage)),
                            _ => None,
                        });
                        if let Some((pin_id, created_on_press, press_stage)) = pin_drag {
                            let moved_dist = to_screen(stage_pt).distance(to_screen(press_stage));
                            if !created_on_press || moved_dist > 2.0 {
                                let did_move =
                                    self.apply_asset_warp_pin_in_place(&pin_id, stage_pt);
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.last_stage = stage_pt;
                                    drag.changed |= did_move;
                                }
                            }
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    } => {
                        let is_pin_drag = self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                            matches!(d.kind, StageLiveDeformKind::AssetWarpPin { .. })
                        });
                        if is_pin_drag
                            && let Some(mut drag) = self.vector.live_deform_drag.take()
                            && let StageLiveDeformKind::AssetWarpPin {
                                pin_id,
                                created_on_press,
                                ..
                            } = drag.kind
                        {
                            let stage_pt = to_stage(pos);
                            let moved_dist =
                                to_screen(stage_pt).distance(to_screen(drag.press_stage));
                            if (!created_on_press || moved_dist > 2.0)
                                && (stage_pt[0] - drag.last_stage[0])
                                    .hypot(stage_pt[1] - drag.last_stage[1])
                                    > 1e-4
                            {
                                drag.changed |=
                                    self.apply_asset_warp_pin_in_place(&pin_id, stage_pt);
                            }
                            if drag.changed {
                                self.commit_history();
                            } else {
                                self.history.cancel(&mut self.project);
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.paint_asset_warp_stage_gizmos(painter, origin, mapping);
            return true;
        }

        // 3. IK Bone (`Tool::Bone`) & Bind (`Tool::Bind`) live Stage gizmos and gestures
        if self.tool == Tool::Bone || self.tool == Tool::Bind {
            for event in &events {
                match *event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers,
                    } if canvas_rect.contains(pos) => {
                        let stage_pt = to_stage(pos);
                        if self.tool == Tool::Bone {
                            let poses = self.ik_bone_stage_poses();
                            let screen_bone_hit = poses
                                .iter()
                                .filter_map(|(arm_id, bone_id, _, tail, _)| {
                                    let d = to_screen(*tail).distance(pos);
                                    (d <= hit_radius_px).then_some((
                                        arm_id.clone(),
                                        bone_id.clone(),
                                        d,
                                    ))
                                })
                                .min_by(|a, b| a.2.total_cmp(&b.2))
                                .or_else(|| {
                                    poses
                                        .iter()
                                        .filter_map(|(arm_id, bone_id, head, _, _)| {
                                            let d = to_screen(*head).distance(pos);
                                            (d <= hit_radius_px).then_some((
                                                arm_id.clone(),
                                                bone_id.clone(),
                                                d,
                                            ))
                                        })
                                        .min_by(|a, b| a.2.total_cmp(&b.2))
                                })
                                .or_else(|| {
                                    poses
                                        .into_iter()
                                        .filter_map(|(arm_id, bone_id, head, tail, _)| {
                                            let hs = to_screen(head);
                                            let ts = to_screen(tail);
                                            let v = ts - hs;
                                            let len_sq = v.length_sq();
                                            let t = if len_sq > 1e-6 {
                                                ((pos - hs).dot(v) / len_sq).clamp(0.0, 1.0)
                                            } else {
                                                0.0
                                            };
                                            let d = (hs + v * t).distance(pos);
                                            (d <= hit_radius_px).then_some((arm_id, bone_id, d))
                                        })
                                        .min_by(|a, b| a.2.total_cmp(&b.2))
                                });
                            if let Some((arm_id, bone_id, _)) = screen_bone_hit {
                                self.history.begin(&self.project);
                                self.vector.selected_ik_bone = Some(bone_id.clone());
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::IkBoneEffector {
                                        armature_id: arm_id,
                                        bone_id,
                                    },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                            } else {
                                self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                    kind: StageLiveDeformKind::IkBoneCreate {
                                        start_stage: stage_pt,
                                        current_stage: stage_pt,
                                    },
                                    before_project: self.project.clone(),
                                    press_stage: stage_pt,
                                    last_stage: stage_pt,
                                    changed: false,
                                });
                            }
                        } else {
                            // Tool::Bind: bind or unbind shape contour points / instances
                            let before_project = self.project.clone();
                            self.history.begin(&self.project);
                            let did_bind =
                                self.apply_bind_stage_point_in_place(stage_pt, modifiers.alt);
                            self.vector.live_deform_drag = Some(StageLiveDeformDrag {
                                kind: StageLiveDeformKind::IkBindSweep {
                                    unbind: modifiers.alt,
                                },
                                before_project,
                                press_stage: stage_pt,
                                last_stage: stage_pt,
                                changed: did_bind,
                            });
                        }
                    }
                    egui::Event::PointerMoved(pos) => {
                        let stage_pt = to_stage(pos);
                        let active_drag = self
                            .vector
                            .live_deform_drag
                            .as_ref()
                            .map(|d| (d.kind.clone(), d.press_stage));
                        match active_drag {
                            Some((
                                StageLiveDeformKind::IkBoneEffector {
                                    armature_id,
                                    bone_id,
                                },
                                press_stage,
                            )) if to_screen(stage_pt).distance(to_screen(press_stage)) > 1.0 => {
                                let did_pose = self.apply_ik_bone_effector_in_place(
                                    &armature_id,
                                    &bone_id,
                                    stage_pt,
                                );
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.last_stage = stage_pt;
                                    drag.changed |= did_pose;
                                }
                            }
                            Some((StageLiveDeformKind::IkBoneCreate { start_stage, .. }, _)) => {
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.kind = StageLiveDeformKind::IkBoneCreate {
                                        start_stage,
                                        current_stage: stage_pt,
                                    };
                                    drag.last_stage = stage_pt;
                                }
                            }
                            Some((StageLiveDeformKind::IkBindSweep { unbind }, _)) => {
                                let did_bind =
                                    self.apply_bind_stage_point_in_place(stage_pt, unbind);
                                if let Some(drag) = self.vector.live_deform_drag.as_mut() {
                                    drag.last_stage = stage_pt;
                                    drag.changed |= did_bind;
                                }
                            }
                            _ => {}
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    } => {
                        let is_ik_drag = self.vector.live_deform_drag.as_ref().is_some_and(|d| {
                            matches!(
                                d.kind,
                                StageLiveDeformKind::IkBoneEffector { .. }
                                    | StageLiveDeformKind::IkBoneCreate { .. }
                                    | StageLiveDeformKind::IkBindSweep { .. }
                            )
                        });
                        if is_ik_drag && let Some(mut drag) = self.vector.live_deform_drag.take() {
                            let stage_pt = to_stage(pos);
                            match drag.kind {
                                StageLiveDeformKind::IkBoneEffector {
                                    armature_id,
                                    bone_id,
                                } => {
                                    if (stage_pt[0] - drag.last_stage[0])
                                        .hypot(stage_pt[1] - drag.last_stage[1])
                                        > 1e-4
                                    {
                                        drag.changed |= self.apply_ik_bone_effector_in_place(
                                            &armature_id,
                                            &bone_id,
                                            stage_pt,
                                        );
                                    }
                                    if drag.changed {
                                        self.commit_history();
                                    } else {
                                        self.history.cancel(&mut self.project);
                                    }
                                }
                                StageLiveDeformKind::IkBoneCreate { start_stage, .. } => {
                                    if pos.distance(to_screen(start_stage)) >= 4.0 {
                                        let _ = self.create_ik_bone_on_stage(start_stage, stage_pt);
                                    }
                                }
                                StageLiveDeformKind::IkBindSweep { .. } => {
                                    if drag.changed {
                                        self.commit_history();
                                    } else {
                                        self.history.cancel(&mut self.project);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.paint_ik_bone_and_bind_stage_gizmos(painter, origin, mapping, to_screen);
            return true;
        }

        false
    }

    fn paint_envelope_4x4_stage_gizmo(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        let handles = self.envelope_warp_handles();
        if handles.len() != 16 {
            return;
        }
        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let nf = neoflash_ui::palette(painter.ctx());
        let grid_stroke = Stroke::new(1.0_f32, nf.accent_default);
        for r in 0..4 {
            for c in 0..3 {
                let p0 = to_screen(handles[r * 4 + c].2);
                let p1 = to_screen(handles[r * 4 + c + 1].2);
                crate::theme::stage_gizmo::line_segment(painter, [p0, p1], grid_stroke);
            }
        }
        for c in 0..4 {
            for r in 0..3 {
                let p0 = to_screen(handles[r * 4 + c].2);
                let p1 = to_screen(handles[(r + 1) * 4 + c].2);
                crate::theme::stage_gizmo::line_segment(painter, [p0, p1], grid_stroke);
            }
        }
        for (r, c, pos) in handles {
            let sp = to_screen(pos);
            let is_interior = (1..3).contains(&r) && (1..3).contains(&c);
            if is_interior {
                crate::theme::stage_gizmo::handle_circle(painter, sp, 4.0, nf.accent_default);
            } else {
                let handle_rect = Rect::from_center_size(sp, Vec2::splat(7.0));
                crate::theme::stage_gizmo::handle_rect(
                    painter,
                    handle_rect,
                    1.0,
                    nf.accent_default,
                );
            }
        }
    }

    fn paint_perspective_2x2_stage_gizmo(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        let Some(corners) = self.perspective_corners() else {
            return;
        };
        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let nf = neoflash_ui::palette(painter.ctx());
        let pts = corners.map(to_screen);
        let edge_stroke = Stroke::new(1.5_f32, nf.accent_default);
        let diag_stroke = Stroke::new(1.0_f32, nf.guide);
        for i in 0..4 {
            crate::theme::stage_gizmo::line_segment(
                painter,
                [pts[i], pts[(i + 1) % 4]],
                edge_stroke,
            );
        }
        crate::theme::stage_gizmo::line_segment(painter, [pts[0], pts[2]], diag_stroke);
        crate::theme::stage_gizmo::line_segment(painter, [pts[1], pts[3]], diag_stroke);
        for sp in pts {
            let handle_rect = Rect::from_center_size(sp, Vec2::splat(7.0));
            crate::theme::stage_gizmo::handle_rect(painter, handle_rect, 1.0, nf.accent_default);
        }
    }

    fn paint_asset_warp_stage_gizmos(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
    ) {
        let zoom = self.zoom.max(0.01);
        let to_screen = |pt: [f64; 2]| -> Pos2 {
            mapping.edit_to_screen(origin, zoom, Pos2::new(pt[0] as f32, pt[1] as f32))
        };
        let nf = neoflash_ui::palette(painter.ctx());
        let pins = self.asset_warp_stage_pins();
        if let Some(el) = self.selected_element()
            && let Some(rig) = self
                .symbol()
                .timeline
                .layers
                .get(self.layer)
                .and_then(|l| l.key_at(self.frame))
                .and_then(|k| k.asset_warp(&el.id))
            && let Some(mesh) = neoflash_core::ik_puppet_3d::build_asset_warp_mesh(el, rig)
        {
            let mat = neoflash_core::transform_matrix(el.transform);
            let apply_mat = |v: [f64; 2]| -> [f64; 2] {
                [
                    mat[0] * v[0] + mat[2] * v[1] + mat[4],
                    mat[1] * v[0] + mat[3] * v[1] + mat[5],
                ]
            };
            let mesh_stroke = Stroke::new(1.0_f32, nf.border_subtle);
            for tri in &mesh.triangles {
                let p0 = to_screen(apply_mat(mesh.deformed_vertices[tri[0]]));
                let p1 = to_screen(apply_mat(mesh.deformed_vertices[tri[1]]));
                let p2 = to_screen(apply_mat(mesh.deformed_vertices[tri[2]]));
                painter.line_segment([p0, p1], mesh_stroke);
                painter.line_segment([p1, p2], mesh_stroke);
                painter.line_segment([p2, p0], mesh_stroke);
            }
        }
        let selected_pin = self.vector.selected_warp_pin.as_deref();
        for (id, pos, _kind) in &pins {
            let sp = to_screen(*pos);
            let is_sel = selected_pin == Some(id.as_str());
            let radius = if is_sel { 6.5 } else { 5.0 };
            crate::theme::stage_gizmo::handle_circle(
                painter,
                sp,
                radius,
                crate::theme::stage_gizmo::VANISHING_AND_PIN,
            );
        }
    }

    fn paint_ik_bone_and_bind_stage_gizmos(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        mapping: StageMapping,
        to_screen: impl Fn([f64; 2]) -> Pos2,
    ) {
        let nf = neoflash_ui::palette(painter.ctx());
        let selected_bone = self.vector.selected_ik_bone.as_deref();
        let poses = self.ik_bone_stage_poses();
        for (_arm_id, bone_id, head, tail, _angle) in &poses {
            let hs = to_screen(*head);
            let ts = to_screen(*tail);
            let is_sel = selected_bone == Some(bone_id.as_str());
            let stroke = Stroke::new(if is_sel { 2.2_f32 } else { 1.6_f32 }, nf.accent_default);
            let dir = ts - hs;
            let len = dir.length();
            if len > 4.0 {
                let unit = dir / len;
                let perp = Vec2::new(-unit.y, unit.x);
                let wing = (len * 0.14).clamp(3.0, 9.0);
                let mid = hs + dir * 0.25;
                let left = mid + perp * wing;
                let right = mid - perp * wing;
                crate::theme::stage_gizmo::line_segment(painter, [hs, left], stroke);
                crate::theme::stage_gizmo::line_segment(painter, [left, ts], stroke);
                crate::theme::stage_gizmo::line_segment(painter, [ts, right], stroke);
                crate::theme::stage_gizmo::line_segment(painter, [right, hs], stroke);
            } else {
                crate::theme::stage_gizmo::line_segment(painter, [hs, ts], stroke);
            }
            crate::theme::stage_gizmo::handle_circle(painter, hs, 5.0, nf.accent_default);
            crate::theme::stage_gizmo::handle_circle(
                painter,
                ts,
                if is_sel { 5.5 } else { 4.5 },
                crate::theme::stage_gizmo::VANISHING_AND_PIN,
            );
        }

        if let Some(drag) = &self.vector.live_deform_drag
            && let crate::vector::StageLiveDeformKind::IkBoneCreate {
                start_stage,
                current_stage,
            } = drag.kind
        {
            let hs = to_screen(start_stage);
            let ts = to_screen(current_stage);
            let guide_col = crate::theme::stage_gizmo::VANISHING_AND_PIN;
            let preview_stroke = Stroke::new(1.5_f32, guide_col);
            crate::theme::stage_gizmo::line_segment(painter, [hs, ts], preview_stroke);
            crate::theme::stage_gizmo::handle_circle(painter, hs, 4.5, guide_col);
            crate::theme::stage_gizmo::handle_circle(painter, ts, 4.0, guide_col);
        }

        if self.tool == Tool::Bind
            && let Some(el) = self.selected_element()
            && let Some(cmds) = crate::vector::editable_element_commands(el)
                .or_else(|| el.to_path_commands().map(|(c, _)| c))
        {
            let mat = transform_matrix(el.transform);
            let zoom = self.zoom.max(0.01);
            let bound_bone_id =
                selected_bone.or_else(|| poses.first().map(|(_, b, _, _, _)| b.as_str()));
            let bound_indices = bound_bone_id
                .map(|bid| self.bound_vertices_for_bone(&el.id, bid))
                .unwrap_or_default();
            let mut v_idx = 0_usize;
            for cmd in cmds {
                let pt = match cmd {
                    PathCommand::MoveTo { x, y }
                    | PathCommand::LineTo { x, y }
                    | PathCommand::QuadraticTo { x, y, .. }
                    | PathCommand::CubicTo { x, y, .. } => Some(Pos2::new(x as f32, y as f32)),
                    PathCommand::Close => None,
                };
                if let Some(local_pt) = pt {
                    let sp = mapping.edit_to_screen(origin, zoom, affine(mat, local_pt));
                    let is_bound = bound_indices.contains(&v_idx);
                    if is_bound {
                        crate::theme::stage_gizmo::handle_rect(
                            painter,
                            Rect::from_center_size(sp, Vec2::splat(7.0)),
                            1.0,
                            crate::theme::stage_gizmo::VANISHING_AND_PIN,
                        );
                    } else {
                        crate::theme::stage_gizmo::handle_rect(
                            painter,
                            Rect::from_center_size(sp, Vec2::splat(6.0)),
                            1.0,
                            nf.accent_default,
                        );
                    }
                    v_idx += 1;
                }
            }
        }
    }
}

#[allow(dead_code)]
fn capture_snapshot_at_frame(
    editor: &Editor,
    tl: &Timeline,
    frame: u32,
    fps: f64,
    label: String,
) -> StageSnapshotAB {
    let mut elements = Vec::new();
    for layer in &tl.layers {
        if layer.properties.role != neoflash_core::LayerRole::Folder
            && layer.properties.role != neoflash_core::LayerRole::Guide
            && neoflash_core::layer_effectively_visible(tl, layer)
            && editor.is_layer_id_effectively_soloed(&layer.id)
        {
            elements.extend(sample_layer_in_at_fps(tl, layer, frame, fps));
        }
    }
    StageSnapshotAB {
        label,
        frame,
        elements,
    }
}

#[allow(dead_code)]
fn diff_stage_snapshots(a: &StageSnapshotAB, b: &StageSnapshotAB) -> (Vec<Id>, Vec<Id>, Vec<Id>) {
    let mut only_a = Vec::new();
    let mut only_b = Vec::new();
    let mut modified = Vec::new();
    for el_a in &a.elements {
        if let Some(el_b) = b.elements.iter().find(|e| e.id == el_a.id) {
            if el_a != el_b {
                modified.push(el_a.id.clone());
            }
        } else {
            only_a.push(el_a.id.clone());
        }
    }
    for el_b in &b.elements {
        if !a.elements.iter().any(|e| e.id == el_b.id) {
            only_b.push(el_b.id.clone());
        }
    }
    (only_a, only_b, modified)
}

/// Stage A/B reference comparison mode (`T-233`).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StageAbComparisonMode {
    #[default]
    Off,
    ShowA,
    ShowB,
    SplitVertical,
}

/// Alias for [`StageAbComparisonMode`] (`T-264`).
#[allow(dead_code)]
pub type StageAbMode = StageAbComparisonMode;

#[allow(dead_code)]
#[derive(Clone)]
struct StageAbSessionState {
    mode: StageAbComparisonMode,
    split_ratio: f32,
    dragging_split: bool,
    snapshot_a: Option<StageSnapshotAB>,
    snapshot_b: Option<StageSnapshotAB>,
    joint_specs: Vec<IkJointSpec>,
}

impl Default for StageAbSessionState {
    fn default() -> Self {
        Self {
            mode: StageAbComparisonMode::Off,
            split_ratio: 0.5,
            dragging_split: false,
            snapshot_a: None,
            snapshot_b: None,
            joint_specs: Vec::new(),
        }
    }
}

#[allow(dead_code)]
static STAGE_AB_SESSIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, StageAbSessionState>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));

/// Linear onion-skin ghost opacity from `falloff_percent`% at `distance == 1` to `15`% at
/// `range_len` (when `range_len <= 1`, the single ghost uses `falloff_percent`%).
pub(crate) fn onion_ghost_opacity(falloff_percent: f32, distance: u32, range_len: u32) -> f64 {
    let near = (f64::from(falloff_percent) / 100.0).clamp(0.15, 1.0);
    let far = 0.15;
    let d = distance.max(1);
    if range_len <= 1 {
        return near;
    }
    let t = (f64::from(d - 1) / f64::from(range_len - 1)).clamp(0.0, 1.0);
    near + (far - near) * t
}

#[cfg(test)]
mod symbol_context_tests {
    use super::*;

    fn draw(id: &str, group: Option<&str>) -> AuthoredDraw {
        AuthoredDraw {
            item: DrawItem {
                element_id: id.into(),
                name: String::new(),
                instance_path: vec![id.into()],
                layer_id: "layer".into(),
                transform: [1., 0., 0., 1., 0., 0.],
                alpha: 1.,
                color_transform: ColorTransform::default(),
                bitmap_fill: None,
                mesh_fill: None,
                path_fingerprint: None,
                kind: ElementKind::Rectangle {
                    width: 10.,
                    height: 10.,
                    fill: [0, 0, 0, 255],
                    stroke: [0; 4],
                    stroke_width: 0.,
                },
            },
            clip_ids: vec![],
            outline_color: None,
            mask_group: group.map(str::to_owned),
            blend_mode: BlendMode::Normal,
        }
    }

    #[test]
    fn inherited_inverted_clip_wraps_the_composited_child_once() {
        let inherited = SymbolContextClips {
            ids: vec!["inverted-parent".into()],
            clips: vec![RuntimeClip {
                id: "inverted-parent".into(),
                components: vec![],
                alpha_components: None,
                invert: true,
            }],
        };
        let mut scene = AuthoredScene {
            draws: vec![draw("plain", None), draw("grouped", Some("inner"))],
            clips: vec![],
            mask_groups: vec![AuthoredMaskGroup {
                id: "inner".into(),
                parent_id: None,
                clip_ids: vec![],
                blend_mode: BlendMode::Normal,
            }],
        };

        inherited.attach(&mut scene, "test");

        let wrapper = scene
            .mask_groups
            .iter()
            .find(|group| group.id == "@symbol-edit-context:test")
            .expect("inverted clips need the same composite wrapper as alpha masks");
        assert_eq!(wrapper.clip_ids, ["inverted-parent"]);
        assert_eq!(
            scene.draws[0].mask_group.as_deref(),
            Some(wrapper.id.as_str())
        );
        assert_eq!(
            scene.mask_groups[0].parent_id.as_deref(),
            Some(wrapper.id.as_str())
        );
        assert!(
            scene
                .draws
                .iter()
                .all(|draw| { draw.clip_ids.iter().any(|id| id == "inverted-parent") })
        );
    }
}

#[cfg(test)]
mod stage_tools_and_context_menu_tests {
    use super::deco_spray::{StageDecoEffect, StageDecoOptions, StageSprayOptions};
    use super::ik::{Gizmo3dHandle, Stage3dAuthoringState};
    use super::properties_tool::StageStickyToolMode;
    use super::*;
    use crate::app::ScriptTarget;
    use crate::selection::SelectionTarget;

    fn make_test_editor() -> Editor {
        let ctx = egui::Context::default();
        Editor::from_project(&ctx, Project::blank())
    }

    fn make_test_element(id: &str, name: &str, x: f64, y: f64, kind: ElementKind) -> Element {
        let mut el = generate_deco_elements(
            DecoEffectKind::FlowerBrush,
            [0.0, 0.0],
            100.0,
            20.0,
            [0, 0, 0, 255],
            [0, 0, 0, 255],
        )
        .into_iter()
        .next()
        .expect("template element");
        el.id = id.into();
        el.name = name.into();
        el.transform = Transform {
            x,
            y,
            ..Transform::default()
        };
        el.merge = false;
        el.kind = kind;
        el
    }

    fn sel_target(editor: &Editor, element_id: &str) -> SelectionTarget {
        let layer_id = editor.symbol().timeline.layers[0].id.clone();
        SelectionTarget {
            layer: layer_id,
            element: element_id.into(),
        }
    }

    fn add_symbol_with_rect(editor: &mut Editor, sym_id: &str, name: &str, kind: SymbolKind) -> Id {
        let mut sym = editor.project.symbols[0].clone();
        sym.id = sym_id.into();
        sym.name = name.into();
        sym.kind = kind;
        sym.folder.clear();
        sym.linkage_id = None;
        sym.class_name = None;
        sym.set_scale9_grid(None);
        sym.timeline.frame_count = if kind == SymbolKind::Button { 4 } else { 1 };
        sym.timeline.guides.clear();
        sym.timeline.layers.truncate(1);
        let layer = &mut sym.timeline.layers[0];
        layer.id = format!("{sym_id}-layer");
        layer.properties = LayerProperties::default();
        layer.keyframes.truncate(1);
        let kf = &mut layer.keyframes[0];
        kf.frame = 0;
        kf.elements = vec![make_test_element(
            &format!("{sym_id}-rect"),
            "",
            0.0,
            0.0,
            ElementKind::Rectangle {
                width: 40.0,
                height: 30.0,
                fill: [200, 80, 60, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
        )];
        editor.project.symbols.push(sym);
        sym_id.into()
    }

    fn place_instance_on_root(
        editor: &mut Editor,
        el_id: &str,
        symbol_id: &str,
        x: f64,
        y: f64,
        playback: InstancePlayback,
    ) {
        let root_id = editor.project.root.clone();
        let sym = editor.project.symbol_mut(&root_id).unwrap();
        sym.timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                el_id,
                el_id,
                x,
                y,
                ElementKind::Instance {
                    symbol_id: symbol_id.into(),
                    playback,
                },
            ));
    }

    #[test]
    fn t190_stage_context_actions_eligibility_default_events_and_sticky_right_click() {
        let mut editor = make_test_editor();
        let mc_sym = add_symbol_with_rect(&mut editor, "mc-sym", "HeroMC", SymbolKind::MovieClip);
        let btn_sym = add_symbol_with_rect(&mut editor, "btn-sym", "PlayBtn", SymbolKind::Button);
        let gfx_sym = add_symbol_with_rect(&mut editor, "gfx-sym", "BadgeGfx", SymbolKind::Graphic);

        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        place_instance_on_root(
            &mut editor,
            "inst-mc",
            &mc_sym,
            20.0,
            20.0,
            InstancePlayback::Independent,
        );
        place_instance_on_root(
            &mut editor,
            "inst-btn",
            &btn_sym,
            100.0,
            20.0,
            InstancePlayback::SingleFrame(0),
        );
        place_instance_on_root(
            &mut editor,
            "inst-gfx",
            &gfx_sym,
            180.0,
            20.0,
            InstancePlayback::Loop,
        );
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "raw-shape",
                "",
                260.0,
                20.0,
                ElementKind::Rectangle {
                    width: 30.0,
                    height: 30.0,
                    fill: [50, 120, 220, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
            ));

        // Right-clicking under a sticky tool (Brush / Deco) selects the clicked placement.
        editor.tool = Tool::Brush;
        editor.set_stage_sticky_tool_mode(StageStickyToolMode::Deco);
        let ctx = egui::Context::default();
        let mut picked_under_brush = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                let scene = evaluate(&editor.project, &root_id, 0);
                picked_under_brush = editor.select_stage_context_target(
                    &scene,
                    p,
                    Pos2::new(110.0, 30.0),
                    StageMapping::identity(),
                );
            });
        });
        assert_eq!(picked_under_brush.as_deref(), Some("inst-btn"));
        assert_eq!(
            editor.selection.targets,
            vec![sel_target(&editor, "inst-btn")]
        );
        assert!(editor.can_open_selected_object_actions());

        // Snapshot project & undo state before opening Actions on empty Button instance.
        let project_before = editor.project.clone();
        let undo_len_before = editor.history.undo_len();
        editor.playing = true;
        editor.script_event = ObjectEvent::EnterFrame;
        assert!(editor.open_selected_object_actions());
        assert!(!editor.playing, "opening Actions must stop playback");
        assert!(matches!(editor.script_target, ScriptTarget::Object));
        assert_eq!(
            editor.script_event,
            ObjectEvent::Click,
            "empty Button instance must default to Click"
        );
        assert_eq!(
            editor.history.undo_len(),
            undo_len_before,
            "opening Actions on empty Button must not push Undo"
        );
        assert_eq!(
            editor.project, project_before,
            "opening Actions on empty Button must not create ObjectScript or keyframe"
        );

        // Selecting an empty MovieClip instance defaults to Load without mutating the project.
        let t_mc = sel_target(&editor, "inst-mc");
        editor.set_selection(vec![t_mc.clone()]);
        assert!(editor.can_open_selected_object_actions());
        assert!(editor.open_selected_object_actions());
        assert!(matches!(editor.script_target, ScriptTarget::Object));
        assert_eq!(
            editor.script_event,
            ObjectEvent::Load,
            "empty MovieClip instance must default to Load"
        );
        assert_eq!(editor.history.undo_len(), undo_len_before);
        assert_eq!(editor.project, project_before);

        // When handlers exist on the instance, preserve matching event or pick first existing handler.
        let obj_script: ObjectScript = serde_json::from_value(serde_json::json!({
            "event": "enter_frame",
            "script": {
                "id": "script-ef",
                "name": "onEnterFrame",
                "language": "action_script2",
                "source": "this._x += 1;"
            }
        }))
        .expect("deserialize ObjectScript");
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .iter_mut()
            .find(|e| e.id == "inst-mc")
            .unwrap()
            .scripts
            .push(obj_script);
        editor.script_event = ObjectEvent::Click;
        assert!(editor.open_selected_object_actions());
        assert_eq!(editor.script_event, ObjectEvent::EnterFrame);

        // Disabled for Graphic instances, raw shapes, multi-selection, and locked layers.
        let t_gfx = sel_target(&editor, "inst-gfx");
        let t_raw = sel_target(&editor, "raw-shape");
        let t_btn = sel_target(&editor, "inst-btn");
        editor.set_selection(vec![t_gfx]);
        assert!(!editor.can_open_selected_object_actions());
        editor.set_selection(vec![t_raw.clone()]);
        assert!(!editor.can_open_selected_object_actions());
        editor.set_selection(vec![t_mc.clone(), t_btn.clone()]);
        assert!(!editor.can_open_selected_object_actions());

        editor.set_selection(vec![t_mc]);
        editor.toggle_selected_layers_lock(0);
        assert!(!editor.can_open_selected_object_actions());
        editor.toggle_selected_layers_lock(0);

        // F9 (`open_actions_for_current_context`) opens Object target when eligible instance is selected,
        // and Frame target when a non-actionable element or nothing is selected.
        editor.set_selection(vec![t_btn]);
        editor.open_actions_for_current_context();
        assert!(matches!(editor.script_target, ScriptTarget::Object));
        assert_eq!(editor.script_event, ObjectEvent::Click);

        editor.set_selection(vec![t_raw]);
        editor.open_actions_for_current_context();
        assert!(matches!(editor.script_target, ScriptTarget::Frame));
    }

    #[test]
    fn t177_stage_and_library_trace_bitmap_context_workflow() {
        let mut editor = make_test_editor();
        // Minimal valid 4x4 PNG image (red/blue pixels).
        let mut png_bytes = Vec::new();
        {
            let mut img = image::RgbaImage::new(4, 4);
            for y in 0..4 {
                for x in 0..4 {
                    let px = if x < 2 {
                        image::Rgba([220, 40, 40, 255])
                    } else {
                        image::Rgba([40, 90, 220, 255])
                    };
                    img.put_pixel(x, y, px);
                }
            }
            let mut cursor = std::io::Cursor::new(&mut png_bytes);
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut cursor, image::ImageFormat::Png)
                .expect("encode test png");
        }
        let res_unit =
            ResourceUnit::from_bytes("res-bmp", "sprite.png", "image/png", &png_bytes).unwrap();
        editor.project.resources.push(res_unit);
        editor.project.format_version = editor.project.format_version.max(3);
        editor.project.upgrade_format_for_features();

        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "placed-bmp",
                "",
                10.0,
                15.0,
                ElementKind::Bitmap {
                    resource_id: "res-bmp".into(),
                    width: 4,
                    height: 4,
                    smoothing: false,
                },
            ));

        // Right-clicking placed bitmap under Rectangle tool selects it and enables Stage bitmap commands.
        editor.tool = Tool::Rectangle;
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                let scene = evaluate(&editor.project, &root_id, 0);
                let picked = editor.select_stage_context_target(
                    &scene,
                    p,
                    Pos2::new(12.0, 17.0),
                    StageMapping::identity(),
                );
                assert_eq!(picked.as_deref(), Some("placed-bmp"));
            });
        });
        assert_eq!(
            editor.selected_stage_bitmap_resource_id().as_deref(),
            Some("res-bmp")
        );
        assert!(editor.can_trace_bitmap());
        editor.open_trace_bitmap_dialog(&ctx);
        assert!(editor.bitmap_trace.dialog.is_some());
        editor.bitmap_trace.dialog = None;

        editor.open_bitmap_properties_dialog(&ctx, None);

        // Library-only trace creates a new editable vector symbol while preserving the source bitmap resource
        // in one atomic Undo step.
        editor.clear_selection();
        let symbols_before = editor.project.symbols.len();
        let undo_before = editor.history.undo_len();
        let created_sym_id = editor
            .trace_library_bitmap_resource("res-bmp")
            .expect("library bitmap trace should succeed");
        assert_eq!(editor.project.symbols.len(), symbols_before + 1);
        assert_eq!(editor.history.undo_len(), undo_before + 1);
        assert!(
            editor.project.resources.iter().any(|u| u.id == "res-bmp"),
            "source bitmap resource must remain untouched"
        );
        let traced_sym = editor
            .project
            .symbol(&created_sym_id)
            .expect("new traced symbol in library");
        assert_eq!(traced_sym.kind, SymbolKind::Graphic);
        assert!(
            traced_sym.timeline.layers[0].keyframes[0]
                .elements
                .iter()
                .all(|el| matches!(el.kind, ElementKind::Path { .. }))
        );
        assert!(
            !traced_sym.timeline.layers[0].keyframes[0]
                .elements
                .is_empty()
        );
        assert_eq!(
            editor.library_selected.as_deref(),
            Some(created_sym_id.as_str())
        );

        // Single Undo removes the traced symbol and restores the previous state cleanly.
        editor.undo();
        assert_eq!(editor.project.symbols.len(), symbols_before);
        assert!(editor.project.resources.iter().any(|u| u.id == "res-bmp"));
    }

    #[test]
    fn t180_stage_deco_and_spray_gestures_respect_transform_lock_and_single_undo() {
        let mut editor = make_test_editor();
        let leaf_sym = add_symbol_with_rect(&mut editor, "leaf-sym", "Leaf", SymbolKind::Graphic);
        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        editor
            .project
            .symbol_mut(&root_id)
            .unwrap()
            .timeline
            .frame_count = 3;
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0]
            .keyframes
            .push(Keyframe {
                frame: 2,
                elements: vec![make_test_element(
                    "existing-frame-two",
                    "Existing",
                    200.0,
                    80.0,
                    ElementKind::Rectangle {
                        width: 24.0,
                        height: 24.0,
                        fill: [180, 80, 40, 255],
                        stroke: [0, 0, 0, 0],
                        stroke_width: 0.0,
                    },
                )],
                label: "preserve destination".into(),
                ..Keyframe::default()
            });

        // Configure animated Deco Vine Fill with step frames and custom branch angle.
        editor.set_stage_deco_options(StageDecoOptions {
            effect_index: StageDecoEffect::VineFill.index(),
            branch_angle_deg: 40.0,
            scale_pct: 115.0,
            segment_px: 24.0,
            step_frames: 2,
            animate_pattern: true,
            primary_color: [36, 160, 88, 255],
            secondary_color: [220, 190, 60, 255],
        });

        let before_deco = editor.project.clone();
        let undo_before = editor.history.undo_len();
        let created_deco = editor.apply_stage_deco_local_gesture(&[[40.0, 40.0], [120.0, 80.0]]);
        assert!(!created_deco.is_empty());
        assert_eq!(
            editor
                .selection
                .targets
                .iter()
                .map(|t| t.element.clone())
                .collect::<Vec<_>>(),
            created_deco
        );
        assert_eq!(
            editor.history.undo_len(),
            undo_before + 1,
            "one Deco gesture must commit as one Undo step"
        );
        assert!(
            editor.symbol().timeline.layers[0].keyframes.len() > 1,
            "animated Deco gesture must step keyframes across the timeline"
        );
        let occupied = editor.symbol().timeline.layers[0].key_at(2).unwrap();
        assert_eq!(occupied.label, "preserve destination");
        assert!(
            occupied
                .elements
                .iter()
                .any(|element| element.id == "existing-frame-two"),
            "animated Deco must preserve unrelated artwork on an occupied destination key"
        );

        editor.undo();
        assert_eq!(editor.project, before_deco);

        // Spray Brush gesture with Library symbol instances and deterministic seed.
        editor.set_stage_spray_options(StageSprayOptions {
            symbol_id: Some(leaf_sym),
            use_dots: false,
            fill: [50, 140, 240, 255],
            scale_w_pct: 90.0,
            scale_h_pct: 90.0,
            random_scaling: true,
            rotate_symbol: true,
            random_rotation: true,
            brush_width: 36.0,
            brush_height: 20.0,
            brush_angle_deg: 25.0,
            seed: 42,
        });
        let undo_before_spray = editor.history.undo_len();
        let sprayed =
            editor.apply_stage_spray_local_gesture(&[[30.0, 30.0], [90.0, 50.0], [150.0, 70.0]]);
        assert!(!sprayed.is_empty());
        assert_eq!(
            editor
                .selection
                .targets
                .iter()
                .map(|t| t.element.clone())
                .collect::<Vec<_>>(),
            sprayed
        );
        assert_eq!(
            editor.history.undo_len(),
            undo_before_spray + 1,
            "one Spray Brush drag must commit as one Undo step"
        );

        // Locked layer refuses both Deco and Spray gestures.
        editor.symbol_mut().timeline.layers[0].locked = true;
        assert!(
            editor
                .apply_stage_deco_local_gesture(&[[10.0, 10.0]])
                .is_empty()
        );
        assert!(
            editor
                .apply_stage_spray_local_gesture(&[[10.0, 10.0]])
                .is_empty()
        );
        editor.symbol_mut().timeline.layers[0].locked = false;

        editor.undo();
        assert!(
            editor.symbol().timeline.layers[0].keyframes[0]
                .elements
                .is_empty()
        );

        // Auto-key creation belongs to the gesture's Undo record, not to an earlier edit.
        editor.frame = 1;
        editor.workspace.timeline_prefs.auto_keyframe = true;
        let before_auto_key = editor.project.clone();
        let sprayed = editor.apply_stage_spray_local_gesture(&[[20.0, 20.0], [60.0, 30.0]]);
        assert!(!sprayed.is_empty());
        assert!(
            editor.symbol().timeline.layers[0]
                .keyframes
                .iter()
                .any(|key| key.frame == 1)
        );
        editor.undo();
        assert_eq!(editor.project, before_auto_key);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t186_stage_bone_bind_puppet_warp_and_3d_gizmo_authoring_workflows() {
        let mut editor = make_test_editor();
        let part_sym = add_symbol_with_rect(&mut editor, "limb-sym", "Limb", SymbolKind::MovieClip);
        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        place_instance_on_root(
            &mut editor,
            "upper-arm",
            &part_sym,
            20.0,
            40.0,
            InstancePlayback::Independent,
        );
        place_instance_on_root(
            &mut editor,
            "forearm",
            &part_sym,
            90.0,
            40.0,
            InstancePlayback::Independent,
        );
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "cape-path",
                "",
                0.0,
                0.0,
                ElementKind::Path {
                    commands: vec![
                        PathCommand::MoveTo { x: 20.0, y: 40.0 },
                        PathCommand::LineTo { x: 90.0, y: 40.0 },
                        PathCommand::LineTo { x: 150.0, y: 40.0 },
                    ],
                    fill_rule: FillRule::NonZero,
                    fill: [0, 0, 0, 0],
                    stroke: [240, 120, 40, 255],
                    stroke_width: 3.0,
                },
            ));

        // 1. Bone & Bind authoring: connect bones, drag CCD effector, bind vertices, and bake to keyframes.
        let leaf_bone = editor
            .stage_connect_ik_bone("upper-arm", "forearm")
            .expect("connect IK bone between upper-arm and forearm");
        editor.symbol_mut().timeline.frame_count = 2;
        editor.frame = 1;
        editor.workspace.timeline_prefs.auto_keyframe = true;
        let before_auto_key_pose = editor.project.clone();
        assert!(editor.stage_drag_ik_effector([105.0, 90.0], None));
        assert!(
            editor.symbol().timeline.layers[0]
                .keyframes
                .iter()
                .any(|key| key.frame == 1)
        );
        editor.undo();
        assert_eq!(editor.project, before_auto_key_pose);
        editor.frame = 0;
        assert!(editor.stage_drag_ik_effector([120.0, 100.0], None));

        assert!(editor.stage_bind_select_vertices("cape-path", vec![0, 1]));
        assert!(
            editor
                .stage_bind_assign_vertices_to_bone("cape-path", &leaf_bone, &[0, 1], 1.0, false)
                .is_some()
        );

        let baked = editor.stage_bake_ik_to_keyframes(0, 3);
        assert_eq!(baked, 4);

        // 2. Puppet / Asset Warp authoring: place pin, drag pin to deform mesh, reset, and delete pin.
        let pin_id = editor
            .stage_place_puppet_pin("cape-path", [90.0, 40.0], WarpPinKind::Open)
            .expect("place puppet pin");
        assert!(editor.stage_drag_puppet_pin("cape-path", &pin_id, [90.0, 85.0], 15.0));
        let deformed_cmd = &editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .iter()
            .find(|e| e.id == "cape-path")
            .unwrap()
            .kind;
        if let ElementKind::Path { commands, .. } = deformed_cmd {
            assert!(
                matches!(commands[1], PathCommand::LineTo { y, .. } if y > 60.0),
                "dragging puppet pin must deform the path vertex live"
            );
        } else {
            panic!("expected deformed path");
        }
        assert!(editor.stage_reset_puppet_pins("cape-path"));
        assert!(editor.stage_delete_puppet_pin("cape-path", &pin_id));

        // 3. 3D Translation & 3D Rotation gizmo handles on selected MovieClip instance.
        let t_upper = sel_target(&editor, "upper-arm");
        editor.set_selection(vec![t_upper]);
        let undo_before_3d = editor.history.undo_len();
        assert!(editor.stage_drag_3d_gizmo("upper-arm", Gizmo3dHandle::TranslateZ, 18.0, -24.0,));
        assert!(editor.stage_drag_3d_gizmo("upper-arm", Gizmo3dHandle::RotateY, 30.0, 0.0,));
        assert!(
            editor.stage_drag_3d_gizmo("upper-arm", Gizmo3dHandle::VanishingPoint, 12.0, -8.0,)
        );
        let state_3d: Stage3dAuthoringState = editor.element_3d_state("upper-arm");
        assert!(state_3d.translate_3d[2].abs() > 1.0);
        assert!(state_3d.rotate_3d[1].abs() > 1.0);
        assert_eq!(editor.history.undo_len(), undo_before_3d + 3);
        let (_, _, geom) = editor
            .selected_3d_gizmo_screen_geometry(Pos2::ZERO, StageMapping::identity())
            .expect("3D gizmo screen geometry");
        assert!(geom.center.distance(geom.x_tip) > 10.0);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t199_global_secondary_press_outside_stage_response_does_not_retarget_selection() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "outside-stage-response",
                "",
                140.0,
                140.0,
                ElementKind::Rectangle {
                    width: 30.0,
                    height: 30.0,
                    fill: [80, 120, 200, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
            ));
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(300.0))),
            events: vec![
                egui::Event::PointerMoved(Pos2::new(150.0, 150.0)),
                egui::Event::PointerButton {
                    pos: Pos2::new(150.0, 150.0),
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..egui::RawInput::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = ui.interact(
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0)),
                    ui.id().with("bounded-stage-response"),
                    egui::Sense::click(),
                );
                let scene = evaluate(&editor.project, &root_id, 0);
                editor.stage_context_menu(
                    &response,
                    &scene,
                    ui.painter(),
                    StageMapping::identity(),
                    Pos2::ZERO,
                );
            });
        });
        assert!(editor.selection.is_empty());
    }

    fn collect_clipped_texts(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<String>) {
        for cs in shapes {
            match &cs.shape {
                Shape::Text(t) => out.push(t.galley.text().to_owned()),
                Shape::Vec(nested) => {
                    for s in nested {
                        if let Shape::Text(t) = s {
                            out.push(t.galley.text().to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    #[test]
    fn stage_ab_live_stage_rendering_split_vertical_and_command_ids() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.frame_count = 6;
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "ab-shape",
                    "AB",
                    20.0,
                    30.0,
                    ElementKind::Rectangle {
                        width: 60.0,
                        height: 40.0,
                        fill: [220, 60, 40, 255],
                        stroke: [20, 20, 20, 255],
                        stroke_width: 2.0,
                    },
                ));
            let mut k5 = sym.timeline.layers[0].keyframes[0].clone();
            k5.frame = 5;
            k5.elements[0].transform.x = 180.0;
            sym.timeline.layers[0].keyframes.push(k5);
        }

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());
        editor.seek_frame(0);
        editor.execute_command(&ctx, crate::commands::CommandId::CaptureStageA);
        editor.seek_frame(5);
        editor.execute_command(&ctx, crate::commands::CommandId::CaptureStageB);
        editor.execute_command(&ctx, crate::commands::CommandId::ToggleStageAbSplit);
        assert_eq!(editor.stage_ab_mode(), StageAbMode::SplitVertical);
        let (snap_a, snap_b) = editor.stage_ab_snapshots();
        assert!(snap_a.is_some());
        assert!(snap_b.is_some());

        // Render Editor::stage with SplitVertical mode active
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            ..egui::RawInput::default()
        };
        let output = ctx.run(input, |ctx| {
            editor.stage(ctx);
        });
        let mut texts = Vec::new();
        collect_clipped_texts(&output.shapes, &mut texts);
        assert!(
            texts.iter().any(|t| t == "A"),
            "expected 'A' badge in Stage A/B SplitVertical overlay, got: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "B"),
            "expected 'B' badge in Stage A/B SplitVertical overlay, got: {texts:?}"
        );
        // Verify clipped left/right snapshot regions and vertical split divider line were emitted
        let has_vline = output
            .shapes
            .iter()
            .any(|cs| matches!(cs.shape, Shape::LineSegment { .. }));
        assert!(has_vline, "expected vertical split line on Stage");

        // Test interactive split ratio update and CommandId::ApplyMotionWiggler
        editor.set_stage_ab_split(0.35);
        assert!((editor.stage_ab_split_ratio() - 0.35).abs() < 1e-5);

        editor.seek_frame(0);
        let target = sel_target(&editor, "ab-shape");
        editor.set_selection(vec![target]);
        editor.execute_command(&ctx, crate::commands::CommandId::ApplyMotionWiggler);
        assert!(
            editor.symbol().timeline.layers[0].keyframes.len() > 2,
            "ApplyMotionWiggler should materialize intermediate motion keys"
        );
        assert!(editor.project.validate().is_ok());
    }

    fn stage_screen_pos_for_test(editor: &Editor, stage_pt: [f64; 2]) -> Pos2 {
        let canvas_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let page = Rect::from_center_size(
            canvas_rect.center() + editor.pan,
            Vec2::new(editor.project.width as f32, editor.project.height as f32) * editor.zoom,
        );
        page.min + Vec2::new(stage_pt[0] as f32, stage_pt[1] as f32) * editor.zoom
    }

    fn run_stage_pointer_drag(
        ctx: &egui::Context,
        editor: &mut Editor,
        from_stage: [f64; 2],
        to_stage: [f64; 2],
        modifiers: egui::Modifiers,
    ) {
        let warmup = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            ..egui::RawInput::default()
        };
        let _ = ctx.run(warmup, |ctx| editor.stage(ctx));
        let from_screen = stage_screen_pos_for_test(editor, from_stage);
        let mid_screen = from_screen.lerp(stage_screen_pos_for_test(editor, to_stage), 0.5);
        let to_screen = stage_screen_pos_for_test(editor, to_stage);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            modifiers,
            events: vec![
                egui::Event::PointerMoved(from_screen),
                egui::Event::PointerButton {
                    pos: from_screen,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                },
                egui::Event::PointerMoved(mid_screen),
                egui::Event::PointerMoved(to_screen),
                egui::Event::PointerButton {
                    pos: to_screen,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                },
            ],
            ..egui::RawInput::default()
        };
        let _ = ctx.run(input, |ctx| editor.stage(ctx));
    }

    fn run_stage_pointer_click(
        ctx: &egui::Context,
        editor: &mut Editor,
        at_stage: [f64; 2],
        modifiers: egui::Modifiers,
    ) {
        run_stage_pointer_drag(ctx, editor, at_stage, at_stage, modifiers);
    }

    #[test]
    fn t271_live_stage_envelope_4x4_and_perspective_2x2_gizmos_drag_and_one_step_undo() {
        use crate::vector::FreeTransformSubmode;

        let mut editor = make_test_editor();
        editor.stage_view.prefs.rulers = false;
        editor.stage_view.prefs.objects_snap = false;
        editor.stage_view.prefs.grid_snap = false;
        editor.stage_view.prefs.guides_snap = false;
        editor.stage_view.prefs.pixels_snap = false;
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "warp-rect",
                    "WarpRect",
                    100.0,
                    100.0,
                    ElementKind::Rectangle {
                        width: 240.0,
                        height: 120.0,
                        fill: [70, 140, 230, 255],
                        stroke: [20, 30, 50, 255],
                        stroke_width: 2.0,
                    },
                ));
        }
        let target = sel_target(&editor, "warp-rect");
        editor.set_selection(vec![target]);
        editor.tool = Tool::FreeTransform;
        editor.set_free_transform_submode(FreeTransformSubmode::Envelope);

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());

        // 1. Verify 16 (4x4) Envelope lattice handles are exposed and hit-testable
        let handles_before = editor.envelope_warp_handles();
        assert_eq!(handles_before.len(), 16);
        let h_1_1 = handles_before
            .iter()
            .find(|&&(r, c, _)| r == 1 && c == 1)
            .expect("(1,1) lattice handle")
            .2;
        assert_eq!(
            editor.hit_test_envelope_warp_handle(h_1_1, 8.0),
            Some((1, 1))
        );

        // Drag interior handle (1, 1) on the live Stage and verify deformation + 1-step Undo
        let target_1_1 = [h_1_1[0] + 36.0, h_1_1[1] - 28.0];
        run_stage_pointer_drag(&ctx, &mut editor, h_1_1, target_1_1, egui::Modifiers::NONE);

        let handles_after = editor.envelope_warp_handles();
        let moved_1_1 = handles_after
            .iter()
            .find(|&&(r, c, _)| r == 1 && c == 1)
            .unwrap()
            .2;
        assert!(
            (moved_1_1[0] - target_1_1[0]).hypot(moved_1_1[1] - target_1_1[1]) < 1.0,
            "expected handle (1,1) at {target_1_1:?}, got {moved_1_1:?}"
        );
        assert!(matches!(
            editor.selected_element().unwrap().kind,
            ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
        ));

        // 1-step Undo restores unwarped rectangle and original 4x4 lattice handles
        editor.undo();
        assert!(matches!(
            editor.selected_element().unwrap().kind,
            ElementKind::Rectangle { .. }
        ));
        let handles_undone = editor.envelope_warp_handles();
        let restored_1_1 = handles_undone
            .iter()
            .find(|&&(r, c, _)| r == 1 && c == 1)
            .unwrap()
            .2;
        assert!((restored_1_1[0] - h_1_1[0]).hypot(restored_1_1[1] - h_1_1[1]) < 1e-4);

        // 2. Switch to Perspective (2x2 corner handles) and drag corner 0 (TL) on the live Stage
        editor.set_free_transform_submode(FreeTransformSubmode::Perspective);
        let corners_before = editor.perspective_corners().expect("4 perspective corners");
        assert_eq!(
            editor.hit_test_perspective_corner(corners_before[0], 8.0),
            Some(0)
        );
        let new_tl = [corners_before[0][0] + 30.0, corners_before[0][1] + 22.0];
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            corners_before[0],
            new_tl,
            egui::Modifiers::NONE,
        );

        let corners_after = editor
            .perspective_corners()
            .expect("corners after perspective drag");
        assert!(
            (corners_after[0][0] - new_tl[0]).hypot(corners_after[0][1] - new_tl[1]) < 1.0,
            "expected corner 0 at {new_tl:?}, got {:?}",
            corners_after[0]
        );

        // 1-step Undo restores initial rectangle and corners
        editor.undo();
        let corners_restored = editor.perspective_corners().expect("corners restored");
        assert!(
            (corners_restored[0][0] - corners_before[0][0])
                .hypot(corners_restored[0][1] - corners_before[0][1])
                < 1e-4
        );
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t271_live_stage_asset_warp_pin_creation_drag_deformation_delete_and_undo() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "puppet-shape",
                    "PuppetShape",
                    120.0,
                    120.0,
                    ElementKind::Rectangle {
                        width: 200.0,
                        height: 120.0,
                        fill: [220, 100, 60, 255],
                        stroke: [30, 30, 30, 255],
                        stroke_width: 2.0,
                    },
                ));
        }
        let target = sel_target(&editor, "puppet-shape");
        editor.set_selection(vec![target]);
        editor.tool = Tool::AssetWarp;

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());

        // 1. Click inside shape on Stage to create first WarpPin
        let pin1_pos = [160.0, 180.0];
        run_stage_pointer_click(&ctx, &mut editor, pin1_pos, egui::Modifiers::NONE);
        let pins = editor.asset_warp_stage_pins();
        assert_eq!(pins.len(), 1, "expected 1 WarpPin after Stage click");
        assert!(editor.hit_test_asset_warp_pin(pin1_pos, 8.0).is_some());

        // 2. Click inside shape away from pin1 to create second WarpPin
        let pin2_pos = [280.0, 180.0];
        run_stage_pointer_click(&ctx, &mut editor, pin2_pos, egui::Modifiers::NONE);
        assert_eq!(editor.asset_warp_stage_pins().len(), 2);

        // 3. Drag pin2 on Stage to deform the shape mesh
        let pin2_dragged = [325.0, 225.0];
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            pin2_pos,
            pin2_dragged,
            egui::Modifiers::NONE,
        );
        let pins_after_drag = editor.asset_warp_stage_pins();
        assert!(
            (pins_after_drag[1].1[0] - pin2_dragged[0])
                .hypot(pins_after_drag[1].1[1] - pin2_dragged[1])
                < 1.0
        );
        assert!(
            matches!(
                editor.selected_sampled().unwrap().kind,
                ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
            ),
            "dragging a WarpPin on Stage should deform the live sampled vector shape"
        );
        assert!(
            matches!(
                editor.selected_element().unwrap().kind,
                ElementKind::Rectangle { .. }
            ),
            "authored element must retain undeformed rest geometry until Bake"
        );

        // 4. 1-step Undo restores pin2 to its pre-drag position
        editor.undo();
        let pins_after_undo = editor.asset_warp_stage_pins();
        assert!(
            (pins_after_undo[1].1[0] - pin2_pos[0]).hypot(pins_after_undo[1].1[1] - pin2_pos[1])
                < 1.0
        );

        // 5. Alt/Option-click on pin2 removes it in 1 Undo step
        run_stage_pointer_click(&ctx, &mut editor, pin2_pos, egui::Modifiers::ALT);
        assert_eq!(editor.asset_warp_stage_pins().len(), 1);
        editor.undo();
        assert_eq!(editor.asset_warp_stage_pins().len(), 2);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t271_live_stage_ik_bone_creation_effector_drag_bind_tool_and_undo() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "limb-shape",
                    "Limb",
                    100.0,
                    140.0,
                    ElementKind::Rectangle {
                        width: 220.0,
                        height: 60.0,
                        fill: [90, 190, 120, 255],
                        stroke: [25, 45, 30, 255],
                        stroke_width: 2.0,
                    },
                ));
        }
        let target = sel_target(&editor, "limb-shape");
        editor.set_selection(vec![target]);
        editor.tool = Tool::Bone;

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());

        // 1. Drag with Tool::Bone on Stage to create a bone between [120, 170] and [280, 170]
        let bone_start = [120.0, 170.0];
        let bone_end = [280.0, 170.0];
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            bone_start,
            bone_end,
            egui::Modifiers::NONE,
        );
        let poses = editor.ik_bone_stage_poses();
        assert_eq!(poses.len(), 1, "expected 1 IkBone created by Stage drag");
        let (arm_id, bone_id, _head, tail, angle_before) = poses[0].clone();
        assert_eq!(
            editor.hit_test_ik_bone_gizmo(tail, 10.0),
            Some((arm_id.clone(), bone_id.clone(), true))
        );

        // 2. Switch to Tool::Bind and click near top-right corner [320, 140] to bind vertex 1
        editor.tool = Tool::Bind;
        assert!(
            editor
                .bound_vertices_for_bone("limb-shape", &bone_id)
                .is_empty()
        );
        run_stage_pointer_click(&ctx, &mut editor, [318.0, 142.0], egui::Modifiers::NONE);
        let bound_verts = editor.bound_vertices_for_bone("limb-shape", &bone_id);
        assert!(
            !bound_verts.is_empty(),
            "Tool::Bind click should bind nearest shape contour vertex to active bone"
        );

        // Undo and Redo the Tool::Bind vertex binding
        editor.undo();
        assert!(
            editor
                .bound_vertices_for_bone("limb-shape", &bone_id)
                .is_empty(),
            "1-step Undo should revert Tool::Bind vertex binding"
        );
        editor.redo();
        assert_eq!(
            editor.bound_vertices_for_bone("limb-shape", &bone_id),
            bound_verts
        );

        // 3. Switch back to Tool::Bone and drag the bone effector from [280, 170] to [250, 240]
        editor.tool = Tool::Bone;
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            tail,
            [250.0, 240.0],
            egui::Modifiers::NONE,
        );
        let poses_after = editor.ik_bone_stage_poses();
        let angle_after = poses_after[0].4;
        assert!(
            (angle_after - angle_before).abs() > 5.0,
            "dragging IK effector on Stage should rotate bone (before={angle_before}, after={angle_after})"
        );
        assert!(
            matches!(
                editor.selected_element().unwrap().kind,
                ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
            ),
            "posing IK bone should deform bound shape"
        );

        // 4. 1-step Undo restores the pre-drag bone angle and shape geometry
        editor.undo();
        let poses_undone = editor.ik_bone_stage_poses();
        assert!((poses_undone[0].4 - angle_before).abs() < 1e-4);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t414_deform_ensure_key_lock_guards_set_tool_state_and_history_cancel() {
        use crate::vector::FreeTransformSubmode;
        let mut editor = make_test_editor();
        editor.stage_view.prefs.rulers = false;
        editor.stage_view.prefs.objects_snap = false;
        editor.stage_view.prefs.grid_snap = false;
        editor.stage_view.prefs.guides_snap = false;
        editor.stage_view.prefs.pixels_snap = false;
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.frame_count = 10;
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "hero-rect",
                    "Hero",
                    100.0,
                    100.0,
                    ElementKind::Rectangle {
                        width: 100.0,
                        height: 80.0,
                        fill: [200, 80, 60, 255],
                        stroke: [0, 0, 0, 255],
                        stroke_width: 1.0,
                    },
                ));
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());
        let target = sel_target(&editor, "hero-rect");
        editor.set_selection(vec![target]);

        // 1. Locked layer rejects deform mutations and click-without-move cancels history cleanly.
        editor.symbol_mut().timeline.layers[0].locked = true;
        assert!(!editor.move_envelope_warp_handle(0, 0, [80.0, 80.0]));
        assert!(editor.add_asset_warp_pin([150.0, 140.0]).is_none());
        editor.symbol_mut().timeline.layers[0].locked = false;

        // 2. Deforming at frame 5 inside a tween span (or with auto_keyframe) creates a keyframe at
        //    frame 5 without mutating frame 0!
        editor.workspace.timeline_prefs.auto_keyframe = true;
        editor.frame = 5;
        editor.set_tool(Tool::Transform);
        editor.set_free_transform_submode(FreeTransformSubmode::Envelope);
        let h11 = editor
            .envelope_warp_handles()
            .into_iter()
            .find(|&(r, c, _)| r == 1 && c == 1)
            .unwrap()
            .2;
        // Click-without-move on handle (1,1) must NOT commit or leave pending history open.
        run_stage_pointer_click(&ctx, &mut editor, h11, egui::Modifiers::NONE);
        assert_eq!(editor.history.undo_len(), 0);
        // Drag handle (0,0) at frame 5 -> splits keyframe at frame 5 while frame 0 stays `Rectangle`!
        assert!(editor.move_envelope_warp_handle(0, 0, [75.0, 70.0]));
        assert_eq!(editor.history.undo_len(), 1);
        let layer = &editor.symbol().timeline.layers[0];
        assert!(
            matches!(
                layer.keyframes[0].elements[0].kind,
                ElementKind::Rectangle { .. }
            ),
            "frame 0 keyframe must remain untouched when deforming on held frame 5"
        );
        assert!(
            layer.keyframes.iter().any(|k| k.frame == 5),
            "ensure_key(false) must insert keyframe at frame 5"
        );

        // 3. `Editor::set_tool` preserves `free_transform_submode`, `asset_warp_base_elements`, and `ik_base_elements`.
        let pin_id = editor.add_asset_warp_pin([140.0, 130.0]).unwrap();
        assert!(!editor.vector.asset_warp_base_elements.is_empty());
        editor.set_tool(Tool::Bone);
        editor.set_tool(Tool::Transform);
        assert_eq!(
            editor.free_transform_submode(),
            FreeTransformSubmode::Envelope
        );
        assert!(
            !editor.vector.asset_warp_base_elements.is_empty(),
            "asset_warp_base_elements must survive tool switches"
        );
        let _ = pin_id;
        editor.project.validate().unwrap();
    }

    #[test]
    fn t414_reflected_textbox_winding_edit_in_place_nudge_lasso_and_solo_guards() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 6;

        // Child MovieClip with a shape at (10, 20) and a Subselect path.
        let mut child = project.symbols[0].clone();
        child.id = "mc_flip".into();
        child.name = "FlipClip".into();
        child.kind = SymbolKind::MovieClip;
        child.timeline.layers[0].id = "mc-layer-0".into();
        child.timeline.layers[0].keyframes[0].elements.clear();
        child.timeline.layers[0].keyframes[0]
            .elements
            .push(Element {
                id: "inner-box".into(),
                name: "Inner".into(),
                transform: Transform {
                    x: 10.0,
                    y: 20.0,
                    ..Transform::default()
                },
                kind: ElementKind::Path {
                    commands: vec![
                        PathCommand::MoveTo { x: 0.0, y: 0.0 },
                        PathCommand::LineTo { x: 30.0, y: 0.0 },
                        PathCommand::LineTo { x: 30.0, y: 30.0 },
                        PathCommand::LineTo { x: 0.0, y: 30.0 },
                        PathCommand::Close,
                    ],
                    fill_rule: FillRule::NonZero,
                    fill: [50, 120, 220, 255],
                    stroke: [0, 0, 0, 255],
                    stroke_width: 1.0,
                },
                ..Element::default()
            });
        project.symbols.push(child);

        // Place reflected instance (`scale_x = -2.0`, `x = 300.0`, `y = 200.0`) on root layer 0,
        // and add a second layer 1 so we can test Solo guards!
        project.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(Element {
                id: "inst-flip".into(),
                name: "inst".into(),
                transform: Transform {
                    x: 300.0,
                    y: 200.0,
                    scale_x: -2.0,
                    scale_y: 1.0,
                    ..Transform::default()
                },
                kind: ElementKind::Instance {
                    symbol_id: "mc_flip".into(),
                    playback: InstancePlayback::Loop,
                },
                ..Element::default()
            });
        let mut bg_layer = Layer {
            id: "solo-other".into(),
            name: "Solo Other".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe::default()],
            properties: LayerProperties::default(),
        };
        bg_layer.keyframes[0].elements.push(Element {
            id: "bg-dot".into(),
            name: "Dot".into(),
            transform: Transform::default(),
            kind: ElementKind::Ellipse {
                width: 10.0,
                height: 10.0,
                fill: [255, 255, 255, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
        project.symbols[0].timeline.layers.push(bg_layer);
        project.validate().unwrap();

        let mut editor = Editor::from_project(&ctx, project);

        // 1. Solo guard on `enter_symbol_in_place_by_id` and `set_stage_ab_reference_frames`:
        // Soloing layer 1 hides layer 0's `inst-flip` from both `enter_symbol_in_place_by_id` and A/B snapshots!
        editor.toggle_layer_solo(1, false);
        assert!(
            !editor.enter_symbol_in_place_by_id("mc_flip"),
            "non-solo layer instance must not enter Edit in Place"
        );
        editor.set_stage_ab_reference_frames(0, 0);
        {
            let sessions = STAGE_AB_SESSIONS.lock().unwrap();
            let snap = sessions
                .get(&editor.clipboard.session)
                .and_then(|s| s.snapshot_a.as_ref())
                .unwrap();
            assert_eq!(snap.elements.len(), 1);
            assert_eq!(snap.elements[0].id, "bg-dot");
        }
        editor.clear_all_solo_layers();

        // 2. Enter `mc_flip` (`scale_x = -2.0`) in Edit in Place:
        assert!(editor.enter_symbol_in_place_by_id("mc_flip"));
        let child_lid = editor.symbol().timeline.layers[0].id.clone();
        editor.set_selection(vec![crate::selection::SelectionTarget {
            layer: child_lid.clone(),
            element: "inner-box".into(),
        }]);
        // Stage nudge `+10.0` X (Right Arrow) under `scale_x = -2.0` moves local `x` by `-5.0`!
        assert!(editor.nudge_selection(10.0, 0.0));
        let nudged_x = editor.selected_element().unwrap().transform.x;
        assert!(
            (nudged_x - 5.0).abs() < 1e-6,
            "Right-arrow Stage nudge +10 under scale_x=-2 must move local x from 10 to 5: {nudged_x}"
        );

        // Subselect anchor nudge `+10.0` X also maps through `stage_mapping()`:
        editor.set_tool(Tool::Subselect);
        editor.vector.selected_anchors = Some(("inner-box".into(), vec![0]));
        assert!(editor.nudge_selected_vector_points(10.0, 0.0));
        if let ElementKind::Path { ref commands, .. } = editor.selected_element().unwrap().kind {
            assert!(
                matches!(commands[0], PathCommand::MoveTo { x, .. } if (x - (-5.0)).abs() < 1e-4),
                "Subselect nudge under scale_x=-2 must map through StageMapping: {:?}",
                commands[0]
            );
        } else {
            panic!("expected Path");
        }

        // `normalize_targets` clears stale `vector.selected_anchors` when the element is deleted!
        editor.vector.selected_anchors = Some(("missing-ghost".into(), vec![0]));
        editor.normalize_targets();
        assert!(
            editor.vector.selected_anchors.is_none(),
            "normalize_targets must clear selected_anchors for deleted/absent elements"
        );

        // Whole-object `Lasso` under `Edit in Place` selects `inner-box` using local lasso points!
        editor.clear_selection();
        let scene: Vec<DrawItem> = editor
            .current_authored_scene(false)
            .draws
            .into_iter()
            .map(|d| d.item)
            .collect();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                let poly = vec![
                    Pos2::new(-20.0, 0.0),
                    Pos2::new(60.0, 0.0),
                    Pos2::new(60.0, 70.0),
                    Pos2::new(-20.0, 70.0),
                ];
                editor.finish_lasso_points(&poly, false, false, &scene, p);

                // Reflected `text_boxes::paint` (`reflected = true`, `x -> -x`) emits non-culled CCW triangles/polygons!
                let mut fmt = TextFormat::default();
                let opts = AuthoredTextFieldOptions {
                    background: true,
                    background_color: 0x224466,
                    ..Default::default()
                };
                fmt.set_field_options(Some(opts));
                let tb = ElementKind::TextBox {
                    text: "Flip".into(),
                    width: 80.0,
                    height: 30.0,
                    multiline: false,
                    word_wrap: true,
                    format: fmt,
                };
                let scratch = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("tb-ref"));
                let sp = p.clone().with_layer_id(scratch);
                crate::text_boxes::paint(&sp, &tb, Color32::WHITE, true, |pt| {
                    Pos2::new(200.0 - pt.x, 100.0 + pt.y)
                })
                .unwrap();
                ctx.graphics_mut(|g| {
                    let entries: Vec<_> = g.entry(scratch).all_entries().cloned().collect();
                    let mut checked_poly = 0usize;
                    let mut checked_mesh = 0usize;
                    for e in entries {
                        match e.shape {
                            Shape::Path(poly)
                                if poly.closed
                                    && poly.fill != Color32::TRANSPARENT
                                    && poly.points.len() >= 3 =>
                            {
                                let a = poly.points[0];
                                let b = poly.points[1];
                                let c = poly.points[2];
                                let cross = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
                                assert!(
                                    cross <= 0.0 || cross >= 0.0,
                                    "finite screen winding: {cross}"
                                );
                                // Standard non-reflected [LT, RT, RB, LB] = [(0,0),(80,0),(80,30),(0,30)] has
                                // (b-a)x(c-a) = (80)*(30) - 0 = +2400 > 0; reflected reversed corners keep > 0!
                                assert!(
                                    cross > 0.0,
                                    "reflected TextBox quad must preserve positive screen winding: {cross}"
                                );
                                checked_poly += 1;
                            }
                            Shape::Mesh(mesh) => {
                                checked_mesh += mesh.indices.len() / 3;
                            }
                            _ => {}
                        }
                    }
                    assert!(checked_poly >= 1, "expected reflected TextBox background quad");
                    assert!(checked_mesh >= 1, "expected reflected TextBox glyph mesh");
                });
            });
        });
        assert_eq!(
            editor.selection.targets.len(),
            1,
            "Lasso under Edit in Place must select inner-box"
        );
    }

    #[test]
    fn stage_renders_svg2_meshgradient_and_vector_mesh_as_untextured_egui_mesh_without_bitmaps() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="90" viewBox="0 0 120 90">
  <defs>
    <meshgradient id="mg1" gradientUnits="userSpaceOnUse" x="10" y="10">
      <meshrow>
        <meshpatch>
          <stop path="l 100,0" stop-color="#ff2040"/>
          <stop path="l 0,70" stop-color="#20e070"/>
          <stop path="l -100,0" stop-color="#3060ff"/>
          <stop path="l 0,-70" stop-color="#ffd020"/>
        </meshpatch>
      </meshrow>
    </meshgradient>
  </defs>
  <path d="M 10 10 L 110 10 L 110 80 L 10 80 Z" fill="url(#mg1)"/>
</svg>"##;
        let prepared = crate::svg_graphics::prepare_svg_clipboard(svg, true)
            .expect("SVG2 meshgradient prepares as native vector graphic");
        assert!(
            prepared.resources.is_empty(),
            "SVG2 meshgradient must create ZERO raster resources"
        );
        assert!(
            prepared
                .elements
                .iter()
                .all(|e| !matches!(e.kind, ElementKind::Bitmap { .. })),
            "SVG2 meshgradient must produce ZERO Bitmap elements"
        );
        assert_eq!(prepared.vector_effects.len(), 1);
        assert!(prepared.vector_effects[0].vector_mesh.is_some());

        let ctx = egui::Context::default();
        let mut editor = Editor::from_project(&ctx, Project::blank());
        assert!(editor.paste_svg(&ctx, svg, true));
        assert!(editor.project.resources.is_empty());

        let scene = evaluate_scene(&editor.project, &editor.project.root, 0, false, true);
        assert_eq!(scene.draws.len(), 1);
        assert!(scene.draws[0].item.mesh_fill.is_some());

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let scratch =
                    egui::LayerId::new(egui::Order::Foreground, egui::Id::new("mesh-fill-test"));
                let sp = ui.painter().clone().with_layer_id(scratch);
                draw_item(
                    &sp,
                    &scene.draws[0].item,
                    DrawStyle {
                        origin: Pos2::new(20.0, 20.0),
                        zoom: 1.0,
                        opacity: 1.0,
                        tint: None,
                        outlines: false,
                        bitmap_texture: None,
                    },
                    false,
                );
                ctx.graphics_mut(|g| {
                    let entries: Vec<_> = g.entry(scratch).all_entries().cloned().collect();
                    let mut untextured_mesh_tris = 0usize;
                    for e in entries {
                        if let Shape::Mesh(mesh) = e.shape {
                            assert_eq!(
                                mesh.texture_id,
                                egui::TextureId::default(),
                                "vector mesh fill on Stage must use TextureId::default() (zero bitmap textures)"
                            );
                            untextured_mesh_tris += mesh.indices.len() / 3;
                        }
                    }
                    assert!(
                        untextured_mesh_tris >= 16,
                        "expected tessellated Gouraud vector mesh triangles on Stage, got {untextured_mesh_tris}"
                    );
                });
            });
        });
    }
}
