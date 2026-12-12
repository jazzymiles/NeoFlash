#[path = "stage_alpha_masks.rs"]
mod alpha_masks;
#[path = "panels/appearance.rs"]
pub(crate) mod appearance;
#[path = "stage_deco_spray.rs"]
pub(crate) mod deco_spray;
pub(crate) use neoflash_core::ik;
#[path = "panels/properties_movie_clip.rs"]
pub(crate) mod properties_movie_clip;
#[path = "panels/properties_tool.rs"]
pub(crate) mod properties_tool;

use crate::app::{Editor, Tool};
mod camera_ik_ab;
mod overlays;
#[cfg(test)]
mod tests;

#[cfg(test)]
use camera_ik_ab::STAGE_AB_SESSIONS;
pub use camera_ik_ab::StageAbComparisonMode;
#[cfg(test)]
pub use camera_ik_ab::StageAbMode;
#[cfg(test)]
pub(crate) use overlays::onion_ghost_opacity;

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

/// A frozen parent, onion frame or thumbnail has its own video clock.
/// Only the active Stage follows live commands and retained playback state.
#[derive(Clone, Copy)]
enum StageSceneSource<'a> {
    Active,
    Frozen {
        symbol: &'a str,
        frame: u32,
        clips: &'a std::collections::HashMap<Vec<Id>, u32>,
    },
    Library,
}

impl StageSceneSource<'_> {
    fn video_placement(self, editor: &Editor, item: &DrawItem) -> Option<ResolvedVideoPlacement> {
        match self {
            Self::Active => editor.resolve_stage_video_placement(item),
            Self::Frozen {
                symbol,
                frame,
                clips,
            } => timeline_video::resolve_stage_video_placement(
                &editor.project,
                symbol,
                frame,
                clips,
                item,
            ),
            Self::Library => None,
        }
    }

    fn texture(
        self,
        editor: &mut Editor,
        ctx: &egui::Context,
        item: &DrawItem,
    ) -> (Option<egui::TextureId>, Option<ResolvedVideoPlacement>) {
        if let Some(placement) = self.video_placement(editor, item) {
            let base_dir = editor
                .tracked_disk_path()
                .and_then(std::path::Path::parent)
                .map(std::path::Path::to_path_buf);
            let texture = editor.video_textures.texture_for_placement(
                ctx,
                &editor.project,
                base_dir.as_deref(),
                &placement,
                item.color_transform,
            );
            return (texture, Some(placement));
        }
        let project = if matches!(self, Self::Library) {
            match editor.library_panel.source {
                crate::panels::library::LibrarySource::Session(index)
                    if index != editor.active_session =>
                {
                    editor
                        .sessions
                        .get(index)
                        .and_then(Option::as_ref)
                        .map_or(&editor.project, |s| &s.project)
                }
                crate::panels::library::LibrarySource::External => editor
                    .library_panel
                    .external_library
                    .as_ref()
                    .map_or(&editor.project, |(_, p)| p),
                _ => &editor.project,
            }
        } else {
            &editor.project
        };
        (
            editor
                .bitmap_textures
                .texture_transformed(ctx, project, item),
            None,
        )
    }
}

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
    // A placed, stopped mx.video component displays its first frame. The
    // helper viewport and icon on the second frame remain directly editable
    // when the user enters the component's own timeline.
    fn nested_flv_components<'a>(
        project: &'a Project,
        root: &'a str,
    ) -> impl Iterator<Item = &'a Symbol> {
        project.symbols.iter().filter(move |s| {
            s.id != root && neoflash_export::is_stopped_flv_playback_shell(project, s)
        })
    }

    pub(crate) fn stage_symbol_overrides(&self) -> std::collections::HashMap<Id, Symbol> {
        let mut overrides = self.solo_symbol_overrides();
        overrides.extend(Self::flv_symbol_overrides(&self.project, self.symbol_id()));
        overrides
    }

    pub(crate) fn flv_symbol_overrides<'a>(
        project: &'a Project,
        root: &'a str,
    ) -> impl Iterator<Item = (Id, Symbol)> + 'a {
        Self::nested_flv_components(project, root).map(|shell| {
            let mut first = shell.clone();
            first.timeline.frame_count = 1;
            (first.id.clone(), first)
        })
    }

    // The simple-button and frozen-parent evaluators take a project view.
    // Avoid materialising a copy for documents without a component override.
    pub(crate) fn stage_context_project(&self, root: &str) -> std::borrow::Cow<'_, Project> {
        let mut view = self.project_for_symbol_stage_eval(root);
        for shell in Self::nested_flv_components(&self.project, root) {
            if let Some(symbol) = view.to_mut().symbol_mut(&shell.id) {
                symbol.timeline.frame_count = 1;
            }
        }
        view
    }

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
                let fit_size = self.stage_fit_size(rect.size());
                let stage_resized = self
                    .stage_view
                    .last_stage_size
                    .is_none_or(|prev| (prev - fit_size).length_sq() > 0.25);
                if self.zoom == 0. || (self.stage_view.auto_fit && stage_resized) {
                    let fit = (fit_size.x / size.x)
                        .min(fit_size.y / size.y)
                        .clamp(MIN_STAGE_ZOOM, 2.);
                    self.zoom = fit;
                    self.pan = Vec2::ZERO;
                    self.stage_view.auto_fit = true;
                    self.stage_view.fitted_zoom = Some(fit);
                    self.stage_view.last_stage_size = Some(fit_size);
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
                    let overrides = self.stage_symbol_overrides();
                    let masking = self.show_layer_masking(ctx);
                    let raw_ghosts: Vec<(u32, AuthoredScene)> = frames
                        .into_iter()
                        .filter(|&frame| frame != self.frame)
                        .map(|frame| {
                            let mut scene =
                                evaluate_scene_with_symbol_overrides(&self.project, &overrides, &id, frame, true, masking);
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
                        self.paint_authored_scene_opts(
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
                            true,
                            StageSceneSource::Frozen {symbol:&id, frame, clips:&Default::default()},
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
