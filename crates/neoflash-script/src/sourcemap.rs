//! Standard Source Map v3 generation, VLQ encoding/decoding, stack trace mapping,
//! and lightweight runtime debugging (`__nfDebugStep` / `__nfDebug`).

use neoflash_core::{Script, ScriptLanguage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const BASE64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_char_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Encode raw bytes as standard Base64.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(BASE64_CHARS[((triple >> 18) & 0x3F) as usize] as char);
        out.push(BASE64_CHARS[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_CHARS[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_CHARS[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decode standard Base64 into raw bytes.
pub fn base64_decode(encoded: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = encoded
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks(4) {
        let v0 = base64_char_value(chunk[0])? as u32;
        let v1 = base64_char_value(chunk[1])? as u32;
        let v2 = if chunk[2] == b'=' {
            0
        } else {
            base64_char_value(chunk[2])? as u32
        };
        let v3 = if chunk[3] == b'=' {
            0
        } else {
            base64_char_value(chunk[3])? as u32
        };
        let triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((triple >> 16) & 0xFF) as u8);
        if chunk[2] != b'=' {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if chunk[3] != b'=' {
            out.push((triple & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Encode a single signed integer into Source Map v3 Base64 VLQ format.
pub fn encode_vlq(value: i64, out: &mut String) {
    let mut vlq = if value < 0 {
        ((-value) as u64) << 1 | 1
    } else {
        (value as u64) << 1
    };
    loop {
        let mut digit = (vlq & 0x1F) as u8;
        vlq >>= 5;
        if vlq > 0 {
            digit |= 0x20;
        }
        out.push(BASE64_CHARS[digit as usize] as char);
        if vlq == 0 {
            break;
        }
    }
}

/// Decode one signed integer from a Base64 VLQ slice, returning `(value, bytes_consumed)`.
pub fn decode_vlq(input: &str) -> Option<(i64, usize)> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    for (idx, byte) in input.bytes().enumerate() {
        let digit = base64_char_value(byte)? as u64;
        result |= (digit & 0x1F) << shift;
        shift += 5;
        if (digit & 0x20) == 0 {
            let is_negative = (result & 1) == 1;
            let magnitude = (result >> 1) as i64;
            let signed = if is_negative { -magnitude } else { magnitude };
            return Some((signed, idx + 1));
        }
    }
    None
}

/// A single decoded mapping segment (all indices 0-based, matching Source Map v3 spec).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceMappingSegment {
    pub generated_line: usize,
    pub generated_column: usize,
    pub source_index: usize,
    pub original_line: usize,
    pub original_column: usize,
    pub name_index: Option<usize>,
}

/// A resolved 1-based source location in the author's original script.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginalLocation {
    pub source: String,
    /// 1-based line number in the original source.
    pub line: usize,
    /// 1-based column number in the original source.
    pub column: usize,
    pub name: Option<String>,
}

/// A stack frame mapped back to its original authored source location.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappedStackFrame {
    pub function_name: Option<String>,
    pub source: String,
    /// 1-based original line.
    pub line: usize,
    /// 1-based original column.
    pub column: usize,
}

/// Decoded compiler mapping for hosts. Generated positions use JavaScript UTF-16 columns;
/// authored columns are Unicode characters, matching editor diagnostics. All positions are 1-based.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSourceLocation {
    pub generated_line: usize,
    pub generated_column: usize,
    pub source: String,
    pub line: usize,
    pub column: usize,
}

/// Standard Source Map v3 JSON structure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceMap {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(rename = "sourceRoot", default)]
    pub source_root: String,
    pub sources: Vec<String>,
    #[serde(rename = "sourcesContent", default)]
    pub sources_content: Vec<String>,
    pub names: Vec<String>,
    pub mappings: String,
}

impl SourceMap {
    /// Encode a list of 0-based `SourceMappingSegment`s into a Source Map v3 `mappings` string.
    pub fn from_segments(
        file: Option<String>,
        sources: Vec<String>,
        sources_content: Vec<String>,
        names: Vec<String>,
        mut segments: Vec<SourceMappingSegment>,
    ) -> Self {
        segments.sort_by_key(|s| (s.generated_line, s.generated_column));
        let max_line = segments.last().map_or(0, |s| s.generated_line);
        let mut mappings = String::new();
        let mut prev_source: i64 = 0;
        let mut prev_orig_line: i64 = 0;
        let mut prev_orig_col: i64 = 0;
        let mut prev_name: i64 = 0;
        let mut seg_idx = 0;

        for line in 0..=max_line {
            if line > 0 {
                mappings.push(';');
            }
            let mut prev_gen_col: i64 = 0;
            let mut first_in_line = true;
            while seg_idx < segments.len() && segments[seg_idx].generated_line == line {
                let seg = &segments[seg_idx];
                seg_idx += 1;
                if !first_in_line {
                    mappings.push(',');
                }
                first_in_line = false;

                encode_vlq(seg.generated_column as i64 - prev_gen_col, &mut mappings);
                prev_gen_col = seg.generated_column as i64;

                encode_vlq(seg.source_index as i64 - prev_source, &mut mappings);
                prev_source = seg.source_index as i64;

                encode_vlq(seg.original_line as i64 - prev_orig_line, &mut mappings);
                prev_orig_line = seg.original_line as i64;

                encode_vlq(seg.original_column as i64 - prev_orig_col, &mut mappings);
                prev_orig_col = seg.original_column as i64;

                if let Some(name_idx) = seg.name_index {
                    encode_vlq(name_idx as i64 - prev_name, &mut mappings);
                    prev_name = name_idx as i64;
                }
            }
        }

        Self {
            version: 3,
            file,
            source_root: String::new(),
            sources,
            sources_content,
            names,
            mappings,
        }
    }

    /// Decode VLQ `mappings` back into 0-based `SourceMappingSegment`s.
    pub fn decode_segments(&self) -> Vec<SourceMappingSegment> {
        let mut out = Vec::new();
        let mut prev_source: i64 = 0;
        let mut prev_orig_line: i64 = 0;
        let mut prev_orig_col: i64 = 0;
        let mut prev_name: i64 = 0;

        for (gen_line, line_str) in self.mappings.split(';').enumerate() {
            if line_str.is_empty() {
                continue;
            }
            let mut prev_gen_col: i64 = 0;
            for seg_str in line_str.split(',') {
                if seg_str.is_empty() {
                    continue;
                }
                let mut rest = seg_str;
                let Some((gen_col_delta, used)) = decode_vlq(rest) else {
                    break;
                };
                rest = &rest[used..];
                prev_gen_col += gen_col_delta;
                if rest.is_empty() {
                    continue;
                }
                let Some((src_delta, used)) = decode_vlq(rest) else {
                    break;
                };
                rest = &rest[used..];
                prev_source += src_delta;

                let Some((orig_line_delta, used)) = decode_vlq(rest) else {
                    break;
                };
                rest = &rest[used..];
                prev_orig_line += orig_line_delta;

                let Some((orig_col_delta, used)) = decode_vlq(rest) else {
                    break;
                };
                rest = &rest[used..];
                prev_orig_col += orig_col_delta;

                let name_index = if !rest.is_empty() {
                    if let Some((name_delta, _)) = decode_vlq(rest) {
                        prev_name += name_delta;
                        Some(prev_name.max(0) as usize)
                    } else {
                        None
                    }
                } else {
                    None
                };

                out.push(SourceMappingSegment {
                    generated_line: gen_line,
                    generated_column: prev_gen_col.max(0) as usize,
                    source_index: prev_source.max(0) as usize,
                    original_line: prev_orig_line.max(0) as usize,
                    original_column: prev_orig_col.max(0) as usize,
                    name_index,
                });
            }
        }
        out
    }

    /// Resolve a 1-based `(generated_line, generated_column)` to its 1-based `OriginalLocation`.
    pub fn lookup_original_position(
        &self,
        generated_line: usize,
        generated_column: usize,
    ) -> Option<OriginalLocation> {
        let target_line = generated_line.saturating_sub(1);
        let target_col = generated_column.saturating_sub(1);
        let segments = self.decode_segments();
        // Source Map v3 mappings never carry across generated lines. Compiler helpers
        // and wrapper code intentionally have no authored origin.
        let chosen = segments
            .iter()
            .rev()
            .find(|s| s.generated_line == target_line && s.generated_column <= target_col)
            .or_else(|| segments.iter().find(|s| s.generated_line == target_line))?;
        let source = self
            .sources
            .get(chosen.source_index)
            .cloned()
            .unwrap_or_default();
        let name = chosen
            .name_index
            .and_then(|idx| self.names.get(idx).cloned());
        Some(OriginalLocation {
            source,
            line: chosen.original_line + 1,
            column: chosen.original_column + 1,
            name,
        })
    }

    pub fn runtime_locations(&self) -> Vec<RuntimeSourceLocation> {
        let line_indices: Vec<crate::LogicalLineIndex> = self
            .sources_content
            .iter()
            .map(|text| crate::LogicalLineIndex::new(text))
            .collect();
        self.decode_segments()
            .into_iter()
            .filter_map(|segment| {
                let source = self.sources.get(segment.source_index)?.clone();
                let text = self
                    .sources_content
                    .get(segment.source_index)
                    .and_then(|src| {
                        line_indices
                            .get(segment.source_index)
                            .and_then(|idx| idx.line_slice(src, segment.original_line))
                    })
                    .unwrap_or("");
                let mut units = 0;
                let column = text
                    .chars()
                    .take_while(|c| {
                        let keep = units < segment.original_column;
                        units += c.len_utf16();
                        keep
                    })
                    .count()
                    + 1;
                Some(RuntimeSourceLocation {
                    generated_line: segment.generated_line + 1,
                    generated_column: segment.generated_column + 1,
                    source,
                    line: segment.original_line + 1,
                    column,
                })
            })
            .collect()
    }

    /// Map a runtime JavaScript stack trace string back to authored source positions.
    pub fn map_stack_trace(&self, stack: &str) -> Vec<MappedStackFrame> {
        let mut frames = Vec::new();
        for raw_line in stack.lines() {
            let trimmed = raw_line.trim();
            if let Some((fn_name, gen_line, gen_col)) = parse_stack_line(trimmed)
                && let Some(orig) = self.lookup_original_position(gen_line, gen_col)
            {
                frames.push(MappedStackFrame {
                    function_name: orig.name.or(fn_name),
                    source: orig.source,
                    line: orig.line,
                    column: orig.column,
                });
            }
        }
        frames
    }

    /// Serialize this Source Map v3 as JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("SourceMap serializes to valid JSON")
    }

    /// Base64-encoded JSON representation.
    pub fn to_base64(&self) -> String {
        base64_encode(self.to_json().as_bytes())
    }

    /// Data URL (`data:application/json;base64,...`) suitable for `sourceMappingURL`.
    pub fn to_data_url(&self) -> String {
        format!("data:application/json;base64,{}", self.to_base64())
    }

    /// Standard inline comment `//# sourceMappingURL=data:application/json;base64,...`.
    pub fn inline_comment(&self) -> String {
        format!("//# sourceMappingURL={}", self.to_data_url())
    }

    /// Parse an inline `//# sourceMappingURL=data:application/json;base64,...` comment from compiled JS.
    pub fn from_inline_comment(compiled_code: &str) -> Option<Self> {
        let marker = "//# sourceMappingURL=data:application/json";
        let idx = compiled_code.rfind(marker)?;
        let rest = &compiled_code[idx..];
        let line = rest.lines().next()?;
        let b64 = line.rsplit_once(";base64,")?.1.trim();
        let bytes = base64_decode(b64)?;
        serde_json::from_slice(&bytes).ok()
    }
}

fn parse_stack_line(line: &str) -> Option<(Option<String>, usize, usize)> {
    // Matches V8 / SpiderMonkey / JavaScriptCore (Safari) stack lines:
    // `at foo (file.js:10:5)`, `at file.js:10:5`, `foo@file.js:10:5`,
    // `global code@http://...:10:5`, `module code@http://...:10:5`, `@http://...:10:5`.
    let trimmed = line.trim();
    let has_at_prefix = trimmed.starts_with("at ");
    if !has_at_prefix
        && !trimmed.contains('@')
        && trimmed
            .split_once(": ")
            .is_some_and(|(head, _)| head.ends_with("Error") || head == "Exception")
    {
        return None;
    }
    let cleaned = trimmed.strip_prefix("at ").unwrap_or(trimmed).trim();
    let (fn_name, loc_part) =
        if has_at_prefix && let Some((before, after)) = cleaned.rsplit_once('(') {
            let name = before.trim();
            let name = name.strip_prefix("async ").unwrap_or(name).trim();
            let loc = after.trim_end_matches(')');
            ((!name.is_empty()).then(|| name.to_owned()), loc)
        } else if !has_at_prefix && let Some((before, after)) = cleaned.split_once('@') {
            let name = before.trim();
            let normalized_name = (!name.is_empty()
                && !matches!(name, "global code" | "module code" | "eval code"))
            .then(|| name.to_owned());
            (normalized_name, after.trim())
        } else {
            (None, cleaned)
        };

    if loc_part.starts_with('[') && loc_part.ends_with(']') {
        return None;
    }
    let mut parts = loc_part.rsplitn(3, ':');
    let col_str = parts.next()?;
    let line_str = parts.next()?;
    let _file_part = parts.next()?;
    let col: usize = col_str
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()?;
    let line_num: usize = line_str
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()?;
    if line_num == 0 {
        return None;
    }
    Some((fn_name, line_num, col.max(1)))
}

/// Extract identifier tokens from a line of code with their 0-based character column.
fn extract_ident_tokens(line: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut chars = line.char_indices().peekable();
    let mut byte_to_col = BTreeMap::new();
    for (char_col, (b, _)) in line.char_indices().enumerate() {
        byte_to_col.insert(b, char_col);
    }
    while let Some(&(start_byte, ch)) = chars.peek() {
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let col = *byte_to_col.get(&start_byte).unwrap_or(&0);
            let mut ident = String::new();
            while let Some(&(_, c)) = chars.peek() {
                if c.is_alphanumeric() || c == '_' || c == '$' {
                    ident.push(c);
                    chars.next();
                } else {
                    break;
                }
            }
            if !is_js_or_as_keyword(&ident) {
                out.push((ident, col));
            }
        } else {
            chars.next();
        }
    }
    out
}

fn is_js_or_as_keyword(word: &str) -> bool {
    matches!(
        word,
        "var"
            | "let"
            | "const"
            | "function"
            | "return"
            | "if"
            | "else"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "new"
            | "class"
            | "extends"
            | "implements"
            | "interface"
            | "package"
            | "public"
            | "private"
            | "protected"
            | "internal"
            | "static"
            | "override"
            | "import"
            | "export"
            | "from"
            | "as"
            | "true"
            | "false"
            | "null"
            | "undefined"
            | "void"
            | "typeof"
            | "instanceof"
            | "in"
            | "of"
            | "__neoflash_handler__"
            | "__nfFrame"
            | "__nfProgram"
            | "__nfBuiltins"
            | "__nfDebugStep"
    )
}

/// Build a Source Map v3 mapping `compiled_code` back to `original_source` in `source_name`.
pub fn build_source_map(
    source_name: &str,
    original_source: &str,
    compiled_code: &str,
) -> SourceMap {
    let orig_index = crate::LogicalLineIndex::new(original_source);
    let orig_lines: Vec<&str> = (0..orig_index.line_count())
        .filter_map(|i| orig_index.line_slice(original_source, i))
        .collect();
    let gen_index = crate::LogicalLineIndex::new(compiled_code);
    let gen_lines: Vec<&str> = (0..gen_index.line_count())
        .filter_map(|i| gen_index.line_slice(compiled_code, i))
        .collect();

    let mut names: Vec<String> = Vec::new();
    let mut name_indices: BTreeMap<String, usize> = BTreeMap::new();
    let mut intern_name = |ident: &str| -> usize {
        if let Some(&idx) = name_indices.get(ident) {
            idx
        } else {
            let idx = names.len();
            names.push(ident.to_owned());
            name_indices.insert(ident.to_owned(), idx);
            idx
        }
    };

    // Index original lines by their non-keyword identifiers so transformed lines
    // match back to their exact original source line & column.
    let orig_line_tokens: Vec<Vec<(String, usize)>> =
        orig_lines.iter().map(|l| extract_ident_tokens(l)).collect();

    let mut segments = Vec::new();
    let mut last_matched_orig_line = 0usize;

    for (gen_line_idx, gen_line) in gen_lines.iter().enumerate() {
        let trimmed = gen_line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//# sourceMappingURL=") {
            continue;
        }
        let gen_col = gen_line.chars().take_while(|c| c.is_whitespace()).count();
        let gen_tokens = extract_ident_tokens(gen_line);

        // Find the best matching original line for this generated line.
        let mut best_orig_line = None;
        let mut best_score = 0usize;

        // Check if there is an explicit `__nfDebugStep("...", line, ...)` marker on this line.
        if let Some(step_idx) = gen_line.find("__nfDebugStep(") {
            let after = &gen_line[step_idx + "__nfDebugStep(".len()..];
            if let Some((_, after_comma)) = after.split_once(',') {
                let line_digits: String = after_comma
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(one_based) = line_digits.parse::<usize>()
                    && one_based >= 1
                    && one_based <= orig_lines.len()
                {
                    best_orig_line = Some(one_based - 1);
                    best_score = 100;
                }
            }
        }

        if best_orig_line.is_none() && !gen_tokens.is_empty() {
            for (orig_idx, o_tokens) in orig_line_tokens.iter().enumerate() {
                if o_tokens.is_empty() {
                    continue;
                }
                let shared = gen_tokens
                    .iter()
                    .filter(|(gt, _)| o_tokens.iter().any(|(ot, _)| ot == gt))
                    .count();
                if shared > best_score
                    || (shared > 0
                        && shared == best_score
                        && orig_idx >= last_matched_orig_line
                        && best_orig_line.is_some_and(|b| b < last_matched_orig_line))
                {
                    best_score = shared;
                    best_orig_line = Some(orig_idx);
                }
            }
        }

        let orig_line_idx = best_orig_line.unwrap_or_else(|| {
            if orig_lines.is_empty() {
                0
            } else {
                last_matched_orig_line.min(orig_lines.len() - 1)
            }
        });
        last_matched_orig_line = orig_line_idx;

        let orig_line_str = orig_lines.get(orig_line_idx).copied().unwrap_or("");
        let orig_col = orig_line_str
            .chars()
            .take_while(|c| c.is_whitespace())
            .count();

        let first_name = orig_line_tokens
            .get(orig_line_idx)
            .and_then(|t| t.first())
            .map(|(ident, _)| intern_name(ident));

        segments.push(SourceMappingSegment {
            generated_line: gen_line_idx,
            generated_column: gen_col,
            source_index: 0,
            original_line: orig_line_idx,
            original_column: orig_col,
            name_index: first_name,
        });

        // Also emit token-level column mappings for shared identifiers on the matched line.
        if let Some(o_tokens) = orig_line_tokens.get(orig_line_idx) {
            for (g_ident, g_col) in &gen_tokens {
                if let Some((_, o_col)) = o_tokens.iter().find(|(o_ident, _)| o_ident == g_ident) {
                    let name_idx = intern_name(g_ident);
                    if *g_col != gen_col || *o_col != orig_col {
                        segments.push(SourceMappingSegment {
                            generated_line: gen_line_idx,
                            generated_column: *g_col,
                            source_index: 0,
                            original_line: orig_line_idx,
                            original_column: *o_col,
                            name_index: Some(name_idx),
                        });
                    }
                }
            }
        }
    }

    if segments.is_empty() {
        segments.push(SourceMappingSegment {
            generated_line: 0,
            generated_column: 0,
            source_index: 0,
            original_line: 0,
            original_column: 0,
            name_index: None,
        });
    }

    SourceMap::from_segments(
        Some(format!("{source_name}.js")),
        vec![source_name.to_owned()],
        vec![original_source.to_owned()],
        names,
        segments,
    )
}

/// A collision-free compiler comment prefix. Authored comments/strings cannot be mistaken
/// for emitted statement origins, including source that deliberately contains the base spelling.
pub(crate) fn marker_prefix(source: &str) -> String {
    let mut index = 0;
    loop {
        let marker = format!("/*__nf_origin_{index}:");
        if !source.contains(&marker) {
            return marker;
        }
        index += 1;
    }
}

/// Strip compiler origin comments (`/*__nf_origin_N:OFFSET*/`) from `code` while recording exact
/// v3 UTF-16 generated columns on the stripped output lines.
pub(crate) fn strip_and_map_marked_source(
    name: &str,
    source: &str,
    code: &str,
    prefix: &str,
) -> (String, SourceMap) {
    let mut mapped = strip_and_map_marked_project(code, &[(name, source, prefix)]);
    let clean = mapped.0;
    let map = mapped.1.remove(name).unwrap_or_else(|| {
        SourceMap::from_segments(None, vec![name.into()], vec![source.into()], vec![], vec![])
    });
    (clean, map)
}

pub(crate) fn strip_and_map_marked_project(
    code: &str,
    units: &[(&str, &str, &str)],
) -> (String, BTreeMap<String, SourceMap>) {
    let unit_indices: Vec<crate::LogicalLineIndex> = units
        .iter()
        .map(|&(_, source, _)| crate::LogicalLineIndex::new(source))
        .collect();
    let code_index = crate::LogicalLineIndex::new(code);
    let mut segments_by_unit: Vec<Vec<SourceMappingSegment>> = vec![Vec::new(); units.len()];
    let mut clean_code = String::with_capacity(code.len());

    for (line_idx, b) in code_index.bounds().iter().enumerate() {
        let text = &code[b.start..b.end];
        let ending = &code[b.end..b.next_start];
        let mut cursor = 0usize;
        let mut clean_utf16_col = 0usize;
        while cursor < text.len() {
            let rest = &text[cursor..];
            let mut next_hit: Option<(usize, usize, usize, usize)> = None;
            for (u_idx, &(_, _, prefix)) in units.iter().enumerate() {
                if prefix.is_empty() {
                    continue;
                }
                if let Some(rel_pos) = rest.find(prefix) {
                    let abs_start = cursor + rel_pos;
                    let after_prefix = &text[abs_start + prefix.len()..];
                    if let Some(end_rel) = after_prefix.find("*/") {
                        let offset_str = &after_prefix[..end_rel];
                        if let Ok(src_offset) = offset_str.parse::<usize>() {
                            let abs_end = abs_start + prefix.len() + end_rel + 2;
                            if next_hit.is_none_or(|(best_start, _, _, _)| abs_start < best_start) {
                                next_hit = Some((abs_start, abs_end, u_idx, src_offset));
                            }
                        }
                    }
                }
            }
            if let Some((abs_start, abs_end, u_idx, src_offset)) = next_hit {
                let chunk = &text[cursor..abs_start];
                clean_code.push_str(chunk);
                clean_utf16_col += chunk.encode_utf16().count();
                let (_, source, _) = units[u_idx];
                if src_offset <= source.len() && source.is_char_boundary(src_offset) {
                    let (original_line, original_column) =
                        unit_indices[u_idx].offset_to_line_utf16_col(source, src_offset);
                    segments_by_unit[u_idx].push(SourceMappingSegment {
                        generated_line: line_idx,
                        generated_column: clean_utf16_col,
                        source_index: 0,
                        original_line,
                        original_column,
                        name_index: None,
                    });
                }
                cursor = abs_end;
            } else {
                clean_code.push_str(rest);
                break;
            }
        }
        clean_code.push_str(ending);
    }

    let mut maps = BTreeMap::new();
    for (&(name, source, _), segments) in units.iter().zip(segments_by_unit) {
        maps.insert(
            name.to_owned(),
            SourceMap::from_segments(
                None,
                vec![name.into()],
                vec![source.into()],
                vec![],
                segments,
            ),
        );
    }
    (clean_code, maps)
}

/// Map only positions supplied by the parser/emitter, never identifier similarity.
/// Offsets in marker comments are byte offsets in the original source; v3 columns are UTF-16.
#[allow(dead_code)]
pub(crate) fn map_marked_source(name: &str, source: &str, code: &str, prefix: &str) -> SourceMap {
    let src_index = crate::LogicalLineIndex::new(source);
    let code_index = crate::LogicalLineIndex::new(code);
    let mut segments = Vec::new();
    for (line, b) in code_index.bounds().iter().enumerate() {
        let text = &code[b.start..b.end];
        for (start, _) in text.match_indices(prefix) {
            let rest = &text[start + prefix.len()..];
            let Some((offset, _)) = rest.split_once("*/") else {
                continue;
            };
            let Ok(offset) = offset.parse::<usize>() else {
                continue;
            };
            if offset > source.len() || !source.is_char_boundary(offset) {
                continue;
            }
            let (original_line, original_column) =
                src_index.offset_to_line_utf16_col(source, offset);
            let end = start + prefix.len() + rest.find("*/").unwrap() + 2;
            segments.push(SourceMappingSegment {
                generated_line: line,
                generated_column: text[..end].encode_utf16().count(),
                source_index: 0,
                original_line,
                original_column,
                name_index: None,
            });
        }
    }
    SourceMap::from_segments(
        None,
        vec![name.into()],
        vec![source.into()],
        vec![],
        segments,
    )
}

pub(crate) fn identity_source_map(name: &str, source: &str) -> SourceMap {
    let src_index = crate::LogicalLineIndex::new(source);
    let mut offsets: Vec<usize> = crate::warnings::scan_word_tokens(source)
        .into_iter()
        .map(|(_, start, _)| start)
        .collect();
    for b in src_index.bounds() {
        let text = &source[b.start..b.end];
        if let Some(first) = text.find(|c: char| !c.is_whitespace()) {
            offsets.push(b.start + first);
        }
    }
    offsets.sort_unstable();
    offsets.dedup();
    let segments = offsets
        .into_iter()
        .map(|offset| {
            let (line, column) = src_index.offset_to_line_utf16_col(source, offset);
            SourceMappingSegment {
                generated_line: line,
                generated_column: column,
                source_index: 0,
                original_line: line,
                original_column: column,
                name_index: None,
            }
        })
        .collect();
    SourceMap::from_segments(
        None,
        vec![name.into()],
        vec![source.into()],
        vec![],
        segments,
    )
}

/// Rebase an exact map when its code is embedded in a generated wrapper.
pub(crate) fn shift_map(map: &SourceMap, line: usize, column: usize) -> SourceMap {
    let mut segments = map.decode_segments();
    for s in &mut segments {
        if s.generated_line == 0 {
            s.generated_column += column;
        }
        s.generated_line += line;
    }
    SourceMap::from_segments(
        map.file.clone(),
        map.sources.clone(),
        map.sources_content.clone(),
        map.names.clone(),
        segments,
    )
}

pub(crate) fn combine_maps(maps: &[SourceMap]) -> SourceMap {
    let mut sources = Vec::new();
    let mut contents = Vec::new();
    let mut names = Vec::new();
    let mut segments = Vec::new();
    for map in maps {
        let indices: Vec<_> = map
            .sources
            .iter()
            .enumerate()
            .map(|(i, name)| {
                sources.iter().position(|s| s == name).unwrap_or_else(|| {
                    sources.push(name.clone());
                    contents.push(map.sources_content.get(i).cloned().unwrap_or_default());
                    sources.len() - 1
                })
            })
            .collect();
        let name_start = names.len();
        names.extend(map.names.iter().cloned());
        segments.extend(map.decode_segments().into_iter().map(|mut s| {
            s.source_index = indices[s.source_index];
            s.name_index = s.name_index.map(|i| i + name_start);
            s
        }));
    }
    SourceMap::from_segments(None, sources, contents, names, segments)
}

/// Relocate Oxc mappings through explicit copied byte ranges produced by the module rewriter.
/// Removed imports and generated export shims have no source span; retained declarations do.
pub(crate) fn relocate_map(
    map: &SourceMap,
    before: &str,
    after: &str,
    ranges: &[(usize, usize, usize)],
) -> SourceMap {
    let before_idx = crate::LogicalLineIndex::new(before);
    let after_idx = crate::LogicalLineIndex::new(after);
    let mut segments = Vec::new();
    for mut segment in map.decode_segments() {
        let Some(b) = before_idx.bounds().get(segment.generated_line) else {
            continue;
        };
        let text = &before[b.start..b.end];
        let mut units = 0usize;
        let mut offset = None;
        for (byte, ch) in text.char_indices() {
            if units == segment.generated_column {
                offset = Some(b.start + byte);
                break;
            }
            units += ch.len_utf16();
        }
        if offset.is_none() && units == segment.generated_column {
            offset = Some(b.end);
        }
        let Some(offset) = offset else {
            continue;
        };
        let Some((start, _, dest)) = ranges
            .iter()
            .find(|(start, end, _)| *start <= offset && offset < *end)
        else {
            continue;
        };
        let (gen_line, gen_col) = after_idx.offset_to_line_utf16_col(after, dest + offset - start);
        segment.generated_line = gen_line;
        segment.generated_column = gen_col;
        segments.push(segment);
    }
    SourceMap::from_segments(
        map.file.clone(),
        map.sources.clone(),
        map.sources_content.clone(),
        map.names.clone(),
        segments,
    )
}

/// Build a multi-source `SourceMap` for a bundle of compiled modules.
pub fn build_bundle_source_map(
    bundle_file: &str,
    modules: &[(String, String, String)], // (source_path, original_source, compiled_chunk)
    bundle_code: &str,
) -> SourceMap {
    let mut sources = Vec::new();
    let mut sources_content = Vec::new();
    let mut names = Vec::new();
    let mut name_map = BTreeMap::new();
    let mut segments = Vec::new();

    for (src_idx, (path, orig, chunk)) in modules.iter().enumerate() {
        sources.push(path.clone());
        sources_content.push(orig.clone());
        let sub_map = build_source_map(path, orig, chunk);
        let chunk_start_line = bundle_code.find(chunk.as_str()).map_or(0, |byte_idx| {
            bundle_code[..byte_idx].lines().count().saturating_sub(1)
        });
        for seg in sub_map.decode_segments() {
            let name_index = seg.name_index.and_then(|n_idx| {
                let name = sub_map.names.get(n_idx)?;
                if let Some(&existing) = name_map.get(name) {
                    Some(existing)
                } else {
                    let idx = names.len();
                    names.push(name.clone());
                    name_map.insert(name.clone(), idx);
                    Some(idx)
                }
            });
            segments.push(SourceMappingSegment {
                generated_line: chunk_start_line + seg.generated_line,
                generated_column: seg.generated_column,
                source_index: src_idx,
                original_line: seg.original_line,
                original_column: seg.original_column,
                name_index,
            });
        }
    }

    SourceMap::from_segments(
        Some(bundle_file.to_owned()),
        sources,
        sources_content,
        names,
        segments,
    )
}

/// Compiled script paired with its Source Map v3 and inline `sourceMappingURL`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledWithSourceMap {
    pub language: ScriptLanguage,
    pub source_name: String,
    /// Compiled JavaScript with trailing `//# sourceMappingURL=data:application/json;base64,...`.
    pub code: String,
    pub source_map: SourceMap,
}

