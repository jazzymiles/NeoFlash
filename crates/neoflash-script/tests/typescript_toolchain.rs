mod support;

use neoflash_core::{Project, Script, ScriptLanguage, SourceUnit};
use neoflash_script::{
    DebuggerSession, SourceMap, apply_quick_fix, check_project_warnings, check_warnings, compile,
    compile_debug, compile_project, compile_with_program, compile_with_source_map, decode_vlq,
    encode_vlq, levenshtein_distance, suggest_identifier,
};
use support::run_node_from_stdin;

fn script(language: ScriptLanguage, source: &str) -> Script {
    Script {
        language,
        source: source.to_string(),
    }
}

fn source_unit(path: &str, language: ScriptLanguage, source: &str) -> SourceUnit {
    SourceUnit {
        id: path.to_string(),
        path: path.to_string(),
        language,
        source: source.to_string(),
    }
}

fn eval_js(code: &str) -> String {
    let output = run_node_from_stdin(code, &[])
        .expect("node binary must be available to execute compiled JS");
    assert!(
        output.status.success(),
        "node execution failed:\nstdout: {}\nstderr: {}\ncode:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        code
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn typescript_static_type_checker_accepts_valid_annotations_and_strips_types() {
    let valid_ts = r#"
interface Point {
    x: number;
    y: number;
    label?: string;
    readonly id: number;
}
type Metric = number | string;
class Entity {
    name: string;
    constructor(name: string) {
        this.name = name;
    }
}
class Player extends Entity {
    score: number = 0;
    addScore(delta: number, bonus: number = 1): number {
        this.score = this.score + delta + bonus;
        return this.score;
    }
}
function formatPoint(pt: Point, tag: Metric): string {
    return pt.x + "," + pt.y + ":" + tag;
}
const origin: Point = { x: 10, y: 20, id: 1 };
const coords: number[] = [1, 2, 3];
const tuple: [number, string] = [42, "ok"];
const hero: Player = new Player("Neo");
const total: number = hero.addScore(coords[0]);
const summary: string = formatPoint(origin, tuple[1]);
this.result = summary + "=" + total;
"#;
    let compiled = compile(&script(ScriptLanguage::TypeScript, valid_ts))
        .expect("valid TypeScript program should pass static type checking and compile");
    assert!(!compiled.contains("interface Point"));
    assert!(!compiled.contains("type Metric"));

    let out = eval_js(&format!(
        "const ctx = {{}}; (function() {{ {compiled} }}).call(ctx); console.log(ctx.result);"
    ));
    assert_eq!(out, "10,20:ok=2");
}

#[test]
fn typescript_static_type_checker_reports_located_diagnostics_for_type_violations() {
    // 1. Variable initialization mismatch
    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "const x: number = \"not a number\";",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 1);
    assert!(
        err[0]
            .message
            .contains("is not assignable to type 'number'"),
        "unexpected error: {:?}",
        err
    );

    // 2. Variable reassignment mismatch & const reassignment
    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "let flag: boolean = true;\nflag = 123;",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 2);
    assert!(
        err[0]
            .message
            .contains("is not assignable to type 'boolean'"),
        "unexpected error: {:?}",
        err
    );

    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "const fixed: number = 10;\nfixed = 20;",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 2);
    assert!(err[0].message.contains("Cannot assign to 'fixed'"));

    // 3. Function return type violation & missing return
    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "function compute(a: number): number {\n    return \"wrong\";\n}",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 2);
    assert!(
        err[0]
            .message
            .contains("is not assignable to return type 'number'"),
        "unexpected error: {:?}",
        err
    );

    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "function mustReturn(a: number): string {\n    const b: number = a + 1;\n}",
    ))
    .unwrap_err();
    assert!(
        err[0].message.contains("must return a value"),
        "unexpected error: {:?}",
        err
    );

    // 4. Function call argument count & parameter type mismatch
    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "function add(a: number, b: number): number { return a + b; }\nadd(1);",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 2);
    assert!(err[0].message.contains("Expected 2 argument(s), but got 1"));

    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "function greet(name: string): string { return name; }\ngreet(999);",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 2);
    assert!(
        err[0]
            .message
            .contains("not assignable to parameter of type 'string'")
    );

    // 5. Array element type mismatch, union mismatch, interface property mismatch & readonly check
    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "const nums: number[] = [1, \"bad\", 3];",
    ))
    .unwrap_err();
    assert!(err[0].message.contains("array element type 'number'"));

    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "let id: number | string = true;",
    ))
    .unwrap_err();
    assert!(err[0].message.contains("number | string"));

    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "interface Box { width: number; readonly tag: string; }\nconst b: Box = { width: 10 };",
    ))
    .unwrap_err();
    assert!(err[0].message.contains("Property 'tag' is missing"));

    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "interface Box { width: number; readonly tag: string; }\nconst b: Box = { width: 10, tag: \"a\" };\nb.tag = \"b\";",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 3);
    assert!(err[0].message.contains("read-only property"));

    // 6. Arithmetic operator type error & misspelled identifier suggestion
    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "const bad: number = \"hello\" - 3;",
    ))
    .unwrap_err();
    assert!(
        err[0]
            .message
            .contains("Operator '-' requires 'number' operands")
    );

    let err = compile(&script(
        ScriptLanguage::TypeScript,
        "const velocity: number = 5;\nthis.x = velocty;",
    ))
    .unwrap_err();
    assert_eq!(err[0].line, 2);
    assert!(
        err[0].message.contains("Did you mean 'velocity'?"),
        "expected suggestion in {:?}",
        err
    );
}

