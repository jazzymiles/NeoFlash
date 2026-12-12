//! Shared SWF text selection, font coverage and Flash HTML serialization.

use super::*;
use neoflash_core::{TextFieldState, TextFieldType, TextFormat};
use std::fmt::Write as _;

#[cfg(test)]
mod tests;

pub(super) type Face = (String, bool, bool);

fn face(format: &TextFormat) -> Face {
    (format.font.clone(), format.bold, format.italic)
}

fn needs_markup(format: &TextFormat) -> bool {
    format.underline
        || format.bullet
        || !format.url.is_empty()
        || format.letter_spacing != 0.0
        || format.block_indent != 0.0
        || !format.tab_stops.is_empty()
}

/// Outlining an addressable field would break e.g. score.text = "...". A field
/// with format runs can also carry links, selection and other live behaviour.
pub(super) fn outline(element: &Element, options: &SwfPublishOptions) -> bool {
    options.outline_text
        && element.name.trim().is_empty()
        && match &element.kind {
            ElementKind::Text { .. } => true,
            ElementKind::TextBox { format, .. } => {
                format.field_options().is_none() && !needs_markup(format)
            }
            _ => false,
        }
}

pub(super) struct TextPlan {
    pub field: TextFieldState,
    pub base: Face,
    pub editable: bool,
    pub html: bool,
    pub device: bool,
}

impl TextPlan {
    /// Use the same UTF-16 ranges for glyph collection and HTML. In particular,
    /// fill gaps with the default format before taking slices of the UTF-8 text.
    pub fn new(element: &Element) -> Self {
        let mut field = TextFieldState::from_kind(&element.kind).expect("text element");
        let mut has_options = false;
        if let ElementKind::TextBox { text, format, .. } = &element.kind
            && let Some(opts) = format.field_options()
        {
            has_options = true;
            if text.contains('\r') && !opts.format_runs.is_empty() {
                (field.text, field.format_runs) =
                    neoflash_core::normalize_text_and_runs(text, &opts.format_runs);
                field.format = field.default_format.clone();
                field.normalize_runs();
            }
        }
        // Some authored faces include weight/slant in their PostScript name
        // only. Flash also needs the style bits on DefineFont3 and HTML runs.
        for format in std::iter::once(&mut field.format)
            .chain(std::iter::once(&mut field.default_format))
            .chain(field.format_runs.iter_mut().map(|run| &mut run.format))
        {
            (format.bold, format.italic) =
                crate::fonts::font_name_style(&format.font, format.bold, format.italic);
        }
        let html = field.html || !field.format_runs.is_empty() || needs_markup(&field.format);
        let named = !element.name.trim().is_empty();
        let editable = named
            || has_options
            || html
            || field.word_wrap
            || field.format.align_mode().is_some()
            || field.format.kerning.is_some();
        let mut base = face(&field.format);
        // HTML <b>/<i> add emphasis to the inherited style. If the first run
        // is bold but later runs are regular, start from the unstyled face.
        for run in &field.format_runs {
            base.1 &= run.format.bold;
            base.2 &= run.format.italic;
        }
        // A subset of the initial string cannot satisfy arbitrary text input
        // or script assignments. Honor device fonts on live fields. Static
        // labels imported with only run/typography settings get real glyphs.
        let live = named || field.variable.is_some() || field.field_type == TextFieldType::Input;
        let device = editable
            && ((!field.embed_fonts && live) || field.text.chars().any(|ch| ch.len_utf16() == 2));
        Self {
            field,
            base,
            editable,
            html,
            device,
        }
    }

    pub fn spans(&self, mut visit: impl FnMut(&TextFormat, &str)) {
        let text = &self.field.text;
        if self.field.format_runs.is_empty() {
            visit(&self.field.format, text);
            return;
        }
        let mut chars = text.char_indices();
        let mut start = 0;
        let mut units = 0;
        let mut end = 0;
        for run in &self.field.format_runs {
            while units < run.end {
                let Some((offset, ch)) = chars.next() else {
                    break;
                };
                end = offset + ch.len_utf8();
                units += ch.len_utf16() as u32;
            }
            if end > start {
                visit(&run.format, &text[start..end]);
                start = end;
            }
        }
    }

    pub fn faces(&self) -> BTreeSet<Face> {
        let mut faces = BTreeSet::from([self.base.clone()]);
        self.spans(|format, _| {
            faces.insert(face(format));
        });
        faces
    }

