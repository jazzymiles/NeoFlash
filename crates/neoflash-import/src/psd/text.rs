//! Photoshop type layers carry the text in an Action Descriptor, but store
//! character and paragraph styles in a separate PostScript-like EngineData blob.

use super::{
    Color, ElementKind, FillRule, Project, PsdDescriptorValue, PsdLayerRecord, PsdTextLayerData,
    Transform, parse_descriptor_body, read_f64_be, read_u16_be, read_u32_be,
};
use neoflash_core::{
    AuthoredTextFieldOptions, MAX_PATH_COMMANDS, MAX_TEXT_BYTES, TextAlign, TextFormat,
    TextFormatRun,
};

pub(super) fn parse_tysh_block(block: &[u8]) -> Option<PsdTextLayerData> {
    let mut pos = 0;
    if read_u16_be(block, &mut pos).ok()? != 1 {
        return None;
    }
    let mut transform = [0.; 6];
    for slot in &mut transform {
        *slot = read_f64_be(block, &mut pos).ok()?;
    }
    Transform::from_matrix(transform)?;
    let data = block.get(pos..)?;
    let mut engine = None;
    let text = if let Some(body) = data.strip_prefix(b"\0\x32\0\0\0\x10") {
        let mut end = 0;
        let descriptor = parse_descriptor_body(body, &mut end, 0)?;
        if let Some(PsdDescriptorValue::RawLen(length)) = descriptor.get("EngineData") {
            // The common descriptor parser skips raw blocks to avoid copying them.
            // Restrict the lookup to the parsed text descriptor (before the warp).
            const KEY: &[u8] = b"\0\0\0\x0aEngineDatatdta";
            if let Some(offset) = body[..end].windows(KEY.len()).position(|v| v == KEY) {
                let mut start = offset + KEY.len();
                if read_u32_be(body, &mut start).ok()? as usize == *length {
                    engine = body[..end].get(start..start.checked_add(*length)?);
                }
            }
        }
        descriptor.enum_value("Txt ")?.to_owned()
    } else if let Some(data) = data.strip_prefix(b"Txt TEXT") {
        // Compact TySh payloads used by earlier importers.
        let count = read_u32_be(data, &mut 0).ok()? as usize;
        if count > MAX_TEXT_BYTES {
            return None;
        }
        char::decode_utf16(
            data.get(4..4 + count * 2)?
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_be_bytes),
        )
        .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
    } else {
        // Never manufacture text from printable fragments of a binary descriptor.
        if data.len() > MAX_TEXT_BYTES {
            return None;
        }
        let plain = std::str::from_utf8(data).ok()?.trim_end_matches('\0');
        if plain.chars().any(|c| c.is_control() && !c.is_whitespace()) {
            return None;
        }
        plain.to_owned()
    };
    let text = text
        .trim_end_matches('\0')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if text.is_empty() || text.len() > MAX_TEXT_BYTES {
        return None;
    }
    let mut layer = PsdTextLayerData {
        text,
        font_family: "Arial".to_owned(),
        font_size: 24.,
        color: [255; 4],
        transform,
        format: None,
        box_bounds: None,
    };
    if let Some(root) = engine.and_then(|mut data| Value::read(&mut data, 0, &mut 65_536)) {
        layer.read_styles(&root);
    }
    Some(layer)
}

