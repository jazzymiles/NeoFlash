//! Image, font, and precomposition asset staging and raster transcoding for Lottie export.

use super::{LottieBuilder, LottieImageFormat, LottieNoteKind, round4, sanitize_id};
use crate::ExportError;
use base64::Engine as _;
use image::{ExtendedColorType, ImageEncoder as _};
use neoflash_core::{
    BitmapCompression, Color, Keyframe, Layer, LayerRole, SymbolKind, Timeline,
    sample_layer_in_at_fps,
};
use serde_json::json;

#[derive(Clone, Debug)]
pub(super) struct ExternalImageFile {
    pub(super) relative_path: String,
    pub(super) bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DetectedRaster {
    Png,
    Jpeg,
    Webp,
    Gif,
    Other,
}

pub(super) fn detect_raster_magic(bytes: &[u8]) -> DetectedRaster {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        DetectedRaster::Png
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        DetectedRaster::Jpeg
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        DetectedRaster::Webp
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        DetectedRaster::Gif
    } else {
        DetectedRaster::Other
    }
}

fn encode_png_rgba(img: &neoflash_core::DecodedImage) -> Result<Vec<u8>, ExportError> {
    crate::bitmap_encode::encode_rgba_png(&img.rgba, img.width, img.height)
}

fn encode_webp_rgba(img: &neoflash_core::DecodedImage) -> Result<Vec<u8>, ExportError> {
    crate::bitmap_encode::encode_rgba_webp_lossless(&img.rgba, img.width, img.height)
}

fn encode_jpeg_composited(
    img: &neoflash_core::DecodedImage,
    bg: Color,
    quality: u8,
) -> Result<(Vec<u8>, bool), ExportError> {
    let has_alpha = img.rgba.as_chunks::<4>().0.iter().any(|px| px[3] < 255);
    let mut rgb = Vec::with_capacity((img.width as usize) * (img.height as usize) * 3);
    for px in img.rgba.as_chunks::<4>().0 {
        let a = px[3] as u16;
        let inv = 255 - a;
        rgb.push(((px[0] as u16 * a + bg[0] as u16 * inv + 127) / 255) as u8);
        rgb.push(((px[1] as u16 * a + bg[1] as u16 * inv + 127) / 255) as u8);
        rgb.push(((px[2] as u16 * a + bg[2] as u16 * inv + 127) / 255) as u8);
    }
    let mut buf = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100))
        .write_image(&rgb, img.width, img.height, ExtendedColorType::Rgb8)
        .map_err(|e| ExportError::Options(format!("Failed to encode JPEG bitmap: {e}")))?;
    Ok((buf, has_alpha))
}