/// Compiled debug-instrumented script with `__nfDebugStep(source, line, locals)` hooks
/// and Source Map v3 metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledDebugScript {
    pub language: ScriptLanguage,
    pub source_name: String,
    /// Compiled JavaScript instrumented with `__nfDebugStep` calls and inline source map.
    pub code: String,
    pub source_map: SourceMap,
    /// 1-based lines in the original source that have step/breakpoint hooks.
    pub breakable_lines: Vec<usize>,
    /// Local variable names discovered per 1-based line.
    pub locals_by_line: BTreeMap<usize, Vec<String>>,
}

/// Lightweight JavaScript runtime debug controller injected into `ProjectProgram` and debug builds.
pub fn debug_runtime_js() -> &'static str {
    r#"const __nfDebug = (function() {
  const existing = typeof globalThis !== "undefined" && globalThis.__nfDebug ? globalThis.__nfDebug : null;
  if (existing) return existing;
  const breakpoints = new Set();
  const conditions = new Map();
  const sourceMaps = new Map();
  let stepMode = false;
  let lastFrame = null;
  const traceLog = [];
  const pauseListeners = [];
  const api = {
    setBreakpoint(source, line, condition) {
      const key = `${source}:${Number(line)}`;
      breakpoints.add(key);
      if (typeof condition === "function" || typeof condition === "string") {
        conditions.set(key, condition);
      } else {
        conditions.delete(key);
      }
      return key;
    },
    removeBreakpoint(source, line) {
      const key = `${source}:${Number(line)}`;
      conditions.delete(key);
      return breakpoints.delete(key);
    },
    hasBreakpoint(source, line) {
      return breakpoints.has(`${source}:${Number(line)}`);
    },
    clearBreakpoints() {
      breakpoints.clear();
      conditions.clear();
    },
    setStepMode(enabled) {
      stepMode = Boolean(enabled);
    },
    onPause(listener) {
      if (typeof listener === "function") pauseListeners.push(listener);
      return () => {
        const idx = pauseListeners.indexOf(listener);
        if (idx >= 0) pauseListeners.splice(idx, 1);
      };
    },
    registerSourceMap(source, map) {
      sourceMaps.set(source, map);
    },
    getSourceMap(source) {
      return sourceMaps.get(source) || null;
    },
    getLocals() {
      return lastFrame ? { ...lastFrame.locals } : {};
    },
    getLastFrame() {
      return lastFrame;
    },
    getTrace() {
      return traceLog.slice();
    },
    clearTrace() {
      traceLog.length = 0;
      lastFrame = null;
    },
    step(source, line, localsOrThunk) {
      const locals = typeof localsOrThunk === "function" ? localsOrThunk() : (localsOrThunk || {});
      const frame = { source: String(source), line: Number(line), locals: { ...locals } };
      lastFrame = frame;
      if (traceLog.length < 1024) traceLog.push(frame);
      const key = `${frame.source}:${frame.line}`;
      let shouldPause = stepMode || breakpoints.has(key);
      if (shouldPause && conditions.has(key)) {
        const cond = conditions.get(key);
        try {
          shouldPause = typeof cond === "function" ? Boolean(cond(frame.locals, frame)) : Boolean(frame.locals[cond]);
        } catch (_) {
          shouldPause = false;
        }
      }
      if (shouldPause) {
        for (const listener of pauseListeners) {
          listener(frame);
        }
      }
      return frame;
    }
  };
  if (typeof globalThis !== "undefined") {
    globalThis.__nfDebug = api;
    globalThis.__nfDebugStep = (source, line, locals) => api.step(source, line, locals);
  }
  return api;
})();
const __nfDebugStep = (source, line, locals) => __nfDebug.step(source, line, locals);"#
}

