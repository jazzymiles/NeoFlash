//! Decode one layer at a time. Photoshop rectangles are in document coordinates,
//! including user-mask rectangles, which need not match their layer's rectangle.
use super::*;
use image::{
    ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use neoflash_core::{MAX_BITMAP_BYTES, MAX_RESOURCE_BYTES, MAX_RESOURCE_TOTAL_BYTES};

// A layer can extend off-stage, past the 4096 limit of a published texture.
// Bound its source area instead. We keep at most a source RGBA buffer, one
// channel plane and a reduced RGBA buffer alive at the same time.
pub(super) fn plane_pixels(w: usize, h: usize) -> Option<usize> {
    let n = w.checked_mul(h)?;
    (n > 0 && n <= MAX_PSD_DECODE_BYTES / 8 && w <= 300_000 && h <= 300_000).then_some(n)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MaskInfo {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    outside: u8,
    invert: bool,
    density: u8,
}

impl MaskInfo {
    pub(super) fn parse(data: &[u8]) -> Option<Self> {
        let flags = *data.get(17)?;
        if flags & 2 != 0 {
            return None;
        }
        let coord = |offset| i32::from_be_bytes(data[offset..offset + 4].try_into().unwrap());
        let (top, left) = (coord(0), coord(4));
        let width = coord(12).saturating_sub(left).max(0) as usize;
        let height = coord(8).saturating_sub(top).max(0) as usize;
        let density = if flags & 16 != 0 && data.get(18).is_some_and(|p| p & 1 != 0) {
            data.get(19).copied().unwrap_or(255)
        } else {
            255
        };
        let mask = Self {
            left,
            top,
            width,
            height,
            outside: data[16],
            invert: flags & 4 != 0,
            density,
        };
        if density == 0 || ((width == 0 || height == 0) && mask.adjust(mask.outside) == 255) {
            return None;
        }
        Some(mask)
    }

    fn adjust(self, sample: u8) -> u8 {
        let v = if self.invert { 255 - sample } else { sample };
        255 - multiply_alpha(255 - v, self.density)
    }
}

fn multiply_alpha(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

struct Mask {
    info: MaskInfo,
    values: Vec<u8>,
}

impl Mask {
    fn sample(&self, x: i32, y: i32) -> u8 {
        let m = self.info;
        let dx = i64::from(x) - i64::from(m.left);
        let dy = i64::from(y) - i64::from(m.top);
        let value = if dx >= 0 && dy >= 0 && (dx as usize) < m.width && (dy as usize) < m.height {
            self.values[(dy as usize) * m.width + (dx as usize)]
        } else {
            m.outside
        };
        m.adjust(value)
    }
}

struct Source<'a> {
    bytes: &'a [u8],
    header: &'a PsdHeader,
}

impl Source<'_> {
    fn channel(&self, layer: &PsdLayerRecord, id: i16, w: usize, h: usize) -> Option<Vec<u8>> {
        let mut start = layer.channel_start;
        for &(channel, len) in &layer.channels_meta {
            let end = start.checked_add(len)?;
            if channel == id {
                return decode_channel_slice(
                    self.bytes.get(start..end)?,
                    w,
                    h,
                    self.header.version,
                )
                .ok();
            }
            start = end;
        }
        None
    }

    fn uniform_color(
        &self,
        layer: &PsdLayerRecord,
        w: usize,
        h: usize,
        alpha: u8,
    ) -> Option<Color> {
        let mut color = [0, 0, 0, alpha];
        for (c, v) in color[..3].iter_mut().enumerate() {
            let plane = self.channel(layer, c as i16, w, h)?;
            *v = plane[0];
            if !plane.iter().all(|value| *value == *v) {
                return None;
            }
            if self.header.color_mode == 1 {
                return Some([*v, *v, *v, alpha]);
            }
        }
        Some(color)
    }

    fn mask(&self, layer: &PsdLayerRecord) -> Option<Mask> {
        let info = layer.mask_info?;
        let values = if info.width == 0 || info.height == 0 {
            Vec::new()
        } else {
            self.channel(layer, -2, info.width, info.height)?
        };
        Some(Mask { info, values })
    }

    fn alpha(&self, layer: &PsdLayerRecord, n: usize) -> Option<Vec<u8>> {
        if layer.channels_meta.iter().any(|&(id, _)| id == -1) {
            self.channel(layer, -1, layer.width() as usize, layer.height() as usize)
        } else {
            Some(vec![255; n])
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Window {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

impl Window {
    // Drop transparent margins only when they would otherwise cost resolution.
    // In particular, keep the artwork outside the stage so it can be animated in.
    fn trim(&mut self, alpha: &[u8], mask: Option<&Mask>, layer: &PsdLayerRecord) {
        let mut left = self.width;
        let mut top = self.height;
        let (mut right, mut bottom) = (0, 0);
        for (y, row) in alpha.chunks_exact(self.width).enumerate() {
            let covered = |(x, a): (usize, &u8)| {
                *a != 0
                    && mask
                        .is_none_or(|m| m.sample(layer.left + x as i32, layer.top + y as i32) != 0)
            };
            if let Some((x, _)) = row.iter().enumerate().find(|&p| covered(p)) {
                left = left.min(x);
                right = right.max(row.iter().enumerate().rfind(|&p| covered(p)).unwrap().0 + 1);
                top = top.min(y);
                bottom = y + 1;
            }
        }
        if right > left {
            *self = Self {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            };
        }
    }
}

#[derive(Default)]
struct Entry {
    window: Window,
    hidden: bool,
    size: (u32, u32),
    adjustments: Vec<usize>,
    uniform: bool,
}
impl Entry {
    fn dimensions(&self, factor: f64) -> (u32, u32) {
        let (w, h) = (self.window.width as f64, self.window.height as f64);
        if w == 0.0 || h == 0.0 {
            return (0, 0);
        }
        if self.uniform {
            return ((w / 4096.).ceil() as u32, (h / 4096.).ceil() as u32);
        }
        // Keep small details at 1:1, and give visible layers priority over hidden variants.
        let priority = if self.hidden { 0.5 } else { 1.0 };
        let scale = (factor * priority * (4_000_000.0 / (w * h)).powf(0.20))
            .min(1.)
            .min(f64::from(MAX_BITMAP_DIMENSION) / w.max(h));
        (
            (w * scale).round().max(1.) as u32,
            (h * scale).round().max(1.) as u32,
        )
    }
}

pub(super) struct Plan<'a> {
    source: Source<'a>,
    entries: Vec<Entry>,
    remaining_bytes: usize,
    remaining_pixels: usize,
}

fn pixel_count((w, h): (u32, u32)) -> usize {
    w as usize * h as usize
}

pub(super) fn effective_visibility(
    layers: &[PsdLayerRecord],
    parents: &[Option<usize>],
) -> Vec<bool> {
    let mut visible = vec![true; layers.len()];
    for (i, l) in layers.iter().enumerate().rev() {
        visible[i] = l.visible && parents[i].is_none_or(|id| visible[id]);
    }
    visible
}

impl<'a> Plan<'a> {
    pub(super) fn new(
        bytes: &'a [u8],
        header: &'a PsdHeader,
        layers: &[PsdLayerRecord],
        visible: &[bool],
        options: &PsdImportOptions,
        project: &Project,
        report: &mut ImportReport,
    ) -> Result<Self, ImportError> {
        let source = Source { bytes, header };
        let mut used = BTreeSet::new();
        let mut pixels = MAX_BITMAP_BYTES / 4;
        for el in project
            .symbols
            .iter()
            .flat_map(|s| &s.timeline.layers)
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
        {
            if let ElementKind::Bitmap {
                resource_id,
                width,
                height,
                ..
            } = &el.kind
                && used.insert(resource_id)
            {
                pixels = pixels.saturating_sub(pixel_count((*width, *height)));
            }
        }
        let mut entries: Vec<_> = layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let mut entry = Entry {
                    hidden: !visible[i],
                    ..Default::default()
                };
                let (width, height) = (l.width() as usize, l.height() as usize);
                if l.section_divider == PsdSectionDivider::Normal
                    && (visible[i] || options.import_hidden_layers)
                    && header.depth == 8
                    && matches!(header.color_mode, 1 | 3)
                    && l.adjustment.is_none()
                    && !l.has_editable_vector_shape()
                    && (l.text_data.is_none()
                        || l.has_layer_mask
                        || options.text_handling == PsdTextHandling::RasterizeLayer)
                    && (l.channels_meta.iter().any(|&(id, _)| id == 0)
                        || (l.solid_fill_color.is_some() && l.has_layer_mask))
                    && plane_pixels(width, height).is_some()
                {
                    entry.window = Window {
                        width,
                        height,
                        ..Default::default()
                    };
                    entry.size = (width as u32, height as u32);
                }
                entry
            })
            .collect();

        if entries.iter().filter(|e| e.size.0 != 0).count() + used.len() > 256 {
            return Err(ImportError::Container(
                "PSD exceeds the 256 bitmap limit for a single project".into(),
            ));
        }
        for layer in layers.iter().filter(|l| l.has_layer_mask) {
            if source.mask(layer).is_none() {
                report.warning(
                    "psd-mask-unavailable",
                    layer.name.clone(),
                    "A user mask was missing, damaged or too large to decode.",
                );
            }
        }
        let total = |entries: &[Entry]| entries.iter().map(|e| pixel_count(e.size)).sum::<usize>();
        if total(&entries) > pixels
            || entries
                .iter()
                .any(|e| e.size.0.max(e.size.1) > MAX_BITMAP_DIMENSION)
        {
            let mut mask_stack = Vec::new();
            for (i, (layer, entry)) in layers.iter().zip(&mut entries).enumerate().rev() {
                match layer.section_divider {
                    PsdSectionDivider::OpenFolder | PsdSectionDivider::ClosedFolder => {
                        mask_stack.push(layer.has_layer_mask || mask_stack.last() == Some(&true))
                    }
                    PsdSectionDivider::BoundingSectionEnd => {
                        mask_stack.pop();
                    }
                    _ => {}
                }
                let n = pixel_count(entry.size);
                if n < 65536 {
                    continue;
                }
                let (w, h) = (entry.window.width, entry.window.height);
                if let Some(alpha) = source.alpha(layer, n) {
                    let mask = source.mask(layer);
                    entry.window.trim(&alpha, mask.as_ref(), layer);
                    if !layer.has_layer_mask
                        && layer.filters.is_empty()
                        && mask_stack.last() != Some(&true)
                        && alpha.iter().all(|&a| a == alpha[0])
                        && layer.channels_meta.iter().map(|c| c.1).sum::<usize>() < n / 10
                        && let Some(color) = source.uniform_color(layer, w, h, alpha[0])
                    {
                        // Only compress a flat surface to a single texel if localized
                        // adjustments cannot introduce detail on this color.
                        entry.uniform = layers[i + 1..].iter().all(|l| {
                            l.adjustment
                                .as_ref()
                                .is_none_or(|op| masked_adjustment(op, color, 1.) == color)
                        });
                    }
                }
            }
            let mut low = 0.;
            let mut high = 8.;
            for _ in 0..28 {
                let factor = (low + high) * 0.5;
                let count: usize = entries
                    .iter()
                    .map(|e| pixel_count(e.dimensions(factor)))
                    .sum();
                if count <= pixels {
                    low = factor;
                } else {
                    high = factor;
                }
            }
            for entry in &mut entries {
                entry.size = entry.dimensions(low);
            }
            if total(&entries) > pixels {
                return Err(ImportError::Container(
                    "No bitmap memory left for PSD layers".into(),
                ));
            }
            let count = entries
                .iter()
                .filter(|e| !e.uniform && pixel_count(e.size) != e.window.width * e.window.height)
                .count();
            if count > 0 {
                report.warning("psd-layers-resampled", report.source.clone(), format!(
                    "Reduced the pixel resolution of {count} layers to fit the 128 MiB runtime bitmap budget and 4096 px texture limit. Canvas sizes and placement were retained."
                ));
            }
        }
        Ok(Self {
            source,
            remaining_bytes: MAX_RESOURCE_TOTAL_BYTES
                .saturating_sub(project.resources.iter().map(ResourceUnit::byte_len).sum()),
            remaining_pixels: total(&entries),
            entries,
        })
    }

    pub(super) fn has_pixels(&self, i: usize) -> bool {
        self.entries[i].size.0 > 0
    }

    pub(super) fn adjust(&mut self, target: usize, index: usize) {
        if self.has_pixels(target) {
            self.entries[target].adjustments.push(index);
        }
    }

    pub(super) fn decode(
        &self,
        i: usize,
        layers: &[PsdLayerRecord],
        parents: &[Option<usize>],
    ) -> Option<Vec<u8>> {
        let entry = &self.entries[i];
        if !self.has_pixels(i) {
            return None;
        }
        let layer = &layers[i];
        let win = entry.window;
        let (w, h) = (layer.width() as usize, layer.height() as usize);
        let mut rgba = vec![255; win.width * win.height * 4];
        let crop = |plane: &[u8], rgba: &mut [u8], channel: usize| {
            for (row, data) in plane
                .chunks_exact(w)
                .skip(win.y)
                .take(win.height)
                .zip(rgba.chunks_exact_mut(win.width * 4))
            {
                for (v, pixel) in row[win.x..win.x + win.width]
                    .iter()
                    .zip(data.as_chunks_mut::<4>().0)
                {
                    pixel[channel] = *v;
                }
            }
        };
        if let Some(color) = layer.solid_fill_color
            && !layer.is_smart_object
            && !layer.has_vector_mask
            && layer.has_layer_mask
        {
            for px in rgba.as_chunks_mut::<4>().0 {
                *px = color;
            }
        } else {
            for c in 0..3 {
                if c != 0 && self.source.header.color_mode == 1 {
                    break;
                }
                if !layer.channels_meta.iter().any(|&(id, _)| id == c) {
                    for px in rgba.as_chunks_mut::<4>().0 {
                        px[c as usize] = 0;
                    }
                    continue;
                }
                let plane = self.source.channel(layer, c, w, h)?;
                crop(&plane, &mut rgba, c as usize);
                if self.source.header.color_mode == 1 {
                    crop(&plane, &mut rgba, 1);
                    crop(&plane, &mut rgba, 2);
                }
            }
        }
        if layer.channels_meta.iter().any(|&(id, _)| id == -1) {
            crop(&self.source.alpha(layer, w * h)?, &mut rgba, 3);
        }

        let left = layer.left + win.x as i32;
        let top = layer.top + win.y as i32;
        let mut current = Some(i);
        while let Some(k) = current {
            if let Some(mask) = self.source.mask(&layers[k]) {
                for (y, row) in rgba.chunks_exact_mut(win.width * 4).enumerate() {
                    for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        px[3] = multiply_alpha(px[3], mask.sample(left + x as i32, top + y as i32));
                    }
                }
            }
            current = parents[k];
        }
        for &idx in &entry.adjustments {
            let adj = &layers[idx];
            let op = adj.adjustment.as_ref()?;
            let weight = f64::from(adj.opacity) / 255.;
            if adj.has_layer_mask {
                // A missing mask must never turn a local edit into a global correction.
                let Some(mask) = self.source.mask(adj) else {
                    continue;
                };
                for (y, row) in rgba.chunks_exact_mut(win.width * 4).enumerate() {
                    for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        if px[3] == 0 {
                            continue;
                        }
                        let v = mask.sample(left + x as i32, top + y as i32);
                        if v != 0 {
                            *px = masked_adjustment(op, *px, weight * f64::from(v) / 255.);
                        }
                    }
                }
            } else {
                op.apply_rgba_buffer(&mut rgba, weight);
            }
        }
        for px in rgba.as_chunks_mut::<4>().0 {
            if px[3] == 0 {
                *px = [0; 4];
            }
        }
        Some(rgba)
    }

    pub(super) fn place(
        &mut self,
        i: usize,
        layer: &PsdLayerRecord,
        mut rgba: Vec<u8>,
        project: &mut Project,
        report: &mut ImportReport,
    ) -> Result<Element, ImportError> {
        let entry = &self.entries[i];
        let win = entry.window;
        let (mut width, mut height) = entry.size;
        let planned = pixel_count(entry.size);
        let mut left = f64::from(layer.left + win.x as i32);
        let mut top = f64::from(layer.top + win.y as i32);
        let mut span_x = win.width as f64;
        let mut span_y = win.height as f64;
        let mut filters = layer.filters.clone();
        let baked = fitting_effects(win, entry.size, &filters)?;
        if let Some((size, _)) = &baked {
            (width, height) = *size;
        }
        if entry.uniform && rgba.as_chunks::<4>().0.iter().all(|px| px == &rgba[..4]) {
            rgba.truncate(planned * 4);
        } else if win.width != width as usize || win.height != height as usize {
            rgba = resize_area(
                &rgba,
                win.width,
                win.height,
                width as usize,
                height as usize,
            );
        }
        if let Some((_, scaled)) = baked {
            let sx = span_x / f64::from(width);
            let sy = span_y / f64::from(height);
            let (w, h, pad, output) = FilterSpec::apply_filters_rgba(width, height, &rgba, &scaled)
                .map_err(|e| ImportError::Container(format!("PSD layer effect: {e}")))?;
            left -= f64::from(pad.left) * sx;
            top -= f64::from(pad.top) * sy;
            span_x = f64::from(w) * sx;
            span_y = f64::from(h) * sy;
            (width, height, rgba) = (w, h, output);
            filters.clear();
            report.warning("psd-layer-effect-rasterized", layer.name.clone(),
                "Baked the layer effects into this image because their padded bounds exceed the portable filter surface limit.");
        }
        let encoded_size = (width, height);
        self.remaining_pixels -= planned;
        let allowed = self.remaining_bytes.min(MAX_RESOURCE_BYTES);
        let mut encoded = Vec::new();
        loop {
            encoded.clear();
            PngEncoder::new_with_quality(
                &mut encoded,
                CompressionType::Default,
                FilterType::Adaptive,
            )
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| ImportError::Container(format!("Failed to encode PSD layer: {e}")))?;
            // Reserve enough space for later layers. Retry unusually noisy inputs
            // locally, keeping the original transform and the alpha channel.
            let reserve = self
                .remaining_pixels
                .saturating_mul(2)
                .min(self.remaining_bytes / 2);
            let budget = allowed.min(self.remaining_bytes - reserve);
            if encoded.len() <= budget {
                break;
            }
            if width == 1 && height == 1 {
                return Err(ImportError::Container(
                    "No resource space left for PSD layers".into(),
                ));
            }
            let scale = (budget as f64 / encoded.len() as f64).sqrt().min(0.9);
            let w = (f64::from(width) * scale).floor().max(1.) as u32;
            let h = (f64::from(height) * scale).floor().max(1.) as u32;
            rgba = resize_area(
                &rgba,
                width as usize,
                height as usize,
                w as usize,
                h as usize,
            );
            width = w;
            height = h;
        }
        if (width, height) != encoded_size {
            report.warning("psd-resource-resampled", layer.name.clone(),format!(
                "Reduced the raster to {width}x{height} to fit the project's encoded resource budget."));
        }
        self.remaining_bytes -= encoded.len();
        let id = new_id("resource");
        let stem: String = layer
            .name
            .chars()
            .take(64)
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let path = format!("psd/{stem}_{id}.png");
        project.resources.push(
            ResourceUnit::from_bytes(id.clone(), path, "image/png", &encoded)
                .map_err(|e| ImportError::Container(e.to_string()))?,
        );
        Ok(Element {
            id: new_id("element"),
            name: layer.name.clone(),
            transform: Transform {
                x: left,
                y: top,
                scale_x: span_x / f64::from(width),
                scale_y: span_y / f64::from(height),
                ..Default::default()
            },
            filters,
            kind: ElementKind::Bitmap {
                resource_id: id,
                width,
                height,
                smoothing: true,
            },
            ..Default::default()
        })
    }
}

