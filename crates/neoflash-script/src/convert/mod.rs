//! Deterministic AST-based script conversion (`AS1/AS2 <-> AS3`, `AS1/AS2/AS3 -> JS`) and
//! Swift 6 scene/proxy code generation (`compile_project_scripts_to_swift`).
//!
//! Zero AI / LLM heuristics: every rewrite operates over NeoFlash's ActionScript lexer, AST,
//! stage symbol/instance graph (`ProjectStageIndex`), and lexical type environment (`TypeEnv`).

pub(crate) mod emit_as2;
pub(crate) mod emit_as3;
pub(crate) mod emit_js;
pub(crate) mod emit_swift;
pub(crate) mod emit_swift_helpers;
pub(crate) mod hir;
pub(crate) mod js_ts_swift;
pub(crate) mod swift_contract;

#[cfg(test)]
mod tests;

pub use emit_swift::{SwiftCompiledProject, SwiftCompiledSymbol, compile_project_scripts_to_swift};
pub use swift_contract::{SwiftProxyMethod, SwiftProxyParam};

use crate::actionscript::ast::Stmt;
use emit_as2::{emit_as2_class, emit_as2_timeline_script};
use emit_as3::{SynthesizedLinkage, emit_as3_class, emit_as3_timeline_script};
use emit_js::{
    JsModuleRegistry, display_base_shim_block, emit_js_class, emit_js_timeline_script,
    relative_module_specifier, to_js_module_path,
};
use hir::{
    LiftedObjectHandler, LiftedTriggerKind, ParsedClass, ProjectStageIndex,
    canonicalize_as1_script, parse_class_unit, parse_timeline_script, short_type_name,
};
use neoflash_core::{
    FrameScript, ObjectEvent, Project, ResourceUnit, Script, ScriptLanguage, SourceUnit,
    SymbolKind, new_id,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Target language for deterministic AST project script conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversionTarget {
    ActionScript3,
    ActionScript2,
    JavaScript,
}

impl ConversionTarget {
    pub fn script_language(self) -> ScriptLanguage {
        match self {
            Self::ActionScript3 => ScriptLanguage::ActionScript3,
            Self::ActionScript2 => ScriptLanguage::ActionScript2,
            Self::JavaScript => ScriptLanguage::JavaScript,
        }
    }
}

/// Classification of non-1:1 transformations recorded during script conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversionIssueKind {
    /// A deterministic runtime helper shim (e.g. `Key.isDown` listener state) was injected.
    ShimInjected,
    /// A construct was lowered to a compatible approximation (e.g. `Vector.<T>` -> `Array`).
    Approximated,
    /// A construct has no automatic equivalent in the target VM (e.g. `E4X`, `Stage3D`) and was marked with `FIXME`.
    ManualAttention,
}

/// A single diagnostic note recorded in a [`ConversionReport`] or [`SwiftCompiledProject`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversionIssue {
    pub kind: ConversionIssueKind,
    pub location: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// Summary and diagnostic report produced by [`convert_project_scripts`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversionReport {
    pub source_language: ScriptLanguage,
    pub target_language: ScriptLanguage,
    pub converted_frame_scripts: usize,
    pub converted_object_scripts: usize,
    pub converted_source_units: usize,
    pub auto_named_instances: usize,
    pub issues: Vec<ConversionIssue>,
}

/// Convert all timeline frame scripts, stage instance object scripts, and source class units in
/// `project` to `target` deterministically, returning the validated converted [`Project`] and
/// a detailed [`ConversionReport`].
pub fn convert_project_scripts(
    project: &Project,
    target: ConversionTarget,
) -> Result<(Project, ConversionReport), String> {
    let source_language = project
        .script_language
        .unwrap_or_else(|| project.infer_script_language());
    let target_language = target.script_language();

    let mut has_actionscript = false;
    let mut web_language = None;
    for (language, source) in script_entries(project) {
        if !source.trim().is_empty() {
            if language.is_actionscript() {
                has_actionscript = true;
            } else {
                web_language = Some(language);
            }
        }
    }
    if target_language.is_actionscript()
        && let Some(language) =
            web_language.or_else(|| (!source_language.is_actionscript()).then_some(source_language))
    {
        return Err(format!(
            "Converting {language:?} scripts to {target_language:?} is not supported: NeoFlash's deterministic script converter translates ActionScript 1.0/2.0 <-> ActionScript 3.0 and ActionScript 1.0/2.0/3.0 -> JavaScript."
        ));
    }

    let mut out = project.clone();
    let mut report = ConversionReport {
        source_language,
        target_language,
        converted_frame_scripts: 0,
        converted_object_scripts: 0,
        converted_source_units: 0,
        auto_named_instances: 0,
        issues: Vec::new(),
    };

    if target == ConversionTarget::JavaScript
        && (web_language.is_some() || !source_language.is_actionscript())
    {
        normalize_web_to_js(&mut out, &mut report)?;
        if !has_actionscript {
            out.script_language = Some(target_language);
            out.upgrade_format_for_features();
            validate_converted_project(&out)?;
            return Ok((out, report));
        }
    }

    let has_any_different_lang =
        script_entries(&out).any(|(language, _)| language != target_language);
    if source_language == target_language && !has_any_different_lang {
        out.script_language = Some(target_language);
        out.upgrade_format_for_features();
        validate_converted_project(&out)?;
        return Ok((out, report));
    }

    // 4. Build `#include` lookup map across `resources` and `sources`.
    let includes = build_include_lookup(&out);

    match target {
        ConversionTarget::ActionScript3 => convert_to_as3(&mut out, &includes, &mut report)?,
        ConversionTarget::ActionScript2 => convert_to_as2(&mut out, &includes, &mut report)?,
        ConversionTarget::JavaScript => convert_to_js(&mut out, &includes, &mut report)?,
    }

    out.script_language = Some(target_language);
    out.upgrade_format_for_features();
    validate_converted_project(&out)?;
    Ok((out, report))
}

fn script_entries(project: &Project) -> impl Iterator<Item = (ScriptLanguage, &str)> {
    project
        .sources
        .iter()
        .map(|unit| (unit.language, unit.source.as_str()))
        .chain(project.symbols.iter().flat_map(|symbol| {
            let timeline = &symbol.timeline;
            timeline
                .scripts
                .iter()
                .map(|frame| &frame.script)
                .chain(
                    timeline
                        .layers
                        .iter()
                        .flat_map(|layer| &layer.keyframes)
                        .flat_map(|frame| &frame.elements)
                        .flat_map(|element| element.scripts.iter().map(|object| &object.script)),
                )
                .map(|script| (script.language, script.source.as_str()))
        }))
}

fn validate_converted_project(project: &Project) -> Result<(), String> {
    project
        .validate()
        .map_err(|err| format!("Converted project failed document validation: {err}"))
}

/// Escape `/*` and `*/` inside text interpolated into generated `/* FIXME ... */` block comments
/// so neither nested Swift block comments nor closing `*/` sequences can break out into code.
pub(crate) fn escape_block_comment_body(raw: &str) -> String {
    raw.replace("/*", "/ *").replace("*/", "* /")
}

