//! Bitmap asset re-encoding, instance overrides, gradients, mesh paints, and text sizing.

use super::*;

pub(super) fn is_identity_uv_matrix(m: [f64; 6]) -> bool {
    (m[0] - 1.0).abs() <= 1e-6
        && m[1].abs() <= 1e-6
        && m[2].abs() <= 1e-6
        && m[3].abs() <= 1e-6
        && (m[4] - 1.0).abs() <= 1e-6
        && m[5].abs() <= 1e-6
}

#[derive(Default)]
pub(super) struct ReferencedImages {
    pub(super) ordered: Vec<String>,
    pub(super) seen: HashSet<String>,
    pub(super) placed: HashSet<String>,
    thumbnails: HashMap<String, Option<String>>,
}

impl ReferencedImages {
    fn record(&mut self, paint: &FigmaPaint, placed: bool) {
        let FigmaPaint::Image {
            image_ref,
            thumbnail_ref,
            ..
        } = paint
        else {
            return;
        };
        let key = image_ref.to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if self.seen.insert(key.clone()) {
            self.ordered.push(key.clone());
        }
        if let Some(thumbnail) = thumbnail_ref {
            self.thumbnails
                .entry(key.clone())
                .and_modify(|previous| {
                    if previous.as_ref() != Some(thumbnail) {
                        // Conflicting links are ambiguous, even if one of the files exists.
                        *previous = None;
                    }
                })
                .or_insert_with(|| Some(thumbnail.clone()));
        }
        if placed {
            self.placed.insert(key);
        }
    }
}

pub(super) fn collect_referenced_image_keys(
    node: &FigmaNode,
    include_hidden: bool,
    is_root_or_master: bool,
    refs: &mut ReferencedImages,
) {
    if !is_root_or_master && !node.visible && !include_hidden {
        return;
    }
    for p in &node.fills {
        if let FigmaPaint::Image {
            scale_mode,
            image_transform,
            ..
        } = p
        {
            refs.record(
                p,
                node.may_use_bitmap_instance(scale_mode, *image_transform),
            );
        }
    }
    for p in &node.strokes {
        refs.record(p, false);
    }
    for ov in &node.symbol_overrides {
        for plist in [&ov.fills, &ov.strokes].into_iter().flatten() {
            for p in plist {
                // An override can replace a direct bitmap on the master.
                refs.record(p, true);
            }
        }
    }
    for child in &node.children {
        collect_referenced_image_keys(
            child,
            include_hidden,
            is_root_or_master && matches!(node.node_type.as_str(), "COMPONENT" | "SYMBOL"),
            refs,
        );
    }
}

pub(super) fn collect_transitively_referenced_masters<'b>(
    node: &'b FigmaNode,
    include_hidden: bool,
    in_master: bool,
    master_nodes: &HashMap<String, &'b FigmaNode>,
    visited_masters: &mut HashSet<String>,
    ordered_masters: &mut Vec<&'b FigmaNode>,
) {
    if !in_master && !node.visible && !include_hidden && node.node_type != "CANVAS" {
        return;
    }
    let mut visit_cid = |cid: &str| {
        if visited_masters.insert(cid.to_owned())
            && let Some(&mnode) = master_nodes.get(cid)
        {
            ordered_masters.push(mnode);
            collect_transitively_referenced_masters(
                mnode,
                true,
                true,
                master_nodes,
                visited_masters,
                ordered_masters,
            );
        }
    };
    if let Some(cid) = &node.component_id {
        visit_cid(cid);
    }
    for ov in &node.symbol_overrides {
        if let Some(ov_sym) = &ov.overridden_symbol_id {
            visit_cid(ov_sym);
        }
    }
    for child in &node.children {
        collect_transitively_referenced_masters(
            child,
            include_hidden,
            in_master,
            master_nodes,
            visited_masters,
            ordered_masters,
        );
    }
}

/// The thumbnail is eligible only when both archived payloads match the SHA-1
/// references in a single paint and the smaller image keeps the source aspect ratio.
fn verified_thumbnail(
    images: &mut FigmaImageArchive<'_>,
    key: &str,
    original: &[u8],
    dimensions: (u32, u32),
    thumbnail: &str,
) -> Option<(Vec<u8>, ImageFormat, u32, u32)> {
    let (ow, oh) = dimensions;
    if ow == 0 || oh == 0 || key == thumbnail || kiwi::sha1_hex(original) != key {
        return None;
    }
    let bytes = images.load_image(thumbnail).ok()??;
    if bytes.len() > MAX_SINGLE_IMAGE_RAW_BYTES || kiwi::sha1_hex(&bytes) != thumbnail {
        return None;
    }
    let fmt = image::guess_format(&bytes).ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), fmt);
    reader.limits(limits);
    let (w, h) = reader.decode().ok()?.dimensions();
    let delta = (u64::from(w) * u64::from(oh)).abs_diff(u64::from(h) * u64::from(ow));
    if w >= ow || h >= oh || delta > u64::from(ow.max(oh)) {
        return None;
    }
    Some((bytes, fmt, w, h))
}