fn collect_pattern_symbol_ids(
    pattern: &oxc_ast::ast::BindingPatternKind<'_>,
    out: &mut Vec<oxc_semantic::SymbolId>,
) {
    match pattern {
        oxc_ast::ast::BindingPatternKind::BindingIdentifier(ident) => {
            out.push(ident.symbol_id());
        }
        oxc_ast::ast::BindingPatternKind::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_pattern_symbol_ids(&prop.value.kind, out);
            }
            if let Some(rest) = &obj.rest {
                collect_pattern_symbol_ids(&rest.argument.kind, out);
            }
        }
        oxc_ast::ast::BindingPatternKind::ArrayPattern(arr) => {
            for elem in arr.elements.iter().flatten() {
                collect_pattern_symbol_ids(&elem.kind, out);
            }
            if let Some(rest) = &arr.rest {
                collect_pattern_symbol_ids(&rest.argument.kind, out);
            }
        }
        oxc_ast::ast::BindingPatternKind::AssignmentPattern(assign) => {
            collect_pattern_symbol_ids(&assign.left.kind, out);
        }
    }
}

type InstrumentedDebugOutput = (Script, Vec<usize>, BTreeMap<usize, Vec<String>>);

fn instrument_js_ts_for_debug(
    script: &Script,
    source_name: &str,
) -> Option<InstrumentedDebugOutput> {
    use oxc_allocator::Allocator;
    use oxc_ast::{
        AstKind,
        ast::{Declaration, ExportDefaultDeclarationKind, Statement},
    };
    use oxc_parser::Parser;
    use oxc_semantic::{ScopeId, SemanticBuilder, SymbolId};
    use oxc_span::GetSpan;

    if script.source.len() > 1_048_576 || crate::check_web_nesting_bounds(&script.source).is_err() {
        return None;
    }

    const PREFIX: &str = "function __nf_dbg_wrap__(){\n";
    let wrapped_src = format!("{PREFIX}{}\n}}", script.source);
    let allocator = Allocator::default();
    let fn_st = crate::modules::source_type_for(script.language, None, false);
    let parsed_fn = Parser::new(&allocator, &wrapped_src, fn_st).parse();

    let (program, prefix_len) = if parsed_fn.errors.is_empty() && parsed_fn.program.body.len() == 1
    {
        (parsed_fn.program, PREFIX.len())
    } else {
        let mod_st = crate::modules::source_type_for(script.language, None, true);
        let parsed_mod = Parser::new(&allocator, &script.source, mod_st).parse();
        if !parsed_mod.errors.is_empty() {
            return None;
        }
        (parsed_mod.program, 0usize)
    };

    if crate::oxc_program_exceeds_depth(&program, crate::MAX_WEB_AST_DEPTH).is_some() {
        return None;
    }

    let semantic_ret = SemanticBuilder::new().build(&program);
    if !semantic_ret.errors.is_empty() {
        return None;
    }
    let semantic = &semantic_ret.semantic;
    let scoping = semantic.scoping();

    let mut node_scopes: BTreeMap<(u32, u32), ScopeId> = BTreeMap::new();
    let mut tdz_ready_after: BTreeMap<SymbolId, u32> = BTreeMap::new();

    for node in semantic.nodes().iter() {
        let sp = node.span();
        node_scopes.insert((sp.start, sp.end), node.scope_id());
        match node.kind() {
            AstKind::VariableDeclarator(decl) if decl.kind.is_lexical() => {
                let mut ids = Vec::new();
                collect_pattern_symbol_ids(&decl.id.kind, &mut ids);
                for sym_id in ids {
                    tdz_ready_after.insert(sym_id, decl.span.end);
                }
            }
            AstKind::Class(cls) => {
                if let Some(id) = &cls.id {
                    tdz_ready_after.insert(id.symbol_id(), cls.span.end);
                }
            }
            AstKind::TSEnumDeclaration(en) => {
                tdz_ready_after.insert(en.id.symbol_id(), en.span.end);
            }
            _ => {}
        }
    }

    let line_index = crate::LogicalLineIndex::new(&script.source);
    let edits: Vec<(usize, u8, String)> = Vec::new();
    let breakable_set: BTreeSet<usize> = BTreeSet::new();
    let locals_by_line: BTreeMap<usize, Vec<String>> = BTreeMap::new();

    let visible_locals_at = |scope_id: ScopeId, wrapped_offset: u32| -> Vec<String> {
        let mut seen_names = BTreeSet::new();
        let mut ready = Vec::new();
        for anc_scope in scoping.scope_ancestors(scope_id) {
            let mut bindings: Vec<(&str, SymbolId)> = scoping
                .get_bindings(anc_scope)
                .iter()
                .map(|(name, &sym_id)| (*name, sym_id))
                .collect();
            bindings.sort_by_key(|(_, sym_id)| scoping.symbol_span(*sym_id).start);
            for (name, sym_id) in bindings {
                if name == "__nf_dbg_wrap__" {
                    continue;
                }
                let flags = scoping.symbol_flags(sym_id);
                if !flags.is_value() {
                    continue;
                }
                if !seen_names.insert(name.to_owned()) {
                    continue;
                }
                if !flags.is_variable() {
                    continue;
                }
                if let Some(&ready_end) = tdz_ready_after.get(&sym_id)
                    && wrapped_offset < ready_end
                {
                    continue;
                }
                ready.push(name.to_owned());
            }
        }
        ready
    };

    struct DbgCtx<'s, 'f> {
        prefix_len: usize,
        source: &'s str,
        source_name: &'s str,
        line_index: &'f crate::LogicalLineIndex,
        node_scopes: &'f BTreeMap<(u32, u32), ScopeId>,
        visible_locals_at: &'f dyn Fn(ScopeId, u32) -> Vec<String>,
        edits: Vec<(usize, u8, String)>,
        breakable_set: BTreeSet<usize>,
        locals_by_line: BTreeMap<usize, Vec<String>>,
    }

    impl<'s, 'f> DbgCtx<'s, 'f> {
        fn emit_self_hook(
            &mut self,
            scope_id: ScopeId,
            wrapped_start: u32,
            suppress: bool,
        ) -> bool {
            if suppress {
                return false;
            }
            let Some(src_offset) = (wrapped_start as usize).checked_sub(self.prefix_len) else {
                return false;
            };
            if src_offset > self.source.len() || !self.source.is_char_boundary(src_offset) {
                return false;
            }
            let (zero_line, _) = self
                .line_index
                .offset_to_line_utf16_col(self.source, src_offset);
            let line_no = zero_line + 1;
            let locals = (self.visible_locals_at)(scope_id, wrapped_start);
            self.breakable_set.insert(line_no);
            let entry = self.locals_by_line.entry(line_no).or_default();
            for loc in &locals {
                if !entry.contains(loc) {
                    entry.push(loc.clone());
                }
            }
            let locals_obj = if locals.is_empty() {
                "{}".to_owned()
            } else {
                let pairs: Vec<String> = locals
                    .iter()
                    .map(|n| format!("{n}: (typeof {n} !== \"undefined\" ? {n} : undefined)"))
                    .collect();
                format!("{{ {} }}", pairs.join(", "))
            };
            let source_name = self.source_name;
            self.edits.push((
                src_offset,
                1,
                format!("__nfDebugStep({source_name:?}, {line_no}, {locals_obj}); "),
            ));
            true
        }

        fn walk_wrapped_child(&mut self, child: &Statement<'_>, child_scope: ScopeId) -> bool {
            let is_block = matches!(child, Statement::BlockStatement(_));
            let before_len = self.edits.len();
            let touched = self.walk_stmt(child, child_scope, false);
            if touched && !is_block && self.edits.len() > before_len {
                let csp = child.span();
                if let (Some(c_start), Some(c_end)) = (
                    (csp.start as usize).checked_sub(self.prefix_len),
                    (csp.end as usize).checked_sub(self.prefix_len),
                ) && c_end <= self.source.len()
                    && self.source.is_char_boundary(c_start)
                    && self.source.is_char_boundary(c_end)
                {
                    self.edits.push((c_start, 0, "{ ".to_owned()));
                    self.edits.push((c_end, 2, " }".to_owned()));
                }
            }
            touched
        }

        fn walk_stmt(
            &mut self,
            stmt: &Statement<'_>,
            fallback_scope: ScopeId,
            suppress_self_hook: bool,
        ) -> bool {
            let sp = stmt.span();
            let scope_id = self
                .node_scopes
                .get(&(sp.start, sp.end))
                .copied()
                .unwrap_or(fallback_scope);

            match stmt {
                Statement::EmptyStatement(_)
                | Statement::DebuggerStatement(_)
                | Statement::ImportDeclaration(_)
                | Statement::ExportAllDeclaration(_)
                | Statement::TSInterfaceDeclaration(_)
                | Statement::TSTypeAliasDeclaration(_)
                | Statement::TSModuleDeclaration(_)
                | Statement::TSImportEqualsDeclaration(_)
                | Statement::TSExportAssignment(_)
                | Statement::TSNamespaceExportDeclaration(_)
                | Statement::FunctionDeclaration(_)
                | Statement::ClassDeclaration(_) => false,

                Statement::BlockStatement(b) => {
                    let mut any = false;
                    for child in &b.body {
                        any |= self.walk_stmt(child, scope_id, false);
                    }
                    any
                }

                Statement::VariableDeclaration(v) => {
                    if v.declare {
                        false
                    } else {
                        self.emit_self_hook(scope_id, sp.start, suppress_self_hook)
                    }
                }

                Statement::TSEnumDeclaration(en) => {
                    if en.declare {
                        false
                    } else {
                        self.emit_self_hook(scope_id, sp.start, suppress_self_hook)
                    }
                }

                Statement::ExportNamedDeclaration(exp) => {
                    if exp.export_kind.is_type() || exp.source.is_some() {
                        return false;
                    }
                    match &exp.declaration {
                        Some(Declaration::VariableDeclaration(v)) if !v.declare => {
                            self.emit_self_hook(scope_id, sp.start, suppress_self_hook)
                        }
                        Some(Declaration::TSEnumDeclaration(en)) if !en.declare => {
                            self.emit_self_hook(scope_id, sp.start, suppress_self_hook)
                        }
                        _ => false,
                    }
                }

                Statement::ExportDefaultDeclaration(exp) => match &exp.declaration {
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
                    | ExportDefaultDeclarationKind::FunctionDeclaration(_)
                    | ExportDefaultDeclarationKind::ClassDeclaration(_) => false,
                    _ => self.emit_self_hook(scope_id, sp.start, suppress_self_hook),
                },

                Statement::IfStatement(i) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_wrapped_child(&i.consequent, scope_id);
                    if let Some(alt) = &i.alternate {
                        any |= self.walk_wrapped_child(alt, scope_id);
                    }
                    any
                }

                Statement::WhileStatement(w) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_wrapped_child(&w.body, scope_id);
                    any
                }

                Statement::DoWhileStatement(d) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_wrapped_child(&d.body, scope_id);
                    any
                }

                Statement::ForStatement(f) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_wrapped_child(&f.body, scope_id);
                    any
                }

                Statement::ForInStatement(f) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_wrapped_child(&f.body, scope_id);
                    any
                }

                Statement::ForOfStatement(f) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_wrapped_child(&f.body, scope_id);
                    any
                }

                Statement::WithStatement(w) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_wrapped_child(&w.body, scope_id);
                    any
                }

                Statement::SwitchStatement(s) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    for case in &s.cases {
                        for cs in &case.consequent {
                            any |= self.walk_stmt(cs, scope_id, false);
                        }
                    }
                    any
                }

                Statement::TryStatement(t) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    let b_scope = self
                        .node_scopes
                        .get(&(t.block.span.start, t.block.span.end))
                        .copied()
                        .unwrap_or(scope_id);
                    for cs in &t.block.body {
                        any |= self.walk_stmt(cs, b_scope, false);
                    }
                    if let Some(handler) = &t.handler {
                        let h_scope = self
                            .node_scopes
                            .get(&(handler.body.span.start, handler.body.span.end))
                            .copied()
                            .unwrap_or(scope_id);
                        for cs in &handler.body.body {
                            any |= self.walk_stmt(cs, h_scope, false);
                        }
                    }
                    if let Some(fin) = &t.finalizer {
                        let f_scope = self
                            .node_scopes
                            .get(&(fin.span.start, fin.span.end))
                            .copied()
                            .unwrap_or(scope_id);
                        for cs in &fin.body {
                            any |= self.walk_stmt(cs, f_scope, false);
                        }
                    }
                    any
                }

                Statement::LabeledStatement(l) => {
                    let mut any = self.emit_self_hook(scope_id, sp.start, suppress_self_hook);
                    any |= self.walk_stmt(&l.body, scope_id, true);
                    any
                }

                Statement::ExpressionStatement(_)
                | Statement::ReturnStatement(_)
                | Statement::ThrowStatement(_)
                | Statement::BreakStatement(_)
                | Statement::ContinueStatement(_) => {
                    self.emit_self_hook(scope_id, sp.start, suppress_self_hook)
                }
            }
        }
    }

    let mut ctx = DbgCtx {
        prefix_len,
        source: &script.source,
        source_name,
        line_index: &line_index,
        node_scopes: &node_scopes,
        visible_locals_at: &visible_locals_at,
        edits,
        breakable_set,
        locals_by_line,
    };

    if prefix_len == 0 {
        let root_scope = scoping.root_scope_id();
        for stmt in &program.body {
            ctx.walk_stmt(stmt, root_scope, false);
        }
    }

    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::FunctionBody(fb) => {
                if let Some(AstKind::ArrowFunctionExpression(arrow)) =
                    semantic.nodes().parent_kind(node.id())
                    && arrow.expression
                {
                    continue;
                }
                let fb_scope = node.scope_id();
                for stmt in &fb.statements {
                    ctx.walk_stmt(stmt, fb_scope, false);
                }
            }
            AstKind::StaticBlock(sb) => {
                let sb_scope = node.scope_id();
                for stmt in &sb.body {
                    ctx.walk_stmt(stmt, sb_scope, false);
                }
            }
            _ => {}
        }
    }

    let DbgCtx {
        mut edits,
        breakable_set,
        locals_by_line,
        ..
    } = ctx;

    edits.sort_by_key(|(offset, priority, _)| (*offset, *priority));
    let mut out = String::with_capacity(script.source.len() + edits.len() * 48);
    let mut cursor = 0usize;
    for (offset, _, text) in edits {
        if offset >= cursor && offset <= script.source.len() {
            out.push_str(&script.source[cursor..offset]);
            out.push_str(&text);
            cursor = offset;
        }
    }
    out.push_str(&script.source[cursor..]);

    Some((
        Script {
            language: script.language,
            source: out,
        },
        breakable_set.into_iter().collect(),
        locals_by_line,
    ))
}