    pub fn dimensions(&self) -> (f64, f64) {
        if let Some(size) = self.field.box_size {
            (size.width, size.height)
        } else {
            let size = self.field.format.size;
            let lines = self.field.text.split('\n');
            let longest = lines
                .clone()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0);
            (
                (longest as f64 * size * 0.65).max(40.0),
                (size * lines.count() as f64 * 1.4).max(20.0),
            )
        }
    }

    pub fn initial_text(&self) -> String {
        if !self.html {
            return self.field.text.replace('\n', "\r");
        }
        let mut out = String::new();
        let mut paragraph = None;
        self.spans(|format, span| {
            for part in span.split_inclusive('\n') {
                let line_break = part.ends_with('\n');
                let text = part.strip_suffix('\n').unwrap_or(part);
                let close = *paragraph.get_or_insert_with(|| {
                    if format.bullet {
                        out.push_str("<li>");
                        "</li>"
                    } else if format.effective_align_mode()
                        != self.field.format.effective_align_mode()
                    {
                        let _ = write!(out, "<p align=\"{}\">", format.effective_align_mode());
                        "</p>"
                    } else {
                        ""
                    }
                });
                if !text.is_empty() {
                    html_span(&mut out, text, format, &self.field.format);
                }
                if line_break {
                    if close.is_empty() || text.is_empty() {
                        out.push_str("<br>");
                    }
                    out.push_str(close);
                    paragraph = None;
                }
            }
        });
        if let Some(close) = paragraph {
            out.push_str(close);
        }
        out
    }

    pub fn csm_settings(&self, id: u16) -> Option<Vec<u8>> {
        let field = &self.field;
        if self.device || field.anti_alias_type != "advanced" {
            return None;
        }
        let grid = match field.grid_fit_type.as_str() {
            "none" => 0,
            "subpixel" => 2,
            _ => 1,
        };
        let mut w = SwfBitWriter::new();
        w.u16(id);
        w.u8(0x40 | grid << 3);
        w.f32(field.thickness as f32);
        w.f32(field.sharpness as f32);
        w.u8(0);
        Some(w.buf)
    }
}

fn escape(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

/// Flash's supported markup carries run style separately from the native
/// DefineEditText layout. Never interpret authored plain text as markup.
fn html_span(out: &mut String, text: &str, fmt: &TextFormat, base: &TextFormat) {
    let layout = fmt.left_margin != base.left_margin
        || fmt.right_margin != base.right_margin
        || fmt.leading != base.leading
        || fmt.indent != base.indent
        || fmt.block_indent != 0.0
        || !fmt.tab_stops.is_empty();
    if layout {
        let _ = write!(
            out,
            "<textformat leftmargin=\"{}\" rightmargin=\"{}\" indent=\"{}\" blockindent=\"{}\" leading=\"{}\"",
            fmt.left_margin, fmt.right_margin, fmt.indent, fmt.block_indent, fmt.leading
        );
        if !fmt.tab_stops.is_empty() {
            out.push_str(" tabstops=\"");
            for (i, stop) in fmt.tab_stops.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                let _ = write!(out, "{stop}");
            }
            out.push('"');
        }
        out.push('>');
    }
    out.push_str("<font face=\"");
    escape(out, &fmt.font);
    let _ = write!(
        out,
        "\" size=\"{}\" color=\"#{:06x}\"",
        fmt.size,
        fmt.color & 0xFFFFFF
    );
    if fmt.letter_spacing != 0.0 {
        let _ = write!(out, " letterspacing=\"{}\"", fmt.letter_spacing);
    }
    if let Some(kern) = fmt.kerning {
        let _ = write!(out, " kerning=\"{}\"", u8::from(kern));
    }
    out.push('>');
    if !fmt.url.is_empty() {
        out.push_str("<a href=\"");
        escape(out, &fmt.url);
        if !fmt.target_str().is_empty() {
            out.push_str("\" target=\"");
            escape(out, fmt.target_str());
        }
        out.push_str("\">");
    }
    if fmt.bold {
        out.push_str("<b>");
    }
    if fmt.italic {
        out.push_str("<i>");
    }
    if fmt.underline {
        out.push_str("<u>");
    }
    escape(out, text);
    if fmt.underline {
        out.push_str("</u>");
    }
    if fmt.italic {
        out.push_str("</i>");
    }
    if fmt.bold {
        out.push_str("</b>");
    }
    if !fmt.url.is_empty() {
        out.push_str("</a>");
    }
    out.push_str("</font>");
    if layout {
        out.push_str("</textformat>");
    }
}