// Only bake filters that cannot run on the player. Budget the padded result,
// including pixels outside the layer, rather than clipping shadows to its edges.
type ScaledEffects = ((u32, u32), Vec<FilterSpec>);

fn fitting_effects(
    win: Window,
    target: (u32, u32),
    filters: &[FilterSpec],
) -> Result<Option<ScaledEffects>, ImportError> {
    if !filters.iter().any(FilterSpec::is_enabled) {
        return Ok(None);
    }
    let padded = |(w, h): (u32, u32), specs: &[FilterSpec]| {
        neoflash_core::filter_padding(specs)
            .map(|p| (w + p.left + p.right, h + p.top + p.bottom))
            .map_err(|e| ImportError::Container(format!("PSD effect padding: {e}")))
    };
    let original = (win.width as u32, win.height as u32);
    let extent = padded(original, filters)?;
    if extent.0.max(extent.1) <= 8192 && pixel_count(extent) <= neoflash_core::MAX_FILTER_PIXELS {
        return Ok(None);
    }
    let limit = pixel_count(target).min(neoflash_core::MAX_FILTER_PIXELS);
    let mut scale = (limit as f64 / pixel_count(extent) as f64)
        .sqrt()
        .min(f64::from(MAX_BITMAP_DIMENSION) / f64::from(extent.0.max(extent.1)));
    for _ in 0..24 {
        let size = (
            (scale * win.width as f64).floor().max(1.) as u32,
            (scale * win.height as f64).floor().max(1.) as u32,
        );
        let mut scaled = filters.to_vec();
        for f in &mut scaled {
            match f {
                FilterSpec::Blur { blur_x, blur_y, .. }
                | FilterSpec::Glow { blur_x, blur_y, .. } => {
                    *blur_x *= scale;
                    *blur_y *= scale;
                }
                FilterSpec::DropShadow {
                    distance,
                    blur_x,
                    blur_y,
                    ..
                }
                | FilterSpec::GradientGlow {
                    distance,
                    blur_x,
                    blur_y,
                    ..
                }
                | FilterSpec::Bevel {
                    distance,
                    blur_x,
                    blur_y,
                    ..
                }
                | FilterSpec::GradientBevel {
                    distance,
                    blur_x,
                    blur_y,
                    ..
                } => {
                    *distance *= scale;
                    *blur_x *= scale;
                    *blur_y *= scale;
                }
                _ => {}
            }
        }
        let dims = padded(size, &scaled)?;
        if pixel_count(dims) <= limit && dims.0.max(dims.1) <= MAX_BITMAP_DIMENSION {
            return Ok(Some((size, scaled)));
        }
        scale *= 0.99 * (limit as f64 / pixel_count(dims) as f64).sqrt();
    }
    Err(ImportError::Container(
        "PSD effect exceeds the safe bitmap budget".into(),
    ))
}