#[test]
fn js_and_ts_modules_bundle_in_topological_order_and_execute_with_handlers() {
    let mut project = Project::blank();
    project.sources = vec![
        source_unit(
            "src/index.ts",
            ScriptLanguage::TypeScript,
            r#"
import { scaleVec, type Vec2 } from "./math/vec";
import Greeter, * as greetNs from "./utils/greeter.js";

export class StageController {
    label: string;
    constructor(prefix: string) {
        const g = new Greeter(prefix);
        this.label = g.greet(greetNs.DEFAULT_TARGET);
    }
    compute(x: number, y: number, factor: number): string {
        const v: Vec2 = scaleVec({ x, y }, factor);
        return this.label + ":" + v.x + "," + v.y;
    }
}
"#,
        ),
        source_unit(
            "src/math/vec.ts",
            ScriptLanguage::TypeScript,
            r#"
export interface Vec2 {
    x: number;
    y: number;
}
export function scaleVec(v: Vec2, k: number): Vec2 {
    return { x: v.x * k, y: v.y * k };
}
"#,
        ),
        source_unit(
            "src/utils/greeter.js",
            ScriptLanguage::JavaScript,
            r#"
export const DEFAULT_TARGET = "NeoFlash";
export default class Greeter {
    constructor(prefix) {
        this.prefix = prefix;
    }
    greet(target) {
        return this.prefix + " " + target;
    }
}
"#,
        ),
    ];

    let program = compile_project(&project).expect("multi-module JS/TS project should compile");
    // Dependencies (`src/math/vec.ts` and `src/utils/greeter.js`) must precede `src/index.ts`
    let idx_vec = program
        .module_names
        .iter()
        .position(|m| m == "src/math/vec.ts")
        .unwrap();
    let idx_greet = program
        .module_names
        .iter()
        .position(|m| m == "src/utils/greeter.js")
        .unwrap();
    let idx_main = program
        .module_names
        .iter()
        .position(|m| m == "src/index.ts")
        .unwrap();
    assert!(idx_vec < idx_main && idx_greet < idx_main);
    assert!(program.class_names.contains(&"StageController".to_string()));

    // Compile a TypeScript frame handler that imports from the project modules
    let handler = script(
        ScriptLanguage::TypeScript,
        r#"
import { StageController } from "./src/index";
const ctrl: StageController = new StageController("Hello");
this.output = ctrl.compute(3, 4, 5);
"#,
    );
    let handler_js =
        compile_with_program(&handler, &program).expect("TS handler with imports should compile");

    // Execute the bundled module code + handler in Node
    let full_js = format!(
        r#"
const __nfBuiltins = {{ __nfTrace: (...a) => console.log(...a) }};
const __nfProgram = (function() {{
{}
}})();
const clip = {{}};
(function(__nfProgram) {{
{}
}}).call(clip, __nfProgram);
console.log(clip.output);
"#,
        program.code, handler_js
    );
    let stdout = eval_js(&full_js);
    assert_eq!(stdout, "Hello NeoFlash:15,20");

    // Cross-module type error in handler is caught statically!
    let bad_handler = script(
        ScriptLanguage::TypeScript,
        r#"
import { scaleVec } from "./src/math/vec";
scaleVec({ x: 1, y: 2 }, "not-a-number");
"#,
    );
    let err = compile_with_program(&bad_handler, &program).unwrap_err();
    assert!(
        err[0]
            .message
            .contains("not assignable to parameter of type 'number'"),
        "expected cross-module type error, got: {:?}",
        err
    );
}

#[test]
fn modules_report_missing_imports_missing_exports_and_circular_dependencies() {
    // 1. Missing module diagnostic
    let mut missing_proj = Project::blank();
    missing_proj.sources = vec![source_unit(
        "main.ts",
        ScriptLanguage::TypeScript,
        "import { foo } from \"./nonexistent\";\n",
    )];
    let errs = compile_project(&missing_proj).unwrap_err();
    assert_eq!(errs[0].line, 1);
    assert!(
        errs[0]
            .message
            .contains("Cannot find module './nonexistent'")
    );

    // 2. Circular dependency diagnostic (`a.ts -> b.ts -> a.ts`)
    let mut cycle_proj = Project::blank();
    cycle_proj.sources = vec![
        source_unit(
            "a.ts",
            ScriptLanguage::TypeScript,
            "import { bVal } from \"./b\";\nexport const aVal: number = bVal + 1;\n",
        ),
        source_unit(
            "b.ts",
            ScriptLanguage::TypeScript,
            "import { aVal } from \"./a\";\nexport const bVal: number = aVal + 1;\n",
        ),
    ];
    let errs = compile_project(&cycle_proj).unwrap_err();
    assert!(
        errs.iter().any(
            |e| e.message.contains("Circular module dependency detected")
                && e.message.contains("a.ts -> b.ts -> a.ts")
        ),
        "expected circular dependency diagnostic, got: {:?}",
        errs
    );

    // 3. Missing named export with Levenshtein suggestion
    let mut bad_export_proj = Project::blank();
    bad_export_proj.sources = vec![
        source_unit(
            "math.ts",
            ScriptLanguage::TypeScript,
            "export function calculateDistance(x: number, y: number): number { return x + y; }\n",
        ),
        source_unit(
            "app.ts",
            ScriptLanguage::TypeScript,
            "import { calculateDistnce } from \"./math\";\n",
        ),
    ];
    let errs = compile_project(&bad_export_proj).unwrap_err();
    assert!(
        errs[0]
            .message
            .contains("has no exported member 'calculateDistnce'")
            && errs[0]
                .message
                .contains("Did you mean 'calculateDistance'?"),
        "unexpected error: {:?}",
        errs
    );
}

#[test]
fn jsx_and_tsx_compile_dom_elements_and_stage_display_nodes() {
    let tsx_source = r#"
function Badge(props: { label: string }): any {
    return <span className="badge">{props.label}</span>;
}
const card = <div className="card" id="main-card">Hello <Badge label="TSX" /></div>;
const clip = <MovieClip x={10} y={25} name="heroClip"><Sprite x={5} y={8} /></MovieClip>;
this.cardHtml = card.outerHTML;
this.cardClass = card.className;
this.clipSummary = `${clip.type}:${clip.name}@${clip.x},${clip.y}->${clip.children[0].type}@${clip.children[0].x},${clip.children[0].y}`;
"#;
    let compiled = compile(&script(ScriptLanguage::TypeScript, tsx_source))
        .expect("TSX handler with DOM and stage elements should compile");
    assert!(compiled.contains("__nfJsx"));

    let out = eval_js(&format!(
        "const ctx = {{}}; (function() {{ {compiled} }}).call(ctx); console.log(JSON.stringify(ctx));"
    ));
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(parsed["cardClass"], "card");
    assert_eq!(
        parsed["cardHtml"],
        "<div class=\"card\" id=\"main-card\">Hello <span class=\"badge\">TSX</span></div>"
    );
    assert_eq!(
        parsed["clipSummary"],
        "MovieClip:heroClip@10,25->Sprite@5,8"
    );
}

