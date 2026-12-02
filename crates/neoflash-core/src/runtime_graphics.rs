//! Bounded runtime drawing state. Paint batches are owned by one display object.
use crate::{
    Color, ColorTransform, ElementKind, FillRule, PathCommand, PixelRef, RuntimeDrawKind,
    validate_path_commands,
};
use serde::{Deserialize, Serialize};

pub const MAX_GRAPHICS_COMMANDS: usize = 100_000;
pub const MAX_GRAPHICS_OPS: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradientKind {
    #[default]
    Linear,
    Radial,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradientSpread {
    #[default]
    Extend,
    Reflect,
    Repeat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineCaps {
    #[default]
    Round,
    None,
    Square,
}

impl LineCaps {
    pub fn is_round(&self) -> bool {
        matches!(self, Self::Round)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineJoints {
    #[default]
    Round,
    Bevel,
    Miter,
}

impl LineJoints {
    pub fn is_round(&self) -> bool {
        matches!(self, Self::Round)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineScaleMode {
    #[default]
    Normal,
    None,
    Vertical,
    Horizontal,
}

impl LineScaleMode {
    pub fn is_normal(&self) -> bool {
        matches!(self, Self::Normal)
    }
}

pub fn default_miter_limit() -> f64 {
    3.0
}

pub fn is_default_miter_limit(value: &f64) -> bool {
    (*value - 3.0).abs() < 1e-12
}

impl GradientSpread {
    pub fn is_extend(&self) -> bool {
        matches!(self, Self::Extend)
    }

    pub fn apply(self, u: f64) -> f64 {
        if !u.is_finite() {
            return 0.0;
        }
        match self {
            Self::Extend => u.clamp(0.0, 1.0),
            Self::Repeat => {
                if (0.0..=1.0).contains(&u) {
                    u
                } else {
                    u.rem_euclid(1.0)
                }
            }
            Self::Reflect => {
                if (0.0..=1.0).contains(&u) {
                    u
                } else {
                    let period = u.rem_euclid(2.0);
                    if period <= 1.0 { period } else { 2.0 - period }
                }
            }
        }
    }
}
fn is_false(v: &bool) -> bool {
    !*v
}

fn srgb_u8_to_linear(c: u8) -> f64 {
    let s = f64::from(c) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_u8(l: f64) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let s = if l <= 0.0031308 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradientStop {
    pub ratio: u8,
    pub color: Color,
}

/// Canonical gradient coordinates are ±819.2 for linear endpoints and radius
/// 819.2 for radial paints. The matrix maps that space into local path coordinates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradientPaint {
    pub kind: GradientKind,
    pub matrix: [f64; 6],
    pub stops: Vec<GradientStop>,
    pub focal_point_ratio: f64,
    #[serde(default, skip_serializing_if = "GradientSpread::is_extend")]
    pub spread: GradientSpread,
    #[serde(default, skip_serializing_if = "is_false")]
    pub linear_rgb: bool,
}

impl GradientPaint {
    pub fn validate(&self) -> Result<(), &'static str> {
        let spec = GradientSpec {
            kind: self.kind,
            colors: self
                .stops
                .iter()
                .map(|s| {
                    (u32::from(s.color[0]) << 16)
                        | (u32::from(s.color[1]) << 8)
                        | u32::from(s.color[2])
                })
                .collect(),
            alphas: self
                .stops
                .iter()
                .map(|s| f64::from(s.color[3]) / 255.)
                .collect(),
            ratios: self.stops.iter().map(|s| f64::from(s.ratio)).collect(),
            matrix: self.matrix,
            spread_method: match self.spread {
                GradientSpread::Extend => "pad".into(),
                GradientSpread::Reflect => "reflect".into(),
                GradientSpread::Repeat => "repeat".into(),
            },
            interpolation_method: if self.linear_rgb {
                "linearRGB".into()
            } else {
                "rgb".into()
            },
            focal_point_ratio: self.focal_point_ratio,
        };
        spec.validate()
    }

    /// Computes the raw (unclamped) gradient coordinate `u` at local point `(x, y)`,
    /// where `0.0..=1.0` spans the canonical gradient range (`-819.2..=819.2` for linear,
    /// `0..=819.2` from focal point to boundary for radial).
    pub fn raw_unit_at(&self, x: f64, y: f64) -> Option<f64> {
        let [a, b, c, d, tx, ty] = self.matrix;
        let det = a * d - b * c;
        if det == 0. || self.stops.is_empty() {
            return None;
        }
        let x = x - tx;
        let y = y - ty;
        let gx = (d * x - c * y) / det / 819.2;
        let gy = (-b * x + a * y) / det / 819.2;
        let u = match self.kind {
            GradientKind::Linear => (gx + 1.) * 0.5,
            GradientKind::Radial => {
                let f = self.focal_point_ratio;
                let dx = gx - f;
                let qa = f * f - 1.;
                let qb = 2. * f * dx;
                let qc = dx * dx + gy * gy;
                let r = if qc == 0. {
                    0.
                } else if qa.abs() < 1e-12 {
                    if qb == 0. { 1. } else { -qc / qb }
                } else {
                    (-qb - (qb * qb - 4. * qa * qc).max(0.).sqrt()) / (2. * qa)
                };
                if self.spread == GradientSpread::Extend {
                    r
                } else {
                    r.max(0.)
                }
            }
        };
        Some(u)
    }

    /// Samples the gradient stop ramp at a unit coordinate `u` (`0.0..=1.0` for the primary span),
    /// honoring both `spread` (`Extend` / `Reflect` / `Repeat`) and `linear_rgb` interpolation.
    pub fn sample_at_unit(&self, u: f64) -> Color {
        if self.stops.is_empty() {
            return [0; 4];
        }
        let t = self.spread.apply(u).clamp(0., 1.) * 255.;
        let first = &self.stops[0];
        if t <= f64::from(first.ratio) {
            return first.color;
        }
        for pair in self.stops.windows(2) {
            let (left, right) = (&pair[0], &pair[1]);
            if t <= f64::from(right.ratio) {
                let span = f64::from(right.ratio.saturating_sub(left.ratio));
                if span == 0. {
                    return right.color;
                }
                let f = (t - f64::from(left.ratio)) / span;
                if self.linear_rgb {
                    return [
                        linear_to_srgb_u8(
                            srgb_u8_to_linear(left.color[0])
                                + (srgb_u8_to_linear(right.color[0])
                                    - srgb_u8_to_linear(left.color[0]))
                                    * f,
                        ),
                        linear_to_srgb_u8(
                            srgb_u8_to_linear(left.color[1])
                                + (srgb_u8_to_linear(right.color[1])
                                    - srgb_u8_to_linear(left.color[1]))
                                    * f,
                        ),
                        linear_to_srgb_u8(
                            srgb_u8_to_linear(left.color[2])
                                + (srgb_u8_to_linear(right.color[2])
                                    - srgb_u8_to_linear(left.color[2]))
                                    * f,
                        ),
                        (f64::from(left.color[3])
                            + (f64::from(right.color[3]) - f64::from(left.color[3])) * f)
                            .round()
                            .clamp(0., 255.) as u8,
                    ];
                }
                return std::array::from_fn(|i| {
                    (f64::from(left.color[i])
                        + (f64::from(right.color[i]) - f64::from(left.color[i])) * f)
                        .round()
                        .clamp(0., 255.) as u8
                });
            }
        }
        self.stops.last().unwrap().color
    }

    /// Shared native paint sampling; the browser uses the equivalent Canvas brush.
    pub fn sample(&self, x: f64, y: f64) -> Color {
        let Some(u) = self.raw_unit_at(x, y) else {
            return [0; 4];
        };
        self.sample_at_unit(self.spread.apply(u))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradientSpec {
    pub kind: GradientKind,
    pub colors: Vec<u32>,
    pub alphas: Vec<f64>,
    pub ratios: Vec<f64>,
    pub matrix: [f64; 6],
    pub spread_method: String,
    pub interpolation_method: String,
    pub focal_point_ratio: f64,
}
impl GradientSpec {
    fn validate(&self) -> Result<(), &'static str> {
        let count = self.colors.len();
        if !(1..=15).contains(&count) || self.alphas.len() != count || self.ratios.len() != count {
            return Err("Graphics gradients require 1..15 equally sized colors, alphas and ratios");
        }
        if !matches!(self.spread_method.as_str(), "pad" | "reflect" | "repeat")
            || !matches!(self.interpolation_method.as_str(), "rgb" | "linearRGB")
        {
            return Err(
                "Graphics gradients require spreadMethod in pad/reflect/repeat and interpolationMethod in rgb/linearRGB",
            );
        }
        if self.colors.iter().any(|c| *c > 0xff_ffff)
            || self
                .alphas
                .iter()
                .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
        {
            return Err("Gradient colors must be uint24 and alpha in 0..=1");
        }
        if self
            .ratios
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=255.0).contains(v) || v.fract() != 0.)
            || self.ratios.windows(2).any(|p| p[0] > p[1])
        {
            return Err("Gradient ratios must be nondecreasing integers in 0..=255");
        }
        let [a, b, c, d, _, _] = self.matrix;
        let det = a * d - b * c;
        if self
            .matrix
            .iter()
            .enumerate()
            .any(|(i, v)| !v.is_finite() || v.abs() > if i < 4 { 1e4 } else { 1e9 })
            || det == 0.
            || !det.is_finite()
            || [a / det, b / det, c / det, d / det]
                .iter()
                .any(|v| !v.is_finite())
        {
            return Err(
                "Gradient matrix must be finite, invertible, with linear values within ±10000 and translation within ±1e9",
            );
        }
        if !self.focal_point_ratio.is_finite() || !(-1.0..=1.0).contains(&self.focal_point_ratio) {
            return Err("Gradient focalPointRatio must be finite in -1..=1");
        }
        Ok(())
    }
    fn paint(&self) -> GradientPaint {
        GradientPaint {
            kind: self.kind,
            matrix: self.matrix,
            focal_point_ratio: self.focal_point_ratio,
            stops: self
                .colors
                .iter()
                .zip(&self.alphas)
                .zip(&self.ratios)
                .map(|((&c, &a), &ratio)| GradientStop {
                    ratio: ratio as u8,
                    color: color(c, a),
                })
                .collect(),
            spread: match self.spread_method.as_str() {
                "reflect" => GradientSpread::Reflect,
                "repeat" => GradientSpread::Repeat,
                _ => GradientSpread::Extend,
            },
            linear_rgb: self.interpolation_method == "linearRGB",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitmapFillSpec {
    pub pixel_ref: PixelRef,
    pub matrix: [f64; 6],
    pub repeat: bool,
    pub smoothing: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitmapPaint {
    pub pixel_ref: PixelRef,
    pub width: u32,
    pub height: u32,
    pub revision: String,
    pub matrix: [f64; 6],
    pub repeat: bool,
    pub smoothing: bool,
    pub color_transform: ColorTransform,
}

fn validate_paint_matrix(matrix: &[f64; 6], err: &'static str) -> Result<(), &'static str> {
    let [a, b, c, d, _, _] = *matrix;
    let det = a * d - b * c;
    if matrix
        .iter()
        .enumerate()
        .any(|(i, v)| !v.is_finite() || v.abs() > if i < 4 { 1e4 } else { 1e9 })
        || det == 0.
        || !det.is_finite()
        || [a / det, b / det, c / det, d / det]
            .iter()
            .any(|v| !v.is_finite())
    {
        return Err(err);
    }
    Ok(())
}

impl BitmapFillSpec {
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_paint_matrix(
            &self.matrix,
            "Bitmap fill matrix must be finite, invertible, with linear values within ±10000 and translation within ±1e9",
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum GraphicsOp {
    Clear,
    BeginFill {
        color: u32,
        alpha: f64,
    },
    BeginBitmapFill {
        bitmap: BitmapFillSpec,
    },
    BeginGradientFill {
        gradient: GradientSpec,
    },
    LineGradientStyle {
        gradient: GradientSpec,
    },
    LineBitmapStyle {
        bitmap: BitmapFillSpec,
    },
    EndFill,
    LineStyle {
        width: Option<f64>,
        color: u32,
        alpha: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pixel_hinting: bool,
        #[serde(default, skip_serializing_if = "LineScaleMode::is_normal")]
        scale_mode: LineScaleMode,
        #[serde(default, skip_serializing_if = "LineCaps::is_round")]
        caps: LineCaps,
        #[serde(default, skip_serializing_if = "LineJoints::is_round")]
        joints: LineJoints,
        #[serde(
            default = "default_miter_limit",
            skip_serializing_if = "is_default_miter_limit"
        )]
        miter_limit: f64,
    },
    MoveTo {
        x: f64,
        y: f64,
    },
    LineTo {
        x: f64,
        y: f64,
    },
    CurveTo {
        cx: f64,
        cy: f64,
        x: f64,
        y: f64,
    },
    CubicCurveTo {
        cx1: f64,
        cy1: f64,
        cx2: f64,
        cy2: f64,
        x: f64,
        y: f64,
    },
    DrawPath {
        commands: Vec<PathCommand>,
        fill_rule: FillRule,
    },
    DrawRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    DrawEllipse {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    DrawRoundRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        ellipse_width: f64,
        ellipse_height: f64,
    },
    DrawRoundRectComplex {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        top_left_radius: f64,
        top_right_radius: f64,
        bottom_left_radius: f64,
        bottom_right_radius: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Paint {
    Solid(Color),
    Gradient(GradientPaint),
    Bitmap(BitmapFillSpec),
}
impl Paint {
    fn cost(&self) -> usize {
        match self {
            Self::Solid(_) => 0,
            Self::Gradient(p) => p.stops.len(),
            Self::Bitmap(_) => 1,
        }
    }
    fn draw_fill(
        &self,
        pixels: &crate::pixels::PixelArena,
        commands: Vec<PathCommand>,
        fill_rule: FillRule,
        transform: crate::ColorTransform,
    ) -> RuntimeDrawKind {
        match self {
            Self::Solid(color) => RuntimeDrawKind::Element(ElementKind::Path {
                commands,
                fill_rule,
                fill: transform.apply(*color),
                stroke: [0; 4],
                stroke_width: 0.,
            }),
            Self::Gradient(paint) => {
                let mut gradient = paint.clone();
                for stop in &mut gradient.stops {
                    stop.color = transform.apply(stop.color);
                }
                RuntimeDrawKind::GradientPath {
                    commands,
                    fill_rule,
                    fill: [0; 4],
                    stroke: [0; 4],
                    fill_gradient: Some(gradient),
                    stroke_gradient: None,
                    fill_bitmap: None,
                    stroke_bitmap: None,
                    stroke_width: 0.,
                    stroke_caps: LineCaps::Round,
                    stroke_joints: LineJoints::Round,
                    stroke_miter_limit: 3.0,
                    stroke_pixel_hinting: false,
                    stroke_scale_mode: LineScaleMode::Normal,
                    stroke_hairline: false,
                }
            }
            Self::Bitmap(spec) => {
                let paint = if let Ok(info) = pixels.info(&spec.pixel_ref)
                    && !info.disposed
                {
                    Some(BitmapPaint {
                        pixel_ref: spec.pixel_ref.clone(),
                        width: info.width,
                        height: info.height,
                        revision: info.revision,
                        matrix: spec.matrix,
                        repeat: spec.repeat,
                        smoothing: spec.smoothing,
                        color_transform: transform,
                    })
                } else {
                    None
                };
                RuntimeDrawKind::GradientPath {
                    commands,
                    fill_rule,
                    fill: [0; 4],
                    stroke: [0; 4],
                    fill_gradient: None,
                    stroke_gradient: None,
                    fill_bitmap: paint,
                    stroke_bitmap: None,
                    stroke_width: 0.,
                    stroke_caps: LineCaps::Round,
                    stroke_joints: LineJoints::Round,
                    stroke_miter_limit: 3.0,
                    stroke_pixel_hinting: false,
                    stroke_scale_mode: LineScaleMode::Normal,
                    stroke_hairline: false,
                }
            }
        }
    }
    fn draw_stroke(
        &self,
        pixels: &crate::pixels::PixelArena,
        commands: Vec<PathCommand>,
        fill_rule: FillRule,
        style: &Stroke,
        transform: crate::ColorTransform,
    ) -> RuntimeDrawKind {
        let custom_style = style.pixel_hinting
            || !style.scale_mode.is_normal()
            || !style.caps.is_round()
            || !style.joints.is_round()
            || !is_default_miter_limit(&style.miter_limit)
            || style.hairline;
        match self {
            Self::Solid(color) if !custom_style => RuntimeDrawKind::Element(ElementKind::Path {
                commands,
                fill_rule,
                fill: [0; 4],
                stroke: transform.apply(*color),
                stroke_width: style.width,
            }),
            Self::Solid(color) => RuntimeDrawKind::GradientPath {
                commands,
                fill_rule,
                fill: [0; 4],
                stroke: transform.apply(*color),
                fill_gradient: None,
                stroke_gradient: None,
                fill_bitmap: None,
                stroke_bitmap: None,
                stroke_width: style.width,
                stroke_caps: style.caps,
                stroke_joints: style.joints,
                stroke_miter_limit: style.miter_limit,
                stroke_pixel_hinting: style.pixel_hinting,
                stroke_scale_mode: style.scale_mode,
                stroke_hairline: style.hairline,
            },
            Self::Gradient(paint) => {
                let mut gradient = paint.clone();
                for stop in &mut gradient.stops {
                    stop.color = transform.apply(stop.color);
                }
                RuntimeDrawKind::GradientPath {
                    commands,
                    fill_rule,
                    fill: [0; 4],
                    stroke: [0; 4],
                    fill_gradient: None,
                    stroke_gradient: Some(gradient),
                    fill_bitmap: None,
                    stroke_bitmap: None,
                    stroke_width: style.width,
                    stroke_caps: style.caps,
                    stroke_joints: style.joints,
                    stroke_miter_limit: style.miter_limit,
                    stroke_pixel_hinting: style.pixel_hinting,
                    stroke_scale_mode: style.scale_mode,
                    stroke_hairline: style.hairline,
                }
            }
            Self::Bitmap(spec) => {
                let paint = if let Ok(info) = pixels.info(&spec.pixel_ref)
                    && !info.disposed
                {
                    Some(BitmapPaint {
                        pixel_ref: spec.pixel_ref.clone(),
                        width: info.width,
                        height: info.height,
                        revision: info.revision,
                        matrix: spec.matrix,
                        repeat: spec.repeat,
                        smoothing: spec.smoothing,
                        color_transform: transform,
                    })
                } else {
                    None
                };
                RuntimeDrawKind::GradientPath {
                    commands,
                    fill_rule,
                    fill: [0; 4],
                    stroke: [0; 4],
                    fill_gradient: None,
                    stroke_gradient: None,
                    fill_bitmap: None,
                    stroke_bitmap: paint.map(Box::new),
                    stroke_width: style.width,
                    stroke_caps: style.caps,
                    stroke_joints: style.joints,
                    stroke_miter_limit: style.miter_limit,
                    stroke_pixel_hinting: style.pixel_hinting,
                    stroke_scale_mode: style.scale_mode,
                    stroke_hairline: style.hairline,
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Stroke {
    width: f64,
    paint: Paint,
    pixel_hinting: bool,
    scale_mode: LineScaleMode,
    caps: LineCaps,
    joints: LineJoints,
    miter_limit: f64,
    hairline: bool,
}
#[derive(Clone, Debug)]
struct StrokeRun {
    style: Stroke,
    commands: Vec<PathCommand>,
    open: bool,
}
#[derive(Clone, Debug, Default)]
struct Group {
    fill: Option<Paint>,
    fill_rule: FillRule,
    commands: Vec<PathCommand>,
    open: bool,
    strokes: Vec<StrokeRun>,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct GraphicsState {
    groups: Vec<Group>,
    stroke: Option<Stroke>,
    pen: [f64; 2],
    /// Counts stored commands and paint runs, including invisible pending paths.
    cost: usize,
}

fn color(value: u32, alpha: f64) -> Color {
    [
        (value >> 16) as u8,
        (value >> 8) as u8,
        value as u8,
        (alpha * 255.).round() as u8,
    ]
}
fn valid_number(value: f64) -> bool {
    value.is_finite() && value.abs() <= 1e9
}

impl GraphicsOp {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        use GraphicsOp::*;
        let coordinates: Vec<f64> = match self {
            Clear | EndFill => vec![],
            BeginBitmapFill { bitmap } | LineBitmapStyle { bitmap } => {
                bitmap.validate()?;
                vec![]
            }
            BeginGradientFill { gradient } | LineGradientStyle { gradient } => {
                gradient.validate()?;
                vec![]
            }
            BeginFill { color, alpha } | LineStyle { color, alpha, .. } => {
                if *color > 0xff_ffff || !alpha.is_finite() || !(0.0..=1.0).contains(alpha) {
                    return Err("Graphics color must be uint24 and alpha in 0..=1");
                }
                if let LineStyle {
                    width: Some(width),
                    miter_limit,
                    ..
                } = self
                {
                    if !width.is_finite() || *width < 0. || *width > 255. {
                        return Err("Graphics stroke thickness must be finite in 0..=255");
                    }
                    if !miter_limit.is_finite() {
                        return Err("Graphics stroke miterLimit must be finite");
                    }
                }
                vec![]
            }
            MoveTo { x, y } | LineTo { x, y } => vec![*x, *y],
            CurveTo { cx, cy, x, y } => vec![*cx, *cy, *x, *y],
            CubicCurveTo {
                cx1,
                cy1,
                cx2,
                cy2,
                x,
                y,
            } => vec![*cx1, *cy1, *cx2, *cy2, *x, *y],
            DrawPath { commands, .. } => {
                if commands.len() > MAX_GRAPHICS_COMMANDS {
                    return Err("Graphics drawPath exceeds 100000 commands");
                }
                let mut checked = Vec::with_capacity(commands.len() + 1);
                checked.push(PathCommand::MoveTo { x: 0., y: 0. });
                checked.extend_from_slice(commands);
                validate_path_commands(&checked).map_err(
                    |_| "Graphics drawPath requires finite bounded commands and a move after close",
                )?;
                vec![]
            }
            DrawRoundRect {
                x,
                y,
                width,
                height,
                ellipse_width,
                ellipse_height,
            } => {
                if *width < 0. || *height < 0. || *ellipse_width < 0. || *ellipse_height < 0. {
                    return Err("Graphics round rectangle dimensions must be nonnegative");
                }
                vec![
                    *x,
                    *y,
                    *width,
                    *height,
                    *x + *width,
                    *y + *height,
                    *ellipse_width,
                    *ellipse_height,
                ]
            }
            DrawRoundRectComplex {
                x,
                y,
                width,
                height,
                top_left_radius,
                top_right_radius,
                bottom_left_radius,
                bottom_right_radius,
            } => {
                let [tl, tr, bl, br] = [
                    *top_left_radius,
                    *top_right_radius,
                    *bottom_left_radius,
                    *bottom_right_radius,
                ];
                if *width < 0. || *height < 0. || [tl, tr, bl, br].iter().any(|v| *v < 0.) {
                    return Err(
                        "Graphics complex round rectangle dimensions/radii must be nonnegative",
                    );
                }
                if tl + tr > *width || bl + br > *width || tl + bl > *height || tr + br > *height {
                    return Err("Complex round rectangle corner radii must fit without overlap");
                }
                vec![
                    *x,
                    *y,
                    *width,
                    *height,
                    *x + *width,
                    *y + *height,
                    tl,
                    tr,
                    bl,
                    br,
                ]
            }
            DrawRect {
                x,
                y,
                width,
                height,
            }
            | DrawEllipse {
                x,
                y,
                width,
                height,
            } => {
                if *width < 0. || *height < 0. {
                    return Err("Graphics dimensions must be nonnegative");
                }
                vec![*x, *y, *width, *height, *x + *width, *y + *height]
            }
        };
        if coordinates.into_iter().all(valid_number) {
            Ok(())
        } else {
            Err("Graphics coordinates must be finite and within ±1e9")
        }
    }
    /// A conservative constant-time reservation prevents quadratic path validation.
    pub(crate) fn reservation(&self) -> usize {
        match self {
            Self::Clear | Self::MoveTo { .. } | Self::LineStyle { .. } => 0,
            Self::LineGradientStyle { gradient } => gradient.colors.len(),
            Self::LineBitmapStyle { .. } => 2,
            Self::BeginFill { .. } | Self::EndFill => 1,
            Self::BeginBitmapFill { .. } => 2,
            Self::BeginGradientFill { gradient } => 1 + gradient.colors.len(),
            Self::DrawEllipse { .. } => 32,
            Self::DrawRect { .. } => 30,
            Self::DrawRoundRect { .. } | Self::DrawRoundRectComplex { .. } => 40,
            Self::DrawPath { commands, .. } => commands.len().saturating_mul(2).saturating_add(36),
            _ => 22,
        }
    }
}

impl GraphicsState {
    pub(crate) fn cost(&self) -> usize {
        self.cost + self.stroke.as_ref().map_or(0, |s| s.paint.cost())
    }
    pub(crate) fn has_stroke(&self) -> bool {
        self.stroke.is_some()
    }
    fn group(&mut self) -> &mut Group {
        if self.groups.is_empty() {
            self.groups.push(Group {
                fill_rule: FillRule::EvenOdd,
                ..Group::default()
            });
            self.cost += 1;
        }
        self.groups.last_mut().expect("group created")
    }
    fn new_group(&mut self, fill: Option<Paint>) {
        self.cost += 1 + fill.as_ref().map_or(0, Paint::cost);
        self.groups.push(Group {
            fill,
            fill_rule: FillRule::EvenOdd,
            ..Group::default()
        });
    }
    fn append(&mut self, commands: &[PathCommand], separate: bool) {
        let pen = self.pen;
        let stroke = self.stroke.clone();
        let mut added = 0;
        let group = self.group();
        if group.fill.is_some() {
            if !separate && !group.open {
                group.commands.push(PathCommand::MoveTo {
                    x: pen[0],
                    y: pen[1],
                });
                added += 1;
            }
            group.commands.extend_from_slice(commands);
            added += commands.len();
            group.open = !separate;
        }
        if let Some(style) = stroke {
            if group.strokes.last().is_none_or(|run| run.style != style) {
                added += 1 + style.paint.cost();
                group.strokes.push(StrokeRun {
                    style,
                    commands: vec![],
                    open: false,
                });
            }
            let run = group.strokes.last_mut().expect("stroke created");
            if !separate && !run.open {
                run.commands.push(PathCommand::MoveTo {
                    x: pen[0],
                    y: pen[1],
                });
                added += 1;
            }
            run.commands.extend_from_slice(commands);
            added += commands.len();
            run.open = !separate;
        }
        self.cost += added;
    }
    /// Caller validates/reserves the complete operation batch before invoking this.
    pub(crate) fn apply(&mut self, operation: &GraphicsOp) {
        use GraphicsOp::*;
        match *operation {
            Clear => *self = Self::default(),
            BeginFill {
                color: value,
                alpha,
            } => self.new_group(Some(Paint::Solid(color(value, alpha)))),
            BeginBitmapFill { ref bitmap } => self.new_group(Some(Paint::Bitmap(bitmap.clone()))),
            BeginGradientFill { ref gradient } => {
                self.new_group(Some(Paint::Gradient(gradient.paint())))
            }
            LineGradientStyle { ref gradient } => {
                if let Some(stroke) = &mut self.stroke {
                    stroke.paint = Paint::Gradient(gradient.paint());
                }
                if let Some(group) = self.groups.last_mut()
                    && let Some(run) = group.strokes.last_mut()
                {
                    run.open = false;
                }
            }
            LineBitmapStyle { ref bitmap } => {
                if let Some(stroke) = &mut self.stroke {
                    stroke.paint = Paint::Bitmap(bitmap.clone());
                }
                if let Some(group) = self.groups.last_mut()
                    && let Some(run) = group.strokes.last_mut()
                {
                    run.open = false;
                }
            }
            EndFill => self.new_group(None),
            LineStyle {
                width,
                color: value,
                alpha,
                pixel_hinting,
                scale_mode,
                caps,
                joints,
                miter_limit,
            } => {
                self.stroke = width.map(|raw_width| {
                    let hairline = raw_width == 0.0;
                    Stroke {
                        width: if hairline { 1.0 } else { raw_width },
                        paint: Paint::Solid(color(value, alpha)),
                        pixel_hinting,
                        scale_mode: if hairline {
                            LineScaleMode::None
                        } else {
                            scale_mode
                        },
                        caps,
                        joints,
                        miter_limit: miter_limit.clamp(1.0, 255.0),
                        hairline,
                    }
                });
                // Even an identical style begins a new stroke run at the current pen.
                if let Some(group) = self.groups.last_mut()
                    && let Some(run) = group.strokes.last_mut()
                {
                    run.open = false;
                }
            }
            MoveTo { x, y } => {
                self.pen = [x, y];
                if let Some(group) = self.groups.last_mut() {
                    group.open = false;
                    if let Some(run) = group.strokes.last_mut() {
                        run.open = false;
                    }
                }
            }
            LineTo { x, y } => {
                self.append(&[PathCommand::LineTo { x, y }], false);
                self.pen = [x, y];
            }
            CurveTo { cx, cy, x, y } => {
                self.append(&[PathCommand::QuadraticTo { cx, cy, x, y }], false);
                self.pen = [x, y];
            }
            CubicCurveTo {
                cx1,
                cy1,
                cx2,
                cy2,
                x,
                y,
            } => {
                self.append(
                    &[PathCommand::CubicTo {
                        cx1,
                        cy1,
                        cx2,
                        cy2,
                        x,
                        y,
                    }],
                    false,
                );
                self.pen = [x, y];
            }
            DrawPath {
                ref commands,
                fill_rule,
            } => {
                if !commands.is_empty() {
                    let fill = self.groups.last().and_then(|g| g.fill.clone());
                    self.new_group(fill);
                    self.group().fill_rule = fill_rule;
                    self.append(commands, false);
                    let mut start = self.pen;
                    for command in commands {
                        match *command {
                            PathCommand::MoveTo { x, y } => {
                                start = [x, y];
                                self.pen = [x, y];
                            }
                            PathCommand::LineTo { x, y }
                            | PathCommand::QuadraticTo { x, y, .. }
                            | PathCommand::CubicTo { x, y, .. } => self.pen = [x, y],
                            PathCommand::Close => self.pen = start,
                        }
                    }
                    if matches!(commands.last(), Some(PathCommand::Close)) {
                        let group = self.group();
                        group.open = false;
                        if let Some(run) = group.strokes.last_mut() {
                            run.open = false;
                        }
                    }
                }
            }
            DrawRoundRect {
                x,
                y,
                width,
                height,
                ellipse_width,
                ellipse_height,
            } => {
                let rx = ellipse_width.min(width) / 2.;
                let ry = ellipse_height.min(height) / 2.;
                self.append(&round_rect(x, y, width, height, [[rx, ry]; 4]), true);
            }
            DrawRoundRectComplex {
                x,
                y,
                width,
                height,
                top_left_radius,
                top_right_radius,
                bottom_left_radius,
                bottom_right_radius,
            } => {
                self.append(
                    &round_rect(
                        x,
                        y,
                        width,
                        height,
                        [
                            [top_left_radius; 2],
                            [top_right_radius; 2],
                            [bottom_right_radius; 2],
                            [bottom_left_radius; 2],
                        ],
                    ),
                    true,
                );
            }
            DrawRect {
                x,
                y,
                width,
                height,
            } => {
                self.append(
                    &[
                        PathCommand::MoveTo { x, y },
                        PathCommand::LineTo { x: x + width, y },
                        PathCommand::LineTo {
                            x: x + width,
                            y: y + height,
                        },
                        PathCommand::LineTo { x, y: y + height },
                        PathCommand::Close,
                    ],
                    true,
                );
            }
            DrawEllipse {
                x,
                y,
                width,
                height,
            } => {
                // Shared cubic approximation: the same path is rendered and picked
                // natively and in Canvas (no separate browser-only ellipse geometry).
                let k = 0.552_284_749_830_793_6;
                let rx = width / 2.;
                let ry = height / 2.;
                let cx = x + rx;
                let cy = y + ry;
                self.append(
                    &[
                        PathCommand::MoveTo {
                            x: x + width,
                            y: cy,
                        },
                        PathCommand::CubicTo {
                            cx1: x + width,
                            cy1: cy + k * ry,
                            cx2: cx + k * rx,
                            cy2: y + height,
                            x: cx,
                            y: y + height,
                        },
                        PathCommand::CubicTo {
                            cx1: cx - k * rx,
                            cy1: y + height,
                            cx2: x,
                            cy2: cy + k * ry,
                            x,
                            y: cy,
                        },
                        PathCommand::CubicTo {
                            cx1: x,
                            cy1: cy - k * ry,
                            cx2: cx - k * rx,
                            cy2: y,
                            x: cx,
                            y,
                        },
                        PathCommand::CubicTo {
                            cx1: cx + k * rx,
                            cy1: y,
                            cx2: x + width,
                            cy2: cy - k * ry,
                            x: x + width,
                            y: cy,
                        },
                        PathCommand::Close,
                    ],
                    true,
                );
            }
        }
    }
    /// Fill presence is independent of color alpha; stroke-only runs do not mask.
    pub(crate) fn mask_paths(&self) -> impl Iterator<Item = (&[PathCommand], FillRule)> {
        self.groups
            .iter()
            .filter(|group| group.fill.is_some() && group.commands.len() > 1)
            .map(|group| (group.commands.as_slice(), group.fill_rule))
    }
    pub(crate) fn alpha_mask_components(
        &self,
        pixels: &crate::pixels::PixelArena,
        color: crate::ColorTransform,
        matrix: [f64; 6],
    ) -> Vec<crate::runtime_graph::clipping::AlphaClipComponent> {
        let mut out = Vec::new();
        for group in &self.groups {
            let Some(fill) = &group.fill else {
                continue;
            };
            if group.commands.len() <= 1 {
                continue;
            }
            match fill {
                Paint::Solid(c) => {
                    let applied = color.apply(*c);
                    out.push(crate::runtime_graph::clipping::AlphaClipComponent {
                        commands: group.commands.clone(),
                        fill_rule: group.fill_rule,
                        matrix,
                        clip_ids: vec![],
                        resource_bitmap: None,
                        alpha: f64::from(applied[3]) / 255.0,
                        fill_gradient: None,
                        fill_bitmap: None,
                        luminance: false,
                    });
                }
                Paint::Gradient(paint) => {
                    let mut gradient = paint.clone();
                    for stop in &mut gradient.stops {
                        stop.color = color.apply(stop.color);
                    }
                    out.push(crate::runtime_graph::clipping::AlphaClipComponent {
                        commands: group.commands.clone(),
                        fill_rule: group.fill_rule,
                        matrix,
                        clip_ids: vec![],
                        resource_bitmap: None,
                        alpha: 1.0,
                        fill_gradient: Some(gradient),
                        fill_bitmap: None,
                        luminance: false,
                    });
                }
                Paint::Bitmap(spec) => {
                    if let Ok(info) = pixels.info(&spec.pixel_ref)
                        && !info.disposed
                    {
                        out.push(crate::runtime_graph::clipping::AlphaClipComponent {
                            commands: group.commands.clone(),
                            fill_rule: group.fill_rule,
                            matrix,
                            clip_ids: vec![],
                            resource_bitmap: None,
                            alpha: 1.0,
                            fill_gradient: None,
                            fill_bitmap: Some(BitmapPaint {
                                pixel_ref: spec.pixel_ref.clone(),
                                width: info.width,
                                height: info.height,
                                revision: info.revision,
                                matrix: spec.matrix,
                                repeat: spec.repeat,
                                smoothing: spec.smoothing,
                                color_transform: color,
                            }),
                            luminance: false,
                        });
                    }
                }
            }
        }
        out
    }
    pub(crate) fn paints(&self, pixels: &crate::pixels::PixelArena) -> Vec<RuntimeDrawKind> {
        self.paints_with_color(pixels, crate::ColorTransform::default())
    }
    pub(crate) fn paints_with_color(
        &self,
        pixels: &crate::pixels::PixelArena,
        color: crate::ColorTransform,
    ) -> Vec<RuntimeDrawKind> {
        let mut paints = vec![];
        for group in &self.groups {
            if let Some(fill) = &group.fill
                && group.commands.len() > 1
                && !matches!(
                    fill,
                    Paint::Bitmap(spec)
                        if !pixels
                            .info(&spec.pixel_ref)
                            .is_ok_and(|info| !info.disposed)
                )
            {
                paints.push(fill.draw_fill(pixels, group.commands.clone(), group.fill_rule, color));
            }
            for run in &group.strokes {
                if run.commands.len() > 1
                    && !matches!(
                        &run.style.paint,
                        Paint::Bitmap(spec)
                            if !pixels
                                .info(&spec.pixel_ref)
                                .is_ok_and(|info| !info.disposed)
                    )
                {
                    paints.push(run.style.paint.draw_stroke(
                        pixels,
                        run.commands.clone(),
                        group.fill_rule,
                        &run.style,
                        color,
                    ));
                }
            }
        }
        paints
    }
}

fn round_rect(x: f64, y: f64, width: f64, height: f64, corners: [[f64; 2]; 4]) -> Vec<PathCommand> {
    let k = 0.552_284_749_830_793_6;
    let [[tlx, tly], [trx, try_], [brx, bry], [blx, bly]] = corners;
    let right = x + width;
    let bottom = y + height;
    vec![
        PathCommand::MoveTo { x: x + tlx, y },
        PathCommand::LineTo { x: right - trx, y },
        PathCommand::CubicTo {
            cx1: right - trx + k * trx,
            cy1: y,
            cx2: right,
            cy2: y + try_ - k * try_,
            x: right,
            y: y + try_,
        },
        PathCommand::LineTo {
            x: right,
            y: bottom - bry,
        },
        PathCommand::CubicTo {
            cx1: right,
            cy1: bottom - bry + k * bry,
            cx2: right - brx + k * brx,
            cy2: bottom,
            x: right - brx,
            y: bottom,
        },
        PathCommand::LineTo {
            x: x + blx,
            y: bottom,
        },
        PathCommand::CubicTo {
            cx1: x + blx - k * blx,
            cy1: bottom,
            cx2: x,
            cy2: bottom - bly + k * bly,
            x,
            y: bottom - bly,
        },
        PathCommand::LineTo { x, y: y + tly },
        PathCommand::CubicTo {
            cx1: x,
            cy1: y + tly - k * tly,
            cx2: x + tlx - k * tlx,
            cy2: y,
            x: x + tlx,
            y,
        },
        PathCommand::Close,
    ]
}

fn point_in_triangle(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> bool {
    let cross = |o: [f64; 2], u: [f64; 2], v: [f64; 2]| {
        (u[0] - o[0]) * (v[1] - o[1]) - (u[1] - o[1]) * (v[0] - o[0])
    };
    let c1 = cross(a, b, p);
    let c2 = cross(b, c, p);
    let c3 = cross(c, a, p);
    let eps = 1e-9;
    (c1 >= -eps && c2 >= -eps && c3 >= -eps) || (c1 <= eps && c2 <= eps && c3 <= eps)
}

#[derive(Clone, Copy)]
struct PreparedStrokeSeg {
    a: [f64; 2],
    b: [f64; 2],
    u: [f64; 2],
    len: f64,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

#[derive(Clone)]
struct PreparedStrokeContour {
    segs: Vec<PreparedStrokeSeg>,
    degenerate_pt: Option<[f64; 2]>,
    closed: bool,
    join_tris: Vec<([f64; 2], [f64; 2], [f64; 2])>,
    round_joins: Vec<[f64; 2]>,
}

/// Pre-flattened styled stroke geometry hoisted outside per-pixel rasterization loops (`RT-78`).
#[derive(Clone)]
pub(crate) struct PreparedStyledStroke {
    half_width: f64,
    hw_sq: f64,
    caps: LineCaps,
    contours: Vec<PreparedStrokeContour>,
}

impl PreparedStyledStroke {
    pub(crate) fn from_contours(
        contours: &[crate::FlattenedContour],
        half_width: f64,
        caps: LineCaps,
        joints: LineJoints,
        miter_limit: f64,
    ) -> Option<Self> {
        if !half_width.is_finite() || half_width <= 0.0 {
            return None;
        }
        let hw_sq = half_width * half_width;
        let eps = 1e-9;
        let pad = half_width + eps;
        let miter_limit_sq = miter_limit.max(1.0).powi(2);
        let mut prepared = Vec::with_capacity(contours.len());

        for contour in contours {
            if contour.points.len() < 2 {
                continue;
            }
            let mut segs: Vec<PreparedStrokeSeg> = Vec::with_capacity(contour.points.len());
            for edge in contour.points.windows(2) {
                let dx = edge[1][0] - edge[0][0];
                let dy = edge[1][1] - edge[0][1];
                let len = dx.hypot(dy);
                if len > 1e-12 {
                    segs.push(PreparedStrokeSeg {
                        a: edge[0],
                        b: edge[1],
                        u: [dx / len, dy / len],
                        len,
                        min_x: edge[0][0].min(edge[1][0]) - pad,
                        min_y: edge[0][1].min(edge[1][1]) - pad,
                        max_x: edge[0][0].max(edge[1][0]) + pad,
                        max_y: edge[0][1].max(edge[1][1]) + pad,
                    });
                }
            }
            if contour.closed
                && let Some(&last) = contour.points.last()
            {
                let first = contour.points[0];
                let dx = first[0] - last[0];
                let dy = first[1] - last[1];
                let len = dx.hypot(dy);
                if len > 1e-12 {
                    segs.push(PreparedStrokeSeg {
                        a: last,
                        b: first,
                        u: [dx / len, dy / len],
                        len,
                        min_x: last[0].min(first[0]) - pad,
                        min_y: last[1].min(first[1]) - pad,
                        max_x: last[0].max(first[0]) + pad,
                        max_y: last[1].max(first[1]) + pad,
                    });
                }
            }
            if segs.is_empty() {
                if matches!(caps, LineCaps::Round | LineCaps::Square) {
                    prepared.push(PreparedStrokeContour {
                        segs,
                        degenerate_pt: Some(contour.points[0]),
                        closed: contour.closed,
                        join_tris: Vec::new(),
                        round_joins: Vec::new(),
                    });
                }
                continue;
            }
            let join_count = if contour.closed && segs.len() >= 2 {
                segs.len()
            } else {
                segs.len().saturating_sub(1)
            };
            let mut join_tris = Vec::new();
            let mut round_joins = Vec::new();
            for idx in 0..join_count {
                let v = segs[idx].b;
                let u1 = segs[idx].u;
                let u2 = segs[(idx + 1) % segs.len()].u;
                match joints {
                    LineJoints::Round => round_joins.push(v),
                    LineJoints::Bevel | LineJoints::Miter => {
                        let cross = u1[0] * u2[1] - u1[1] * u2[0];
                        if cross.abs() <= 1e-9 {
                            continue;
                        }
                        let sign = if cross > 0.0 { 1.0 } else { -1.0 };
                        let n1 = [sign * u1[1], -sign * u1[0]];
                        let n2 = [sign * u2[1], -sign * u2[0]];
                        let p1 = [v[0] + half_width * n1[0], v[1] + half_width * n1[1]];
                        let p2 = [v[0] + half_width * n2[0], v[1] + half_width * n2[1]];
                        let denom = 1.0 + n1[0] * n2[0] + n1[1] * n2[1];
                        if joints == LineJoints::Miter
                            && denom > 1e-9
                            && (2.0 / denom) <= miter_limit_sq + 1e-9
                        {
                            let scale = half_width / denom;
                            let pm = [
                                v[0] + scale * (n1[0] + n2[0]),
                                v[1] + scale * (n1[1] + n2[1]),
                            ];
                            join_tris.push((v, p1, pm));
                            join_tris.push((v, pm, p2));
                        } else {
                            join_tris.push((v, p1, p2));
                        }
                    }
                }
            }
            prepared.push(PreparedStrokeContour {
                segs,
                degenerate_pt: None,
                closed: contour.closed,
                join_tris,
                round_joins,
            });
        }
        Some(Self {
            half_width,
            hw_sq,
            caps,
            contours: prepared,
        })
    }

    pub(crate) fn contains(&self, point: [f64; 2]) -> bool {
        if !point[0].is_finite() || !point[1].is_finite() {
            return false;
        }
        let eps = 1e-9;
        let half_width = self.half_width;
        let hw_sq = self.hw_sq;
        let dist_sq = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);

        for contour in &self.contours {
            if let Some(p0) = contour.degenerate_pt {
                match self.caps {
                    LineCaps::Round if dist_sq(point, p0) <= hw_sq + eps => return true,
                    LineCaps::Square
                        if (point[0] - p0[0]).abs() <= half_width + eps
                            && (point[1] - p0[1]).abs() <= half_width + eps =>
                    {
                        return true;
                    }
                    _ => continue,
                }
            }
            for seg in &contour.segs {
                if point[0] < seg.min_x
                    || point[0] > seg.max_x
                    || point[1] < seg.min_y
                    || point[1] > seg.max_y
                {
                    continue;
                }
                let rx = point[0] - seg.a[0];
                let ry = point[1] - seg.a[1];
                let along = rx * seg.u[0] + ry * seg.u[1];
                let perp = (-rx * seg.u[1] + ry * seg.u[0]).abs();
                if along >= -eps && along <= seg.len + eps && perp <= half_width + eps {
                    return true;
                }
            }
            if !contour.closed && !contour.segs.is_empty() {
                let seg0 = contour.segs[0];
                let seg_last = *contour.segs.last().unwrap();
                for (origin, out_dir) in
                    [(seg0.a, [-seg0.u[0], -seg0.u[1]]), (seg_last.b, seg_last.u)]
                {
                    match self.caps {
                        LineCaps::None => {}
                        LineCaps::Round => {
                            if dist_sq(point, origin) <= hw_sq + eps {
                                return true;
                            }
                        }
                        LineCaps::Square => {
                            let rx = point[0] - origin[0];
                            let ry = point[1] - origin[1];
                            let along = rx * out_dir[0] + ry * out_dir[1];
                            let perp = (-rx * out_dir[1] + ry * out_dir[0]).abs();
                            if along >= -eps
                                && along <= half_width + eps
                                && perp <= half_width + eps
                            {
                                return true;
                            }
                        }
                    }
                }
            }
            for &v in &contour.round_joins {
                if dist_sq(point, v) <= hw_sq + eps {
                    return true;
                }
            }
            for &(a, b, c) in &contour.join_tris {
                if point_in_triangle(point, a, b, c) {
                    return true;
                }
            }
        }
        false
    }
}

/// Exact 2D stroke hit-test supporting caps (`none`/`round`/`square`), joints
/// (`round`/`bevel`/`miter`), and `miter_limit` bevel fallback.
pub fn hit_test_styled_stroke(
    commands: &[PathCommand],
    point: [f64; 2],
    half_width: f64,
    caps: LineCaps,
    joints: LineJoints,
    miter_limit: f64,
) -> bool {
    if !point[0].is_finite()
        || !point[1].is_finite()
        || !half_width.is_finite()
        || half_width <= 0.0
    {
        return false;
    }
    let Ok(contours) = crate::flatten_path(commands, crate::FlattenOptions::default()) else {
        return false;
    };
    PreparedStyledStroke::from_contours(&contours, half_width, caps, joints, miter_limit)
        .is_some_and(|prepared| prepared.contains(point))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_spread_and_linear_rgb_interpolation() {
        let mut grad = GradientPaint {
            kind: GradientKind::Linear,
            stops: vec![
                GradientStop {
                    ratio: 0,
                    color: [0, 0, 0, 255],
                },
                GradientStop {
                    ratio: 255,
                    color: [255, 255, 255, 255],
                },
            ],
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            focal_point_ratio: 0.0,
            spread: GradientSpread::Extend,
            linear_rgb: false,
        };
        assert_eq!(grad.sample_at_unit(1.5), [255, 255, 255, 255]);
        assert_eq!(grad.sample_at_unit(-0.5), [0, 0, 0, 255]);

        grad.spread = GradientSpread::Reflect;
        assert_eq!(grad.sample_at_unit(2.0), [0, 0, 0, 255]);
        assert_eq!(grad.sample_at_unit(1.5), grad.sample_at_unit(0.5));

        grad.spread = GradientSpread::Repeat;
        assert_eq!(grad.sample_at_unit(1.25), grad.sample_at_unit(0.25));

        let srgb_mid = grad.sample_at_unit(0.5)[0];
        grad.linear_rgb = true;
        let linear_mid = grad.sample_at_unit(0.5)[0];
        assert!(
            linear_mid > srgb_mid,
            "linear RGB midpoint ({linear_mid}) should be brighter in sRGB than sRGB midpoint ({srgb_mid})"
        );
    }

    #[test]
    fn styled_stroke_caps_and_joints_hit_test() {
        let line = vec![
            PathCommand::MoveTo { x: 10.0, y: 20.0 },
            PathCommand::LineTo { x: 50.0, y: 20.0 },
        ];
        // Point beyond start cap at (4, 20) with half_width = 8:
        assert!(!hit_test_styled_stroke(
            &line,
            [4.0, 20.0],
            8.0,
            LineCaps::None,
            LineJoints::Round,
            3.0
        ));
        assert!(hit_test_styled_stroke(
            &line,
            [4.0, 20.0],
            8.0,
            LineCaps::Round,
            LineJoints::Round,
            3.0
        ));
        // Corner of square cap at (3, 13): outside round circle (dist = sqrt(49+49) = 9.9 > 8), inside square cap!
        assert!(!hit_test_styled_stroke(
            &line,
            [3.0, 13.0],
            8.0,
            LineCaps::Round,
            LineJoints::Round,
            3.0
        ));
        assert!(hit_test_styled_stroke(
            &line,
            [3.0, 13.0],
            8.0,
            LineCaps::Square,
            LineJoints::Round,
            3.0
        ));

        // 90-degree corner at (50, 20): outer corner tip at (57, 13) with half_width = 8
        let corner = vec![
            PathCommand::MoveTo { x: 10.0, y: 20.0 },
            PathCommand::LineTo { x: 50.0, y: 20.0 },
            PathCommand::LineTo { x: 50.0, y: 60.0 },
        ];
        assert!(!hit_test_styled_stroke(
            &corner,
            [57.0, 13.0],
            8.0,
            LineCaps::None,
            LineJoints::Bevel,
            3.0
        ));
        assert!(hit_test_styled_stroke(
            &corner,
            [57.0, 13.0],
            8.0,
            LineCaps::None,
            LineJoints::Miter,
            2.0
        ));
        // With miter_limit = 1.0 (< sqrt(2)), 90-degree miter falls back to bevel!
        assert!(!hit_test_styled_stroke(
            &corner,
            [57.0, 13.0],
            8.0,
            LineCaps::None,
            LineJoints::Miter,
            1.0
        ));
    }
}
