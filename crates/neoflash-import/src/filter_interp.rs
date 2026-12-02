//! Shared single-element filter stack interpolation for FLA and XFL tween baking.

use neoflash_core::{FilterSpec, IDENTITY_COLOR_MATRIX, MAX_OBJECT_FILTERS};

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn zero_dummy_filter(spec: &FilterSpec) -> FilterSpec {
    let quality = spec.quality_level();
    match spec {
        FilterSpec::Blur { .. } => FilterSpec::Blur {
            blur_x: 0.0,
            blur_y: 0.0,
            quality,
        },
        FilterSpec::Glow {
            color,
            inner,
            knockout,
            ..
        } => FilterSpec::Glow {
            color: *color,
            alpha: 0.0,
            blur_x: 0.0,
            blur_y: 0.0,
            strength: 0.0,
            quality,
            inner: *inner,
            knockout: *knockout,
        },
        FilterSpec::DropShadow {
            angle,
            color,
            inner,
            knockout,
            hide_object,
            ..
        } => FilterSpec::DropShadow {
            distance: 0.0,
            angle: *angle,
            color: *color,
            alpha: 0.0,
            blur_x: 0.0,
            blur_y: 0.0,
            strength: 0.0,
            quality,
            inner: *inner,
            knockout: *knockout,
            hide_object: *hide_object,
        },
        FilterSpec::Bevel {
            angle,
            highlight_color,
            shadow_color,
            placement,
            knockout,
            ..
        } => FilterSpec::Bevel {
            distance: 0.0,
            angle: *angle,
            highlight_color: *highlight_color,
            highlight_alpha: 0.0,
            shadow_color: *shadow_color,
            shadow_alpha: 0.0,
            blur_x: 0.0,
            blur_y: 0.0,
            strength: 0.0,
            quality,
            placement: placement.clone(),
            knockout: *knockout,
        },
        FilterSpec::GradientGlow {
            angle,
            colors,
            alphas,
            ratios,
            placement,
            knockout,
            ..
        } => FilterSpec::GradientGlow {
            distance: 0.0,
            angle: *angle,
            colors: colors.clone(),
            alphas: vec![0.0; alphas.len()],
            ratios: ratios.clone(),
            blur_x: 0.0,
            blur_y: 0.0,
            strength: 0.0,
            quality,
            placement: placement.clone(),
            knockout: *knockout,
        },
        FilterSpec::GradientBevel {
            angle,
            colors,
            alphas,
            ratios,
            placement,
            knockout,
            ..
        } => FilterSpec::GradientBevel {
            distance: 0.0,
            angle: *angle,
            colors: colors.clone(),
            alphas: vec![0.0; alphas.len()],
            ratios: ratios.clone(),
            blur_x: 0.0,
            blur_y: 0.0,
            strength: 0.0,
            quality,
            placement: placement.clone(),
            knockout: *knockout,
        },
        FilterSpec::ColorMatrix { .. } => FilterSpec::ColorMatrix {
            matrix: IDENTITY_COLOR_MATRIX,
        },
        FilterSpec::Convolution {
            matrix_x,
            matrix_y,
            preserve_alpha,
            clamp,
            color,
            alpha,
            ..
        } => {
            if spec.as_shader().is_some() || spec.as_displacement().is_some() {
                return spec.clone();
            }
            let mx = (*matrix_x).clamp(1, 15);
            let my = (*matrix_y).clamp(1, 15);
            let mut matrix = vec![0.0; usize::from(mx) * usize::from(my)];
            let center = usize::from(my / 2) * usize::from(mx) + usize::from(mx / 2);
            if let Some(cell) = matrix.get_mut(center) {
                *cell = 1.0;
            }
            FilterSpec::Convolution {
                matrix_x: mx,
                matrix_y: my,
                matrix,
                divisor: 1.0,
                bias: 0.0,
                preserve_alpha: *preserve_alpha,
                clamp: *clamp,
                color: *color,
                alpha: *alpha,
            }
        }
    }
}