pub(super) fn prepare_referenced_images<'b>(
    doc: &FigmaDoc,
    user_pages: &[&'b FigmaNode],
    ordered_master_ids: &[String],
    selective: bool,
    images: &mut FigmaImageArchive<'_>,
    ctx: &mut FigmaBuildCtx<'_, 'b>,
) {
    if !images.has_any() {
        return;
    }
    let mut refs = ReferencedImages::default();
    let include_hidden = ctx.options.import_hidden_layers;
    let mut visited_masters = HashSet::new();
    let mut ref_masters = Vec::new();

    for &page in user_pages {
        collect_referenced_image_keys(page, include_hidden, true, &mut refs);
        collect_transitively_referenced_masters(
            page,
            include_hidden,
            false,
            &ctx.master_nodes,
            &mut visited_masters,
            &mut ref_masters,
        );
    }
    if !selective {
        for cid in ordered_master_ids.iter().take(1_500) {
            if visited_masters.insert(cid.clone())
                && let Some(&mnode) = ctx.master_nodes.get(cid)
            {
                ref_masters.push(mnode);
            }
        }
    }
    for mnode in ref_masters {
        collect_referenced_image_keys(mnode, true, true, &mut refs);
    }
    let ReferencedImages {
        ordered: mut ordered_refs,
        placed,
        thumbnails,
        ..
    } = refs;
    if ordered_refs.is_empty() {
        return;
    }

    if ordered_refs.len() > MAX_IMPORTED_BITMAPS {
        let excess = ordered_refs.len() - MAX_IMPORTED_BITMAPS;
        ctx.report.warning(
            "figma-image-skipped",
            doc.name.clone(),
            format!(
                "Document references {} distinct images; imported first {MAX_IMPORTED_BITMAPS} bitmaps and approximated {excess} as placeholder shapes to fit NeoFlash's 256-bitmap limit.",
                ordered_refs.len()
            ),
        );
        ordered_refs.truncate(MAX_IMPORTED_BITMAPS);
    }

    struct RawImageCandidate {
        key: String,
        bytes: Vec<u8>,
        format: ImageFormat,
        orig_w: u32,
        orig_h: u32,
        target_w: u32,
        target_h: u32,
        placed: bool,
    }

    let mut candidates = Vec::with_capacity(ordered_refs.len());
    for key in ordered_refs {
        if !images.has_image(&key) {
            continue;
        }
        let raw_bytes = match images.load_image(&key) {
            Ok(Some(b)) => b,
            Ok(None) => continue,
            Err(err) => {
                ctx.report.warning("figma-image-skipped", key, err);
                continue;
            }
        };
        let Ok(fmt) = image::guess_format(&raw_bytes) else {
            ctx.report.warning(
                "figma-corrupt-image-blob",
                key.clone(),
                format!(
                    "Figma image fill '{key}' could not be decoded; converted to placeholder shape."
                ),
            );
            continue;
        };
        let mut limits = Limits::default();
        limits.max_image_width = Some(16_384);
        limits.max_image_height = Some(16_384);
        limits.max_alloc = Some(64 * 1024 * 1024);
        let mut reader = ImageReader::with_format(Cursor::new(&raw_bytes), fmt);
        reader.limits(limits);
        let Ok((ow, oh)) = reader.into_dimensions() else {
            ctx.report.warning(
                "figma-corrupt-image-blob",
                key.clone(),
                format!("Figma image fill '{key}' dimensions could not be read; converted to placeholder shape."),
            );
            continue;
        };
        let (raw_bytes, fmt, ow, oh) = if ow == 0
            || oh == 0
            || ow > 16_384
            || oh > 16_384
            || u64::from(ow) * u64::from(oh) > 64 * 1024 * 1024 / 4
        {
            let Some(preview) = thumbnails
                .get(&key)
                .and_then(Option::as_deref)
                .and_then(|thumb| verified_thumbnail(images, &key, &raw_bytes, (ow, oh), thumb))
            else {
                ctx.report.warning(
                    "figma-image-skipped",
                    key.clone(),
                    format!(
                        "Figma image fill '{key}' ({ow}x{oh}) exceeds the 64 MiB pixel safety limit; converted to placeholder shape."
                    ),
                );
                continue;
            };
            ctx.report.warning(
                "figma-image-thumbnail",
                key.clone(),
                format!("Used the linked {}x{} thumbnail because the {ow}x{oh} original exceeds the pixel safety limit.",preview.2,preview.3),
            );
            preview
        } else {
            (raw_bytes, fmt, ow, oh)
        };
        let (mut tw, mut th) = (ow, oh);
        if tw > MAX_BITMAP_DIMENSION || th > MAX_BITMAP_DIMENSION {
            let scale = (MAX_BITMAP_DIMENSION as f64 / f64::from(tw))
                .min(MAX_BITMAP_DIMENSION as f64 / f64::from(th));
            tw = ((f64::from(tw) * scale).round() as u32).clamp(1, MAX_BITMAP_DIMENSION);
            th = ((f64::from(th) * scale).round() as u32).clamp(1, MAX_BITMAP_DIMENSION);
        }
        candidates.push(RawImageCandidate {
            placed: placed.contains(&key),
            key,
            bytes: raw_bytes,
            format: fmt,
            orig_w: ow,
            orig_h: oh,
            target_w: tw,
            target_h: th,
        });
    }

    if candidates.is_empty() {
        return;
    }

    // Only directly placed resources must fit simultaneously in the mutable pixel arena.
    loop {
        let total_px: u64 = candidates
            .iter()
            .filter(|c| c.placed)
            .map(|c| u64::from(c.target_w) * u64::from(c.target_h))
            .sum();
        if total_px <= MAX_PLACED_BITMAP_PIXELS {
            break;
        }
        let small_px: u64 = candidates
            .iter()
            .filter(|c| c.placed)
            .filter(|c| u64::from(c.target_w) * u64::from(c.target_h) <= 65_536)
            .map(|c| u64::from(c.target_w) * u64::from(c.target_h))
            .sum();
        let large_px = total_px.saturating_sub(small_px);
        if large_px == 0 {
            let factor = ((MAX_PLACED_BITMAP_PIXELS as f64) / (total_px as f64))
                .sqrt()
                .min(0.95);
            for c in candidates.iter_mut().filter(|c| c.placed) {
                c.target_w = ((f64::from(c.target_w) * factor).floor() as u32).max(1);
                c.target_h = ((f64::from(c.target_h) * factor).floor() as u32).max(1);
            }
        } else {
            let avail_large = MAX_PLACED_BITMAP_PIXELS.saturating_sub(small_px).max(1);
            let factor = ((avail_large as f64) / (large_px as f64)).sqrt().min(0.95);
            for c in candidates.iter_mut().filter(|c| c.placed) {
                if u64::from(c.target_w) * u64::from(c.target_h) > 65_536 {
                    c.target_w = ((f64::from(c.target_w) * factor).floor() as u32).max(1);
                    c.target_h = ((f64::from(c.target_h) * factor).floor() as u32).max(1);
                }
            }
        }
    }

    let raw_sum_all: usize = candidates.iter().map(|c| c.bytes.len()).sum();
    let must_compress_aggressively = raw_sum_all > MAX_TOTAL_IMAGE_RAW_BYTES;
    let mut used_raw_bytes = 0usize;
    let mut downscaled_count = 0usize;

    let candidate_count = candidates.len();
    for (idx, c) in candidates.into_iter().enumerate() {
        // Leave space for later images instead of letting the first large
        // bitmaps consume the whole archive allowance.
        let target_bytes = if must_compress_aggressively {
            MAX_TOTAL_IMAGE_RAW_BYTES.saturating_sub(used_raw_bytes) / (candidate_count - idx)
        } else {
            MAX_SINGLE_IMAGE_RAW_BYTES
        }
        .min(MAX_SINGLE_IMAGE_RAW_BYTES);
        let supported_native = matches!(
            c.format,
            ImageFormat::Png
                | ImageFormat::Jpeg
                | ImageFormat::WebP
                | ImageFormat::Gif
                | ImageFormat::Bmp
                | ImageFormat::Tiff
        );
        let needs_resize = c.target_w != c.orig_w || c.target_h != c.orig_h;
        let fits_untouched = supported_native
            && !needs_resize
            && c.bytes.len() <= MAX_SINGLE_IMAGE_RAW_BYTES
            && (!must_compress_aggressively || c.bytes.len() <= 128 * 1024)
            && used_raw_bytes + c.bytes.len() <= MAX_TOTAL_IMAGE_RAW_BYTES;

        let (final_bytes, media_type, ext, was_transcoded, dw, dh) = if fits_untouched {
            let (mt, ex) = match c.format {
                ImageFormat::Png => ("image/png", "png"),
                ImageFormat::Jpeg => ("image/jpeg", "jpg"),
                ImageFormat::WebP => ("image/webp", "webp"),
                ImageFormat::Gif => ("image/gif", "gif"),
                ImageFormat::Bmp => ("image/bmp", "bmp"),
                ImageFormat::Tiff => ("image/tiff", "tiff"),
                _ => ("image/png", "png"),
            };
            (c.bytes, mt, ex, false, c.orig_w, c.orig_h)
        } else {
            let Some((enc_bytes, mt, ex, out_w, out_h)) =
                decode_and_reencode_image(&c.bytes, c.format, c.target_w, c.target_h, target_bytes)
            else {
                ctx.report.warning(
                    "figma-corrupt-image-blob",
                    c.key.clone(),
                    format!(
                        "Figma image fill '{}' could not be decoded or transcoded; converted to placeholder shape.",
                        c.key
                    ),
                );
                continue;
            };
            (enc_bytes, mt, ex, true, out_w, out_h)
        };

        if final_bytes.len() > MAX_SINGLE_IMAGE_RAW_BYTES
            || used_raw_bytes + final_bytes.len() > 56 * 1024 * 1024
        {
            ctx.report.warning(
                "figma-image-skipped",
                c.key.clone(),
                format!("Skipped Figma image '{}' after aggregate project resource budget reached 56 MiB.", c.key),
            );
            continue;
        }

        let res_id = new_id("figimg");
        let short_ref: String = c
            .key
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .take(16)
            .collect();
        let rel_path = format!(
            "figma/images/{}_{}.{ext}",
            if short_ref.is_empty() {
                "img"
            } else {
                &short_ref
            },
            idx
        );
        let Ok(unit) = ResourceUnit::from_bytes(res_id.clone(), rel_path, media_type, &final_bytes)
        else {
            ctx.report.warning(
                "figma-image-skipped",
                c.key,
                "Figma image exceeded single-resource limits; converted to placeholder shape.",
            );
            continue;
        };
        used_raw_bytes += unit.byte_len();
        if was_transcoded {
            downscaled_count += 1;
        }
        ctx.project.resources.push(unit);
        ctx.image_resources.insert(c.key, (res_id, dw, dh));
    }

    if downscaled_count > 0 {
        ctx.report.warning(
            "figma-image-downscaled",
            doc.name.clone(),
            format!(
                "Downscaled or re-encoded {downscaled_count} oversized Figma bitmap asset(s) to fit NeoFlash's 4096px / 64 MiB resource limits."
            ),
        );
    }
}

