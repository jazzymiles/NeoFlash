//! Pure-Rust On2 VP6 (`codec_id == 4`) and On2 VP6 with Alpha (`codec_id == 5`) video decoder.
//!
//! Adapted from `ruffle-rs/nihav-vp6` (commit `b412f20bb62d3e84a022e34a2cdb08f84584a58f`),
//! MIT License, Copyright (c) 2021 Kostya Shishkov.
//! Replaces upstream raw-pointer `NABufferRef` with `#![forbid(unsafe_code)]` `Arc`-backed
//! planar buffers, fixes `BoolCoder::new` short-input bounds, bounds frame dimensions to
//! `4096x4096`, and converts decoded `YUV420` / `YUVA420` planes to straight `RGBA8`.

#![forbid(unsafe_code)]

mod decode;
mod dsp_and_huff;
mod tables;

use neoflash_core::DecodedImage;
use thiserror::Error;

use self::decode::VP56CoreDecoder;
use super::video_yuv::yuv420_to_rgba_cropped;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(crate) enum Vp6Error {
    #[error("invalid On2 VP6 bitstream data")]
    InvalidData,
    #[error("truncated On2 VP6 packet")]
    ShortData,
    #[error("On2 VP6 inter-frame missing reference frame")]
    MissingReference,
    #[error("On2 VP6 dimensions out of supported 1..=4096 bounds")]
    InvalidDimensions,
}

pub(super) type Vp6Result<T> = Result<T, Vp6Error>;

/// Stateful On2 VP6 (`has_alpha = false`) / VP6A (`has_alpha = true`) stream decoder.
pub(crate) struct Vp6StreamDecoder {
    core: Box<VP56CoreDecoder>,
}

impl std::fmt::Debug for Vp6StreamDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vp6StreamDecoder")
            .field("has_alpha", &self.core.has_alpha())
            .finish_non_exhaustive()
    }
}

impl Vp6StreamDecoder {
    pub(crate) fn new(has_alpha: bool) -> Self {
        Self {
            core: Box::new(VP56CoreDecoder::new(has_alpha)),
        }
    }

    pub(crate) fn has_alpha(&self) -> bool {
        self.core.has_alpha()
    }

    pub(crate) fn reset(&mut self) {
        self.core.reset();
    }

    /// Return `Some(true)` if `raw` (without FLV tag/crop prefix) is an Intra keyframe,
    /// `Some(false)` if Inter, or `None` if truncated/malformed.
    pub(crate) fn inspect_is_keyframe(raw: &[u8], has_alpha: bool) -> Option<bool> {
        if has_alpha {
            if raw.len() < 7 {
                return None;
            }
            let alpha_off =
                (usize::from(raw[0]) << 16) | (usize::from(raw[1]) << 8) | usize::from(raw[2]);
            if alpha_off == 0 || alpha_off >= raw.len() - 3 {
                return None;
            }
            Some((raw[3] & 0x80) == 0)
        } else {
            if raw.len() < 4 {
                return None;
            }
            Some((raw[0] & 0x80) == 0)
        }
    }