pub(super) fn preflight(
    element: &Element,
    options: &SwfPublishOptions,
    strict: bool,
    issues: &BTreeMap<Face, Font3Issue>,
    report: &mut FlaCompatibilityReport,
    location: &str,
) {
    use crate::fla_preflight::FlaFeatureDisposition::{
        Approximated, Blocking, Converted, Exact, Outlined,
    };
    let mut add = |code: &str, status, message: &str| {
        report.push(
            code,
            FlaCompatibilityCategory::TextAndFonts,
            status,
            location,
            message,
        );
    };
    if outline(element, options) {
        add(
            "swf_text_outlined",
            Outlined,
            "Static text is converted to vector contours.",
        );
        return;
    }
    let plan = TextPlan::new(element);
    let field = &plan.field;
    if !plan.device && field.text.chars().any(|ch| ch.len_utf16() == 2) {
        add(
            "swf_text_requires_outlines",
            Blocking,
            "The SWF DefineFont3 code table cannot store supplementary characters. Enable outline_text for this static label.",
        );
        return;
    }
    if (field.format.size * 20.0).round() > f64::from(u16::MAX) {
        add(
            "swf_text_size_limit",
            Blocking,
            "The font size exceeds the SWF 65535-twip limit. Reduce it and scale the text instance instead.",
        );
        return;
    }
    let mut invalid_string =
        field.text.contains('\0') || field.variable.as_deref().is_some_and(|s| s.contains('\0'));
    plan.spans(|format, _| {
        invalid_string |= format.url.contains('\0') || format.target_str().contains('\0');
    });
    if invalid_string {
        add(
            "swf_text_invalid_string",
            Blocking,
            "Remove NUL characters from the text, variable name or link before exporting SWF.",
        );
        return;
    }
    let mut substituted = false;
    for face in plan.faces() {
        if face.0.contains('\0') || face.0.len() > u8::MAX as usize {
            add(
                "swf_text_font_name_limit",
                Blocking,
                "DefineFont3 requires a font family name of at most 255 UTF-8 bytes without NUL characters.",
            );
            return;
        }
        if plan.device {
            if !field.embed_fonts && !matches!(face.0.as_str(), "_sans" | "_serif" | "_typewriter")
            {
                add(
                    "swf_text_device_font",
                    Converted,
                    &format!(
                        "This live field uses the device font '{}'. Its appearance depends on the player's installed fonts. Enable font embedding for consistent glyphs.",
                        face.0
                    ),
                );
            }
            continue;
        }
        if let Some(Font3Issue::Resolved {
            substitution: Some(replacement),
            ..
        }) = issues.get(&face)
        {
            substituted = true;
            add(
                "swf_font_substituted",
                Approximated,
                &format!(
                    "Embedded glyphs from '{replacement}' for '{}' ({}). The requested face or complete glyph coverage is unavailable. The SWF retains the authored font name.",
                    face.0,
                    match (face.1, face.2) {
                        (true, true) => "bold italic",
                        (true, false) => "bold",
                        (false, true) => "italic",
                        _ => "regular",
                    }
                ),
            );
        }
        if field.embed_fonts
            && matches!(
                issues.get(&face),
                Some(Font3Issue::Resolved {
                    system_subset: true,
                    ..
                })
            )
        {
            add(
                "swf_text_system_subset",
                Converted,
                &format!(
                    "'{}' embeds the authored characters and available printable ASCII. Add the font to the project to include additional characters for runtime text.",
                    face.0
                ),
            );
        }
        if let Some(Font3Issue::Unavailable(message)) = issues.get(&face) {
            add(
                "swf_text_requires_outlines",
                Blocking,
                &format!(
                    "Cannot embed '{}': {message}. Choose a font covering these characters or outline static text.",
                    face.0
                ),
            );
            return;
        }
    }
    if !plan.editable {
        add(
            "swf_font3_embedded",
            if substituted { Approximated } else { Exact },
            "DefineText2 uses embedded DefineFont3 glyphs and advances.",
        );
        return;
    }
    let approximation = if strict { Blocking } else { Approximated };
    if plan.device && field.embed_fonts {
        add(
            "swf_text_device_fallback",
            approximation,
            "DefineFont3 only maps BMP characters. This field uses device fonts so supplementary characters and text interaction are retained.",
        );
    }
    if field.restrict.is_some() {
        add(
            "swf_text_restrict",
            approximation,
            "DefineEditText has no character restriction flag. Set the field's restrict property in ActionScript to enforce the input filter.",
        );
    }
    if field.max_chars > u32::from(u16::MAX) {
        add(
            "swf_text_length_limit",
            approximation,
            "DefineEditText limits maxChars to 65535.",
        );
    }
    let viewport = &field.as2_viewport;
    if matches!(viewport.auto_size.as_str(), "right" | "center") {
        add(
            "swf_text_autosize",
            approximation,
            "DefineEditText preserves AutoSize as a boolean. Set autoSize in ActionScript to retain the selected anchor.",
        );
    }
    if viewport.border != viewport.background
        || (viewport.border && (viewport.border_color != 0 || field.border_width != 1.0))
        || (viewport.background && viewport.background_color != 0xffffff)
    {
        add(
            "swf_text_border",
            approximation,
            "DefineEditText combines the border and background in one flag with default colors and line width.",
        );
    }
    if field.column_count > 1
        || field.orientation != "horizontal"
        || field.direction != "ltr"
        || field.vertical_align != "top"
        || field.highlight
        || field.strikethrough
        || field.superscript
        || field.subscript
        || field.baseline_shift != 0.0
        || [
            field.padding_left,
            field.padding_right,
            field.padding_top,
            field.padding_bottom,
        ]
        .iter()
        .any(|&v| v != 2.0)
    {
        add(
            "swf_text_layout",
            approximation,
            "Classic SWF fields retain text and runs using horizontal layout, a two-pixel gutter and standard decorations.",
        );
    }
    if plan.html {
        add(
            "swf_text_html",
            Converted,
            "DefineEditText retains links and styled text as escaped Flash HTML with per-run font, size, color and emphasis.",
        );
    } else {
        add(
            "swf_text_field",
            Converted,
            "DefineEditText retains the field's content, layout and interaction.",
        );
    }
}