// A bounded reader for the dictionary, array, string and scalar subset used by
// EngineData. Keys/values borrow the source bytes. Strings must be skipped as
// whole tokens because they contain arbitrary UTF-16 bytes and escaped parens.
enum Value<'a> {
    Dict(Vec<(&'a [u8], Value<'a>)>),
    Array(Vec<Value<'a>>),
    Atom(&'a [u8]),
    Missing,
}

impl<'a> Value<'a> {
    fn token(data: &mut &'a [u8]) -> Option<&'a [u8]> {
        let end = data
            .iter()
            .position(|b| b.is_ascii_whitespace() || b"/[]<>()".contains(b))
            .unwrap_or(data.len());
        let (token, rest) = data.split_at(end);
        *data = rest;
        (!token.is_empty()).then_some(token)
    }

    fn read(data: &mut &'a [u8], depth: usize, budget: &mut usize) -> Option<Self> {
        if depth > 32 {
            return None;
        }
        *budget = budget.checked_sub(1)?;
        *data = data.trim_ascii_start();
        if let Some(rest) = data.strip_prefix(b"<<") {
            *data = rest;
            let mut items = Vec::new();
            loop {
                *data = data.trim_ascii_start();
                if let Some(rest) = data.strip_prefix(b">>") {
                    *data = rest;
                    return Some(Self::Dict(items));
                }
                *data = data.strip_prefix(b"/")?;
                let key = Self::token(data)?;
                items.push((key, Self::read(data, depth + 1, budget)?));
            }
        }
        if let Some(rest) = data.strip_prefix(b"[") {
            *data = rest;
            let mut items = Vec::new();
            loop {
                *data = data.trim_ascii_start();
                if let Some(rest) = data.strip_prefix(b"]") {
                    *data = rest;
                    return Some(Self::Array(items));
                }
                items.push(Self::read(data, depth + 1, budget)?);
            }
        }
        if let Some(string) = data.strip_prefix(b"(") {
            let mut i = 0;
            while let Some(&byte) = string.get(i) {
                match byte {
                    b')' => {
                        *data = &string[i + 1..];
                        return Some(Self::Atom(&string[..i]));
                    }
                    b'\\' => i += 2,
                    _ => i += 1,
                }
            }
            return None;
        }
        *data = data.strip_prefix(b"/").unwrap_or(data);
        Some(Self::Atom(Self::token(data)?))
    }

    fn get(&self, key: &str) -> &Self {
        if let Self::Dict(items) = self
            && let Some((_, value)) = items.iter().find(|(k, _)| *k == key.as_bytes())
        {
            return value;
        }
        &Self::Missing
    }

    fn array(&self) -> &[Self] {
        match self {
            Self::Array(list) => list,
            _ => &[],
        }
    }

    fn first(&self) -> &Self {
        self.array().first().unwrap_or(&Self::Missing)
    }

    fn number(&self) -> Option<f64> {
        let Self::Atom(raw) = self else {
            return None;
        };
        let number = std::str::from_utf8(raw).ok()?.parse::<f64>().ok()?;
        number.is_finite().then_some(number)
    }

    fn flag(&self) -> bool {
        matches!(self, Self::Atom(b"true"))
    }

    fn font_name(&self) -> Option<String> {
        let Self::Atom(raw) = self.get("Name") else {
            return None;
        };
        if raw.len() > 4096 {
            return None;
        }
        let mut bytes = raw.iter().copied();
        let mut name = Vec::new();
        while let Some(b) = bytes.next() {
            name.push(if b == b'\\' { bytes.next()? } else { b });
        }
        let font = if let Some(be) = name.strip_prefix(b"\xfe\xff") {
            let units = be
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_be_bytes)
                .collect::<Vec<_>>();
            String::from_utf16(&units).ok()?
        } else {
            String::from_utf8(name).ok()?
        };
        let font = font.trim_end_matches('\0').trim();
        (!font.is_empty() && font.len() <= 1024 && !font.chars().any(char::is_control))
            .then(|| font.to_owned())
    }

    fn color(&self) -> Option<Color> {
        let channel = |value: &Self| Some((value.number()?.clamp(0., 1.) * 255.).round() as u8);
        match self.get("Values").array() {
            [a, r, g, b] => Some([channel(r)?, channel(g)?, channel(b)?, channel(a)?]),
            [a, v] => Some([channel(v)?, channel(v)?, channel(v)?, channel(a)?]),
            _ => None,
        }
    }

    fn box_bounds(&self) -> Option<[f64; 4]> {
        let [l, t, r, b] = self.get("BoxBounds").array() else {
            return None;
        };
        let bounds = [l.number()?, t.number()?, r.number()?, b.number()?];
        (bounds.iter().all(|n| n.abs() <= 1e6) && bounds[2] > bounds[0] && bounds[3] > bounds[1])
            .then_some(bounds)
    }
}

fn rgb([r, g, b, _]: Color) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

fn character_format(style: &Value, fonts: &[Value], paragraph: &Value) -> (TextFormat, Color) {
    let index = style.get("Font").number().unwrap_or(0.) as usize;
    let mut font = fonts
        .get(index)
        .and_then(Value::font_name)
        .unwrap_or_else(|| "Arial".to_owned());
    let mut bold = style.get("FauxBold").flag();
    let mut italic = style.get("FauxItalic").flag();
    if let Some((family, face)) = font.rsplit_once('-') {
        let face = face.trim_end_matches("MT").to_ascii_lowercase();
        if !family.is_empty()
            && matches!(
                face.as_str(),
                "regular" | "roman" | "bold" | "italic" | "bolditalic" | "oblique" | "boldoblique"
            )
        {
            bold |= face.contains("bold");
            italic |= face.contains("italic") || face.contains("oblique");
            font = family.to_owned();
        }
    }
    let size = style
        .get("FontSize")
        .number()
        .filter(|v| *v > 0. && *v <= 10_000.)
        .unwrap_or(24.);
    let color = style.get("FillColor").color().unwrap_or([0, 0, 0, 255]);
    let line_height = if style.get("AutoLeading").flag() {
        paragraph.get("AutoLeading").number().unwrap_or(1.2) * size
    } else {
        style.get("Leading").number().unwrap_or_default()
    };
    let justification = paragraph.get("Justification").number().unwrap_or_default() as u8;
    let mut format = TextFormat {
        font,
        size,
        bold,
        italic,
        color: rgb(color),
        underline: style.get("Underline").flag(),
        kerning: match style.get("AutoKerning") {
            Value::Missing => None,
            value => Some(value.flag()),
        },
        // Photoshop stores thousandths of an em and the complete baseline
        // distance. NeoFlash uses pixels and adds leading on top of 1.2 em.
        letter_spacing: (style.get("Tracking").number().unwrap_or_default() * size / 1000.)
            .clamp(-1000., 1000.),
        leading: if line_height > 0. && line_height.is_finite() {
            (line_height - size * 1.2).clamp(-10_000., 10_000.)
        } else {
            0.
        },
        align: match justification {
            1 | 4 => TextAlign::Right,
            2 | 5 => TextAlign::Center,
            _ => TextAlign::Left,
        },
        ..TextFormat::default()
    };
    if (3..=6).contains(&justification) {
        format.set_align_mode(Some(
            if justification == 6 {
                "justify_all"
            } else {
                "justify"
            }
            .to_owned(),
        ));
    }
    (format, color)
}

impl PsdTextLayerData {
    fn read_styles(&mut self, root: &Value) {
        let engine = root.get("EngineDict");
        let fonts = root.get("ResourceDict").get("FontSet").array();
        let paragraph = engine
            .get("ParagraphRun")
            .get("RunArray")
            .first()
            .get("ParagraphSheet")
            .get("Properties");
        let styles = engine.get("StyleRun");
        let runs = styles.get("RunArray").array();
        let Some(first) = runs.first() else {
            return;
        };
        let style = first.get("StyleSheet").get("StyleSheetData");
        let (mut format, color) = character_format(style, fonts, paragraph);
        let mut options = AuthoredTextFieldOptions {
            padding_left: 0.,
            padding_right: 0.,
            padding_top: 0.,
            padding_bottom: 0.,
            typographic_case: match style.get("FontCaps").number().unwrap_or_default() as i32 {
                1 => "lowercase_to_small_caps",
                2 => "uppercase",
                _ => "default",
            }
            .to_owned(),
            baseline_shift: style
                .get("BaselineShift")
                .number()
                .unwrap_or_default()
                .clamp(-10_000., 10_000.),
            strikethrough: style.get("Strikethrough").flag(),
            ..AuthoredTextFieldOptions::default()
        };
        let photoshop = engine
            .get("Rendered")
            .get("Shapes")
            .get("Children")
            .first()
            .get("Cookie")
            .get("Photoshop");
        self.box_bounds = photoshop.box_bounds();

        // Run lengths include Photoshop's extra terminating paragraph mark.
        // NeoFlash ranges are UTF-16 offsets excluding that sentinel.
        let lengths = styles.get("RunLengthArray").array();
        if runs.len() == lengths.len() && (2..=1024).contains(&runs.len()) {
            let total = self.text.encode_utf16().count() as u32;
            let mut start = 0u32;
            let mut chars = self.text.chars();
            for (run, len) in runs.iter().zip(lengths) {
                let end = start
                    .saturating_add(len.number().unwrap_or_default() as u32)
                    .min(total);
                if end <= start {
                    continue;
                }
                let mut boundary = start;
                while boundary < end {
                    let Some(ch) = chars.next() else {
                        break;
                    };
                    boundary += ch.len_utf16() as u32;
                }
                if boundary != end {
                    break;
                }
                let style = run.get("StyleSheet").get("StyleSheetData");
                let (format, _) = character_format(style, fonts, paragraph);
                if let Some(prev) = options.format_runs.last_mut()
                    && prev.format == format
                {
                    prev.end = end;
                } else {
                    options
                        .format_runs
                        .push(TextFormatRun { start, end, format });
                }
                start = end;
                if end == total {
                    break;
                }
            }
            if start != total || options.format_runs.len() < 2 {
                options.format_runs.clear();
            }
        }
        self.color = color;
        self.font_family = format.font.clone();
        self.font_size = format.size;
        format.set_field_options(Some(options));
        self.format = Some(format);
    }

    pub(super) fn adjust_colors(&mut self, apply: impl Fn(Color) -> Color) {
        self.color = apply(self.color);
        if let Some(format) = &mut self.format {
            format.color = rgb(self.color);
            if let Some(mut options) = format.field_options()
                && !options.format_runs.is_empty()
            {
                for run in &mut options.format_runs {
                    let [_, r, g, b] = run.format.color.to_be_bytes();
                    run.format.color = rgb(apply([r, g, b, 255]));
                }
                format.set_field_options(Some(options));
            }
        }
    }

    pub(super) fn editable(&self, rec: &PsdLayerRecord, alpha: f64) -> (ElementKind, Transform) {
        let Some(format) = &self.format else {
            let kind = ElementKind::Text {
                text: self.text.clone(),
                font_family: self.font_family.clone(),
                font_size: self.font_size,
                color: self.color,
            };
            let mut transform = Transform::from_matrix(self.transform).unwrap_or_default();
            transform.alpha = alpha;
            return (kind, transform);
        };
        let mut matrix = self.transform;
        let [a, b, c, d, _, _] = matrix;
        let (x, y, width, height) = if let Some([l, t, r, b]) = self.box_bounds {
            (l, t, r - l, b - t)
        } else {
            // Point text is anchored at the first baseline, with the origin
            // determined by paragraph alignment. Apply local offsets *before*
            // the Photoshop transform, including when rotated or reflected.
            let line_count = self.text.split('\n').count() as f64;
            let longest = self
                .text
                .split('\n')
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(0);
            let ink_width = f64::from(rec.width()) / a.hypot(b).max(0.001);
            let width = ink_width.max(longest as f64 * self.font_size * 0.62) + self.font_size;
            let height = (f64::from(rec.height()) / c.hypot(d).max(0.001) + self.font_size).max(
                (line_count - 1.) * (self.font_size * 1.2 + format.leading) + self.font_size * 1.25,
            );
            let x = match format.align {
                TextAlign::Left => 0.,
                TextAlign::Center => -width * 0.5,
                TextAlign::Right => -width,
            };
            (x, -self.font_size * 0.8, width, height)
        };
        matrix[4] += a * x + c * y;
        matrix[5] += b * x + d * y;
        let mut transform = Transform::from_matrix(matrix).unwrap_or_else(|| Transform {
            x: f64::from(rec.left),
            y: f64::from(rec.top),
            ..Transform::default()
        });
        transform.alpha = alpha * f64::from(self.color[3]) / 255.;
        let kind = ElementKind::TextBox {
            text: self.text.clone(),
            width: width.clamp(1., 1e6),
            height: height.clamp(1., 1e6),
            format: format.clone(),
            word_wrap: self.box_bounds.is_some(),
            multiline: self.box_bounds.is_some() || self.text.contains('\n'),
        };
        (kind, transform)
    }

    pub(super) fn outlines(&self, project: &Project) -> Option<ElementKind> {
        let format = self.format.as_ref();
        let options = format.and_then(TextFormat::field_options);
        // A single path cannot preserve mixed fonts/paint or paragraph wrapping.
        // Do not expand an unbounded text field into temporary glyph paths.
        if self.box_bounds.is_some()
            || self.text.chars().count() > MAX_PATH_COMMANDS / 4
            || options.as_ref().is_some_and(|o| !o.format_runs.is_empty())
        {
            return None;
        }
        let text = if options
            .as_ref()
            .is_some_and(|o| o.typographic_case == "uppercase")
        {
            self.text.to_uppercase()
        } else {
            self.text.clone()
        };
        let commands = crate::vector_fidelity::svg_support::try_svg_text_to_outline_commands(
            project,
            &Default::default(),
            &text,
            0.,
            0.,
            &self.font_family,
            self.font_size,
            format.is_some_and(|f| f.bold),
            format.is_some_and(|f| f.italic),
            match format.map(|f| f.align) {
                Some(TextAlign::Center) => "middle",
                Some(TextAlign::Right) => "end",
                _ => "start",
            },
        )?;
        if commands.len() > MAX_PATH_COMMANDS {
            return None;
        }
        Some(ElementKind::Path {
            commands,
            fill_rule: FillRule::NonZero,
            fill: self.color,
            stroke: [0; 4],
            stroke_width: 0.,
        })
    }
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
