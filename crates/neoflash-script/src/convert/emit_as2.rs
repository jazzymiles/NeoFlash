//! Deterministic AST-to-ActionScript 2.0 emitter (`AS3 -> AS2` and `AS1 -> AS2`).

use super::emit_as3::op_prec;
use super::hir::{
    AccessorKind, HirType, ParsedClass, ParsedScript, ProjectStageIndex, TypeEnv,
    extract_numeric_literal, fold_01_to_100, format_clean_number, is_atomic_expr,
    map_as3_keyboard_constant, map_modern_direct_prop_to_as2, map_modern_unit_prop_to_as2,
    short_type_name,
};
use super::{ConversionIssue, ConversionIssueKind};
use crate::actionscript::ast::{Case, Expr, Function, PropertyKey, Stmt};
use crate::byte_offset_to_line_col;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct As2EmitOutput {
    pub(crate) source: String,
    pub(crate) normalized_path: Option<String>,
    pub(crate) issues: Vec<ConversionIssue>,
}

enum DynamicDisplayKind {
    EmptyClip,
    LinkedClip(String),
    Bitmap(Vec<Expr>),
    TextField,
    Loader,
    Video(usize),
}

struct DynamicSpritePlan {
    parent_expr: Expr,
    custom_name: Option<Expr>,
    kind: DynamicDisplayKind,
    add_child_stmt_idx: usize,
    name_assign_stmt_idx: Option<usize>,
    inlined: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BreakableKind {
    Loop,
    Switch,
    LabelledBlock,
}

#[derive(Clone)]
struct BreakableScope {
    label: Option<String>,
    kind: BreakableKind,
    brk_flag: Option<String>,
    cnt_flag: Option<String>,
}

type SavedFnControl = (Option<String>, Vec<BreakableScope>);

struct As2Emitter<'a> {
    location: &'a str,
    raw_source: &'a str,
    stage: &'a ProjectStageIndex,
    env: TypeEnv,
    imports: BTreeSet<String>,
    issues: Vec<ConversionIssue>,
    declared_in_scope: Vec<BTreeSet<String>>,
    key_handler_fns: BTreeSet<String>,
    in_key_handler_param: Option<String>,
    pending_label: Option<String>,
    breakable_stack: Vec<BreakableScope>,
    saved_fn_control: Vec<SavedFnControl>,
    needs_event_shim: bool,
    needs_staged_display_shim: bool,
    needs_staged_bitmap: bool,
    needs_staged_textfield: bool,
    needs_error_shim: bool,
    helper_call_prefix: String,
    helper_counter: usize,
    indent: usize,
}

impl<'a> As2Emitter<'a> {
    fn new(
        location: &'a str,
        raw_source: &'a str,
        stage: &'a ProjectStageIndex,
        symbol_id: Option<String>,
        class_name: Option<String>,
    ) -> Self {
        Self {
            location,
            raw_source,
            stage,
            env: TypeEnv::new(symbol_id, class_name),
            imports: BTreeSet::new(),
            issues: Vec::new(),
            declared_in_scope: vec![BTreeSet::new()],
            key_handler_fns: BTreeSet::new(),
            in_key_handler_param: None,
            pending_label: None,
            breakable_stack: Vec::new(),
            saved_fn_control: Vec::new(),
            needs_event_shim: false,
            needs_staged_display_shim: false,
            needs_staged_bitmap: false,
            needs_staged_textfield: false,
            needs_error_shim: false,
            helper_call_prefix: String::new(),
            helper_counter: 0,
            indent: 0,
        }
    }

    fn pad(&self) -> String {
        "    ".repeat(self.indent)
    }

    fn next_helper(&mut self, prefix: &str) -> String {
        self.helper_counter += 1;
        if self.helper_counter == 1 {
            format!("_{prefix}")
        } else {
            format!("_{prefix}_{}", self.helper_counter)
        }
    }

    fn push_fn_scope(&mut self) {
        self.env.push_scope();
        self.declared_in_scope.push(BTreeSet::new());
        let saved_lbl = self.pending_label.take();
        let saved_brk = std::mem::take(&mut self.breakable_stack);
        self.saved_fn_control.push((saved_lbl, saved_brk));
    }

    fn pop_fn_scope(&mut self) {
        self.env.pop_scope();
        if self.declared_in_scope.len() > 1 {
            self.declared_in_scope.pop();
        }
        if let Some((saved_lbl, saved_brk)) = self.saved_fn_control.pop() {
            self.pending_label = saved_lbl;
            self.breakable_stack = saved_brk;
        }
    }

    fn is_declared_in_current_fn(&self, name: &str) -> bool {
        self.declared_in_scope
            .last()
            .is_some_and(|set| set.contains(name))
    }

    fn mark_declared(&mut self, name: &str) -> bool {
        if let Some(set) = self.declared_in_scope.last_mut() {
            set.insert(name.to_owned())
        } else {
            true
        }
    }

    fn record_issue(
        &mut self,
        kind: ConversionIssueKind,
        offset: usize,
        message: impl Into<String>,
    ) {
        let (line, column) = byte_offset_to_line_col(self.raw_source, offset);
        self.issues.push(ConversionIssue {
            kind,
            location: self.location.to_owned(),
            line,
            column,
            message: message.into(),
        });
    }

    fn preserve_as2_imports(&mut self, raw_imports: &[String]) {
        for imp in raw_imports {
            if is_as2_compatible_import(imp, self.stage) {
                self.imports.insert(imp.clone());
            }
        }
    }

    fn map_type_to_as2(&mut self, raw: &str, is_return: bool, offset: usize) -> String {
        let trimmed = raw.trim();
        if trimmed.starts_with("Vector.<") {
            self.record_issue(
                ConversionIssueKind::Approximated,
                offset,
                format!("Approximated AS3 '{trimmed}' as AS2 'Array'."),
            );
            return "Array".into();
        }
        if matches!(trimmed, "ByteArray" | "flash.utils.ByteArray") {
            self.record_issue(
                ConversionIssueKind::ManualAttention,
                offset,
                "AS3 ByteArray has no native AVM1 equivalent; typed as Object.",
            );
            return "Object".into();
        }
        if matches!(
            trimmed,
            "Stage3D" | "flash.display.Stage3D" | "Context3D" | "flash.display3D.Context3D"
        ) {
            self.record_issue(
                ConversionIssueKind::ManualAttention,
                offset,
                format!("AS3 '{trimmed}' is not available in ActionScript 2.0."),
            );
            return "Object".into();
        }
        if matches!(trimmed, "Dictionary" | "flash.utils.Dictionary") {
            self.record_issue(
                ConversionIssueKind::Approximated,
                offset,
                "Approximated AS3 'Dictionary' as AS2 'Object'.",
            );
            return "Object".into();
        }
        match trimmed {
            "void" | "Void" if is_return => "Void".into(),
            "int" | "uint" | "Number" => "Number".into(),
            "Boolean" => "Boolean".into(),
            "String" => "String".into(),
            "Array" => "Array".into(),
            "Function" => "Function".into(),
            "*" | "Object" | "Class" => "Object".into(),
            "Sprite"
            | "Shape"
            | "Bitmap"
            | "MovieClip"
            | "DisplayObject"
            | "DisplayObjectContainer"
            | "InteractiveObject"
            | "flash.display.Sprite"
            | "flash.display.Shape"
            | "flash.display.Bitmap"
            | "flash.display.MovieClip"
            | "flash.display.DisplayObject"
            | "flash.display.DisplayObjectContainer"
            | "flash.display.InteractiveObject" => "MovieClip".into(),
            "SimpleButton" | "Button" | "flash.display.SimpleButton" => "Button".into(),
            "TextField" | "flash.text.TextField" => "TextField".into(),
            "TextFormat" | "flash.text.TextFormat" => "TextFormat".into(),
            "StyleSheet" | "flash.text.StyleSheet" | "TextField.StyleSheet" => {
                "TextField.StyleSheet".into()
            }
            "Sound" | "flash.media.Sound" => "Sound".into(),
            "NetConnection" | "flash.net.NetConnection" => "NetConnection".into(),
            "NetStream" | "flash.net.NetStream" => "NetStream".into(),
            "SharedObject" | "flash.net.SharedObject" => "SharedObject".into(),
            "XML" | "XMLList" | "XMLDocument" | "flash.xml.XMLDocument" => "XML".into(),
            "XMLNode" | "flash.xml.XMLNode" => "XMLNode".into(),
            "Point" | "flash.geom.Point" => {
                self.imports.insert("flash.geom.Point".into());
                "Point".into()
            }
            "Rectangle" | "flash.geom.Rectangle" => {
                self.imports.insert("flash.geom.Rectangle".into());
                "Rectangle".into()
            }
            "Matrix" | "flash.geom.Matrix" => {
                self.imports.insert("flash.geom.Matrix".into());
                "Matrix".into()
            }
            "ColorTransform" | "flash.geom.ColorTransform" => {
                self.imports.insert("flash.geom.ColorTransform".into());
                "ColorTransform".into()
            }
            "BitmapData" | "flash.display.BitmapData" => {
                self.imports.insert("flash.display.BitmapData".into());
                "BitmapData".into()
            }
            "GlowFilter" | "DropShadowFilter" | "BlurFilter" | "BevelFilter"
            | "ColorMatrixFilter" => {
                self.imports.insert(format!("flash.filters.{trimmed}"));
                trimmed.into()
            }
            "Video" | "flash.media.Video" => {
                self.record_issue(
                    ConversionIssueKind::ManualAttention,
                    offset,
                    "AS2 Video requires an authored Video timeline placement; typed as Object.",
                );
                "Object".into()
            }
            "Event" | "CustomEvent" | "MouseEvent" | "KeyboardEvent" | "TimerEvent"
            | "FocusEvent" | "ProgressEvent" | "IOErrorEvent" | "TextEvent" | "DataEvent"
            | "ErrorEvent" | "Stage" | "SoundChannel" | "SoundTransform" | "URLRequest"
            | "URLLoader" | "Loader" | "RegExp" | "Error" | "TypeError" | "RangeError"
            | "ReferenceError" | "SyntaxError" | "EvalError" | "URIError" | "ArgumentError"
            | "DefinitionError" | "SecurityError" | "VerifyError" => "Object".into(),
            "IOError"
            | "EOFError"
            | "MemoryError"
            | "IllegalOperationError"
            | "StackOverflowError"
            | "InvalidSWFError"
            | "ScriptTimeoutError"
            | "flash.errors.IOError"
            | "flash.errors.EOFError"
            | "flash.errors.MemoryError"
            | "flash.errors.IllegalOperationError"
            | "flash.errors.StackOverflowError"
            | "flash.errors.InvalidSWFError"
            | "flash.errors.ScriptTimeoutError" => {
                self.record_issue(
                    ConversionIssueKind::Approximated,
                    offset,
                    format!("Approximated AS3 '{trimmed}' as AS2 'Error'/'Object'."),
                );
                "Object".into()
            }
            other => {
                let short = short_type_name(other);
                if let Some(qname) = self.stage.project_classes.get(short) {
                    if qname.contains('.') {
                        self.imports.insert(qname.clone());
                    }
                    return short.to_owned();
                }
                if other.starts_with("flash.") && !is_as2_compatible_import(other, self.stage) {
                    return "Object".into();
                }
                short.to_owned()
            }
        }
    }