#[test]
fn compiler_warnings_and_quick_fixes_cover_unused_missing_type_deprecated_unreachable_and_typos() {
    // 1. TypeScript: unused variable, missing type annotation, unreachable code, misspelled identifier
    let ts_src = r#"let unusedCounter: number = 0;
let inferredTitle = "Welcome";
function run(): number {
    trce("starting");
    return 42;
    const dead = 99;
}
run();
"#;
    let warnings = check_warnings(&script(ScriptLanguage::TypeScript, ts_src));
    let codes: Vec<&str> = warnings.iter().map(|w| w.code.as_str()).collect();
    assert!(codes.contains(&"unused-variable"), "warnings: {warnings:?}");
    assert!(
        codes.contains(&"missing-type-annotation"),
        "warnings: {warnings:?}"
    );
    assert!(
        codes.contains(&"unreachable-code"),
        "warnings: {warnings:?}"
    );
    assert!(
        codes.contains(&"misspelled-identifier"),
        "warnings: {warnings:?}"
    );

    // Apply quick fix for missing type annotation
    let missing_ty_w = warnings
        .iter()
        .find(|w| w.code == "missing-type-annotation")
        .unwrap();
    let fixed_ty = apply_quick_fix(ts_src, &missing_ty_w.quick_fixes[0]);
    assert!(fixed_ty.contains("let inferredTitle: string = \"Welcome\";"));

    // Apply quick fix for misspelled `trce` -> `trace`
    let typo_w = warnings
        .iter()
        .find(|w| w.code == "misspelled-identifier")
        .unwrap();
    let fixed_typo = apply_quick_fix(ts_src, &typo_w.quick_fixes[0]);
    assert!(fixed_typo.contains("trace(\"starting\");"));

    // Unreachable declarations may be hoisted: no destructive automatic fix.
    let unreach_w = warnings
        .iter()
        .find(|w| w.code == "unreachable-code")
        .unwrap();
    assert!(unreach_w.quick_fixes.is_empty());

    // 2. ActionScript 2.0: deprecated constructs (`tellTarget`, `eq`, `and`), unused var, missing type
    let as2_src = r#"var unusedTemp = 10;
tellTarget("hero") {
    if (name eq "neo" and ready) {
        play();
    }
}
"#;
    let as2_warnings = check_warnings(&script(ScriptLanguage::ActionScript2, as2_src));
    let as2_codes: Vec<&str> = as2_warnings.iter().map(|w| w.code.as_str()).collect();
    assert!(as2_codes.contains(&"unused-variable"));
    assert!(as2_codes.contains(&"missing-type-annotation"));
    assert!(as2_codes.contains(&"deprecated-construct"));

    let tell_target_w = as2_warnings
        .iter()
        .find(|w| w.message.contains("'tellTarget'"))
        .unwrap();
    assert!(
        tell_target_w.quick_fixes.is_empty(),
        "with does not resolve timeline target paths"
    );
    let and_warning = as2_warnings
        .iter()
        .find(|w| w.message.contains("operator 'and'"))
        .unwrap();
    let modernized = apply_quick_fix(as2_src, &and_warning.quick_fixes[0]);
    assert!(modernized.contains("name eq \"neo\" && ready"));

    // Project-wide warnings check
    let mut proj = Project::blank();
    proj.sources.push(source_unit(
        "legacy.as",
        ScriptLanguage::ActionScript2,
        as2_src,
    ));
    assert!(!check_project_warnings(&proj).is_empty());

    // Levenshtein distance sanity check
    assert_eq!(levenshtein_distance("gotoAndPlay", "gotoAndPly"), 1);
    assert_eq!(
        suggest_identifier("gotoAndPly", ["gotoAndPlay", "gotoAndStop", "play"]),
        Some(("gotoAndPlay", 1))
    );
}

#[test]
fn source_map_v3_vlq_stack_mapping_and_step_debugger_inspect_locals_and_breakpoints() {
    // 1. VLQ round-trip across negative, zero, positive, and multi-byte values
    for val in [-1024i64, -31, -15, -1, 0, 1, 15, 31, 128, 4096] {
        let mut buf = String::new();
        encode_vlq(val, &mut buf);
        let (decoded, used) = decode_vlq(&buf).expect("VLQ should decode");
        assert_eq!(decoded, val);
        assert_eq!(used, buf.len());
    }

    // 2. Source Map v3 generation and inline base64 comment extraction
    let ts_source =
        "const base: number = 10;\nconst doubled: number = base * 2;\nthis.total = doubled + 5;";
    let compiled_map =
        compile_with_source_map(&script(ScriptLanguage::TypeScript, ts_source), "frame1.ts")
            .expect("compile_with_source_map should succeed");
    assert_eq!(compiled_map.source_map.version, 3);
    assert_eq!(compiled_map.source_map.sources, vec!["frame1.ts"]);
    assert_eq!(compiled_map.source_map.sources_content, vec![ts_source]);
    assert!(!compiled_map.source_map.mappings.is_empty());
    assert!(
        compiled_map
            .code
            .contains("//# sourceMappingURL=data:application/json;base64,")
    );

    let extracted =
        SourceMap::from_inline_comment(&compiled_map.code).expect("inline source map should parse");
    assert_eq!(extracted, compiled_map.source_map);

    // Lookup original position and map runtime stack trace back to `frame1.ts`
    let segments = extracted.decode_segments();
    assert!(!segments.is_empty());
    let last_seg = segments.last().unwrap();
    let orig = extracted
        .lookup_original_position(last_seg.generated_line + 1, last_seg.generated_column + 1)
        .expect("should resolve original position");
    assert_eq!(orig.source, "frame1.ts");
    assert_eq!(orig.line, 3);

    let fake_stack = format!(
        "Error: boom\n    at __neoflash_handler__ (frame1.ts.js:{}:{})",
        last_seg.generated_line + 1,
        last_seg.generated_column + 1
    );
    let mapped_frames = extracted.map_stack_trace(&fake_stack);
    assert_eq!(mapped_frames.len(), 1);
    assert_eq!(mapped_frames[0].source, "frame1.ts");
    assert_eq!(mapped_frames[0].line, 3);

    // 3. Step debugger & breakpoint inspection (`__nfDebug` / `__nfDebugStep` and `DebuggerSession`)
    let debug_compiled = compile_debug(&script(ScriptLanguage::TypeScript, ts_source), "frame1.ts")
        .expect("compile_debug should succeed");
    assert_eq!(debug_compiled.breakable_lines, vec![1, 2, 3]);
    assert!(
        debug_compiled.locals_by_line[&3].contains(&"base".to_string())
            && debug_compiled.locals_by_line[&3].contains(&"doubled".to_string())
    );

    // Rust-side DebuggerSession verification
    let mut session = DebuggerSession::new();
    session.register_source_map("frame1.ts", debug_compiled.source_map.clone());
    session.set_breakpoint("frame1.ts", 2);
    assert!(session.has_breakpoint("frame1.ts", 2));
    let mut locals = std::collections::BTreeMap::new();
    locals.insert("base".to_string(), serde_json::json!(10));
    assert!(!session.on_step("frame1.ts", 1, locals.clone()));
    locals.insert("doubled".to_string(), serde_json::json!(20));
    assert!(session.on_step("frame1.ts", 2, locals));
    assert_eq!(session.locals.get("doubled"), Some(&serde_json::json!(20)));

    // Runtime JS execution of instrumented debug code with breakpoint listener in Node
    let node_debug_out = eval_js(&format!(
        r#"
const ctx = {{}};
const pausedAt = [];
(function() {{
{}
}})();
globalThis.__nfDebug.setBreakpoint("frame1.ts", 3);
globalThis.__nfDebug.onPause((frame) => {{
    pausedAt.push({{ source: frame.source, line: frame.line, locals: frame.locals }});
}});
(function() {{
{}
}}).call(ctx);
console.log(JSON.stringify({{ total: ctx.total, pausedAt, lastLocals: globalThis.__nfDebug.getLocals() }}));
"#,
        neoflash_script::debug_runtime_js(),
        debug_compiled.code
    ));
    let debug_json: serde_json::Value = serde_json::from_str(&node_debug_out).unwrap();
    assert_eq!(debug_json["total"], 25);
    assert_eq!(debug_json["pausedAt"][0]["source"], "frame1.ts");
    assert_eq!(debug_json["pausedAt"][0]["line"], 3);
    assert_eq!(debug_json["lastLocals"]["base"], 10);
    assert_eq!(debug_json["lastLocals"]["doubled"], 20);
}

