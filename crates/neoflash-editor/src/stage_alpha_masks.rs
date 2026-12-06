//! Native soft masks composite existing painter meshes, then apply shared core coverage.
//! This path changes artwork rendering only; the NF2 stage chrome is untouched.
use super::{DrawStyle, draw_item};
use crate::{app::Editor, stage_clipping::capture};
use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, TextureHandle, TextureId, TextureOptions,
};
use egui::epaint::{ClippedPrimitive, Mesh, Primitive};
use neoflash_core::{AuthoredScene, BlendMode, MaskCoverage, path_commands_fingerprint};
use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    sync::Arc,
};

const MAX_PIXELS: usize = 4_194_304;
const MAX_WORK: usize = 128_000_000;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
#[derive(Clone)]
struct Cached {
    key: u64,
    handle: TextureHandle,
    rect: Rect,
    bytes: usize,
    // Retaining resource identities prevents pointer reuse after Replace/Undo.
    _sources: Vec<neoflash_core::ResourcePayload>,
    #[cfg(test)]
    image: ColorImage,
}
#[derive(Clone, Default)]
struct Cache(Vec<Cached>);

#[derive(Clone, Default)]
struct FrameRetainedHandles {
    pass_nr: u64,
    handles: Vec<TextureHandle>,
}
struct Captured {
    primitives: Vec<ClippedPrimitive>,
    clip_ids: Vec<String>,
    group: Option<String>,
    blend_mode: BlendMode,
    bounds: Rect,
}
#[derive(Clone)]
struct Surface {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}
impl Surface {
    fn new(rect: Rect, scale: f32) -> Result<Self, String> {
        let left = (rect.left() * scale).floor() as i32;
        let top = (rect.top() * scale).floor() as i32;
        let width = ((rect.right() * scale).ceil() as i32 - left).max(0) as usize;
        let height = ((rect.bottom() * scale).ceil() as i32 - top).max(0) as usize;
        if width.saturating_mul(height) > MAX_PIXELS {
            return Err("Native mask raster exceeds four million pixels".into());
        }
        Ok(Self {
            left,
            top,
            width,
            height,
            pixels: vec![Color32::TRANSPARENT; width * height],
        })
    }
    fn composite(&mut self, source: &Self) {
        for y in 0..source.height {
            for x in 0..source.width {
                let dx = source.left + x as i32 - self.left;
                let dy = source.top + y as i32 - self.top;
                if dx >= 0 && dy >= 0 && dx < self.width as i32 && dy < self.height as i32 {
                    let target = &mut self.pixels[dy as usize * self.width + dx as usize];
                    *target = over(source.pixels[y * source.width + x], *target);
                }
            }
        }
    }
    fn composite_blended(
        &mut self,
        source: &Self,
        mode: BlendMode,
        backdrop: Option<(Color32, [i32; 4])>,
    ) {
        match mode {
            BlendMode::Normal | BlendMode::Layer => self.composite(source),
            BlendMode::Alpha => {
                for dy in 0..self.height {
                    for dx in 0..self.width {
                        let sx = self.left + dx as i32 - source.left;
                        let sy = self.top + dy as i32 - source.top;
                        let sa = if sx >= 0
                            && sy >= 0
                            && sx < source.width as i32
                            && sy < source.height as i32
                        {
                            u32::from(source.pixels[sy as usize * source.width + sx as usize].a())
                        } else {
                            0
                        };
                        let target = &mut self.pixels[dy * self.width + dx];
                        let t = target.to_array();
                        let c = std::array::from_fn::<_, 4, _>(|i| {
                            ((u32::from(t[i]) * sa + 127) / 255) as u8
                        });
                        *target = Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3]);
                    }
                }
            }
            BlendMode::Erase => {
                for y in 0..source.height {
                    for x in 0..source.width {
                        let sa = u32::from(source.pixels[y * source.width + x].a());
                        if sa == 0 {
                            continue;
                        }
                        let dx = source.left + x as i32 - self.left;
                        let dy = source.top + y as i32 - self.top;
                        if dx >= 0 && dy >= 0 && dx < self.width as i32 && dy < self.height as i32 {
                            let inv = 255 - sa;
                            let target = &mut self.pixels[dy as usize * self.width + dx as usize];
                            let t = target.to_array();
                            let c = std::array::from_fn::<_, 4, _>(|i| {
                                ((u32::from(t[i]) * inv + 127) / 255) as u8
                            });
                            *target = Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3]);
                        }
                    }
                }
            }
            _ => {
                for y in 0..source.height {
                    for x in 0..source.width {
                        let sp = source.pixels[y * source.width + x];
                        if sp.a() == 0 {
                            continue;
                        }
                        let gx = source.left + x as i32;
                        let gy = source.top + y as i32;
                        let dx = gx - self.left;
                        let dy = gy - self.top;
                        if dx >= 0 && dy >= 0 && dx < self.width as i32 && dy < self.height as i32 {
                            let bg = backdrop.and_then(|(color, [x0, y0, x1, y1])| {
                                (gx >= x0 && gy >= y0 && gx < x1 && gy < y1).then_some(color)
                            });
                            let target = &mut self.pixels[dy as usize * self.width + dx as usize];
                            *target = blend_color32(sp, *target, mode, bg);
                        }
                    }
                }
            }
        }
    }
    fn mask(
        &mut self,
        coverage: &MaskCoverage,
        ids: &[String],
        origin: Pos2,
        zoom: f32,
        scale: f32,
    ) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        let start = [
            (self.left as f64 / f64::from(scale) - f64::from(origin.x)) / f64::from(zoom),
            (self.top as f64 / f64::from(scale) - f64::from(origin.y)) / f64::from(zoom),
        ];
        let alpha = coverage.raster(
            ids,
            start,
            [1. / f64::from(scale * zoom); 2],
            self.width,
            self.height,
        )?;
        for (pixel, alpha) in self.pixels.iter_mut().zip(alpha) {
            *pixel = pixel.gamma_multiply(f32::from(alpha) / 255.);
        }
        Ok(())
    }
}