    /// Decode one raw VP6 (`VP6SWFVIDEOPACKET`) or VP6A (`VP6SWFALPHAVIDEOPACKET`) frame into
    /// straight `RGBA8`, applying either explicit `display_dims` (from SWF `DefineVideoStream` /
    /// FLV `onMetaData`) or FLV `(crop_x, crop_y)` right/bottom cropping.
    pub(crate) fn decode_frame(
        &mut self,
        raw: &[u8],
        crop_xy: (u8, u8),
        display_dims: Option<(u32, u32)>,
    ) -> Result<DecodedImage, String> {
        let (buf, _hdr) = self.core.decode_packet(raw).map_err(|e| {
            format!(
                "On2 VP6{} decode error: {e}",
                if self.has_alpha() { "A" } else { "" }
            )
        })?;

        let (out_w, out_h) = if let Some((dw, dh)) = display_dims
            && dw > 0
            && dh > 0
            && (dw as usize) <= buf.width
            && (dh as usize) <= buf.height
        {
            (dw as usize, dh as usize)
        } else {
            let cw = buf.width.saturating_sub(usize::from(crop_xy.0)).max(1);
            let ch = buf.height.saturating_sub(usize::from(crop_xy.1)).max(1);
            (cw, ch)
        };

        let y_slice = buf.plane_slice(0);
        let cb_slice = buf.plane_slice(1);
        let cr_slice = buf.plane_slice(2);
        let alpha_arg = if buf.has_alpha {
            Some((buf.plane_slice(3), buf.stride[3]))
        } else {
            None
        };
        let rgba = yuv420_to_rgba_cropped(
            y_slice,
            buf.stride[0],
            cb_slice,
            buf.stride[1],
            cr_slice,
            buf.stride[2],
            alpha_arg,
            out_w,
            out_h,
        );

        Ok(DecodedImage {
            width: out_w as u32,
            height: out_h as u32,
            rgba: rgba.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 32x16 On2 VP6 keyframe (`MB(0,0)` bright `[206, 206, 206]`, `MB(1,0)` dark `[55, 55, 55]`).
    const VP6_SWAP_IFRAME: [u8; 35] = [
        61, 64, 0, 16, 1, 2, 1, 2, 0, 0, 3, 176, 0, 0, 0, 0, 253, 229, 224, 217, 224, 172, 62, 88,
        139, 153, 42, 200, 100, 21, 0, 0, 0, 0, 0,
    ];

    /// 32x16 On2 VP6 P-frame (`InterMV` `+64` and `-64` quarter-pel vectors swapping the two MBs).
    const VP6_SWAP_PFRAME: [u8; 25] = [
        189, 0, 16, 0, 0, 0, 11, 76, 87, 115, 28, 128, 0, 0, 0, 0, 0, 0, 0, 4, 160, 0, 0, 0, 0,
    ];

    /// 32x16 VP6A alpha plane keyframe (`MB(0,0)` translucent `79`, `MB(1,0)` translucent `193`).
    const VP6A_ALPHA_IFRAME: [u8; 30] = [
        61, 64, 0, 16, 1, 2, 1, 2, 0, 0, 3, 176, 0, 0, 0, 0, 253, 191, 16, 7, 106, 64, 164, 90,
        129, 248, 0, 0, 0, 0,
    ];

    fn pixel_at(img: &DecodedImage, x: u32, y: u32) -> [u8; 4] {
        let off = ((y * img.width + x) * 4) as usize;
        [
            img.rgba[off],
            img.rgba[off + 1],
            img.rgba[off + 2],
            img.rgba[off + 3],
        ]
    }

    #[test]
    fn vp6_decodes_iframe_pframe_and_crop_matching_ffmpeg() {
        assert_eq!(
            Vp6StreamDecoder::inspect_is_keyframe(&VP6_SWAP_IFRAME, false),
            Some(true)
        );
        assert_eq!(
            Vp6StreamDecoder::inspect_is_keyframe(&VP6_SWAP_PFRAME, false),
            Some(false)
        );

        let mut dec = Vp6StreamDecoder::new(false);
        assert!(dec.decode_frame(&VP6_SWAP_PFRAME, (0, 0), None).is_err());

        let f0 = dec
            .decode_frame(&VP6_SWAP_IFRAME, (4, 2), None)
            .expect("decode VP6 I-frame with FLV crop");
        assert_eq!((f0.width, f0.height), (28, 14));
        assert_eq!(pixel_at(&f0, 4, 4), [206, 206, 206, 255]);
        assert_eq!(pixel_at(&f0, 20, 4), [55, 55, 55, 255]);

        let f1 = dec
            .decode_frame(&VP6_SWAP_PFRAME, (4, 2), None)
            .expect("decode VP6 motion-compensated P-frame");
        assert_eq!((f1.width, f1.height), (28, 14));
        assert_eq!(pixel_at(&f1, 4, 4), [55, 55, 55, 255]);
        assert_eq!(pixel_at(&f1, 20, 4), [206, 206, 206, 255]);
    }

    #[test]
    fn vp6a_decodes_translucent_alpha_iframe_and_pframe_matching_ffmpeg() {
        let mut i_pkt = (VP6_SWAP_IFRAME.len() as u32).to_be_bytes()[1..4].to_vec();
        i_pkt.extend_from_slice(&VP6_SWAP_IFRAME);
        i_pkt.extend_from_slice(&VP6A_ALPHA_IFRAME);

        let mut p_pkt = (VP6_SWAP_PFRAME.len() as u32).to_be_bytes()[1..4].to_vec();
        p_pkt.extend_from_slice(&VP6_SWAP_PFRAME);
        p_pkt.extend_from_slice(&VP6_SWAP_PFRAME);

        assert_eq!(
            Vp6StreamDecoder::inspect_is_keyframe(&i_pkt, true),
            Some(true)
        );
        assert_eq!(
            Vp6StreamDecoder::inspect_is_keyframe(&p_pkt, true),
            Some(false)
        );

        let mut dec = Vp6StreamDecoder::new(true);
        let f0 = dec
            .decode_frame(&i_pkt, (0, 0), Some((32, 16)))
            .expect("decode VP6A I-frame");
        assert_eq!(pixel_at(&f0, 4, 4), [206, 206, 206, 79]);
        assert_eq!(pixel_at(&f0, 20, 4), [55, 55, 55, 193]);

        let f1 = dec
            .decode_frame(&p_pkt, (0, 0), Some((32, 16)))
            .expect("decode VP6A P-frame");
        assert_eq!(pixel_at(&f1, 4, 4), [55, 55, 55, 193]);
        assert_eq!(pixel_at(&f1, 20, 4), [206, 206, 206, 79]);
    }

    #[test]
    fn bool_coder_rejects_3_byte_truncated_input_without_panicking() {
        let mut dec = Vp6StreamDecoder::new(false);
        assert!(dec.decode_frame(&[0x41, 0x46, 0x00], (0, 0), None).is_err());
    }
}