pub(super) fn encode_fast_png(rgba: &image::RgbaImage) -> Option<Vec<u8>> {
    let (w, h) = rgba.dimensions();
    let mut out = Vec::new();
    let enc =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilterType::Adaptive);
    enc.write_image(rgba.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

pub(super) fn decode_and_reencode_image(
    bytes: &[u8],
    fmt: ImageFormat,
    mut tw: u32,
    mut th: u32,
    target_bytes: usize,
) -> Option<(Vec<u8>, &'static str, &'static str, u32, u32)> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), fmt);
    reader.limits(limits);
    let mut img: DynamicImage = reader.decode().ok()?;

    let (ow, oh) = img.dimensions();
    tw = tw.clamp(1, MAX_BITMAP_DIMENSION);
    th = th.clamp(1, MAX_BITMAP_DIMENSION);
    if (tw, th) != (ow, oh) {
        img = img.resize_exact(tw, th, image::imageops::FilterType::Triangle);
    }

    let rgba = img.to_rgba8();
    let has_alpha = rgba
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] < 255);
    let mut current = if has_alpha {
        DynamicImage::ImageRgba8(rgba)
    } else {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba).into_rgb8())
    };
    loop {
        let (w, h) = current.dimensions();
        let (out, media_type, ext) = if has_alpha {
            (encode_fast_png(current.as_rgba8()?)?, "image/png", "png")
        } else {
            let mut out = Vec::new();
            JpegEncoder::new_with_quality(&mut out, 82)
                .encode_image(&current)
                .ok()?;
            (out, "image/jpeg", "jpg")
        };
        let within_png_limit = !has_alpha || out.len() <= 2 * 1024 * 1024 || w.max(h) <= 512;
        if (within_png_limit && out.len() <= target_bytes) || w.max(h) <= 128 {
            return Some((out, media_type, ext, w, h));
        }
        current = current.resize_exact(
            (w / 2).max(1),
            (h / 2).max(1),
            image::imageops::FilterType::Triangle,
        );
    }
}