#[test]
fn structured_diagnostics_recover_independent_errors_and_apply_safe_source_fixes() {
    use neoflash_script::{DiagnosticSeverity, QuickFix, check_warnings_with_path};
    let broken = script(
        ScriptLanguage::ActionScript2,
        "var first = ;\nvar second = ;\ntrace(1);",
    );
    let errors = compile(&broken).unwrap_err();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert_eq!(errors.iter().map(|d| d.line).collect::<Vec<_>>(), [1, 2]);
    for error in &errors {
        assert_eq!(error.severity, DiagnosticSeverity::Error);
        assert_eq!(error.code.as_deref(), Some("syntax"));
        assert_eq!(&broken.source[error.span.0..error.span.1], ";");
        assert_eq!(error.end_column, error.column + 1);
    }

    let mut project = Project::blank();
    project.sources.push(source_unit(
        "unicode.ts",
        ScriptLanguage::TypeScript,
        "export const café: number = 'wrong';\nexport const next: number = false;",
    ));
    let errors = compile_project(&project).unwrap_err();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|d| d.path.as_deref() == Some("unicode.ts"))
    );
    assert!(
        errors
            .iter()
            .all(|d| d.end_line >= d.line && d.span.1 > d.span.0)
    );
    let encoded = serde_json::to_string(&errors[0]).unwrap();
    assert_eq!(
        serde_json::from_str::<neoflash_script::Diagnostic>(&encoded).unwrap(),
        errors[0]
    );

    let mut project = Project::blank();
    project.sources.push(source_unit(
        "Probe.as",
        ScriptLanguage::ActionScript3,
        "package { public class Probe { public var point:Point; } }",
    ));
    let errors = compile_project(&project).unwrap_err();
    assert_eq!(errors[0].code.as_deref(), Some("1046"));
    assert_eq!(
        &project.sources[0].source[errors[0].span.0..errors[0].span.1],
        "Point"
    );
    let fix = errors[0]
        .fixes
        .iter()
        .find(|f| f.title == "Import flash.geom.Point")
        .unwrap();
    project.sources[0].source = fix.try_apply(&project.sources[0].source).unwrap();
    compile_project(&project).unwrap();

    let unit = script(
        ScriptLanguage::ActionScript3,
        "import flash.geom.Point;\nfunction f():void { if (true) return; trace('live'); }\nfunction g():void { return; trace('dead'); }",
    );
    let warnings = check_warnings_with_path(&unit, Some("actions.as"));
    let unused_import = warnings.iter().find(|w| w.code == "unused-import").unwrap();
    let diagnostic = unused_import.to_diagnostic_with_source(&unit.source);
    assert_eq!(diagnostic.path.as_deref(), Some("actions.as"));
    assert_eq!(diagnostic.severity, DiagnosticSeverity::Warning);
    assert_eq!(
        diagnostic.end_column,
        "import flash.geom.Point;".chars().count() + 1
    );
    assert!(
        !unused_import.quick_fixes[0]
            .apply(&unit.source)
            .contains("import ")
    );
    // Frame handler parser does not accept imports; test completion on the remaining handler.
    let no_import = script(
        unit.language,
        &unused_import.quick_fixes[0].apply(&unit.source),
    );
    let unreachable = check_warnings(&no_import)
        .into_iter()
        .filter(|w| w.code == "unreachable-code")
        .collect::<Vec<_>>();
    assert_eq!(unreachable.len(), 1, "{unreachable:?}");
    assert_eq!(unreachable[0].line, 3);
    assert!(unreachable[0].quick_fixes.is_empty());

    let unsafe_legacy = script(
        ScriptLanguage::ActionScript2,
        "var score = sideEffect();\nfunction f():Void { var value = sideEffect(); var _value = 0; }\ntrace(1 eq true); trace(1 add 2); ifFrameLoaded(2) { play(); }",
    );
    for warning in check_warnings(&unsafe_legacy) {
        if warning.code == "unused-variable"
            || warning.code == "missing-type-annotation"
            || warning.message.contains("operator 'eq'")
            || warning.message.contains("operator 'add'")
            || warning.message.contains("'ifFrameLoaded'")
        {
            assert!(warning.quick_fixes.is_empty(), "unsafe fix: {warning:?}");
        }
    }
    let local = script(
        ScriptLanguage::ActionScript2,
        "function f():Void { var count = sideEffect(); }",
    );
    let warning = check_warnings(&local)
        .into_iter()
        .find(|w| w.code == "unused-variable")
        .unwrap();
    let fixed = warning.quick_fixes[0].apply(&local.source);
    assert!(fixed.contains("var _count = sideEffect()"));

    for payload in [
        "var pattern:RegExp = /import flash.geom.Point;/; trace(pattern);",
        "var xml:XML = <text>import flash.geom.Point;</text>; trace(xml);",
    ] {
        assert!(
            check_warnings(&script(ScriptLanguage::ActionScript3, payload))
                .iter()
                .all(|warning| warning.code != "unused-import"),
            "literal payload is not source code"
        );
    }

    let invalid = QuickFix {
        title: "invalid UTF-8 boundary".into(),
        replacement: "x".into(),
        span: (1, 2),
        line: 1,
        column: 1,
    };
    assert!(invalid.try_apply("éclair").is_none());
    assert_eq!(invalid.apply("éclair"), "éclair");
}