fn sample_gradient_stop_at(
    colors: &[u32],
    alphas: &[f64],
    ratios: &[u8],
    ratio: f64,
) -> (u32, f64) {
    let n = colors.len().min(alphas.len()).min(ratios.len());
    if n == 0 {
        return (0x000000, 0.0);
    }
    if ratio <= f64::from(ratios[0]) || n == 1 {
        return (colors[0], alphas[0]);
    }
    if ratio >= f64::from(ratios[n - 1]) {
        return (colors[n - 1], alphas[n - 1]);
    }
    for i in 0..(n - 1) {
        let r0 = f64::from(ratios[i]);
        let r1 = f64::from(ratios[i + 1]);
        if ratio <= r1 {
            let local_t = if (r1 - r0).abs() <= 1e-9 {
                0.0
            } else {
                ((ratio - r0) / (r1 - r0)).clamp(0.0, 1.0)
            };
            let ch = |c: u32, shift: u32| f64::from((c >> shift) & 0xff);
            let r = lerp(ch(colors[i], 16), ch(colors[i + 1], 16), local_t)
                .round()
                .clamp(0.0, 255.0) as u32;
            let g = lerp(ch(colors[i], 8), ch(colors[i + 1], 8), local_t)
                .round()
                .clamp(0.0, 255.0) as u32;
            let b = lerp(ch(colors[i], 0), ch(colors[i + 1], 0), local_t)
                .round()
                .clamp(0.0, 255.0) as u32;
            let a = lerp(alphas[i], alphas[i + 1], local_t).clamp(0.0, 1.0);
            return ((r << 16) | (g << 8) | b, a);
        }
    }
    (colors[n - 1], alphas[n - 1])
}

fn interpolate_gradient_stops(
    ac: &[u32],
    aa: &[f64],
    ar: &[u8],
    bc: &[u32],
    ba: &[f64],
    br: &[u8],
    t: f64,
) -> (Vec<u32>, Vec<f64>, Vec<u8>) {
    let lerp_rgb = |ca: u32, cb: u32| -> u32 {
        let ch = |c: u32, shift: u32| f64::from((c >> shift) & 0xff);
        let r = lerp(ch(ca, 16), ch(cb, 16), t).round().clamp(0.0, 255.0) as u32;
        let g = lerp(ch(ca, 8), ch(cb, 8), t).round().clamp(0.0, 255.0) as u32;
        let bl = lerp(ch(ca, 0), ch(cb, 0), t).round().clamp(0.0, 255.0) as u32;
        (r << 16) | (g << 8) | bl
    };
    let na = ac.len().min(aa.len()).min(ar.len());
    let nb = bc.len().min(ba.len()).min(br.len());
    if na == nb && na > 0 {
        let colors = (0..na).map(|i| lerp_rgb(ac[i], bc[i])).collect();
        let alphas = (0..na)
            .map(|i| lerp(aa[i], ba[i], t).clamp(0.0, 1.0))
            .collect();
        let mut ratios: Vec<u8> = (0..na)
            .map(|i| {
                lerp(f64::from(ar[i]), f64::from(br[i]), t)
                    .round()
                    .clamp(0.0, 255.0) as u8
            })
            .collect();
        for i in 1..ratios.len() {
            ratios[i] = ratios[i].max(ratios[i - 1]);
        }
        return (colors, alphas, ratios);
    }
    let count = na.max(nb).clamp(2, 16);
    let mut colors = Vec::with_capacity(count);
    let mut alphas = Vec::with_capacity(count);
    let mut ratios = Vec::with_capacity(count);
    for i in 0..count {
        let frac = i as f64 / (count - 1) as f64;
        let ra = if na > 0 {
            let idx_f = frac * (na - 1) as f64;
            let i0 = idx_f.floor() as usize;
            let i1 = (i0 + 1).min(na - 1);
            lerp(f64::from(ar[i0]), f64::from(ar[i1]), idx_f - i0 as f64)
        } else {
            frac * 255.0
        };
        let rb = if nb > 0 {
            let idx_f = frac * (nb - 1) as f64;
            let i0 = idx_f.floor() as usize;
            let i1 = (i0 + 1).min(nb - 1);
            lerp(f64::from(br[i0]), f64::from(br[i1]), idx_f - i0 as f64)
        } else {
            frac * 255.0
        };
        let r = lerp(ra, rb, t).round().clamp(0.0, 255.0) as u8;
        let (ca, alpha_a) = sample_gradient_stop_at(ac, aa, ar, f64::from(r));
        let (cb, alpha_b) = sample_gradient_stop_at(bc, ba, br, f64::from(r));
        colors.push(lerp_rgb(ca, cb));
        alphas.push(lerp(alpha_a, alpha_b, t).clamp(0.0, 1.0));
        ratios.push(r);
    }
    for i in 1..ratios.len() {
        ratios[i] = ratios[i].max(ratios[i - 1]);
    }
    (colors, alphas, ratios)
}

