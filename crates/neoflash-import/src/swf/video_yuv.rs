//! Pure-Rust ITU-R BT.601 YUV 4:2:0 (+ optional Alpha) to RGBA8 conversion and ITU-T H.263
//! Annex J post-processing deblocking filter for legacy Flash video codecs (`codec_id` 2, 4, 5).
//!
//! Adapted from `ruffle-rs/h263-rs` (`yuv/src/bt601.rs` and `deblock/src/deblock.rs`,
//! commit `8215bc7a716f0aa7e0a9bbe97af76c97ac0bfb82`), dual-licensed MIT OR Apache-2.0,
//! Copyright (c) 2018-2021 Michael R. Welsh and `h263-rs` contributors.

#![forbid(unsafe_code)]

/// ITU-T H.263 Table J.2 — mapping from `QUANT` (`1..=31`) to Annex J deblocking filter strength.
pub(crate) const QUANT_TO_STRENGTH: [u8; 32] = [
    0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 7, 7, 8, 8, 8, 9, 9, 9, 10, 10, 10, 11, 11, 11,
    12, 12, 12,
];

#[inline]
fn up_down_ramp(x: i16, strength: i16) -> i16 {
    let ax = x.abs();
    x.signum() * (ax - (2 * (ax - strength)).max(0)).max(0)
}

#[inline]
fn clipd1(x: i16, lim: i16) -> i16 {
    let bound = lim.abs();
    x.clamp(-bound, bound)
}

#[inline]
fn deblock_edge_quartet(a: &mut u8, b: &mut u8, c: &mut u8, d: &mut u8, strength: u8) {
    let (a16, b16, c16, d16) = (i16::from(*a), i16::from(*b), i16::from(*c), i16::from(*d));
    let diff = (a16 - 4 * b16 + 4 * c16 - d16) >> 3;
    let d1 = up_down_ramp(diff, i16::from(strength));
    let d2 = clipd1((a16 - d16) >> 2, d1 >> 1);
    *a = (a16 - d2).clamp(0, 255) as u8;
    *b = (b16 + d1).clamp(0, 255) as u8;
    *c = (c16 - d1).clamp(0, 255) as u8;
    *d = (d16 + d2).clamp(0, 255) as u8;
}

/// Apply ITU-T H.263 Annex J 8x8 block-edge deblocking in place across horizontal then vertical
/// edges (`strength` in `1..=12`).
pub(crate) fn deblock_plane_in_place(plane: &mut [u8], width: usize, strength: u8) {
    if width == 0 || plane.is_empty() || !(1..=12).contains(&strength) {
        return;
    }
    let height = plane.len() / width;
    if height == 0 {
        return;
    }

    // Horizontal block edges first, per H.263 Annex J.
    let mut edge_y = 8usize;
    while edge_y + 2 <= height {
        let (_, rest) = plane.split_at_mut((edge_y - 2) * width);
        let (row_a, rest) = rest.split_at_mut(width);
        let (row_b, rest) = rest.split_at_mut(width);
        let (row_c, rest) = rest.split_at_mut(width);
        let (row_d, _) = rest.split_at_mut(width);
        for (((a, b), c), d) in row_a
            .iter_mut()
            .zip(row_b.iter_mut())
            .zip(row_c.iter_mut())
            .zip(row_d.iter_mut())
        {
            deblock_edge_quartet(a, b, c, d, strength);
        }
        edge_y += 8;
    }

    // Vertical block edges next.
    if width >= 10 {
        for row in plane.chunks_exact_mut(width).take(height) {
            let mut edge_x = 8usize;
            while edge_x + 2 <= width {
                let slice = &mut row[edge_x - 2..edge_x + 2];
                let (mut a, mut b, mut c, mut d) = (slice[0], slice[1], slice[2], slice[3]);
                deblock_edge_quartet(&mut a, &mut b, &mut c, &mut d, strength);
                slice[0] = a;
                slice[1] = b;
                slice[2] = c;
                slice[3] = d;
                edge_x += 8;
            }
        }
    }
}

#[inline]
fn bt601_pixel_to_rgb(y_val: u8, cb_val: u8, cr_val: u8) -> [u8; 3] {
    let y = i32::from(y_val) - 16;
    let cb = i32::from(cb_val) - 128;
    let cr = i32::from(cr_val) - 128;

    let gray = y * 76_309;
    let r = (gray + cr * 104_597 + 32_768) >> 16;
    let g = (gray + cr * -53_279 + cb * -25_675 + 32_768) >> 16;
    let b = (gray + cb * 132_201 + 32_768) >> 16;

    [
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    ]
}