pub(super) fn compute_bitmap_fill_matrix(
    iw: u32,
    ih: u32,
    shape_w: f64,
    shape_h: f64,
    scale_mode: &str,
    image_transform: Option<[f64; 6]>,
    scaling_factor: Option<f64>,
) -> ([f64; 6], bool) {
    let bw = f64::from(iw.max(1));
    let bh = f64::from(ih.max(1));
    let sw = shape_w.max(1.0);
    let sh = shape_h.max(1.0);
    let repeat = scale_mode == "TILE";

    if matches!(scale_mode, "CROP" | "STRETCH")
        && let Some([m00, m01, m02, m10, m11, m12]) = image_transform
    {
        let det = m00 * m11 - m01 * m10;
        if det.is_finite() && det.abs() > 1e-9 {
            let inv00 = m11 / det;
            let inv01 = -m01 / det;
            let inv10 = -m10 / det;
            let inv11 = m00 / det;
            let tile_scale = if repeat {
                scaling_factor.unwrap_or(1.0).clamp(1e-4, 1e4)
            } else {
                1.0
            };
            let mat = [
                (sw * inv00 / bw) * tile_scale,
                (sh * inv10 / bw) * tile_scale,
                (sw * inv01 / bh) * tile_scale,
                (sh * inv11 / bh) * tile_scale,
                sw * (-inv00 * m02 - inv01 * m12),
                sh * (-inv10 * m02 - inv11 * m12),
            ];
            if mat.iter().all(|v| v.is_finite() && v.abs() <= 1e8) {
                return (mat, repeat);
            }
        }
    }

    match scale_mode {
        "TILE" => {
            let s = scaling_factor.unwrap_or(1.0).clamp(1e-4, 1e4);
            ([s, 0.0, 0.0, s, 0.0, 0.0], true)
        }
        "FIT" => {
            let s = (sw / bw).min(sh / bh).clamp(1e-6, 1e6);
            let tx = (sw - bw * s) * 0.5;
            let ty = (sh - bh * s) * 0.5;
            ([s, 0.0, 0.0, s, tx, ty], false)
        }
        _ => {
            let s = (sw / bw).max(sh / bh).clamp(1e-6, 1e6);
            let tx = (sw - bw * s) * 0.5;
            let ty = (sh - bh * s) * 0.5;
            ([s, 0.0, 0.0, s, tx, ty], false)
        }
    }
}

pub(super) fn has_unequal_border_weights(node: &FigmaNode) -> bool {
    let Some([bt, br, bb, bl]) = node.border_weights else {
        return false;
    };
    if node.strokes.is_empty() || (bt <= 0.0 && br <= 0.0 && bb <= 0.0 && bl <= 0.0) {
        return false;
    }
    (br - bt).abs() > 1e-4 || (bb - bt).abs() > 1e-4 || (bl - bt).abs() > 1e-4
}

pub(super) fn build_independent_border_elements(
    node: &FigmaNode,
    base_tf: Transform,
    stroke_solid: Color,
    stroke_grad: Option<GradientPaint>,
    blend_mode: BlendMode,
) -> Vec<Element> {
    let mut out = Vec::new();
    let Some([bt, br, bb, bl]) = node.border_weights else {
        return out;
    };
    let w = node.width.clamp(1.0, 32_768.0);
    let h = node.height.clamp(1.0, 32_768.0);
    let sides = [
        ("Top Border", bt, [0.0, 0.0], [w, 0.0]),
        ("Right Border", br, [w, 0.0], [w, h]),
        ("Bottom Border", bb, [0.0, h], [w, h]),
        ("Left Border", bl, [0.0, 0.0], [0.0, h]),
    ];
    let mut tf = base_tf;
    tf.primitive = None;
    for (label, sw, p0, p1) in sides {
        if !sw.is_finite() || sw <= 0.0 {
            continue;
        }
        let width = sw.clamp(0.1, 256.0);
        let cmds = vec![
            PathCommand::MoveTo { x: p0[0], y: p0[1] },
            PathCommand::LineTo { x: p1[0], y: p1[1] },
        ];
        let kind = if let Some(ref sg) = stroke_grad {
            ElementKind::PaintedPath {
                commands: cmds,
                fill_rule: FillRule::NonZero,
                fill: [0, 0, 0, 0],
                stroke: stroke_solid,
                fill_gradient: None,
                stroke_gradient: Some(sg.clone()),
                stroke_width: width,
            }
        } else {
            ElementKind::Path {
                commands: cmds,
                fill_rule: FillRule::NonZero,
                fill: [0, 0, 0, 0],
                stroke: stroke_solid,
                stroke_width: width,
            }
        };
        out.push(Element {
            id: new_id("el"),
            name: label.into(),
            transform: tf,
            kind,
            visible: node.visible,
            blend_mode,
            ..Element::default()
        });
    }
    out
}