/// Reconstruct readable E4X XML literal text from the `{list, parts}` JSON builder IR.
pub(crate) fn reconstruct_xml_literal_source(encoded: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(encoded) {
        if let Some(parts) = v.get("parts").and_then(|p| p.as_array()) {
            let mut out = String::new();
            for part in parts {
                if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                    out.push_str(t);
                } else if part.get("hole").is_some() {
                    out.push_str("{expr}");
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        if let Some(src) = v.get("source").and_then(|s| s.as_str())
            && !src.is_empty()
        {
            return src.to_owned();
        }
    }
    "<xml/>".into()
}

fn build_include_lookup(project: &Project) -> BTreeMap<String, ResourceUnit> {
    let mut map = BTreeMap::new();
    for res in &project.resources {
        let norm = crate::modules::normalize_module_path(&res.path);
        if !norm.is_empty() {
            map.insert(norm, res.clone());
        }
    }
    for unit in &project.sources {
        let norm = crate::modules::normalize_module_path(&unit.path);
        if !norm.is_empty()
            && !map.contains_key(&norm)
            && let Ok(res) = ResourceUnit::from_bytes(
                unit.id.clone(),
                unit.path.clone(),
                "text/plain",
                unit.source.as_bytes(),
            )
        {
            map.insert(norm, res);
        }
    }
    map
}

fn format_web_diags(errs: Vec<crate::Diagnostic>) -> String {
    errs.into_iter()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

fn handler_has_esm_syntax(script: &Script) -> bool {
    if crate::check_web_nesting_bounds(&script.source).is_err() {
        return false;
    }
    let allocator = oxc_allocator::Allocator::default();
    let wrapped = format!("function __neoflash_handler__() {{\n{}\n}}", script.source);
    let st_fn = crate::modules::source_type_for(script.language, None, false);
    let parsed_fn = oxc_parser::Parser::new(&allocator, &wrapped, st_fn).parse();
    let is_mod_stmt = |s: &oxc_ast::ast::Statement<'_>| {
        matches!(
            s,
            oxc_ast::ast::Statement::ImportDeclaration(_)
                | oxc_ast::ast::Statement::ExportNamedDeclaration(_)
                | oxc_ast::ast::Statement::ExportDefaultDeclaration(_)
                | oxc_ast::ast::Statement::ExportAllDeclaration(_)
                | oxc_ast::ast::Statement::TSImportEqualsDeclaration(_)
                | oxc_ast::ast::Statement::TSExportAssignment(_)
        )
    };
    if parsed_fn.errors.is_empty() {
        parsed_fn.program.body.iter().any(|top| match top {
            oxc_ast::ast::Statement::FunctionDeclaration(f) => f
                .body
                .as_ref()
                .is_some_and(|b| b.statements.iter().any(is_mod_stmt)),
            other => is_mod_stmt(other),
        })
    } else {
        let st_mod = crate::modules::source_type_for(script.language, None, true);
        let parsed_mod = oxc_parser::Parser::new(&allocator, &script.source, st_mod).parse();
        parsed_mod.program.body.iter().any(is_mod_stmt)
    }
}

fn rewrite_ts_specifier(
    importer_path: &str,
    raw_spec: &str,
    graph: &crate::modules::CompiledModuleGraph,
    renamed_modules: &BTreeMap<String, String>,
) -> Option<String> {
    let resolved = graph.resolve_specifier(importer_path, raw_spec)?;
    if !renamed_modules.contains_key(&resolved) {
        return None;
    }
    if let Some(stem) = raw_spec.strip_suffix(".ts") {
        Some(format!("{stem}.js"))
    } else {
        raw_spec
            .strip_suffix(".tsx")
            .map(|stem| format!("{stem}.jsx"))
    }
}

fn rewrite_js_module_specifiers_and_type_reexports(
    js_code: &str,
    importer_path: &str,
    graph: &crate::modules::CompiledModuleGraph,
    renamed_modules: &BTreeMap<String, String>,
) -> String {
    if graph.is_empty() || crate::check_web_nesting_bounds(js_code).is_err() {
        return js_code.to_owned();
    }
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(
        &allocator,
        js_code,
        oxc_span::SourceType::jsx().with_module(true),
    )
    .parse();
    if !parsed.errors.is_empty()
        || crate::oxc_program_exceeds_depth(&parsed.program, crate::MAX_WEB_AST_DEPTH).is_some()
    {
        return js_code.to_owned();
    }

    let export_name_str = |name: &oxc_ast::ast::ModuleExportName<'_>| -> String {
        match name {
            oxc_ast::ast::ModuleExportName::IdentifierName(id) => id.name.as_str().to_owned(),
            oxc_ast::ast::ModuleExportName::IdentifierReference(id) => id.name.as_str().to_owned(),
            oxc_ast::ast::ModuleExportName::StringLiteral(s) => s.value.as_str().to_owned(),
        }
    };

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for stmt in &parsed.program.body {
        match stmt {
            oxc_ast::ast::Statement::ImportDeclaration(imp) => {
                let raw_spec = imp.source.value.as_str();
                if let Some(new_spec) =
                    rewrite_ts_specifier(importer_path, raw_spec, graph, renamed_modules)
                    && let Ok(quoted) = serde_json::to_string(&new_spec)
                {
                    edits.push((
                        imp.source.span.start as usize,
                        imp.source.span.end as usize,
                        quoted,
                    ));
                }
            }
            oxc_ast::ast::Statement::ExportAllDeclaration(exp) => {
                let raw_spec = exp.source.value.as_str();
                if let Some(new_spec) =
                    rewrite_ts_specifier(importer_path, raw_spec, graph, renamed_modules)
                    && let Ok(quoted) = serde_json::to_string(&new_spec)
                {
                    edits.push((
                        exp.source.span.start as usize,
                        exp.source.span.end as usize,
                        quoted,
                    ));
                }
            }
            oxc_ast::ast::Statement::ExportNamedDeclaration(exp) => {
                let Some(src) = &exp.source else {
                    continue;
                };
                let raw_spec = src.value.as_str();
                let new_spec =
                    rewrite_ts_specifier(importer_path, raw_spec, graph, renamed_modules);
                let resolved_mod = graph
                    .resolve_specifier(importer_path, raw_spec)
                    .and_then(|id| graph.modules.get(&id));
                let has_pure_type_reexport = resolved_mod.is_some_and(|m| {
                    !m.has_star_reexport
                        && exp.specifiers.iter().any(|s| {
                            let local = export_name_str(&s.local);
                            m.exported_types.contains(&local) && !m.exported_values.contains(&local)
                        })
                });
                if has_pure_type_reexport && let Some(target_mod) = resolved_mod {
                    let kept: Vec<String> = exp
                        .specifiers
                        .iter()
                        .filter_map(|s| {
                            let local = export_name_str(&s.local);
                            if target_mod.exported_types.contains(&local)
                                && !target_mod.exported_values.contains(&local)
                            {
                                return None;
                            }
                            let exported = export_name_str(&s.exported);
                            if local == exported {
                                Some(local)
                            } else {
                                Some(format!("{local} as {exported}"))
                            }
                        })
                        .collect();
                    let final_spec = new_spec.as_deref().unwrap_or(raw_spec);
                    let quoted = serde_json::to_string(final_spec)
                        .unwrap_or_else(|_| format!("\"{final_spec}\""));
                    let replacement = if kept.is_empty() {
                        String::new()
                    } else {
                        format!("export {{ {} }} from {quoted};", kept.join(", "))
                    };
                    edits.push((exp.span.start as usize, exp.span.end as usize, replacement));
                } else if let Some(ns) = new_spec
                    && let Ok(quoted) = serde_json::to_string(&ns)
                {
                    edits.push((src.span.start as usize, src.span.end as usize, quoted));
                }
            }
            _ => {}
        }
    }

    if edits.is_empty() {
        return js_code.to_owned();
    }
    edits.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out = js_code.to_owned();
    for (start, end, rep) in edits {
        if start <= end && end <= out.len() {
            out.replace_range(start..end, &rep);
        }
    }
    out
}

fn strip_typescript_source(
    source: &str,
    path_hint: &str,
    allow_handler_return: bool,
) -> Result<String, String> {
    if let Err(offset) = crate::check_web_nesting_bounds(source) {
        let diag = crate::Diagnostic::at(
            &Script {
                language: ScriptLanguage::TypeScript,
                source: source.to_owned(),
            },
            offset,
            crate::WEB_NESTING_LIMIT_MSG,
        );
        return Err(diag.to_string());
    }

    let file_name = if path_hint.ends_with(".ts") || path_hint.ends_with(".tsx") {
        path_hint.to_owned()
    } else {
        "module.tsx".to_owned()
    };

    // 1. Try module-mode TypeScript stripping first (preserves ES `import` / `export` syntax cleanly).
    {
        let allocator = oxc_allocator::Allocator::default();
        let st = oxc_span::SourceType::tsx().with_module(true);
        let parsed = oxc_parser::Parser::new(&allocator, source, st).parse();
        if parsed.errors.is_empty() {
            let mut program = parsed.program;
            if let Some(offset) =
                crate::oxc_program_exceeds_depth(&program, crate::MAX_WEB_AST_DEPTH)
            {
                let diag = crate::Diagnostic::at(
                    &Script {
                        language: ScriptLanguage::TypeScript,
                        source: source.to_owned(),
                    },
                    offset,
                    crate::WEB_NESTING_LIMIT_MSG,
                );
                return Err(diag.to_string());
            }
            let sem = oxc_semantic::SemanticBuilder::new()
                .with_excess_capacity(2.0)
                .build(&program);
            if sem.errors.is_empty() {
                let transformed = oxc_transformer::Transformer::new(
                    &allocator,
                    std::path::Path::new(&file_name),
                    &oxc_transformer::TransformOptions::default(),
                )
                .build_with_scoping(sem.semantic.into_scoping(), &mut program);
                if !transformed.errors.is_empty() {
                    return Err(transformed
                        .errors
                        .into_iter()
                        .map(|e| format!("{path_hint}: {e}"))
                        .collect::<Vec<_>>()
                        .join("; "));
                }
                #[allow(deprecated)]
                if !transformed.helpers_used.is_empty() {
                    return Err(format!(
                        "{path_hint}: This TypeScript construct requires runtime helpers not yet bundled by NeoFlash. Use equivalent plain JavaScript."
                    ));
                }
                let generated = oxc_codegen::Codegen::new().build(&program);
                return Ok(generated.code);
            }
        } else if !allow_handler_return {
            return Err(parsed
                .errors
                .into_iter()
                .map(|e| format!("{path_hint}: {e}"))
                .collect::<Vec<_>>()
                .join("; "));
        }
    }

    // 2. Fallback for frame/object handlers that use top-level `return` without module syntax.
    const WRAP_PREFIX: &str = "function __nf_strip_ts__() {\n";
    let wrapped = format!("{WRAP_PREFIX}{source}\n}}");
    let allocator = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::tsx().with_module(false);
    let parsed = oxc_parser::Parser::new(&allocator, &wrapped, st).parse();
    if !parsed.errors.is_empty() {
        return Err(parsed
            .errors
            .into_iter()
            .map(|e| format!("{path_hint}: {e}"))
            .collect::<Vec<_>>()
            .join("; "));
    }
    let mut program = parsed.program;
    if let Some(offset) = crate::oxc_program_exceeds_depth(&program, crate::MAX_WEB_AST_DEPTH) {
        let diag = crate::Diagnostic::at(
            &Script {
                language: ScriptLanguage::TypeScript,
                source: source.to_owned(),
            },
            offset.saturating_sub(WRAP_PREFIX.len()),
            crate::WEB_NESTING_LIMIT_MSG,
        );
        return Err(diag.to_string());
    }
    let sem = oxc_semantic::SemanticBuilder::new()
        .with_excess_capacity(2.0)
        .build(&program);
    if !sem.errors.is_empty() {
        return Err(sem
            .errors
            .into_iter()
            .map(|e| format!("{path_hint}: {e}"))
            .collect::<Vec<_>>()
            .join("; "));
    }
    let transformed = oxc_transformer::Transformer::new(
        &allocator,
        std::path::Path::new("handler.tsx"),
        &oxc_transformer::TransformOptions::default(),
    )
    .build_with_scoping(sem.semantic.into_scoping(), &mut program);
    if !transformed.errors.is_empty() {
        return Err(transformed
            .errors
            .into_iter()
            .map(|e| format!("{path_hint}: {e}"))
            .collect::<Vec<_>>()
            .join("; "));
    }
    #[allow(deprecated)]
    if !transformed.helpers_used.is_empty() {
        return Err(format!(
            "{path_hint}: This TypeScript construct requires runtime helpers not yet bundled by NeoFlash. Use equivalent plain JavaScript."
        ));
    }
    let code = oxc_codegen::Codegen::new().build(&program).code;
    let inner = code
        .find('{')
        .and_then(|open| code.rfind('}').map(|close| &code[open + 1..close]))
        .unwrap_or(&code)
        .trim_matches('\n');
    Ok(if inner.is_empty() {
        String::new()
    } else {
        format!("{inner}\n")
    })
}

fn normalize_web_to_js(project: &mut Project, report: &mut ConversionReport) -> Result<(), String> {
    // 1. Validate the full web module graph and every TS/modular handler up front so type errors,
    //    unresolved specifiers, and illegal handler exports fail identically to `compile_project`.
    let graph = {
        let web_units: Vec<&SourceUnit> = project
            .sources
            .iter()
            .filter(|u| {
                matches!(
                    u.language,
                    ScriptLanguage::JavaScript | ScriptLanguage::TypeScript
                )
            })
            .collect();
        crate::modules::compile_web_modules(&web_units).map_err(format_web_diags)?
    };

    for sym in &project.symbols {
        for fs in &sym.timeline.scripts {
            if !matches!(
                fs.script.language,
                ScriptLanguage::JavaScript | ScriptLanguage::TypeScript
            ) || fs.script.source.trim().is_empty()
            {
                continue;
            }
            if !graph.is_empty() || handler_has_esm_syntax(&fs.script) {
                crate::modules::compile_handler_with_modules(&fs.script, &graph)
                    .map_err(format_web_diags)?;
            } else if fs.script.language == ScriptLanguage::TypeScript {
                crate::compile_web_mapped(&fs.script, true, &sym.name).map_err(format_web_diags)?;
            }
        }
        for layer in &sym.timeline.layers {
            for kf in &layer.keyframes {
                for el in &kf.elements {
                    for os in &el.scripts {
                        if !matches!(
                            os.script.language,
                            ScriptLanguage::JavaScript | ScriptLanguage::TypeScript
                        ) || os.script.source.trim().is_empty()
                        {
                            continue;
                        }
                        if !graph.is_empty() || handler_has_esm_syntax(&os.script) {
                            crate::modules::compile_handler_with_modules(&os.script, &graph)
                                .map_err(format_web_diags)?;
                        } else if os.script.language == ScriptLanguage::TypeScript {
                            crate::compile_web_mapped(&os.script, true, &el.name)
                                .map_err(format_web_diags)?;
                        }
                    }
                }
            }
        }
    }

    // 2. Compute renamed `.ts` -> `.js` / `.tsx` -> `.jsx` paths for module specifier updates.
    let mut renamed_modules: BTreeMap<String, String> = BTreeMap::new();
    for unit in &project.sources {
        if unit.language == ScriptLanguage::TypeScript {
            let old_norm = crate::modules::normalize_module_path(&unit.path);
            let new_path = if let Some(stem) = unit.path.strip_suffix(".ts") {
                format!("{stem}.js")
            } else if let Some(stem) = unit.path.strip_suffix(".tsx") {
                format!("{stem}.jsx")
            } else {
                format!("{}.js", unit.path)
            };
            let new_norm = crate::modules::normalize_module_path(&new_path);
            if !old_norm.is_empty() {
                renamed_modules.insert(old_norm, new_norm);
            }
        }
    }

    // 3. Convert TypeScript `SourceUnit`s to JavaScript ES modules and rewrite `.ts`/`.tsx` specifiers.
    for unit in &mut project.sources {
        let orig_norm = crate::modules::normalize_module_path(&unit.path);
        if unit.language == ScriptLanguage::TypeScript {
            let stripped = strip_typescript_source(&unit.source, &unit.path, false)?;
            unit.source = rewrite_js_module_specifiers_and_type_reexports(
                &stripped,
                &orig_norm,
                &graph,
                &renamed_modules,
            );
            unit.language = ScriptLanguage::JavaScript;
            if let Some(stem) = unit.path.strip_suffix(".ts") {
                unit.path = format!("{stem}.js");
            } else if let Some(stem) = unit.path.strip_suffix(".tsx") {
                unit.path = format!("{stem}.jsx");
            } else {
                unit.path = format!("{}.js", unit.path);
            }
            report.converted_source_units += 1;
        } else if unit.language == ScriptLanguage::JavaScript && !renamed_modules.is_empty() {
            unit.source = rewrite_js_module_specifiers_and_type_reexports(
                &unit.source,
                &orig_norm,
                &graph,
                &renamed_modules,
            );
        }
    }

    // 4. Convert TypeScript `FrameScript`s and `ObjectScript`s to clean JavaScript.
    for sym in &mut project.symbols {
        for fs in &mut sym.timeline.scripts {
            if fs.script.language == ScriptLanguage::TypeScript {
                let stripped = if fs.script.source.trim().is_empty() {
                    String::new()
                } else {
                    strip_typescript_source(&fs.script.source, &sym.name, true)?
                };
                fs.script.source = rewrite_js_module_specifiers_and_type_reexports(
                    &stripped,
                    "",
                    &graph,
                    &renamed_modules,
                );
                fs.script.language = ScriptLanguage::JavaScript;
                report.converted_frame_scripts += 1;
            } else if fs.script.language == ScriptLanguage::JavaScript
                && !renamed_modules.is_empty()
            {
                fs.script.source = rewrite_js_module_specifiers_and_type_reexports(
                    &fs.script.source,
                    "",
                    &graph,
                    &renamed_modules,
                );
            }
        }
        for layer in &mut sym.timeline.layers {
            for kf in &mut layer.keyframes {
                for el in &mut kf.elements {
                    for os in &mut el.scripts {
                        if os.script.language == ScriptLanguage::TypeScript {
                            let stripped = if os.script.source.trim().is_empty() {
                                String::new()
                            } else {
                                strip_typescript_source(&os.script.source, &el.name, true)?
                            };
                            os.script.source = rewrite_js_module_specifiers_and_type_reexports(
                                &stripped,
                                "",
                                &graph,
                                &renamed_modules,
                            );
                            os.script.language = ScriptLanguage::JavaScript;
                            report.converted_object_scripts += 1;
                        } else if os.script.language == ScriptLanguage::JavaScript
                            && !renamed_modules.is_empty()
                        {
                            os.script.source = rewrite_js_module_specifiers_and_type_reexports(
                                &os.script.source,
                                "",
                                &graph,
                                &renamed_modules,
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

// =========================================================================
// Stage ObjectScript & Legacy `on(...)` / `onClipEvent(...)` Lifter
// =========================================================================

/// Auto-name unnamed stage elements that carry `ObjectScript`s (`btn_1`, `clip_1` across all
/// keyframes of that element ID in the layer) and lift their handlers onto per-frame buckets
/// on the parent symbol timeline!
fn lift_symbol_object_scripts(
    project_snapshot: &Project,
    sym_idx: usize,
    out_project: &mut Project,
    includes: &BTreeMap<String, ResourceUnit>,
    report: &mut ConversionReport,
) -> Result<BTreeMap<u32, Vec<LiftedObjectHandler>>, String> {
    let mut used_names = BTreeSet::new();
    let mut names_by_element = BTreeMap::<_, BTreeSet<_>>::new();
    let mut owners_by_name = BTreeMap::<_, BTreeSet<_>>::new();
    for layer in &out_project.symbols[sym_idx].timeline.layers {
        for kf in &layer.keyframes {
            for el in &kf.elements {
                if !el.name.is_empty() {
                    let key = (layer.id.as_str(), el.id.as_str());
                    names_by_element
                        .entry(key)
                        .or_default()
                        .insert(el.name.as_str());
                    owners_by_name
                        .entry(el.name.as_str())
                        .or_default()
                        .insert(key);
                    used_names.insert(el.name.clone());
                }
            }
        }
    }

    let mut btn_counter = 0usize;
    let mut clip_counter = 0usize;
    let mut auto_names_by_layer_el: BTreeMap<(String, String), String> = BTreeMap::new();

    // Pass 1: discover unnamed elements with scripts and assign deterministic `btn_N` / `clip_N`
    for layer in &out_project.symbols[sym_idx].timeline.layers {
        for kf in &layer.keyframes {
            for el in &kf.elements {
                if !el.scripts.iter().any(|os| {
                    os.script.language.is_actionscript() && !os.script.source.trim().is_empty()
                }) || !el.name.is_empty()
                {
                    continue;
                }
                let key = (layer.id.clone(), el.id.clone());
                if auto_names_by_layer_el.contains_key(&key) {
                    continue;
                }
                // An authored name on another keyframe belongs to the same instance
                // when that identity and name are unambiguous throughout the symbol.
                if let Some(names) = names_by_element.get(&(layer.id.as_str(), el.id.as_str()))
                    && names.len() == 1
                    && let Some(name) = names.first()
                    && owners_by_name[name].len() == 1
                {
                    auto_names_by_layer_el.insert(key, (*name).to_owned());
                    report.auto_named_instances += 1;
                    continue;
                }
                let is_btn = el.effective_symbol_kind(project_snapshot) == Some(SymbolKind::Button)
                    || el.scripts.iter().any(|os| {
                        os.script.source.contains("on(") || os.script.source.contains("on (")
                    });
                let generated = loop {
                    let candidate = if is_btn {
                        btn_counter += 1;
                        format!("btn_{btn_counter}")
                    } else {
                        clip_counter += 1;
                        format!("clip_{clip_counter}")
                    };
                    if used_names.insert(candidate.clone()) {
                        break candidate;
                    }
                };
                auto_names_by_layer_el.insert(key, generated);
                report.auto_named_instances += 1;
            }
        }
    }

    // Propagate generated instance names across ALL keyframes of that `(layer_id, element_id)`!
    if !auto_names_by_layer_el.is_empty() {
        for layer in &mut out_project.symbols[sym_idx].timeline.layers {
            for kf in &mut layer.keyframes {
                for el in &mut kf.elements {
                    if el.name.is_empty()
                        && let Some(assigned) =
                            auto_names_by_layer_el.get(&(layer.id.clone(), el.id.clone()))
                    {
                        el.name = assigned.clone();
                    }
                }
            }
        }
    }

    // Pass 2: parse and drain `el.scripts` into `lifted_by_frame`
    let sym_name = out_project.symbols[sym_idx].name.clone();
    let mut lifted_by_frame: BTreeMap<u32, Vec<LiftedObjectHandler>> = BTreeMap::new();

    for layer in &mut out_project.symbols[sym_idx].timeline.layers {
        for kf in &mut layer.keyframes {
            let frame_no = kf.frame;
            for el in &mut kf.elements {
                if el.scripts.is_empty() {
                    continue;
                }
                let inst_name = el.name.clone();
                let is_button =
                    el.effective_symbol_kind(project_snapshot) == Some(SymbolKind::Button);
                let drained: Vec<_> = std::mem::take(&mut el.scripts);

                for os in drained {
                    if !os.script.language.is_actionscript()
                        && report.target_language == ScriptLanguage::JavaScript
                    {
                        el.scripts.push(os);
                        continue;
                    }
                    if os.script.source.trim().is_empty() {
                        continue;
                    }
                    let loc = format!("{sym_name}::{inst_name}::{:?}", os.event);
                    let parsed = parse_timeline_script(&os.script, "", includes)
                        .map_err(|e| format!("{loc}: {e}"))?;

                    let mut plain_stmts = Vec::new();
                    for stmt in parsed.statements {
                        if let Stmt::LegacyEvent(triggers, fn_box) = stmt.unlocated() {
                            for trig in triggers {
                                if let Some(kind) = LiftedTriggerKind::from_legacy(trig) {
                                    // Button `on(...)` executes with parent timeline as `this`;
                                    // MovieClip `onClipEvent(...)` executes with instance as `this`!
                                    let parent_is_this = !trig.clip_event;
                                    let is_as1 = os.script.language
                                        == ScriptLanguage::ActionScript1
                                        || project_snapshot.script_language
                                            == Some(ScriptLanguage::ActionScript1);
                                    lifted_by_frame.entry(frame_no).or_default().push(
                                        LiftedObjectHandler {
                                            instance_name: Some(inst_name.clone()),
                                            parent_is_this,
                                            is_as1,
                                            trigger: kind,
                                            body: fn_box.body.clone(),
                                        },
                                    );
                                }
                            }
                        } else {
                            plain_stmts.push(stmt);
                        }
                    }

                    if !plain_stmts.is_empty() {
                        let (trigger, parent_is_this) = match os.event {
                            ObjectEvent::Load => (LiftedTriggerKind::Load, is_button),
                            ObjectEvent::Click => (LiftedTriggerKind::MouseClick, is_button),
                            ObjectEvent::EnterFrame => (LiftedTriggerKind::EnterFrame, false),
                        };
                        let is_as1 = os.script.language == ScriptLanguage::ActionScript1
                            || project_snapshot.script_language
                                == Some(ScriptLanguage::ActionScript1);
                        lifted_by_frame
                            .entry(frame_no)
                            .or_default()
                            .push(LiftedObjectHandler {
                                instance_name: Some(inst_name.clone()),
                                parent_is_this,
                                is_as1,
                                trigger,
                                body: plain_stmts,
                            });
                    }

                    report.converted_object_scripts += 1;
                }
            }
        }
    }

    Ok(lifted_by_frame)
}

/// A layered frame can contain several independently authored scripts. Attach each
/// set of lifted handlers to the first script exactly once, retaining script order.
fn ensure_handler_frames(
    timeline: &mut neoflash_core::Timeline,
    handlers: &BTreeMap<u32, Vec<LiftedObjectHandler>>,
) {
    let existing: BTreeSet<_> = timeline.scripts.iter().map(|fs| fs.frame).collect();
    for &frame in handlers.keys().filter(|f| !existing.contains(f)) {
        let lang = if handlers
            .get(&frame)
            .is_some_and(|hs| hs.iter().any(|h| h.is_as1))
        {
            ScriptLanguage::ActionScript1
        } else {
            ScriptLanguage::ActionScript2
        };
        timeline.scripts.push(FrameScript {
            layer: timeline
                .layers
                .iter()
                .rev()
                .find(|l| l.properties.role != neoflash_core::LayerRole::Folder)
                .map(|l| l.id.clone()),
            frame,
            script: Script {
                language: lang,
                source: String::new(),
            },
        });
    }
    timeline.scripts.sort_by_key(|fs| fs.frame);
}

fn retain_action_source(unit: &SourceUnit, report: &mut ConversionReport) {
    report.issues.push(ConversionIssue {
        kind: ConversionIssueKind::ManualAttention,
        location: unit.path.clone(),
        line: 1,
        column: 1,
        message: "Retained the original ActionScript source as an editable project file. Referenced includes are expanded in their converted callers; this file is not a target-language class.".into(),
    });
}

/// Split any top-level `Stmt::LegacyEvent` blocks that were placed inside a `FrameScript` itself.
fn extract_frame_legacy_events(
    stmts: &[Stmt],
    is_as1: bool,
) -> (Vec<Stmt>, Vec<LiftedObjectHandler>) {
    let mut kept = Vec::new();
    let mut lifted = Vec::new();
    for stmt in stmts {
        if let Stmt::LegacyEvent(triggers, fn_box) = stmt.unlocated() {
            for trig in triggers {
                if let Some(kind) = LiftedTriggerKind::from_legacy(trig) {
                    lifted.push(LiftedObjectHandler {
                        instance_name: None,
                        parent_is_this: true,
                        is_as1,
                        trigger: kind,
                        body: fn_box.body.clone(),
                    });
                }
            }
        } else {
            kept.push(stmt.clone());
        }
    }
    (kept, lifted)
}

// =========================================================================
// Target 1: ActionScript 3.0 (`AS1/AS2 -> AS3`)
// =========================================================================

fn convert_to_as3(
    out: &mut Project,
    includes: &BTreeMap<String, ResourceUnit>,
    report: &mut ConversionReport,
) -> Result<(), String> {
    let project_is_as1 = out.script_language == Some(ScriptLanguage::ActionScript1);
    let snapshot = out.clone();
    let mut lifted_per_symbol: Vec<BTreeMap<u32, Vec<LiftedObjectHandler>>> = Vec::new();
    for sym_idx in 0..out.symbols.len() {
        let lifted = lift_symbol_object_scripts(&snapshot, sym_idx, out, includes, report)?;
        lifted_per_symbol.push(lifted);
    }

    // Build stage index AFTER auto-naming stage instances so `this.btn_1` / `this.clip_1` types are known!
    let stage = ProjectStageIndex::build(out);
    let mut all_synthesized: BTreeMap<String, SynthesizedLinkage> = BTreeMap::new();

    // 1. Convert `SourceUnit` classes
    let mut converted_sources = Vec::new();
    for unit in &out.sources {
        if unit.language == ScriptLanguage::ActionScript3 && !unit.source.contains("#include") {
            converted_sources.push(unit.clone());
            continue;
        }
        match parse_class_unit(unit, includes) {
            Ok(parsed_cls) => {
                let emitted = emit_as3_class(&parsed_cls, &unit.path, &stage);
                report.issues.extend(emitted.issues);
                for syn in emitted.synthesized_linkages {
                    all_synthesized.insert(syn.linkage_id.clone(), syn);
                }
                let expected_path = format!("{}.as", parsed_cls.qualified_name.replace('.', "/"));
                let new_path = if unit.path.trim().is_empty() {
                    expected_path
                } else {
                    unit.path.clone()
                };
                converted_sources.push(SourceUnit {
                    id: unit.id.clone(),
                    path: new_path,
                    language: ScriptLanguage::ActionScript3,
                    source: emitted.source,
                });
                report.converted_source_units += 1;
            }
            Err(err) => {
                if unit.source.contains("class ") || unit.source.contains("interface ") {
                    return Err(format!("{}: {err}", unit.path));
                }
                retain_action_source(unit, report);
                converted_sources.push(unit.clone());
            }
        }
    }
    out.sources = converted_sources;

    // 2. Convert each Symbol's timeline `FrameScript`s (and merge lifted `ObjectScript`s)
    for (sym_idx, mut lifted_map) in lifted_per_symbol.into_iter().enumerate() {
        let sym_id = out.symbols[sym_idx].id.clone();
        let sym_name = out.symbols[sym_idx].name.clone();

        // Ensure every frame with lifted object handlers has a `FrameScript` slot
        ensure_handler_frames(&mut out.symbols[sym_idx].timeline, &lifted_map);

        for fs in &mut out.symbols[sym_idx].timeline.scripts {
            let mut frame_lifted = lifted_map.remove(&fs.frame).unwrap_or_default();
            if fs.script.source.trim().is_empty() && frame_lifted.is_empty() {
                fs.script.language = ScriptLanguage::ActionScript3;
                continue;
            }
            let loc = format!("{sym_name}[frame {}]", fs.frame + 1);
            let is_as1 = project_is_as1 || fs.script.language == ScriptLanguage::ActionScript1;
            let mut parsed = if fs.script.source.trim().is_empty() {
                hir::ParsedScript {
                    expanded_source: String::new(),
                    language: if is_as1 {
                        ScriptLanguage::ActionScript1
                    } else {
                        ScriptLanguage::ActionScript2
                    },
                    imports: Vec::new(),
                    statements: Vec::new(),
                }
            } else {
                parse_timeline_script(&fs.script, "", includes)
                    .map_err(|e| format!("{loc}: {e}"))?
            };
            let (kept_stmts, inline_legacy) =
                extract_frame_legacy_events(&parsed.statements, is_as1);
            parsed.statements = kept_stmts;
            frame_lifted.extend(inline_legacy);
            canonicalize_as1_script(
                &mut parsed,
                &mut frame_lifted,
                stage.symbol_children.get(&sym_id),
                is_as1,
            );

            let emitted = emit_as3_timeline_script(&parsed, &frame_lifted, &sym_id, &loc, &stage);
            report.issues.extend(emitted.issues);
            for syn in emitted.synthesized_linkages {
                all_synthesized.insert(syn.linkage_id.clone(), syn);
            }
            fs.script.source = emitted.source;
            fs.script.language = ScriptLanguage::ActionScript3;
            report.converted_frame_scripts += 1;
        }
    }

    // 3. Ensure every `attachMovie` linkage symbol has `class_name` set and a concrete AS3 class in `out.sources`!
    let existing_classes: BTreeSet<String> = out
        .sources
        .iter()
        .filter_map(|u| parse_class_unit(u, &BTreeMap::new()).ok())
        .flat_map(|c| [c.short_name, c.qualified_name])
        .collect();

    for syn in all_synthesized.values() {
        for sym in &mut out.symbols {
            if sym.linkage_id.as_deref() == Some(syn.linkage_id.as_str())
                && sym
                    .class_name
                    .as_deref()
                    .is_none_or(|c| c.trim().is_empty())
            {
                sym.class_name = Some(syn.class_name.clone());
            }
        }
        let short = short_type_name(&syn.class_name);
        if !existing_classes.contains(&syn.class_name) && !existing_classes.contains(short) {
            let (base_import, base_short) = if syn.symbol_kind == SymbolKind::Button {
                ("flash.display.SimpleButton", "SimpleButton")
            } else {
                ("flash.display.MovieClip", "MovieClip")
            };
            let pkg_part = syn
                .class_name
                .rsplit_once('.')
                .map(|(p, _)| format!(" {p}"))
                .unwrap_or_default();
            let stub_src = format!(
                "package{pkg_part} {{\n    import {base_import};\n\n    public dynamic class {short} extends {base_short} {{\n        public function {short}() {{\n            super();\n        }}\n    }}\n}}\n"
            );
            let stub_path = format!("{}.as", syn.class_name.replace('.', "/"));
            out.sources.push(SourceUnit {
                id: new_id("source"),
                path: stub_path,
                language: ScriptLanguage::ActionScript3,
                source: stub_src,
            });
        }
    }

    Ok(())
}

// =========================================================================
// Target 2: ActionScript 2.0 (`AS3 -> AS2` and `AS1 -> AS2`)
// =========================================================================

fn convert_to_as2(
    out: &mut Project,
    includes: &BTreeMap<String, ResourceUnit>,
    report: &mut ConversionReport,
) -> Result<(), String> {
    let project_is_as1 = out.script_language == Some(ScriptLanguage::ActionScript1);
    // Ensure linked AS3 symbols without `linkage_id` get a collision-safe `linkage_id` before building stage index
    let mut used_linkages: BTreeSet<String> = out
        .symbols
        .iter()
        .filter_map(|s| s.linkage_id.as_ref().map(|l| l.trim().to_owned()))
        .filter(|l| !l.is_empty())
        .collect();
    for sym in &mut out.symbols {
        if sym.id != out.root
            && let Some(cls) = &sym.class_name
            && !cls.trim().is_empty()
            && sym
                .linkage_id
                .as_deref()
                .is_none_or(|l| l.trim().is_empty())
        {
            let short = short_type_name(cls).to_owned();
            let chosen = if used_linkages.insert(short.clone()) {
                short
            } else {
                let qual_link = cls.trim().replace('.', "_");
                used_linkages.insert(qual_link.clone());
                qual_link
            };
            sym.linkage_id = Some(chosen);
        }
    }
    let stage = ProjectStageIndex::build(out);
    let old_doc_class = out.document_class.clone();
    for sym in &mut out.symbols {
        if sym.id == out.root {
            sym.class_name = None;
        }
    }

    // 1. Convert `SourceUnit` classes (`package a.b { public class Foo }` -> `class a.b.Foo`)
    let mut converted_sources = Vec::new();
    for unit in &out.sources {
        if unit.language == ScriptLanguage::ActionScript2 && !unit.source.contains("#include") {
            converted_sources.push(unit.clone());
            continue;
        }
        match parse_class_unit(unit, includes) {
            Ok(parsed_cls) => {
                let emitted = emit_as2_class(&parsed_cls, &unit.path, &stage);
                report.issues.extend(emitted.issues);
                let new_path = emitted.normalized_path.unwrap_or_else(|| unit.path.clone());
                converted_sources.push(SourceUnit {
                    id: unit.id.clone(),
                    path: new_path,
                    language: ScriptLanguage::ActionScript2,
                    source: emitted.source,
                });
                report.converted_source_units += 1;
            }
            Err(err) => {
                if unit.source.contains("class ") || unit.source.contains("interface ") {
                    return Err(format!("{}: {err}", unit.path));
                }
                // `#include` snippet or AS1 procedural source unit
                let script = Script {
                    language: unit.language,
                    source: unit.source.clone(),
                };
                let mut parsed = parse_timeline_script(&script, &unit.path, includes)
                    .map_err(|e| format!("{}: {e}", unit.path))?;
                canonicalize_as1_script(
                    &mut parsed,
                    &mut [],
                    None,
                    project_is_as1 || unit.language == ScriptLanguage::ActionScript1,
                );
                let emitted = emit_as2_timeline_script(&parsed, None, &unit.path, &stage);
                report.issues.extend(emitted.issues);
                converted_sources.push(SourceUnit {
                    id: unit.id.clone(),
                    path: unit.path.clone(),
                    language: ScriptLanguage::ActionScript2,
                    source: emitted.source,
                });
                report.converted_source_units += 1;
            }
        }
    }
    out.sources = converted_sources;

    // 2. Convert timeline `FrameScript`s and `ObjectScript`s
    let root_id = out.root.clone();
    for sym in &mut out.symbols {
        let sym_id = sym.id.clone();
        let sym_name = sym.name.clone();

        for fs in &mut sym.timeline.scripts {
            if fs.script.source.trim().is_empty() {
                fs.script.language = ScriptLanguage::ActionScript2;
                continue;
            }
            let loc = format!("{sym_name}[frame {}]", fs.frame + 1);
            let is_as1 = project_is_as1 || fs.script.language == ScriptLanguage::ActionScript1;
            let mut parsed = parse_timeline_script(&fs.script, "", includes)
                .map_err(|e| format!("{loc}: {e}"))?;
            canonicalize_as1_script(
                &mut parsed,
                &mut [],
                stage.symbol_children.get(&sym_id),
                is_as1,
            );
            let emitted = emit_as2_timeline_script(&parsed, Some(&sym_id), &loc, &stage);
            report.issues.extend(emitted.issues);
            fs.script.source = emitted.source;
            fs.script.language = ScriptLanguage::ActionScript2;
            report.converted_frame_scripts += 1;
        }

        for layer in &mut sym.timeline.layers {
            for kf in &mut layer.keyframes {
                for el in &mut kf.elements {
                    for os in &mut el.scripts {
                        if os.script.source.trim().is_empty() {
                            os.script.language = ScriptLanguage::ActionScript2;
                            continue;
                        }
                        let loc = format!("{sym_name}::{}::{:?}", el.name, os.event);
                        let is_as1 =
                            project_is_as1 || os.script.language == ScriptLanguage::ActionScript1;
                        let mut parsed = parse_timeline_script(&os.script, "", includes)
                            .map_err(|e| format!("{loc}: {e}"))?;
                        canonicalize_as1_script(
                            &mut parsed,
                            &mut [],
                            stage.symbol_children.get(&sym_id),
                            is_as1,
                        );
                        let emitted =
                            emit_as2_timeline_script(&parsed, Some(&sym_id), &loc, &stage);
                        report.issues.extend(emitted.issues);
                        os.script.source = emitted.source;
                        os.script.language = ScriptLanguage::ActionScript2;
                        report.converted_object_scripts += 1;
                    }
                }
            }
        }
    }

    // 3. Keep `out.document_class = Some(doc_cls)` with `root_sym.class_name = None` so runtime
    //    `Player::display_nodes` attaches the AS2 document class onto `_root` and round-trips cleanly.
    //    Only prepend `var _documentApp:Object = this;` on Frame 0 if converted root scripts reference `_documentApp`.
    if let Some(doc_cls) = old_doc_class
        && !doc_cls.trim().is_empty()
        && let Some(root_sym) = out.symbols.iter_mut().find(|s| s.id == root_id)
    {
        root_sym.class_name = None;
        let references_doc_app = root_sym
            .timeline
            .scripts
            .iter()
            .any(|fs| fs.script.source.contains("_documentApp"))
            || root_sym
                .timeline
                .layers
                .iter()
                .flat_map(|l| &l.keyframes)
                .flat_map(|kf| &kf.elements)
                .flat_map(|el| &el.scripts)
                .any(|os| os.script.source.contains("_documentApp"));
        if references_doc_app {
            let bootstrap = "var _documentApp:Object = this;\n".to_owned();
            if let Some(f0) = root_sym
                .timeline
                .scripts
                .iter_mut()
                .find(|fs| fs.frame == 0)
            {
                f0.script.source = format!("{bootstrap}\n{}", f0.script.source);
            } else {
                let layer = root_sym
                    .timeline
                    .layers
                    .iter()
                    .rev()
                    .find(|l| l.properties.role != neoflash_core::LayerRole::Folder)
                    .map(|l| l.id.clone());
                root_sym.timeline.scripts.insert(
                    0,
                    FrameScript {
                        layer,
                        frame: 0,
                        script: Script {
                            language: ScriptLanguage::ActionScript2,
                            source: bootstrap,
                        },
                    },
                );
                report.converted_frame_scripts += 1;
            }
        }
        out.document_class = Some(doc_cls);
    }

    Ok(())
}

// =========================================================================
// Target 3: JavaScript ES6+ (`AS1/AS2 -> JS` and `AS3 -> JS`)
// =========================================================================

fn convert_to_js(
    out: &mut Project,
    includes: &BTreeMap<String, ResourceUnit>,
    report: &mut ConversionReport,
) -> Result<(), String> {
    let project_is_as1 = out.script_language == Some(ScriptLanguage::ActionScript1);
    let snapshot = out.clone();
    let mut lifted_per_symbol: Vec<BTreeMap<u32, Vec<LiftedObjectHandler>>> = Vec::new();
    for sym_idx in 0..out.symbols.len() {
        let lifted = lift_symbol_object_scripts(&snapshot, sym_idx, out, includes, report)?;
        lifted_per_symbol.push(lifted);
    }

    // Ensure linked AS3 symbols without `linkage_id` get a collision-safe `linkage_id` before building stage index
    let mut used_linkages: BTreeSet<String> = out
        .symbols
        .iter()
        .filter_map(|s| s.linkage_id.as_ref().map(|l| l.trim().to_owned()))
        .filter(|l| !l.is_empty())
        .collect();
    for sym in &mut out.symbols {
        if sym.id != out.root
            && let Some(cls) = &sym.class_name
            && !cls.trim().is_empty()
            && sym
                .linkage_id
                .as_deref()
                .is_none_or(|l| l.trim().is_empty())
        {
            let short = short_type_name(cls).to_owned();
            let chosen = if used_linkages.insert(short.clone()) {
                short
            } else {
                let qual_link = cls.trim().replace('.', "_");
                used_linkages.insert(qual_link.clone());
                qual_link
            };
            sym.linkage_id = Some(chosen);
        }
    }

    let stage = ProjectStageIndex::build(out);
    let mut registry = JsModuleRegistry::default();

    for sym in &out.symbols {
        if sym.id != out.root
            && let Some(cls) = &sym.class_name
            && !cls.trim().is_empty()
            && let Some(link) = &sym.linkage_id
            && !link.trim().is_empty()
        {
            let qname = stage
                .resolve_type_qname(cls, "", &[])
                .unwrap_or_else(|| cls.trim().to_owned());
            registry.qualified_to_linkage.insert(qname, link.clone());
        }
    }

    let old_doc_class = out.document_class.take();
    for sym in &mut out.symbols {
        sym.class_name = None;
    }

    // Pre-parse class units to build `JsModuleRegistry` keyed by full qualified package+class name (`RT-57`).
    let mut parsed_classes: Vec<(usize, ParsedClass)> = Vec::new();
    let mut claimed_mod_paths: BTreeSet<String> = BTreeSet::new();
    for (idx, unit) in out.sources.iter().enumerate() {
        if !unit.language.is_actionscript() {
            continue;
        }
        match parse_class_unit(unit, includes) {
            Ok(cls) => {
                parsed_classes.push((idx, cls));
            }
            Err(err) => {
                if unit.source.contains("class ") || unit.source.contains("interface ") {
                    return Err(format!("{}: {err}", unit.path));
                }
            }
        }
    }

    let mut short_counts: BTreeMap<String, usize> = BTreeMap::new();
    for (_, cls) in &parsed_classes {
        *short_counts.entry(cls.short_name.clone()).or_insert(0) += 1;
    }

    for (idx, cls) in &parsed_classes {
        let unit = &out.sources[*idx];
        let has_short_collision = short_counts.get(&cls.short_name).copied().unwrap_or(0) > 1;
        let candidate = to_js_module_path(&unit.path, &cls.qualified_name);
        let mod_path =
            if (has_short_collision && !cls.package.is_empty() && !candidate.contains('/'))
                || !claimed_mod_paths.insert(candidate.clone())
            {
                let qual_path = format!("{}.js", cls.qualified_name.replace('.', "/"));
                claimed_mod_paths.insert(qual_path.clone());
                qual_path
            } else {
                candidate
            };
        registry.register(&cls.qualified_name, &cls.short_name, mod_path);
    }

    // Also pre-register linkage class paths so `attachMovie` can import them cleanly
    for info in stage.linkages.values() {
        let qname = stage
            .resolve_type_qname(&info.class_name, "", &[])
            .unwrap_or_else(|| info.class_name.clone());
        if !registry.qualified_to_path.contains_key(&qname) {
            let short = short_type_name(&qname).to_owned();
            let mod_path = format!("{}.js", qname.replace('.', "/"));
            registry.register(&qname, &short, mod_path);
        }
    }

    let mut all_synthesized: BTreeMap<String, SynthesizedLinkage> = BTreeMap::new();
    let mut new_sources = Vec::new();

    for (idx, parsed_cls) in &parsed_classes {
        let unit = &out.sources[*idx];
        let assigned_mod_path = registry
            .qualified_to_path
            .get(&parsed_cls.qualified_name)
            .cloned()
            .unwrap_or_else(|| to_js_module_path(&unit.path, &parsed_cls.qualified_name));
        let emitted = emit_js_class(
            parsed_cls,
            &assigned_mod_path,
            &unit.path,
            &stage,
            &registry,
        );
        report.issues.extend(emitted.issues);
        for syn in emitted.synthesized_linkages {
            all_synthesized.insert(syn.linkage_id.clone(), syn);
        }
        new_sources.push(SourceUnit {
            id: unit.id.clone(),
            path: emitted.module_path.unwrap_or(assigned_mod_path),
            language: ScriptLanguage::JavaScript,
            source: emitted.source,
        });
        report.converted_source_units += 1;
    }

    let class_indices: BTreeSet<usize> = parsed_classes.iter().map(|(i, _)| *i).collect();
    for (idx, unit) in out.sources.iter().enumerate() {
        if !class_indices.contains(&idx) {
            if unit.language.is_actionscript() {
                retain_action_source(unit, report);
            }
            new_sources.push(unit.clone());
        }
    }
    out.sources = new_sources;

    // Convert each Symbol's timeline `FrameScript`s (and merge lifted `ObjectScript`s)
    for (sym_idx, mut lifted_map) in lifted_per_symbol.into_iter().enumerate() {
        let sym_id = out.symbols[sym_idx].id.clone();
        let sym_name = out.symbols[sym_idx].name.clone();

        ensure_handler_frames(&mut out.symbols[sym_idx].timeline, &lifted_map);

        for fs in &mut out.symbols[sym_idx].timeline.scripts {
            let mut frame_lifted = lifted_map.remove(&fs.frame).unwrap_or_default();
            // Native web frame code is already normalized. Only translate the object
            // handlers being added to this frame; retain its original JavaScript.
            let web_frame = fs.script.language == ScriptLanguage::JavaScript;
            if web_frame && frame_lifted.is_empty() {
                continue;
            }
            if fs.script.source.trim().is_empty() && frame_lifted.is_empty() {
                fs.script.language = ScriptLanguage::JavaScript;
                continue;
            }
            let loc = format!("{sym_name}[frame {}]", fs.frame + 1);
            let is_as1 = !web_frame
                && (project_is_as1 || fs.script.language == ScriptLanguage::ActionScript1);
            let mut parsed = if web_frame || fs.script.source.trim().is_empty() {
                hir::ParsedScript {
                    expanded_source: String::new(),
                    language: if is_as1 {
                        ScriptLanguage::ActionScript1
                    } else {
                        ScriptLanguage::ActionScript2
                    },
                    imports: Vec::new(),
                    statements: Vec::new(),
                }
            } else {
                parse_timeline_script(&fs.script, "", includes)
                    .map_err(|e| format!("{loc}: {e}"))?
            };
            let (kept_stmts, inline_legacy) =
                extract_frame_legacy_events(&parsed.statements, is_as1);
            parsed.statements = kept_stmts;
            frame_lifted.extend(inline_legacy);
            canonicalize_as1_script(
                &mut parsed,
                &mut frame_lifted,
                stage.symbol_children.get(&sym_id),
                is_as1,
            );

            // Register any dynamic `attachMovie` synthesized classes into `registry` on demand
            let emitted =
                emit_js_timeline_script(&parsed, &frame_lifted, &sym_id, &loc, &stage, &registry);
            report.issues.extend(emitted.issues);
            for syn in emitted.synthesized_linkages {
                all_synthesized.insert(syn.linkage_id.clone(), syn);
            }
            if web_frame {
                fs.script.source.push('\n');
                fs.script.source.push_str(&emitted.source);
            } else {
                fs.script.source = emitted.source;
            }
            fs.script.language = ScriptLanguage::JavaScript;
            report.converted_frame_scripts += 1;
        }
    }

    // Synthesize exported JS linkage stub modules for any `attachMovie` symbols without a class module!
    let existing_js_qnames: BTreeSet<String> = parsed_classes
        .into_iter()
        .map(|(_, c)| c.qualified_name)
        .collect();

    for syn in all_synthesized.values() {
        let qname = stage
            .resolve_type_qname(&syn.class_name, "", &[])
            .unwrap_or_else(|| syn.class_name.clone());
        let short = short_type_name(&qname).to_owned();
        if !existing_js_qnames.contains(&qname) {
            let mod_path = registry
                .qualified_to_path
                .get(&qname)
                .cloned()
                .unwrap_or_else(|| format!("{}.js", qname.replace('.', "/")));
            let base_shim = display_base_shim_block("MovieClip", Some(&syn.linkage_id));
            let stub_src = format!(
                "{base_shim}\n\nexport class {short} extends MovieClip {{\n    constructor() {{\n        super();\n    }}\n}}\n"
            );
            out.sources.push(SourceUnit {
                id: new_id("source"),
                path: mod_path,
                language: ScriptLanguage::JavaScript,
                source: stub_src,
            });
        }
    }

    // Bootstrap `document_class` on root Frame 0 when converting AS3 -> JS so `new Main()` binds directly to root `this`!
    let root_id = out.root.clone();
    if let Some(doc_cls) = old_doc_class
        && !doc_cls.trim().is_empty()
        && let Some(root_sym) = out.symbols.iter_mut().find(|s| s.id == root_id)
    {
        let resolved_doc_qname = stage
            .resolve_type_qname(&doc_cls, "", &[])
            .unwrap_or_else(|| doc_cls.trim().to_owned());
        let short = short_type_name(&resolved_doc_qname);
        let target_mod_path = registry
            .qualified_to_path
            .get(&resolved_doc_qname)
            .cloned()
            .unwrap_or_else(|| format!("{}.js", resolved_doc_qname.replace('.', "/")));
        let spec = relative_module_specifier("", &target_mod_path);
        if let Some(f0) = root_sym
            .timeline
            .scripts
            .iter_mut()
            .find(|fs| fs.frame == 0)
        {
            let existing = f0.script.source.trim();
            if existing.is_empty() {
                let import_line = format!("import {{ {short} }} from \"{spec}\";");
                let bootstrap_body = format!(
                    "globalThis.__nfTrace = typeof trace === \"function\" ? trace : null;\nglobalThis.__nfPendingDisplayTarget = this;\nconst _documentApp = new {short}();"
                );
                f0.script.source = format!("{import_line}\n\n{bootstrap_body}\n");
            } else {
                let mut existing_imports = Vec::new();
                let mut rest_lines = Vec::new();
                for line in existing.lines() {
                    let trimmed = line.trim();
                    if rest_lines.is_empty() && trimmed.starts_with("import ") {
                        existing_imports.push(line.to_owned());
                    } else if trimmed == "let _documentApp = this;"
                        || trimmed == "var _documentApp = this;"
                    {
                        // Replaced by `const _documentApp = new ...();` below.
                    } else {
                        rest_lines.push(line.to_owned());
                    }
                }
                let exact_import = format!("import {{ {short} }} from \"{spec}\";");
                let conflicting_short = existing_imports.iter().any(|l| {
                    l != &exact_import
                        && (l.contains(&format!("{{ {short} }}"))
                            || l.contains(&format!("as {short} }}")))
                });
                let (import_line, local_ctor) = if conflicting_short {
                    let alias = format!("_Doc{short}");
                    (
                        format!("import {{ {short} as {alias} }} from \"{spec}\";"),
                        alias,
                    )
                } else {
                    (exact_import, short.to_owned())
                };
                if !existing_imports.iter().any(|l| l == &import_line) {
                    existing_imports.insert(0, import_line);
                }
                let bootstrap_body = format!(
                    "globalThis.__nfTrace = typeof trace === \"function\" ? trace : null;\nglobalThis.__nfPendingDisplayTarget = this;\nconst _documentApp = new {local_ctor}();"
                );
                let rest = rest_lines.join("\n");
                let rest_trimmed = rest.trim_start();
                if rest_trimmed.is_empty() {
                    f0.script.source =
                        format!("{}\n\n{bootstrap_body}\n", existing_imports.join("\n"));
                } else {
                    f0.script.source = format!(
                        "{}\n\n{bootstrap_body}\n{rest_trimmed}\n",
                        existing_imports.join("\n")
                    );
                }
            }
            f0.script.language = ScriptLanguage::JavaScript;
        } else {
            let import_line = format!("import {{ {short} }} from \"{spec}\";");
            let bootstrap_body = format!(
                "globalThis.__nfTrace = typeof trace === \"function\" ? trace : null;\nglobalThis.__nfPendingDisplayTarget = this;\nconst _documentApp = new {short}();"
            );
            let layer = root_sym
                .timeline
                .layers
                .iter()
                .rev()
                .find(|l| l.properties.role != neoflash_core::LayerRole::Folder)
                .map(|l| l.id.clone());
            root_sym.timeline.scripts.insert(
                0,
                FrameScript {
                    layer,
                    frame: 0,
                    script: Script {
                        language: ScriptLanguage::JavaScript,
                        source: format!("{import_line}\n\n{bootstrap_body}\n"),
                    },
                },
            );
            report.converted_frame_scripts += 1;
        }
    }

    Ok(())
}