#[test]
fn generic_classes_interfaces_and_native_flash_constructors_typecheck_across_modules() {
    let mut project = Project::blank();
    project.sources = vec![
        source_unit(
            "city/grid.ts",
            ScriptLanguage::TypeScript,
            r#"
export interface CellBox<T> {
    value: T;
    readonly tag: string;
}

export class Grid2D<T> {
    width: number;
    height: number;
    cells: T[];
    constructor(width: number, height: number, factory: (x: number, y: number) => T) {
        this.width = width;
        this.height = height;
        const out: T[] = [];
        for (let y: number = 0; y < height; y++) {
            for (let x: number = 0; x < width; x++) {
                out.push(factory(x, y));
            }
        }
        this.cells = out;
    }
    get(x: number, y: number): T {
        return this.cells[y * this.width + x];
    }
    set(x: number, y: number, v: T): void {
        this.cells[y * this.width + x] = v;
    }
}
"#,
        ),
        source_unit(
            "city/sim.ts",
            ScriptLanguage::TypeScript,
            r#"
import { Grid2D, type CellBox } from "./grid";

export interface TileInfo {
    pop: number;
    powered: boolean;
}

export type ZoneKind = "empty" | "water" | "residential";

export interface ToolDef {
    id: ZoneKind;
    cost: number;
}

export const TOOLS: ToolDef[] = [
    { id: "residential", cost: 100 },
    { id: "empty", cost: 0 },
];

export function pairPalette(flag: boolean): [number, number] {
    if (flag) {
        return [0x15803d, 0x166534];
    }
    return [0x0369a1, 0x075985];
}

export function buildSampleGrid(seedBoost: number = 0): Grid2D<TileInfo> {
    const coords: [number, number][] = [[1, 2]];
    coords.push([2, 3]);
    const [palA, palB] = pairPalette(true);
    const cache: Record<string, number> = {};
    cache["boost"] = seedBoost + (palA > palB ? 0 : 0);
    const g: Grid2D<TileInfo> = new Grid2D<TileInfo>(4, 4, (x: number, y: number): TileInfo => {
        const kind: ZoneKind = x === 0 ? "water" : "empty";
        return { pop: (x + y) * 10 + (kind === "water" ? 0 : cache["boost"]), powered: x % 2 === 0 };
    });
    for (const [cx, cy] of coords) {
        if (cx === 99 && cy === 99) {
            g.set(cx, cy, { pop: 0, powered: false });
        }
    }
    const box: CellBox<TileInfo> = { value: g.get(coords[0][0], coords[0][1]), tag: "tile" };
    if (box.value.powered) {
        g.set(0, 0, { pop: 99, powered: true });
    }
    return g;
}
"#,
        ),
    ];

    let program = compile_project(&project).expect("generic multi-module TS project must compile");
    let warnings = check_project_warnings(&project);
    assert!(
        warnings.is_empty(),
        "expected 0 warnings, got: {warnings:?}"
    );

    let handler = script(
        ScriptLanguage::TypeScript,
        r#"
import { buildSampleGrid, type TileInfo } from "./city/sim";
const g = buildSampleGrid();
const cell: TileInfo = g.get(1, 2);
const layer: Sprite = new Sprite();
const tf: TextField = new TextField();
const fmt: TextFormat = new TextFormat("Arial", 12, 0xffffff);
tf.defaultTextFormat = fmt;
this.summary = String(cell.pop) + ":" + String(typeof layer) + ":" + String(typeof tf);
"#,
    );
    let handler_js = compile_with_program(&handler, &program)
        .expect("TS handler with generic return & Sprite/TextField must compile");

    let out = eval_js(&format!(
        r#"
const __nfBuiltins = {{
    __nfTrace: (...a) => console.log(...a),
    "flash.display.Sprite": function Sprite() {{ this.kind = "sprite"; }},
    "flash.text.TextField": function TextField() {{ this.defaultTextFormat = null; }},
    "flash.text.TextFormat": function TextFormat(f, s, c) {{ this.font = f; this.size = s; this.color = c; }},
}};
const __nfProgram = (function() {{
    const __nfProgram = Object.create(null);
    {}
    return __nfProgram;
}})();
const clip = {{}};
(function(__nfProgram) {{
    {}
}}).call(clip, __nfProgram);
console.log(clip.summary);
"#,
        program.web_modules.bundled_code, handler_js
    ));
    assert_eq!(out, "30:object:object");

    // Verify generic type substitution catches wrong element type on Grid2D<TileInfo>.set(...)
    let bad_handler = script(
        ScriptLanguage::TypeScript,
        r#"
import { buildSampleGrid } from "./city/sim";
const g = buildSampleGrid();
g.set(0, 0, "wrong-type");
"#,
    );
    let errs = compile_with_program(&bad_handler, &program).unwrap_err();
    assert!(
        errs[0]
            .message
            .contains("not assignable to parameter of type"),
        "expected generic substitution error, got: {errs:?}"
    );
}

#[test]
fn recursive_generic_types_and_shadowed_flash_globals_do_not_overflow_or_redeclare() {
    // [P0-05] (a): Valid structural recursive generic `TreeNode<T>` compiles cleanly without stack overflow.
    let recursive_ok = script(
        ScriptLanguage::TypeScript,
        r#"
interface TreeNode<T> {
    value: T;
    parent: TreeNode<T> | null;
}
class MapTile {
    value: number = 0;
    parent: MapTile | null = null;
}
function visit(n: TreeNode<number>): number {
    return n.value;
}
const out: number = visit(new MapTile());
"#,
    );
    neoflash_script::compile(&recursive_ok)
        .expect("structural recursive generic TreeNode<number> must typecheck");

    // [P0-05] (b): Cyclic generic type alias `type Loop<T> = Loop<T>` terminates with a type error instead of overflowing stack.
    let cyclic_bad = script(
        ScriptLanguage::TypeScript,
        r#"
type Loop<T> = Loop<T>;
const x: Loop<number> = 1;
"#,
    );
    let cyclic_errs = neoflash_script::compile(&cyclic_bad)
        .expect_err("cyclic alias Loop<number> must reject `1` without stack overflow");
    assert!(!cyclic_errs.is_empty());

    // [P1-01]: Modular handler importing `Point` alongside native `Sprite` must not trigger SyntaxError redeclaration.
    let mut proj = Project::blank();
    proj.sources = vec![source_unit(
        "geom.ts",
        ScriptLanguage::TypeScript,
        "export class Point { constructor(public x: number, public y: number) {} }\n",
    )];
    let prog = compile_project(&proj).expect("compile geom.ts");
    let mod_handler = script(
        ScriptLanguage::TypeScript,
        r#"
import { Point } from "./geom";
const p = new Point(7, 9);
const s = new Sprite();
this.res = `${p.x},${p.y},${typeof s}`;
"#,
    );
    let mod_js = compile_with_program(&mod_handler, &prog)
        .expect("modular handler shadowing Point must compile");
    let mod_out = eval_js(&format!(
        r#"
const __nfBuiltins = {{
    "flash.display.Sprite": function Sprite() {{}},
    "flash.geom.Point": function NativePoint() {{}},
}};
const __nfProgram = (function() {{
    const __nfProgram = Object.create(null);
    {}
    return __nfProgram;
}})();
const clip = {{}};
(function(__nfProgram) {{
    {}
}}).call(clip, __nfProgram);
console.log(clip.res);
"#,
        prog.web_modules.bundled_code, mod_js
    ));
    assert_eq!(mod_out, "7,9,object");

    // [P2-02]: Plain JavaScript handler without JSX/TS also receives native `Point` binding.
    let js_handler = script(
        ScriptLanguage::JavaScript,
        "const pt = new Point(3, 4);\nthis.ptSum = pt.x + pt.y;\n",
    );
    let js_code = neoflash_script::compile(&js_handler).expect("plain JS handler with Point");
    let js_out = eval_js(&format!(
        r#"
const __nfBuiltins = {{
    "flash.geom.Point": function Point(x, y) {{ this.x = x; this.y = y; }},
}};
const clip = {{}};
(function() {{
    {js_code}
}}).call(clip);
console.log(clip.ptSum);
"#
    ));
    assert_eq!(js_out, "7");

    // Standalone TypeScript handler without modules also resolves native `Point` via `__nfProgram.type` / `__nfBuiltins`.
    let ts_handler = script(
        ScriptLanguage::TypeScript,
        "const pt: Point = new Point(3, 4);\nthis.ptSum = pt.x + pt.y;\n",
    );
    let ts_code = neoflash_script::compile(&ts_handler).expect("standalone TS handler with Point");
    let ts_out = eval_js(&format!(
        r#"
const __nfProgram = {{
    type: (name) => name === "flash.geom.Point" ? function Point(x, y) {{ this.x = x; this.y = y; }} : undefined,
}};
const clip = {{}};
(function(__nfProgram) {{
    {ts_code}
}}).call(clip, __nfProgram);
console.log(clip.ptSum);
"#
    ));
    assert_eq!(ts_out, "7");
}

