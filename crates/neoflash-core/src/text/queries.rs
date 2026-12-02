use serde::{Deserialize, Serialize};

use super::graphemes::utf16_byte;
use super::layout::effective_run_format;
use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextQuery {
    FirstCharInParagraph { char_index: i64 },
    ParagraphLength { char_index: i64 },
    LineIndexAtPoint { x: f64, y: f64 },
    CharBoundaries { char_index: i64 },
    CharIndexAtPoint { x: f64, y: f64 },
    GetFormat { begin: i64, end: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextCharBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn paragraph_range(text: &str, char_index: i64) -> Option<(u32, u32)> {
    if char_index < 0 {
        return None;
    }
    let wanted = char_index as u64;
    let mut para_start = 0u32;
    let mut offset = 0u32;
    for ch in text.chars() {
        offset += ch.len_utf16() as u32;
        if ch == '\n' {
            if wanted < u64::from(offset) {
                return Some((para_start, offset - para_start));
            }
            para_start = offset;
        }
    }
    if wanted < u64::from(offset) {
        Some((para_start, offset - para_start))
    } else {
        None
    }
}

struct LineCharSpan {
    start: u32,
    end: u32,
    glyph_x: f64,
    glyph_width: f64,
    cell_left: f64,
    cell_right: f64,
}

fn raw_measured<M>(
    strings: &[String],
    format: &TextFormat,
    measure: &mut M,
) -> Result<Vec<f64>, TextError>
where
    M: FnMut(&[String], &TextFormat) -> Result<Vec<f64>, TextError>,
{
    let result = measure(strings, format)?;
    if result.len() != strings.len() || result.iter().any(|w| !w.is_finite() || *w < 0. || *w > 1e9)
    {
        return Err(error(
            "font measurement must return one finite width in 0..=1e9 per string",
        ));
    }
    Ok(result)
}

/// Shape/measure a contiguous style run of `chars` in `O(m)` time and memory (`RT-87`) without
/// allocating `m` cumulative prefix strings (`O(m^2)`). Uses deduplicated single-character and
/// adjacent kerning/ligature pair measurements plus a single full-run measurement so pairwise
/// kerning, ligature advances, and total run width remain exact.
fn shape_run_cumulative_widths<M>(
    chars: &[char],
    display_as_password: bool,
    format: &TextFormat,
    measure: &mut M,
) -> Result<Vec<f64>, TextError>
where
    M: FnMut(&[String], &TextFormat) -> Result<Vec<f64>, TextError>,
{
    if chars.is_empty() {
        return Ok(Vec::new());
    }
    let display_str_for = |ch: char| -> String {
        if display_as_password {
            std::iter::repeat_n('*', ch.len_utf16()).collect()
        } else {
            ch.to_string()
        }
    };
    if chars.len() == 1 {
        let single = [display_str_for(chars[0])];
        let raw = raw_measured(&single, format, measure)?;
        return Ok(vec![raw[0].max(0.0)]);
    }

    let mut batch: Vec<String> = Vec::new();
    let mut index_by_str: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut intern = |s: String| -> usize {
        if let Some(&idx) = index_by_str.get(&s) {
            idx
        } else {
            let idx = batch.len();
            index_by_str.insert(s.clone(), idx);
            batch.push(s);
            idx
        }
    };

    let mut single_indices = Vec::with_capacity(chars.len());
    let mut full_run = String::with_capacity(chars.len() * 2);
    let mut disp_units: Vec<String> = Vec::with_capacity(chars.len());
    for &ch in chars {
        let s = display_str_for(ch);
        full_run.push_str(&s);
        single_indices.push(intern(s.clone()));
        disp_units.push(s);
    }

    let use_pairs = format.kerning != Some(false);
    let mut pair_indices = Vec::with_capacity(if use_pairs { chars.len() - 1 } else { 0 });
    if use_pairs {
        for pair in disp_units.windows(2) {
            let mut p = String::with_capacity(pair[0].len() + pair[1].len());
            p.push_str(&pair[0]);
            p.push_str(&pair[1]);
            pair_indices.push(intern(p));
        }
    }
    let full_idx = intern(full_run);

    let raw = raw_measured(&batch, format, measure)?;
    let mut advances = Vec::with_capacity(chars.len());
    advances.push(raw[single_indices[0]].max(0.0));
    for i in 1..chars.len() {
        let adv = if use_pairs {
            let pair_w = raw[pair_indices[i - 1]];
            let prev_w = raw[single_indices[i - 1]];
            (pair_w - prev_w).max(0.0)
        } else {
            raw[single_indices[i]].max(0.0)
        };
        advances.push(adv);
    }

    let sum_adv: f64 = advances.iter().sum();
    let target_raw = raw[full_idx].max(0.0);
    if sum_adv > 1e-9 && (target_raw - sum_adv).abs() > 1e-6 {
        let scale = target_raw / sum_adv;
        for a in &mut advances {
            *a *= scale;
        }
    }

    let mut widths = Vec::with_capacity(chars.len());
    let mut acc = 0.0_f64;
    for (idx, adv) in advances.into_iter().enumerate() {
        acc += adv;
        let spaced = (acc + (idx as f64) * format.letter_spacing).max(0.0);
        widths.push(spaced);
    }
    Ok(widths)
}

fn line_char_spans<M>(
    field: &TextFieldState,
    line: &TextLine,
    measure: &mut M,
) -> Result<Vec<LineCharSpan>, TextError>
where
    M: FnMut(&[String], &TextFormat) -> Result<Vec<f64>, TextError>,
{
    if line.text.is_empty() {
        return Ok(Vec::new());
    }
    let source_slice = {
        let start_byte = utf16_byte(&field.text, line.start)?;
        let end_byte = utf16_byte(&field.text, line.end)?;
        &field.text[start_byte..end_byte]
    };
    let source_chars: Vec<char> = source_slice
        .chars()
        .filter(|ch| !(field.multiline && *ch == '\n'))
        .collect();
    if source_chars.is_empty() {
        return Ok(Vec::new());
    }

    enum Segment {
        Run {
            chars: Vec<char>,
            start_utf16: u32,
            format: TextFormat,
        },
        Tab {
            utf16_offset: u32,
            format: TextFormat,
        },
    }

    let split_tabs = !field.format.tab_stops.is_empty();
    let has_runs = !field.format_runs.is_empty();
    let mut segments: Vec<Segment> = Vec::new();
    let mut cur_offset = line.start;
    for ch in source_chars {
        let ch_u16 = ch.len_utf16() as u32;
        let base_fmt = if has_runs {
            field.format_at_utf16_offset(cur_offset as usize)
        } else {
            field.format.clone()
        };
        let eff_fmt = effective_run_format(&base_fmt, field);
        if split_tabs && ch == '\t' {
            segments.push(Segment::Tab {
                utf16_offset: cur_offset,
                format: eff_fmt,
            });
        } else if let Some(Segment::Run {
            chars,
            format: prev_fmt,
            ..
        }) = segments.last_mut()
            && *prev_fmt == eff_fmt
        {
            chars.push(ch);
        } else {
            segments.push(Segment::Run {
                chars: vec![ch],
                start_utf16: cur_offset,
                format: eff_fmt,
            });
        }
        cur_offset += ch_u16;
    }

    let mut spans = Vec::new();
    let mut x = 0.0_f64;
    for seg in segments {
        match seg {
            Segment::Run {
                chars,
                start_utf16,
                format,
            } => {
                let widths = shape_run_cumulative_widths(
                    &chars,
                    field.display_as_password,
                    &format,
                    measure,
                )?;
                let mut offset = start_utf16;
                for (idx, ch) in chars.iter().enumerate() {
                    let len = ch.len_utf16() as u32;
                    let prev = if idx == 0 { 0.0 } else { widths[idx - 1] };
                    let next = widths[idx];
                    let gap = if idx == 0 { 0.0 } else { format.letter_spacing };
                    let glyph_left = (prev + gap).clamp(0.0, next);
                    spans.push(LineCharSpan {
                        start: offset,
                        end: offset + len,
                        glyph_x: line.x + x + glyph_left,
                        glyph_width: (next - glyph_left).max(0.0),
                        cell_left: line.x + x + prev.min(next),
                        cell_right: line.x + x + next.max(prev),
                    });
                    offset += len;
                }
                if let Some(&last_w) = widths.last() {
                    x += last_w;
                }
            }
            Segment::Tab {
                utf16_offset,
                format,
            } => {
                let next_stop = field
                    .format
                    .tab_stops
                    .iter()
                    .copied()
                    .find(|stop| *stop > x)
                    .unwrap_or_else(|| {
                        let origin = field.format.tab_stops.last().copied().unwrap_or(0.);
                        let step = format.size * 4.;
                        origin + ((x - origin) / step).floor().max(0.) * step + step
                    });
                spans.push(LineCharSpan {
                    start: utf16_offset,
                    end: utf16_offset + 1,
                    glyph_x: line.x + x,
                    glyph_width: (next_stop - x).max(0.0),
                    cell_left: line.x + x,
                    cell_right: line.x + next_stop.max(x),
                });
                x = next_stop;
            }
        }
    }
    Ok(spans)
}

/// Lay out a text field once and return each character's glyph bounding box in field coordinates.
pub fn layout_char_boxes<M>(
    field: &TextFieldState,
    mut measure: M,
) -> Result<Vec<(char, TextCharBox)>, TextError>
where
    M: FnMut(&[String], &TextFormat) -> Result<Vec<f64>, TextError>,
{
    let layout = layout_text(field, &mut measure)?;
    let mut out = Vec::new();
    for line in &layout.lines {
        let spans = line_char_spans(field, line, &mut measure)?;
        for span in spans {
            let start_byte = utf16_byte(&field.text, span.start)?;
            let end_byte = utf16_byte(&field.text, span.end)?;
            if let Some(ch) = field.text[start_byte..end_byte].chars().next() {
                out.push((
                    ch,
                    TextCharBox {
                        x: span.glyph_x,
                        y: line.y,
                        width: span.glyph_width,
                        height: line.height,
                    },
                ));
            }
        }
    }
    Ok(out)
}

pub fn query_text<M>(
    field: &TextFieldState,
    query: &TextQuery,
    mut measure: M,
) -> Result<serde_json::Value, TextError>
where
    M: FnMut(&[String], &TextFormat) -> Result<Vec<f64>, TextError>,
{
    field.validate()?;
    match *query {
        TextQuery::FirstCharInParagraph { char_index } => Ok(serde_json::json!(
            paragraph_range(&field.text, char_index).map_or(-1, |(start, _)| start as i32)
        )),
        TextQuery::ParagraphLength { char_index } => Ok(serde_json::json!(
            paragraph_range(&field.text, char_index).map_or(-1, |(_, len)| len as i32)
        )),
        TextQuery::LineIndexAtPoint { x, y } => {
            if !x.is_finite() || !y.is_finite() || field.text.is_empty() {
                return Ok(serde_json::json!(-1));
            }
            if let Some(box_size) = field.box_size
                && (x < 0.0 || y < 0.0 || x > box_size.width || y > box_size.height)
            {
                return Ok(serde_json::json!(-1));
            }
            let layout = layout_text(field, &mut measure)?;
            let row_advance = layout.line_height.max(0.0);
            for (idx, line) in layout.lines.iter().enumerate() {
                let bottom = line.y + row_advance.max(line.height);
                let left = field.box_size.map_or(line.x, |_| 2.0_f64.min(line.x));
                let right = field.box_size.map_or(line.x + line.width, |b| {
                    (b.width - 2.0).max(line.x + line.width)
                });
                if y >= line.y && y < bottom && x >= left && x <= right {
                    return Ok(serde_json::json!(idx as i32));
                }
            }
            Ok(serde_json::json!(-1))
        }
        TextQuery::CharBoundaries { char_index } => {
            let total_utf16 = field.text.encode_utf16().count() as i64;
            if char_index < 0 || char_index >= total_utf16 {
                return Ok(serde_json::Value::Null);
            }
            let target = char_index as u32;
            let layout = layout_text(field, &mut measure)?;
            let Some(line) = layout
                .lines
                .iter()
                .find(|line| target >= line.start && target < line.end)
            else {
                return Ok(serde_json::Value::Null);
            };
            let spans = line_char_spans(field, line, &mut measure)?;
            if let Some(span) = spans
                .iter()
                .find(|span| target >= span.start && target < span.end)
            {
                return Ok(serde_json::json!(TextCharBox {
                    x: span.glyph_x,
                    y: line.y,
                    width: span.glyph_width,
                    height: line.height,
                }));
            }
            // Trailing newline character on a multiline line.
            Ok(serde_json::json!(TextCharBox {
                x: line.x + line.width,
                y: line.y,
                width: 0.0,
                height: line.height,
            }))
        }
        TextQuery::CharIndexAtPoint { x, y } => {
            if !x.is_finite() || !y.is_finite() || field.text.is_empty() {
                return Ok(serde_json::json!(-1));
            }
            if let Some(box_size) = field.box_size
                && (x < 0.0 || y < 0.0 || x > box_size.width || y > box_size.height)
            {
                return Ok(serde_json::json!(-1));
            }
            let layout = layout_text(field, &mut measure)?;
            let row_advance = layout.line_height.max(0.0);
            for line in &layout.lines {
                let bottom = line.y + row_advance.max(line.height);
                if y >= line.y && y < bottom {
                    let spans = line_char_spans(field, line, &mut measure)?;
                    for (idx, span) in spans.iter().enumerate() {
                        let hit = if idx + 1 == spans.len() {
                            x >= span.cell_left && x <= span.cell_right
                        } else {
                            x >= span.cell_left && x < span.cell_right
                        };
                        if hit {
                            return Ok(serde_json::json!(span.start as i32));
                        }
                    }
                    return Ok(serde_json::json!(-1));
                }
            }
            Ok(serde_json::json!(-1))
        }
        TextQuery::GetFormat { begin, end } => field.merged_format_json(begin, end),
    }
}
