//! Script compilation for the editor and HTML5 publisher.
//!
//! JavaScript and TypeScript support static type checking (`ts_check`), ES module imports/exports
//! and topological bundling (`modules`), JSX/TSX transformation (`__nfJsx`), structured compiler
//! warnings with quick fixes (`warnings`), and Source Map v3 + step debugging (`sourcemap`).
//! ActionScript uses a bounded, explicit frontend; see `docs/COMPATIBILITY.md`.

mod actionscript;
pub mod convert;
pub mod language_service;
pub mod modules;
pub mod sourcemap;
pub mod ts_check;
pub mod warnings;

pub use convert::{
    ConversionIssue, ConversionIssueKind, ConversionReport, ConversionTarget, SwiftCompiledProject,
    SwiftCompiledSymbol, SwiftProxyMethod, SwiftProxyParam, compile_project_scripts_to_swift,
    convert_project_scripts,
};

pub use modules::{
    CompiledModule, CompiledModuleGraph, ModuleImport, compile_web_modules, jsx_inline_preamble_js,
    normalize_module_path,
};
pub use sourcemap::{
    CompiledDebugScript, CompiledWithSourceMap, DebuggerSession, MappedStackFrame,
    OriginalLocation, RuntimeSourceLocation, SourceMap, SourceMappingSegment,
    build_bundle_source_map, build_source_map, debug_runtime_js, decode_vlq, encode_vlq,
    instrument_script_for_debug,
};
pub use ts_check::{
    ModuleTypeExports, TsCheckOutput, TsFunctionSig, TsPropertySig, TsType, TypeChecker,
    check_typescript_program, levenshtein_distance, suggest_identifier,
};
pub use warnings::{
    CompilerWarning, DiagnosticSeverity, QuickFix, apply_quick_fix, check_project_warnings,
    check_warnings, check_warnings_with_path, quick_fixes_for_diagnostic,
};

use neoflash_core::{Project, Script, ScriptLanguage, SourceUnit};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ChainElement, Declaration, Expression, JSXChild, ObjectPropertyKind, Statement,
};
use oxc_codegen::Codegen;
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};
use oxc_transformer::{JsxOptions, JsxRuntime, TransformOptions, Transformer};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, path::Path};

pub(crate) const MAX_WEB_DELIM_DEPTH: usize = 128;
pub(crate) const MAX_WEB_AST_DEPTH: usize = 256;
pub(crate) const WEB_NESTING_LIMIT_MSG: &str = "Expression or block exceeds maximum supported nesting depth; split it into smaller statements.";

/// Alias for `Diagnostic` used across script tooling.
pub type ScriptDiagnostic = Diagnostic;

/// Line and column are one-based Unicode character positions in the user's source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub language: ScriptLanguage,
    pub line: usize,
    pub column: usize,
    pub message: String,
    /// Heap-backed metadata keeps recursive parser Result values small. Serialization stays flat.
    #[serde(flatten)]
    pub details: Box<DiagnosticDetails>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticDetails {
    #[serde(default)]
    pub end_line: usize,
    #[serde(default)]
    pub end_column: usize,
    #[serde(default)]
    pub severity: DiagnosticSeverity,
    /// A stable lint identifier or a Flash-compatible diagnostic number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// UTF-8 byte offsets; `end` is exclusive. Positions above use Unicode characters.
    #[serde(default)]
    pub span: (usize, usize),
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<QuickFix>,
}

impl std::ops::Deref for Diagnostic {
    type Target = DiagnosticDetails;
    fn deref(&self) -> &Self::Target {
        &self.details
    }
}

impl std::ops::DerefMut for Diagnostic {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.details
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(path) = &self.path
            && !self.message.starts_with(&format!("{path}: "))
            && !self.message.starts_with(&format!("#include {path}: "))
        {
            write!(f, "{path}: ")?;
        }
        if let Some(code) = &self.code
            && !self.message.contains(&format!("[{code}]"))
        {
            write!(f, "[{code}] ")?;
        }
        write!(
            f,
            "{:?} {}:{}: {}",
            self.language, self.line, self.column, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}

impl Diagnostic {
    pub(crate) fn new(
        language: ScriptLanguage,
        line: usize,
        column: usize,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        let code = if message.starts_with("Expected ") {
            Some("syntax".into())
        } else if message.contains("Unresolved or inaccessible import '") {
            Some("1172".into())
        } else if message.contains("Unknown base class '") {
            Some("1017".into())
        } else if message.contains("Cannot find name '") {
            Some("unresolved-name".into())
        } else if message.contains("is not assignable to type '") {
            Some("type-mismatch".into())
        } else if message.contains("unsupported") || message.contains("not supported") {
            Some("unsupported-feature".into())
        } else {
            None
        };
        Self {
            language,
            line,
            column,
            details: Box::new(DiagnosticDetails {
                end_line: line,
                end_column: column,
                severity: DiagnosticSeverity::Error,
                code,
                path: None,
                span: (0, 0),
                fixes: Vec::new(),
            }),
            message,
        }
    }

    pub(crate) fn at(script: &Script, offset: usize, message: impl Into<String>) -> Self {
        let (line, column) = byte_offset_to_line_col(&script.source, offset);
        Self::new(script.language, line, column, message).with_source(&script.source)
    }

    pub(crate) fn at_span(
        script: &Script,
        span: (usize, usize),
        message: impl Into<String>,
    ) -> Self {
        let mut result = Self::at(script, span.0, message);
        let end = span.1.min(script.source.len()).max(result.span.0);
        if script.source.is_char_boundary(end) {
            result.span.1 = end;
            (result.end_line, result.end_column) = byte_offset_to_line_col(&script.source, end);
        }
        result.fixes = warnings::quick_fixes_for_diagnostic(&result, &script.source);
        result
    }

    pub(crate) fn with_source(mut self, source: &str) -> Self {
        let start = line_col_to_byte_offset(source, self.line, self.column);
        let mut end = start;
        for ch in source[start..].chars() {
            if end > start && !(ch.is_alphanumeric() || ch == '_' || ch == '$') {
                break;
            }
            end += ch.len_utf8();
            if !(ch.is_alphanumeric() || ch == '_' || ch == '$') {
                break;
            }
        }
        self.span = (start, end);
        (self.end_line, self.end_column) = byte_offset_to_line_col(source, end);
        self.fixes = warnings::quick_fixes_for_diagnostic(&self, source);
        self
    }

    pub(crate) fn with_path(mut self, path: &str) -> Self {
        if self.path.as_deref().is_none_or(str::is_empty) && !path.is_empty() {
            self.path = Some(path.to_owned());
        }
        self
    }

    /// Compute actionable quick-fix suggestions for this diagnostic against `source`.
    pub fn quick_fixes(&self, source: &str) -> Vec<QuickFix> {
        if self.fixes.is_empty() {
            warnings::quick_fixes_for_diagnostic(self, source)
        } else {
            self.fixes.clone()
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LogicalLineBounds {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) next_start: usize,
}

/// Pre-indexed logical line table recognizing `\n`, `\r\n`, `\r`, `\u{2028}`, and `\u{2029}`
/// with `O(1)` line-slice lookup and `O(log L)` byte-offset to line/column lookup.
pub(crate) struct LogicalLineIndex {
    bounds: Vec<LogicalLineBounds>,
}

impl LogicalLineIndex {
    pub(crate) fn new(source: &str) -> Self {
        Self {
            bounds: logical_lines(source).collect(),
        }
    }

    pub(crate) fn line_count(&self) -> usize {
        self.bounds.len()
    }

    pub(crate) fn bounds(&self) -> &[LogicalLineBounds] {
        &self.bounds
    }

    pub(crate) fn line_slice<'a>(
        &self,
        source: &'a str,
        zero_based_line: usize,
    ) -> Option<&'a str> {
        self.bounds
            .get(zero_based_line)
            .map(|b| &source[b.start..b.end])
    }

    fn resolve_line(&self, source: &str, mut offset: usize) -> (usize, LogicalLineBounds, usize) {
        offset = offset.min(source.len());
        while !source.is_char_boundary(offset) {
            offset -= 1;
        }
        let line = self
            .bounds
            .partition_point(|b| offset > b.end && offset >= b.next_start);
        let clamped_line = line.min(self.bounds.len().saturating_sub(1));
        let b = self
            .bounds
            .get(clamped_line)
            .copied()
            .unwrap_or(LogicalLineBounds {
                start: source.len(),
                end: source.len(),
                next_start: source.len(),
            });
        let logical_offset = offset.min(b.end).max(b.start);
        (clamped_line, b, logical_offset)
    }

    pub(crate) fn offset_to_line_utf16_col(&self, source: &str, offset: usize) -> (usize, usize) {
        let (line, b, logical_offset) = self.resolve_line(source, offset);
        (line, source[b.start..logical_offset].encode_utf16().count())
    }
}

/// Scan logical lines, excluding their line endings from each returned range.
fn logical_lines(source: &str) -> impl Iterator<Item = LogicalLineBounds> + '_ {
    let mut chars = source.char_indices().peekable();
    let mut line_start = 0usize;
    let mut finished = false;

    std::iter::from_fn(move || {
        if finished {
            return None;
        }

        while let Some((offset, character)) = chars.next() {
            let mut next_start = match character {
                '\n' | '\r' => offset + 1,
                '\u{2028}' | '\u{2029}' => offset + character.len_utf8(),
                _ => continue,
            };
            if character == '\r' && matches!(chars.peek(), Some((_, '\n'))) {
                chars.next();
                next_start += 1;
            }

            let bounds = LogicalLineBounds {
                start: line_start,
                end: offset,
                next_start,
            };
            line_start = next_start;
            return Some(bounds);
        }

        finished = true;
        Some(LogicalLineBounds {
            start: line_start,
            end: source.len(),
            next_start: source.len(),
        })
    })
}

/// Convert a 0-based byte offset in `source` to 1-based `(line, column)` Unicode character positions.
pub fn byte_offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }

    for (line, bounds) in logical_lines(source).enumerate() {
        if offset <= bounds.end || offset < bounds.next_start {
            let logical_offset = offset.min(bounds.end);
            let column = source[bounds.start..logical_offset].chars().count() + 1;
            return (line + 1, column);
        }
    }

    (1, 1)
}

/// Return the byte range of a 1-based logical line, excluding its line ending.
///
/// Line zero addresses the first line, matching the coordinate conversion's
/// existing saturating behavior. Lines beyond the source address its end.
pub(crate) fn logical_line_byte_bounds(source: &str, line: usize) -> (usize, usize) {
    let target_line = line.saturating_sub(1);
    logical_lines(source)
        .nth(target_line)
        .map(|bounds| (bounds.start, bounds.end))
        .unwrap_or((source.len(), source.len()))
}