pub(super) fn hash_instance_overrides(
    comp_id: &str,
    instance: &FigmaNode,
    resizes_layout_master: bool,
) -> u64 {
    let overrides = &instance.symbol_overrides;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    comp_id.hash(&mut h);
    resizes_layout_master.hash(&mut h);
    if !instance.instance_text_layouts.is_empty() || resizes_layout_master {
        instance.width.to_bits().hash(&mut h);
        instance.height.to_bits().hash(&mut h);
        for layout in &instance.instance_text_layouts {
            layout.id.hash(&mut h);
            layout.size.map(|s| s.map(f64::to_bits)).hash(&mut h);
            layout.transform.map(|s| s.map(f64::to_bits)).hash(&mut h);
        }
    }
    overrides.len().hash(&mut h);
    for ov in overrides {
        ov.guid_path.hash(&mut h);
        ov.visible.hash(&mut h);
        ov.text_auto_resize.hash(&mut h);
        ov.font_size.map(f64::to_bits).hash(&mut h);
        if let Some(op) = ov.opacity {
            ((op * 1000.0).round() as i32).hash(&mut h);
        } else {
            (-1i32).hash(&mut h);
        }
        ov.characters.hash(&mut h);
        ov.text_style_ids.hash(&mut h);
        ov.text_style_overrides.len().hash(&mut h);
        for (sid, st) in &ov.text_style_overrides {
            sid.hash(&mut h);
            st.font_family.hash(&mut h);
            st.font_size.map(f64::to_bits).hash(&mut h);
            st.bold.hash(&mut h);
            st.italic.hash(&mut h);
            st.underline.hash(&mut h);
            st.strikethrough.hash(&mut h);
            st.fill_color.hash(&mut h);
            st.letter_spacing.map(f64::to_bits).hash(&mut h);
            st.line_height.map(f64::to_bits).hash(&mut h);
        }
        ov.overridden_symbol_id.hash(&mut h);
        for plist in [&ov.fills, &ov.strokes] {
            if let Some(list) = plist {
                list.len().hash(&mut h);
                for p in list {
                    match p {
                        FigmaPaint::Solid { color } => {
                            1u8.hash(&mut h);
                            color.hash(&mut h);
                        }
                        FigmaPaint::Gradient {
                            kind,
                            stops,
                            uv_transform,
                        } => {
                            2u8.hash(&mut h);
                            kind.hash(&mut h);
                            uv_transform.map(|m| m.map(f64::to_bits)).hash(&mut h);
                            for s in stops {
                                s.ratio.hash(&mut h);
                                s.color.hash(&mut h);
                            }
                        }
                        FigmaPaint::Image {
                            image_ref,
                            scale_mode,
                            image_transform,
                            scaling_factor,
                            ..
                        } => {
                            3u8.hash(&mut h);
                            image_ref.hash(&mut h);
                            scale_mode.hash(&mut h);
                            image_transform.map(|m| m.map(f64::to_bits)).hash(&mut h);
                            scaling_factor.map(f64::to_bits).hash(&mut h);
                        }
                    }
                }
            } else {
                usize::MAX.hash(&mut h);
            }
        }
    }
    h.finish()
}

pub(super) fn guid_matches_target(node_id: &str, target_guid: &str) -> bool {
    if node_id == target_guid {
        return true;
    }
    if let (Some((_, nl)), Some((_, tl))) = (node_id.split_once(':'), target_guid.split_once(':'))
        && nl == tl
        && node_id.starts_with("0:") != target_guid.starts_with("0:")
    {
        return true;
    }
    false
}

/// Derived text geometry is in the resized instance's coordinate system. The instance
/// itself still scales its shared master, so undo that scale on each matched text child.
pub(super) fn apply_instance_text_layouts(master: &mut FigmaNode, instance: &FigmaNode) -> bool {
    if instance.instance_text_layouts.is_empty() {
        return false;
    }
    let scale = if master.width > 1e-3
        && master.height > 1e-3
        && instance.width > 1e-3
        && instance.height > 1e-3
        && ((instance.width - master.width).abs() > 0.25
            || (instance.height - master.height).abs() > 0.25)
    {
        [
            master.width / instance.width,
            master.height / instance.height,
        ]
    } else {
        [1.0, 1.0]
    };
    let mut changed = false;
    for layout in &instance.instance_text_layouts {
        let Some(child) = master
            .children
            .iter_mut()
            .find(|child| child.text.is_some() && guid_matches_target(&child.id, &layout.id))
        else {
            continue;
        };
        let [w, h] = layout.size.unwrap_or([child.width, child.height]);
        let source = child
            .relative_transform
            .unwrap_or([1., 0., 0., 1., child.x, child.y]);
        let [a, b, c, d, x, y] = layout.transform.unwrap_or(source);
        let m = [
            a * scale[0],
            b * scale[1],
            c * scale[0],
            d * scale[1],
            x * scale[0],
            y * scale[1],
        ];
        if w != child.width || h != child.height || m != source {
            child.width = w;
            child.height = h;
            child.x = m[4];
            child.y = m[5];
            child.relative_transform = Some(m);
            changed = true;
        }
    }
    changed
}

pub(super) fn apply_override_at_path(
    node: &mut FigmaNode,
    path: &[String],
    ov: &FigmaSymbolOverride,
    remeasure_overridden_text: bool,
) -> bool {
    if path.is_empty() {
        return false;
    }
    let mut applied = false;
    for child in &mut node.children {
        if guid_matches_target(&child.id, &path[0]) {
            if path.len() == 1 {
                let mut text_metrics_dirty = false;
                if let Some(txt) = &mut child.text {
                    if let Some(mode) = &ov.text_auto_resize {
                        if &txt.auto_resize != mode {
                            text_metrics_dirty = true;
                        }
                        txt.auto_resize.clone_from(mode);
                    }
                    if let Some(size) = ov.font_size {
                        if (txt.font_size - size).abs() > 1e-4 {
                            text_metrics_dirty = true;
                        }
                        txt.font_size = size;
                    }
                }
                if let Some(vis) = ov.visible {
                    child.visible = vis;
                }
                if let Some(op) = ov.opacity {
                    child.opacity = op;
                }
                if let Some(txt) = &mut child.text {
                    let chars_changed = if let Some(chars) = &ov.characters {
                        let changed = &txt.characters != chars;
                        txt.characters.clone_from(chars);
                        changed
                    } else {
                        false
                    };
                    text_metrics_dirty |= chars_changed;
                    if let Some(char_ids) = &ov.text_style_ids {
                        let override_map: HashMap<u64, FigmaTextStyleOverride> =
                            ov.text_style_overrides.iter().cloned().collect();
                        txt.style_runs = super::kiwi::build_text_style_runs(
                            &txt.characters,
                            char_ids,
                            &override_map,
                        );
                    } else if chars_changed {
                        txt.style_runs.clear();
                    }
                }
                if remeasure_overridden_text
                    && text_metrics_dirty
                    && let Some(td) = &child.text
                    && matches!(td.auto_resize.as_str(), "WIDTH_AND_HEIGHT" | "HEIGHT")
                {
                    child.auto_layout.has_explicit_size = false;
                }
                if let Some(fills) = &ov.fills {
                    child.fills.clone_from(fills);
                }
                if let Some(strokes) = &ov.strokes {
                    child.strokes.clone_from(strokes);
                }
                if let Some(sym_id) = &ov.overridden_symbol_id {
                    child.component_id = Some(sym_id.clone());
                }
                applied = true;
            } else if apply_override_at_path(child, &path[1..], ov, remeasure_overridden_text) {
                applied = true;
            }
        } else if path.len() == 1
            && apply_override_at_path(child, path, ov, remeasure_overridden_text)
        {
            applied = true;
        }
    }
    applied
}