#[test]
fn es_modules_live_bindings_circular_functions_hoisting_star_precedence_and_publication_isolation_rt03_rt35_rt36()
 {
    // 1. RT-03 + RT-36: Live bindings, shorthand `{ count }`, `typeof`, shadowing,
    //    circular hoisted functions (`even` <-> `odd` & top-level circular call),
    //    hoisted static imports, and `export *` explicit precedence.
    let mut live_proj = Project::blank();
    live_proj.sources = vec![
        source_unit(
            "counter.ts",
            ScriptLanguage::TypeScript,
            r#"
export let count: number = 0;
export function increment(step: number): number {
    // Strict-mode `this` must be `undefined` when called via live binding `increment(3)`, never `__nfMod_N`!
    const receiverIsUndefined: boolean = (this === undefined);
    count += step + (receiverIsUndefined ? 0 : 1000);
    return count;
}
export { count as aliasedCount };
export default function currentDefault(): number {
    return count * 10;
}
"#,
        ),
        source_unit(
            "even.ts",
            ScriptLanguage::TypeScript,
            r#"
import { isOdd } from "./odd";
export function isEven(n: number): boolean {
    return n === 0 ? true : isOdd(n - 1);
}
"#,
        ),
        source_unit(
            "odd.ts",
            ScriptLanguage::TypeScript,
            r#"
import { isEven } from "./even";
export function isOdd(n: number): boolean {
    return n === 0 ? false : isEven(n - 1);
}
"#,
        ),
        source_unit(
            "wildcard_source.js",
            ScriptLanguage::JavaScript,
            r#"
export const earlyExplicit = "from-star-wrong";
export const lateExplicit = "from-star-wrong";
export const onlyFromStar = "from-star-ok";
"#,
        ),
        source_unit(
            "barrel.js",
            ScriptLanguage::JavaScript,
            r#"
export const earlyExplicit = "explicit-early";
export * from "./wildcard_source";
export const lateExplicit = "explicit-late";
"#,
        ),
        source_unit(
            "types_only.ts",
            ScriptLanguage::TypeScript,
            r#"
export interface PureConfig {
    label: string;
}
export type PureId = string;
export const RUNTIME_TAG: string = "live";
"#,
        ),
        source_unit(
            "consumer.ts",
            ScriptLanguage::TypeScript,
            r#"
// RT-36: Use imported function BEFORE its textual `import` statement AND import TS-only `PureConfig` for type annotation!
const hoistedBoot: boolean = isEven(4);

import currentDefault, { count, aliasedCount, increment } from "./counter";
import * as counterNs from "./counter";
import { isEven } from "./even";
import { isOdd } from "./odd";
import { earlyExplicit, lateExplicit, onlyFromStar } from "./barrel";
import { PureConfig, RUNTIME_TAG } from "./types_only";

export function runLiveSuite(): string {
    const cfg: PureConfig = { label: RUNTIME_TAG };
    const beforeSnap = { count, aliased: aliasedCount, ns: counterNs.count, def: currentDefault(), ty: typeof count };
    increment(3);
    const afterSnap = { count, aliased: aliasedCount, ns: counterNs.count, def: currentDefault() };
    const shadowed = (function(count: number): number { return count + 1; })(99);
    const propKeyUnchanged = { count: "literal-key", nested: { count } };
    return JSON.stringify({
        hoistedBoot,
        cfg: cfg.label,
        beforeSnap,
        afterSnap,
        shadowed,
        propKey: propKeyUnchanged.count,
        propShorthand: propKeyUnchanged.nested.count,
        parity: [isEven(6), isOdd(5)],
        barrel: [earlyExplicit, lateExplicit, onlyFromStar],
    });
}
"#,
        ),
    ];

    let live_prog =
        compile_project(&live_proj).expect("live-binding & circular-fn project compiles");
    let live_handler = script(
        ScriptLanguage::TypeScript,
        "import { runLiveSuite } from './consumer';\nthis.json = runLiveSuite();\n",
    );
    let live_handler_js =
        compile_with_program(&live_handler, &live_prog).expect("live handler compiles");
    let live_stdout = eval_js(&format!(
        r#"
const __nfBuiltins = {{ __nfTrace: () => {{}} }};
const __nfProgram = (function(__nfBuiltins) {{
{}
}})(__nfBuiltins);
const clip = {{}};
(function(__nfProgram) {{
{}
}}).call(clip, __nfProgram);
console.log(clip.json);
"#,
        live_prog.code, live_handler_js
    ));
    let parsed: serde_json::Value = serde_json::from_str(&live_stdout).unwrap();
    assert_eq!(parsed["hoistedBoot"], true);
    assert_eq!(parsed["cfg"], "live");
    assert_eq!(
        parsed["beforeSnap"],
        serde_json::json!({ "count": 0, "aliased": 0, "ns": 0, "def": 0, "ty": "number" })
    );
    assert_eq!(
        parsed["afterSnap"],
        serde_json::json!({ "count": 3, "aliased": 3, "ns": 3, "def": 30 })
    );
    assert_eq!(parsed["shadowed"], 100);
    assert_eq!(parsed["propKey"], "literal-key");
    assert_eq!(parsed["propShorthand"], 3);
    assert_eq!(parsed["parity"], serde_json::json!([true, true]));
    assert_eq!(
        parsed["barrel"],
        serde_json::json!(["explicit-early", "explicit-late", "from-star-ok"])
    );

    // 2. RT-03: Illegal write to imported binding is rejected at compile time.
    for bad_write in [
        "import { count } from './counter';\ncount = 5;\n",
        "import { count } from './counter';\ncount++;\n",
        "import * as ns from './counter';\nns = null;\n",
    ] {
        let mut p = Project::blank();
        p.sources = vec![
            source_unit(
                "counter.js",
                ScriptLanguage::JavaScript,
                "export let count = 0;\n",
            ),
            source_unit("bad.js", ScriptLanguage::JavaScript, bad_write),
        ];
        let errs = compile_project(&p).expect_err("assigning to ES import must fail");
        assert!(
            errs.iter().any(|e| e.message.contains("read-only")),
            "expected read-only import diagnostic for `{bad_write}`, got {errs:?}"
        );
    }

    // 3. RT-36: JS importing a TS-only interface AND TS using a TS-only interface as a runtime value both fail cleanly.
    let mut js_import_type_proj = Project::blank();
    js_import_type_proj.sources = vec![
        source_unit(
            "defs.ts",
            ScriptLanguage::TypeScript,
            "export interface OnlyType { id: number; }\n",
        ),
        source_unit(
            "bad.js",
            ScriptLanguage::JavaScript,
            "import { OnlyType } from './defs';\nexport const v = OnlyType;\n",
        ),
    ];
    let errs = compile_project(&js_import_type_proj)
        .expect_err("JS importing TS interface must fail at compile time");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("TypeScript type or interface")),
        "unexpected diagnostics: {errs:?}"
    );

    let mut ts_runtime_type_proj = Project::blank();
    ts_runtime_type_proj.sources = vec![
        source_unit(
            "defs.ts",
            ScriptLanguage::TypeScript,
            "export interface OnlyType { id: number; }\n",
        ),
        source_unit(
            "bad.ts",
            ScriptLanguage::TypeScript,
            "import { OnlyType } from './defs';\nexport const v: any = OnlyType;\n",
        ),
    ];
    let ts_errs = compile_project(&ts_runtime_type_proj)
        .expect_err("TS referencing interface as runtime value must fail");
    assert!(!ts_errs.is_empty());

    // 4. RT-35: Concurrent publications with identical module paths (`config.ts`) never clobber each other's handlers.
    let make_pub = |label: &str| {
        let mut p = Project::blank();
        p.sources = vec![source_unit(
            "shared/config.ts",
            ScriptLanguage::TypeScript,
            &format!(
                "export let label: string = {label:?};\nexport function step(): string {{ label = label + '+'; return label; }}\n"
            ),
        )];
        let prog = compile_project(&p).expect("publication compiles");
        let h = compile_with_program(
            &script(
                ScriptLanguage::TypeScript,
                "import { step } from './shared/config';\nthis.val = step();\n",
            ),
            &prog,
        )
        .expect("handler compiles");
        (prog.code, h)
    };
    let (prog_a_code, handler_a_code) = make_pub("PUB_A");
    let (prog_b_code, handler_b_code) = make_pub("PUB_B");

    let isolation_out = eval_js(&format!(
        r#"
const builtins = {{ __nfTrace: () => {{}} }};
const makeProgA = new Function("__nfBuiltins", {a_prog});
const makeProgB = new Function("__nfBuiltins", {b_prog});
const runHandlerA = new Function("__nfProgram", {a_h});
const runHandlerB = new Function("__nfProgram", {b_h});

const progA = makeProgA(builtins);
const clipA = {{}};
runHandlerA.call(clipA, progA);
const aBeforeB = clipA.val;

// Mount Publication B on the same page / JS realm, then interleave frames of B and A!
const progB = makeProgB(builtins);
const clipB = {{}};
runHandlerB.call(clipB, progB);
runHandlerA.call(clipA, progA);
runHandlerB.call(clipB, progB);

// Simulate restarting Publication A (fresh program instance) without affecting Publication B!
const progARestarted = makeProgA(builtins);
const clipARestarted = {{}};
runHandlerA.call(clipARestarted, progARestarted);
runHandlerB.call(clipB, progB);

console.log(JSON.stringify({{
    aBeforeB,
    aAfterB: clipA.val,
    aRestarted: clipARestarted.val,
    bFinal: clipB.val,
    globalRequireUntouched: typeof globalThis.__nfRequire === "undefined",
}}));
"#,
        a_prog = serde_json::to_string(&prog_a_code).unwrap(),
        b_prog = serde_json::to_string(&prog_b_code).unwrap(),
        a_h = serde_json::to_string(&handler_a_code).unwrap(),
        b_h = serde_json::to_string(&handler_b_code).unwrap(),
    ));
    let iso: serde_json::Value = serde_json::from_str(&isolation_out).unwrap();
    assert_eq!(iso["aBeforeB"], "PUB_A+");
    assert_eq!(iso["aAfterB"], "PUB_A++");
    assert_eq!(iso["aRestarted"], "PUB_A+");
    assert_eq!(iso["bFinal"], "PUB_B+++");
    assert_eq!(iso["globalRequireUntouched"], true);
}