/// Convert a 1-based `(line, column)` position in `source` to a 0-based byte offset.
pub fn line_col_to_byte_offset(source: &str, line: usize, column: usize) -> usize {
    let (line_start, line_end) = logical_line_byte_bounds(source, line);
    let target_col = column.saturating_sub(1);
    let col_bytes: usize = source[line_start..line_end]
        .chars()
        .take(target_col)
        .map(char::len_utf8)
        .sum();
    line_start + col_bytes
}

/// Compiled project program combining ActionScript classes and JavaScript/TypeScript modules.
pub struct ProjectProgram {
    pub(crate) inner: actionscript::project::ProjectProgram,
    pub code: String,
    pub class_names: Vec<String>,
    pub module_names: Vec<String>,
    pub web_modules: CompiledModuleGraph,
    pub source_maps: BTreeMap<String, SourceMap>,
    pub bundle_source_map: Option<SourceMap>,
}

impl fmt::Debug for ProjectProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectProgram")
            .field("class_names", &self.class_names)
            .field("module_names", &self.module_names)
            .finish()
    }
}

impl PartialEq for ProjectProgram {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
            && self.class_names == other.class_names
            && self.module_names == other.module_names
    }
}
impl Eq for ProjectProgram {}

impl PartialEq for CompiledModuleGraph {
    fn eq(&self, other: &Self) -> bool {
        self.order == other.order && self.bundled_code == other.bundled_code
    }
}
impl Eq for CompiledModuleGraph {}

fn script_is_compiled_in_project(project: &Project, language: ScriptLanguage) -> bool {
    project.script_language.is_none_or(|proj_lang| {
        project
            .script_disposition_for(proj_lang, project.also_compile_compatible_scripts, language)
            .is_compiled()
    })
}

fn skipped_as_source_defines_class(skipped_as_units: &[&SourceUnit], qname: &str) -> bool {
    let short = qname.rsplit('.').next().unwrap_or(qname).trim();
    !short.is_empty()
        && skipped_as_units.iter().any(|unit| {
            unit.source.contains(&format!("class {short}"))
                || unit
                    .path
                    .rsplit(['/', '\\'])
                    .next()
                    .and_then(|file| file.strip_suffix(".as"))
                    .is_some_and(|stem| stem == short)
        })
}

/// Compile all project source units (AS2/AS3 classes and JS/TS/JSX/TSX modules) into a `ProjectProgram`.
pub fn compile_project(project: &Project) -> Result<ProjectProgram, Vec<Diagnostic>> {
    let mut web_units: Vec<&SourceUnit> = Vec::new();
    let mut as_units: Vec<&SourceUnit> = Vec::new();
    let mut skipped_as_units: Vec<&SourceUnit> = Vec::new();

    for unit in &project.sources {
        if !script_is_compiled_in_project(project, unit.language) {
            if unit.language.is_actionscript() {
                skipped_as_units.push(unit);
            }
            continue;
        }
        match unit.language {
            ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => web_units.push(unit),
            _ => as_units.push(unit),
        }
    }

    let mut all_errors: Vec<Diagnostic> = Vec::new();
    let web_graph = match modules::compile_web_modules(&web_units) {
        Ok(graph) => graph,
        Err(errs) => {
            all_errors.extend(errs);
            CompiledModuleGraph::default()
        }
    };

    let class_is_suppressed = |cls: &str| -> bool {
        (project.script_language.is_some()
            && !skipped_as_units.is_empty()
            && skipped_as_source_defines_class(&skipped_as_units, cls))
            || web_graph.exported_classes.iter().any(|c| c == cls)
    };

    let doc_class = project
        .document_class
        .as_deref()
        .filter(|cls| !class_is_suppressed(cls));

    let as_symbols: Vec<actionscript::project::AsSymbolInput<'_>> = project
        .symbols
        .iter()
        .map(|sym| actionscript::project::AsSymbolInput {
            name: &sym.name,
            kind: sym.kind,
            linkage_id: sym.linkage_id.as_deref(),
            class_name: sym
                .class_name
                .as_deref()
                .filter(|cls| !class_is_suppressed(cls)),
            scripts: sym
                .timeline
                .scripts
                .iter()
                .filter(|fs| {
                    project.script_language.is_none()
                        || script_is_compiled_in_project(project, fs.script.language)
                })
                .collect(),
        })
        .collect();

    let as_input = actionscript::project::AsProjectInput {
        sources: &as_units,
        resources: &project.resources,
        document_class: doc_class,
        symbols: as_symbols,
    };

    let as_program = match actionscript::project::compile_project(&as_input) {
        Ok(prog) => prog,
        Err(errs) => {
            all_errors.extend(errs);
            return Err(all_errors);
        }
    };

    if !all_errors.is_empty() {
        return Err(all_errors);
    }

    let mut code = as_program.code.clone();
    let mut bundle_maps: Vec<SourceMap> = as_program.source_maps.values().cloned().collect();
    if !web_graph.is_empty() {
        let insertion = format!("\n{}\nreturn __nfProgram;", web_graph.bundled_code);
        if let Some(idx) = code.rfind("return __nfProgram;") {
            if let Some(map) = &web_graph.bundle_source_map {
                bundle_maps.push(sourcemap::shift_map(
                    map,
                    code[..idx].bytes().filter(|c| *c == b'\n').count() + 1,
                    0,
                ));
            }
            code.replace_range(idx..idx + "return __nfProgram;".len(), &insertion);
        } else {
            code.push('\n');
            if let Some(map) = &web_graph.bundle_source_map {
                bundle_maps.push(sourcemap::shift_map(
                    map,
                    code.bytes().filter(|c| *c == b'\n').count(),
                    0,
                ));
            }
            code.push_str(&web_graph.bundled_code);
        }
    }

    let mut class_names = as_program.class_names.clone();
    for cls in &web_graph.exported_classes {
        if !class_names.contains(cls) {
            class_names.push(cls.clone());
        }
    }

    let mut source_maps = as_program.source_maps.clone();
    for id in &web_graph.order {
        if let Some(module) = web_graph.modules.get(id) {
            source_maps.insert(id.clone(), module.source_map.clone());
        }
    }
    let bundle_source_map =
        (!bundle_maps.is_empty()).then(|| sourcemap::combine_maps(&bundle_maps));

    Ok(ProjectProgram {
        inner: as_program,
        code,
        class_names,
        module_names: web_graph.order.clone(),
        web_modules: web_graph,
        source_maps,
        bundle_source_map,
    })
}

/// Compile and validate all project source units, timeline frame scripts, and element handlers,
/// rejecting any syntax/type errors or unsupported feature diagnostics.
pub fn check_project(project: &Project) -> Result<ProjectProgram, Vec<Diagnostic>> {
    let program = compile_project(project)?;
    let mut all_errors: Vec<Diagnostic> = Vec::new();

    for symbol in &project.symbols {
        for frame in &symbol.timeline.scripts {
            if frame.script.source.trim().is_empty()
                || !script_is_compiled_in_project(project, frame.script.language)
            {
                continue;
            }
            let location = format!("{} / frame {}", symbol.name, frame.frame + 1);
            if let Err(errs) = compile_with_program(&frame.script, &program) {
                all_errors.extend(errs.into_iter().map(|e| e.with_path(&location)));
            }
        }
        for layer in &symbol.timeline.layers {
            for key in &layer.keyframes {
                for element in &key.elements {
                    for handler in &element.scripts {
                        if handler.script.source.trim().is_empty()
                            || !script_is_compiled_in_project(project, handler.script.language)
                        {
                            continue;
                        }
                        let location = format!(
                            "{} / {} / frame {} / {} / {:?}",
                            symbol.name,
                            layer.name,
                            key.frame + 1,
                            element.name,
                            handler.event
                        );
                        if let Err(errs) = compile_with_program(&handler.script, &program) {
                            all_errors.extend(errs.into_iter().map(|e| e.with_path(&location)));
                        }
                    }
                }
            }
        }
    }

    let collected_warnings = if project.script_language.is_none() {
        warnings::check_project_warnings(project)
    } else {
        let mut list = Vec::new();
        for unit in &project.sources {
            if !script_is_compiled_in_project(project, unit.language) {
                continue;
            }
            let script = Script {
                language: unit.language,
                source: unit.source.clone(),
            };
            list.extend(warnings::check_warnings_with_path(
                &script,
                Some(&unit.path),
            ));
        }
        for symbol in &project.symbols {
            for entry in &symbol.timeline.scripts {
                if !script_is_compiled_in_project(project, entry.script.language) {
                    continue;
                }
                let loc = format!("{}[frame {}]", symbol.name, entry.frame + 1);
                list.extend(warnings::check_warnings_with_path(
                    &entry.script,
                    Some(&loc),
                ));
            }
            for layer in &symbol.timeline.layers {
                for kf in &layer.keyframes {
                    for el in &kf.elements {
                        for handler in &el.scripts {
                            if !script_is_compiled_in_project(project, handler.script.language) {
                                continue;
                            }
                            let loc = format!("{}::{}", symbol.name, el.name);
                            list.extend(warnings::check_warnings_with_path(
                                &handler.script,
                                Some(&loc),
                            ));
                        }
                    }
                }
            }
        }
        list
    };
    for warning in collected_warnings {
        if warning.code == "unsupported-feature" || warning.severity == DiagnosticSeverity::Error {
            let mut diag = Diagnostic::new(
                warning.language,
                warning.line,
                warning.column,
                warning.message,
            );
            diag.code = Some(warning.code);
            diag.path = warning.path;
            all_errors.push(diag);
        }
    }

    if all_errors.is_empty() {
        Ok(program)
    } else {
        Err(all_errors)
    }
}

/// Compile a frame or object handler against a compiled `ProjectProgram`.
pub fn compile_with_program(
    script: &Script,
    program: &ProjectProgram,
) -> Result<String, Vec<Diagnostic>> {
    if script.source.len() > 1_048_576 {
        return Err(vec![Diagnostic::at(
            script,
            0,
            "A single script is limited to 1 MiB.",
        )]);
    }
    match script.language {
        ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
            modules::compile_handler_with_modules(script, &program.web_modules)
        }
        _ => actionscript::project::compile_with_program(script, &program.inner),
    }
}

/// Shared JavaScript helper prelude emitted for ActionScript 1.0/2.0/3.0 units.
#[must_use]
pub fn as_runtime_prelude_js() -> String {
    actionscript::embedded_helpers()
}