pub(super) fn sanitize_font_family(raw: &str) -> String {
    let s: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>()
        .trim()
        .to_owned();
    if s.is_empty() { "Inter".into() } else { s }
}

pub(super) fn sanitize_symbol_name(raw: &str) -> String {
    let s: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect::<String>()
        .trim()
        .to_owned();
    if s.is_empty() {
        "Figma Symbol".into()
    } else {
        s
    }
}

pub(super) fn sanitize_layer_name(raw: &str) -> String {
    let s: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>()
        .trim()
        .to_owned();
    if s.is_empty() { "Layer".into() } else { s }
}

pub(super) fn sanitize_element_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(super) fn sanitize_instance_name(raw: &str) -> String {
    let mut s = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            s.push(ch);
        } else if (ch == ' ' || ch == '-') && !s.ends_with('_') && !s.is_empty() {
            s.push('_');
        }
    }
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() {
        String::new()
    } else if trimmed.as_bytes()[0].is_ascii_digit() {
        format!("_{trimmed}")
    } else {
        trimmed.chars().take(64).collect()
    }
}

pub(super) fn build_figma_gradient_paint(
    kind: GradientKind,
    stops: &[GradientStop],
    uv_transform: Option<[f64; 6]>,
    width: f64,
    height: f64,
) -> Option<GradientPaint> {
    let mut sorted = stops.to_vec();
    sorted.sort_by_key(|st| st.ratio);
    sorted.truncate(15);
    if sorted.len() < 2 {
        return None;
    }
    let matrix = figma_uv_transform_to_flash_gradient_matrix(uv_transform, width, height);
    let paint = GradientPaint {
        kind,
        matrix,
        stops: sorted,
        focal_point_ratio: 0.0,
        ..Default::default()
    };
    if paint.validate().is_ok() {
        return Some(paint);
    }
    let fallback = GradientPaint {
        kind,
        matrix: figma_uv_transform_to_flash_gradient_matrix(None, width, height),
        ..paint
    };
    fallback.validate().ok().map(|()| fallback)
}

pub(super) fn lerp_rgba_stop(c0: Color, c1: Color, t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| {
        (f64::from(c0[i]) + (f64::from(c1[i]) - f64::from(c0[i])) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    })
}

pub(super) fn sample_sorted_stops(sorted: &[(f64, Color)], t: f64) -> Color {
    if sorted.is_empty() {
        return [0, 0, 0, 255];
    }
    let t = t.clamp(0.0, 1.0);
    if t <= sorted[0].0 {
        return sorted[0].1;
    }
    if t >= sorted[sorted.len() - 1].0 {
        return sorted[sorted.len() - 1].1;
    }
    for pair in sorted.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t <= t1 {
            let span = t1 - t0;
            if span <= 1e-9 {
                return c1;
            }
            return lerp_rgba_stop(c0, c1, (t - t0) / span);
        }
    }
    sorted[sorted.len() - 1].1
}