/// Instrument a user script with `__nfDebugStep(source_name, line, { ...locals })` hooks
/// before compiling so every statement line is steppable and local variables are inspectable.
pub fn instrument_script_for_debug(
    script: &Script,
    source_name: &str,
) -> (Script, Vec<usize>, BTreeMap<usize, Vec<String>>) {
    if matches!(
        script.language,
        ScriptLanguage::JavaScript | ScriptLanguage::TypeScript
    ) {
        return instrument_js_ts_for_debug(script, source_name)
            .unwrap_or_else(|| (script.clone(), Vec::new(), BTreeMap::new()));
    }

    let line_index = crate::LogicalLineIndex::new(&script.source);
    let mut breakable_lines = Vec::new();
    let mut locals_by_line = BTreeMap::new();
    let mut known_locals: Vec<String> = Vec::new();

    for (idx, b) in line_index.bounds().iter().enumerate() {
        let line_no = idx + 1;
        let line = &script.source[b.start..b.end];
        let trimmed = line.trim();

        for kw in ["var ", "let ", "const "] {
            if let Some(rest) = trimmed.strip_prefix(kw).or_else(|| {
                trimmed
                    .strip_prefix("export ")
                    .and_then(|r| r.trim_start().strip_prefix(kw))
            }) {
                let name: String = rest
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                    .collect();
                if !name.is_empty() && !is_js_or_as_keyword(&name) && !known_locals.contains(&name)
                {
                    known_locals.push(name);
                }
            }
        }

        let is_executable = !trimmed.is_empty()
            && !trimmed.starts_with("//")
            && !trimmed.starts_with("/*")
            && !trimmed.starts_with('*')
            && !trimmed.starts_with("import ")
            && !trimmed.starts_with("package")
            && !trimmed.starts_with("interface ")
            && !trimmed.starts_with("type ")
            && !trimmed.starts_with('#')
            && trimmed != "{"
            && trimmed != "}"
            && trimmed != "};"
            && !trimmed.starts_with("else")
            && !trimmed.starts_with("case ")
            && !trimmed.starts_with("default:")
            && !trimmed.starts_with("catch")
            && !trimmed.starts_with("finally");

        if is_executable {
            breakable_lines.push(line_no);
            locals_by_line.insert(line_no, known_locals.clone());
        }
    }

    (script.clone(), breakable_lines, locals_by_line)
}