/// AST-safe JavaScript function-body minifier (`oxc_parser` + `oxc_semantic` + `oxc_codegen`)
/// for clean publish bundles without source maps. Preserves `prelude_marker` (`/*__NF_AS_PRELUDE__*/`).
#[must_use]
pub fn minify_function_body_js(code: &str, prelude_marker: &str) -> String {
    const HELPER_ALIASES: &[(&str, &str)] = &[
        ("__nfFamilyPropertyValue", "__nfPV"),
        ("__nfContainerMethod", "__nfCM"),
        ("__nfFamilyAssign", "__nfFA"),
        ("__nfContainerIndex", "__nfCI"),
        ("__nfContainerRef", "__nfCR"),
        ("__nfLegacyBinary", "__nfLB"),
        ("__nfXMLBinary", "__nfXB"),
        ("__nfTruthy", "__nfTR"),
        ("__nfAs2Method", "__nfAM"),
        ("__nfAs2Value", "__nfAV"),
        ("__nfSourceFunction", "__nfSF"),
        ("__nfArrayCreate", "__nfAC"),
        ("__nfObjectCreate", "__nfOC"),
        ("__nfStringCreate", "__nfSC"),
        ("__nfNumber1", "__nfN1"),
        ("__nfNumber2", "__nfN2"),
    ];

    fn minify_chunk(chunk: &str, alias_helpers: bool) -> Option<String> {
        if chunk.trim().is_empty() {
            return Some(String::new());
        }
        if check_web_nesting_bounds(chunk).is_err() {
            return None;
        }
        let mut working = chunk.to_owned();
        let mut alias_decls = Vec::new();
        if alias_helpers {
            let wrapped_scan = format!("function __nfMinWrap__(){{\n{working}\n}}");
            let prefix_len = "function __nfMinWrap__(){\n".len();
            let scan_alloc = Allocator::default();
            let scan_parsed = Parser::new(&scan_alloc, &wrapped_scan, SourceType::cjs()).parse();
            if scan_parsed.errors.is_empty()
                && scan_parsed.program.body.len() == 1
                && oxc_program_exceeds_depth(&scan_parsed.program, MAX_WEB_AST_DEPTH).is_none()
            {
                let sem = SemanticBuilder::new().build(&scan_parsed.program);
                if sem.errors.is_empty() {
                    let scoping = sem.semantic.scoping();
                    let mut replacements: Vec<(usize, usize, &'static str)> = Vec::new();
                    for &(long_name, short_name) in HELPER_ALIASES {
                        if let Some(ref_ids) = scoping.root_unresolved_references().get(long_name)
                            && ref_ids.len() >= 3
                        {
                            alias_decls.push(format!("{short_name}={long_name}"));
                            for &rid in ref_ids {
                                let sp = sem
                                    .semantic
                                    .nodes()
                                    .get_node(scoping.get_reference(rid).node_id())
                                    .span();
                                let start = (sp.start as usize).saturating_sub(prefix_len);
                                let end = (sp.end as usize).saturating_sub(prefix_len);
                                if end <= working.len() && &working[start..end] == long_name {
                                    replacements.push((start, end, short_name));
                                }
                            }
                        }
                    }
                    if !replacements.is_empty() {
                        replacements.sort_by_key(|(s, _, _)| std::cmp::Reverse(*s));
                        for (start, end, short_name) in replacements {
                            working.replace_range(start..end, short_name);
                        }
                    }
                }
            }
        }
        if !alias_decls.is_empty() {
            working = format!("const {};\n{working}", alias_decls.join(","));
        }
        let wrapped = format!("function __nfMinWrap__(){{\n{working}\n}}");
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &wrapped, SourceType::cjs()).parse();
        if !parsed.errors.is_empty()
            || parsed.program.body.len() != 1
            || oxc_program_exceeds_depth(&parsed.program, MAX_WEB_AST_DEPTH).is_some()
        {
            return None;
        }
        let printed = Codegen::new()
            .with_options(oxc_codegen::CodegenOptions {
                minify: true,
                ..oxc_codegen::CodegenOptions::default()
            })
            .build(&parsed.program)
            .code;
        let open = printed.find('{')?;
        let close = printed.rfind('}')?;
        (close > open).then(|| printed[open + 1..close].to_owned())
    }

    if !prelude_marker.is_empty()
        && let Some((before, after)) = code.split_once(prelude_marker)
    {
        let Some(mut min_before) = minify_chunk(before, false) else {
            return code.to_owned();
        };
        let Some(min_after) = minify_chunk(after, true) else {
            return code.to_owned();
        };
        if !min_before.is_empty() && !min_before.ends_with([';', '\n']) {
            min_before.push(';');
        }
        return format!("{min_before}{prelude_marker}\n{min_after}");
    }

    minify_chunk(code, false).unwrap_or_else(|| code.to_owned())
}

/// Compile one frame/object handler into a JavaScript function body.
///
/// The browser calls this body with `this` bound to the current display object.
/// A failed script is never replaced by an empty handler: publication must stop.
pub fn compile(script: &Script) -> Result<String, Vec<Diagnostic>> {
    if script.source.len() > 1_048_576 {
        return Err(vec![Diagnostic::at(
            script,
            0,
            "A single script is limited to 1 MiB.",
        )]);
    }
    match script.language {
        ScriptLanguage::ActionScript1 => {
            let legacy = Script {
                language: ScriptLanguage::ActionScript2,
                source: script.source.clone(),
            };
            actionscript::compile_legacy(&legacy).map_err(|error| {
                actionscript::diagnostics::collect_errors(&legacy, error)
                    .into_iter()
                    .map(|mut error| {
                        error.language = ScriptLanguage::ActionScript1;
                        error
                    })
                    .collect()
            })
        }
        ScriptLanguage::JavaScript => compile_web(script, false),
        ScriptLanguage::TypeScript => compile_web(script, true),
        ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript3 => {
            actionscript::compile(script)
                .map_err(|e| actionscript::diagnostics::collect_errors(script, e))
        }
    }
}

/// Compile a script and generate a Source Map v3 (`version: 3`, VLQ mappings, and inline `sourceMappingURL`).
pub fn compile_with_source_map(
    script: &Script,
    source_name: &str,
) -> Result<CompiledWithSourceMap, Vec<Diagnostic>> {
    if script.source.len() > 1_048_576 {
        return Err(vec![Diagnostic::at(
            script,
            0,
            "A single script is limited to 1 MiB.",
        )]);
    }
    let (raw_code, source_map) = match script.language {
        ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => compile_web_mapped(
            script,
            script.language == ScriptLanguage::TypeScript,
            source_name,
        )?,
        _ => {
            let prefix = sourcemap::marker_prefix(&script.source);
            let marked = actionscript::compile_mapped(script, &prefix).map_err(|e| vec![e])?;
            sourcemap::strip_and_map_marked_source(source_name, &script.source, &marked, &prefix)
        }
    };
    Ok(CompiledWithSourceMap {
        language: script.language,
        source_name: source_name.to_owned(),
        code: format!("{raw_code}\n{}", source_map.inline_comment()),
        source_map,
    })
}

/// Compile a frame or object handler with the same project bindings as publication and exact
/// compiler-origin mappings. Generated runtime helpers deliberately remain unmapped.
pub fn compile_with_program_source_map(
    script: &Script,
    program: &ProjectProgram,
    source_name: &str,
) -> Result<CompiledWithSourceMap, Vec<Diagnostic>> {
    if script.source.len() > 1_048_576 {
        return Err(vec![Diagnostic::at(
            script,
            0,
            "A single script is limited to 1 MiB.",
        )]);
    }
    let (code, source_map) = match script.language {
        ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
            modules::compile_handler_with_modules_mapped(script, &program.web_modules, source_name)?
        }
        _ => {
            actionscript::project::compile_with_program_mapped(script, &program.inner, source_name)?
        }
    };
    Ok(CompiledWithSourceMap {
        language: script.language,
        source_name: source_name.into(),
        code,
        source_map,
    })
}

/// Compile a script with both Source Map v3 and `__nfDebugStep(source, line, locals)` instrumentation.
pub fn compile_debug(
    script: &Script,
    source_name: &str,
) -> Result<CompiledDebugScript, Vec<Diagnostic>> {
    let (instrumented_script, breakable_lines, locals_by_line) =
        sourcemap::instrument_script_for_debug(script, source_name);
    let compiled = compile_with_source_map(&instrumented_script, source_name)?;
    let compiled_body = compiled
        .code
        .rsplit_once("\n//# sourceMappingURL=")
        .map_or(compiled.code.as_str(), |(body, _)| body);
    let mut source_map = compiled.source_map;
    let orig_lines = LogicalLineIndex::new(&script.source);
    let segments = source_map
        .decode_segments()
        .into_iter()
        .map(|mut segment| {
            // Debug hooks add text on an authored line. Report the original statement start,
            // never a column in the inserted instrumentation.
            segment.original_column = orig_lines
                .line_slice(&script.source, segment.original_line)
                .map(|line| {
                    line.chars()
                        .take_while(|c| c.is_whitespace())
                        .map(char::len_utf16)
                        .sum()
                })
                .unwrap_or(0);
            segment
        })
        .collect();
    source_map = SourceMap::from_segments(
        None,
        vec![source_name.into()],
        vec![script.source.clone()],
        source_map.names,
        segments,
    );
    source_map = sourcemap::shift_map(
        &source_map,
        sourcemap::debug_runtime_js()
            .bytes()
            .filter(|c| *c == b'\n')
            .count()
            + 1,
        0,
    );
    let code = format!(
        "{}\n{}\n{}",
        sourcemap::debug_runtime_js(),
        compiled_body,
        source_map.inline_comment()
    );

    Ok(CompiledDebugScript {
        language: script.language,
        source_name: source_name.to_string(),
        code,
        source_map,
        breakable_lines,
        locals_by_line,
    })
}

fn web_errors(script: &Script, prefix_len: usize, errors: Vec<OxcDiagnostic>) -> Vec<Diagnostic> {
    errors
        .into_iter()
        .map(|error| {
            let span = error
                .labels
                .as_ref()
                .and_then(|labels| labels.first())
                .map_or((prefix_len, prefix_len), |label| {
                    (label.offset(), label.offset() + label.len())
                });
            Diagnostic::at_span(
                script,
                (
                    span.0.saturating_sub(prefix_len),
                    span.1.saturating_sub(prefix_len),
                ),
                error.to_string(),
            )
        })
        .collect()
}

