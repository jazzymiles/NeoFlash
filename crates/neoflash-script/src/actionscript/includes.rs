//! AS1/AS2/AS3 textual includes resolve immutable project resources, never raw disk/HTTP inside `neoflash-script`.
//! Disk and open-tab `.as` hydration happens at the authoring/CLI boundary (`T-412`).
use crate::Diagnostic;
use neoflash_core::{AuthoredPlayback, ResourceUnit, Script, ScriptLanguage};
use std::collections::BTreeMap;

fn scan_comments_in_line(line: &str, block: &mut bool) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut quote = None;
    while i < bytes.len() {
        if *block {
            if bytes[i..].starts_with(b"*/") {
                *block = false;
                i += 2;
            } else {
                i += 1;
            }
        } else if let Some(end) = quote {
            if bytes[i] == b'\\' {
                i = (i + 2).min(bytes.len());
            } else {
                if bytes[i] == end {
                    quote = None;
                }
                i += 1;
            }
        } else if bytes[i..].starts_with(b"//") {
            break;
        } else if bytes[i..].starts_with(b"/*") {
            *block = true;
            i += 2;
        } else {
            if matches!(bytes[i], b'\'' | b'"') {
                quote = Some(bytes[i]);
            }
            i += 1;
        }
    }
}

fn split_lines_no_endings(source: &str) -> impl Iterator<Item = &str> {
    let bytes = source.as_bytes();
    let mut start = 0usize;
    std::iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        let mut i = start;
        let mut line_end = start;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => {
                    line_end = i;
                    i += 1;
                    break;
                }
                b'\r' => {
                    line_end = i;
                    i += 1;
                    if i < bytes.len() && bytes[i] == b'\n' {
                        i += 1;
                    }
                    break;
                }
                _ => {
                    i += 1;
                    line_end = i;
                }
            }
        }
        let slice = &source[start..line_end];
        start = i;
        Some(slice)
    })
}

/// Exact line-directive check matching `neoflash_core::AuthoredPlayback::expand_script_includes`,
/// including tabs, Unicode whitespace, and inline `/* ... */` comments after `include`.
pub(super) fn has_directive(language: ScriptLanguage, source: &str) -> bool {
    let is_as3 = match language {
        ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2 => {
            if !source.contains("#include") {
                return false;
            }
            false
        }
        ScriptLanguage::ActionScript3 => {
            if !source.contains("include") {
                return false;
            }
            true
        }
        _ => return false,
    };

    let mut block = false;
    for (line_idx, raw_line) in split_lines_no_endings(source).enumerate() {
        let s = if line_idx == 0 {
            raw_line.strip_prefix('\u{feff}').unwrap_or(raw_line)
        } else {
            raw_line
        };
        let initial_block = block;
        let mut cursor = 0usize;
        if block {
            let Some(rel_close) = s.find("*/") else {
                continue;
            };
            cursor = rel_close + 2;
        }
        let mut unclosed_leading = false;
        loop {
            while cursor < s.len() {
                let ch = s[cursor..].chars().next().unwrap();
                if ch.is_whitespace() {
                    cursor += ch.len_utf8();
                } else {
                    break;
                }
            }
            if s[cursor..].starts_with("/*") {
                if let Some(rel_close) = s[cursor + 2..].find("*/") {
                    cursor += 2 + rel_close + 2;
                    continue;
                }
                unclosed_leading = true;
                break;
            }
            break;
        }
        if unclosed_leading {
            block = initial_block;
            scan_comments_in_line(s, &mut block);
            continue;
        }
        let candidate = &s[cursor..];
        let matched = if let Some(rest) = candidate.strip_prefix("#include") {
            let boundary_ok = rest.is_empty()
                || rest.starts_with(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                || rest.starts_with("/*")
                || rest.starts_with("//");
            boundary_ok || !is_as3
        } else {
            is_as3
                && candidate.strip_prefix("include").is_some_and(|rest| {
                    rest.starts_with(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                        || rest.starts_with("/*")
                })
        };
        if matched {
            return true;
        }
        block = initial_block;
        scan_comments_in_line(s, &mut block);
    }
    false
}

#[derive(Clone)]
pub(super) struct Expanded {
    pub script: Script,
    pub(super) base_path: String,
    pub(super) origins: Vec<(String, usize)>,
    pub(super) sources: BTreeMap<String, String>,
}

impl Expanded {
    pub fn diagnostic(&self, mut error: Diagnostic) -> Diagnostic {
        if let Some((path, line)) = self.origins.get(error.line.saturating_sub(1)) {
            let end = self.origins.get(error.end_line.saturating_sub(1));
            error.line = *line;
            error.end_line = end
                .filter(|(end_path, _)| end_path == path)
                .map_or(*line, |(_, line)| *line);
            let is_included = !path.is_empty() && path != &self.base_path;
            if is_included {
                error.path = Some(path.clone());
            }
            if let Some(source) = self.sources.get(path) {
                error.span = (
                    crate::line_col_to_byte_offset(source, error.line, error.column),
                    crate::line_col_to_byte_offset(source, error.end_line, error.end_column),
                );
                error.fixes = crate::warnings::quick_fixes_for_diagnostic(&error, source);
            }
            if is_included {
                error.message = format!("#include {path}: {}", error.message);
            }
        }
        error
    }
}

pub(super) fn build_as_include_map(
    sources: &[&neoflash_core::SourceUnit],
    resources: &[ResourceUnit],
) -> BTreeMap<String, ResourceUnit> {
    const MAX_INCLUDE_BYTES: usize = 1_048_576;
    let is_as_path = |path: &str| {
        path.rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("as"))
    };
    let mut map = BTreeMap::new();
    for unit in sources {
        let norm_path = unit.path.trim().replace('\\', "/");
        if is_as_path(&norm_path)
            && unit.source.len() <= MAX_INCLUDE_BYTES
            && let Ok(res) = ResourceUnit::from_bytes(
                unit.id.clone(),
                norm_path.clone(),
                "text/plain",
                unit.source.as_bytes(),
            )
        {
            map.insert(norm_path, res);
        }
    }
    for resource in resources {
        if is_as_path(&resource.path) {
            map.insert(resource.path.clone(), resource.clone());
        }
    }
    map
}

pub(super) fn expand(
    script: &Script,
    resources: &BTreeMap<String, ResourceUnit>,
) -> Result<Expanded, Diagnostic> {
    expand_at(script, "", resources)
}

pub(super) fn expand_at(
    script: &Script,
    base_path: &str,
    resources: &BTreeMap<String, ResourceUnit>,
) -> Result<Expanded, Diagnostic> {
    match AuthoredPlayback::expand_script_includes(script, base_path, resources) {
        Ok((expanded_script, origins, sources)) => Ok(Expanded {
            script: expanded_script,
            base_path: base_path.to_owned(),
            origins,
            sources,
        }),
        Err((failing_script, offset, failing_path, prefix_path, message)) => {
            let mut diag = Diagnostic::at(&failing_script, offset, message);
            if !failing_path.is_empty() {
                diag.path = Some(failing_path.clone());
                if prefix_path {
                    diag.message = format!("#include {failing_path}: {}", diag.message);
                }
            }
            Err(diag)
        }
    }
}