/// Host/editor debugger session for managing breakpoints, stepping, and inspecting locals.
#[derive(Clone, Debug, Default)]
pub struct DebuggerSession {
    pub breakpoints: BTreeSet<(String, usize)>,
    pub source_maps: BTreeMap<String, SourceMap>,
    pub paused_at: Option<(String, usize)>,
    pub locals: BTreeMap<String, serde_json::Value>,
    pub step_mode: bool,
}

impl DebuggerSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_breakpoint(&mut self, source: impl Into<String>, line: usize) {
        self.breakpoints.insert((source.into(), line));
    }

    pub fn remove_breakpoint(&mut self, source: &str, line: usize) -> bool {
        self.breakpoints.remove(&(source.to_owned(), line))
    }

    pub fn has_breakpoint(&self, source: &str, line: usize) -> bool {
        self.breakpoints.contains(&(source.to_owned(), line))
    }

    pub fn register_source_map(&mut self, source: impl Into<String>, map: SourceMap) {
        self.source_maps.insert(source.into(), map);
    }

    /// Record a runtime step event and return `true` if execution should pause at a breakpoint or step.
    pub fn on_step(
        &mut self,
        source: &str,
        line: usize,
        locals: BTreeMap<String, serde_json::Value>,
    ) -> bool {
        self.locals = locals;
        if self.step_mode || self.has_breakpoint(source, line) {
            self.paused_at = Some((source.to_owned(), line));
            true
        } else {
            false
        }
    }

    pub fn resume(&mut self) {
        self.paused_at = None;
        self.step_mode = false;
    }

    pub fn step_over(&mut self) {
        self.paused_at = None;
        self.step_mode = true;
    }
}