fn can_pair_filters(a: &FilterSpec, b: &FilterSpec) -> bool {
    if a.as_shader().is_some()
        || b.as_shader().is_some()
        || a.as_displacement().is_some()
        || b.as_displacement().is_some()
    {
        return false;
    }
    match (a, b) {
        (
            FilterSpec::Convolution {
                matrix_x: ax,
                matrix_y: ay,
                ..
            },
            FilterSpec::Convolution {
                matrix_x: bx,
                matrix_y: by,
                ..
            },
        ) => {
            let ax_clean = a.clone().with_enabled(true);
            let bx_clean = b.clone().with_enabled(true);
            if let (
                FilterSpec::Convolution { matrix_x: mx_a, .. },
                FilterSpec::Convolution { matrix_x: mx_b, .. },
            ) = (ax_clean, bx_clean)
            {
                mx_a == mx_b && ay == by
            } else {
                ax == bx && ay == by
            }
        }
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

fn interpolate_filter(a: &FilterSpec, b: &FilterSpec, t: f64) -> Option<FilterSpec> {
    if a.as_shader().is_some()
        || b.as_shader().is_some()
        || a.as_displacement().is_some()
        || b.as_displacement().is_some()
    {
        return None;
    }
    let a_enabled = a.is_enabled();
    let b_enabled = b.is_enabled();
    if !a_enabled && !b_enabled {
        let a_en = a.clone().with_enabled(true);
        let b_en = b.clone().with_enabled(true);
        return interpolate_filter(&a_en, &b_en, t).map(|f| f.with_enabled(false));
    }
    if !a_enabled && b_enabled {
        let dummy = zero_dummy_filter(b);
        return interpolate_filter(&dummy, b, t);
    }
    if a_enabled && !b_enabled {
        let dummy = zero_dummy_filter(a);
        return interpolate_filter(a, &dummy, t);
    }
    let lerp_rgb = |ca: u32, cb: u32| -> u32 {
        let ch = |c: u32, shift: u32| f64::from((c >> shift) & 0xff);
        let r = lerp(ch(ca, 16), ch(cb, 16), t).round().clamp(0.0, 255.0) as u32;
        let g = lerp(ch(ca, 8), ch(cb, 8), t).round().clamp(0.0, 255.0) as u32;
        let bl = lerp(ch(ca, 0), ch(cb, 0), t).round().clamp(0.0, 255.0) as u32;
        (r << 16) | (g << 8) | bl
    };
    let pick_quality = |aq: u8, bq: u8| -> u8 {
        if t <= 0.0 {
            aq
        } else if t >= 1.0 {
            bq
        } else {
            aq.max(bq)
        }
    };
    let use_end = t >= 1.0;
    match (a, b) {
        (
            FilterSpec::Blur {
                blur_x: ax,
                blur_y: ay,
                quality: aq,
            },
            FilterSpec::Blur {
                blur_x: bx,
                blur_y: by,
                quality: bq,
            },
        ) => Some(FilterSpec::Blur {
            blur_x: lerp(*ax, *bx, t).clamp(0.0, 255.0),
            blur_y: lerp(*ay, *by, t).clamp(0.0, 255.0),
            quality: pick_quality(*aq, *bq),
        }),
        (
            FilterSpec::Glow {
                color: ac,
                alpha: aa,
                blur_x: ax,
                blur_y: ay,
                strength: ast,
                quality: aq,
                inner: ai,
                knockout: ak,
            },
            FilterSpec::Glow {
                color: bc,
                alpha: ba,
                blur_x: bx,
                blur_y: by,
                strength: bst,
                quality: bq,
                inner: bi,
                knockout: bk,
            },
        ) => Some(FilterSpec::Glow {
            color: lerp_rgb(*ac, *bc),
            alpha: lerp(*aa, *ba, t).clamp(0.0, 1.0),
            blur_x: lerp(*ax, *bx, t).clamp(0.0, 255.0),
            blur_y: lerp(*ay, *by, t).clamp(0.0, 255.0),
            strength: lerp(*ast, *bst, t).clamp(0.0, 255.0),
            quality: pick_quality(*aq, *bq),
            inner: if use_end { *bi } else { *ai },
            knockout: if use_end { *bk } else { *ak },
        }),
        (
            FilterSpec::DropShadow {
                distance: ad,
                angle: aang,
                color: ac,
                alpha: aa,
                blur_x: ax,
                blur_y: ay,
                strength: ast,
                quality: aq,
                inner: ai,
                knockout: ak,
                hide_object: ah,
            },
            FilterSpec::DropShadow {
                distance: bd,
                angle: bang,
                color: bc,
                alpha: ba,
                blur_x: bx,
                blur_y: by,
                strength: bst,
                quality: bq,
                inner: bi,
                knockout: bk,
                hide_object: bh,
            },
        ) => Some(FilterSpec::DropShadow {
            distance: lerp(*ad, *bd, t).clamp(-8192.0, 8192.0),
            angle: lerp(*aang, *bang, t).clamp(-1e9, 1e9),
            color: lerp_rgb(*ac, *bc),
            alpha: lerp(*aa, *ba, t).clamp(0.0, 1.0),
            blur_x: lerp(*ax, *bx, t).clamp(0.0, 255.0),
            blur_y: lerp(*ay, *by, t).clamp(0.0, 255.0),
            strength: lerp(*ast, *bst, t).clamp(0.0, 255.0),
            quality: pick_quality(*aq, *bq),
            inner: if use_end { *bi } else { *ai },
            knockout: if use_end { *bk } else { *ak },
            hide_object: if use_end { *bh } else { *ah },
        }),
        (FilterSpec::ColorMatrix { matrix: am }, FilterSpec::ColorMatrix { matrix: bm }) => {
            Some(FilterSpec::ColorMatrix {
                matrix: std::array::from_fn(|i| lerp(am[i], bm[i], t).clamp(-65536.0, 65536.0)),
            })
        }
        (
            FilterSpec::Convolution {
                matrix_x: ax,
                matrix_y: ay,
                matrix: am,
                divisor: adiv,
                bias: abias,
                preserve_alpha: apa,
                clamp: aclamp,
                color: ac,
                alpha: aa,
            },
            FilterSpec::Convolution {
                matrix_x: bx,
                matrix_y: by,
                matrix: bm,
                divisor: bdiv,
                bias: bbias,
                preserve_alpha: bpa,
                clamp: bclamp,
                color: bc,
                alpha: ba,
            },
        ) if ax == bx && ay == by && am.len() == bm.len() => {
            let raw_div = lerp(*adiv, *bdiv, t).clamp(-65536.0, 65536.0);
            let divisor = if raw_div.abs() < 1e-6 && (*adiv != 0.0 || *bdiv != 0.0) {
                if raw_div < 0.0 { -1e-6 } else { 1e-6 }
            } else {
                raw_div
            };
            Some(FilterSpec::Convolution {
                matrix_x: *ax,
                matrix_y: *ay,
                matrix: am
                    .iter()
                    .zip(bm)
                    .map(|(av, bv)| lerp(*av, *bv, t).clamp(-65536.0, 65536.0))
                    .collect(),
                divisor,
                bias: lerp(*abias, *bbias, t).clamp(-65536.0, 65536.0),
                preserve_alpha: if use_end { *bpa } else { *apa },
                clamp: if use_end { *bclamp } else { *aclamp },
                color: lerp_rgb(*ac, *bc),
                alpha: lerp(*aa, *ba, t).clamp(0.0, 1.0),
            })
        }
        (
            FilterSpec::Bevel {
                distance: ad,
                angle: aang,
                highlight_color: ahc,
                highlight_alpha: aha,
                shadow_color: asc,
                shadow_alpha: asa,
                blur_x: ax,
                blur_y: ay,
                strength: ast,
                quality: aq,
                placement: ap,
                knockout: ak,
            },
            FilterSpec::Bevel {
                distance: bd,
                angle: bang,
                highlight_color: bhc,
                highlight_alpha: bha,
                shadow_color: bsc,
                shadow_alpha: bsa,
                blur_x: bx,
                blur_y: by,
                strength: bst,
                quality: bq,
                placement: bp,
                knockout: bk,
            },
        ) => Some(FilterSpec::Bevel {
            distance: lerp(*ad, *bd, t).clamp(-8192.0, 8192.0),
            angle: lerp(*aang, *bang, t).clamp(-1e9, 1e9),
            highlight_color: lerp_rgb(*ahc, *bhc),
            highlight_alpha: lerp(*aha, *bha, t).clamp(0.0, 1.0),
            shadow_color: lerp_rgb(*asc, *bsc),
            shadow_alpha: lerp(*asa, *bsa, t).clamp(0.0, 1.0),
            blur_x: lerp(*ax, *bx, t).clamp(0.0, 255.0),
            blur_y: lerp(*ay, *by, t).clamp(0.0, 255.0),
            strength: lerp(*ast, *bst, t).clamp(0.0, 255.0),
            quality: pick_quality(*aq, *bq),
            placement: if use_end { bp.clone() } else { ap.clone() },
            knockout: if use_end { *bk } else { *ak },
        }),
        (
            FilterSpec::GradientGlow {
                distance: ad,
                angle: aang,
                colors: ac,
                alphas: aa,
                ratios: ar,
                blur_x: ax,
                blur_y: ay,
                strength: ast,
                quality: aq,
                placement: ap,
                knockout: ak,
            },
            FilterSpec::GradientGlow {
                distance: bd,
                angle: bang,
                colors: bc,
                alphas: ba,
                ratios: br,
                blur_x: bx,
                blur_y: by,
                strength: bst,
                quality: bq,
                placement: bp,
                knockout: bk,
            },
        ) => {
            let (colors, alphas, ratios) = interpolate_gradient_stops(ac, aa, ar, bc, ba, br, t);
            Some(FilterSpec::GradientGlow {
                distance: lerp(*ad, *bd, t).clamp(-8192.0, 8192.0),
                angle: lerp(*aang, *bang, t).clamp(-1e9, 1e9),
                colors,
                alphas,
                ratios,
                blur_x: lerp(*ax, *bx, t).clamp(0.0, 255.0),
                blur_y: lerp(*ay, *by, t).clamp(0.0, 255.0),
                strength: lerp(*ast, *bst, t).clamp(0.0, 255.0),
                quality: pick_quality(*aq, *bq),
                placement: if use_end { bp.clone() } else { ap.clone() },
                knockout: if use_end { *bk } else { *ak },
            })
        }
        (
            FilterSpec::GradientBevel {
                distance: ad,
                angle: aang,
                colors: ac,
                alphas: aa,
                ratios: ar,
                blur_x: ax,
                blur_y: ay,
                strength: ast,
                quality: aq,
                placement: ap,
                knockout: ak,
            },
            FilterSpec::GradientBevel {
                distance: bd,
                angle: bang,
                colors: bc,
                alphas: ba,
                ratios: br,
                blur_x: bx,
                blur_y: by,
                strength: bst,
                quality: bq,
                placement: bp,
                knockout: bk,
            },
        ) => {
            let (colors, alphas, ratios) = interpolate_gradient_stops(ac, aa, ar, bc, ba, br, t);
            Some(FilterSpec::GradientBevel {
                distance: lerp(*ad, *bd, t).clamp(-8192.0, 8192.0),
                angle: lerp(*aang, *bang, t).clamp(-1e9, 1e9),
                colors,
                alphas,
                ratios,
                blur_x: lerp(*ax, *bx, t).clamp(0.0, 255.0),
                blur_y: lerp(*ay, *by, t).clamp(0.0, 255.0),
                strength: lerp(*ast, *bst, t).clamp(0.0, 255.0),
                quality: pick_quality(*aq, *bq),
                placement: if use_end { bp.clone() } else { ap.clone() },
                knockout: if use_end { *bk } else { *ak },
            })
        }
        _ => None,
    }
}

/// Interpolates two single-element filter stacks at `t` (`0.0..=1.0`) without allocating
/// synthetic timelines or cloning element geometry.
pub(crate) fn interpolate_element_filters(
    a: &[FilterSpec],
    b: &[FilterSpec],
    t: f64,
) -> Vec<FilterSpec> {
    if a == b {
        return a.to_vec();
    }
    let t = t.clamp(0.0, 1.0);
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    if a.len() == b.len()
        && let Some(interpolated) = a
            .iter()
            .zip(b)
            .map(|(fa, fb)| interpolate_filter(fa, fb, t))
            .collect::<Option<Vec<_>>>()
    {
        return interpolated;
    }

    let na = a.len();
    let nb = b.len();
    let cols = nb + 1;
    let mut dp = vec![0usize; (na + 1) * cols];
    for i in (0..na).rev() {
        for j in (0..nb).rev() {
            dp[i * cols + j] = if can_pair_filters(&a[i], &b[j]) {
                1 + dp[(i + 1) * cols + (j + 1)]
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }

    let mut pairs = Vec::with_capacity(na.min(nb));
    let (mut i, mut j) = (0usize, 0usize);
    while i < na && j < nb {
        if can_pair_filters(&a[i], &b[j]) && dp[i * cols + j] == 1 + dp[(i + 1) * cols + (j + 1)] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if dp[i * cols + (j + 1)] >= dp[(i + 1) * cols + j] {
            j += 1;
        } else {
            i += 1;
        }
    }

    let mut out = Vec::with_capacity(na + nb);
    let (mut a_cursor, mut b_cursor) = (0usize, 0usize);
    for (ai, bj) in pairs {
        for fa in &a[a_cursor..ai] {
            let dummy = zero_dummy_filter(fa);
            if let Some(interp) = interpolate_filter(fa, &dummy, t) {
                out.push(interp);
            } else if t < 1.0 {
                out.push(fa.clone());
            }
        }
        for fb in &b[b_cursor..bj] {
            let dummy = zero_dummy_filter(fb);
            if let Some(interp) = interpolate_filter(&dummy, fb, t) {
                out.push(interp);
            } else if t > 0.0 {
                out.push(fb.clone());
            }
        }
        if let Some(interp) = interpolate_filter(&a[ai], &b[bj], t) {
            out.push(interp);
        }
        a_cursor = ai + 1;
        b_cursor = bj + 1;
    }
    for fa in &a[a_cursor..] {
        let dummy = zero_dummy_filter(fa);
        if let Some(interp) = interpolate_filter(fa, &dummy, t) {
            out.push(interp);
        } else if t < 1.0 {
            out.push(fa.clone());
        }
    }
    for fb in &b[b_cursor..] {
        let dummy = zero_dummy_filter(fb);
        if let Some(interp) = interpolate_filter(&dummy, fb, t) {
            out.push(interp);
        } else if t > 0.0 {
            out.push(fb.clone());
        }
    }
    out.truncate(MAX_OBJECT_FILTERS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::{
        Easing, Element, Keyframe, Layer, LayerProperties, TweenKind, sample_layer,
    };

    #[test]
    fn shared_filter_interpolation_matches_core_sample_layer() {
        let a = vec![
            FilterSpec::Blur {
                blur_x: 4.0,
                blur_y: 8.0,
                quality: 1,
            },
            FilterSpec::Glow {
                color: 0xFF0000,
                alpha: 0.8,
                blur_x: 10.0,
                blur_y: 10.0,
                strength: 2.0,
                quality: 2,
                inner: false,
                knockout: false,
            }
            .with_enabled(false),
        ];
        let b = vec![
            FilterSpec::DropShadow {
                distance: 12.0,
                angle: 45.0,
                color: 0x0000FF,
                alpha: 0.6,
                blur_x: 6.0,
                blur_y: 6.0,
                strength: 1.0,
                quality: 3,
                inner: false,
                knockout: false,
                hide_object: false,
            },
            FilterSpec::Blur {
                blur_x: 20.0,
                blur_y: 16.0,
                quality: 2,
            },
            FilterSpec::Glow {
                color: 0x00FF00,
                alpha: 1.0,
                blur_x: 20.0,
                blur_y: 20.0,
                strength: 4.0,
                quality: 3,
                inner: true,
                knockout: false,
            },
        ];

        let ea = Element {
            id: "probe".into(),
            filters: a.clone(),
            ..Element::default()
        };
        let eb = Element {
            id: "probe".into(),
            filters: b.clone(),
            ..Element::default()
        };
        let layer = Layer {
            id: "l".into(),
            name: String::new(),
            visible: true,
            locked: false,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    elements: vec![ea],
                    tween: Some(Easing::Linear),
                    tween_kind: TweenKind::Classic,
                    ..Default::default()
                },
                Keyframe {
                    frame: 4,
                    elements: vec![eb],
                    ..Default::default()
                },
            ],
            properties: LayerProperties::default(),
        };

        for step in 0..=4 {
            let t = f64::from(step) / 4.0;
            let got = interpolate_element_filters(&a, &b, t);
            let expected = sample_layer(&layer, step)[0].filters.clone();
            assert_eq!(got, expected, "mismatch at step {step} (t={t})");
        }
    }
}