// Downsample in premultiplied space, without a full-resolution floating point
// intermediate. A transparent pixel's hidden RGB must never darken a soft edge.
fn resize_area(input: &[u8], w: usize, h: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = vec![0; dw * dh * 4];
    for y in 0..dh {
        let (y0, y1) = (y * h, (y + 1) * h);
        for x in 0..dw {
            let (x0, x1) = (x * w, (x + 1) * w);
            let mut sum = [0u64; 4];
            for v in y0 / dh..y1.div_ceil(dh) {
                let wy = y1.min((v + 1) * dh) - y0.max(v * dh);
                for u in x0 / dw..x1.div_ceil(dw) {
                    let wx = x1.min((u + 1) * dw) - x0.max(u * dw);
                    let p = &input[(v * w + u) * 4..][..4];
                    let a = (wx * wy) as u64 * u64::from(p[3]);
                    for c in 0..3 {
                        sum[c] += a * u64::from(p[c]);
                    }
                    sum[3] += a;
                }
            }
            if let Some(alpha_sum) = std::num::NonZeroU64::new(sum[3]) {
                let dst = &mut out[(y * dw + x) * 4..][..4];
                for (channel, total) in dst[..3].iter_mut().zip(sum[..3].iter().copied()) {
                    *channel = ((total + alpha_sum.get() / 2) / alpha_sum) as u8;
                }
                dst[3] = ((alpha_sum.get() + (w * h / 2) as u64) / (w * h) as u64) as u8;
            }
        }
    }
    out
}