/// Convert planar 8-bit YUV 4:2:0 (with arbitrary plane row strides and optional full-range
/// 8-bit Alpha plane) into straight interleaved RGBA8 (`out_width * out_height * 4`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn yuv420_to_rgba_cropped(
    y_plane: &[u8],
    y_stride: usize,
    cb_plane: &[u8],
    cb_stride: usize,
    cr_plane: &[u8],
    cr_stride: usize,
    alpha_plane: Option<(&[u8], usize)>,
    out_width: usize,
    out_height: usize,
) -> Vec<u8> {
    if out_width == 0 || out_height == 0 {
        return Vec::new();
    }
    let chroma_w = out_width.div_ceil(2);
    let chroma_h = out_height.div_ceil(2);
    debug_assert!(y_stride >= out_width);
    debug_assert!(cb_stride >= chroma_w && cr_stride >= chroma_w);
    debug_assert!(y_plane.len() >= (out_height - 1) * y_stride + out_width);
    debug_assert!(cb_plane.len() >= (chroma_h - 1) * cb_stride + chroma_w);
    debug_assert!(cr_plane.len() >= (chroma_h - 1) * cr_stride + chroma_w);

    let mut rgba = vec![0u8; out_width * out_height * 4];
    let dst_stride = out_width * 4;

    for row in 0..out_height {
        let y_row_off = row * y_stride;
        let y_row = &y_plane[y_row_off..y_row_off + out_width];
        let chroma_row = row >> 1;
        let cb_row_off = chroma_row * cb_stride;
        let cr_row_off = chroma_row * cr_stride;
        let cb_row = &cb_plane[cb_row_off..cb_row_off + chroma_w];
        let cr_row = &cr_plane[cr_row_off..cr_row_off + chroma_w];
        let dst_row = &mut rgba[row * dst_stride..(row + 1) * dst_stride];

        if let Some((a_plane, a_stride)) = alpha_plane {
            let a_row_off = row * a_stride;
            let a_row = &a_plane[a_row_off..a_row_off + out_width];
            for col in 0..out_width {
                let [r, g, b] = bt601_pixel_to_rgb(y_row[col], cb_row[col >> 1], cr_row[col >> 1]);
                let di = col * 4;
                dst_row[di] = r;
                dst_row[di + 1] = g;
                dst_row[di + 2] = b;
                dst_row[di + 3] = a_row[col];
            }
        } else {
            // Fast 2-pixel chroma-pair loop for opaque frames.
            let pairs = out_width >> 1;
            for pair in 0..pairs {
                let col = pair * 2;
                let cb_val = cb_row[pair];
                let cr_val = cr_row[pair];
                let [r0, g0, b0] = bt601_pixel_to_rgb(y_row[col], cb_val, cr_val);
                let [r1, g1, b1] = bt601_pixel_to_rgb(y_row[col + 1], cb_val, cr_val);
                let di = col * 4;
                dst_row[di] = r0;
                dst_row[di + 1] = g0;
                dst_row[di + 2] = b0;
                dst_row[di + 3] = 255;
                dst_row[di + 4] = r1;
                dst_row[di + 5] = g1;
                dst_row[di + 6] = b1;
                dst_row[di + 7] = 255;
            }
            if (out_width & 1) != 0 {
                let last = out_width - 1;
                let [r, g, b] = bt601_pixel_to_rgb(y_row[last], cb_row[pairs], cr_row[pairs]);
                let di = last * 4;
                dst_row[di] = r;
                dst_row[di + 1] = g;
                dst_row[di + 2] = b;
                dst_row[di + 3] = 255;
            }
        }
    }

    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bt601_studio_swing_and_alpha_crop_match_reference() {
        assert_eq!(bt601_pixel_to_rgb(16, 128, 128), [0, 0, 0]);
        assert_eq!(bt601_pixel_to_rgb(235, 128, 128), [255, 255, 255]);
        assert_eq!(bt601_pixel_to_rgb(125, 128, 128), [127, 127, 127]);
        assert_eq!(bt601_pixel_to_rgb(81, 90, 240), [254, 0, 0]);
        assert_eq!(bt601_pixel_to_rgb(145, 54, 34), [0, 255, 1]);
        assert_eq!(bt601_pixel_to_rgb(41, 240, 110), [0, 0, 255]);

        // Strided 4x4 buffer cropped to 3x2 with explicit alpha plane.
        let y = [
            16, 125, 235, 99, //
            16, 125, 235, 99, //
            99, 99, 99, 99,
        ];
        let cb = [128, 128, 99, 99];
        let cr = [128, 128, 99, 99];
        let alpha = [
            10, 128, 250, 0, //
            20, 140, 255, 0, //
            0, 0, 0, 0,
        ];
        let rgba = yuv420_to_rgba_cropped(&y, 4, &cb, 2, &cr, 2, Some((&alpha, 4)), 3, 2);
        assert_eq!(
            rgba,
            vec![
                0, 0, 0, 10, 127, 127, 127, 128, 255, 255, 255, 250, //
                0, 0, 0, 20, 127, 127, 127, 140, 255, 255, 255, 255,
            ]
        );
    }

    #[test]
    fn annex_j_deblock_matches_reference_grid() {
        #[rustfmt::skip]
        let mut plane = vec![
            0,  0,  0,  0,  0,  0,  0,  0,  10, 10, 10,
            0,  0,  0,  0,  0,  0,  0,  0,  10, 10, 10,
            0,  0,  5,  5,  0,  0,  0,  0,  10, 10, 10,
            0,  0,  5,  5,  0,  0,  0,  0,  10, 10, 10,
            0,  0,  5,  5,  0,  0,  0,  0,  10, 10, 10,
            0,  0,  5,  5,  0,  0,  0,  0,  10, 10, 10,
            0,  0,  0,  0,  0,  0,  0,  0,  10, 10, 10,
            0,  0,  0,  0,  0,  0,  0,  0,  10, 10, 10,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            20, 20, 20, 20, 20, 20, 20, 20, 50, 50, 50,
            80, 80, 80, 80, 80, 80, 80, 80, 30, 30, 30,
        ];
        deblock_plane_in_place(&mut plane, 11, 4);
        assert_eq!(&plane[0..11], &[0, 0, 0, 0, 0, 0, 1, 3, 7, 9, 10]);
        assert_eq!(&plane[7 * 11..8 * 11], &[1, 1, 1, 1, 1, 1, 2, 4, 7, 9, 10]);
        assert_eq!(
            &plane[8 * 11..9 * 11],
            &[19, 19, 19, 19, 19, 19, 19, 19, 50, 50, 50]
        );
    }
}