fn build_lottie_audio_level(
    sound: &neoflash_core::FrameSound,
    ip: f64,
    op: f64,
) -> serde_json::Value {
    let mut pts = sound.envelope_points();
    if pts.is_empty() {
        return json!({"a": 0, "k": [100.0, 100.0]});
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let to_lr = |p: &[f64; 3]| -> [f64; 2] {
        [round4(p[1].max(0.0) * 100.0), round4(p[2].max(0.0) * 100.0)]
    };
    let span = (op - ip).max(0.0);
    let mut keyframes: Vec<(f64, [f64; 2])> = Vec::with_capacity(pts.len() + 2);

    let first_pos = pts[0][0].clamp(0.0, 1.0);
    if first_pos > 1e-6 {
        keyframes.push((round4(ip), to_lr(&pts[0])));
    }
    for p in &pts {
        let mut t = round4(ip + p[0].clamp(0.0, 1.0) * span);
        let lr = to_lr(p);
        if let Some(last) = keyframes.last_mut()
            && t <= last.0 + 1e-4
        {
            if last.1 == lr {
                continue;
            }
            let nudged = round4(last.0 + 0.001);
            if nudged < op {
                t = nudged;
            } else {
                last.1 = lr;
                continue;
            }
        }
        keyframes.push((t, lr));
    }
    if let Some(last_pt) = pts.last()
        && last_pt[0].clamp(0.0, 1.0) < 1.0 - 1e-6
    {
        let t_end = round4(op);
        if keyframes.last().is_none_or(|last| t_end > last.0 + 1e-4) {
            keyframes.push((t_end, to_lr(last_pt)));
        }
    }

    let varies = keyframes.windows(2).any(|w| w[0].1 != w[1].1);
    let explicit_multi = sound.envelope.as_ref().is_some_and(|env| env.len() >= 2)
        || (sound.effect == neoflash_core::SoundEffect::Custom && keyframes.len() >= 2);
    if keyframes.len() < 2 || (!varies && !explicit_multi) {
        let lr = keyframes.first().map(|k| k.1).unwrap_or([100.0, 100.0]);
        return json!({"a": 0, "k": lr});
    }

    let kfs: Vec<serde_json::Value> = keyframes
        .iter()
        .enumerate()
        .map(|(idx, (t, lr))| {
            if idx + 1 < keyframes.len() {
                let next_lr = keyframes[idx + 1].1;
                json!({
                    "t": *t,
                    "s": lr,
                    "e": next_lr,
                    "o": {"x": [0.0, 0.0], "y": [0.0, 0.0]},
                    "i": {"x": [1.0, 1.0], "y": [1.0, 1.0]}
                })
            } else {
                json!({
                    "t": *t,
                    "s": lr
                })
            }
        })
        .collect();
    json!({"a": 1, "k": kfs})
}

impl<'a> LottieBuilder<'a> {
    pub(super) fn alloc_unique_asset_id(&mut self, prefix: &str, raw: &str) -> String {
        let slug = sanitize_id(raw);
        let base = if slug.is_empty() {
            format!("{prefix}asset")
        } else {
            format!("{prefix}{slug}")
        };
        if !self
            .used_asset_ids
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&base))
        {
            self.used_asset_ids.insert(base.clone());
            return base;
        }
        let mut suffix = 2u32;
        loop {
            let candidate = format!("{base}_{suffix}");
            if !self
                .used_asset_ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&candidate))
            {
                self.used_asset_ids.insert(candidate.clone());
                return candidate;
            }
            suffix += 1;
        }
    }

    pub(super) fn register_font(&mut self, family: &str, bold: bool, italic: bool) -> String {
        let clean_family = if family.trim().is_empty() {
            "sans-serif"
        } else {
            family.trim()
        };
        let style = match (bold, italic) {
            (true, true) => "Bold Italic",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (false, false) => "Regular",
        };
        let f_name = if bold || italic {
            format!("{clean_family}-{}", style.replace(' ', ""))
        } else {
            clean_family.to_owned()
        };
        self.fonts.entry(f_name.clone()).or_insert_with(|| {
            json!({
                "fName": f_name,
                "fFamily": clean_family,
                "fStyle": style,
                "ascent": 75.0
            })
        });
        f_name
    }

    pub(super) fn stream_audio_layer(
        &mut self,
        layer: &Layer,
        key: &Keyframe,
        frame_count: u32,
        index: u32,
    ) -> Option<serde_json::Value> {
        let sound = key.sound.as_ref()?;
        if self.options.player != super::LottieTargetPlayer::LottieWeb
            || sound.sync != neoflash_core::SoundSync::Stream
            || sound.loop_forever
            || sound.loops > 1
        {
            return None;
        }
        let unit = self.project.resource(&sound.resource)?;
        if unit.data_base64.is_empty() {
            return None;
        }
        let canonical_mime = if unit.media_type.eq_ignore_ascii_case("audio/wav")
            || unit.media_type.eq_ignore_ascii_case("audio/x-wav")
        {
            "audio/wav"
        } else if unit.media_type.eq_ignore_ascii_case("audio/mpeg")
            || unit.media_type.eq_ignore_ascii_case("audio/mp3")
        {
            "audio/mpeg"
        } else {
            return None;
        };
        let id = if let Some(id) = self.audio_ids.get(&unit.id) {
            id.clone()
        } else {
            let id = self.alloc_unique_asset_id("audio_", &unit.id);
            self.assets.push(json!({"id":id,"t":2,"e":1,"u":"","p":format!("data:{canonical_mime};base64,{}",unit.data_base64)}));
            self.audio_ids.insert(unit.id.clone(), id.clone());
            id
        };
        let source_fps = self.source_fps.max(1.0);
        let from = sound.in_point.unwrap_or(0.);
        let end = f64::from(neoflash_core::sound_span_end(layer, key, frame_count));
        let op = sound.out_point.map_or(end, |to| {
            end.min(f64::from(key.frame) + (to - from).max(0.0) * source_fps)
        });
        // An explicit media clock also keeps lottie-web rendering audio-only compositions.
        let to = from + (op - f64::from(key.frame)).max(0.0) / source_fps;
        let lv = build_lottie_audio_level(sound, f64::from(key.frame), op);
        Some(json!({
            "ty":6, "ind":index, "refId":id, "nm":layer.name, "ip":key.frame, "op":op, "st":key.frame,
            "sr":1, "au":{"lv":lv},
            "tm":{"a":1,"k":[
                {"t":key.frame,"s":[from],"e":[to],"o":{"x":[0.0],"y":[0.0]},"i":{"x":[1.0],"y":[1.0]}},
                {"t":op,"s":[to]}
            ]}
        }))
    }

    pub(super) fn ensure_image_asset(
        &mut self,
        resource_id: &str,
        fallback_w: u32,
        fallback_h: u32,
        symbol_id: Option<&str>,
        layer_id: Option<&str>,
        frame: Option<u32>,
    ) -> Result<Option<String>, ExportError> {
        self.check_cancelled()?;
        if let Some(cached) = self.image_id_by_resource.get(resource_id) {
            return Ok(cached.clone());
        }

        let Some(unit) = self.project.resources.iter().find(|r| r.id == resource_id) else {
            self.add_note_coded(
                LottieNoteKind::Missing,
                Some("LOTTIE_MISSING_BITMAP_RESOURCE"),
                format!("Resource '{resource_id}'"),
                format!("Bitmap resource '{resource_id}' is missing from project resources."),
                symbol_id.map(str::to_owned),
                layer_id.map(str::to_owned),
                frame,
            );
            self.image_id_by_resource
                .insert(resource_id.to_owned(), None);
            return Ok(None);
        };

        let raw_bytes = unit.decoded_bytes().ok().filter(|b| !b.is_empty());
        let decoded = unit.decode_image().ok();
        self.check_cancelled()?;

        let Some(img) = decoded else {
            self.add_note_coded(
                LottieNoteKind::Missing,
                Some("LOTTIE_INVALID_BITMAP_RESOURCE"),
                format!("Resource '{}'", unit.id),
                format!(
                    "Bitmap resource '{}' ('{}') could not be decoded as a valid raster image.",
                    unit.id, unit.path
                ),
                symbol_id.map(str::to_owned),
                layer_id.map(str::to_owned),
                frame,
            );
            self.image_id_by_resource
                .insert(resource_id.to_owned(), None);
            return Ok(None);
        };

        let orig_w = if img.width > 0 {
            img.width
        } else {
            fallback_w.max(1)
        };
        let orig_h = if img.height > 0 {
            img.height
        } else {
            fallback_h.max(1)
        };
        let max_dim = self
            .options
            .max_image_dimension
            .filter(|&d| d > 0)
            .map_or(neoflash_core::MAX_BITMAP_DIMENSION, |d| {
                d.min(neoflash_core::MAX_BITMAP_DIMENSION)
            });

        let (working_img, w, h, downscaled) = if (orig_w > max_dim || orig_h > max_dim)
            && img.width > 0
            && img.height > 0
            && let Some(src_rgba) =
                image::RgbaImage::from_raw(img.width, img.height, img.rgba.to_vec())
        {
            self.check_cancelled()?;
            let ratio = f64::from(max_dim) / f64::from(orig_w.max(orig_h));
            let out_w = ((f64::from(orig_w) * ratio).round() as u32).clamp(1, max_dim);
            let out_h = ((f64::from(orig_h) * ratio).round() as u32).clamp(1, max_dim);
            let resized = image::imageops::resize(
                &src_rgba,
                out_w,
                out_h,
                image::imageops::FilterType::Lanczos3,
            );
            self.check_cancelled()?;
            self.add_note_coded(
                LottieNoteKind::Approximated,
                Some("LOTTIE_BITMAP_DOWNSCALED"),
                format!("Resource '{}'", unit.id),
                format!(
                    "Bitmap '{}' ({orig_w}x{orig_h}) was downscaled to {out_w}x{out_h} (max_image_dimension = {max_dim}px).",
                    unit.path
                ),
                symbol_id.map(str::to_owned),
                layer_id.map(str::to_owned),
                frame,
            );
            (
                std::sync::Arc::new(neoflash_core::DecodedImage {
                    width: out_w,
                    height: out_h,
                    rgba: resized.into_raw().into(),
                }),
                out_w,
                out_h,
                true,
            )
        } else {
            (img, orig_w, orig_h, false)
        };

        self.image_scale_by_resource.insert(
            resource_id.to_owned(),
            [
                f64::from(orig_w) / f64::from(w.max(1)),
                f64::from(orig_h) / f64::from(h.max(1)),
            ],
        );

        let detected = raw_bytes
            .as_deref()
            .map_or(DetectedRaster::Other, detect_raster_magic);
        let default_jpeg_quality = unit
            .bitmap_export
            .as_ref()
            .map(|s| s.jpeg_quality.clamp(1, 100))
            .unwrap_or(92);

        let (ext, mime_type, encoded_bytes) = match self.options.image_format {
            LottieImageFormat::Original => {
                if let Some(settings) = unit.bitmap_export.as_ref() {
                    match settings.compression {
                        BitmapCompression::PhotoJpeg => {
                            let (bytes, has_alpha) = encode_jpeg_composited(
                                &working_img,
                                self.project.background,
                                settings.jpeg_quality,
                            )?;
                            if has_alpha {
                                self.add_note_coded(
                                    LottieNoteKind::Approximated,
                                    Some("LOTTIE_JPEG_ALPHA_COMPOSITED"),
                                    format!("Resource '{}'", unit.id),
                                    format!(
                                        "Bitmap '{}' has transparency, which JPEG does not support; composited over stage background.",
                                        unit.path
                                    ),
                                    symbol_id.map(str::to_owned),
                                    layer_id.map(str::to_owned),
                                    frame,
                                );
                            }
                            ("jpg", "image/jpeg", bytes)
                        }
                        BitmapCompression::LosslessPng => {
                            let bytes = if !downscaled && detected == DetectedRaster::Png {
                                raw_bytes.unwrap()
                            } else {
                                encode_png_rgba(&working_img)?
                            };
                            ("png", "image/png", bytes)
                        }
                        BitmapCompression::Webp => {
                            let bytes = if !downscaled && detected == DetectedRaster::Webp {
                                raw_bytes.unwrap()
                            } else {
                                encode_webp_rgba(&working_img)?
                            };
                            ("webp", "image/webp", bytes)
                        }
                    }
                } else if downscaled {
                    match detected {
                        DetectedRaster::Jpeg => {
                            let (jpg, _) = encode_jpeg_composited(
                                &working_img,
                                self.project.background,
                                default_jpeg_quality,
                            )?;
                            ("jpg", "image/jpeg", jpg)
                        }
                        DetectedRaster::Webp => {
                            ("webp", "image/webp", encode_webp_rgba(&working_img)?)
                        }
                        DetectedRaster::Png | DetectedRaster::Gif | DetectedRaster::Other => {
                            ("png", "image/png", encode_png_rgba(&working_img)?)
                        }
                    }
                } else {
                    match detected {
                        DetectedRaster::Png => ("png", "image/png", raw_bytes.unwrap()),
                        DetectedRaster::Jpeg => ("jpg", "image/jpeg", raw_bytes.unwrap()),
                        DetectedRaster::Webp => ("webp", "image/webp", raw_bytes.unwrap()),
                        DetectedRaster::Gif => ("gif", "image/gif", raw_bytes.unwrap()),
                        DetectedRaster::Other => {
                            let png = encode_png_rgba(&working_img)?;
                            self.add_note_coded(
                                LottieNoteKind::Approximated,
                                Some("LOTTIE_BITMAP_TRANSCODED"),
                                format!("Resource '{}'", unit.id),
                                format!(
                                    "Bitmap '{}' ('{}') was transcoded to lossless PNG for Lottie compatibility.",
                                    unit.path, unit.media_type
                                ),
                                symbol_id.map(str::to_owned),
                                layer_id.map(str::to_owned),
                                frame,
                            );
                            ("png", "image/png", png)
                        }
                    }
                }
            }
            LottieImageFormat::Png => {
                let bytes = if !downscaled && detected == DetectedRaster::Png {
                    raw_bytes.unwrap()
                } else {
                    encode_png_rgba(&working_img)?
                };
                ("png", "image/png", bytes)
            }
            LottieImageFormat::Jpeg => {
                let bytes = if !downscaled && detected == DetectedRaster::Jpeg {
                    raw_bytes.unwrap()
                } else {
                    let (jpg, has_alpha) = encode_jpeg_composited(
                        &working_img,
                        self.project.background,
                        default_jpeg_quality,
                    )?;
                    if has_alpha {
                        self.add_note_coded(
                            LottieNoteKind::Approximated,
                            Some("LOTTIE_JPEG_ALPHA_COMPOSITED"),
                            format!("Resource '{}'", unit.id),
                            format!(
                                "Bitmap '{}' has transparency, which JPEG does not support; composited over stage background.",
                                unit.path
                            ),
                            symbol_id.map(str::to_owned),
                            layer_id.map(str::to_owned),
                            frame,
                        );
                    }
                    jpg
                };
                ("jpg", "image/jpeg", bytes)
            }
            LottieImageFormat::Webp => {
                let bytes = if !downscaled && detected == DetectedRaster::Webp {
                    raw_bytes.unwrap()
                } else {
                    encode_webp_rgba(&working_img)?
                };
                ("webp", "image/webp", bytes)
            }
        };

        self.check_cancelled()?;

        let asset_id = self.alloc_unique_asset_id("img_", resource_id);
        if self.package_external_images {
            let mut filename = format!("{asset_id}.{ext}");
            if let Some(images_dir) = self.external_images_dir {
                let conflicts_with_disk = |cand: &str| -> bool {
                    let path = images_dir.join(cand);
                    match std::fs::read(&path) {
                        Ok(existing) => existing != encoded_bytes,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            path.symlink_metadata().is_ok()
                        }
                        Err(_) => true,
                    }
                };
                if conflicts_with_disk(&filename) {
                    let hash8 = &crate::sha256_hex(&encoded_bytes)[..8];
                    let stem_candidate = self
                        .output_stem_slug
                        .as_deref()
                        .map(|stem| format!("{stem}_{asset_id}.{ext}"));
                    if let Some(sc) = stem_candidate.filter(|sc| !conflicts_with_disk(sc)) {
                        filename = sc;
                    } else {
                        let base_hashed = if let Some(stem) = self.output_stem_slug.as_deref() {
                            format!("{stem}_{asset_id}_{hash8}")
                        } else {
                            format!("{asset_id}_{hash8}")
                        };
                        let mut cand = format!("{base_hashed}.{ext}");
                        let mut seq = 2u32;
                        while conflicts_with_disk(&cand) {
                            cand = format!("{base_hashed}_{seq}.{ext}");
                            seq += 1;
                        }
                        filename = cand;
                    }
                }
            }
            self.external_images.push(ExternalImageFile {
                relative_path: format!("images/{filename}"),
                bytes: encoded_bytes,
            });
            self.assets.push(json!({
                "id": asset_id,
                "w": w,
                "h": h,
                "u": "images/",
                "p": filename,
                "e": 0
            }));
        } else {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&encoded_bytes);
            let data_uri = format!("data:{mime_type};base64,{b64}");
            self.assets.push(json!({
                "id": asset_id,
                "w": w,
                "h": h,
                "u": "",
                "p": data_uri,
                "e": 1
            }));
        }
        self.exported_count += 1;
        self.image_id_by_resource
            .insert(resource_id.to_owned(), Some(asset_id.clone()));
        Ok(Some(asset_id))
    }

    pub(super) fn ensure_symbol_precomp(
        &mut self,
        symbol_id: &str,
        caller_symbol_id: &str,
        caller_layer_id: Option<&str>,
        caller_frame: Option<u32>,
        stack: &mut Vec<String>,
    ) -> Result<Option<String>, ExportError> {
        self.check_cancelled()?;
        if stack.iter().any(|s| s == symbol_id) {
            self.add_note_coded(
                LottieNoteKind::NotExported,
                Some("LOTTIE_SYMBOL_CYCLE"),
                format!("Symbol '{symbol_id}'"),
                format!("Recursive symbol reference to '{symbol_id}' was skipped."),
                Some(caller_symbol_id.to_owned()),
                caller_layer_id.map(str::to_owned),
                caller_frame,
            );
            return Ok(None);
        }
        if let Some(cached) = self.precomp_id_by_symbol.get(symbol_id) {
            return Ok(cached.clone());
        }
        let Some(symbol) = self.project.symbol(symbol_id) else {
            self.add_note_coded(
                LottieNoteKind::Missing,
                Some("LOTTIE_MISSING_SYMBOL"),
                format!("Symbol '{symbol_id}'"),
                format!("Referenced symbol '{symbol_id}' is missing from project library."),
                Some(caller_symbol_id.to_owned()),
                caller_layer_id.map(str::to_owned),
                caller_frame,
            );
            self.precomp_id_by_symbol.insert(symbol_id.to_owned(), None);
            return Ok(None);
        };

        let asset_id = self.alloc_unique_asset_id("comp_", symbol_id);
        self.precomp_id_by_symbol
            .insert(symbol_id.to_owned(), Some(asset_id.clone()));
        stack.push(symbol_id.to_owned());

        let (origin, [precomp_w, precomp_h]) = self.precomp_bounds[symbol_id];

        let layers = if symbol.kind == SymbolKind::Button {
            self.add_note_coded(
                LottieNoteKind::Approximated,
                Some("LOTTIE_BUTTON_INTERACTIVE"),
                format!("Button symbol '{}'", symbol.name),
                format!(
                    "Button symbol '{}' interactive Over/Down/Hit states are not supported by Lottie players; exported static Up state.",
                    symbol.name
                ),
                Some(symbol.id.clone()),
                caller_layer_id.map(str::to_owned),
                caller_frame,
            );
            let up_timeline = build_button_up_timeline(&symbol.timeline, self.source_fps);
            self.build_timeline_layers(
                &symbol.id,
                &symbol.name,
                &up_timeline,
                origin,
                false,
                stack,
            )?
        } else {
            self.build_timeline_layers(
                &symbol.id,
                &symbol.name,
                &symbol.timeline,
                origin,
                false,
                stack,
            )?
        };
        stack.pop();

        self.assets.push(json!({
            "id": asset_id,
            "nm": symbol.name,
            "fr": round4(self.fps),
            "w": precomp_w,
            "h": precomp_h,
            "layers": layers
        }));
        Ok(Some(asset_id))
    }

    pub(super) fn ensure_mask_matte_precomp(
        &mut self,
        symbol_id: &str,
        timeline: &Timeline,
        mask_layer: &Layer,
        origin_offset: [f64; 2],
        stack: &mut Vec<String>,
    ) -> Result<Option<String>, ExportError> {
        self.check_cancelled()?;
        let cache_key = format!("{symbol_id}::{}", mask_layer.id);
        if let Some(cached) = self.matte_precomps.get(&cache_key) {
            return Ok(cached.clone());
        }

        let mut matte_layer = mask_layer.clone();
        matte_layer.properties.role = LayerRole::Normal;
        matte_layer.properties.mask = None;
        matte_layer.visible = true;
        let mut matte_layers_vec = Vec::new();
        for l in &timeline.layers {
            if l.properties.role == LayerRole::Guide {
                matte_layers_vec.push(l.clone());
            }
        }
        matte_layers_vec.push(matte_layer);
        let matte_timeline = Timeline {
            frame_count: timeline.frame_count.max(1),
            layers: matte_layers_vec,
            scripts: Vec::new(),
            guides: Vec::new(),
        };

        let asset_id =
            self.alloc_unique_asset_id("comp_matte_", &format!("{symbol_id}_{}", mask_layer.id));
        self.matte_precomps
            .insert(cache_key.clone(), Some(asset_id.clone()));

        let layers = self.build_timeline_layers(
            symbol_id,
            &format!("Matte · {}", mask_layer.name),
            &matte_timeline,
            origin_offset,
            false,
            stack,
        )?;
        if layers.is_empty() {
            self.matte_precomps.insert(cache_key, None);
            return Ok(None);
        }

        self.assets.push(json!({
            "id": asset_id,
            "nm": format!("Matte · {}", mask_layer.name),
            "fr": round4(self.fps),
            "w": self.comp_w.max(1),
            "h": self.comp_h.max(1),
            "layers": layers
        }));
        Ok(Some(asset_id))
    }
}

fn build_button_up_timeline(timeline: &Timeline, fps: f64) -> Timeline {
    let mut layers = Vec::with_capacity(timeline.layers.len());
    for layer in &timeline.layers {
        let mut up_layer = layer.clone();
        let up_elements = sample_layer_in_at_fps(timeline, layer, 0, fps);
        let any_sound = layer.keyframes.iter().find_map(|k| k.sound.clone());
        let any_video = layer.keyframes.iter().find_map(|k| k.video.clone());
        let all_filters: Vec<_> = layer
            .keyframes
            .iter()
            .flat_map(|k| k.filters.iter().cloned())
            .collect();
        if up_elements.is_empty()
            && any_sound.is_none()
            && any_video.is_none()
            && all_filters.is_empty()
        {
            up_layer.keyframes = Vec::new();
        } else {
            up_layer.keyframes = vec![Keyframe {
                frame: 0,
                elements: up_elements,
                sound: any_sound,
                video: any_video,
                filters: all_filters,
                ..Keyframe::default()
            }];
        }
        up_layer.properties.end_frame = None;
        layers.push(up_layer);
    }
    Timeline {
        frame_count: 1,
        layers,
        scripts: timeline.scripts.clone(),
        guides: Vec::new(),
    }
}