#[test]
fn rt51_forward_declarations_generic_fn_types_tuples_rest_params_and_generic_heritage() {
    // 1. Forward-referenced type aliases, interfaces, enums, classes, and functions
    //    plus generic function type `<T>(x: T) => T`, optional/rest tuples, and rest params.
    let valid_ts = r#"
function buildSummary(): string {
    const startState: Mode = Mode.Ready;
    const rootNode: TreeNode = { id: 1, child: { id: 2, status: startState }, status: startState };
    const derivedBox: SubBox<number> = new SubBox<number>(42);
    const baseBox: BaseBox<number> = derivedBox;
    const idFn: <T>(x: T) => T = <U,>(v: U): U => v;
    const echoed: string = idFn("hello");
    const pairOpt: [string, number?] = ["age"];
    const pairFull: [string, number?] = ["age", 9];
    const variadicTuple: [string, ...number[]] = ["scores", 10, 20, 30];
    const sumAll = (...nums: number[]): number => computeTotal(nums[0], startState);
    return `${echoed}:${baseBox.value}:${rootNode.id}:${pairOpt.length}:${pairFull.length}:${variadicTuple.length}:${sumAll(5, 6)}`;
}

type TreeNode = BaseEntity & {
    child?: TreeNode;
    status: Mode;
};

interface BaseEntity extends NamedEntity {
    id: number;
}

interface NamedEntity {
    tag?: string;
}

enum Mode {
    Ready = 1,
    Paused = 2,
}

class BaseBox<U> {
    value: U;
    constructor(v: U) {
        this.value = v;
    }
}

class SubBox<T> extends BaseBox<T> {
    constructor(v: T) {
        super(v);
    }
}

function computeTotal(n: number, m: Mode): number {
    const bonus: number = m;
    return n + bonus;
}

this.summary = buildSummary();
"#;
    let compiled = compile(&script(ScriptLanguage::TypeScript, valid_ts)).expect(
        "RT-51 valid forward declarations, generic fn types, tuples, and rest params must compile",
    );
    let out = eval_js(&format!(
        "const ctx = {{}}; (function() {{ {compiled} }}).call(ctx); console.log(ctx.summary);"
    ));
    assert_eq!(out, "hello:42:1:1:2:4:6");

    // 2. Reject invalid rest parameter element type (`...nums: number[]` called with string)
    let bad_rest = r#"
function sum(...nums: number[]): number { return nums.length; }
sum(1, 2, "oops");
"#;
    let rest_errs = compile(&script(ScriptLanguage::TypeScript, bad_rest))
        .expect_err("RT-51 rest parameter type mismatch must fail");
    assert!(!rest_errs.is_empty());

    // 3. Reject optional property assigned to required non-undefined property
    let bad_opt_prop = r#"
interface PartialUser { name?: string; }
interface StrictUser { name: string; }
const p: PartialUser = {};
const s: StrictUser = p;
"#;
    let opt_errs = compile(&script(ScriptLanguage::TypeScript, bad_opt_prop))
        .expect_err("RT-51 optional property assigned to required property must fail");
    assert!(!opt_errs.is_empty());

    // 4. Reject mismatched generic subclass type argument (`Sub<string>` -> `Base<number>`)
    let bad_generic_heritage = r#"
class Base<T> { val: T; constructor(v: T) { this.val = v; } }
class Sub<T> extends Base<T> { constructor(v: T) { super(v); } }
const b: Base<number> = new Sub<string>("bad");
"#;
    let gen_errs = compile(&script(ScriptLanguage::TypeScript, bad_generic_heritage))
        .expect_err("RT-51 Sub<string> must not be assignable to Base<number>");
    assert!(!gen_errs.is_empty());

    // 5. Reject optional tuple assigned to required tuple `[string, number?]` -> `[string, number]`
    let bad_tuple = r#"
const opt: [string, number?] = ["only"];
const req: [string, number] = opt;
"#;
    let tup_errs = compile(&script(ScriptLanguage::TypeScript, bad_tuple))
        .expect_err("RT-51 optional tuple element assigned to required slot must fail");
    assert!(!tup_errs.is_empty());
}