/// Convert a Figma `GRADIENT_DIAMOND` or `GRADIENT_ANGULAR` paint into a true scalable
/// [`VectorMeshPaint`] in local element coordinates without generating any bitmap resource.
pub(super) fn build_figma_mesh_paint(
    kind: FigmaGradientKind,
    stops: &[GradientStop],
    uv_transform: Option<[f64; 6]>,
    width: f64,
    height: f64,
    commands: &[PathCommand],
) -> Option<VectorMeshPaint> {
    if stops.len() < 2 {
        return None;
    }
    let mut norm_stops: Vec<(f64, Color)> = stops
        .iter()
        .map(|s| ((f64::from(s.ratio) / 255.0).clamp(0.0, 1.0), s.color))
        .collect();
    norm_stops.sort_by(|a, b| a.0.total_cmp(&b.0));

    let sw = if width.is_finite() {
        width.clamp(1.0, 1e6)
    } else {
        100.0
    };
    let sh = if height.is_finite() {
        height.clamp(1.0, 1e6)
    } else {
        100.0
    };
    let raw_m = uv_transform.unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let det = raw_m[0] * raw_m[4] - raw_m[1] * raw_m[3];
    let [
        m00,
        m01,
        m02,
        m10,
        m11,
        m12,
        inv00,
        inv01,
        inv02,
        inv10,
        inv11,
        inv12,
    ] = if det.is_finite() && det.abs() > 1e-9 {
        let i00 = raw_m[4] / det;
        let i01 = -raw_m[1] / det;
        let i02 = -(i00 * raw_m[2] + i01 * raw_m[5]);
        let i10 = -raw_m[3] / det;
        let i11 = raw_m[0] / det;
        let i12 = -(i10 * raw_m[2] + i11 * raw_m[5]);
        [
            raw_m[0], raw_m[1], raw_m[2], raw_m[3], raw_m[4], raw_m[5], i00, i01, i02, i10, i11,
            i12,
        ]
    } else {
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
    };

    // Map canonical gradient space `(u, v)` (`[-1, 1]` around center `(gx, gy) = (0.5, 0.5)`)
    // into element-local coordinates `[lx, ly]`.
    let uv_to_local = |u: f64, v: f64| -> [f64; 2] {
        let gx = 0.5 + 0.5 * u;
        let gy = 0.5 + 0.5 * v;
        let sx = inv00 * gx + inv01 * gy + inv02;
        let sy = inv10 * gx + inv11 * gy + inv12;
        [(sw * sx).clamp(-1e6, 1e6), (sh * sy).clamp(-1e6, 1e6)]
    };

    // Measure local contour bounds so the outer pad ring covers 100% of the vector shape.
    let (mut bx0, mut by0, mut bx1, mut by1) = (0.0_f64, 0.0_f64, sw, sh);
    if let Ok(Some(pb)) = path_bounds(commands) {
        bx0 = bx0.min(pb.x_min);
        by0 = by0.min(pb.y_min);
        bx1 = bx1.max(pb.x_max);
        by1 = by1.max(pb.y_max);
    }
    let local_to_uv = |lx: f64, ly: f64| -> [f64; 2] {
        let sx = lx / sw;
        let sy = ly / sh;
        let gx = m00 * sx + m01 * sy + m02;
        let gy = m10 * sx + m11 * sy + m12;
        [2.0 * (gx - 0.5), 2.0 * (gy - 0.5)]
    };

    let mut max_manhattan = 1.0_f64;
    let mut max_hypot = 1.0_f64;
    for (cx, cy) in [(bx0, by0), (bx1, by0), (bx1, by1), (bx0, by1)] {
        let [cu, cv] = local_to_uv(cx, cy);
        if cu.is_finite() && cv.is_finite() {
            max_manhattan = max_manhattan.max(cu.abs() + cv.abs());
            max_hypot = max_hypot.max(cu.hypot(cv));
        }
    }

    let mut triangles = Vec::new();
    match kind {
        FigmaGradientKind::Diamond => {
            // Build ordered `(d_inner, c_inner, d_outer, c_outer)` Manhattan-distance bands.
            let mut ring_knots: Vec<(f64, Color)> = Vec::with_capacity(norm_stops.len() + 3);
            ring_knots.push((0.0, norm_stops[0].1));
            for &(pos, col) in &norm_stops {
                if let Some(last) = ring_knots.last()
                    && (pos - last.0).abs() <= 1e-6
                {
                    if ring_knots.len() == 1 {
                        ring_knots[0].1 = col;
                    } else {
                        ring_knots.push((pos, col));
                    }
                } else {
                    ring_knots.push((pos, col));
                }
            }
            let last_col = norm_stops[norm_stops.len() - 1].1;
            if ring_knots.last().is_some_and(|&(d, _)| d < 1.0 - 1e-6) {
                ring_knots.push((1.0, last_col));
            }
            let outer_d = (max_manhattan * 1.08).clamp(1.25, 1e4);
            ring_knots.push((outer_d, last_col));

            let dirs: [[f64; 2]; 4] = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]];
            let center_pt = uv_to_local(0.0, 0.0);
            for q in 0..4 {
                let d_a = dirs[q];
                let d_b = dirs[(q + 1) % 4];
                for band in ring_knots.windows(2) {
                    let (r0, c0) = band[0];
                    let (r1, c1) = band[1];
                    if r1 - r0 <= 1e-6 {
                        continue;
                    }
                    let a1 = uv_to_local(d_a[0] * r1, d_a[1] * r1);
                    let b1 = uv_to_local(d_b[0] * r1, d_b[1] * r1);
                    if r0 <= 1e-6 {
                        triangles.push(VectorMeshTriangle {
                            points: [center_pt, a1, b1],
                            colors: [c0, c1, c1],
                        });
                    } else {
                        let a0 = uv_to_local(d_a[0] * r0, d_a[1] * r0);
                        let b0 = uv_to_local(d_b[0] * r0, d_b[1] * r0);
                        triangles.push(VectorMeshTriangle {
                            points: [a0, a1, b1],
                            colors: [c0, c1, c1],
                        });
                        triangles.push(VectorMeshTriangle {
                            points: [a0, b1, b0],
                            colors: [c0, c1, c0],
                        });
                    }
                }
            }
        }
        FigmaGradientKind::Angular => {
            const BASE_WEDGES: usize = 24;
            let mut angles_t: Vec<f64> = (0..=BASE_WEDGES)
                .map(|i| (i as f64) / (BASE_WEDGES as f64))
                .collect();
            for &(pos, _) in &norm_stops {
                angles_t.push(pos.clamp(0.0, 1.0));
            }
            angles_t.sort_by(|a, b| a.total_cmp(b));
            let mut unique_t: Vec<f64> = Vec::with_capacity(angles_t.len());
            for t in angles_t {
                if unique_t.last().is_none_or(|&prev| (t - prev).abs() > 1e-5) {
                    unique_t.push(t);
                }
            }
            if unique_t.len() < 2 {
                unique_t = vec![0.0, 1.0];
            }

            // Average center colour for the tiny inner origin cap (`r in 0..0.02`).
            let mut sum = [0u64; 4];
            for k in 0..BASE_WEDGES {
                let c = sample_sorted_stops(&norm_stops, ((k as f64) + 0.5) / (BASE_WEDGES as f64));
                for ch in 0..4 {
                    sum[ch] += u64::from(c[ch]);
                }
            }
            let center_col: Color =
                std::array::from_fn(|ch| (sum[ch] / (BASE_WEDGES as u64)) as u8);
            let center_pt = uv_to_local(0.0, 0.0);

            let outer_r = (max_hypot * 1.15).clamp(1.5, 1e4);
            let radii = [0.02_f64, 0.35, 1.0, outer_r];

            for pair in unique_t.windows(2) {
                let t0 = pair[0];
                let t1 = pair[1];
                if t1 - t0 <= 1e-6 {
                    continue;
                }
                let c0 = sample_sorted_stops(&norm_stops, (t0 + 1e-7).min(t1));
                let c1 = sample_sorted_stops(&norm_stops, (t1 - 1e-7).max(t0));
                let ang0 = t0 * std::f64::consts::TAU;
                let ang1 = t1 * std::f64::consts::TAU;
                let (s0, cos0) = ang0.sin_cos();
                let (s1, cos1) = ang1.sin_cos();

                let p_cap0 = uv_to_local(radii[0] * cos0, radii[0] * s0);
                let p_cap1 = uv_to_local(radii[0] * cos1, radii[0] * s1);
                triangles.push(VectorMeshTriangle {
                    points: [center_pt, p_cap0, p_cap1],
                    colors: [center_col, c0, c1],
                });

                for rw in radii.windows(2) {
                    let r_in = rw[0];
                    let r_out = rw[1];
                    if r_out <= r_in {
                        continue;
                    }
                    let q00 = uv_to_local(r_in * cos0, r_in * s0);
                    let q10 = uv_to_local(r_out * cos0, r_out * s0);
                    let q11 = uv_to_local(r_out * cos1, r_out * s1);
                    let q01 = uv_to_local(r_in * cos1, r_in * s1);
                    triangles.push(VectorMeshTriangle {
                        points: [q00, q10, q11],
                        colors: [c0, c0, c1],
                    });
                    triangles.push(VectorMeshTriangle {
                        points: [q00, q11, q01],
                        colors: [c0, c1, c1],
                    });
                }
            }
        }
        FigmaGradientKind::Linear | FigmaGradientKind::Radial => return None,
    }

    let mesh = VectorMeshPaint {
        patches: Vec::new(),
        triangles,
        linear_rgb: false,
    };
    mesh.validate().ok().map(|()| mesh)
}