    fn precollect_key_listeners(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            self.scan_stmt_for_key_listeners(stmt);
        }
    }

    fn scan_stmt_for_key_listeners(&mut self, stmt: &Stmt) {
        match stmt.unlocated() {
            Stmt::Expr(e) => self.scan_expr_for_key_listeners(e),
            Stmt::Function(f) => {
                if let Some(name) = &f.name {
                    let ret = f
                        .returns
                        .as_deref()
                        .map_or(HirType::Unknown, HirType::from_annotation);
                    self.env.functions.insert(name.clone(), ret);
                }
                // Also detect functions whose single param is typed `KeyboardEvent`!
                if let Some(fname) = &f.name
                    && f.params.first().is_some_and(|(_, ty)| {
                        ty.as_deref()
                            .is_some_and(|t| short_type_name(t) == "KeyboardEvent")
                    })
                {
                    self.key_handler_fns.insert(fname.clone());
                }
                for child in &f.body {
                    self.scan_stmt_for_key_listeners(child);
                }
            }
            other => {
                for e in crate::actionscript::scope::expressions(other) {
                    self.scan_expr_for_key_listeners(e);
                }
                for s in crate::actionscript::scope::statements(other) {
                    self.scan_stmt_for_key_listeners(s);
                }
            }
        }
    }

    fn scan_expr_for_key_listeners(&mut self, expr: &Expr) {
        if let Expr::Call(callee, args, _) = expr {
            let is_add = match callee.as_ref() {
                Expr::Name(n) => n == "addEventListener",
                Expr::Member(_, m) => m == "addEventListener",
                _ => false,
            };
            if is_add
                && args.len() >= 2
                && is_keyboard_event_arg(&args[0])
                && let Some(fn_name) = extract_fn_ident(&args[1])
            {
                self.key_handler_fns.insert(fn_name);
            }
        }
        for c in crate::actionscript::scope::children(expr) {
            self.scan_expr_for_key_listeners(c);
        }
    }

    fn find_linkage_for_class(&self, cls_name: &str) -> Option<String> {
        let short = short_type_name(cls_name);
        for (linkage_id, info) in &self.stage.linkages {
            if short_type_name(&info.class_name) == short || linkage_id == short {
                return Some(linkage_id.clone());
            }
        }
        None
    }

    /// Analyze a block of statements to pair `var c = new Sprite|Bitmap|TextField|Loader|Video();` with `addChild(c);`.
    fn plan_dynamic_sprites(&self, stmts: &[Stmt]) -> BTreeMap<usize, DynamicSpritePlan> {
        let mut plans = BTreeMap::new();
        let mut candidates: BTreeMap<String, (usize, DynamicDisplayKind)> = BTreeMap::new();
        let mut name_assigns: BTreeMap<String, (usize, Expr)> = BTreeMap::new();
        let mut materialized_before: BTreeMap<String, usize> = BTreeMap::new();

        for (idx, stmt) in stmts.iter().enumerate() {
            match stmt.unlocated() {
                Stmt::Var(vars) if vars.len() == 1 => {
                    let (vname, _, val_opt) = &vars[0];
                    if let Some(val) = val_opt
                        && let Some((ctor_name, ctor_args, ctor_off)) =
                            match_new_display_ctor_with_args(val)
                    {
                        let kind_opt = match ctor_name {
                            "Sprite" | "MovieClip" | "Shape" => Some(DynamicDisplayKind::EmptyClip),
                            "Bitmap" => Some(DynamicDisplayKind::Bitmap(ctor_args.to_vec())),
                            "TextField" => Some(DynamicDisplayKind::TextField),
                            "Loader" => Some(DynamicDisplayKind::Loader),
                            "Video" => Some(DynamicDisplayKind::Video(ctor_off)),
                            other => self
                                .find_linkage_for_class(other)
                                .map(DynamicDisplayKind::LinkedClip),
                        };
                        if let Some(kind) = kind_opt {
                            candidates.insert(vname.clone(), (idx, kind));
                        }
                    }
                }
                Stmt::Expr(Expr::Assign(op, lhs, rhs)) if op == "=" => {
                    if let Expr::Member(base, prop) = lhs.as_ref()
                        && prop == "name"
                        && let Expr::Name(vname) = base.as_ref()
                        && candidates.contains_key(vname)
                    {
                        name_assigns.insert(vname.clone(), (idx, (**rhs).clone()));
                    }
                }
                Stmt::Expr(Expr::Call(callee, args, _)) => {
                    if let Some(parent_expr) = match_add_child_call(callee)
                        && let Some(Expr::Name(vname)) = args.first()
                        && let Some((decl_idx, kind)) = candidates.remove(vname)
                    {
                        let name_info = name_assigns.remove(vname);
                        let custom_name = name_info.as_ref().map(|(_, e)| e.clone());
                        let inlined = self.can_inline_dynamic_sprite(
                            stmts,
                            decl_idx,
                            idx,
                            &parent_expr,
                            custom_name.as_ref(),
                            &materialized_before,
                        );
                        materialized_before.insert(vname.clone(), idx);
                        plans.insert(
                            decl_idx,
                            DynamicSpritePlan {
                                parent_expr,
                                custom_name,
                                kind,
                                add_child_stmt_idx: idx,
                                name_assign_stmt_idx: name_info.map(|(i, _)| i),
                                inlined,
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        // Remaining candidates without a direct top-level `addChild(c)` in this block
        // (e.g. attached inside an `if`/`for` or returned by a factory) are staged
        // so they do not prematurely attach to `this` at declaration time.
        for (_vname, (decl_idx, kind)) in candidates {
            plans.insert(
                decl_idx,
                DynamicSpritePlan {
                    parent_expr: Expr::Name("this".into()),
                    custom_name: None,
                    kind,
                    add_child_stmt_idx: usize::MAX,
                    name_assign_stmt_idx: None,
                    inlined: false,
                },
            );
        }
        plans
    }

    fn can_inline_dynamic_sprite(
        &self,
        stmts: &[Stmt],
        decl_idx: usize,
        add_idx: usize,
        parent_expr: &Expr,
        custom_name: Option<&Expr>,
        materialized_before: &BTreeMap<String, usize>,
    ) -> bool {
        let parent_ready = match parent_expr {
            Expr::Name(n) if matches!(n.as_str(), "this" | "root" | "_root") => true,
            Expr::Name(n) => {
                // Ready only if `n` was already materialized strictly before `decl_idx`
                // (or existed in outer scope before this statement list) and is not reassigned.
                let avail = materialized_before
                    .get(n)
                    .is_some_and(|&mat_idx| mat_idx < decl_idx)
                    || (self.is_declared_in_current_fn(n) && !materialized_before.contains_key(n));
                avail && !stmts[..=add_idx].iter().any(|s| stmt_assigns_var(s, n))
            }
            _ => false,
        };
        if !parent_ready {
            return false;
        }
        if custom_name.is_some_and(|e| !matches!(e, Expr::Literal(_))) {
            return false;
        }
        !stmts[decl_idx + 1..add_idx]
            .iter()
            .any(stmt_touches_display_list_or_events)
    }

    fn emit_staged_display_rhs(
        &mut self,
        kind: &DynamicDisplayKind,
        name_code: &str,
        offset: usize,
    ) -> String {
        self.needs_staged_display_shim = true;
        let pfx = self.helper_call_prefix.clone();
        match kind {
            DynamicDisplayKind::TextField => {
                self.needs_staged_textfield = true;
                format!("{pfx}_nfMakeStaged(\"tf\", {name_code}, undefined)")
            }
            DynamicDisplayKind::Bitmap(bargs) => {
                self.needs_staged_bitmap = true;
                let extra = if let Some(bmd_arg) = bargs.first() {
                    let bmd = self.emit_expr_with_offset(bmd_arg, offset);
                    let snap = bargs
                        .get(1)
                        .map(|a| self.emit_expr_with_offset(a, offset))
                        .unwrap_or_else(|| "\"auto\"".into());
                    let smooth = bargs
                        .get(2)
                        .map(|a| self.emit_expr_with_offset(a, offset))
                        .unwrap_or_else(|| "false".into());
                    format!("{{bmd: {bmd}, snap: {snap}, smooth: {smooth}}}")
                } else {
                    "undefined".into()
                };
                format!("{pfx}_nfMakeStaged(\"bmp\", {name_code}, {extra})")
            }
            DynamicDisplayKind::Loader => {
                format!("{pfx}_nfMakeStaged(\"ldr\", {name_code}, undefined)")
            }
            DynamicDisplayKind::Video(voff) => {
                self.record_issue(
                    ConversionIssueKind::ManualAttention,
                    *voff,
                    "AS2 Video must be an authored Video symbol on the timeline; lowered dynamic new Video() to a MovieClip placeholder.",
                );
                format!(
                    "/* FIXME [NeoFlash Convert]: AS2 Video must be an authored Video placement */ {pfx}_nfMakeStaged(\"vid\", {name_code}, undefined)"
                )
            }
            DynamicDisplayKind::LinkedClip(linkage) => {
                let link_lit = serde_json::to_string(linkage).unwrap();
                format!("{pfx}_nfMakeStaged(\"link\", {name_code}, {link_lit})")
            }
            DynamicDisplayKind::EmptyClip => {
                format!("{pfx}_nfMakeStaged(\"mc\", {name_code}, undefined)")
            }
        }
    }

    fn emit_stmt_list(&mut self, stmts: &[Stmt]) -> String {
        let plans = self.plan_dynamic_sprites(stmts);
        let mut skipped_indices = BTreeSet::new();
        for plan in plans.values() {
            if plan.inlined {
                skipped_indices.insert(plan.add_child_stmt_idx);
                if let Some(na_idx) = plan.name_assign_stmt_idx {
                    skipped_indices.insert(na_idx);
                }
            }
        }

        let mut lines = Vec::new();
        for (idx, stmt) in stmts.iter().enumerate() {
            if skipped_indices.contains(&idx) {
                continue;
            }
            if let Some(plan) = plans.get(&idx)
                && let Stmt::Var(vars) = stmt.unlocated()
            {
                let vname = &vars[0].0;
                let pad = self.pad();
                if !plan.inlined {
                    let name_lit = serde_json::to_string(vname).unwrap();
                    let hir_ty = match &plan.kind {
                        DynamicDisplayKind::TextField => HirType::TextField,
                        _ => HirType::MovieClip,
                    };
                    self.env.define(vname.clone(), hir_ty);
                    let rhs = self.emit_staged_display_rhs(&plan.kind, &name_lit, 0);
                    let first_decl = self.mark_declared(vname);
                    if first_decl {
                        lines.push(format!("{pad}var {vname}:Object = {rhs};"));
                    } else {
                        lines.push(format!("{pad}{vname} = {rhs};"));
                    }
                    continue;
                }
                let parent_code = self.emit_expr_with_offset(&plan.parent_expr, 0);
                let name_code = match &plan.custom_name {
                    Some(ne) => self.emit_expr_with_offset(ne, 0),
                    None => serde_json::to_string(vname).unwrap(),
                };
                let first_decl = self.mark_declared(vname);
                match &plan.kind {
                    DynamicDisplayKind::TextField => {
                        self.env.define(vname.clone(), HirType::TextField);
                        let rhs = format!(
                            "{parent_code}.createTextField({name_code}, {parent_code}.getNextHighestDepth(), 0, 0, 100, 100)"
                        );
                        if first_decl {
                            lines.push(format!("{pad}var {vname}:TextField = {rhs};"));
                        } else {
                            lines.push(format!("{pad}{vname} = {rhs};"));
                        }
                    }
                    DynamicDisplayKind::Bitmap(bargs) => {
                        self.env.define(vname.clone(), HirType::MovieClip);
                        let rhs = format!(
                            "{parent_code}.createEmptyMovieClip({name_code}, {parent_code}.getNextHighestDepth())"
                        );
                        if first_decl {
                            lines.push(format!("{pad}var {vname}:MovieClip = {rhs};"));
                        } else {
                            lines.push(format!("{pad}{vname} = {rhs};"));
                        }
                        if let Some(bmd_arg) = bargs.first() {
                            let bmd = self.emit_expr_with_offset(bmd_arg, 0);
                            let snap = bargs
                                .get(1)
                                .map(|a| self.emit_expr_with_offset(a, 0))
                                .unwrap_or_else(|| "\"auto\"".into());
                            let smooth = bargs
                                .get(2)
                                .map(|a| self.emit_expr_with_offset(a, 0))
                                .unwrap_or_else(|| "false".into());
                            lines.push(format!(
                                "{pad}{vname}.attachBitmap({bmd}, 1, {snap}, {smooth});"
                            ));
                        }
                    }
                    DynamicDisplayKind::Loader => {
                        self.env.define(vname.clone(), HirType::MovieClip);
                        let rhs = format!(
                            "{parent_code}.createEmptyMovieClip({name_code}, {parent_code}.getNextHighestDepth())"
                        );
                        if first_decl {
                            lines.push(format!("{pad}var {vname}:MovieClip = {rhs};"));
                        } else {
                            lines.push(format!("{pad}{vname} = {rhs};"));
                        }
                        lines.push(format!(
                            "{pad}{vname}.contentLoaderInfo = {{_width: 0, _height: 0}};"
                        ));
                    }
                    DynamicDisplayKind::Video(voff) => {
                        self.record_issue(
                            ConversionIssueKind::ManualAttention,
                            *voff,
                            "AS2 Video must be an authored Video symbol on the timeline; lowered dynamic new Video() to a MovieClip placeholder.",
                        );
                        self.env.define(vname.clone(), HirType::MovieClip);
                        let rhs = format!(
                            "/* FIXME [NeoFlash Convert]: AS2 Video must be an authored Video placement */ {parent_code}.createEmptyMovieClip({name_code}, {parent_code}.getNextHighestDepth())"
                        );
                        if first_decl {
                            lines.push(format!("{pad}var {vname}:Object = {rhs};"));
                        } else {
                            lines.push(format!("{pad}{vname} = {rhs};"));
                        }
                        lines.push(format!(
                            "{pad}{vname}.attachVideo = function(_src:Object):Void {{}};"
                        ));
                    }
                    DynamicDisplayKind::LinkedClip(linkage) => {
                        self.env.define(vname.clone(), HirType::MovieClip);
                        let link_lit = serde_json::to_string(linkage).unwrap();
                        let rhs = format!(
                            "{parent_code}.attachMovie({link_lit}, {name_code}, {parent_code}.getNextHighestDepth())"
                        );
                        if first_decl {
                            lines.push(format!("{pad}var {vname}:MovieClip = {rhs};"));
                        } else {
                            lines.push(format!("{pad}{vname} = {rhs};"));
                        }
                    }
                    DynamicDisplayKind::EmptyClip => {
                        self.env.define(vname.clone(), HirType::MovieClip);
                        let rhs = format!(
                            "{parent_code}.createEmptyMovieClip({name_code}, {parent_code}.getNextHighestDepth())"
                        );
                        if first_decl {
                            lines.push(format!("{pad}var {vname}:MovieClip = {rhs};"));
                        } else {
                            lines.push(format!("{pad}{vname} = {rhs};"));
                        }
                    }
                }
                continue;
            }

            let rendered = self.emit_stmt(stmt);
            if !rendered.trim().is_empty() {
                lines.push(rendered);
            }
        }
        lines.join("\n")
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> String {
        let offset = match stmt {
            Stmt::Located(off, _) => *off,
            _ => 0,
        };
        let pad = self.pad();
        match stmt.unlocated() {
            Stmt::Located(_, inner) => self.emit_stmt(inner),
            Stmt::Empty => String::new(),
            Stmt::DefaultXmlNamespace(e) => {
                let raw = super::escape_block_comment_body(&self.approx_source_expr(e));
                self.record_issue(
                    ConversionIssueKind::ManualAttention,
                    offset,
                    "E4X default xml namespace is not supported in ActionScript 2.0.",
                );
                format!(
                    "{pad}/* FIXME [NeoFlash Convert]: default xml namespace is not supported in AS2: {raw} */"
                )
            }
            Stmt::Var(vars) => {
                let mut out_lines = Vec::new();
                for (name, ty_opt, val_opt) in vars {
                    // AS3 `var chime:Sound = new Sound(new URLRequest(url));` -> AS2 `new Sound(this)` + `loadSound`
                    if let Some(val) = val_opt
                        && let Some((ctor_short, cargs, _)) = match_new_display_ctor_with_args(val)
                        && ctor_short == "Sound"
                    {
                        let first_decl = self.mark_declared(name);
                        self.env
                            .define(name.clone(), HirType::Class("Sound".into()));
                        if first_decl {
                            out_lines.push(format!("{pad}var {name}:Sound = new Sound(this);"));
                        } else {
                            out_lines.push(format!("{pad}{name} = new Sound(this);"));
                        }
                        if let Some(req_arg) = cargs.first() {
                            let url = self.unwrap_url_request_expr(req_arg, offset);
                            out_lines.push(format!("{pad}{name}.loadSound({url}, false);"));
                        }
                        continue;
                    }
                    // AS3 `var channel:SoundChannel = chime.play(ms, loops, new SoundTransform(vol, pan));`
                    if let Some(Expr::Call(callee, cargs, _)) = val_opt
                        && let Expr::Member(snd_base, m) = callee.as_ref()
                        && m == "play"
                        && (ty_opt
                            .as_deref()
                            .is_some_and(|t| short_type_name(t) == "SoundChannel")
                            || matches!(
                                self.env.infer_expr(snd_base, self.stage),
                                HirType::Class(ref c) if short_type_name(c) == "Sound"
                            ))
                    {
                        let snd_code = self.emit_expr_with_offset(snd_base, offset);
                        if let Some(st_arg) = cargs.get(2)
                            && let Some(("SoundTransform", st_args, _)) =
                                match_new_display_ctor_with_args(st_arg)
                            && let Some(vol_arg) = st_args.first()
                        {
                            let vol100 = fold_01_to_100(vol_arg).unwrap_or_else(|| {
                                let vc = self.emit_expr_with_offset(vol_arg, offset);
                                format!("({vc}) * 100")
                            });
                            out_lines.push(format!("{pad}{snd_code}.setVolume({vol100});"));
                        }
                        let sec_code = match cargs.first() {
                            Some(ms_arg) => {
                                if let Some(ms) = extract_numeric_literal(ms_arg) {
                                    format_clean_number(ms / 1000.0, false)
                                } else {
                                    let mc = self.emit_expr_with_offset(ms_arg, offset);
                                    format!("({mc}) / 1000")
                                }
                            }
                            None => "0".into(),
                        };
                        let loops_code = cargs
                            .get(1)
                            .map(|l| self.emit_expr_with_offset(l, offset))
                            .unwrap_or_else(|| "1".into());
                        out_lines.push(format!("{pad}{snd_code}.start({sec_code}, {loops_code});"));
                        let first_decl = self.mark_declared(name);
                        self.env.define(name.clone(), HirType::Object);
                        if first_decl {
                            out_lines.push(format!("{pad}var {name}:Object = {snd_code};"));
                        } else {
                            out_lines.push(format!("{pad}{name} = {snd_code};"));
                        }
                        continue;
                    }

                    // Check `var code:uint = event.keyCode` inside a key listener
                    let hir_ty = ty_opt
                        .as_deref()
                        .map(HirType::from_annotation)
                        .or_else(|| val_opt.as_ref().map(|e| self.env.infer_expr(e, self.stage)))
                        .unwrap_or(HirType::Unknown);
                    let as2_ty = match ty_opt {
                        Some(raw) => self.map_type_to_as2(raw, false, offset),
                        None => hir_ty.to_as2_annotation(),
                    };
                    let first_decl = self.mark_declared(name);
                    self.env.define(name.clone(), hir_ty);

                    if let Some(val) = val_opt {
                        let vc = self.emit_expr_with_offset(val, offset);
                        if first_decl {
                            out_lines.push(format!("{pad}var {name}:{as2_ty} = {vc};"));
                        } else {
                            out_lines.push(format!("{pad}{name} = {vc};"));
                        }
                    } else if first_decl {
                        out_lines.push(format!("{pad}var {name}:{as2_ty};"));
                    }
                }
                out_lines.join("\n")
            }
            Stmt::Function(f) => self.emit_function_decl(f, offset),
            Stmt::Block(body) => {
                self.indent += 1;
                let inner = self.emit_stmt_list(body);
                self.indent -= 1;
                format!("{pad}{{\n{inner}\n{pad}}}")
            }
            Stmt::If(cond, yes, no) => {
                // Unwrap `if (stage != null) { ... }` since global `Stage` is always present in AS2!
                if is_stage_non_null_check(cond) {
                    return match yes.unlocated() {
                        Stmt::Block(stmts) => self.emit_stmt_list(stmts),
                        _ => self.emit_stmt(yes),
                    };
                }
                self.emit_if(cond, yes, no.as_deref(), offset)
            }
            Stmt::While(cond, body) => {
                let lbl = self.pending_label.take();
                self.breakable_stack.push(BreakableScope {
                    label: lbl,
                    kind: BreakableKind::Loop,
                    brk_flag: None,
                    cnt_flag: None,
                });
                let c = self.emit_expr_with_offset(cond, offset);
                let b = self.emit_block_body(body);
                let popped = self.breakable_stack.pop().unwrap();
                self.finalize_breakable_stmt(format!("{pad}while ({c}) {b}"), popped)
            }
            Stmt::DoWhile(body, cond) => {
                let lbl = self.pending_label.take();
                self.breakable_stack.push(BreakableScope {
                    label: lbl,
                    kind: BreakableKind::Loop,
                    brk_flag: None,
                    cnt_flag: None,
                });
                let b = self.emit_block_body(body);
                let c = self.emit_expr_with_offset(cond, offset);
                let popped = self.breakable_stack.pop().unwrap();
                self.finalize_breakable_stmt(format!("{pad}do {b} while ({c});"), popped)
            }
            Stmt::For(init, cond, upd, body) => {
                let lbl = self.pending_label.take();
                let mut pre_lines = Vec::new();
                let init_str = match init.unlocated() {
                    Stmt::Empty => String::new(),
                    Stmt::Var(vars) => self.emit_for_var_init(vars, offset, &pad, &mut pre_lines),
                    Stmt::Expr(e) => self.emit_expr_with_offset(e, offset),
                    _ => String::new(),
                };
                self.breakable_stack.push(BreakableScope {
                    label: lbl,
                    kind: BreakableKind::Loop,
                    brk_flag: None,
                    cnt_flag: None,
                });
                let cond_str = cond
                    .as_ref()
                    .map(|e| self.emit_expr_with_offset(e, offset))
                    .unwrap_or_default();
                let upd_str = upd
                    .as_ref()
                    .map(|e| self.emit_expr_with_offset(e, offset))
                    .unwrap_or_default();
                let b = self.emit_block_body(body);
                let popped = self.breakable_stack.pop().unwrap();
                let loop_stmt = format!("{pad}for ({init_str}; {cond_str}; {upd_str}) {b}");
                let finalized = self.finalize_breakable_stmt(loop_stmt, popped);
                if pre_lines.is_empty() {
                    finalized
                } else {
                    pre_lines.push(finalized);
                    pre_lines.join("\n")
                }
            }
            Stmt::ForIn(init, coll, each, body) => {
                let lbl = self.pending_label.take();
                if *each {
                    self.record_issue(
                        ConversionIssueKind::Approximated,
                        offset,
                        "Lowered AS3 'for each..in' loop to AS2 key iteration.",
                    );
                    let coll_var = self.next_helper("eachColl");
                    let key_var = self.next_helper("eachKey");
                    let coll_code = self.emit_expr_with_offset(coll, offset);
                    let _ = self.mark_declared(&coll_var);
                    let _ = self.mark_declared(&key_var);
                    let assign_line = match init.unlocated() {
                        Stmt::Var(vars) if !vars.is_empty() => {
                            let vname = &vars[0].0;
                            let vty = vars[0]
                                .1
                                .as_deref()
                                .map(|t| self.map_type_to_as2(t, false, offset))
                                .unwrap_or_else(|| "Object".into());
                            let first_decl = self.mark_declared(vname);
                            self.env.define(vname.clone(), HirType::Object);
                            if first_decl {
                                format!("var {vname}:{vty} = {coll_var}[{key_var}];")
                            } else {
                                format!("{vname} = {coll_var}[{key_var}];")
                            }
                        }
                        Stmt::Expr(e) => {
                            let ec = self.emit_expr_with_offset(e, offset);
                            format!("{ec} = {coll_var}[{key_var}];")
                        }
                        _ => String::new(),
                    };
                    self.breakable_stack.push(BreakableScope {
                        label: lbl,
                        kind: BreakableKind::Loop,
                        brk_flag: None,
                        cnt_flag: None,
                    });
                    self.indent += 1;
                    let inner_pad = self.pad();
                    let inner_body = match body.unlocated() {
                        Stmt::Block(stmts) => self.emit_stmt_list(stmts),
                        _ => self.emit_stmt(body),
                    };
                    self.indent -= 1;
                    let popped = self.breakable_stack.pop().unwrap();
                    let loop_code = format!(
                        "{pad}var {coll_var}:Object = {coll_code};\n{pad}for (var {key_var}:String in {coll_var}) {{\n{inner_pad}{assign_line}\n{inner_body}\n{pad}}}"
                    );
                    return self.finalize_breakable_stmt(loop_code, popped);
                }

                let init_str = match init.unlocated() {
                    Stmt::Var(vars) if !vars.is_empty() => {
                        let vname = &vars[0].0;
                        let vty = vars[0]
                            .1
                            .as_deref()
                            .map(|t| self.map_type_to_as2(t, false, offset))
                            .unwrap_or_else(|| "String".into());
                        let first_decl = self.mark_declared(vname);
                        self.env.define(vname.clone(), HirType::String);
                        if first_decl {
                            format!("var {vname}:{vty}")
                        } else {
                            vname.clone()
                        }
                    }
                    Stmt::Expr(e) => self.emit_expr_with_offset(e, offset),
                    _ => "var _k:String".into(),
                };
                let coll_str = self.emit_expr_with_offset(coll, offset);
                self.breakable_stack.push(BreakableScope {
                    label: lbl,
                    kind: BreakableKind::Loop,
                    brk_flag: None,
                    cnt_flag: None,
                });
                let b = self.emit_block_body(body);
                let popped = self.breakable_stack.pop().unwrap();
                self.finalize_breakable_stmt(
                    format!("{pad}for ({init_str} in {coll_str}) {b}"),
                    popped,
                )
            }
            Stmt::Switch(disc, cases) => {
                let lbl = self.pending_label.take();
                self.breakable_stack.push(BreakableScope {
                    label: lbl,
                    kind: BreakableKind::Switch,
                    brk_flag: None,
                    cnt_flag: None,
                });
                let d = self.emit_expr_with_offset(disc, offset);
                let mut out = format!("{pad}switch ({d}) {{\n");
                self.indent += 1;
                let case_pad = self.pad();
                for Case { test, body } in cases {
                    match test {
                        Some(t) => {
                            let tc = self.emit_expr_with_offset(t, offset);
                            out.push_str(&format!("{case_pad}case {tc}:\n"));
                        }
                        None => out.push_str(&format!("{case_pad}default:\n")),
                    }
                    self.indent += 1;
                    let b = self.emit_stmt_list(body);
                    if !b.trim().is_empty() {
                        out.push_str(&b);
                        out.push('\n');
                    }
                    self.indent -= 1;
                }
                self.indent -= 1;
                out.push_str(&format!("{pad}}}"));
                let popped = self.breakable_stack.pop().unwrap();
                self.finalize_breakable_stmt(out, popped)
            }
            Stmt::Break(label_opt) => self.emit_break_stmt(label_opt.as_deref(), offset),
            Stmt::Continue(label_opt) => self.emit_continue_stmt(label_opt.as_deref(), offset),
            Stmt::Label(lbl, body) => {
                self.record_issue(
                    ConversionIssueKind::Approximated,
                    offset,
                    format!("Lowered AS3 label '{lbl}' to AS2 control flow."),
                );
                let inner_unloc = body.unlocated();
                if matches!(
                    inner_unloc,
                    Stmt::While(_, _)
                        | Stmt::DoWhile(_, _)
                        | Stmt::For(_, _, _, _)
                        | Stmt::ForIn(_, _, _, _)
                        | Stmt::Switch(_, _)
                ) {
                    self.pending_label = Some(lbl.clone());
                    self.emit_stmt(body)
                } else {
                    self.breakable_stack.push(BreakableScope {
                        label: Some(lbl.clone()),
                        kind: BreakableKind::LabelledBlock,
                        brk_flag: None,
                        cnt_flag: None,
                    });
                    let blk = self.emit_block_body(body);
                    let popped = self.breakable_stack.pop().unwrap();
                    self.finalize_breakable_stmt(format!("{pad}do {blk} while (false);"), popped)
                }
            }
            Stmt::Throw(e) => {
                let ec = self.emit_expr_with_offset(e, offset);
                format!("{pad}throw {ec};")
            }
            Stmt::Try(body, catches, fin) => {
                self.indent += 1;
                let b = self.emit_stmt_list(body);
                self.indent -= 1;
                let mut out = format!("{pad}try {{\n{b}\n{pad}}}");
                if !catches.is_empty() {
                    let err_param = self.next_helper("nfErr");
                    let single_catch_all = catches.len() == 1
                        && catches[0]
                            .ty
                            .as_deref()
                            .is_none_or(|t| matches!(t.trim(), "*" | "Object"));
                    self.indent += 1;
                    let cpad = self.pad();
                    if single_catch_all {
                        let first_catch = &catches[0];
                        let cname = &first_catch.name;
                        let first_decl = self.mark_declared(cname);
                        let bind_line = if first_decl {
                            format!("{cpad}var {cname}:Object = {err_param};")
                        } else {
                            format!("{cpad}{cname} = {err_param};")
                        };
                        self.env.push_scope();
                        self.env.define(cname.clone(), HirType::Object);
                        let cb = self.emit_stmt_list(&first_catch.body);
                        self.env.pop_scope();
                        self.indent -= 1;
                        if cb.trim().is_empty() {
                            out.push_str(&format!(" catch ({err_param}) {{\n{bind_line}\n{pad}}}"));
                        } else {
                            out.push_str(&format!(
                                " catch ({err_param}) {{\n{bind_line}\n{cb}\n{pad}}}"
                            ));
                        }
                    } else {
                        let mut chain = String::new();
                        let mut saw_catch_all = false;
                        for (idx, c) in catches.iter().enumerate() {
                            if saw_catch_all {
                                break;
                            }
                            let guard_opt = c.ty.as_deref().and_then(|t| {
                                self.emit_as2_catch_type_guard(&err_param, t, c.offset)
                            });
                            let cname = &c.name;
                            let first_decl = self.mark_declared(cname);
                            self.indent += 1;
                            let bpad = self.pad();
                            let bind_line = if first_decl {
                                format!("{bpad}var {cname}:Object = {err_param};")
                            } else {
                                format!("{bpad}{cname} = {err_param};")
                            };
                            self.env.push_scope();
                            self.env.define(cname.clone(), HirType::Object);
                            let cb = self.emit_stmt_list(&c.body);
                            self.env.pop_scope();
                            self.indent -= 1;
                            let inner_block = if cb.trim().is_empty() {
                                bind_line
                            } else {
                                format!("{bind_line}\n{cb}")
                            };
                            match (idx, guard_opt) {
                                (0, Some(g)) => {
                                    chain.push_str(&format!(
                                        "{cpad}if ({g}) {{\n{inner_block}\n{cpad}}}"
                                    ));
                                }
                                (_, Some(g)) => {
                                    chain.push_str(&format!(
                                        " else if ({g}) {{\n{inner_block}\n{cpad}}}"
                                    ));
                                }
                                (0, None) => {
                                    saw_catch_all = true;
                                    chain.push_str(&format!("{cpad}{{\n{inner_block}\n{cpad}}}"));
                                }
                                (_, None) => {
                                    saw_catch_all = true;
                                    chain.push_str(&format!(" else {{\n{inner_block}\n{cpad}}}"));
                                }
                            }
                        }
                        if !saw_catch_all {
                            self.indent += 1;
                            let rpad = self.pad();
                            self.indent -= 1;
                            chain
                                .push_str(&format!(" else {{\n{rpad}throw {err_param};\n{cpad}}}"));
                        }
                        self.indent -= 1;
                        out.push_str(&format!(" catch ({err_param}) {{\n{chain}\n{pad}}}"));
                    }
                }
                if let Some(fin_stmts) = fin {
                    self.indent += 1;
                    let fb = self.emit_stmt_list(fin_stmts);
                    self.indent -= 1;
                    out.push_str(&format!(" finally {{\n{fb}\n{pad}}}"));
                }
                out
            }
            Stmt::Return(val, _) => match val {
                Some(e) => {
                    let ec = self.emit_expr_with_offset(e, offset);
                    format!("{pad}return {ec};")
                }
                None => format!("{pad}return;"),
            },
            Stmt::With(target, body, _) => {
                let t = self.emit_expr_with_offset(target, offset);
                let b = self.emit_block_body(body);
                format!("{pad}with ({t}) {b}")
            }
            Stmt::TellTarget(target, body, _) => {
                let t = self.emit_expr_with_offset(target, offset);
                let b = self.emit_block_body(body);
                format!("{pad}with ({t}) {b}")
            }
            Stmt::IfFrameLoaded(args, body) => {
                let ac = args
                    .iter()
                    .map(|a| self.emit_expr_with_offset(a, offset))
                    .collect::<Vec<_>>()
                    .join(", ");
                let b = self.emit_block_body(body);
                format!("{pad}ifFrameLoaded ({ac}) {b}")
            }
            Stmt::InitClip(ord, body, _) => {
                let inner = self.emit_stmt_list(body);
                match ord {
                    Some(n) => format!("{pad}#initclip {n}\n{inner}\n{pad}#endinitclip"),
                    None => format!("{pad}#initclip\n{inner}\n{pad}#endinitclip"),
                }
            }
            Stmt::LegacyEvent(trigs, func) => {
                let head_parts: Vec<String> = trigs
                    .iter()
                    .map(|t| {
                        if let Some(kp) = &t.key_press {
                            format!("keyPress {kp:?}")
                        } else {
                            t.event.to_owned()
                        }
                    })
                    .collect();
                let kw = if trigs.first().is_some_and(|t| t.clip_event) {
                    "onClipEvent"
                } else {
                    "on"
                };
                self.indent += 1;
                let inner = self.emit_stmt_list(&func.body);
                self.indent -= 1;
                format!("{pad}{kw}({}) {{\n{inner}\n{pad}}}", head_parts.join(", "))
            }
            Stmt::Expr(expr) => self.emit_expr_stmt(expr, offset),
        }
    }

    fn emit_for_var_init(
        &mut self,
        vars: &[(String, Option<String>, Option<Expr>)],
        offset: usize,
        pad: &str,
        pre_lines: &mut Vec<String>,
    ) -> String {
        if vars.is_empty() {
            return String::new();
        }
        let any_already = vars
            .iter()
            .any(|(name, _, _)| self.is_declared_in_current_fn(name));
        let mut decl_parts = Vec::new();
        let mut assign_parts = Vec::new();
        for (name, ty_opt, val_opt) in vars {
            let hir_ty = ty_opt
                .as_deref()
                .map(HirType::from_annotation)
                .or_else(|| val_opt.as_ref().map(|e| self.env.infer_expr(e, self.stage)))
                .unwrap_or(HirType::Unknown);
            let as2_ty = match ty_opt {
                Some(raw) => self.map_type_to_as2(raw, false, offset),
                None => hir_ty.to_as2_annotation(),
            };
            let first_decl = self.mark_declared(name);
            self.env.define(name.clone(), hir_ty);
            if any_already {
                if first_decl {
                    pre_lines.push(format!("{pad}var {name}:{as2_ty};"));
                }
                if let Some(val) = val_opt {
                    let vc = self.emit_expr_with_offset(val, offset);
                    assign_parts.push(format!("{name} = {vc}"));
                }
            } else if let Some(val) = val_opt {
                let vc = self.emit_expr_with_offset(val, offset);
                decl_parts.push(format!("{name}:{as2_ty} = {vc}"));
            } else {
                decl_parts.push(format!("{name}:{as2_ty}"));
            }
        }
        if any_already {
            assign_parts.join(", ")
        } else {
            format!("var {}", decl_parts.join(", "))
        }
    }

    fn finalize_breakable_stmt(&mut self, stmt_code: String, popped: BreakableScope) -> String {
        let pad = self.pad();
        let mut out_parts = Vec::new();
        if let Some(bf) = &popped.brk_flag {
            if self.mark_declared(bf) {
                out_parts.push(format!("{pad}var {bf}:Boolean = false;"));
            } else {
                out_parts.push(format!("{pad}{bf} = false;"));
            }
        }
        if let Some(cf) = &popped.cnt_flag {
            if self.mark_declared(cf) {
                out_parts.push(format!("{pad}var {cf}:Boolean = false;"));
            } else {
                out_parts.push(format!("{pad}{cf} = false;"));
            }
        }
        out_parts.push(stmt_code);
        let stack_len = self.breakable_stack.len();
        for anc_idx in 0..stack_len {
            let is_top = anc_idx + 1 == stack_len;
            let has_inner_loop_or_block_above = self.breakable_stack[anc_idx + 1..]
                .iter()
                .any(|e| matches!(e.kind, BreakableKind::Loop | BreakableKind::LabelledBlock));
            let brk_flag = self.breakable_stack[anc_idx].brk_flag.clone();
            let cnt_flag = self.breakable_stack[anc_idx].cnt_flag.clone();
            if let Some(bf) = brk_flag {
                if is_top {
                    out_parts.push(format!(
                        "{pad}if ({bf}) {{\n{pad}    {bf} = false;\n{pad}    break;\n{pad}}}"
                    ));
                } else {
                    out_parts.push(format!("{pad}if ({bf}) {{\n{pad}    break;\n{pad}}}"));
                }
            }
            if let Some(cf) = cnt_flag {
                if !has_inner_loop_or_block_above {
                    out_parts.push(format!(
                        "{pad}if ({cf}) {{\n{pad}    {cf} = false;\n{pad}    continue;\n{pad}}}"
                    ));
                } else {
                    out_parts.push(format!("{pad}if ({cf}) {{\n{pad}    break;\n{pad}}}"));
                }
            }
        }
        out_parts.join("\n")
    }

    fn emit_break_stmt(&mut self, label_opt: Option<&str>, offset: usize) -> String {
        let pad = self.pad();
        let Some(target) = label_opt else {
            return format!("{pad}break;");
        };
        let Some(target_idx) = self
            .breakable_stack
            .iter()
            .rposition(|s| s.label.as_deref() == Some(target))
        else {
            self.record_issue(
                ConversionIssueKind::ManualAttention,
                offset,
                format!("Unresolved break label '{target}' during AS2 conversion."),
            );
            return format!("{pad}break;");
        };
        if target_idx + 1 == self.breakable_stack.len() {
            return format!("{pad}break;");
        }
        let flag = if let Some(existing) = &self.breakable_stack[target_idx].brk_flag {
            existing.clone()
        } else {
            let fresh = self.next_helper(&format!("brk_{}", sanitize_ident_part(target)));
            self.breakable_stack[target_idx].brk_flag = Some(fresh.clone());
            fresh
        };
        format!("{pad}{flag} = true;\n{pad}break;")
    }

    fn emit_continue_stmt(&mut self, label_opt: Option<&str>, offset: usize) -> String {
        let pad = self.pad();
        let target_idx_opt = match label_opt {
            Some(target) => self
                .breakable_stack
                .iter()
                .rposition(|s| s.label.as_deref() == Some(target) && s.kind == BreakableKind::Loop),
            None => self
                .breakable_stack
                .iter()
                .rposition(|s| s.kind == BreakableKind::Loop),
        };
        let Some(target_idx) = target_idx_opt else {
            if let Some(target) = label_opt {
                self.record_issue(
                    ConversionIssueKind::ManualAttention,
                    offset,
                    format!("Unresolved continue label '{target}' during AS2 conversion."),
                );
            }
            return format!("{pad}continue;");
        };
        let crosses_loop_or_block = self.breakable_stack[target_idx + 1..]
            .iter()
            .any(|s| matches!(s.kind, BreakableKind::Loop | BreakableKind::LabelledBlock));
        if !crosses_loop_or_block {
            return format!("{pad}continue;");
        }
        let suffix = label_opt.map_or_else(|| "loop".to_owned(), sanitize_ident_part);
        let flag = if let Some(existing) = &self.breakable_stack[target_idx].cnt_flag {
            existing.clone()
        } else {
            let fresh = self.next_helper(&format!("cnt_{suffix}"));
            self.breakable_stack[target_idx].cnt_flag = Some(fresh.clone());
            fresh
        };
        format!("{pad}{flag} = true;\n{pad}break;")
    }

    fn emit_as2_catch_type_guard(
        &mut self,
        err_var: &str,
        raw_ty: &str,
        offset: usize,
    ) -> Option<String> {
        let trimmed = raw_ty.trim();
        if matches!(trimmed, "" | "*" | "Object") {
            return None;
        }
        let short = short_type_name(trimmed);
        match short {
            "String" => Some(format!(
                "(typeof {err_var} == \"string\" || ({err_var} instanceof String))"
            )),
            "Boolean" => Some(format!(
                "(typeof {err_var} == \"boolean\" || ({err_var} instanceof Boolean))"
            )),
            "int" => Some(format!(
                "(typeof {err_var} == \"number\" && (({err_var} | 0) == {err_var}))"
            )),
            "uint" => Some(format!(
                "(typeof {err_var} == \"number\" && (({err_var} >>> 0) == {err_var}))"
            )),
            "Number" => Some(format!(
                "(typeof {err_var} == \"number\" || ({err_var} instanceof Number))"
            )),
            "Function" => Some(format!("(typeof {err_var} == \"function\")")),
            "Array" => Some(format!("({err_var} instanceof Array)")),
            "Error" | "TypeError" | "RangeError" | "ReferenceError" | "SyntaxError"
            | "EvalError" | "URIError" | "ArgumentError" | "DefinitionError" | "SecurityError"
            | "VerifyError" => Some(format!("({err_var} instanceof {short})")),
            "IOError"
            | "EOFError"
            | "MemoryError"
            | "IllegalOperationError"
            | "StackOverflowError"
            | "InvalidSWFError"
            | "ScriptTimeoutError" => {
                self.record_issue(
                    ConversionIssueKind::Approximated,
                    offset,
                    format!(
                        "AS3 '{trimmed}' has no distinct AVM1 constructor; matched via Error.name == '{short}' in AS2 catch."
                    ),
                );
                Some(format!(
                    "(({err_var} instanceof Error) && {err_var}.name == \"{short}\")"
                ))
            }
            _ if trimmed.starts_with("Vector.<") => {
                self.record_issue(
                    ConversionIssueKind::Approximated,
                    offset,
                    format!("Approximated AS3 catch type '{trimmed}' as AS2 'Array'."),
                );
                Some(format!("({err_var} instanceof Array)"))
            }
            _ => {
                let mapped = self.map_type_to_as2(trimmed, false, offset);
                if mapped == "Object" {
                    self.record_issue(
                        ConversionIssueKind::Approximated,
                        offset,
                        format!(
                            "AS3 catch type '{trimmed}' has no direct AS2 class; widened to Object check."
                        ),
                    );
                    Some(format!("({err_var} != undefined)"))
                } else {
                    Some(format!("({err_var} instanceof {mapped})"))
                }
            }
        }
    }

    fn emit_block_body(&mut self, stmt: &Stmt) -> String {
        let pad = self.pad();
        match stmt.unlocated() {
            Stmt::Block(stmts) => {
                self.indent += 1;
                let inner = self.emit_stmt_list(stmts);
                self.indent -= 1;
                format!("{{\n{inner}\n{pad}}}")
            }
            _ => {
                self.indent += 1;
                let inner = self.emit_stmt(stmt);
                self.indent -= 1;
                format!("{{\n{inner}\n{pad}}}")
            }
        }
    }

    fn emit_if(&mut self, cond: &Expr, yes: &Stmt, no: Option<&Stmt>, offset: usize) -> String {
        let pad = self.pad();
        let c = self.emit_expr_with_offset(cond, offset);
        let yes_block = self.emit_block_body(yes);
        let mut out = format!("{pad}if ({c}) {yes_block}");
        if let Some(alt) = no {
            match alt.unlocated() {
                Stmt::If(nc, ny, nn) if !is_stage_non_null_check(nc) => {
                    let rest = self.emit_if(nc, ny, nn.as_deref(), offset);
                    out.push_str(" else ");
                    out.push_str(rest.trim_start());
                }
                _ => {
                    let no_block = self.emit_block_body(alt);
                    out.push_str(&format!(" else {no_block}"));
                }
            }
        }
        out
    }

    fn infer_as2_return_type(&mut self, f: &Function, offset: usize) -> String {
        if let Some(r) = &f.returns {
            self.map_type_to_as2(r, true, offset)
        } else if stmts_return_value(&f.body) {
            "Object".into()
        } else {
            "Void".into()
        }
    }

    fn emit_function_decl(&mut self, f: &Function, offset: usize) -> String {
        let pad = self.pad();
        let name = f.name.as_deref().unwrap_or("_anon");
        let is_key_fn = self.key_handler_fns.contains(name);
        let prev_key_param = if is_key_fn {
            f.params.first().map(|(pname, _)| pname.clone())
        } else {
            None
        };
        let saved_kp = self.in_key_handler_param.clone();
        if prev_key_param.is_some() {
            self.in_key_handler_param = prev_key_param;
        }

        let ret_as2 = self.infer_as2_return_type(f, offset);

        self.push_fn_scope();
        let mut params_out = Vec::new();
        let mut default_inits = Vec::new();
        for (i, (pname, pty)) in f.params.iter().enumerate() {
            let mapped = pty
                .as_deref()
                .map(|t| self.map_type_to_as2(t, false, offset))
                .unwrap_or_else(|| "Object".into());
            self.mark_declared(pname);
            self.env
                .define(pname.clone(), HirType::from_annotation(&mapped));
            params_out.push(format!("{pname}:{mapped}"));
            if let Some(Some(def_expr)) = f.defaults.get(i) {
                let dc = self.emit_expr_with_offset(def_expr, offset);
                default_inits.push(format!("if ({pname} === undefined) {{ {pname} = {dc}; }}"));
            }
        }
        if let Some(rest) = &f.rest {
            self.mark_declared(rest);
            self.env.define(rest.clone(), HirType::Array);
            default_inits.push(format!(
                "var {rest}:Array = arguments.slice({});",
                f.params.len()
            ));
        }

        self.indent += 1;
        let inner_pad = self.pad();
        let mut body_parts: Vec<String> = default_inits
            .into_iter()
            .map(|l| format!("{inner_pad}{l}"))
            .collect();
        let body_str = self.emit_stmt_list(&f.body);
        if !body_str.trim().is_empty() {
            body_parts.push(body_str);
        }
        self.indent -= 1;
        self.pop_fn_scope();
        self.in_key_handler_param = saved_kp;

        format!(
            "{pad}function {name}({}):{ret_as2} {{\n{}\n{pad}}}",
            params_out.join(", "),
            body_parts.join("\n")
        )
    }

    fn emit_expr_stmt(&mut self, expr: &Expr, offset: usize) -> String {
        let pad = self.pad();

        // 1. `stage.focus = target;` -> `Selection.setFocus(target);` and AS3 property lowerings
        if let Expr::Assign(op, lhs, rhs) = expr
            && op == "="
            && let Expr::Member(base, prop) = lhs.as_ref()
        {
            if is_stage_expr(base) {
                if prop == "focus" {
                    let rc = self.emit_expr_with_offset(rhs, offset);
                    return format!("{pad}Selection.setFocus({rc});");
                }
                if matches!(prop.as_str(), "scaleMode" | "align" | "displayState") {
                    let rc = self.emit_expr_with_offset(rhs, offset);
                    return format!("{pad}Stage.{prop} = {rc};");
                }
            }
            if prop == "defaultTextFormat" {
                let recv = self.emit_expr_with_offset(base, offset);
                let rc = self.emit_expr_with_offset(rhs, offset);
                return format!("{pad}{recv}.setNewTextFormat({rc});");
            }
            if prop == "htmlText" {
                let recv = self.emit_expr_with_offset(base, offset);
                let rc = self.emit_expr_with_offset(rhs, offset);
                return format!("{pad}{recv}.html = true;\n{pad}{recv}.htmlText = {rc};");
            }
            if prop == "buttonMode" {
                let recv = self.emit_expr_with_offset(base, offset);
                let rc = self.emit_expr_with_offset(rhs, offset);
                return format!("{pad}{recv}.useHandCursor = {rc};");
            }
            if prop == "client"
                && let Expr::Object(props) = rhs.as_ref()
            {
                let recv = self.emit_expr_with_offset(base, offset);
                let mut cb_lines = Vec::new();
                for (PropertyKey { name, .. }, val) in props {
                    let vc = self.emit_expr_with_offset(val, offset);
                    cb_lines.push(format!("{pad}{recv}.{name} = {vc};"));
                }
                return cb_lines.join("\n");
            }
        }

        if let Expr::Call(callee, args, call_off) = expr {
            // 2. `mc.graphics.drawRect(x, y, w, h)` & `mc.graphics.drawCircle(cx, cy, r)`
            if let Some((clip_expr, g_method)) = match_graphics_method(callee) {
                if g_method == "drawRect" && args.len() >= 4 {
                    return self.emit_draw_rect(&clip_expr, args, *call_off);
                }
                if g_method == "drawCircle" && args.len() >= 3 {
                    return self.emit_draw_circle(&clip_expr, args, *call_off);
                }
            }

            // 3. `addEventListener` / `removeEventListener`
            if let Some((recv_expr, is_remove)) = match_event_listener_call(callee)
                && args.len() >= 2
            {
                return self
                    .emit_as2_event_listener(&recv_expr, is_remove, &args[0], &args[1], *call_off);
            }

            // 4. `removeChild(c)` -> `c.removeMovieClip()`
            if let Some(_parent) = match_remove_child_call(callee)
                && let Some(child_arg) = args.first()
            {
                let cc = self.emit_expr_with_offset(child_arg, *call_off);
                return format!("{pad}{cc}.removeMovieClip();");
            }

            // 5. Staged / non-inlined `addChild(c)` / `parent.addChild(c)` -> attach in exact execution order!
            if let Some(parent_expr) = match_add_child_call(callee)
                && let Some(child_arg) = args.first()
            {
                return self.emit_add_child_stmt(&parent_expr, child_arg, *call_off);
            }
        }

        let code = self.emit_expr_with_offset(expr, offset);
        format!("{pad}{code};")
    }

    fn emit_add_child_stmt(
        &mut self,
        parent_expr: &Expr,
        child_arg: &Expr,
        offset: usize,
    ) -> String {
        let pad = self.pad();
        self.needs_staged_display_shim = true;
        let pfx = self.helper_call_prefix.clone();
        let parent_code = self.emit_expr_with_offset(parent_expr, offset);
        let safe_rebind = matches!(child_arg, Expr::Name(_))
            || matches!(child_arg, Expr::Member(b, _) if is_atomic_expr(b));
        if safe_rebind {
            let lhs = self.emit_assign_target(child_arg, offset);
            let val = self.emit_expr_with_offset(child_arg, offset);
            format!("{pad}{lhs} = {pfx}_nfAttach({parent_code}, {val});")
        } else {
            let val = self.emit_expr_with_offset(child_arg, offset);
            format!("{pad}{pfx}_nfAttach({parent_code}, {val});")
        }
    }

    fn emit_draw_rect(&mut self, clip_expr: &Expr, args: &[Expr], offset: usize) -> String {
        let pad = self.pad();
        let recv = self.emit_expr_with_offset(clip_expr, offset);
        let simple = args[..4]
            .iter()
            .all(|a| matches!(a, Expr::Name(_) | Expr::Literal(_)));
        if simple {
            let x = self.emit_expr_with_offset(&args[0], offset);
            let y = self.emit_expr_with_offset(&args[1], offset);
            let w = self.emit_expr_with_offset(&args[2], offset);
            let h = self.emit_expr_with_offset(&args[3], offset);
            [
                format!("{pad}{recv}.moveTo({x}, {y});"),
                format!("{pad}{recv}.lineTo({x} + {w}, {y});"),
                format!("{pad}{recv}.lineTo({x} + {w}, {y} + {h});"),
                format!("{pad}{recv}.lineTo({x}, {y} + {h});"),
                format!("{pad}{recv}.lineTo({x}, {y});"),
            ]
            .join("\n")
        } else {
            let rx = self.next_helper("rx");
            let ry = self.next_helper("ry");
            let rw = self.next_helper("rw");
            let rh = self.next_helper("rh");
            let _ = self.mark_declared(&rx);
            let _ = self.mark_declared(&ry);
            let _ = self.mark_declared(&rw);
            let _ = self.mark_declared(&rh);
            let x = self.emit_expr_with_offset(&args[0], offset);
            let y = self.emit_expr_with_offset(&args[1], offset);
            let w = self.emit_expr_with_offset(&args[2], offset);
            let h = self.emit_expr_with_offset(&args[3], offset);
            [
                format!("{pad}var {rx}:Number = {x};"),
                format!("{pad}var {ry}:Number = {y};"),
                format!("{pad}var {rw}:Number = {w};"),
                format!("{pad}var {rh}:Number = {h};"),
                format!("{pad}{recv}.moveTo({rx}, {ry});"),
                format!("{pad}{recv}.lineTo({rx} + {rw}, {ry});"),
                format!("{pad}{recv}.lineTo({rx} + {rw}, {ry} + {rh});"),
                format!("{pad}{recv}.lineTo({rx}, {ry} + {rh});"),
                format!("{pad}{recv}.lineTo({rx}, {ry});"),
            ]
            .join("\n")
        }
    }

    fn emit_draw_circle(&mut self, clip_expr: &Expr, args: &[Expr], offset: usize) -> String {
        let pad = self.pad();
        let recv = self.emit_expr_with_offset(clip_expr, offset);
        let cx = self.next_helper("cx");
        let cy = self.next_helper("cy");
        let cr = self.next_helper("cr");
        let c1 = self.next_helper("c1");
        let c2 = self.next_helper("c2");
        for v in [&cx, &cy, &cr, &c1, &c2] {
            let _ = self.mark_declared(v);
        }
        let x_expr = self.emit_expr_with_offset(&args[0], offset);
        let y_expr = self.emit_expr_with_offset(&args[1], offset);
        let r_expr = self.emit_expr_with_offset(&args[2], offset);
        [
            format!("{pad}var {cx}:Number = {x_expr};"),
            format!("{pad}var {cy}:Number = {y_expr};"),
            format!("{pad}var {cr}:Number = {r_expr};"),
            format!("{pad}var {c1}:Number = {cr} * 0.41421356;"),
            format!("{pad}var {c2}:Number = {cr} * 0.70710678;"),
            format!("{pad}{recv}.moveTo({cx} + {cr}, {cy});"),
            format!("{pad}{recv}.curveTo({cx} + {cr}, {cy} + {c1}, {cx} + {c2}, {cy} + {c2});"),
            format!("{pad}{recv}.curveTo({cx} + {c1}, {cy} + {cr}, {cx}, {cy} + {cr});"),
            format!("{pad}{recv}.curveTo({cx} - {c1}, {cy} + {cr}, {cx} - {c2}, {cy} + {c2});"),
            format!("{pad}{recv}.curveTo({cx} - {cr}, {cy} + {c1}, {cx} - {cr}, {cy});"),
            format!("{pad}{recv}.curveTo({cx} - {cr}, {cy} - {c1}, {cx} - {c2}, {cy} - {c2});"),
            format!("{pad}{recv}.curveTo({cx} - {c1}, {cy} - {cr}, {cx}, {cy} - {cr});"),
            format!("{pad}{recv}.curveTo({cx} + {c1}, {cy} - {cr}, {cx} + {c2}, {cy} - {c2});"),
            format!("{pad}{recv}.curveTo({cx} + {cr}, {cy} - {c1}, {cx} + {cr}, {cy});"),
        ]
        .join("\n")
    }

    fn emit_as2_event_listener(
        &mut self,
        recv_expr: &Expr,
        is_remove: bool,
        ev_arg: &Expr,
        handler_arg: &Expr,
        offset: usize,
    ) -> String {
        let pad = self.pad();
        let ev_kind = classify_as3_event_type(ev_arg);

        if is_remove {
            if let Expr::Member(loader_base, prop) = recv_expr
                && prop == "contentLoaderInfo"
            {
                let loader_code = self.emit_expr_with_offset(loader_base, offset);
                return format!("{pad}delete {loader_code}.__onLoadComplete;");
            }
            let recv = if is_stage_expr(recv_expr) {
                "this".to_owned()
            } else {
                self.emit_expr_with_offset(recv_expr, offset)
            };
            return match ev_kind.as_deref() {
                Some("enterFrame") => format!("{pad}delete {recv}.onEnterFrame;"),
                Some("click") => format!("{pad}delete {recv}.onRelease;"),
                Some("mouseDown") => format!("{pad}delete {recv}.onPress;"),
                Some("mouseUp") => format!("{pad}delete {recv}.onReleaseOutside;"),
                Some("rollOver") => format!("{pad}delete {recv}.onRollOver;"),
                Some("rollOut") => format!("{pad}delete {recv}.onRollOut;"),
                Some("keyDown" | "keyUp" | "resize") => {
                    format!("{pad}/* removed Stage/Key event listener */")
                }
                _ => {
                    self.needs_event_shim = true;
                    let pfx = self.helper_call_prefix.clone();
                    let target_code = if is_stage_expr(recv_expr) {
                        "Stage".to_owned()
                    } else {
                        recv
                    };
                    let ev_code = self.emit_event_type_expr(ev_arg, offset);
                    let fn_code = self.emit_expr_with_offset(handler_arg, offset);
                    format!("{pad}{pfx}_nfRemoveListener({target_code}, {ev_code}, {fn_code});")
                }
            };
        }

        match ev_kind.as_deref() {
            Some("keyDown" | "keyUp") => {
                let self_var = "__self";
                let self_decl = if self.mark_declared(self_var) {
                    format!("{pad}var {self_var}:Object = this;\n")
                } else {
                    String::new()
                };
                let is_down = ev_kind.as_deref() == Some("keyDown");
                let cb_prop = if is_down { "onKeyDown" } else { "onKeyUp" };
                let ev_str = if is_down { "keyDown" } else { "keyUp" };
                let listener_var = self.next_helper("keyListener");
                let _ = self.mark_declared(&listener_var);
                let body = self.emit_as2_listener_invocation(
                    handler_arg,
                    self_var,
                    &format!(
                        "{{type: \"{ev_str}\", keyCode: Key.getCode(), charCode: Key.getAscii()}}"
                    ),
                    true,
                    offset,
                );
                format!(
                    "{self_decl}{pad}var {listener_var}:Object = {{}};\n{pad}{listener_var}.{cb_prop} = function():Void {{\n{body}\n{pad}}};\n{pad}Key.addListener({listener_var});"
                )
            }
            Some("resize") => {
                let self_var = "__self";
                let self_decl = if self.mark_declared(self_var) {
                    format!("{pad}var {self_var}:Object = this;\n")
                } else {
                    String::new()
                };
                let listener_var = self.next_helper("stageListener");
                let _ = self.mark_declared(&listener_var);
                let body = self.emit_as2_listener_invocation(
                    handler_arg,
                    self_var,
                    "{type: \"resize\", target: Stage}",
                    false,
                    offset,
                );
                format!(
                    "{self_decl}{pad}var {listener_var}:Object = {{}};\n{pad}{listener_var}.onResize = function():Void {{\n{body}\n{pad}}};\n{pad}Stage.addListener({listener_var});"
                )
            }
            Some(
                ev @ ("enterFrame" | "click" | "mouseDown" | "mouseUp" | "rollOver" | "rollOut"),
            ) => {
                let self_var = "__self";
                let self_decl = if self.mark_declared(self_var) {
                    format!("{pad}var {self_var}:Object = this;\n")
                } else {
                    String::new()
                };
                let cb_prop = match ev {
                    "enterFrame" => "onEnterFrame",
                    "click" => "onRelease",
                    "mouseDown" => "onPress",
                    "mouseUp" => "onReleaseOutside",
                    "rollOver" => "onRollOver",
                    _ => "onRollOut",
                };
                let recv = if is_stage_expr(recv_expr) {
                    "this".to_owned()
                } else {
                    self.emit_expr_with_offset(recv_expr, offset)
                };
                let body = self.emit_as2_listener_invocation(
                    handler_arg,
                    self_var,
                    &format!("{{type: \"{ev}\", target: {recv}}}"),
                    false,
                    offset,
                );
                format!("{self_decl}{pad}{recv}.{cb_prop} = function():Void {{\n{body}\n{pad}}};")
            }
            _ => {
                // If listening on `loader.contentLoaderInfo`, attach callback onto the loader clip instead of running inline!
                if let Expr::Member(loader_base, prop) = recv_expr
                    && prop == "contentLoaderInfo"
                {
                    let self_var = "__self";
                    let self_decl = if self.mark_declared(self_var) {
                        format!("{pad}var {self_var}:Object = this;\n")
                    } else {
                        String::new()
                    };
                    let loader_code = self.emit_expr_with_offset(loader_base, offset);
                    let body = self.emit_as2_listener_invocation(
                        handler_arg,
                        self_var,
                        "{type: \"complete\", target: this}",
                        false,
                        offset,
                    );
                    return format!(
                        "{self_decl}{pad}{loader_code}.__onLoadComplete = function():Void {{\n{body}\n{pad}}};"
                    );
                }
                self.needs_event_shim = true;
                let pfx = self.helper_call_prefix.clone();
                let ev_code = self.emit_event_type_expr(ev_arg, offset);
                let target_code = if is_stage_expr(recv_expr) {
                    "Stage".to_owned()
                } else {
                    self.emit_expr_with_offset(recv_expr, offset)
                };
                let fn_code = self.emit_expr_with_offset(handler_arg, offset);
                self.record_issue(
                    ConversionIssueKind::Approximated,
                    offset,
                    format!(
                        "Lowered AS3 addEventListener({ev_code}, ...) to an AS2 listener table instead of immediate execution."
                    ),
                );
                format!("{pad}{pfx}_nfAddListener({target_code}, {ev_code}, {fn_code}, this);")
            }
        }
    }

    fn emit_event_type_expr(&mut self, ev_arg: &Expr, offset: usize) -> String {
        if let Some(s) = super::hir::decode_string_literal(ev_arg) {
            return serde_json::to_string(&s).unwrap();
        }
        if let Expr::Member(base, prop) = ev_arg
            && let Expr::Name(cls) = base.as_ref()
            && let Some(ev_name) = map_as3_event_constant(cls, prop)
        {
            return serde_json::to_string(ev_name).unwrap();
        }
        self.emit_expr_with_offset(ev_arg, offset)
    }

    fn emit_as2_listener_invocation(
        &mut self,
        handler_arg: &Expr,
        self_var: &str,
        event_obj_code: &str,
        is_key: bool,
        offset: usize,
    ) -> String {
        if let Expr::Function(f) = handler_arg {
            let saved_kp = self.in_key_handler_param.clone();
            if is_key {
                self.in_key_handler_param = f.params.first().map(|(p, _)| p.clone());
            }
            self.push_fn_scope();
            if let Some((pname, _)) = f.params.first() {
                self.mark_declared(pname);
                self.env.define(pname.clone(), HirType::Object);
            }
            self.indent += 1;
            let pad_in = self.pad();
            let mut lines = Vec::new();
            if let Some((pname, _)) = f.params.first()
                && !is_key
            {
                lines.push(format!("{pad_in}var {pname}:Object = {event_obj_code};"));
            }
            let inner = self.emit_stmt_list(&f.body);
            if !inner.trim().is_empty() {
                lines.push(inner);
            }
            self.indent -= 1;
            self.pop_fn_scope();
            self.in_key_handler_param = saved_kp;
            lines.join("\n")
        } else {
            self.indent += 1;
            let pad_in = self.pad();
            let fn_code = self.emit_expr_with_offset(handler_arg, offset);
            self.indent -= 1;
            format!("{pad_in}{fn_code}.call({self_var}, {event_obj_code});")
        }
    }

    fn emit_expr_with_offset(&mut self, expr: &Expr, offset: usize) -> String {
        match expr {
            Expr::XmlSelect { .. }
            | Expr::XmlFilter(_, _, _)
            | Expr::XmlWithAttr { .. }
            | Expr::XmlLiteral(_, _) => {
                let raw = self.approx_source_expr(expr);
                self.record_issue(
                    ConversionIssueKind::ManualAttention,
                    offset,
                    format!(
                        "E4X XML expression requires manual conversion to AS2 XMLNode DOM: {raw}"
                    ),
                );
                let safe_raw = super::escape_block_comment_body(&raw);
                format!(
                    "/* FIXME [NeoFlash Convert]: E4X XML is not supported in AS2: {safe_raw} */ undefined"
                )
            }
            Expr::Literal(raw) => raw.clone(),
            Expr::Name(name) => {
                if matches!(name.as_str(), "ByteArray" | "Stage3D" | "Context3D") {
                    self.record_issue(
                        ConversionIssueKind::ManualAttention,
                        offset,
                        format!("'{name}' has no native AVM1 equivalent in ActionScript 2.0."),
                    );
                    return format!(
                        "/* FIXME [NeoFlash Convert]: {name} is not supported in AS2 */ undefined"
                    );
                }
                if name == "stage" {
                    return "Stage".into();
                }
                if name == "root" {
                    return "_root".into();
                }
                if name == "numChildren" && self.env.lookup(name).is_none() {
                    return "this.getNextHighestDepth()".into();
                }
                if let Some(as2_prop) = map_modern_direct_prop_to_as2(name)
                    && self.env.lookup(name).is_none()
                {
                    return format!("this.{as2_prop}");
                }
                if let Some(as2_pct) = map_modern_unit_prop_to_as2(name)
                    && self.env.lookup(name).is_none()
                {
                    return format!("(this.{as2_pct} / 100)");
                }
                name.clone()
            }
            Expr::Member(base, prop) => {
                // `event.keyCode` / `event.charCode` inside key listener
                if let Some(kp) = &self.in_key_handler_param
                    && matches!(base.as_ref(), Expr::Name(n) if n == kp)
                {
                    if prop == "keyCode" {
                        return "Key.getCode()".into();
                    }
                    if prop == "charCode" {
                        return "Key.getAscii()".into();
                    }
                }
                // `Keyboard.LEFT` -> `Key.LEFT`
                if matches!(base.as_ref(), Expr::Name(n) if n == "Keyboard")
                    && let Some((as2_k, _)) = map_as3_keyboard_constant(prop)
                {
                    return format!("Key.{as2_k}");
                }
                // `StageScaleMode.*` / `StageAlign.*`
                if matches!(base.as_ref(), Expr::Name(n) if n == "StageScaleMode") {
                    return match prop.as_str() {
                        "NO_SCALE" => "\"noScale\"".into(),
                        "SHOW_ALL" => "\"showAll\"".into(),
                        "EXACT_FIT" => "\"exactFit\"".into(),
                        "NO_BORDER" => "\"noBorder\"".into(),
                        _ => "\"showAll\"".into(),
                    };
                }
                if matches!(base.as_ref(), Expr::Name(n) if n == "StageAlign") {
                    return match prop.as_str() {
                        "TOP_LEFT" => "\"TL\"".into(),
                        "TOP" => "\"T\"".into(),
                        "TOP_RIGHT" => "\"TR\"".into(),
                        "LEFT" => "\"L\"".into(),
                        "RIGHT" => "\"R\"".into(),
                        "BOTTOM_LEFT" => "\"BL\"".into(),
                        "BOTTOM" => "\"B\"".into(),
                        "BOTTOM_RIGHT" => "\"BR\"".into(),
                        _ => "\"\"".into(),
                    };
                }
                if matches!(base.as_ref(), Expr::Name(n) if n == "TextFieldType") {
                    return match prop.as_str() {
                        "INPUT" => "\"input\"".into(),
                        "DYNAMIC" => "\"dynamic\"".into(),
                        _ => "\"dynamic\"".into(),
                    };
                }
                if matches!(base.as_ref(), Expr::Name(n) if n == "GradientType") {
                    return match prop.as_str() {
                        "LINEAR" => "\"linear\"".into(),
                        "RADIAL" => "\"radial\"".into(),
                        _ => "\"linear\"".into(),
                    };
                }
                if let Expr::Name(cls) = base.as_ref()
                    && self.env.lookup(cls).is_none()
                    && let Some(ev_name) = map_as3_event_constant(cls, prop)
                {
                    return serde_json::to_string(ev_name).unwrap();
                }
                // `stage.stageWidth` / `stage.stageHeight` / `stage.scaleMode` / `stage.align`
                if is_stage_expr(base) {
                    if prop == "stage3Ds" {
                        self.record_issue(
                            ConversionIssueKind::ManualAttention,
                            offset,
                            "stage.stage3Ds (Stage3D) is not supported in ActionScript 2.0.",
                        );
                        return "/* FIXME [NeoFlash Convert]: stage.stage3Ds (Stage3D) is not supported in AS2 */ undefined".into();
                    }
                    return match prop.as_str() {
                        "stageWidth" => "Stage.width".into(),
                        "stageHeight" => "Stage.height".into(),
                        "scaleMode" => "Stage.scaleMode".into(),
                        "align" => "Stage.align".into(),
                        "displayState" => "Stage.displayState".into(),
                        other => format!("Stage.{other}"),
                    };
                }

                let recv = self.emit_expr_with_offset(base, offset);
                // Keep TextField.text, Array.length, Point/Rectangle.x/y/width/height intact!
                let base_ty = self.env.infer_expr(base, self.stage);
                if is_geom_or_data_value_type(&base_ty) {
                    return format!("{recv}.{prop}");
                }
                if matches!(
                    prop.as_str(),
                    "currentLabel" | "currentFrameLabel" | "currentLabels" | "isPlaying"
                ) {
                    self.record_issue(
                        ConversionIssueKind::ManualAttention,
                        offset,
                        format!(
                            "AS3 MovieClip.{prop} timeline metadata is not available in ActionScript 2.0; inspect _currentframe instead."
                        ),
                    );
                }
                if prop == "numChildren" {
                    return format!("{recv}.getNextHighestDepth()");
                }
                if let Some(as2_prop) = map_modern_direct_prop_to_as2(prop) {
                    return format!("{recv}.{as2_prop}");
                }
                if let Some(as2_pct) = map_modern_unit_prop_to_as2(prop) {
                    return format!("({recv}.{as2_pct} / 100)");
                }
                format!("{recv}.{prop}")
            }
            Expr::Index(base, idx) => {
                let b = self.emit_expr_with_offset(base, offset);
                let i = self.emit_expr_with_offset(idx, offset);
                format!("{b}[{i}]")
            }
            Expr::Array(items) => {
                let parts: Vec<String> = items
                    .iter()
                    .map(|opt| {
                        opt.as_ref()
                            .map(|e| self.emit_expr_with_offset(e, offset))
                            .unwrap_or_default()
                    })
                    .collect();
                format!("[{}]", parts.join(", "))
            }
            Expr::Object(props) => {
                let parts: Vec<String> = props
                    .iter()
                    .map(|(PropertyKey { source, .. }, val)| {
                        format!("{source}: {}", self.emit_expr_with_offset(val, offset))
                    })
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            Expr::Unary(op, inner) => {
                let mapped_op = if op == "not" { "!" } else { op.as_str() };
                let ic = self.emit_expr_with_offset(inner, offset);
                if matches!(mapped_op, "typeof" | "void") {
                    format!("{mapped_op} {ic}")
                } else if is_atomic_expr(inner) {
                    format!("{mapped_op}{ic}")
                } else {
                    format!("{mapped_op}({ic})")
                }
            }
            Expr::Update(op, inner, prefix) => {
                if let Some((recv, as2_pct)) = self.extract_unit_member(inner, offset) {
                    let step = if op == "++" { "100" } else { "-100" };
                    return format!("({recv}.{as2_pct} += {step})");
                }
                let ic = self.emit_assign_target(inner, offset);
                if *prefix {
                    format!("{op}{ic}")
                } else {
                    format!("{ic}{op}")
                }
            }
            Expr::Assign(op, lhs, rhs) => {
                if let Some((recv, as2_pct)) = self.extract_unit_member(lhs, offset) {
                    match op.as_str() {
                        "=" => {
                            if let Some(folded) = fold_01_to_100(rhs) {
                                return format!("{recv}.{as2_pct} = {folded}");
                            }
                            let rc = self.emit_expr_with_offset(rhs, offset);
                            return format!("{recv}.{as2_pct} = ({rc}) * 100");
                        }
                        "+=" | "-=" => {
                            if let Some(folded) = fold_01_to_100(rhs) {
                                return format!("{recv}.{as2_pct} {op} {folded}");
                            }
                            let rc = self.emit_expr_with_offset(rhs, offset);
                            return format!("{recv}.{as2_pct} {op} ({rc}) * 100");
                        }
                        _ => {
                            let rc = self.emit_expr_with_offset(rhs, offset);
                            return format!("{recv}.{as2_pct} {op} {rc}");
                        }
                    }
                }
                let lc = self.emit_assign_target(lhs, offset);
                let rc = self.emit_expr_with_offset(rhs, offset);
                format!("{lc} {op} {rc}")
            }
            Expr::Binary(op, lhs, rhs) => {
                let mapped_op = match op.as_str() {
                    "eq" => "==",
                    "ne" | "<>" => "!=",
                    "and" => "&&",
                    "or" => "||",
                    "add" => "+",
                    other => other,
                };
                if matches!(mapped_op, "==" | "!=") {
                    if matches!(rhs.as_ref(), Expr::Literal(l) if l == "null") {
                        let lc = self.emit_expr_with_offset(lhs, offset);
                        return format!("{lc} {mapped_op} undefined");
                    }
                    if matches!(lhs.as_ref(), Expr::Literal(l) if l == "null") {
                        let rc = self.emit_expr_with_offset(rhs, offset);
                        return format!("undefined {mapped_op} {rc}");
                    }
                }
                let lc = self.emit_sub_expr(lhs, mapped_op, false, offset);
                let rc = self.emit_sub_expr(rhs, mapped_op, true, offset);
                format!("{lc} {mapped_op} {rc}")
            }
            Expr::Conditional(c, y, n) => {
                let cc = self.emit_expr_with_offset(c, offset);
                let yc = self.emit_expr_with_offset(y, offset);
                let nc = self.emit_expr_with_offset(n, offset);
                format!("({cc} ? {yc} : {nc})")
            }
            Expr::InstanceOf(lhs, rhs) => {
                let l = self.emit_expr_with_offset(lhs, offset);
                let r = self.emit_expr_with_offset(rhs, offset);
                format!("({l} instanceof {r})")
            }
            Expr::TypeTest(op, lhs, ty_name, toff) => {
                let l = self.emit_expr_with_offset(lhs, *toff);
                let short = short_type_name(ty_name);
                if op == "as" {
                    return l;
                }
                match short {
                    "Number" | "int" | "uint" => format!("(typeof ({l}) == \"number\")"),
                    "String" => format!("(typeof ({l}) == \"string\")"),
                    "Boolean" => format!("(typeof ({l}) == \"boolean\")"),
                    "Function" => format!("(typeof ({l}) == \"function\")"),
                    _ => {
                        let mapped = self.map_type_to_as2(ty_name, false, *toff);
                        format!("({l} instanceof {mapped})")
                    }
                }
            }
            Expr::TypeValue(ty_name, toff) => self.map_type_to_as2(ty_name, false, *toff),
            Expr::Delete(inner, _) => {
                let ic = self.emit_expr_with_offset(inner, offset);
                format!("delete {ic}")
            }
            Expr::Function(f) => {
                let ret_as2 = self.infer_as2_return_type(f, f.offset);
                self.push_fn_scope();
                let mut params_out = Vec::new();
                let mut default_inits = Vec::new();
                for (i, (pname, pty)) in f.params.iter().enumerate() {
                    let mapped = pty
                        .as_deref()
                        .map(|t| self.map_type_to_as2(t, false, f.offset))
                        .unwrap_or_else(|| "Object".into());
                    self.mark_declared(pname);
                    self.env
                        .define(pname.clone(), HirType::from_annotation(&mapped));
                    params_out.push(format!("{pname}:{mapped}"));
                    if let Some(Some(def_expr)) = f.defaults.get(i) {
                        let dc = self.emit_expr_with_offset(def_expr, f.offset);
                        default_inits
                            .push(format!("if ({pname} === undefined) {{ {pname} = {dc}; }}"));
                    }
                }
                if let Some(rest) = &f.rest {
                    self.mark_declared(rest);
                    self.env.define(rest.clone(), HirType::Array);
                    default_inits.push(format!(
                        "var {rest}:Array = arguments.slice({});",
                        f.params.len()
                    ));
                }
                self.indent += 1;
                let inner_pad = self.pad();
                let mut body_parts: Vec<String> = default_inits
                    .into_iter()
                    .map(|l| format!("{inner_pad}{l}"))
                    .collect();
                let body_str = self.emit_stmt_list(&f.body);
                if !body_str.trim().is_empty() {
                    body_parts.push(body_str);
                }
                self.indent -= 1;
                self.pop_fn_scope();
                let pad = self.pad();
                let fname = f.name.as_deref().unwrap_or("");
                format!(
                    "function {fname}({}):{ret_as2} {{\n{}\n{pad}}}",
                    params_out.join(", "),
                    body_parts.join("\n")
                )
            }
            Expr::NewVector(_, args, voff) => {
                self.record_issue(
                    ConversionIssueKind::Approximated,
                    *voff,
                    "Converted AS3 'new Vector.<T>(...)' to AS2 Array.",
                );
                if let Some(len_arg) = args.first() {
                    let lc = self.emit_expr_with_offset(len_arg, *voff);
                    format!("new Array({lc})")
                } else {
                    "[]".into()
                }
            }
            Expr::NewBuiltin(ty, args, noff)
            | Expr::NewClass(ty, args, noff)
            | Expr::NewValue(ty, args, noff)
            | Expr::NewError(ty, args, noff) => {
                let short = short_type_name(ty);
                if matches!(short, "ByteArray" | "Stage3D" | "Context3D") {
                    let raw = format!("new {short}({})", self.emit_args(args, *noff));
                    self.record_issue(
                        ConversionIssueKind::ManualAttention,
                        *noff,
                        format!("AS3 '{raw}' has no native AVM1 equivalent in ActionScript 2.0."),
                    );
                    let safe_raw = super::escape_block_comment_body(&raw);
                    return format!(
                        "/* FIXME [NeoFlash Convert]: {short} is not supported in AS2: {safe_raw} */ undefined"
                    );
                }
                if short == "Dictionary" {
                    self.record_issue(
                        ConversionIssueKind::Approximated,
                        *noff,
                        "Converted 'new Dictionary()' to '{}'.",
                    );
                    return "{}".into();
                }
                if short == "Error" {
                    let ac = self.emit_args(args, *noff);
                    return format!("new Error({ac})");
                }
                if matches!(
                    short,
                    "TypeError"
                        | "RangeError"
                        | "ReferenceError"
                        | "SyntaxError"
                        | "EvalError"
                        | "URIError"
                        | "ArgumentError"
                        | "DefinitionError"
                        | "SecurityError"
                        | "VerifyError"
                        | "IOError"
                        | "EOFError"
                        | "MemoryError"
                        | "IllegalOperationError"
                        | "StackOverflowError"
                        | "InvalidSWFError"
                        | "ScriptTimeoutError"
                ) {
                    if matches!(
                        short,
                        "IOError"
                            | "EOFError"
                            | "MemoryError"
                            | "IllegalOperationError"
                            | "StackOverflowError"
                            | "InvalidSWFError"
                            | "ScriptTimeoutError"
                    ) {
                        self.record_issue(
                            ConversionIssueKind::Approximated,
                            *noff,
                            format!(
                                "Approximated AS3 'new {short}(...)' via AS2 Error with name '{short}'."
                            ),
                        );
                    }
                    self.needs_error_shim = true;
                    let pfx = self.helper_call_prefix.clone();
                    let short_lit = serde_json::to_string(short).unwrap();
                    let msg_code = args
                        .first()
                        .map(|a| self.emit_expr_with_offset(a, *noff))
                        .unwrap_or_else(|| "undefined".into());
                    return format!("{pfx}_nfMakeError({short_lit}, {msg_code})");
                }
                if matches!(
                    short,
                    "Event"
                        | "CustomEvent"
                        | "MouseEvent"
                        | "KeyboardEvent"
                        | "TimerEvent"
                        | "FocusEvent"
                        | "ProgressEvent"
                        | "IOErrorEvent"
                        | "TextEvent"
                        | "DataEvent"
                        | "ErrorEvent"
                ) {
                    let type_code = args
                        .first()
                        .map(|a| self.emit_event_type_expr(a, *noff))
                        .unwrap_or_else(|| "\"\"".into());
                    return format!("{{type: {type_code}}}");
                }
                if matches!(short, "Sprite" | "MovieClip" | "Shape") {
                    return self.emit_staged_display_rhs(
                        &DynamicDisplayKind::EmptyClip,
                        "undefined",
                        *noff,
                    );
                }
                if short == "Bitmap" {
                    return self.emit_staged_display_rhs(
                        &DynamicDisplayKind::Bitmap(args.clone()),
                        "undefined",
                        *noff,
                    );
                }
                if short == "Loader" {
                    return self.emit_staged_display_rhs(
                        &DynamicDisplayKind::Loader,
                        "undefined",
                        *noff,
                    );
                }
                if short == "TextField" {
                    return self.emit_staged_display_rhs(
                        &DynamicDisplayKind::TextField,
                        "undefined",
                        *noff,
                    );
                }
                if short == "Video" {
                    return self.emit_staged_display_rhs(
                        &DynamicDisplayKind::Video(*noff),
                        "undefined",
                        *noff,
                    );
                }
                if let Some(linkage) = self.find_linkage_for_class(short) {
                    return self.emit_staged_display_rhs(
                        &DynamicDisplayKind::LinkedClip(linkage),
                        "undefined",
                        *noff,
                    );
                }
                if short == "URLRequest" {
                    if let Some(first) = args.first() {
                        return self.emit_expr_with_offset(first, *noff);
                    }
                    return "\"\"".into();
                }
                if short == "Sound" {
                    return "new Sound(this)".into();
                }
                let mapped = self.map_type_to_as2(ty, false, *noff);
                let ac = self.emit_args(args, *noff);
                format!("new {mapped}({ac})")
            }
            Expr::RegExpLiteral(pat, flags) => {
                let p: String = serde_json::from_str(pat).unwrap_or_default();
                let fl: String = serde_json::from_str(flags).unwrap_or_default();
                self.record_issue(
                    ConversionIssueKind::ManualAttention,
                    offset,
                    format!("AS3 RegExp literal /{p}/{fl} has no native AS2 RegExp engine."),
                );
                let safe_re = super::escape_block_comment_body(&format!("/{p}/{fl}"));
                format!(
                    "/* FIXME [NeoFlash Convert]: RegExp literal {safe_re} requires manual AS2 string handling */ undefined"
                )
            }
            Expr::Call(callee, args, call_off) => self.emit_call(callee, args, *call_off),
        }
    }

    fn emit_call(&mut self, callee: &Expr, args: &[Expr], offset: usize) -> String {
        // 1. `int(expr)` -> `((expr) | 0)` & `uint(expr)` -> `((expr) >>> 0)`
        if let Expr::Name(fn_name) = callee {
            if fn_name == "int" && args.len() == 1 {
                let ac = self.emit_expr_with_offset(&args[0], offset);
                return format!("(({ac}) | 0)");
            }
            if fn_name == "uint" && args.len() == 1 {
                let ac = self.emit_expr_with_offset(&args[0], offset);
                return format!("(({ac}) >>> 0)");
            }
            if fn_name == "MovieClip" && args.len() == 1 {
                // `MovieClip(root)` cast -> inner expression in AS2
                return self.emit_expr_with_offset(&args[0], offset);
            }
            if fn_name == "navigateToURL" && !args.is_empty() {
                let url_expr = match &args[0] {
                    Expr::NewBuiltin(t, uargs, _)
                    | Expr::NewClass(t, uargs, _)
                    | Expr::NewValue(t, uargs, _)
                        if short_type_name(t) == "URLRequest" && !uargs.is_empty() =>
                    {
                        self.emit_expr_with_offset(&uargs[0], offset)
                    }
                    other => self.emit_expr_with_offset(other, offset),
                };
                if let Some(win) = args.get(1) {
                    let wc = self.emit_expr_with_offset(win, offset);
                    return format!("getURL({url_expr}, {wc})");
                }
                return format!("getURL({url_expr})");
            }
        }

        // `Vector.<T>(expr)` conversion call -> `Array(expr)`
        if let Expr::TypeValue(ty_name, toff) = callee
            && ty_name.starts_with("Vector.<")
        {
            self.record_issue(
                ConversionIssueKind::Approximated,
                *toff,
                format!("Converted '{ty_name}(...)' cast to AS2 Array."),
            );
            if let Some(first) = args.first() {
                return self.emit_expr_with_offset(first, offset);
            }
            return "[]".into();
        }

        // 2. `mc.graphics.*` -> `mc.*`
        if let Some((clip_expr, g_method)) = match_graphics_method(callee) {
            let recv = self.emit_expr_with_offset(&clip_expr, offset);
            match g_method {
                "clear" | "endFill" => return format!("{recv}.{g_method}()"),
                "moveTo" | "lineTo" | "curveTo" => {
                    let ac = self.emit_args(args, offset);
                    return format!("{recv}.{g_method}({ac})");
                }
                "beginFill" => {
                    if args.is_empty() {
                        return format!("{recv}.beginFill(0)");
                    }
                    let col = self.emit_expr_with_offset(&args[0], offset);
                    if let Some(alpha_arg) = args.get(1) {
                        let a100 = fold_01_to_100(alpha_arg).unwrap_or_else(|| {
                            let raw = self.emit_expr_with_offset(alpha_arg, offset);
                            format!("({raw}) * 100")
                        });
                        return format!("{recv}.beginFill({col}, {a100})");
                    }
                    return format!("{recv}.beginFill({col})");
                }
                "beginGradientFill" => {
                    let converted: Vec<String> = args
                        .iter()
                        .take(5)
                        .enumerate()
                        .map(|(idx, arg)| {
                            if idx == 2
                                && let Expr::Array(items) = arg
                            {
                                let scaled: Vec<String> = items
                                    .iter()
                                    .map(|opt| match opt {
                                        Some(el) => fold_01_to_100(el).unwrap_or_else(|| {
                                            let ec = self.emit_expr_with_offset(el, offset);
                                            format!("({ec}) * 100")
                                        }),
                                        None => String::new(),
                                    })
                                    .collect();
                                return format!("[{}]", scaled.join(", "));
                            }
                            self.emit_expr_with_offset(arg, offset)
                        })
                        .collect();
                    return format!("{recv}.beginGradientFill({})", converted.join(", "));
                }
                "beginBitmapFill" => {
                    let ac = self.emit_args(args, offset);
                    return format!("{recv}.beginBitmapFill({ac})");
                }
                "lineStyle" => {
                    if args.is_empty() {
                        return format!("{recv}.lineStyle()");
                    }
                    let mut out_args = vec![self.emit_expr_with_offset(&args[0], offset)];
                    if let Some(col_arg) = args.get(1) {
                        out_args.push(self.emit_expr_with_offset(col_arg, offset));
                    }
                    if let Some(alpha_arg) = args.get(2) {
                        let a100 = fold_01_to_100(alpha_arg).unwrap_or_else(|| {
                            let raw = self.emit_expr_with_offset(alpha_arg, offset);
                            format!("({raw}) * 100")
                        });
                        out_args.push(a100);
                    }
                    return format!("{recv}.lineStyle({})", out_args.join(", "));
                }
                _ => {}
            }
        }

        // `getChildByName(n)` -> `this[n]` / `mc[n]`
        if let Expr::Member(base, method) = callee
            && method == "getChildByName"
            && let Some(arg0) = args.first()
        {
            let recv = self.emit_expr_with_offset(base, offset);
            let ac = self.emit_expr_with_offset(arg0, offset);
            return format!("{recv}[{ac}]");
        }
        if let Expr::Name(method) = callee
            && method == "getChildByName"
            && let Some(arg0) = args.first()
        {
            let ac = self.emit_expr_with_offset(arg0, offset);
            return format!("this[{ac}]");
        }

        // AS3 `hitTestObject`, `hitTestPoint`, 2-arg `startDrag(lock, boundsRect)`, `attachNetStream`, `Loader.load`, `Sound.load`
        if let Expr::Member(base, method) = callee {
            if matches!(method.as_str(), "hitTestObject" | "hitTestPoint") && !args.is_empty() {
                let recv = self.emit_expr_with_offset(base, offset);
                let ac = self.emit_args(args, offset);
                return format!("{recv}.hitTest({ac})");
            }
            if method == "startDrag" && args.len() == 2 {
                let recv = self.emit_expr_with_offset(base, offset);
                let drag_args = self.emit_as3_2arg_start_drag(args, offset);
                return format!("{recv}.startDrag({drag_args})");
            }
            if method == "attachNetStream" && args.len() == 1 {
                let recv = self.emit_expr_with_offset(base, offset);
                let ns = self.emit_expr_with_offset(&args[0], offset);
                return format!("{recv}.attachVideo({ns})");
            }
            if method == "load" && args.len() == 1 {
                let recv = self.emit_expr_with_offset(base, offset);
                let url = self.unwrap_url_request_expr(&args[0], offset);
                if matches!(
                    self.env.infer_expr(base, self.stage),
                    HirType::Class(ref c) if short_type_name(c) == "Sound"
                ) {
                    return format!("{recv}.loadSound({url}, false)");
                }
                if matches!(
                    self.env.infer_expr(base, self.stage),
                    HirType::MovieClip | HirType::Sprite
                ) {
                    return format!("{recv}.loadMovie({url})");
                }
            }
        }
        if let Expr::Member(base, method) = callee {
            if method == "dispatchEvent"
                && let Some(ev_arg) = args.first()
            {
                self.needs_event_shim = true;
                let pfx = self.helper_call_prefix.clone();
                let recv = if is_stage_expr(base) {
                    "Stage".to_owned()
                } else {
                    self.emit_expr_with_offset(base, offset)
                };
                let ev = self.emit_expr_with_offset(ev_arg, offset);
                return format!("{pfx}_nfDispatchEvent({recv}, {ev})");
            }
            if method == "hasEventListener"
                && let Some(ev_arg) = args.first()
            {
                self.needs_event_shim = true;
                let pfx = self.helper_call_prefix.clone();
                let recv = if is_stage_expr(base) {
                    "Stage".to_owned()
                } else {
                    self.emit_expr_with_offset(base, offset)
                };
                let ev = self.emit_event_type_expr(ev_arg, offset);
                return format!("{pfx}_nfHasListener({recv}, {ev})");
            }
            if (method == "addChild" || method == "addChildAt")
                && let Some(child_arg) = args.first()
            {
                self.needs_staged_display_shim = true;
                let pfx = self.helper_call_prefix.clone();
                let recv = self.emit_expr_with_offset(base, offset);
                let child = self.emit_expr_with_offset(child_arg, offset);
                return format!("{pfx}_nfAttach({recv}, {child})");
            }
        }
        if let Expr::Name(fn_name) = callee {
            if fn_name == "dispatchEvent"
                && let Some(ev_arg) = args.first()
            {
                self.needs_event_shim = true;
                let pfx = self.helper_call_prefix.clone();
                let ev = self.emit_expr_with_offset(ev_arg, offset);
                return format!("{pfx}_nfDispatchEvent(this, {ev})");
            }
            if fn_name == "hasEventListener"
                && let Some(ev_arg) = args.first()
            {
                self.needs_event_shim = true;
                let pfx = self.helper_call_prefix.clone();
                let ev = self.emit_event_type_expr(ev_arg, offset);
                return format!("{pfx}_nfHasListener(this, {ev})");
            }
            if (fn_name == "addChild" || fn_name == "addChildAt")
                && let Some(child_arg) = args.first()
            {
                self.needs_staged_display_shim = true;
                let pfx = self.helper_call_prefix.clone();
                let child = self.emit_expr_with_offset(child_arg, offset);
                return format!("{pfx}_nfAttach(this, {child})");
            }
        }
        if let Expr::Name(fn_name) = callee
            && fn_name == "startDrag"
            && args.len() == 2
        {
            let drag_args = self.emit_as3_2arg_start_drag(args, offset);
            return format!("this.startDrag({drag_args})");
        }

        let c = self.emit_expr_with_offset(callee, offset);
        let a = self.emit_args(args, offset);
        format!("{c}({a})")
    }

    fn unwrap_url_request_expr(&mut self, expr: &Expr, offset: usize) -> String {
        if let Some(("URLRequest", uargs, _)) = match_new_display_ctor_with_args(expr)
            && let Some(first) = uargs.first()
        {
            return self.emit_expr_with_offset(first, offset);
        }
        self.emit_expr_with_offset(expr, offset)
    }

    fn emit_as3_2arg_start_drag(&mut self, args: &[Expr], offset: usize) -> String {
        let lock = self.emit_expr_with_offset(&args[0], offset);
        if let Some(("Rectangle", rargs, _)) = match_new_display_ctor_with_args(&args[1])
            && rargs.len() >= 4
        {
            let left = self.emit_expr_with_offset(&rargs[0], offset);
            let top = self.emit_expr_with_offset(&rargs[1], offset);
            let right = match (
                extract_numeric_literal(&rargs[0]),
                extract_numeric_literal(&rargs[2]),
            ) {
                (Some(x), Some(w)) => format_clean_number(x + w, false),
                _ => {
                    let w = self.emit_expr_with_offset(&rargs[2], offset);
                    format!("({left}) + ({w})")
                }
            };
            let bottom = match (
                extract_numeric_literal(&rargs[1]),
                extract_numeric_literal(&rargs[3]),
            ) {
                (Some(y), Some(h)) => format_clean_number(y + h, false),
                _ => {
                    let h = self.emit_expr_with_offset(&rargs[3], offset);
                    format!("({top}) + ({h})")
                }
            };
            return format!("{lock}, {left}, {top}, {right}, {bottom}");
        }
        let rect = self.emit_expr_with_offset(&args[1], offset);
        format!("{lock}, ({rect}).x, ({rect}).y, ({rect}).right, ({rect}).bottom")
    }

    fn extract_unit_member(
        &mut self,
        expr: &Expr,
        offset: usize,
    ) -> Option<(String, &'static str)> {
        match expr {
            Expr::Member(base, prop) => {
                let base_ty = self.env.infer_expr(base, self.stage);
                if is_geom_or_data_value_type(&base_ty) {
                    return None;
                }
                let as2_pct = map_modern_unit_prop_to_as2(prop)?;
                let recv = self.emit_expr_with_offset(base, offset);
                Some((recv, as2_pct))
            }
            Expr::Name(prop) if self.env.lookup(prop).is_none() => {
                let as2_pct = map_modern_unit_prop_to_as2(prop)?;
                Some(("this".into(), as2_pct))
            }
            _ => None,
        }
    }

    fn emit_assign_target(&mut self, expr: &Expr, offset: usize) -> String {
        match expr {
            Expr::Name(name) => {
                if let Some(as2_prop) = map_modern_direct_prop_to_as2(name)
                    && self.env.lookup(name).is_none()
                {
                    return format!("this.{as2_prop}");
                }
                name.clone()
            }
            Expr::Member(base, prop) => {
                if is_stage_expr(base) {
                    return match prop.as_str() {
                        "scaleMode" => "Stage.scaleMode".into(),
                        "align" => "Stage.align".into(),
                        "displayState" => "Stage.displayState".into(),
                        other => format!("Stage.{other}"),
                    };
                }
                let base_ty = self.env.infer_expr(base, self.stage);
                let recv = self.emit_expr_with_offset(base, offset);
                if is_geom_or_data_value_type(&base_ty) {
                    return format!("{recv}.{prop}");
                }
                if let Some(as2_prop) = map_modern_direct_prop_to_as2(prop) {
                    return format!("{recv}.{as2_prop}");
                }
                format!("{recv}.{prop}")
            }
            _ => self.emit_expr_with_offset(expr, offset),
        }
    }

    fn emit_args(&mut self, args: &[Expr], offset: usize) -> String {
        args.iter()
            .map(|a| self.emit_expr_with_offset(a, offset))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn emit_sub_expr(
        &mut self,
        expr: &Expr,
        parent_op: &str,
        is_right: bool,
        offset: usize,
    ) -> String {
        let code = self.emit_expr_with_offset(expr, offset);
        if let Expr::Binary(child_op, _, _) = expr {
            let p_prec = op_prec(parent_op);
            let c_prec = op_prec(child_op);
            if c_prec < p_prec
                || (is_right && c_prec == p_prec && matches!(parent_op, "-" | "/" | "%"))
            {
                return format!("({code})");
            }
        } else if matches!(expr, Expr::Conditional(_, _, _) | Expr::Assign(_, _, _)) {
            return format!("({code})");
        }
        code
    }

    fn approx_source_expr(&self, expr: &Expr) -> String {
        match expr {
            Expr::Literal(s) | Expr::Name(s) => s.clone(),
            Expr::Member(b, p) => format!("{}.{p}", self.approx_source_expr(b)),
            Expr::XmlSelect {
                base,
                local,
                attribute,
                descendant,
                ..
            } => {
                let dots = if *descendant { ".." } else { "." };
                let at = if *attribute { "@" } else { "" };
                let loc = self.approx_source_expr(local).trim_matches('"').to_owned();
                format!("{}{dots}{at}{loc}", self.approx_source_expr(base))
            }
            Expr::XmlFilter(base, pred, _) => {
                format!(
                    "{}.({})",
                    self.approx_source_expr(base),
                    self.approx_source_expr(pred)
                )
            }
            Expr::XmlWithAttr {
                local, attribute, ..
            } => {
                let at = if *attribute { "@" } else { "" };
                format!("{at}{}", self.approx_source_expr(local).trim_matches('"'))
            }
            Expr::XmlLiteral(encoded, _) => {
                let clean: String = serde_json::from_str::<serde_json::Value>(encoded)
                    .ok()
                    .and_then(|v| v.get("source")?.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "<xml/>".into());
                clean.replace("*/", "* /")
            }
            _ => "expr".into(),
        }
    }

    fn format_imports(&self, body: &str) -> Vec<String> {
        self.imports
            .iter()
            .filter(|imp| {
                if imp.ends_with(".*") {
                    true
                } else {
                    body.contains(short_type_name(imp))
                }
            })
            .map(|imp| format!("import {imp};"))
            .collect()
    }
}

pub(crate) fn emit_as2_timeline_script(
    parsed: &ParsedScript,
    symbol_id: Option<&str>,
    location: &str,
    stage: &ProjectStageIndex,
) -> As2EmitOutput {
    let mut emitter = As2Emitter::new(
        location,
        &parsed.expanded_source,
        stage,
        symbol_id.map(str::to_owned),
        None,
    );
    emitter.preserve_as2_imports(&parsed.imports);
    emitter.precollect_key_listeners(&parsed.statements);

    let mut body = emitter.emit_stmt_list(&parsed.statements);
    let shims = as2_shim_blocks(
        false,
        "",
        emitter.needs_event_shim,
        emitter.needs_staged_display_shim,
        emitter.needs_staged_bitmap,
        emitter.needs_staged_textfield,
        emitter.needs_error_shim,
    );
    if !shims.is_empty() {
        let shim_text = shims.join("\n\n");
        if body.trim().is_empty() {
            body = shim_text;
        } else {
            body = format!("{shim_text}\n\n{body}");
        }
    }
    let import_lines = emitter.format_imports(&body);

    let source = if import_lines.is_empty() {
        format!("{body}\n")
    } else if body.trim().is_empty() {
        format!("{}\n", import_lines.join("\n"))
    } else {
        format!("{}\n\n{body}\n", import_lines.join("\n"))
    };

    As2EmitOutput {
        source,
        normalized_path: None,
        issues: emitter.issues,
    }
}

pub(crate) fn emit_as2_class(
    parsed: &ParsedClass,
    location: &str,
    stage: &ProjectStageIndex,
) -> As2EmitOutput {
    let mut emitter = As2Emitter::new(
        location,
        &parsed.source,
        stage,
        None,
        Some(parsed.qualified_name.clone()),
    );
    if !parsed.is_interface {
        emitter.helper_call_prefix = format!("{}.", parsed.short_name);
    }
    emitter.preserve_as2_imports(&parsed.imports);

    for f in &parsed.fields {
        if !f.is_static {
            let ty =
                f.ty.as_deref()
                    .map_or(HirType::Object, HirType::from_annotation);
            emitter.env.define(f.name.clone(), ty);
        }
    }
    for m in &parsed.methods {
        for s in &m.function.body {
            emitter.scan_stmt_for_key_listeners(s);
        }
    }

    emitter.indent = 1;
    let mut member_blocks = Vec::new();
    let mut deferred_ctor_inits: Vec<(String, Expr, usize)> = Vec::new();

    for f in &parsed.fields {
        let pad = emitter.pad();
        let acc = f.access.as2_keyword();
        let stat = if f.is_static { "static " } else { "" };
        let ty =
            f.ty.as_deref()
                .map(|t| emitter.map_type_to_as2(t, false, f.offset))
                .unwrap_or_else(|| "Object".into());
        if let Some(val) = &f.value {
            if !f.is_static && !is_as2_scalar_field_init(val) {
                deferred_ctor_inits.push((f.name.clone(), val.clone(), f.offset));
                member_blocks.push(format!("{pad}{acc} {stat}var {}:{ty};", f.name));
            } else {
                let vc = emitter.emit_expr_with_offset(val, f.offset);
                member_blocks.push(format!("{pad}{acc} {stat}var {}:{ty} = {vc};", f.name));
            }
        } else {
            member_blocks.push(format!("{pad}{acc} {stat}var {}:{ty};", f.name));
        }
    }

    let has_explicit_ctor = parsed.methods.iter().any(|m| {
        m.accessor.is_none()
            && !m.is_static
            && m.function.name.as_deref() == Some(parsed.short_name.as_str())
    });

    if !parsed.is_interface && !has_explicit_ctor && !deferred_ctor_inits.is_empty() {
        let pad = emitter.pad();
        emitter.indent = 2;
        let in_pad = emitter.pad();
        let mut ctor_lines = Vec::new();
        if parsed.base_class.is_some() {
            ctor_lines.push(format!("{in_pad}super();"));
        }
        for (fname, val, foff) in &deferred_ctor_inits {
            let vc = emitter.emit_expr_with_offset(val, *foff);
            ctor_lines.push(format!("{in_pad}this.{fname} = {vc};"));
        }
        emitter.indent = 1;
        member_blocks.push(format!(
            "{pad}public function {}() {{\n{}\n{pad}}}",
            parsed.short_name,
            ctor_lines.join("\n")
        ));
    }

    for m in &parsed.methods {
        let pad = emitter.pad();
        let fname = m.function.name.as_deref().unwrap_or(&parsed.short_name);
        let is_ctor = fname == parsed.short_name && m.accessor.is_none() && !m.is_static;
        let acc = if parsed.is_interface {
            ""
        } else if is_ctor {
            "public "
        } else {
            match m.access.as2_keyword() {
                "private" => "private ",
                _ => "public ",
            }
        };
        let stat = if m.is_static && !parsed.is_interface {
            "static "
        } else {
            ""
        };
        let get_set = match m.accessor {
            Some(AccessorKind::Get) => "get ",
            Some(AccessorKind::Set) => "set ",
            None => "",
        };

        let is_key_fn = emitter.key_handler_fns.contains(fname);
        let saved_kp = emitter.in_key_handler_param.clone();
        if is_key_fn {
            emitter.in_key_handler_param = m.function.params.first().map(|(p, _)| p.clone());
        }

        emitter.push_fn_scope();
        let mut params_out = Vec::new();
        let mut default_inits = Vec::new();
        for (i, (pname, pty)) in m.function.params.iter().enumerate() {
            let mapped = pty
                .as_deref()
                .map(|t| emitter.map_type_to_as2(t, false, m.function.offset))
                .unwrap_or_else(|| "Object".into());
            emitter.mark_declared(pname);
            emitter
                .env
                .define(pname.clone(), HirType::from_annotation(&mapped));
            params_out.push(format!("{pname}:{mapped}"));
            if let Some(Some(def_expr)) = m.function.defaults.get(i) {
                let dc = emitter.emit_expr_with_offset(def_expr, m.function.offset);
                default_inits.push(format!("if ({pname} === undefined) {{ {pname} = {dc}; }}"));
            }
        }
        if let Some(rest) = &m.function.rest {
            emitter.mark_declared(rest);
            emitter.env.define(rest.clone(), HirType::Array);
            default_inits.push(format!(
                "var {rest}:Array = arguments.slice({});",
                m.function.params.len()
            ));
        }

        let ret_part = if is_ctor {
            String::new()
        } else {
            let rty = emitter.infer_as2_return_type(&m.function, m.function.offset);
            format!(":{rty}")
        };

        if parsed.is_interface {
            emitter.pop_fn_scope();
            emitter.in_key_handler_param = saved_kp;
            member_blocks.push(format!(
                "{pad}function {get_set}{fname}({}){ret_part};",
                params_out.join(", ")
            ));
        } else {
            emitter.indent = 2;
            let in_pad = emitter.pad();
            let mut body_parts: Vec<String> = Vec::new();
            if is_ctor && !deferred_ctor_inits.is_empty() {
                for (df_name, df_val, df_off) in &deferred_ctor_inits {
                    let vc = emitter.emit_expr_with_offset(df_val, *df_off);
                    body_parts.push(format!("{in_pad}this.{df_name} = {vc};"));
                }
            }
            for di in default_inits {
                body_parts.push(format!("{in_pad}{di}"));
            }
            let body_str = emitter.emit_stmt_list(&m.function.body);
            if !body_str.trim().is_empty() {
                body_parts.push(body_str);
            }
            emitter.indent = 1;
            emitter.pop_fn_scope();
            emitter.in_key_handler_param = saved_kp;
            member_blocks.push(format!(
                "{pad}{acc}{stat}function {get_set}{fname}({}){ret_part} {{\n{}\n{pad}}}",
                params_out.join(", "),
                body_parts.join("\n")
            ));
        }
    }

    let extends_clause = if let Some(base) = &parsed.base_class {
        let short_base = short_type_name(base);
        if matches!(short_base, "EventDispatcher" | "Object") {
            String::new()
        } else {
            let mapped = emitter.map_type_to_as2(base, false, 0);
            format!(" extends {mapped}")
        }
    } else if parsed.is_interface
        && let Some(first_iface) = parsed.interfaces.first()
    {
        let mapped = emitter.map_type_to_as2(first_iface, false, 0);
        format!(" extends {mapped}")
    } else {
        String::new()
    };

    let as2_ifaces: Vec<String> = if !parsed.is_interface {
        parsed
            .interfaces
            .iter()
            .filter(|i| {
                let s = short_type_name(i);
                stage.project_classes.contains_key(s)
            })
            .map(|i| emitter.map_type_to_as2(i, false, 0))
            .collect()
    } else {
        Vec::new()
    };
    let implements_clause = if as2_ifaces.is_empty() {
        String::new()
    } else {
        format!(" implements {}", as2_ifaces.join(", "))
    };

    let dyn_kw = if parsed.is_dynamic && !parsed.is_interface {
        "dynamic "
    } else {
        ""
    };
    let kind_kw = if parsed.is_interface {
        "interface"
    } else {
        "class"
    };

    if !parsed.is_interface {
        let shims = as2_shim_blocks(
            true,
            &emitter.helper_call_prefix,
            emitter.needs_event_shim,
            emitter.needs_staged_display_shim,
            emitter.needs_staged_bitmap,
            emitter.needs_staged_textfield,
            emitter.needs_error_shim,
        );
        member_blocks.extend(shims);
    }

    let class_decl = format!(
        "{dyn_kw}{kind_kw} {}{extends_clause}{implements_clause} {{\n{}\n}}",
        parsed.qualified_name,
        member_blocks.join("\n\n")
    );

    let import_lines: Vec<String> = emitter
        .format_imports(&class_decl)
        .into_iter()
        .filter(|l| !l.ends_with(&format!(" {};", parsed.qualified_name)))
        .collect();

    let full_source = if import_lines.is_empty() {
        format!("{class_decl}\n")
    } else {
        format!("{}\n\n{class_decl}\n", import_lines.join("\n"))
    };

    let expected_path = format!("{}.as", parsed.qualified_name.replace('.', "/"));
    As2EmitOutput {
        source: full_source,
        normalized_path: Some(expected_path),
        issues: emitter.issues,
    }
}

fn is_as2_compatible_import(imp: &str, stage: &ProjectStageIndex) -> bool {
    if imp.starts_with("flash.geom.") && imp != "flash.geom.Orientation3D" {
        return true;
    }
    if imp.starts_with("flash.filters.")
        && !matches!(
            imp,
            "flash.filters.BitmapFilterQuality" | "flash.filters.DisplacementMapFilterMode"
        )
    {
        return true;
    }
    if matches!(
        imp,
        "flash.display.BitmapData"
            | "flash.external.ExternalInterface"
            | "flash.net.FileReference"
            | "flash.net.FileReferenceList"
    ) || imp.starts_with("mx.")
    {
        return true;
    }
    let short = short_type_name(imp);
    stage.project_classes.contains_key(short)
}

fn is_as2_scalar_field_init(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_) => true,
        Expr::Name(n) => matches!(
            n.as_str(),
            "true" | "false" | "null" | "undefined" | "NaN" | "Infinity"
        ),
        Expr::Unary(op, inner) if matches!(op.as_str(), "+" | "-") => {
            is_as2_scalar_field_init(inner)
        }
        _ => false,
    }
}

fn match_new_display_ctor_with_args(expr: &Expr) -> Option<(&str, &[Expr], usize)> {
    match expr {
        Expr::NewBuiltin(ty, args, off)
        | Expr::NewClass(ty, args, off)
        | Expr::NewValue(ty, args, off) => Some((short_type_name(ty), args.as_slice(), *off)),
        _ => None,
    }
}

fn match_add_child_call(callee: &Expr) -> Option<Expr> {
    match callee {
        Expr::Name(n) if n == "addChild" || n == "addChildAt" => Some(Expr::Name("this".into())),
        Expr::Member(base, m) if m == "addChild" || m == "addChildAt" => Some((**base).clone()),
        _ => None,
    }
}

fn match_remove_child_call(callee: &Expr) -> Option<Expr> {
    match callee {
        Expr::Name(n) if n == "removeChild" => Some(Expr::Name("this".into())),
        Expr::Member(base, m) if m == "removeChild" => Some((**base).clone()),
        _ => None,
    }
}

pub(crate) fn match_graphics_method(callee: &Expr) -> Option<(Expr, &str)> {
    if let Expr::Member(g_base, method) = callee {
        match g_base.as_ref() {
            Expr::Name(n) if n == "graphics" => {
                return Some((Expr::Name("this".into()), method.as_str()));
            }
            Expr::Member(clip_base, g_prop) if g_prop == "graphics" => {
                return Some(((**clip_base).clone(), method.as_str()));
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn match_event_listener_call(callee: &Expr) -> Option<(Expr, bool)> {
    match callee {
        Expr::Name(n) if n == "addEventListener" => Some((Expr::Name("this".into()), false)),
        Expr::Name(n) if n == "removeEventListener" => Some((Expr::Name("this".into()), true)),
        Expr::Member(base, m) if m == "addEventListener" => Some(((**base).clone(), false)),
        Expr::Member(base, m) if m == "removeEventListener" => Some(((**base).clone(), true)),
        _ => None,
    }
}

pub(crate) fn is_stage_expr(expr: &Expr) -> bool {
    matches!(expr, Expr::Name(n) if n == "stage" || n == "Stage")
        || matches!(expr, Expr::Member(b, p) if matches!(b.as_ref(), Expr::Name(n) if n == "this") && p == "stage")
}

pub(crate) fn is_stage_non_null_check(cond: &Expr) -> bool {
    if let Expr::Binary(op, l, r) = cond
        && matches!(op.as_str(), "!=" | "!==")
    {
        let l_stage = is_stage_expr(l);
        let r_stage = is_stage_expr(r);
        let l_null = matches!(l.as_ref(), Expr::Literal(s) if s == "null")
            || matches!(l.as_ref(), Expr::Name(s) if s == "undefined");
        let r_null = matches!(r.as_ref(), Expr::Literal(s) if s == "null")
            || matches!(r.as_ref(), Expr::Name(s) if s == "undefined");
        return (l_stage && r_null) || (r_stage && l_null);
    }
    false
}

pub(crate) fn classify_as3_event_type(ev_arg: &Expr) -> Option<String> {
    if let Some(s) = super::hir::decode_string_literal(ev_arg) {
        return Some(s);
    }
    if let Expr::Member(base, prop) = ev_arg
        && let Expr::Name(cls) = base.as_ref()
    {
        return match (cls.as_str(), prop.as_str()) {
            ("Event", "ENTER_FRAME") => Some("enterFrame".into()),
            ("Event", "RESIZE") => Some("resize".into()),
            ("Event", "ADDED_TO_STAGE" | "ADDED" | "INIT") => Some("load".into()),
            ("Event", "COMPLETE") => Some("complete".into()),
            ("KeyboardEvent", "KEY_DOWN") => Some("keyDown".into()),
            ("KeyboardEvent", "KEY_UP") => Some("keyUp".into()),
            ("MouseEvent", "CLICK") => Some("click".into()),
            ("MouseEvent", "MOUSE_DOWN") => Some("mouseDown".into()),
            ("MouseEvent", "MOUSE_UP") => Some("mouseUp".into()),
            ("MouseEvent", "ROLL_OVER" | "MOUSE_OVER") => Some("rollOver".into()),
            ("MouseEvent", "ROLL_OUT" | "MOUSE_OUT") => Some("rollOut".into()),
            _ => None,
        };
    }
    None
}

fn is_keyboard_event_arg(ev_arg: &Expr) -> bool {
    matches!(
        classify_as3_event_type(ev_arg).as_deref(),
        Some("keyDown" | "keyUp")
    )
}

fn extract_fn_ident(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Name(n) => Some(n.clone()),
        Expr::Member(b, p) if matches!(b.as_ref(), Expr::Name(n) if n == "this") => Some(p.clone()),
        _ => None,
    }
}

fn is_geom_or_data_value_type(ty: &HirType) -> bool {
    match ty {
        HirType::Array | HirType::Vector(_) | HirType::String | HirType::Dictionary => true,
        HirType::Class(c) => matches!(
            short_type_name(c),
            "Point" | "Rectangle" | "Matrix" | "ColorTransform"
        ),
        _ => false,
    }
}

fn sanitize_ident_part(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() { "lbl".into() } else { out }
}

fn map_as3_event_constant(cls: &str, prop: &str) -> Option<&'static str> {
    match (cls, prop) {
        ("Event", "ENTER_FRAME") => Some("enterFrame"),
        ("Event", "RESIZE") => Some("resize"),
        ("Event", "ADDED_TO_STAGE") => Some("addedToStage"),
        ("Event", "ADDED") => Some("added"),
        ("Event", "REMOVED_FROM_STAGE") => Some("removedFromStage"),
        ("Event", "REMOVED") => Some("removed"),
        ("Event", "INIT") => Some("init"),
        ("Event", "COMPLETE") => Some("complete"),
        ("Event", "CHANGE") => Some("change"),
        ("Event", "OPEN") => Some("open"),
        ("Event", "CLOSE") => Some("close"),
        ("Event", "ACTIVATE") => Some("activate"),
        ("Event", "DEACTIVATE") => Some("deactivate"),
        ("Event", "SELECT") => Some("select"),
        ("Event", "CANCEL") => Some("cancel"),
        ("Event", "RENDER") => Some("render"),
        ("KeyboardEvent", "KEY_DOWN") => Some("keyDown"),
        ("KeyboardEvent", "KEY_UP") => Some("keyUp"),
        ("MouseEvent", "CLICK") => Some("click"),
        ("MouseEvent", "DOUBLE_CLICK") => Some("doubleClick"),
        ("MouseEvent", "MOUSE_DOWN") => Some("mouseDown"),
        ("MouseEvent", "MOUSE_UP") => Some("mouseUp"),
        ("MouseEvent", "MOUSE_MOVE") => Some("mouseMove"),
        ("MouseEvent", "MOUSE_WHEEL") => Some("mouseWheel"),
        ("MouseEvent", "ROLL_OVER") => Some("rollOver"),
        ("MouseEvent", "ROLL_OUT") => Some("rollOut"),
        ("MouseEvent", "MOUSE_OVER") => Some("mouseOver"),
        ("MouseEvent", "MOUSE_OUT") => Some("mouseOut"),
        ("TimerEvent", "TIMER") => Some("timer"),
        ("TimerEvent", "TIMER_COMPLETE") => Some("timerComplete"),
        ("FocusEvent", "FOCUS_IN") => Some("focusIn"),
        ("FocusEvent", "FOCUS_OUT") => Some("focusOut"),
        ("ProgressEvent", "PROGRESS") => Some("progress"),
        ("IOErrorEvent", "IO_ERROR") => Some("ioError"),
        ("TextEvent", "TEXT_INPUT") => Some("textInput"),
        ("TextEvent", "LINK") => Some("link"),
        _ => None,
    }
}

fn stmt_assigns_var(stmt: &Stmt, target: &str) -> bool {
    for expr in crate::actionscript::scope::expressions(stmt) {
        if expr_assigns_var(expr, target) {
            return true;
        }
    }
    if let Stmt::For(init, _, _, _) | Stmt::ForIn(init, _, _, _) = stmt.unlocated()
        && stmt_assigns_var(init, target)
    {
        return true;
    }
    for child in crate::actionscript::scope::statements(stmt) {
        if stmt_assigns_var(child, target) {
            return true;
        }
    }
    false
}

fn expr_assigns_var(expr: &Expr, target: &str) -> bool {
    match expr {
        Expr::Assign(_, lhs, _) | Expr::Update(_, lhs, _) => {
            if matches!(lhs.as_ref(), Expr::Name(n) if n == target) {
                return true;
            }
        }
        _ => {}
    }
    crate::actionscript::scope::children(expr)
        .into_iter()
        .any(|c| expr_assigns_var(c, target))
}

fn stmt_touches_display_list_or_events(stmt: &Stmt) -> bool {
    if matches!(
        stmt.unlocated(),
        Stmt::Return(_, _)
            | Stmt::Throw(_)
            | Stmt::Break(_)
            | Stmt::Continue(_)
            | Stmt::Try(_, _, _)
    ) {
        return true;
    }
    for expr in crate::actionscript::scope::expressions(stmt) {
        if expr_touches_display_list_or_events(expr) {
            return true;
        }
    }
    for child in crate::actionscript::scope::statements(stmt) {
        if stmt_touches_display_list_or_events(child) {
            return true;
        }
    }
    false
}

fn expr_touches_display_list_or_events(expr: &Expr) -> bool {
    match expr {
        Expr::Call(callee, _, _) => {
            let mname = match callee.as_ref() {
                Expr::Name(n) => Some(n.as_str()),
                Expr::Member(_, m) => Some(m.as_str()),
                _ => None,
            };
            if mname.is_some_and(|m| {
                matches!(
                    m,
                    "addChild"
                        | "addChildAt"
                        | "removeChild"
                        | "removeChildAt"
                        | "getChildAt"
                        | "getChildByName"
                        | "getChildIndex"
                        | "swapChildren"
                        | "addEventListener"
                        | "removeEventListener"
                        | "dispatchEvent"
                        | "hasEventListener"
                )
            }) {
                return true;
            }
        }
        Expr::Member(_, prop) => {
            if matches!(
                prop.as_str(),
                "parent" | "_parent" | "stage" | "numChildren"
            ) {
                return true;
            }
        }
        Expr::Name(n) => {
            if matches!(n.as_str(), "numChildren") {
                return true;
            }
        }
        _ => {}
    }
    crate::actionscript::scope::children(expr)
        .into_iter()
        .any(expr_touches_display_list_or_events)
}

fn indent_block(lines: &[&str], base_indent: usize) -> String {
    let pad = "    ".repeat(base_indent);
    lines
        .iter()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("{pad}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn stmts_return_value(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_returns_value)
}

fn stmt_returns_value(stmt: &Stmt) -> bool {
    match stmt.unlocated() {
        Stmt::Function(_) => false,
        Stmt::Return(Some(_), _) => true,
        other => crate::actionscript::scope::statements(other)
            .into_iter()
            .any(stmt_returns_value),
    }
}

#[allow(clippy::too_many_arguments)]
fn as2_shim_blocks(
    is_class: bool,
    call_pfx: &str,
    needs_event: bool,
    needs_staged: bool,
    needs_staged_bitmap: bool,
    needs_staged_textfield: bool,
    needs_error: bool,
) -> Vec<String> {
    let mut blocks = Vec::new();
    let fn_kw = if is_class {
        "private static function"
    } else {
        "function"
    };
    let base_indent = usize::from(is_class);

    if needs_error {
        blocks.push(indent_block(
            &[
                &format!("{fn_kw} _nfMakeError(errName:String, msg:Object):Error {{"),
                "    var e:Error = msg === undefined ? new Error() : new Error(String(msg));",
                "    e.name = errName;",
                "    return e;",
                "}",
            ],
            base_indent,
        ));
    }

    if needs_event {
        blocks.push(indent_block(
            &[
                &format!(
                    "{fn_kw} _nfAddListener(target:Object, evType:String, fn:Function, scopeObj:Object):Void {{"
                ),
                "    if (target == undefined || fn == undefined) {",
                "        return;",
                "    }",
                "    if (target.__nfListeners == undefined) {",
                "        target.__nfListeners = {};",
                "    }",
                "    var list:Array = target.__nfListeners[evType];",
                "    if (list == undefined) {",
                "        list = [];",
                "        target.__nfListeners[evType] = list;",
                "    }",
                "    var i:Number = 0;",
                "    while (i < list.length) {",
                "        if (list[i].fn === fn) {",
                "            return;",
                "        }",
                "        i++;",
                "    }",
                "    list.push({fn: fn, scope: scopeObj});",
                "}",
            ],
            base_indent,
        ));
        blocks.push(indent_block(
            &[
                &format!(
                    "{fn_kw} _nfRemoveListener(target:Object, evType:String, fn:Function):Void {{"
                ),
                "    if (target == undefined || target.__nfListeners == undefined) {",
                "        return;",
                "    }",
                "    var list:Array = target.__nfListeners[evType];",
                "    if (list == undefined) {",
                "        return;",
                "    }",
                "    var i:Number = 0;",
                "    while (i < list.length) {",
                "        if (list[i].fn === fn) {",
                "            list.splice(i, 1);",
                "            return;",
                "        }",
                "        i++;",
                "    }",
                "}",
            ],
            base_indent,
        ));
        blocks.push(indent_block(
            &[
                &format!("{fn_kw} _nfDispatchEvent(target:Object, ev:Object):Boolean {{"),
                "    if (ev == undefined) {",
                "        return false;",
                "    }",
                "    if (ev.target == undefined) {",
                "        ev.target = target;",
                "    }",
                "    ev.currentTarget = target;",
                "    if (target == undefined || target.__nfListeners == undefined) {",
                "        return true;",
                "    }",
                "    var list:Array = target.__nfListeners[ev.type];",
                "    if (list == undefined) {",
                "        return true;",
                "    }",
                "    var snap:Array = list.slice(0);",
                "    var i:Number = 0;",
                "    while (i < snap.length) {",
                "        var entry:Object = snap[i];",
                "        entry.fn.call(entry.scope, ev);",
                "        i++;",
                "    }",
                "    return true;",
                "}",
            ],
            base_indent,
        ));
        blocks.push(indent_block(
            &[
                &format!("{fn_kw} _nfHasListener(target:Object, evType:String):Boolean {{"),
                "    if (target == undefined || target.__nfListeners == undefined) {",
                "        return false;",
                "    }",
                "    var list:Array = target.__nfListeners[evType];",
                "    return list != undefined && list.length > 0;",
                "}",
            ],
            base_indent,
        ));
    }

    if needs_staged {
        blocks.push(indent_block(
            &[
                &format!(
                    "{fn_kw} _nfMakeStaged(kind:String, nameHint:Object, extra:Object):Object {{"
                ),
                "    var s:Object = {__nfStaged: true, __nfKind: kind, __nfName: nameHint, __nfExtra: extra, __nfOps: [], __nfKids: [], _x: 0, _y: 0, _xscale: 100, _yscale: 100, _alpha: 100, _rotation: 0, _visible: true};",
                "    s.clear = function():Void { s.__nfOps.push([\"clear\"]); };",
                "    s.beginFill = function(c:Number, a:Number):Void { s.__nfOps.push([\"beginFill\", c, a]); };",
                "    s.endFill = function():Void { s.__nfOps.push([\"endFill\"]); };",
                "    s.lineStyle = function(t:Number, c:Number, a:Number):Void { s.__nfOps.push([\"lineStyle\", t, c, a]); };",
                "    s.moveTo = function(x:Number, y:Number):Void { s.__nfOps.push([\"moveTo\", x, y]); };",
                "    s.lineTo = function(x:Number, y:Number):Void { s.__nfOps.push([\"lineTo\", x, y]); };",
                "    s.curveTo = function(cx:Number, cy:Number, ax:Number, ay:Number):Void { s.__nfOps.push([\"curveTo\", cx, cy, ax, ay]); };",
                "    s.setNewTextFormat = function(fmt:Object):Void { s.__nfOps.push([\"setNewTextFormat\", fmt]); };",
                "    s.setTextFormat = function(fmt:Object):Void { s.__nfOps.push([\"setTextFormat\", fmt]); };",
                "    s.removeMovieClip = function():Void {};",
                "    s.getNextHighestDepth = function():Number { return s.__nfKids.length; };",
                "    return s;",
                "}",
            ],
            base_indent,
        ));

        let mut attach_lines: Vec<String> = vec![
            format!("{fn_kw} _nfAttach(parentObj:Object, childObj:Object):Object {{"),
            "    if (parentObj == undefined || childObj == undefined) {".into(),
            "        return childObj;".into(),
            "    }".into(),
            "    var realParent:Object = parentObj.__nfReal != undefined ? parentObj.__nfReal : parentObj;".into(),
            "    if (realParent.__nfStaged) {".into(),
            "        realParent.__nfKids.push(childObj);".into(),
            "        childObj._parent = realParent;".into(),
            "        return childObj;".into(),
            "    }".into(),
            "    if (!childObj.__nfStaged) {".into(),
            "        return childObj.__nfReal != undefined ? childObj.__nfReal : childObj;".into(),
            "    }".into(),
            "    var depth:Number = realParent.getNextHighestDepth();".into(),
            "    var cname:String = childObj._name != undefined ? childObj._name : (childObj.__nfName != undefined ? childObj.__nfName : (\"_clip_\" + depth));".into(),
            "    var inst:Object;".into(),
            "    if (childObj.__nfKind == \"tf\") {".into(),
            "        inst = realParent.createTextField(cname, depth, 0, 0, 100, 100);".into(),
            "    } else if (childObj.__nfKind == \"link\") {".into(),
            "        inst = realParent.attachMovie(childObj.__nfExtra, cname, depth);".into(),
            "    } else {".into(),
            "        inst = realParent.createEmptyMovieClip(cname, depth);".into(),
        ];
        if needs_staged_bitmap {
            attach_lines.push("        if (childObj.__nfKind == \"bmp\" && childObj.__nfExtra != undefined && childObj.__nfExtra.bmd != undefined) {".into());
            attach_lines.push("            inst.attachBitmap(childObj.__nfExtra.bmd, 1, childObj.__nfExtra.snap, childObj.__nfExtra.smooth);".into());
            attach_lines.push("        }".into());
        }
        attach_lines.extend([
            "        if (childObj.__nfKind == \"ldr\") {".into(),
            "            inst.contentLoaderInfo = {_width: 0, _height: 0};".into(),
            "        } else if (childObj.__nfKind == \"vid\") {".into(),
            "            inst.attachVideo = function(_src:Object):Void {};".into(),
            "        }".into(),
            "    }".into(),
            "    var shimFns:Object = {clear: 1, beginFill: 1, endFill: 1, lineStyle: 1, moveTo: 1, lineTo: 1, curveTo: 1, setNewTextFormat: 1, setTextFormat: 1, removeMovieClip: 1, getNextHighestDepth: 1};".into(),
            "    for (var k:String in childObj) {".into(),
            "        if (k != \"__nfStaged\" && k != \"__nfKind\" && k != \"__nfName\" && k != \"__nfExtra\" && k != \"__nfOps\" && k != \"__nfKids\" && k != \"__nfReal\" && k != \"_parent\" && k != \"_name\" && shimFns[k] != 1) {".into(),
            "            inst[k] = childObj[k];".into(),
            "        }".into(),
            "    }".into(),
            "    var ops:Array = childObj.__nfOps;".into(),
            "    var oi:Number = 0;".into(),
            "    while (oi < ops.length) {".into(),
            "        var op:Array = ops[oi];".into(),
            "        var m:String = op[0];".into(),
            "        if (m == \"clear\") { inst.clear(); }".into(),
            "        else if (m == \"endFill\") { inst.endFill(); }".into(),
            "        else if (m == \"beginFill\") {".into(),
            "            if (op[2] == undefined) { inst.beginFill(op[1]); } else { inst.beginFill(op[1], op[2]); }".into(),
            "        }".into(),
            "        else if (m == \"lineStyle\") {".into(),
            "            if (op[1] == undefined) { inst.lineStyle(); }".into(),
            "            else if (op[3] == undefined) { inst.lineStyle(op[1], op[2]); }".into(),
            "            else { inst.lineStyle(op[1], op[2], op[3]); }".into(),
            "        }".into(),
            "        else if (m == \"moveTo\") { inst.moveTo(op[1], op[2]); }".into(),
            "        else if (m == \"lineTo\") { inst.lineTo(op[1], op[2]); }".into(),
            "        else if (m == \"curveTo\") { inst.curveTo(op[1], op[2], op[3], op[4]); }".into(),
        ]);
        if needs_staged_textfield {
            attach_lines.push(
                "        else if (m == \"setNewTextFormat\") { inst.setNewTextFormat(op[1]); }"
                    .into(),
            );
            attach_lines.push(
                "        else if (m == \"setTextFormat\") { inst.setTextFormat(op[1]); }".into(),
            );
        }
        attach_lines.extend([
            "        oi++;".into(),
            "    }".into(),
            "    childObj.__nfStaged = false;".into(),
            "    childObj.__nfReal = inst;".into(),
            "    var kids:Array = childObj.__nfKids;".into(),
            "    var ki:Number = 0;".into(),
            "    while (ki < kids.length) {".into(),
            format!("        {call_pfx}_nfAttach(inst, kids[ki]);"),
            "        ki++;".into(),
            "    }".into(),
        ]);
        if needs_event {
            attach_lines.push(format!(
                "    {call_pfx}_nfDispatchEvent(inst, {{type: \"added\"}});"
            ));
            attach_lines.push(format!(
                "    {call_pfx}_nfDispatchEvent(inst, {{type: \"addedToStage\"}});"
            ));
        }
        attach_lines.push("    return inst;".into());
        attach_lines.push("}".into());
        let attach_refs: Vec<&str> = attach_lines.iter().map(String::as_str).collect();
        blocks.push(indent_block(&attach_refs, base_indent));
    }

    blocks
}