pub(super) fn paint(
    editor: &mut Editor,
    painter: &egui::Painter,
    scene: &AuthoredScene,
    style: DrawStyle,
    use_library_source: bool,
) -> Result<(), String> {
    let mut draws = Vec::with_capacity(scene.draws.len());
    let mut images = HashMap::new();
    for draw in &scene.draws {
        let texture = if !use_library_source
            && matches!(draw.item.kind, neoflash_core::ElementKind::Video { .. })
        {
            let base_dir = editor
                .tracked_disk_path()
                .and_then(std::path::Path::parent)
                .map(std::path::Path::to_path_buf);
            editor
                .resolve_stage_video_placement(&draw.item)
                .and_then(|placement| {
                    editor.video_textures.texture_for_placement(
                        painter.ctx(),
                        &editor.project,
                        base_dir.as_deref(),
                        &placement,
                        draw.item.color_transform,
                    )
                })
        } else {
            let source_project = if use_library_source {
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
            editor
                .bitmap_textures
                .texture_transformed(painter.ctx(), source_project, &draw.item)
        };
        if let Some(id) = texture
            && let Some(image) = editor.bitmap_textures.image(id).or_else(|| {
                editor.video_textures.image(id).map(|(image, smooth)| {
                    (
                        image,
                        if smooth {
                            TextureOptions::LINEAR
                        } else {
                            TextureOptions::NEAREST
                        },
                    )
                })
            })
        {
            images.insert(id, image);
        }
        let primitives = capture(painter, |target| {
            draw_item(
                target,
                &draw.item,
                DrawStyle {
                    bitmap_texture: texture,
                    tint: style.tint.or_else(|| {
                        draw.outline_color
                            .map(|c| Color32::from_rgb(c[0], c[1], c[2]))
                    }),
                    outlines: style.outlines || draw.outline_color.is_some(),
                    ..style
                },
                false,
            )
        });
        let bounds = primitives
            .iter()
            .filter_map(|p| match &p.primitive {
                Primitive::Mesh(mesh) => Some(mesh.calc_bounds().intersect(p.clip_rect)),
                _ => None,
            })
            .fold(Rect::NOTHING, Rect::union)
            .intersect(painter.clip_rect());
        let outlines_active = style.outlines || draw.outline_color.is_some();
        draws.push(Captured {
            primitives,
            clip_ids: draw.clip_ids.clone(),
            group: draw.mask_group.clone(),
            blend_mode: if outlines_active {
                BlendMode::Normal
            } else {
                draw.blend_mode
            },
            bounds,
        });
    }
    let bounds = draws
        .iter()
        .map(|d| d.bounds)
        .fold(Rect::NOTHING, Rect::union);
    if !bounds.is_positive() || !bounds.is_finite() {
        return Ok(());
    }
    let font_size = painter.ctx().fonts(|fonts| fonts.font_image_size());
    // Limit offscreen resolution, not stage zoom, on high-DPI/large windows.
    let scale = painter
        .ctx()
        .pixels_per_point()
        .min((MAX_PIXELS as f32 / (bounds.width() + 2.) / (bounds.height() + 2.)).sqrt())
        .max(0.01);
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    for clip in &scene.clips {
        clip.id.hash(&mut hash);
        clip.invert.hash(&mut hash);
        for comp in &clip.components {
            comp.clip_ids.hash(&mut hash);
            (comp.fill_rule as u8).hash(&mut hash);
            comp.matrix.map(f64::to_bits).hash(&mut hash);
            let fingerprint = path_commands_fingerprint(&comp.commands);
            [fingerprint.hash_a, fingerprint.hash_b].hash(&mut hash);
        }
        if let Some(alpha_comps) = &clip.alpha_components {
            serde_json::to_vec(alpha_comps)
                .map_err(|e| e.to_string())?
                .hash(&mut hash);
        } else {
            0u8.hash(&mut hash);
        }
    }
    for group in &scene.mask_groups {
        group.id.hash(&mut hash);
        group.parent_id.hash(&mut hash);
        group.clip_ids.hash(&mut hash);
        group.blend_mode.as_str().hash(&mut hash);
    }
    let source_project = if use_library_source {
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
    source_project.background.hash(&mut hash);
    [source_project.width, source_project.height].hash(&mut hash);
    [scale, style.origin.x, style.origin.y, style.zoom]
        .map(f32::to_bits)
        .hash(&mut hash);
    font_size.hash(&mut hash);
    for draw in &draws {
        draw.clip_ids.hash(&mut hash);
        draw.group.hash(&mut hash);
        draw.blend_mode.as_str().hash(&mut hash);
        for primitive in &draw.primitives {
            if let Primitive::Mesh(mesh) = &primitive.primitive {
                mesh.texture_id.hash(&mut hash);
                mesh.indices.hash(&mut hash);
                for v in &mesh.vertices {
                    [v.pos.x, v.pos.y, v.uv.x, v.uv.y]
                        .map(f32::to_bits)
                        .hash(&mut hash);
                    v.color.hash(&mut hash);
                }
                [
                    primitive.clip_rect.min.x,
                    primitive.clip_rect.min.y,
                    primitive.clip_rect.max.x,
                    primitive.clip_rect.max.y,
                ]
                .map(f32::to_bits)
                .hash(&mut hash);
            }
        }
    }
    let mask_resources: HashSet<_> = scene
        .clips
        .iter()
        .flat_map(|clip| clip.alpha_components.iter().flatten())
        .filter_map(|component| {
            component
                .resource_bitmap
                .as_ref()
                .map(|paint| paint.resource_id.as_str())
        })
        .collect();
    let sources: Vec<_> = source_project
        .resources
        .iter()
        .filter(|resource| mask_resources.contains(resource.id.as_str()))
        .map(|r| r.data_base64.clone())
        .collect();
    for source in &sources {
        (source.as_ptr() as usize).hash(&mut hash);
    }
    let key = hash.finish();
    let pass_nr = painter.ctx().cumulative_pass_nr();
    let retained_id = egui::Id::new("neoflash-alpha-mask-retained-pass");
    painter.ctx().data_mut(|data| {
        let retained = data.get_temp_mut_or_default::<FrameRetainedHandles>(retained_id);
        if retained.pass_nr != pass_nr {
            retained.pass_nr = pass_nr;
            retained.handles.clear();
        }
    });
    let cache_id = egui::Id::new("neoflash-alpha-mask-rasters");
    let cached = painter.ctx().data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<Cache>(cache_id);
        cache.0.iter().position(|entry| entry.key == key).map(|i| {
            let entry = cache.0.remove(i);
            cache.0.push(entry.clone());
            entry
        })
    });
    if let Some(cached) = cached {
        painter.ctx().data_mut(|data| {
            data.get_temp_mut_or_default::<FrameRetainedHandles>(retained_id)
                .handles
                .push(cached.handle.clone());
        });
        painter.image(
            cached.handle.id(),
            cached.rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
            Color32::WHITE,
        );
        return Ok(());
    }
    let font = Arc::new(painter.ctx().fonts(|fonts| fonts.image()));
    images.insert(TextureId::Managed(0), (font, TextureOptions::LINEAR));
    let coverage = MaskCoverage::new(source_project, &scene.clips)?;
    let bg = source_project.background;
    let stage_bg = Color32::from_rgba_unmultiplied(bg[0], bg[1], bg[2], bg[3]);
    let page = Rect::from_min_size(
        style.origin,
        egui::vec2(source_project.width as f32, source_project.height as f32) * style.zoom,
    );
    let page_px = [
        (page.left() * scale).floor() as i32,
        (page.top() * scale).floor() as i32,
        (page.right() * scale).ceil() as i32,
        (page.bottom() * scale).ceil() as i32,
    ];
    let mut renderer = Renderer {
        scene,
        draws: &draws,
        images: &images,
        coverage: &coverage,
        origin: style.origin,
        zoom: style.zoom,
        scale,
        stage_bg,
        page_px,
        work: 0,
        active: HashSet::new(),
    };
    let surface = renderer.group(None, &[])?;
    let Some(surface) = surface else {
        return Ok(());
    };
    let rect = Rect::from_min_size(
        Pos2::new(surface.left as f32 / scale, surface.top as f32 / scale),
        egui::vec2(surface.width as f32 / scale, surface.height as f32 / scale),
    );
    let bytes = surface.pixels.len() * 4;
    let image = ColorImage::new([surface.width, surface.height], surface.pixels);
    #[cfg(test)]
    let test_image = image.clone();
    let handle = painter
        .ctx()
        .load_texture("authored-alpha-mask", image, TextureOptions::LINEAR);
    painter.image(
        handle.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
        Color32::WHITE,
    );
    painter.ctx().data_mut(|data| {
        let mut evicted_handles = Vec::new();
        {
            let cache = data.get_temp_mut_or_default::<Cache>(cache_id);
            while !cache.0.is_empty()
                && (cache.0.len() >= 16
                    || cache.0.iter().map(|c| c.bytes).sum::<usize>() + bytes > MAX_CACHE_BYTES)
            {
                evicted_handles.push(cache.0.remove(0).handle);
            }
            cache.0.push(Cached {
                key,
                handle: handle.clone(),
                rect,
                bytes,
                _sources: sources,
                #[cfg(test)]
                image: test_image,
            });
        }
        let retained = data.get_temp_mut_or_default::<FrameRetainedHandles>(retained_id);
        retained.handles.extend(evicted_handles);
        retained.handles.push(handle);
    });
    Ok(())
}
struct Renderer<'a> {
    scene: &'a AuthoredScene,
    draws: &'a [Captured],
    images: &'a HashMap<TextureId, (Arc<ColorImage>, TextureOptions)>,
    coverage: &'a MaskCoverage,
    origin: Pos2,
    zoom: f32,
    scale: f32,
    stage_bg: Color32,
    page_px: [i32; 4],
    work: usize,
    active: HashSet<String>,
}
impl Renderer<'_> {
    fn belongs(&self, draw: &Captured, group: Option<&str>) -> bool {
        let mut current = draw.group.as_deref();
        for _ in 0..=self.scene.mask_groups.len() {
            if current == group {
                return true;
            }
            let Some(id) = current else {
                return false;
            };
            current = self
                .scene
                .mask_groups
                .iter()
                .find(|g| g.id == id)
                .and_then(|g| g.parent_id.as_deref());
        }
        false
    }
    fn group(&mut self, id: Option<&str>, inherited: &[String]) -> Result<Option<Surface>, String> {
        if let Some(id) = id
            && !self.active.insert(id.into())
        {
            return Err("Native mask group cycle".into());
        }
        let bounds = self
            .draws
            .iter()
            .filter(|d| self.belongs(d, id))
            .map(|d| d.bounds)
            .fold(Rect::NOTHING, Rect::union);
        if !bounds.is_positive() {
            if let Some(id) = id {
                self.active.remove(id);
            }
            return Ok(None);
        }
        let group = id.and_then(|id| self.scene.mask_groups.iter().find(|g| g.id == id));
        let own = group.map(|g| g.clip_ids.clone()).unwrap_or_default();
        let mut deferred = inherited.to_vec();
        deferred.extend(own.iter().cloned());
        let mut surface = Surface::new(bounds, self.scale)?;
        self.work += surface.pixels.len();
        if self.work > MAX_WORK
            || self.active.len().saturating_mul(surface.pixels.len()) > MAX_PIXELS * 4
        {
            return Err("Native mask group work budget exceeded; simplify nested masks".into());
        }
        let mut emitted = HashSet::new();
        for index in 0..self.draws.len() {
            let draw = &self.draws[index];
            if !self.belongs(draw, id) || !draw.bounds.is_positive() {
                continue;
            }
            if draw.group.as_deref() == id {
                let extra: Vec<_> = draw
                    .clip_ids
                    .iter()
                    .filter(|c| !deferred.contains(c))
                    .cloned()
                    .collect();
                let mut part = Surface::new(draw.bounds, self.scale)?;
                for primitive in &draw.primitives {
                    if let Primitive::Mesh(mesh) = &primitive.primitive {
                        raster_mesh(
                            &mut part,
                            mesh,
                            primitive.clip_rect,
                            self.scale,
                            self.images,
                            &mut self.work,
                        )?;
                    }
                }
                part.mask(self.coverage, &extra, self.origin, self.zoom, self.scale)?;
                let backdrop = id.is_none().then_some((self.stage_bg, self.page_px));
                surface.composite_blended(&part, draw.blend_mode, backdrop);
            } else {
                let mut child = draw
                    .group
                    .as_deref()
                    .ok_or("Native mask group is missing")?;
                for _ in 0..self.scene.mask_groups.len() {
                    let parent = self
                        .scene
                        .mask_groups
                        .iter()
                        .find(|g| g.id == child)
                        .ok_or("Native mask group is missing")?
                        .parent_id
                        .as_deref();
                    if parent == id {
                        break;
                    }
                    child = parent.ok_or("Native mask group ancestry is inconsistent")?;
                }
                let child = child.to_owned();
                if emitted.insert(child.clone())
                    && let Some(part) = self.group(Some(&child), &deferred)?
                {
                    let child_mode = self
                        .scene
                        .mask_groups
                        .iter()
                        .find(|g| g.id == child)
                        .map_or(BlendMode::Normal, |g| g.blend_mode);
                    let backdrop = id.is_none().then_some((self.stage_bg, self.page_px));
                    surface.composite_blended(&part, child_mode, backdrop);
                }
            }
        }
        surface.mask(self.coverage, &own, self.origin, self.zoom, self.scale)?;
        if let Some(id) = id {
            self.active.remove(id);
        }
        Ok(Some(surface))
    }
}
fn over(source: Color32, target: Color32) -> Color32 {
    let inv = 255 - u32::from(source.a());
    let s = source.to_array();
    let t = target.to_array();
    let c = std::array::from_fn::<_, 4, _>(|i| {
        (u32::from(s[i]) + (u32::from(t[i]) * inv + 127) / 255).min(255) as u8
    });
    Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])
}
fn blend_color32(
    source: Color32,
    target: Color32,
    mode: BlendMode,
    stage_bg: Option<Color32>,
) -> Color32 {
    let sa = source.a();
    if sa == 0 {
        return target;
    }
    let s = source.to_array();
    let t = target.to_array();
    let sa_f = f64::from(sa) / 255.0;
    let ta_f = f64::from(target.a()) / 255.0;
    let cs: [f64; 3] = std::array::from_fn(|i| (f64::from(s[i]) / 255.0 / sa_f).clamp(0.0, 1.0));
    let cb: [f64; 3] = if let Some(bg) = stage_bg {
        let eff = over(target, bg).to_array();
        std::array::from_fn(|i| f64::from(eff[i]) / 255.0)
    } else if ta_f > 0.0 {
        std::array::from_fn(|i| (f64::from(t[i]) / 255.0 / ta_f).clamp(0.0, 1.0))
    } else {
        [0.0; 3]
    };
    let out_a = sa_f + ta_f * (1.0 - sa_f);
    let out_a_u8 = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut rgb = [0u8; 3];
    for c in 0..3 {
        let mixed = match mode {
            BlendMode::Darken => cb[c].min(cs[c]),
            BlendMode::Multiply => cb[c] * cs[c],
            BlendMode::Lighten => cb[c].max(cs[c]),
            BlendMode::Screen => cb[c] + cs[c] - cb[c] * cs[c],
            BlendMode::Add => (cb[c] + cs[c]).min(1.0),
            BlendMode::Subtract => (cb[c] - cs[c]).max(0.0),
            BlendMode::Difference => (cb[c] - cs[c]).abs(),
            BlendMode::Invert => 1.0 - cb[c],
            BlendMode::Overlay => {
                if cb[c] <= 0.5 {
                    2.0 * cb[c] * cs[c]
                } else {
                    1.0 - 2.0 * (1.0 - cb[c]) * (1.0 - cs[c])
                }
            }
            BlendMode::Hardlight => {
                if cs[c] <= 0.5 {
                    2.0 * cb[c] * cs[c]
                } else {
                    1.0 - 2.0 * (1.0 - cb[c]) * (1.0 - cs[c])
                }
            }
            BlendMode::Normal | BlendMode::Layer | BlendMode::Alpha | BlendMode::Erase => cs[c],
        };
        let premul = if stage_bg.is_some() {
            sa_f * mixed + (1.0 - sa_f) * (f64::from(t[c]) / 255.0)
        } else {
            sa_f * (1.0 - ta_f) * cs[c] + ta_f * (1.0 - sa_f) * cb[c] + sa_f * ta_f * mixed
        };
        rgb[c] = (premul * 255.0).round().clamp(0.0, f64::from(out_a_u8)) as u8;
    }
    Color32::from_rgba_premultiplied(rgb[0], rgb[1], rgb[2], out_a_u8)
}
fn raster_mesh(
    surface: &mut Surface,
    mesh: &Mesh,
    clip: Rect,
    scale: f32,
    images: &HashMap<TextureId, (Arc<ColorImage>, TextureOptions)>,
    work: &mut usize,
) -> Result<(), String> {
    let (image, options) = images
        .get(&mesh.texture_id)
        .ok_or("Native mask cannot read the artwork texture")?;
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let vertices = triangle.map(|i| mesh.vertices[i as usize]);
        let mut points = vertices.map(|v| v.pos * scale);
        let mut verts = vertices;
        let mut area = edge(points[0], points[1], points[2]);
        if area == 0. || !area.is_finite() {
            continue;
        }
        if area < 0. {
            points.swap(1, 2);
            verts.swap(1, 2);
            area = -area;
        }
        let bounds = Rect::from_points(&points)
            .intersect(Rect::from_min_max(clip.min * scale, clip.max * scale));
        let x0 = (bounds.min.x.floor() as i32).max(surface.left);
        let y0 = (bounds.min.y.floor() as i32).max(surface.top);
        let x1 = (bounds.max.x.ceil() as i32).min(surface.left + surface.width as i32);
        let y1 = (bounds.max.y.ceil() as i32).min(surface.top + surface.height as i32);
        *work += (x1 - x0).max(0) as usize * (y1 - y0).max(0) as usize;
        if *work > MAX_WORK {
            return Err("Native mask mesh work budget exceeded".into());
        }
        for y in y0..y1 {
            for x in x0..x1 {
                let p = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                let e = [
                    edge(points[1], points[2], p),
                    edge(points[2], points[0], p),
                    edge(points[0], points[1], p),
                ];
                if (0..3).any(|i| {
                    e[i] < 0. || (e[i] == 0. && !top_left(points[(i + 1) % 3], points[(i + 2) % 3]))
                }) {
                    continue;
                }
                let w = e.map(|v| v / area);
                let uv = Pos2::new(
                    (0..3).map(|i| verts[i].uv.x * w[i]).sum(),
                    (0..3).map(|i| verts[i].uv.y * w[i]).sum(),
                );
                let tex = texture(image, uv, *options);
                let rgba = std::array::from_fn::<_, 4, _>(|channel| {
                    let color: f32 = (0..3)
                        .map(|i| f32::from(verts[i].color[channel]) * w[i])
                        .sum();
                    (color * tex[channel] / 255.).round().clamp(0., 255.) as u8
                });
                let index =
                    (y - surface.top) as usize * surface.width + (x - surface.left) as usize;
                surface.pixels[index] = over(
                    Color32::from_rgba_premultiplied(rgba[0], rgba[1], rgba[2], rgba[3]),
                    surface.pixels[index],
                );
            }
        }
    }
    Ok(())
}
fn edge(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}
fn top_left(a: Pos2, b: Pos2) -> bool {
    b.y < a.y || (b.y == a.y && b.x > a.x)
}
fn texture(image: &ColorImage, uv: Pos2, options: TextureOptions) -> [f32; 4] {
    // Reduce the coordinates before conversion to integer texels. Bilinear filtering
    // samples both sides of the seam when the authored image tiles.
    let repeat = options.wrap_mode == egui::TextureWrapMode::Repeat;
    let coord = |u: f32| {
        if repeat {
            u.rem_euclid(1.)
        } else {
            u.clamp(0., 1.)
        }
    };
    let index = |value: i32, size: usize| -> usize {
        if repeat {
            value.rem_euclid(size as i32) as usize
        } else {
            value.clamp(0, size as i32 - 1) as usize
        }
    };
    let pixel = |x, y| {
        image.pixels[index(y, image.size[1]) * image.size[0] + index(x, image.size[0])]
            .to_array()
            .map(f32::from)
    };
    let x = coord(uv.x) * image.size[0] as f32;
    let y = coord(uv.y) * image.size[1] as f32;
    if options.magnification == egui::TextureFilter::Nearest {
        return pixel(x.floor() as i32, y.floor() as i32);
    }
    let (x, y) = (x - 0.5, y - 0.5);
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let a = pixel(ix as i32, iy as i32);
    let b = pixel(ix as i32 + 1, iy as i32);
    let c = pixel(ix as i32, iy as i32 + 1);
    let d = pixel(ix as i32 + 1, iy as i32 + 1);
    std::array::from_fn(|i| {
        (a[i] * (1. - fx) + b[i] * fx) * (1. - fy) + (c[i] * (1. - fx) + d[i] * fx) * fy
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::*;

    fn rect(id: &str, x: f64, fill: [u8; 4]) -> Element {
        Element {
            id: id.into(),
            name: id.into(),
            transform: Transform {
                x,
                ..Default::default()
            },
            kind: ElementKind::Rectangle {
                width: 20.,
                height: 10.,
                fill,
                stroke: [0; 4],
                stroke_width: 0.,
            },
            ..Default::default()
        }
    }
    #[test]
    fn native_bitmap_fill_keeps_contour_stroke_and_sampler_under_a_mask() {
        use image::ImageEncoder;
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 9;
        let mut png = vec![];
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &[255, 0, 0, 128, 0, 0, 255, 128],
                2,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        project
            .resources
            .push(ResourceUnit::from_bytes("image", "image.png", "image/png", &png).unwrap());
        let content = &mut project.symbols[0].timeline.layers[0];
        content.properties.mask = Some("mask".into());
        let contour = |min, max| {
            [
                PathCommand::MoveTo { x: min, y: min },
                PathCommand::LineTo { x: max, y: min },
                PathCommand::LineTo { x: max, y: max },
                PathCommand::LineTo { x: min, y: max },
                PathCommand::Close,
            ]
        };
        content.keyframes[0].elements = vec![Element {
            kind: ElementKind::PaintedPath {
                commands: contour(0., 16.)
                    .into_iter()
                    .chain(contour(5., 11.))
                    .collect(),
                fill_rule: FillRule::EvenOdd,
                fill: [0; 4],
                fill_gradient: None,
                stroke: [0, 255, 0, 255],
                stroke_gradient: None,
                stroke_width: 2.,
            },
            ..rect("pattern", 0., [0; 4])
        }];
        let mut mask = content.clone();
        mask.id = "mask".into();
        mask.properties.mask = None;
        mask.properties.role = LayerRole::Mask;
        mask.properties.mask_mode = MaskMode::Alpha;
        mask.keyframes[0].elements = vec![rect("mask-source", 0., [255; 4])];
        // Stay off texel boundaries so rounding in triangle interpolation cannot flip nearest samples.
        let rotated = [0., 1., -1., 0., 8., 0.25];
        content.keyframes[0].bitmap_fills = vec![AuthoredBitmapFill {
            element_id: "pattern".into(),
            resource_id: "image".into(),
            matrix: rotated,
            repeat: false,
            smoothing: false,
        }];
        project.symbols[0].timeline.layers.push(mask);
        project.validate().unwrap();
        let mut editor = Editor::from_project(&ctx, project);
        let mut render = |repeat, smoothing, matrix| {
            let fill =
                &mut editor.project.symbols[0].timeline.layers[0].keyframes[0].bitmap_fills[0];
            fill.repeat = repeat;
            fill.smoothing = smoothing;
            fill.matrix = matrix;
            let scene = evaluate_scene(&editor.project, &editor.project.root, 0, false, true);
            let bounds = Rect::from_min_max(Pos2::ZERO, egui::pos2(16., 16.));
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(bounds),
                    ..Default::default()
                },
                |ctx| {
                    let painter = ctx
                        .layer_painter(egui::LayerId::background())
                        .with_clip_rect(bounds);
                    editor.paint_scene_at(&painter, &scene, Pos2::ZERO, 1.);
                },
            );
            ctx.data(|data| {
                data.get_temp::<Cache>(egui::Id::new("neoflash-alpha-mask-rasters"))
                    .unwrap()
                    .0
                    .last()
                    .unwrap()
                    .image
                    .clone()
            })
        };
        let clamped = render(false, false, rotated);
        assert_eq!(
            clamped[(3, 4)].to_array(),
            [0, 0, 128, 128],
            "clamp outside the rotated image"
        );
        assert_eq!(
            clamped[(0, 3)],
            Color32::GREEN,
            "stroke on top of the texture"
        );
        assert_eq!(clamped[(7, 7)], Color32::TRANSPARENT, "even-odd hole");
        assert_eq!(
            clamped[(3, 12)],
            Color32::TRANSPARENT,
            "soft mask cuts off the bottom"
        );
        let nearest = render(true, false, rotated);
        assert_eq!(nearest[(3, 4)].to_array(), [128, 0, 0, 128]);
        assert_eq!(nearest[(3, 3)].to_array(), [0, 0, 128, 128]);
        let smooth = render(true, true, rotated);
        assert_eq!(
            smooth[(3, 4)].to_array(),
            [96, 0, 32, 128],
            "bilinear repeat samples through the tile seam"
        );
        let singular = render(true, true, [0.; 6]);
        assert_eq!(
            singular[(3, 4)].to_array(),
            [128, 0, 0, 128],
            "singular paint samples the first texel"
        );
    }
    #[test]
    fn native_soft_mask_flattens_overlap_once_and_replaces_cached_png_pixels() {
        use image::ImageEncoder;
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 9;
        let content = &mut project.symbols[0].timeline.layers[0];
        content.properties.mask = Some("soft-mask".into());
        content.keyframes[0].elements = vec![
            rect("red", 0., [255, 0, 0, 255]),
            rect("blue", 10., [0, 0, 255, 255]),
        ];
        let mut mask = content.clone();
        mask.id = "soft-mask".into();
        mask.name = "Soft mask".into();
        mask.properties.mask = None;
        mask.properties.role = LayerRole::Mask;
        mask.properties.mask_mode = MaskMode::Alpha;
        mask.keyframes[0].elements = vec![Element {
            kind: ElementKind::Bitmap {
                resource_id: "alpha-png".into(),
                width: 30,
                height: 10,
                smoothing: false,
            },
            ..rect("mask-source", 0., [0; 4])
        }];
        project.symbols[0].timeline.layers.push(mask);
        let resource = |alpha: u8| {
            let rgba: Vec<_> = (0..30 * 10).flat_map(|_| [0, 0, 0, alpha]).collect();
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png)
                .write_image(&rgba, 30, 10, image::ExtendedColorType::Rgba8)
                .unwrap();
            ResourceUnit::from_bytes("alpha-png", "alpha.png", "image/png", &png).unwrap()
        };
        project.resources.push(resource(128));
        project.validate().unwrap();
        let mut editor = Editor::from_project(&ctx, project);
        let render = |editor: &mut Editor, frame| {
            let scene = evaluate_scene(&editor.project, &editor.project.root, frame, false, true);
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(100., 100.))),
                    ..Default::default()
                },
                |ctx| {
                    let painter = ctx
                        .layer_painter(egui::LayerId::background())
                        .with_clip_rect(Rect::from_min_size(Pos2::ZERO, egui::vec2(100., 100.)));
                    editor.paint_scene_at(&painter, &scene, Pos2::ZERO, 1.);
                },
            );
            let handle = ctx.data(|data| {
                data.get_temp::<Cache>(egui::Id::new("neoflash-alpha-mask-rasters"))
                    .unwrap()
                    .0
                    .last()
                    .unwrap()
                    .handle
                    .id()
            });
            let image = &output
                .textures_delta
                .set
                .iter()
                .find(|(id, _)| *id == handle)
                .unwrap()
                .1
                .image;
            match image {
                egui::ImageData::Color(image) => image.clone(),
            }
        };
        let image = render(&mut editor, 0);
        assert_eq!(image.size, [30, 10]);
        assert_eq!(image.pixels[5 * 30 + 5].to_array(), [128, 0, 0, 128]);
        assert_eq!(
            image.pixels[5 * 30 + 15].to_array(),
            [0, 0, 128, 128],
            "overlap is flattened before half-alpha masking"
        );
        assert_eq!(image.pixels[5 * 30 + 25].to_array(), [0, 0, 128, 128]);
        editor.project.resources[0] = resource(64);
        let replaced = render(&mut editor, 0);
        assert_eq!(
            replaced.pixels[5 * 30 + 15].to_array(),
            [0, 0, 64, 64],
            "resource replacement invalidates the native raster cache"
        );
        let contour = |x: f64, width: f64| {
            vec![
                PathCommand::MoveTo { x, y: 0. },
                PathCommand::LineTo {
                    x: x + width,
                    y: 0.,
                },
                PathCommand::LineTo {
                    x: x + width,
                    y: 10.,
                },
                PathCommand::LineTo { x, y: 10. },
                PathCommand::Close,
            ]
        };
        let mut commands = contour(0., 30.);
        commands.extend(contour(5., 5.));
        let gradient = GradientPaint {
            kind: GradientKind::Linear,
            matrix: [30. / 1638.4, 0., 0., 1., 15., 0.],
            focal_point_ratio: 0.,
            stops: vec![
                GradientStop {
                    ratio: 0,
                    color: [0; 4],
                },
                GradientStop {
                    ratio: 255,
                    color: [0, 0, 0, 255],
                },
            ],
            ..Default::default()
        };
        let timeline = &mut editor.project.symbols[0].timeline;
        timeline.frame_count = 11;
        let mask = &mut timeline.layers[1];
        let source = &mut mask.keyframes[0].elements[0];
        source.kind = ElementKind::PaintedPath {
            commands,
            fill_rule: FillRule::EvenOdd,
            fill: [0, 0, 0, 255],
            stroke: [0; 4],
            stroke_width: 0.,
            fill_gradient: Some(gradient),
            stroke_gradient: None,
        };
        source.transform = Transform {
            x: 30.,
            scale_x: -1.,
            ..Default::default()
        };
        let mut end = mask.keyframes[0].clone();
        end.frame = 10;
        end.elements[0].transform.x = 40.;
        mask.keyframes[0].tween = Some(Easing::Linear);
        mask.keyframes.push(end);
        editor.project.validate().unwrap();
        let gradient = render(&mut editor, 0);
        assert!(
            (i32::from(gradient.pixels[5 * 30 + 15].a()) - 123).abs() <= 1,
            "mirrored gradient retains local paint coordinates"
        );
        assert_eq!(
            gradient.pixels[5 * 30 + 22].a(),
            0,
            "compound hole remains empty"
        );
        let moved = render(&mut editor, 10);
        assert!(
            (i32::from(moved.pixels[5 * 30 + 25].a()) - 123).abs() <= 1,
            "tweened mask follows its world transform"
        );
        let mut child = editor.project.symbols[0].clone();
        child.id = "nested-target".into();
        child.name = "Nested target".into();
        child.timeline.frame_count = 1;
        child.timeline.layers[0].id = "inner-content".into();
        child.timeline.layers[1].keyframes = vec![Keyframe {
            elements: vec![Element {
                kind: ElementKind::Rectangle {
                    width: 30.,
                    height: 10.,
                    fill: [0, 0, 0, 128],
                    stroke: [0; 4],
                    stroke_width: 0.,
                },
                ..rect("inner-mask-source", 0., [0; 4])
            }],
            ..Default::default()
        }];
        editor.project = Project::blank();
        editor.project.format_version = 9;
        let timeline = &mut editor.project.symbols[0].timeline;
        timeline.layers[0].properties.mask = Some("outer-mask".into());
        timeline.layers[0].keyframes[0].elements = vec![Element {
            kind: ElementKind::Instance {
                symbol_id: child.id.clone(),
                playback: InstancePlayback::Independent,
            },
            ..rect("nested-placement", 0., [0; 4])
        }];
        let mut outer = child.timeline.layers[1].clone();
        outer.id = "outer-mask".into();
        outer.name = "Outer mask".into();
        outer.keyframes[0].elements[0].id = "outer-mask-source".into();
        timeline.layers.push(outer);
        editor.project.symbols.push(child);
        editor.project.validate().unwrap();
        let nested = render(&mut editor, 0);
        assert_eq!(
            nested.pixels[5 * 30 + 15].to_array(),
            [0, 0, 64, 64],
            "nested target alpha applies each group once, without leaking outer coverage into the inner source"
        );
    }

    #[test]
    fn layer_and_instance_blend_modes_composite_all_modes_and_invalidate_cache() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 9;
        project.background = [255, 255, 255, 255];

        // Layer 0 (bottom): blue-gray rectangle [50, 100, 200, 255] covering x = 0..20, y = 0..10.
        let base_layer = &mut project.symbols[0].timeline.layers[0];
        base_layer.id = "base".into();
        base_layer.keyframes[0].elements = vec![rect("base-rect", 0., [50, 100, 200, 255])];

        // Layer 1 (top): warm orange rectangle [200, 120, 40, 255] covering x = 10..30, y = 0..10
        // (x = 10..20 overlaps Layer 0; x = 20..30 sits directly over the white Stage background).
        let mut top_layer = base_layer.clone();
        top_layer.id = "top".into();
        top_layer.name = "Top".into();
        top_layer.properties.blend_mode = BlendMode::Overlay;
        top_layer.keyframes[0].elements = vec![rect("top-rect", 10., [200, 120, 40, 255])];
        project.symbols[0].timeline.layers.push(top_layer);
        project.validate().unwrap();

        let mut editor = Editor::from_project(&ctx, project);
        let sample_px = |editor: &mut Editor, mode: BlendMode| -> ([u8; 4], [u8; 4], [u8; 4]) {
            editor.set_layer_blend_mode(1, mode);
            let scene = evaluate_scene(&editor.project, &editor.project.root, 0, false, true);
            assert!(scene.has_blend_modes());
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(100., 100.))),
                    ..Default::default()
                },
                |ctx| {
                    let painter = ctx
                        .layer_painter(egui::LayerId::background())
                        .with_clip_rect(Rect::from_min_size(Pos2::ZERO, egui::vec2(100., 100.)));
                    editor.paint_scene_at(&painter, &scene, Pos2::ZERO, 1.);
                },
            );
            let image = ctx.data(|data| {
                data.get_temp::<Cache>(egui::Id::new("neoflash-alpha-mask-rasters"))
                    .unwrap()
                    .0
                    .last()
                    .unwrap()
                    .image
                    .clone()
            });
            (
                image.pixels[5 * 30 + 5].to_array(),
                image.pixels[5 * 30 + 15].to_array(),
                image.pixels[5 * 30 + 25].to_array(),
            )
        };

        let (base_only, mul_overlap, mul_over_bg) = sample_px(&mut editor, BlendMode::Multiply);
        assert_eq!(base_only, [50, 100, 200, 255]);
        assert_eq!(mul_overlap, [39, 47, 31, 255]);
        assert_eq!(mul_over_bg, [200, 120, 40, 255]);

        let (_, overlay_overlap, _) = sample_px(&mut editor, BlendMode::Overlay);
        assert_eq!(overlay_overlap, [78, 94, 162, 255]);

        let (_, screen_overlap, screen_over_bg) = sample_px(&mut editor, BlendMode::Screen);
        assert_eq!(screen_overlap, [211, 173, 209, 255]);
        assert_eq!(screen_over_bg, [255, 255, 255, 255]);

        let (_, diff_overlap, diff_over_bg) = sample_px(&mut editor, BlendMode::Difference);
        assert_eq!(diff_overlap, [150, 20, 160, 255]);
        assert_eq!(diff_over_bg, [55, 135, 215, 255]);

        let (_, add_overlap, _) = sample_px(&mut editor, BlendMode::Add);
        assert_eq!(add_overlap, [250, 220, 240, 255]);

        let (_, sub_overlap, sub_over_bg) = sample_px(&mut editor, BlendMode::Subtract);
        assert_eq!(sub_overlap, [0, 0, 160, 255]);
        assert_eq!(sub_over_bg, [55, 135, 215, 255]);

        let (_, inv_overlap, inv_over_bg) = sample_px(&mut editor, BlendMode::Invert);
        assert_eq!(inv_overlap, [205, 155, 55, 255]);
        assert_eq!(inv_over_bg, [0, 0, 0, 255]);

        let (_, darken_overlap, _) = sample_px(&mut editor, BlendMode::Darken);
        assert_eq!(darken_overlap, [50, 100, 40, 255]);

        let (_, lighten_overlap, _) = sample_px(&mut editor, BlendMode::Lighten);
        assert_eq!(lighten_overlap, [200, 120, 200, 255]);

        let (_, hardlight_overlap, _) = sample_px(&mut editor, BlendMode::Hardlight);
        assert_eq!(hardlight_overlap, [167, 94, 63, 255]);

        let (erase_left, erase_overlap, _) = sample_px(&mut editor, BlendMode::Erase);
        assert_eq!(erase_left, [50, 100, 200, 255]);
        assert_eq!(erase_overlap, [0, 0, 0, 0]);

        let (alpha_left, alpha_overlap, _) = sample_px(&mut editor, BlendMode::Alpha);
        assert_eq!(alpha_left, [0, 0, 0, 0]);
        assert_eq!(alpha_overlap, [50, 100, 200, 255]);

        // 2. Symbol instance (Graphic / MovieClip) placed on an Overlay layer inherits the layer's blend mode.
        let mut graphic_sym = editor.project.symbols[0].clone();
        graphic_sym.id = "orange-graphic".into();
        graphic_sym.name = "OrangeGraphic".into();
        graphic_sym.kind = SymbolKind::Graphic;
        graphic_sym.timeline.layers = vec![Layer {
            id: "g-layer".into(),
            name: "G".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                elements: vec![rect("g-rect", 0., [200, 120, 40, 255])],
                ..Default::default()
            }],
            properties: Default::default(),
        }];
        editor.project.symbols.push(graphic_sym);
        editor.project.symbols[0].timeline.layers[1].keyframes[0].elements = vec![Element {
            kind: ElementKind::Instance {
                symbol_id: "orange-graphic".into(),
                playback: InstancePlayback::Loop,
            },
            ..rect("inst-on-overlay", 10., [0; 4])
        }];
        let (_, inst_overlay_overlap, _) = sample_px(&mut editor, BlendMode::Overlay);
        assert_eq!(
            inst_overlay_overlap,
            [78, 94, 162, 255],
            "Graphic symbol instance on an Overlay layer must composite with Overlay"
        );
    }
}