#[test]
fn rt52_spreads_for_in_labeled_statements_short_circuit_operators_and_array_push() {
    // 1. Valid tuple/object/array spreads, `for...in`, labeled loop, `&&`, and `??`
    let valid_src = r#"
interface Config { host: string; port: number; tls: boolean; }
const defaults = { host: "localhost", port: 8080 };
const cfg: Config = { ...defaults, tls: true };
const pair: [number, string] = [7, "px"];
function fmt(n: number, unit: string): string { return `${n}${unit}`; }
const merged: number[] = [...[1, 2], 3];
merged.push(4, 5);
const maybeCount: number | null = null;
const resolvedCount: number = maybeCount ?? 99;
const gate: boolean | string = (merged.length > 0) && fmt(...pair);
let keys: string = "";
outer: for (const k in cfg) {
    const copy: string = k;
    keys = keys + copy + ",";
    if (copy === "tls") break outer;
}
this.ok = `${cfg.host}:${cfg.port}:${gate}:${resolvedCount}:${merged.length}`;
"#;
    let compiled = compile(&script(ScriptLanguage::TypeScript, valid_src))
        .expect("RT-52 valid spreads, for..in, label, &&, and ?? must compile");
    let out = eval_js(&format!(
        "const ctx = {{}}; (function() {{ {compiled} }}).call(ctx); console.log(ctx.ok);"
    ));
    assert_eq!(out, "localhost:8080:7px:99:5");

    // 2. Reject invalid spread call arguments (`fmt(...badPair)`)
    let bad_call_spread = r#"
function fmt(n: number, unit: string): string { return `${n}${unit}`; }
const badPair: [string, string] = ["not-a-num", "px"];
fmt(...badPair);
"#;
    assert!(compile(&script(ScriptLanguage::TypeScript, bad_call_spread)).is_err());

    // 3. Reject type error inside `for...in` body and inside `label:` statement body
    let bad_for_in = r#"
const obj = { a: 1, b: 2 };
for (const k in obj) {
    const bad: number = k;
}
"#;
    assert!(compile(&script(ScriptLanguage::TypeScript, bad_for_in)).is_err());

    let bad_label = r#"
block: {
    const wrong: number = "str";
}
"#;
    assert!(compile(&script(ScriptLanguage::TypeScript, bad_label)).is_err());

    // 4. Reject `boolean && number` assigned to `number` (falsy `false` remains possible!)
    let bad_and = r#"
function check(flag: boolean): number {
    return flag && 42;
}
"#;
    assert!(compile(&script(ScriptLanguage::TypeScript, bad_and)).is_err());

    // 5. Reject type error in RHS of `??` and trailing argument of `Array.push`
    let bad_coalesce_rhs = r#"
const base: number | undefined = 10;
const out: number = base ?? "bad-fallback";
"#;
    assert!(compile(&script(ScriptLanguage::TypeScript, bad_coalesce_rhs)).is_err());

    let bad_push = r#"
const nums: number[] = [1];
nums.push(2, "three");
"#;
    assert!(compile(&script(ScriptLanguage::TypeScript, bad_push)).is_err());
}

#[test]
fn rt53_unused_variable_semantic_resolution_and_safe_multi_declarator_quick_fixes() {
    // 1. Spread args, member receivers, computed keys, shorthand props, and shadowed scopes:
    //    NONE of `args`, `obj`, `key`, `shortVal`, or outer `shadowed` are unused;
    //    ONLY inner `shadowed` and middle declarator `deadMid` are unused!
    let js_src = r#"const args = [2, 3];
const obj = { count: 0 };
const key = "count";
const shortVal = 10;
let shadowed = 5;
function add(a, b) { return a + b; }
function run() {
    let shadowed = 999;
    let keepFirst = add(...args), deadMid = 42, keepLast = shortVal;
    obj.count = keepFirst + keepLast;
    obj[key]++;
    const packet = { [key]: obj.count, shortVal, ...obj };
    return packet.count;
}
this.total = shadowed + run();
"#;
    let warnings = check_warnings(&script(ScriptLanguage::JavaScript, js_src));
    let unused: Vec<_> = warnings
        .iter()
        .filter(|w| w.code == "unused-variable")
        .collect();
    let unused_msgs: Vec<&str> = unused.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(
        unused.len(),
        2,
        "expected exactly inner 'shadowed' and 'deadMid' unused, got: {unused_msgs:?}"
    );
    assert!(
        unused
            .iter()
            .any(|w| w.message.contains("'shadowed'") && w.line == 8),
        "expected inner shadowed on line 8, got: {unused:?}"
    );
    assert!(
        unused
            .iter()
            .any(|w| w.message.contains("'deadMid'") && w.line == 9),
        "expected deadMid on line 9, got: {unused:?}"
    );

    // Apply the quick fix on `deadMid` inside `let keepFirst = ..., deadMid = 42, keepLast = ...;`
    // and verify the resulting JS compiles, suppresses the warning, and runs with identical behavior!
    let dead_mid_w = unused
        .iter()
        .find(|w| w.message.contains("'deadMid'"))
        .unwrap();
    assert_eq!(dead_mid_w.quick_fixes.len(), 1);
    let prefix_fix = &dead_mid_w.quick_fixes[0];
    assert_eq!(prefix_fix.replacement, "_deadMid");
    let fixed_js = apply_quick_fix(js_src, prefix_fix);
    assert!(
        fixed_js.contains("let keepFirst = add(...args), _deadMid = 42, keepLast = shortVal;"),
        "fixed_js:\n{fixed_js}"
    );

    let compiled_fixed = compile(&script(ScriptLanguage::JavaScript, &fixed_js))
        .expect("JS after applying unused-variable quick fix must compile cleanly");
    let out = eval_js(&format!(
        "const ctx = {{}}; (function() {{ {compiled_fixed} }}).call(ctx); console.log(ctx.total);"
    ));
    // shadowed (5) + packet.count ((2 + 3 + 10) + 1 = 16) = 21
    assert_eq!(out, "21");

    // Destructured shorthand `{ unusedDestruct } = obj` must NOT offer an unsafe rename fix
    // that would silently change which property key is read!
    let destruct_js = "function f(o) {\n    const { unusedDestruct } = o;\n    return 1;\n}\nf({ unusedDestruct: 9 });\n";
    let destruct_ws = check_warnings(&script(ScriptLanguage::JavaScript, destruct_js));
    let destruct_w = destruct_ws
        .iter()
        .find(|w| w.code == "unused-variable" && w.message.contains("'unusedDestruct'"))
        .expect("unused destructured binding should still warn");
    assert!(
        destruct_w.quick_fixes.is_empty(),
        "shorthand destructuring must not emit property-corrupting rename fix: {destruct_w:?}"
    );
}
