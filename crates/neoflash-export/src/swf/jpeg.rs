//! JPEG quality applies to imported JPEGs only. Lossless sources (including
//! those with a misleading MIME type) must retain their alpha channel.

use super::{ExportError, SwfMovieOptions, embeds_original_jpeg};
use neoflash_core::{BitmapCompression, DecodedImage, ResourceUnit};

pub(super) enum Encoding {
    Original,
    Quality(u8),
    Lossless,
}

pub(super) fn encoding(resource: &ResourceUnit, movie: &SwfMovieOptions) -> Encoding {
    if !embeds_original_jpeg(resource)
        || !resource
            .decoded_slice()
            .is_ok_and(|bytes| bytes.starts_with(&[0xff, 0xd8]))
    {
        return Encoding::Lossless;
    }
    if let Some(settings) = resource.bitmap_export {
        if settings.compression == BitmapCompression::Webp {
            // SWF has no WebP tag. Respect the requested lossless encoding.
            return Encoding::Lossless;
        }
        if !settings.use_imported_jpeg_data {
            return Encoding::Quality(settings.jpeg_quality);
        }
    }
    movie
        .jpeg_quality
        .map_or(Encoding::Original, Encoding::Quality)
}

pub(super) fn recompress(image: &DecodedImage, quality: u8) -> Result<Vec<u8>, ExportError> {
    // All JPEG sources are opaque, so the matte never contributes.
    crate::bitmap_encode::encode_rgba_jpeg_composited(
        &image.rgba,
        image.width,
        image.height,
        quality,
        [255; 4],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swf::{
        SwfCompression, SwfPublishOptions,
        dictionary_capacity_tests::collect_uncompressed_swf_tags, preflight_swf_publish,
        publish_swf_bytes,
    };
    use neoflash_core::{BitmapExportSettings, Element, ElementKind, Project};

    fn movie(resource: ResourceUnit) -> Project {
        let mut project = Project::blank();
        project.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(Element {
                id: "image".into(),
                kind: ElementKind::Bitmap {
                    resource_id: resource.id.clone(),
                    width: 64,
                    height: 64,
                    smoothing: false,
                },
                ..Default::default()
            });
        project.resources.push(resource);
        project
    }

    fn bitmap(project: &Project, quality: Option<u8>) -> (u16, Vec<u8>) {
        let options = SwfPublishOptions {
            compression: SwfCompression::UncompressedFws,
            movie: SwfMovieOptions {
                jpeg_quality: quality,
                ..Default::default()
            },
            ..Default::default()
        };
        let (bytes, _) = publish_swf_bytes(project, &options).unwrap();
        collect_uncompressed_swf_tags(&bytes)
            .into_iter()
            .find(|(code, _)| matches!(code, 21 | 36))
            .unwrap()
    }

    #[test]
    fn jpeg_quality_preserves_original_unless_overridden_and_respects_local_settings() {
        let rgb: Vec<u8> = (0..64u32 * 64 * 3)
            .map(|i| i.wrapping_mul(2654435761).rotate_left(8) as u8)
            .collect();
        let mut original = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut original, 97)
            .encode(&rgb, 64, 64, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut project =
            movie(ResourceUnit::from_bytes("photo", "photo.jpg", "image/jpeg", &original).unwrap());
        let (code, raw) = bitmap(&project, None);
        assert_eq!(code, 21);
        assert_eq!(&raw[2..], &original);
        let (code, low) = bitmap(&project, Some(12));
        let (_, high) = bitmap(&project, Some(92));
        assert_eq!(code, 21);
        assert!(low.len() < high.len());
        let decoded = image::load_from_memory(&low[2..]).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
        assert_eq!(project.resources[0].decoded_slice().unwrap(), original);
        project.resources[0].bitmap_export = Some(BitmapExportSettings {
            use_imported_jpeg_data: false,
            jpeg_quality: 12,
            ..Default::default()
        });
        assert_eq!(bitmap(&project, Some(92)).1, low);
        assert_eq!(bitmap(&project, None).1, low);
        project.resources[0].bitmap_export = Some(BitmapExportSettings::lossless_default());
        assert_eq!(bitmap(&project, Some(12)).0, 36);
    }

    #[test]
    fn jpeg_quality_never_flattens_alpha_and_invalid_values_block_publishing() {
        let rgba = vec![128; 64 * 64 * 4];
        let png = crate::bitmap_encode::encode_rgba_png(&rgba, 64, 64).unwrap();
        for mime in ["image/png", "image/jpeg"] {
            let project = movie(
                ResourceUnit::from_bytes("transparent", "transparent.png", mime, &png).unwrap(),
            );
            let (code, original) = bitmap(&project, None);
            assert_eq!(code, 36);
            assert_eq!(bitmap(&project, Some(80)).1, original);
        }
        let mut options = SwfPublishOptions::default();
        for invalid in [0, 101] {
            options.movie.jpeg_quality = Some(invalid);
            let report = preflight_swf_publish(&Project::blank(), &options);
            assert!(!report.can_proceed());
            assert!(report.items.iter().any(|i| i.code == "swf_jpeg_quality"));
        }
    }
}