fn compile_web(script: &Script, typescript: bool) -> Result<String, Vec<Diagnostic>> {
    compile_web_output(script, typescript, None).map(|(code, _)| code)
}
fn compile_web_mapped(
    script: &Script,
    typescript: bool,
    name: &str,
) -> Result<(String, SourceMap), Vec<Diagnostic>> {
    compile_web_output(script, typescript, Some(name))
        .map(|(code, map)| (code, map.expect("mapping requested")))
}
fn compile_web_output(
    script: &Script,
    typescript: bool,
    map_name: Option<&str>,
) -> Result<(String, Option<SourceMap>), Vec<Diagnostic>> {
    if let Err(offset) = check_web_nesting_bounds(&script.source) {
        return Err(vec![Diagnostic::at(script, offset, WEB_NESTING_LIMIT_MSG)]);
    }
    // Match the runtime's actual function-body context: `return` is legal,
    // module imports/exports and top-level await are not in standalone handlers.
    const PREFIX: &str = "function __neoflash_handler__(){\"use strict\";\n";
    let wrapped = format!("{PREFIX}{}\n}}", script.source);
    let allocator = Allocator::default();
    let source_type = if typescript {
        SourceType::tsx().with_module(false)
    } else {
        SourceType::cjs().with_jsx(true)
    };
    let parsed = Parser::new(&allocator, &wrapped, source_type).parse();
    if !parsed.errors.is_empty() {
        return Err(web_errors(script, PREFIX.len(), parsed.errors));
    }
    if parsed.program.body.len() != 1 {
        return Err(vec![Diagnostic::at(
            script,
            0,
            "The script must be a single function body; an unmatched closing brace escapes the handler.",
        )]);
    }
    let mut program = parsed.program;
    if let Some(span_offset) = oxc_program_exceeds_depth(&program, MAX_WEB_AST_DEPTH) {
        return Err(vec![Diagnostic::at(
            script,
            span_offset.saturating_sub(PREFIX.len()),
            WEB_NESTING_LIMIT_MSG,
        )]);
    }
    let semantic = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .with_excess_capacity(2.0)
        .build(&program);
    if !semantic.errors.is_empty() {
        return Err(web_errors(script, PREFIX.len(), semantic.errors));
    }

    let has_jsx = semantic.semantic.nodes().iter().any(|node| {
        matches!(
            node.kind(),
            oxc_ast::AstKind::JSXElement(_) | oxc_ast::AstKind::JSXFragment(_)
        )
    });
    if !typescript && !has_jsx {
        if web_code_uses_flash_globals(&script.source) {
            let mut preamble = String::new();
            preamble.push_str(modules::web_stage_globals_preamble_js());
            preamble.push('\n');
            preamble.push_str(modules::web_native_globals_preamble_js());
            preamble.push_str("\nfunction __neoflash_handler__() {\n");
            let shift_lines = preamble.bytes().filter(|c| *c == b'\n').count();
            let map = map_name.map(|name| {
                sourcemap::shift_map(
                    &sourcemap::identity_source_map(name, &script.source),
                    shift_lines,
                    0,
                )
            });
            return Ok((
                format!(
                    "{preamble}{}\n}}\nreturn __neoflash_handler__.call(this);",
                    script.source
                ),
                map,
            ));
        }
        return Ok((
            script.source.clone(),
            map_name.map(|name| sourcemap::identity_source_map(name, &script.source)),
        ));
    }

    if typescript {
        let mut checker = TypeChecker::new(script, PREFIX.len());
        checker.check_program(&program);
        if !checker.diagnostics.is_empty() {
            return Err(checker.diagnostics);
        }
    }

    let options = TransformOptions {
        jsx: JsxOptions {
            runtime: JsxRuntime::Classic,
            pragma: Some("__nfJsx".to_string()),
            pragma_frag: Some("__nfFragment".to_string()),
            ..JsxOptions::default()
        },
        ..TransformOptions::default()
    };
    let path_name = if typescript {
        "handler.tsx"
    } else {
        "handler.jsx"
    };
    let transformed = Transformer::new(&allocator, Path::new(path_name), &options)
        .build_with_scoping(semantic.semantic.into_scoping(), &mut program);
    if !transformed.errors.is_empty() {
        return Err(web_errors(script, PREFIX.len(), transformed.errors));
    }
    #[allow(deprecated)]
    if !transformed.helpers_used.is_empty() {
        return Err(vec![Diagnostic::at(
            script,
            0,
            "This TypeScript construct requires runtime helpers not yet bundled by NeoFlash. Use equivalent plain JavaScript.",
        )]);
    }
    let generated = Codegen::new()
        .with_options(oxc_codegen::CodegenOptions {
            source_map_path: map_name.map(std::path::PathBuf::from),
            ..oxc_codegen::CodegenOptions::default()
        })
        .build(&program);
    let code = generated.code;
    let needs_jsx = has_jsx || code.contains("__nfJsx") || code.contains("__nfFragment");
    let needs_native = web_code_uses_flash_globals(&code);
    let preamble = if needs_jsx || needs_native {
        let mut p = String::new();
        if needs_jsx {
            p.push_str(modules::jsx_inline_preamble_js());
            p.push('\n');
        } else {
            p.push_str(modules::web_stage_globals_preamble_js());
            p.push('\n');
        }
        if needs_native {
            p.push_str(modules::web_native_globals_preamble_js());
            p.push('\n');
        }
        p
    } else {
        String::new()
    };
    let map = generated.map.map(|map| {
        let map: SourceMap =
            serde_json::from_str(&map.to_json_string()).expect("Oxc source map v3");
        let line_count = LogicalLineIndex::new(&script.source).line_count();
        let segments = map
            .decode_segments()
            .into_iter()
            .filter_map(|mut s| {
                if s.original_line == 0 || s.original_line > line_count {
                    return None;
                }
                s.original_line -= 1;
                s.generated_line += preamble.bytes().filter(|c| *c == b'\n').count();
                Some(s)
            })
            .collect();
        SourceMap::from_segments(
            None,
            vec![map_name.unwrap().into()],
            vec![script.source.clone()],
            map.names,
            segments,
        )
    });
    Ok((
        format!("{preamble}{code}\nreturn __neoflash_handler__.call(this);"),
        map,
    ))
}

pub(crate) fn web_code_uses_flash_globals(code: &str) -> bool {
    const FLASH_WEB_GLOBALS: &[&str] = &[
        "MovieClip",
        "Sprite",
        "TextField",
        "TextFormat",
        "TextFieldAutoSize",
        "TextFormatAlign",
        "Shape",
        "SimpleButton",
        "Bitmap",
        "BitmapData",
        "Stage",
        "Sound",
        "SoundChannel",
        "SoundTransform",
        "SoundMixer",
        "URLRequest",
        "URLLoader",
        "SharedObject",
        "Point",
        "Rectangle",
        "Matrix",
        "ColorTransform",
        "Event",
        "MouseEvent",
        "KeyboardEvent",
        "FocusEvent",
        "Timer",
        "TimerEvent",
        "Loader",
    ];
    FLASH_WEB_GLOBALS.iter().any(|ident| code.contains(ident))
}