// ============================================================================
// Recursive Figma Auto Layout & Constraint Reflow Engine (`T-501`)
// ============================================================================

pub(super) fn clamp_opt_dim(val: f64, min_v: Option<f64>, max_v: Option<f64>) -> f64 {
    let mut out = if val.is_finite() {
        val.clamp(0.0, 1e7)
    } else {
        0.0
    };
    if let Some(lo) = min_v.filter(|v| v.is_finite() && *v >= 0.0) {
        out = out.max(lo.min(1e7));
    }
    if let Some(hi) = max_v.filter(|v| v.is_finite() && *v >= 0.0) {
        let eff_hi = match min_v.filter(|v| v.is_finite() && *v >= 0.0) {
            Some(lo) => hi.max(lo).min(1e7),
            None => hi.min(1e7),
        };
        out = out.min(eff_hi);
    }
    out
}

pub(super) fn estimate_char_advance_em(ch: char) -> f64 {
    match ch {
        ' ' => 0.28,
        'i' | 'l' | 'I' | 'j' | '!' | '.' | ',' | ':' | ';' | '\'' | '|' => 0.28,
        't' | 'f' | 'r' | '1' | '(' | ')' | '[' | ']' | '-' => 0.36,
        'm' | 'w' => 0.80,
        'M' | 'W' | '@' | '%' => 0.86,
        'A'..='Z' => 0.64,
        '0'..='9' => 0.56,
        c if (c as u32) >= 0x2E80 => 1.0,
        _ => 0.53,
    }
}

pub(super) fn measure_figma_text_line(line: &str, td: &FigmaTextData) -> f64 {
    let fs = td.font_size.clamp(1.0, 1024.0);
    let weight_scale = if td.bold { 1.06 } else { 1.0 };
    let ls = td.letter_spacing.clamp(-60.0, 60.0);
    let mut width = 0.0;
    let mut count = 0usize;
    for ch in line.chars() {
        width += estimate_char_advance_em(ch) * fs * weight_scale;
        count += 1;
    }
    if count > 1 {
        width += (count - 1) as f64 * ls;
    }
    width.max(0.0)
}

pub(super) fn measure_figma_text_intrinsic(
    td: &FigmaTextData,
    constrained_width: Option<f64>,
) -> (f64, f64) {
    let fs = td.font_size.clamp(1.0, 1024.0);
    let line_adv = td
        .line_height
        .filter(|lh| lh.is_finite() && *lh > 0.0)
        .unwrap_or_else(|| (fs * 1.2).ceil())
        .max(1.0);
    let norm = neoflash_core::normalize_text(&td.characters);
    if norm.is_empty() {
        return (constrained_width.unwrap_or(1.0).max(1.0), line_adv);
    }

    if let Some(max_w) = constrained_width {
        let cap_w = max_w.max(fs * 0.6).max(1.0);
        let space_w = (0.28 * fs * if td.bold { 1.06 } else { 1.0 } + td.letter_spacing).max(1.0);
        let mut total_lines = 0usize;
        for para in norm.split('\n') {
            if para.is_empty() {
                total_lines += 1;
                continue;
            }
            let mut cur_w = 0.0;
            let mut any_word = false;
            for word in para.split(' ') {
                let ww = measure_figma_text_line(word, td);
                if !any_word {
                    cur_w = ww;
                    any_word = true;
                    if ww > cap_w && word.chars().count() > 1 {
                        let extra = ((ww / cap_w).ceil() as usize).saturating_sub(1);
                        total_lines += extra;
                        cur_w = ww % cap_w;
                    }
                } else if cur_w + space_w + ww <= cap_w + 1e-3 {
                    cur_w += space_w + ww;
                } else {
                    total_lines += 1;
                    cur_w = ww;
                    if ww > cap_w && word.chars().count() > 1 {
                        let extra = ((ww / cap_w).ceil() as usize).saturating_sub(1);
                        total_lines += extra;
                        cur_w = ww % cap_w;
                    }
                }
            }
            total_lines += 1;
        }
        let h = (total_lines.max(1) as f64 * line_adv).ceil().max(1.0);
        return (max_w.max(1.0), h);
    }

    let mut max_line_w = 1.0_f64;
    let mut lines = 0usize;
    for para in norm.split('\n') {
        max_line_w = max_line_w.max(measure_figma_text_line(para, td).ceil());
        lines += 1;
    }
    let h = (lines.max(1) as f64 * line_adv).ceil().max(1.0);
    (max_line_w.max(1.0), h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reencoding_reserves_bytes_for_later_images_and_preserves_alpha() {
        for alpha in [128, 255] {
            let rgba = image::RgbaImage::from_fn(512, 512, |x, y| {
                image::Rgba([(x * y) as u8, (x ^ y) as u8, (x + 3 * y) as u8, alpha])
            });
            let png = encode_fast_png(&rgba).unwrap();
            let (encoded, _, _, w, h) =
                decode_and_reencode_image(&png, ImageFormat::Png, 512, 512, 64 * 1024).unwrap();
            assert!(encoded.len() <= 64 * 1024);
            assert!(w < 512 && h == w);
            let restored = image::load_from_memory(&encoded).unwrap();
            assert_eq!(restored.dimensions(), (w, h));
            assert_eq!(restored.get_pixel(0, 0)[3], alpha);
        }
    }
}