fn masked_adjustment(op: &PsdAdjustmentOp, color: Color, weight: f64) -> Color {
    // For pixel-local master hue/saturation edits use HSL instead of a
    // display color matrix, especially for large luminosity changes.
    if let PsdAdjustmentOp::HueSaturation {
        hue_deg,
        saturation,
        lightness,
        colorize: false,
    } = *op
    {
        let [r, g, b, a] = color;
        let (h, s, l) = rgb01_to_hsl(
            f64::from(r) / 255.,
            f64::from(g) / 255.,
            f64::from(b) / 255.,
        );
        let rgb = hsl_to_rgb01(h + hue_deg, (s * (1. + saturation / 100.)).clamp(0., 1.), l);
        let mut out = [0, 0, 0, a];
        for c in 0..3 {
            let value = rgb[c] * (1. - lightness.abs() / 100.) + lightness.max(0.) / 100.;
            out[c] = (f64::from(color[c]) * (1. - weight) + value * 255. * weight).round() as u8;
        }
        out
    } else {
        op.apply_pixel(color, weight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn large_shadow_budgets_include_padding_and_originals_stay_editable_when_small() {
        let shadow = FilterSpec::DropShadow {
            distance: 32.,
            angle: 90.,
            color: 0,
            alpha: 0.77,
            blur_x: 54.,
            blur_y: 54.,
            strength: 1.,
            quality: 2,
            inner: false,
            knockout: false,
            hide_object: false,
        };
        let filters = [shadow];
        let small = Window {
            width: 128,
            height: 96,
            ..Default::default()
        };
        assert!(
            fitting_effects(small, (128, 96), &filters)
                .unwrap()
                .is_none()
        );
        let large = Window {
            width: 2048,
            height: 2048,
            ..Default::default()
        };
        let limit = (1400, 1400);
        let ((w, h), scaled) = fitting_effects(large, limit, &filters).unwrap().unwrap();
        let p = neoflash_core::filter_padding(&scaled).unwrap();
        let pixels = pixel_count((w + p.left + p.right, h + p.top + p.bottom));
        assert!(pixels <= pixel_count(limit) && pixels <= neoflash_core::MAX_FILTER_PIXELS);
        assert!(p.bottom > p.top && p.left > 0);
    }

    #[test]
    fn zip_prediction_resets_on_each_scanline_and_rejects_truncation() {
        let mut zip = flate2::write::ZlibEncoder::new(vec![0, 3], flate2::Compression::default());
        zip.write_all(&[240, 20, 1, 1, 255, 42]).unwrap();
        let data = zip.finish().unwrap();
        assert_eq!(
            decode_channel_slice(&data, 3, 2, 1).unwrap(),
            [240, 4, 5, 1, 0, 42]
        );
        assert!(decode_channel_slice(&data, 3, 3, 2).is_err());
        assert!(decode_channel_slice(&[0, 0, 5], 2, 2, 1).is_err());
        assert!(decode_channel_slice(&[0, 1, 0, 2, 0, 2, 0, 3], 1, 2, 1).is_err());
    }

    #[test]
    fn resampling_does_not_bleed_color_from_transparent_pixels() {
        let row = [255, 0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 255];
        assert_eq!(
            resize_area(&row, 3, 1, 2, 1),
            [255, 0, 0, 170, 0, 255, 0, 170]
        );
    }
}