/// Fast single-pass lexical pre-check before `oxc_parser::Parser` runs so deeply nested
/// delimiters (`(((...)))`, `[[[...]]]`, `{{{...}}}`, `` `${`${...}`}` ``), JSX element spines
/// (`<a><a>...`), braceless control/label headers (`if(1)if(1)...`, `L:L:...`), or right-recursive
/// unary/ternary/assignment chains cannot overflow thread stacks inside `oxc_parser`.
pub(crate) fn check_web_nesting_bounds(source: &str) -> Result<(), usize> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    // Each stack entry: `(open_delim, ternary_count, assign_count, saved_braceless_run, allows_regex_after_rparen)`
    // `open_delim` is `b'('`, `b'['`, `b'{'`, or `b'$'` (for template `${...}`).
    let mut stack: Vec<(u8, u16, u16, u16, bool)> = Vec::new();
    let mut jsx_stack: Vec<usize> = Vec::new();
    let mut jsx_open_tag_base: Option<usize> = None;
    let mut top_ternary: u16 = 0;
    let mut top_assign: u16 = 0;
    let mut braceless_run: u16 = 0;
    let mut unary_run: usize = 0;
    let mut template_depth: usize = 0;
    let mut can_start_regex = true;
    let mut asi_regex_on_newline = false;
    let mut pending_ctrl_paren = false;
    let mut last_was_plain_ident = false;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];

        // Inside raw template literal text (not inside `${...}`):
        if template_depth > 0 && stack.last().is_none_or(|(open, _, _, _, _)| *open != b'$') {
            if b == b'\\' {
                i = (i + 2).min(len);
                continue;
            }
            if b == b'`' {
                template_depth -= 1;
                can_start_regex = false;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                i += 1;
                continue;
            }
            if b == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                stack.push((b'$', 0, 0, braceless_run, false));
                if stack.len() + jsx_stack.len() > MAX_WEB_DELIM_DEPTH {
                    return Err(i);
                }
                braceless_run = 0;
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        // Inside JSX element children text (`<Tag> ... </Tag>`), outside `{...}` expression containers:
        if jsx_open_tag_base.is_none() && jsx_stack.last() == Some(&stack.len()) {
            if b == b'{' {
                stack.push((b'{', 0, 0, braceless_run, false));
                if stack.len() + jsx_stack.len() > MAX_WEB_DELIM_DEPTH {
                    return Err(i);
                }
                braceless_run = 0;
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
                continue;
            }
            if b == b'<' {
                if bytes.get(i + 1) == Some(&b'/') {
                    i += 2;
                    while i < len && bytes[i] != b'>' {
                        i += 1;
                    }
                    i = (i + 1).min(len);
                    jsx_stack.pop();
                    can_start_regex = false;
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    unary_run = 0;
                    continue;
                }
                if bytes.get(i + 1) == Some(&b'>') {
                    jsx_stack.push(stack.len());
                    if stack.len() + jsx_stack.len() > MAX_WEB_DELIM_DEPTH {
                        return Err(i);
                    }
                    i += 2;
                    continue;
                }
                if bytes
                    .get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_' || *c == b'$')
                {
                    jsx_open_tag_base = Some(stack.len());
                    i += 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if b.is_ascii_whitespace() {
            if (b == b'\n' || b == b'\r') && asi_regex_on_newline {
                can_start_regex = true;
                asi_regex_on_newline = false;
            }
            i += 1;
            continue;
        }

        // Handle JSX opening-tag close (`/>` or `>`) when back at the tag's base delimiter level:
        if jsx_open_tag_base == Some(stack.len()) {
            if b == b'/' && bytes.get(i + 1) == Some(&b'>') {
                jsx_open_tag_base = None;
                can_start_regex = false;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 2;
                continue;
            }
            if b == b'>' {
                jsx_open_tag_base = None;
                jsx_stack.push(stack.len());
                if stack.len() + jsx_stack.len() > MAX_WEB_DELIM_DEPTH {
                    return Err(i);
                }
                can_start_regex = false;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
                continue;
            }
            if b == b',' || b == b';' {
                // `<T, U>` TypeScript generic parameter list rather than JSX opening tag.
                jsx_open_tag_base = None;
            }
        }

        // Line & block comments or regex literal:
        if b == b'/' {
            if i + 1 < len && bytes[i + 1] == b'/' {
                i += 2;
                while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                if asi_regex_on_newline {
                    can_start_regex = true;
                    asi_regex_on_newline = false;
                }
                continue;
            }
            if i + 1 < len && bytes[i + 1] == b'*' {
                i += 2;
                let mut saw_newline = false;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    if bytes[i] == b'\n' || bytes[i] == b'\r' {
                        saw_newline = true;
                    }
                    i += 1;
                }
                i = (i + 2).min(len);
                if saw_newline && asi_regex_on_newline {
                    can_start_regex = true;
                    asi_regex_on_newline = false;
                }
                continue;
            }
            if can_start_regex && jsx_open_tag_base.is_none() {
                i += 1;
                let mut in_char_class = false;
                while i < len {
                    let rb = bytes[i];
                    if rb == b'\\' {
                        i = (i + 2).min(len);
                        continue;
                    }
                    if rb == b'\n' || rb == b'\r' {
                        break;
                    }
                    if rb == b'[' {
                        in_char_class = true;
                    } else if rb == b']' {
                        in_char_class = false;
                    } else if rb == b'/' && !in_char_class {
                        i += 1;
                        while i < len && bytes[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        break;
                    }
                    i += 1;
                }
                can_start_regex = false;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                continue;
            }
        }

        // Quoted strings:
        if b == b'\'' || b == b'"' {
            let quote = b;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(len);
                    continue;
                }
                if bytes[i] == quote || bytes[i] == b'\n' || bytes[i] == b'\r' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            can_start_regex = false;
            asi_regex_on_newline = false;
            pending_ctrl_paren = false;
            last_was_plain_ident = false;
            unary_run = 0;
            continue;
        }

        // Template literal open:
        if b == b'`' {
            template_depth += 1;
            if template_depth + stack.len() + jsx_stack.len() > MAX_WEB_DELIM_DEPTH {
                return Err(i);
            }
            asi_regex_on_newline = false;
            pending_ctrl_paren = false;
            last_was_plain_ident = false;
            i += 1;
            continue;
        }

        match b {
            b'(' | b'[' | b'{' => {
                let regex_after_rparen = b == b'(' && pending_ctrl_paren;
                let next_braceless = if b == b'{' { 0 } else { braceless_run };
                stack.push((b, 0, 0, braceless_run, regex_after_rparen));
                if stack.len() + jsx_stack.len() > MAX_WEB_DELIM_DEPTH {
                    return Err(i);
                }
                braceless_run = next_braceless;
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
            }
            b')' | b']' | b'}' => {
                let expected = match b {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                if expected == b'{' && stack.last().is_some_and(|(open, _, _, _, _)| *open == b'$')
                {
                    let (_, _, _, saved_braceless, _) = stack.pop().unwrap();
                    braceless_run = saved_braceless;
                    can_start_regex = false;
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    unary_run = 0;
                    i += 1;
                    continue;
                }
                let mut regex_after_close = b == b'}';
                if let Some(pos) = stack
                    .iter()
                    .rposition(|(open, _, _, _, _)| *open == expected)
                {
                    let (_, _, _, saved_braceless, allows_regex_after_rparen) = stack[pos];
                    stack.truncate(pos);
                    if b == b'}' {
                        braceless_run = 0;
                        if jsx_stack.last() == Some(&stack.len()) {
                            // Returning from `{expr}` into JSX children text
                            regex_after_close = false;
                        }
                    } else {
                        braceless_run = saved_braceless;
                        if b == b')' && allows_regex_after_rparen {
                            regex_after_close = true;
                        }
                    }
                }
                can_start_regex = regex_after_close;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
            }
            b',' | b';' => {
                if let Some((open, t, a, _, _)) = stack.last_mut() {
                    *t = 0;
                    *a = 0;
                    if b == b',' || *open != b'(' {
                        braceless_run = 0;
                    }
                } else {
                    top_ternary = 0;
                    top_assign = 0;
                    braceless_run = 0;
                }
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
            }
            b'!' if i + 1 >= len || bytes[i + 1] != b'=' => {
                unary_run += 1;
                if unary_run > MAX_WEB_DELIM_DEPTH {
                    return Err(i);
                }
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                i += 1;
            }
            b'~' => {
                unary_run += 1;
                if unary_run > MAX_WEB_DELIM_DEPTH {
                    return Err(i);
                }
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                i += 1;
            }
            b'+' | b'-' => {
                let next = bytes.get(i + 1).copied();
                if next == Some(b) {
                    // `++` or `--`
                    if can_start_regex {
                        unary_run += 1;
                        if unary_run > MAX_WEB_DELIM_DEPTH {
                            return Err(i);
                        }
                        can_start_regex = true;
                    } else {
                        // Postfix `x++` / `x--`: `/` immediately following is division, NEVER regex!
                        can_start_regex = false;
                        unary_run = 0;
                    }
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    i += 2;
                } else if next == Some(b'=') {
                    // `+=` or `-=`
                    let count = if let Some((_, _, a, _, _)) = stack.last_mut() {
                        *a = a.saturating_add(1);
                        *a
                    } else {
                        top_assign = top_assign.saturating_add(1);
                        top_assign
                    };
                    if usize::from(count) > MAX_WEB_DELIM_DEPTH {
                        return Err(i);
                    }
                    can_start_regex = true;
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    unary_run = 0;
                    i += 2;
                } else {
                    if can_start_regex {
                        unary_run += 1;
                        if unary_run > MAX_WEB_DELIM_DEPTH {
                            return Err(i);
                        }
                    } else {
                        unary_run = 0;
                    }
                    can_start_regex = true;
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    i += 1;
                }
            }
            b'?' => {
                let next = bytes.get(i + 1).copied();
                if next == Some(b'?') || next == Some(b'.') {
                    can_start_regex = true;
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    unary_run = 0;
                    i += 2;
                } else {
                    let count = if let Some((_, t, _, _, _)) = stack.last_mut() {
                        *t = t.saturating_add(1);
                        *t
                    } else {
                        top_ternary = top_ternary.saturating_add(1);
                        top_ternary
                    };
                    if usize::from(count) > MAX_WEB_DELIM_DEPTH {
                        return Err(i);
                    }
                    can_start_regex = true;
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    unary_run = 0;
                    i += 1;
                }
            }
            b':' => {
                let cur_ternary = stack.last().map_or(top_ternary, |(_, t, _, _, _)| *t);
                let in_paren_or_bracket = stack
                    .last()
                    .is_some_and(|(open, _, _, _, _)| matches!(*open, b'(' | b'['));
                if last_was_plain_ident && cur_ternary == 0 && !in_paren_or_bracket {
                    braceless_run = braceless_run.saturating_add(1);
                    if usize::from(braceless_run) > MAX_WEB_DELIM_DEPTH {
                        return Err(i);
                    }
                }
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
            }
            b'=' => {
                let prev = if i > 0 { Some(bytes[i - 1]) } else { None };
                let next = bytes.get(i + 1).copied();
                let is_comparison_or_arrow = next == Some(b'=')
                    || next == Some(b'>')
                    || matches!(prev, Some(b'=' | b'!' | b'<' | b'>'));
                if !is_comparison_or_arrow {
                    let count = if let Some((_, _, a, _, _)) = stack.last_mut() {
                        *a = a.saturating_add(1);
                        *a
                    } else {
                        top_assign = top_assign.saturating_add(1);
                        top_assign
                    };
                    if usize::from(count) > MAX_WEB_DELIM_DEPTH {
                        return Err(i);
                    }
                }
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
            }
            b'<' => {
                if can_start_regex && jsx_open_tag_base.is_none() {
                    if bytes.get(i + 1) == Some(&b'>') {
                        jsx_stack.push(stack.len());
                        if stack.len() + jsx_stack.len() > MAX_WEB_DELIM_DEPTH {
                            return Err(i);
                        }
                        can_start_regex = false;
                        asi_regex_on_newline = false;
                        pending_ctrl_paren = false;
                        last_was_plain_ident = false;
                        unary_run = 0;
                        i += 2;
                        continue;
                    }
                    if bytes
                        .get(i + 1)
                        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_' || *c == b'$')
                    {
                        jsx_open_tag_base = Some(stack.len());
                        can_start_regex = false;
                        asi_regex_on_newline = false;
                        pending_ctrl_paren = false;
                        last_was_plain_ident = false;
                        unary_run = 0;
                        i += 1;
                        continue;
                    }
                }
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
            }
            b'&' | b'|' | b'*' | b'%' | b'^' | b'>' => {
                can_start_regex = true;
                asi_regex_on_newline = false;
                pending_ctrl_paren = false;
                last_was_plain_ident = false;
                unary_run = 0;
                i += 1;
            }
            _ => {
                if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
                    let start = i;
                    i += 1;
                    while i < len
                        && (bytes[i].is_ascii_alphanumeric()
                            || bytes[i] == b'_'
                            || bytes[i] == b'$')
                    {
                        i += 1;
                    }
                    let word = &bytes[start..i];
                    can_start_regex = matches!(
                        word,
                        b"return"
                            | b"throw"
                            | b"case"
                            | b"typeof"
                            | b"void"
                            | b"delete"
                            | b"in"
                            | b"of"
                            | b"instanceof"
                            | b"new"
                            | b"await"
                            | b"yield"
                            | b"else"
                            | b"do"
                    );
                    asi_regex_on_newline = matches!(
                        word,
                        b"break" | b"continue" | b"return" | b"throw" | b"yield"
                    );
                    pending_ctrl_paren = matches!(word, b"if" | b"while" | b"for" | b"with");
                    if matches!(word, b"if" | b"else" | b"while" | b"for" | b"with" | b"do") {
                        braceless_run = braceless_run.saturating_add(1);
                        if usize::from(braceless_run) > MAX_WEB_DELIM_DEPTH {
                            return Err(start);
                        }
                        last_was_plain_ident = false;
                    } else {
                        last_was_plain_ident = !can_start_regex
                            && !matches!(word, b"break" | b"continue" | b"function" | b"class");
                    }
                    if matches!(word, b"typeof" | b"void" | b"delete" | b"await") {
                        unary_run += 1;
                        if unary_run > MAX_WEB_DELIM_DEPTH {
                            return Err(start);
                        }
                    } else {
                        unary_run = 0;
                    }
                } else {
                    can_start_regex = false;
                    asi_regex_on_newline = false;
                    pending_ctrl_paren = false;
                    last_was_plain_ident = false;
                    unary_run = 0;
                    i += 1;
                }
            }
        }
    }
    Ok(())
}

enum WebAstWork<'a> {
    Stmt(&'a Statement<'a>, usize),
    Expr(&'a Expression<'a>, usize),
    JsxElem(&'a oxc_ast::ast::JSXElement<'a>, usize),
    JsxFrag(&'a oxc_ast::ast::JSXFragment<'a>, usize),
}

/// Iterative, heap-backed AST depth check over `oxc_ast::ast::Program`.
/// Catches flat 50,000-term operator/member/call chains (`1 + 1 + ...`, `a.b.b...`) built
/// iteratively by `oxc_parser` before recursive passes (`SemanticBuilder`, `TypeChecker`,
/// `JsTsWarningCollector`, `Transformer`, `Codegen`) can overflow the stack.
pub(crate) fn oxc_program_exceeds_depth(
    program: &oxc_ast::ast::Program<'_>,
    max_depth: usize,
) -> Option<usize> {
    let mut stack: Vec<WebAstWork<'_>> = Vec::with_capacity(64);
    for stmt in program.body.iter().rev() {
        stack.push(WebAstWork::Stmt(stmt, 1));
    }

    while let Some(item) = stack.pop() {
        match item {
            WebAstWork::Stmt(stmt, depth) => {
                if depth > max_depth {
                    return Some(stmt.span().start as usize);
                }
                let next = depth + 1;
                match stmt {
                    Statement::BlockStatement(b) => {
                        for s in b.body.iter().rev() {
                            stack.push(WebAstWork::Stmt(s, next));
                        }
                    }
                    Statement::ExpressionStatement(e) => {
                        stack.push(WebAstWork::Expr(&e.expression, next));
                    }
                    Statement::VariableDeclaration(v) => {
                        for d in v.declarations.iter().rev() {
                            if let Some(init) = &d.init {
                                stack.push(WebAstWork::Expr(init, next));
                            }
                        }
                    }
                    Statement::FunctionDeclaration(f) => {
                        if let Some(body) = &f.body {
                            for s in body.statements.iter().rev() {
                                stack.push(WebAstWork::Stmt(s, next));
                            }
                        }
                    }
                    Statement::ClassDeclaration(c) => {
                        if let Some(sup) = &c.super_class {
                            stack.push(WebAstWork::Expr(sup, next));
                        }
                        for elem in c.body.body.iter().rev() {
                            match elem {
                                oxc_ast::ast::ClassElement::MethodDefinition(m) => {
                                    if let Some(body) = &m.value.body {
                                        for s in body.statements.iter().rev() {
                                            stack.push(WebAstWork::Stmt(s, next));
                                        }
                                    }
                                }
                                oxc_ast::ast::ClassElement::PropertyDefinition(p) => {
                                    if let Some(val) = &p.value {
                                        stack.push(WebAstWork::Expr(val, next));
                                    }
                                }
                                oxc_ast::ast::ClassElement::StaticBlock(sb) => {
                                    for s in sb.body.iter().rev() {
                                        stack.push(WebAstWork::Stmt(s, next));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Statement::ReturnStatement(r) => {
                        if let Some(arg) = &r.argument {
                            stack.push(WebAstWork::Expr(arg, next));
                        }
                    }
                    Statement::ThrowStatement(t) => {
                        stack.push(WebAstWork::Expr(&t.argument, next));
                    }
                    Statement::IfStatement(i) => {
                        if let Some(alt) = &i.alternate {
                            stack.push(WebAstWork::Stmt(alt, next));
                        }
                        stack.push(WebAstWork::Stmt(&i.consequent, next));
                        stack.push(WebAstWork::Expr(&i.test, next));
                    }
                    Statement::WhileStatement(w) => {
                        stack.push(WebAstWork::Stmt(&w.body, next));
                        stack.push(WebAstWork::Expr(&w.test, next));
                    }
                    Statement::DoWhileStatement(d) => {
                        stack.push(WebAstWork::Expr(&d.test, next));
                        stack.push(WebAstWork::Stmt(&d.body, next));
                    }
                    Statement::ForStatement(f) => {
                        stack.push(WebAstWork::Stmt(&f.body, next));
                        if let Some(u) = &f.update {
                            stack.push(WebAstWork::Expr(u, next));
                        }
                        if let Some(t) = &f.test {
                            stack.push(WebAstWork::Expr(t, next));
                        }
                        if let Some(init) = &f.init {
                            match init {
                                oxc_ast::ast::ForStatementInit::VariableDeclaration(vd) => {
                                    for d in vd.declarations.iter().rev() {
                                        if let Some(e) = &d.init {
                                            stack.push(WebAstWork::Expr(e, next));
                                        }
                                    }
                                }
                                _ => {
                                    if let Some(e) = init.as_expression() {
                                        stack.push(WebAstWork::Expr(e, next));
                                    }
                                }
                            }
                        }
                    }
                    Statement::ForInStatement(f) => {
                        stack.push(WebAstWork::Stmt(&f.body, next));
                        stack.push(WebAstWork::Expr(&f.right, next));
                    }
                    Statement::ForOfStatement(f) => {
                        stack.push(WebAstWork::Stmt(&f.body, next));
                        stack.push(WebAstWork::Expr(&f.right, next));
                    }
                    Statement::SwitchStatement(s) => {
                        for case in s.cases.iter().rev() {
                            for cs in case.consequent.iter().rev() {
                                stack.push(WebAstWork::Stmt(cs, next));
                            }
                            if let Some(t) = &case.test {
                                stack.push(WebAstWork::Expr(t, next));
                            }
                        }
                        stack.push(WebAstWork::Expr(&s.discriminant, next));
                    }
                    Statement::LabeledStatement(l) => {
                        stack.push(WebAstWork::Stmt(&l.body, next));
                    }
                    Statement::WithStatement(w) => {
                        stack.push(WebAstWork::Stmt(&w.body, next));
                        stack.push(WebAstWork::Expr(&w.object, next));
                    }
                    Statement::TryStatement(t) => {
                        if let Some(fin) = &t.finalizer {
                            for s in fin.body.iter().rev() {
                                stack.push(WebAstWork::Stmt(s, next));
                            }
                        }
                        if let Some(h) = &t.handler {
                            for s in h.body.body.iter().rev() {
                                stack.push(WebAstWork::Stmt(s, next));
                            }
                        }
                        for s in t.block.body.iter().rev() {
                            stack.push(WebAstWork::Stmt(s, next));
                        }
                    }
                    Statement::ExportNamedDeclaration(e) => {
                        if let Some(decl) = &e.declaration {
                            match decl {
                                Declaration::VariableDeclaration(vd) => {
                                    for d in vd.declarations.iter().rev() {
                                        if let Some(init) = &d.init {
                                            stack.push(WebAstWork::Expr(init, next));
                                        }
                                    }
                                }
                                Declaration::FunctionDeclaration(fd) => {
                                    if let Some(body) = &fd.body {
                                        for s in body.statements.iter().rev() {
                                            stack.push(WebAstWork::Stmt(s, next));
                                        }
                                    }
                                }
                                Declaration::ClassDeclaration(cd) => {
                                    for elem in cd.body.body.iter().rev() {
                                        match elem {
                                            oxc_ast::ast::ClassElement::MethodDefinition(m) => {
                                                if let Some(body) = &m.value.body {
                                                    for s in body.statements.iter().rev() {
                                                        stack.push(WebAstWork::Stmt(s, next));
                                                    }
                                                }
                                            }
                                            oxc_ast::ast::ClassElement::PropertyDefinition(p) => {
                                                if let Some(val) = &p.value {
                                                    stack.push(WebAstWork::Expr(val, next));
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Statement::ExportDefaultDeclaration(e) => {
                        if let Some(expr) = e.declaration.as_expression() {
                            stack.push(WebAstWork::Expr(expr, next));
                        } else {
                            match &e.declaration {
                                oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(
                                    fd,
                                ) => {
                                    if let Some(body) = &fd.body {
                                        for s in body.statements.iter().rev() {
                                            stack.push(WebAstWork::Stmt(s, next));
                                        }
                                    }
                                }
                                oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(
                                    cd,
                                ) => {
                                    for elem in cd.body.body.iter().rev() {
                                        if let oxc_ast::ast::ClassElement::MethodDefinition(m) =
                                            elem
                                            && let Some(body) = &m.value.body
                                        {
                                            for s in body.statements.iter().rev() {
                                                stack.push(WebAstWork::Stmt(s, next));
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            WebAstWork::Expr(expr, depth) => {
                if depth > max_depth {
                    return Some(expr.span().start as usize);
                }
                let next = depth + 1;
                match expr {
                    Expression::BinaryExpression(b) => {
                        stack.push(WebAstWork::Expr(&b.right, next));
                        stack.push(WebAstWork::Expr(&b.left, next));
                    }
                    Expression::LogicalExpression(l) => {
                        stack.push(WebAstWork::Expr(&l.right, next));
                        stack.push(WebAstWork::Expr(&l.left, next));
                    }
                    Expression::UnaryExpression(u) => {
                        stack.push(WebAstWork::Expr(&u.argument, next));
                    }
                    Expression::UpdateExpression(u) => match &u.argument {
                        oxc_ast::ast::SimpleAssignmentTarget::StaticMemberExpression(m) => {
                            stack.push(WebAstWork::Expr(&m.object, next));
                        }
                        oxc_ast::ast::SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                            stack.push(WebAstWork::Expr(&m.expression, next));
                            stack.push(WebAstWork::Expr(&m.object, next));
                        }
                        oxc_ast::ast::SimpleAssignmentTarget::PrivateFieldExpression(m) => {
                            stack.push(WebAstWork::Expr(&m.object, next));
                        }
                        _ => {}
                    },
                    Expression::AssignmentExpression(a) => {
                        stack.push(WebAstWork::Expr(&a.right, next));
                        match &a.left {
                            oxc_ast::ast::AssignmentTarget::StaticMemberExpression(m) => {
                                stack.push(WebAstWork::Expr(&m.object, next));
                            }
                            oxc_ast::ast::AssignmentTarget::ComputedMemberExpression(m) => {
                                stack.push(WebAstWork::Expr(&m.expression, next));
                                stack.push(WebAstWork::Expr(&m.object, next));
                            }
                            oxc_ast::ast::AssignmentTarget::PrivateFieldExpression(m) => {
                                stack.push(WebAstWork::Expr(&m.object, next));
                            }
                            _ => {}
                        }
                    }
                    Expression::ConditionalExpression(c) => {
                        stack.push(WebAstWork::Expr(&c.alternate, next));
                        stack.push(WebAstWork::Expr(&c.consequent, next));
                        stack.push(WebAstWork::Expr(&c.test, next));
                    }
                    Expression::SequenceExpression(s) => {
                        for e in s.expressions.iter().rev() {
                            stack.push(WebAstWork::Expr(e, next));
                        }
                    }
                    Expression::ParenthesizedExpression(p) => {
                        stack.push(WebAstWork::Expr(&p.expression, next));
                    }
                    Expression::CallExpression(c) => {
                        for arg in c.arguments.iter().rev() {
                            if let Some(e) = arg.as_expression() {
                                stack.push(WebAstWork::Expr(e, next));
                            }
                        }
                        stack.push(WebAstWork::Expr(&c.callee, next));
                    }
                    Expression::NewExpression(n) => {
                        for arg in n.arguments.iter().rev() {
                            if let Some(e) = arg.as_expression() {
                                stack.push(WebAstWork::Expr(e, next));
                            }
                        }
                        stack.push(WebAstWork::Expr(&n.callee, next));
                    }
                    Expression::StaticMemberExpression(m) => {
                        stack.push(WebAstWork::Expr(&m.object, next));
                    }
                    Expression::ComputedMemberExpression(m) => {
                        stack.push(WebAstWork::Expr(&m.expression, next));
                        stack.push(WebAstWork::Expr(&m.object, next));
                    }
                    Expression::PrivateFieldExpression(m) => {
                        stack.push(WebAstWork::Expr(&m.object, next));
                    }
                    Expression::ChainExpression(ch) => match &ch.expression {
                        ChainElement::CallExpression(c) => {
                            for arg in c.arguments.iter().rev() {
                                if let Some(e) = arg.as_expression() {
                                    stack.push(WebAstWork::Expr(e, next));
                                }
                            }
                            stack.push(WebAstWork::Expr(&c.callee, next));
                        }
                        ChainElement::StaticMemberExpression(m) => {
                            stack.push(WebAstWork::Expr(&m.object, next));
                        }
                        ChainElement::ComputedMemberExpression(m) => {
                            stack.push(WebAstWork::Expr(&m.expression, next));
                            stack.push(WebAstWork::Expr(&m.object, next));
                        }
                        ChainElement::PrivateFieldExpression(m) => {
                            stack.push(WebAstWork::Expr(&m.object, next));
                        }
                        ChainElement::TSNonNullExpression(n) => {
                            stack.push(WebAstWork::Expr(&n.expression, next));
                        }
                    },
                    Expression::ArrayExpression(arr) => {
                        for el in arr.elements.iter().rev() {
                            if let Some(e) = el.as_expression() {
                                stack.push(WebAstWork::Expr(e, next));
                            }
                        }
                    }
                    Expression::ObjectExpression(obj) => {
                        for prop in obj.properties.iter().rev() {
                            match prop {
                                ObjectPropertyKind::ObjectProperty(p) => {
                                    stack.push(WebAstWork::Expr(&p.value, next));
                                    if let Some(k) = p.key.as_expression() {
                                        stack.push(WebAstWork::Expr(k, next));
                                    }
                                }
                                ObjectPropertyKind::SpreadProperty(s) => {
                                    stack.push(WebAstWork::Expr(&s.argument, next));
                                }
                            }
                        }
                    }
                    Expression::TemplateLiteral(t) => {
                        for e in t.expressions.iter().rev() {
                            stack.push(WebAstWork::Expr(e, next));
                        }
                    }
                    Expression::TaggedTemplateExpression(t) => {
                        for e in t.quasi.expressions.iter().rev() {
                            stack.push(WebAstWork::Expr(e, next));
                        }
                        stack.push(WebAstWork::Expr(&t.tag, next));
                    }
                    Expression::ArrowFunctionExpression(a) => {
                        for s in a.body.statements.iter().rev() {
                            stack.push(WebAstWork::Stmt(s, next));
                        }
                    }
                    Expression::FunctionExpression(f) => {
                        if let Some(body) = &f.body {
                            for s in body.statements.iter().rev() {
                                stack.push(WebAstWork::Stmt(s, next));
                            }
                        }
                    }
                    Expression::AwaitExpression(a) => {
                        stack.push(WebAstWork::Expr(&a.argument, next));
                    }
                    Expression::YieldExpression(y) => {
                        if let Some(arg) = &y.argument {
                            stack.push(WebAstWork::Expr(arg, next));
                        }
                    }
                    Expression::ImportExpression(i) => {
                        stack.push(WebAstWork::Expr(&i.source, next));
                    }
                    Expression::TSAsExpression(e) => {
                        stack.push(WebAstWork::Expr(&e.expression, next));
                    }
                    Expression::TSSatisfiesExpression(e) => {
                        stack.push(WebAstWork::Expr(&e.expression, next));
                    }
                    Expression::TSTypeAssertion(e) => {
                        stack.push(WebAstWork::Expr(&e.expression, next));
                    }
                    Expression::TSNonNullExpression(e) => {
                        stack.push(WebAstWork::Expr(&e.expression, next));
                    }
                    Expression::TSInstantiationExpression(e) => {
                        stack.push(WebAstWork::Expr(&e.expression, next));
                    }
                    Expression::JSXElement(el) => {
                        stack.push(WebAstWork::JsxElem(el, next));
                    }
                    Expression::JSXFragment(frag) => {
                        stack.push(WebAstWork::JsxFrag(frag, next));
                    }
                    _ => {}
                }
            }
            WebAstWork::JsxElem(el, depth) => {
                if depth > max_depth {
                    return Some(el.span.start as usize);
                }
                let next = depth + 1;
                for child in el.children.iter().rev() {
                    match child {
                        JSXChild::Element(c) => stack.push(WebAstWork::JsxElem(c, next)),
                        JSXChild::Fragment(f) => stack.push(WebAstWork::JsxFrag(f, next)),
                        JSXChild::ExpressionContainer(ec) => {
                            if let Some(e) = ec.expression.as_expression() {
                                stack.push(WebAstWork::Expr(e, next));
                            }
                        }
                        _ => {}
                    }
                }
                for attr in el.opening_element.attributes.iter().rev() {
                    if let oxc_ast::ast::JSXAttributeItem::Attribute(a) = attr
                        && let Some(oxc_ast::ast::JSXAttributeValue::ExpressionContainer(ec)) =
                            &a.value
                        && let Some(e) = ec.expression.as_expression()
                    {
                        stack.push(WebAstWork::Expr(e, next));
                    }
                }
            }
            WebAstWork::JsxFrag(frag, depth) => {
                if depth > max_depth {
                    return Some(frag.span.start as usize);
                }
                let next = depth + 1;
                for child in frag.children.iter().rev() {
                    match child {
                        JSXChild::Element(c) => stack.push(WebAstWork::JsxElem(c, next)),
                        JSXChild::Fragment(f) => stack.push(WebAstWork::JsxFrag(f, next)),
                        JSXChild::ExpressionContainer(ec) => {
                            if let Some(e) = ec.expression.as_expression() {
                                stack.push(WebAstWork::Expr(e, next));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(language: ScriptLanguage, source: &str) -> Script {
        Script {
            language,
            source: source.into(),
        }
    }

    #[test]
    fn javascript_preserves_source_and_allows_function_body_return() {
        let source = "if (this.x > 20) return;\nthis.x += 2;";
        assert_eq!(
            compile(&script(ScriptLanguage::JavaScript, source)).unwrap(),
            source
        );
    }

    #[test]
    fn syntax_error_has_original_source_position() {
        let diagnostics =
            compile(&script(ScriptLanguage::JavaScript, "this.play();\nlet = ;")).unwrap_err();
        assert_eq!(diagnostics[0].line, 2);
        assert!(diagnostics[0].column > 1);
    }

    #[test]
    fn javascript_rejects_module_syntax_in_handlers() {
        assert!(compile(&script(ScriptLanguage::JavaScript, "import x from 'x';")).is_err());
        assert!(compile(&script(ScriptLanguage::JavaScript, "break;")).is_err());
        assert!(
            compile(&script(
                ScriptLanguage::JavaScript,
                "with (this) { x = 1; }"
            ))
            .is_err()
        );
        assert!(compile(&script(ScriptLanguage::JavaScript, "let x = 010;")).is_err());
        assert!(
            compile(&script(
                ScriptLanguage::JavaScript,
                "} const escaped = 1; function x(){"
            ))
            .is_err()
        );
    }

    #[test]
    fn typescript_is_transformed_with_real_parser() {
        let output = compile(&script(
            ScriptLanguage::TypeScript,
            "interface Point { x: number; }\nconst p: Point = { x: 4 }; this.x = p.x;",
        ))
        .unwrap();
        assert!(!output.contains("interface Point"));
        assert!(!output.contains(": Point"));
        assert!(output.contains("this.x = p.x"));
        assert!(output.contains(".call(this)"));
    }

    #[test]
    fn diagnostic_counts_unicode_characters() {
        let input = script(ScriptLanguage::ActionScript3, "// привет\n  α + @");
        let error = Diagnostic::at(&input, input.source.find('@').unwrap(), "unsupported");
        assert_eq!((error.line, error.column), (2, 7));
    }

    #[test]
    fn line_coordinates_support_all_script_line_terminators() {
        for ending in ["\n", "\r\n", "\r", "\u{2028}", "\u{2029}"] {
            let source = format!("α{ending}β");
            let first_end = 'α'.len_utf8();
            let second_start = first_end + ending.len();

            assert_eq!(
                logical_line_byte_bounds(&source, 0),
                (0, first_end),
                "line zero with {ending:?}"
            );
            assert_eq!(
                logical_line_byte_bounds(&source, 1),
                (0, first_end),
                "first line with {ending:?}"
            );
            assert_eq!(
                logical_line_byte_bounds(&source, 2),
                (second_start, source.len()),
                "second line with {ending:?}"
            );
            assert_eq!(
                logical_line_byte_bounds(&source, usize::MAX),
                (source.len(), source.len()),
                "past final line with {ending:?}"
            );

            assert_eq!(line_col_to_byte_offset(&source, 0, 0), 0);
            assert_eq!(line_col_to_byte_offset(&source, 1, usize::MAX), first_end);
            assert_eq!(
                line_col_to_byte_offset(&source, 2, 1),
                second_start,
                "second line start with {ending:?}"
            );
            assert_eq!(
                line_col_to_byte_offset(&source, usize::MAX, 1),
                source.len(),
                "past final line with {ending:?}"
            );

            for offset in first_end..second_start {
                assert_eq!(
                    byte_offset_to_line_col(&source, offset),
                    (1, 2),
                    "offset {offset} inside {ending:?}"
                );
            }
            assert_eq!(
                byte_offset_to_line_col(&source, second_start),
                (2, 1),
                "offset after {ending:?}"
            );
            assert_eq!(
                byte_offset_to_line_col(&source, usize::MAX),
                (2, 2),
                "past source end with {ending:?}"
            );

            for (line, column) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
                let offset = line_col_to_byte_offset(&source, line, column);
                assert_eq!(
                    byte_offset_to_line_col(&source, offset),
                    (line, column),
                    "round trip at {line}:{column} with {ending:?}"
                );
            }
        }
    }

    #[test]
    fn final_empty_line_and_empty_source_have_stable_bounds() {
        assert_eq!(logical_line_byte_bounds("", 1), (0, 0));
        assert_eq!(line_col_to_byte_offset("", 1, usize::MAX), 0);

        for ending in ["\n", "\r\n", "\r", "\u{2028}", "\u{2029}"] {
            let source = format!("a{ending}");
            assert_eq!(logical_line_byte_bounds(&source, 1), (0, 1));
            assert_eq!(
                logical_line_byte_bounds(&source, 2),
                (source.len(), source.len())
            );
            assert_eq!(line_col_to_byte_offset(&source, 1, usize::MAX), 1);
            assert_eq!(
                line_col_to_byte_offset(&source, 2, usize::MAX),
                source.len()
            );
            assert_eq!(
                byte_offset_to_line_col(&source, source.len()),
                (2, 1),
                "final empty line after {ending:?}"
            );
        }
    }

    #[test]
    fn out_of_range_diagnostic_quick_fix_stays_on_its_logical_line() {
        for ending in ["\n", "\r\n", "\r", "\u{2028}", "\u{2029}"] {
            let source = format!("keep{ending}fo{ending}foo");
            let diagnostic = Diagnostic::new(
                ScriptLanguage::TypeScript,
                2,
                usize::MAX,
                "Cannot find name 'fo'. Did you mean 'foo'?",
            );
            let fixes = diagnostic.quick_fixes(&source);
            let fix = fixes
                .iter()
                .find(|fix| fix.replacement == "foo")
                .expect("spelling correction");
            let (line_start, line_end) = logical_line_byte_bounds(&source, 2);
            assert_eq!(fix.span, (line_start, line_start + 2));
            assert!(fix.span.1 <= line_end);
            assert_eq!(
                warnings::apply_quick_fix(&source, fix),
                source.replacen("fo", "foo", 1),
                "quick fix on line after {ending:?}"
            );
        }
    }

    #[test]
    fn web_as_intrinsics_stays_in_sync_with_as_runtime_prelude() {
        let intrinsics = include_str!("../../../web/as-intrinsics.js");
        let expected_json =
            serde_json::to_string(&as_runtime_prelude_js()).expect("serialize AS prelude");
        assert!(
            intrinsics.contains(&expected_json),
            "web/as-intrinsics.js is out of sync with neoflash_script::as_runtime_prelude_js()"
        );
    }

    #[test]
    fn jsx_in_all_control_flow_and_expression_branches_transforms_cleanly_rt33() {
        let cases = [
            "const out = []; for (let i = 0; i < 2; i++) { out.push(<div id=\"item\">{i}</div>); } this.n = out.length;",
            "let i = 0; while (i < 1) { this.el = <><span>ok</span></>; i++; }",
            "try { throw 1; } catch (_) { this.el = <Sprite x={4} />; }",
            "switch (1) { case 1: this.el = (true && <MovieClip name=\"m\" />); break; }",
            "class View { render() { return `wrap:${(<TextField text=\"hi\" />).type}`; } } this.v = new View().render();",
        ];
        let empty_proj = Project::blank();
        let prog = compile_project(&empty_proj).expect("blank project compiles");
        for src in cases {
            let s = Script {
                language: ScriptLanguage::JavaScript,
                source: src.to_owned(),
            };
            let direct = compile(&s).expect(src);
            assert!(
                direct.contains("__nfJsx"),
                "expected JSX transform for {src}: {direct}"
            );
            assert!(
                !direct.contains("<div")
                    && !direct.contains("<>")
                    && !direct.contains("<Sprite")
                    && !direct.contains("<MovieClip")
                    && !direct.contains("<TextField"),
                "untransformed JSX leaked for {src}: {direct}"
            );
            let mapped = compile_with_program_source_map(&s, &prog, "frame1.js").expect(src);
            assert!(mapped.code.contains("__nfJsx"));
            assert!(!mapped.source_map.decode_segments().is_empty());
        }

        // Plain non-JSX JavaScript preserves direct fast-path output.
        let plain = Script {
            language: ScriptLanguage::JavaScript,
            source: "const total = 2 + 3;\nthis.total = total;".to_owned(),
        };
        let plain_out = compile(&plain).expect("plain JS compiles");
        assert_eq!(plain_out, plain.source);
    }

    #[test]
    fn project_compile_and_check_work_with_filtered_languages_and_binary_resources_rt34() {
        let mut proj = Project::demo();
        proj.script_language = Some(ScriptLanguage::TypeScript);
        proj.also_compile_compatible_scripts = false;
        proj.document_class = Some("AppController".to_owned());
        proj.resources.push(
            neoflash_core::ResourceUnit::from_bytes(
                "res-png",
                "assets/heavy.png",
                "image/png",
                &vec![0x89; 4096],
            )
            .unwrap(),
        );
        proj.sources = vec![
            SourceUnit {
                id: "ts-app".into(),
                path: "AppController.ts".into(),
                language: ScriptLanguage::TypeScript,
                source: "export class AppController { ready(): boolean { return true; } }\n".into(),
            },
            SourceUnit {
                id: "skipped-as".into(),
                path: "LegacyOnly.as".into(),
                language: ScriptLanguage::ActionScript3,
                source: "package { public class LegacyOnly { broken syntax here } }\n".into(),
            },
        ];
        proj.symbols[0].class_name = Some("LegacyOnly".to_owned());
        proj.symbols[0]
            .timeline
            .scripts
            .push(neoflash_core::FrameScript {
                layer: None,
                frame: 0,
                script: Script {
                    language: ScriptLanguage::ActionScript2,
                    source: "tellTarget('bad') { ??? }".into(),
                },
            });
        proj.symbols[0]
            .timeline
            .scripts
            .push(neoflash_core::FrameScript {
                layer: None,
                frame: 0,
                script: Script {
                    language: ScriptLanguage::TypeScript,
                    source: "import { AppController } from './AppController';\nconst c = new AppController();\nthis.ok = c.ready();\n".into(),
                },
            });

        let checked = check_project(&proj).expect("filtered TS project should compile and check");
        assert!(checked.class_names.contains(&"AppController".to_owned()));
        assert!(!checked.class_names.contains(&"LegacyOnly".to_owned()));
    }

    #[test]
    fn debug_instrumentation_handles_multiline_literals_braceless_branches_and_tdz_rt37() {
        let src = r#"const items: number[] = [
    10,
    20,
    30
];
const banner: string = `line1
const notAVar = 999;
return fake;`;
let result: number = 0;
if (items.length === 3)
    result = items[0] + items[1];
else if (items.length > 0)
    result = items[0];
{
    result += 5;
    const innerShadow: number = 7;
    result += innerShadow;
}
outer: for (let i: number = 0; i < 2; i++) {
    if (i === 0) continue outer;
    result += i;
}
this.finalResult = `${result}:${banner.split("\n").length}`;
"#;
        let dbg = compile_debug(
            &Script {
                language: ScriptLanguage::TypeScript,
                source: src.to_owned(),
            },
            "multiline.ts",
        )
        .expect("multiline TS should compile with debug hooks");

        // Lines inside the array literal (2..=4) and template string (7..=8) must NEVER be breakable!
        for non_stmt_line in [2usize, 3, 4, 7, 8] {
            assert!(
                !dbg.breakable_lines.contains(&non_stmt_line),
                "line {non_stmt_line} inside literal must not be instrumented: {:?}",
                dbg.breakable_lines
            );
        }
        // Line 15 (`result += 5;`) precedes `const innerShadow = 7;` (line 16) in the same block:
        // `innerShadow` is still in TDZ at line 15, then becomes visible at line 17!
        assert!(
            !dbg.locals_by_line[&15].contains(&"innerShadow".to_owned()),
            "TDZ binding must not be read before initialization: {:?}",
            dbg.locals_by_line[&15]
        );
        assert!(
            dbg.locals_by_line[&17].contains(&"innerShadow".to_owned()),
            "initialized block binding must be visible after declaration: {:?}",
            dbg.locals_by_line[&17]
        );
        assert!(
            !dbg.locals_by_line
                .values()
                .any(|v| v.contains(&"notAVar".to_owned())),
            "string contents must never be scraped as locals"
        );
    }

    #[test]
    fn sourcemaps_support_legacy_cr_unicode_separators_and_sublinear_runtime_locations_rt38() {
        for sep in ["\r", "\r\n", "\n", "\u{2028}", "\u{2029}"] {
            let as_src = format!("var a:int = 1;{sep}var b:int = a + 2;{sep}trace(b);");
            let compiled = compile_with_source_map(
                &Script {
                    language: ScriptLanguage::ActionScript3,
                    source: as_src,
                },
                "legacy.as",
            )
            .expect("AS3 with custom line separator compiles");
            let locs = compiled.source_map.runtime_locations();
            let lines: std::collections::BTreeSet<usize> = locs.iter().map(|l| l.line).collect();
            assert!(
                lines.contains(&1) && lines.contains(&2) && lines.contains(&3),
                "expected lines 1, 2, 3 for separator {sep:?}, got {lines:?}"
            );

            let ts_src = format!("const emoji = '🚀';{sep}const after: number = emoji.length;");
            let ts_compiled = compile_with_source_map(
                &Script {
                    language: ScriptLanguage::TypeScript,
                    source: ts_src,
                },
                "sep.ts",
            )
            .expect("TS with custom line separator compiles");
            let ts_lines: std::collections::BTreeSet<usize> = ts_compiled
                .source_map
                .runtime_locations()
                .into_iter()
                .map(|l| l.line)
                .collect();
            assert!(
                ts_lines.contains(&1) && ts_lines.contains(&2),
                "expected TS lines 1 and 2 for separator {sep:?}, got {ts_lines:?}"
            );
        }

        // 8,000-line runtime_locations() scaling check (`O(L)` pre-indexed instead of `O(L^2)`).
        let line_count = 8_000usize;
        let big_source: String = (0..line_count)
            .map(|i| format!("  var v{i}:int = {i};\r"))
            .collect();
        let segments: Vec<SourceMappingSegment> = (0..line_count)
            .map(|i| SourceMappingSegment {
                generated_line: i,
                generated_column: 2,
                source_index: 0,
                original_line: i,
                original_column: 2,
                name_index: None,
            })
            .collect();
        let big_map = SourceMap::from_segments(
            None,
            vec!["big.as".into()],
            vec![big_source],
            vec![],
            segments,
        );
        let start = std::time::Instant::now();
        let locs = big_map.runtime_locations();
        let elapsed = start.elapsed();
        assert_eq!(locs.len(), line_count);
        assert_eq!(locs.last().unwrap().line, line_count);
        assert_eq!(locs.last().unwrap().column, 3);
        assert!(
            elapsed < std::time::Duration::from_millis(200),
            "runtime_locations on 8,000 lines took {elapsed:?}"
        );
    }

    #[test]
    fn t551_as3_delete_inside_with_and_e4x_never_panics() {
        for bad in [
            "with ({}) { delete this; }",
            "var x:XML = <a/>; var r:* = x.(delete this);",
            "with ({}) { delete super; }",
        ] {
            let err = compile(&Script {
                language: ScriptLanguage::ActionScript3,
                source: bad.into(),
            })
            .expect_err("AS3 delete this/super inside with or E4X must produce a diagnostic");
            assert!(
                err.iter().any(|d| {
                    d.message.contains("delete requires") || d.message.contains("'super'")
                }),
                "unexpected diagnostics for {bad:?}: {err:?}"
            );
        }

        let catch_in_with = Script {
            language: ScriptLanguage::ActionScript3,
            source: "var obj:Object = { a: 1 };\nwith (obj) {\n  delete a;\n  try { throw 1; } catch (e:*) { var ok:Boolean = delete e; }\n}\n".into(),
        };
        let compiled = compile(&catch_in_with)
            .expect("AS3 delete of inner catch binding inside with must compile without panicking");
        assert!(compiled.contains("false"), "{compiled}");
    }
}
