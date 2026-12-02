//! Static TypeScript type checker and analyzer over the Oxc AST.
//!
//! Validates primitive, literal, array (`T[]` / `Array<T>`), tuple, union (`A | B`),
//! intersection (`A & B`), object, interface, type alias, class (`extends` / `implements`),
//! and function (`(a: T) => R`) annotations before Oxc strips TypeScript syntax.

use crate::Diagnostic;
use neoflash_core::Script;
use oxc_ast::ast::*;
use oxc_span::GetSpan;
use std::collections::{BTreeMap, BTreeSet};

/// Element descriptor inside a TypeScript tuple type (`[A, B?, ...C[]]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TsTupleElement {
    pub ty: TsType,
    pub optional: bool,
    pub rest: bool,
}

/// Structured representation of a TypeScript static type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TsType {
    Number,
    String,
    Boolean,
    Void,
    Null,
    Undefined,
    Any,
    Unknown,
    Never,
    LiteralString(String),
    LiteralNumber(String),
    LiteralBoolean(bool),
    Array(Box<TsType>),
    Tuple(Vec<TsTupleElement>),
    Union(Vec<TsType>),
    Intersection(Vec<TsType>),
    Object(BTreeMap<String, TsPropertySig>),
    Function(TsFunctionSig),
    Named(String, Vec<TsType>),
    TypeParam(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TsPropertySig {
    pub ty: TsType,
    pub optional: bool,
    pub readonly: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TsFunctionSig {
    pub type_params: Vec<String>,
    pub params: Vec<TsType>,
    pub min_params: usize,
    pub rest_param: Option<Box<TsType>>,
    pub return_type: Box<TsType>,
}

impl TsFunctionSig {
    pub fn has_rest(&self) -> bool {
        self.rest_param.is_some()
    }
}

#[derive(Clone, Debug)]
pub struct TsVarInfo {
    pub ty: TsType,
    pub is_const: bool,
    pub span_offset: usize,
    pub used: bool,
    pub has_explicit_type: bool,
}

/// Exported types and value bindings of a TypeScript/JavaScript module.
#[derive(Clone, Debug, Default)]
pub struct ModuleTypeExports {
    pub values: BTreeMap<String, TsType>,
    pub types: BTreeMap<String, TsType>,
    pub type_params: BTreeMap<String, Vec<String>>,
    pub constructors: BTreeMap<String, TsFunctionSig>,
    pub class_parents: BTreeMap<String, (String, Vec<TsType>)>,
    pub class_interfaces: BTreeMap<String, Vec<(String, Vec<TsType>)>>,
    pub interface_extends: BTreeMap<String, Vec<(String, Vec<TsType>)>>,
    pub default_export: Option<TsType>,
}

impl TsType {
    pub fn display_name(&self) -> String {
        match self {
            Self::Number => "number".into(),
            Self::String => "string".into(),
            Self::Boolean => "boolean".into(),
            Self::Void => "void".into(),
            Self::Null => "null".into(),
            Self::Undefined => "undefined".into(),
            Self::Any => "any".into(),
            Self::Unknown => "unknown".into(),
            Self::Never => "never".into(),
            Self::LiteralString(s) => format!("{s:?}"),
            Self::LiteralNumber(n) => n.clone(),
            Self::LiteralBoolean(b) => b.to_string(),
            Self::Array(elem) => format!("{}[]", elem.display_name()),
            Self::Tuple(items) => {
                let inner: Vec<String> = items
                    .iter()
                    .map(|el| {
                        if el.rest {
                            format!("...{}", el.ty.display_name())
                        } else if el.optional {
                            format!("{}?", el.ty.display_name())
                        } else {
                            el.ty.display_name()
                        }
                    })
                    .collect();
                format!("[{}]", inner.join(", "))
            }
            Self::Union(parts) => {
                let inner: Vec<String> = parts.iter().map(Self::display_name).collect();
                inner.join(" | ")
            }
            Self::Intersection(parts) => {
                let inner: Vec<String> = parts.iter().map(Self::display_name).collect();
                inner.join(" & ")
            }
            Self::Object(props) => {
                if props.is_empty() {
                    "object".into()
                } else {
                    let fields: Vec<String> = props
                        .iter()
                        .map(|(k, v)| {
                            let opt = if v.optional { "?" } else { "" };
                            format!("{k}{opt}: {}", v.ty.display_name())
                        })
                        .collect();
                    format!("{{ {} }}", fields.join("; "))
                }
            }
            Self::Function(sig) => {
                let tparams = if sig.type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", sig.type_params.join(", "))
                };
                let mut params: Vec<String> = sig.params.iter().map(Self::display_name).collect();
                if let Some(rest) = &sig.rest_param {
                    params.push(format!("...{}[]", rest.display_name()));
                }
                format!(
                    "{tparams}({}) => {}",
                    params.join(", "),
                    sig.return_type.display_name()
                )
            }
            Self::Named(name, args) => {
                if args.is_empty() {
                    name.clone()
                } else {
                    let inner: Vec<String> = args.iter().map(Self::display_name).collect();
                    format!("{name}<{}>", inner.join(", "))
                }
            }
            Self::TypeParam(name) => name.clone(),
        }
    }

    pub fn substitute(&self, params: &[String], args: &[TsType]) -> Self {
        if params.is_empty() {
            return self.clone();
        }
        match self {
            Self::TypeParam(name) => params
                .iter()
                .position(|p| p == name)
                .map(|idx| args.get(idx).cloned().unwrap_or(Self::Any))
                .unwrap_or_else(|| self.clone()),
            Self::Array(elem) => Self::Array(Box::new(elem.substitute(params, args))),
            Self::Tuple(items) => Self::Tuple(
                items
                    .iter()
                    .map(|el| TsTupleElement {
                        ty: el.ty.substitute(params, args),
                        optional: el.optional,
                        rest: el.rest,
                    })
                    .collect(),
            ),
            Self::Union(parts) => {
                Self::Union(parts.iter().map(|p| p.substitute(params, args)).collect())
            }
            Self::Intersection(parts) => {
                Self::Intersection(parts.iter().map(|p| p.substitute(params, args)).collect())
            }
            Self::Object(props) => Self::Object(
                props
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            TsPropertySig {
                                ty: v.ty.substitute(params, args),
                                optional: v.optional,
                                readonly: v.readonly,
                            },
                        )
                    })
                    .collect(),
            ),
            Self::Function(sig) => Self::Function(sig.substitute(params, args)),
            Self::Named(name, targs) => Self::Named(
                name.clone(),
                targs.iter().map(|a| a.substitute(params, args)).collect(),
            ),
            other => other.clone(),
        }
    }

    /// Widen literal types for mutable bindings (`let x = 1` -> `number`).
    pub fn widen(&self) -> Self {
        match self {
            Self::LiteralNumber(_) => Self::Number,
            Self::LiteralString(_) => Self::String,
            Self::LiteralBoolean(_) => Self::Boolean,
            Self::Array(elem) => Self::Array(Box::new(elem.widen())),
            Self::Tuple(items) => Self::Tuple(
                items
                    .iter()
                    .map(|el| TsTupleElement {
                        ty: el.ty.widen(),
                        optional: el.optional,
                        rest: el.rest,
                    })
                    .collect(),
            ),
            Self::Union(parts) => {
                let mut out = Vec::new();
                for p in parts.iter().map(Self::widen) {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
                if out.len() == 1 {
                    out.into_iter().next().unwrap()
                } else {
                    Self::Union(out)
                }
            }
            other => other.clone(),
        }
    }
}

/// Compute Levenshtein edit distance between two strings.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// Find the closest identifier match within an edit distance threshold (`<= 2`).
pub fn suggest_identifier<'a>(
    typo: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<(&'a str, usize)> {
    if typo.len() < 2 {
        return None;
    }
    let max_dist = if typo.len() <= 2 { 1 } else { 2 };
    let mut best: Option<(&'a str, usize)> = None;
    for cand in candidates {
        if cand == typo || cand.starts_with("__nf") || cand.starts_with("__neoflash") {
            continue;
        }
        if cand.len().abs_diff(typo.len()) > max_dist {
            continue;
        }
        let dist = levenshtein_distance(typo, cand);
        if dist > 0 && dist <= max_dist && best.is_none_or(|(_, b_dist)| dist < b_dist) {
            best = Some((cand, dist));
        }
    }
    best
}

impl TsFunctionSig {
    pub fn substitute(&self, params: &[String], args: &[TsType]) -> Self {
        let shadowed: Vec<String> = params
            .iter()
            .filter(|p| !self.type_params.contains(p))
            .cloned()
            .collect();
        if shadowed.is_empty() {
            return self.clone();
        }
        let shadowed_args: Vec<TsType> = params
            .iter()
            .enumerate()
            .filter(|(_, p)| !self.type_params.contains(p))
            .map(|(i, _)| args.get(i).cloned().unwrap_or(TsType::Any))
            .collect();
        Self {
            type_params: self.type_params.clone(),
            params: self
                .params
                .iter()
                .map(|p| p.substitute(&shadowed, &shadowed_args))
                .collect(),
            min_params: self.min_params,
            rest_param: self
                .rest_param
                .as_ref()
                .map(|r| Box::new(r.substitute(&shadowed, &shadowed_args))),
            return_type: Box::new(self.return_type.substitute(&shadowed, &shadowed_args)),
        }
    }
}

fn is_builtin_type_name(name: &str) -> bool {
    matches!(
        name,
        "Object"
            | "Function"
            | "Boolean"
            | "Number"
            | "String"
            | "Symbol"
            | "BigInt"
            | "Array"
            | "ReadonlyArray"
            | "Record"
            | "Partial"
            | "Required"
            | "Readonly"
            | "Pick"
            | "Omit"
            | "Promise"
            | "Date"
            | "RegExp"
            | "Error"
            | "TypeError"
            | "RangeError"
            | "SyntaxError"
            | "ReferenceError"
            | "Map"
            | "Set"
            | "WeakMap"
            | "WeakSet"
            | "ArrayBuffer"
            | "DataView"
            | "Uint8Array"
            | "Uint8ClampedArray"
            | "Int8Array"
            | "Int16Array"
            | "Uint16Array"
            | "Int32Array"
            | "Uint32Array"
            | "Float32Array"
            | "Float64Array"
            | "HTMLElement"
            | "HTMLDivElement"
            | "HTMLSpanElement"
            | "HTMLButtonElement"
            | "HTMLInputElement"
            | "HTMLCanvasElement"
            | "HTMLImageElement"
            | "HTMLAudioElement"
            | "HTMLVideoElement"
            | "HTMLFormElement"
            | "HTMLAnchorElement"
            | "Element"
            | "Node"
            | "Document"
            | "Window"
            | "Event"
            | "MouseEvent"
            | "KeyboardEvent"
            | "PointerEvent"
            | "FocusEvent"
            | "TouchEvent"
            | "CustomEvent"
            | "EventTarget"
            | "CanvasRenderingContext2D"
            | "Audio"
            | "Image"
            | "URL"
            | "URLSearchParams"
            | "Request"
            | "Response"
            | "Headers"
            | "MovieClip"
            | "Sprite"
            | "DisplayObject"
            | "DisplayObjectContainer"
            | "InteractiveObject"
            | "SimpleButton"
            | "Button"
            | "TextField"
            | "TextFormat"
            | "TextFieldAutoSize"
            | "TextFormatAlign"
            | "Stage"
            | "Shape"
            | "Graphics"
            | "Bitmap"
            | "BitmapData"
            | "Point"
            | "Rectangle"
            | "Matrix"
            | "Vector3D"
            | "Matrix3D"
            | "ColorTransform"
            | "Sound"
            | "SoundChannel"
            | "SoundTransform"
            | "SoundMixer"
            | "Video"
            | "NetConnection"
            | "NetStream"
            | "Loader"
            | "LoaderInfo"
            | "URLRequest"
            | "URLLoader"
            | "URLVariables"
            | "LoadVars"
            | "Timer"
            | "TimerEvent"
            | "ByteArray"
            | "SharedObject"
            | "XML"
            | "XMLList"
            | "XMLNode"
            | "ExternalInterface"
            | "JSX.Element"
            | "React.ReactNode"
            | "React.JSX.Element"
    )
}

pub struct TypeChecker<'s> {
    script: &'s Script,
    prefix_len: usize,
    expr_depth: usize,
    pub types: BTreeMap<String, TsType>,
    pub generic_type_params: BTreeMap<String, Vec<String>>,
    pub type_param_scopes: Vec<BTreeSet<String>>,
    pub constructors: BTreeMap<String, TsFunctionSig>,
    pub class_parents: BTreeMap<String, (String, Vec<TsType>)>,
    pub class_interfaces: BTreeMap<String, Vec<(String, Vec<TsType>)>>,
    pub interface_extends: BTreeMap<String, Vec<(String, Vec<TsType>)>>,
    class_has_explicit_ctor: BTreeSet<String>,
    pub scopes: Vec<BTreeMap<String, TsVarInfo>>,
    pub return_stack: Vec<(TsType, bool)>,
    pub diagnostics: Vec<Diagnostic>,
    pub exports: ModuleTypeExports,
}

impl<'s> TypeChecker<'s> {
    pub fn new(script: &'s Script, prefix_len: usize) -> Self {
        let mut root_scope = BTreeMap::new();
        // Register standard globals so handlers and modules can call them while still
        // checking user-declared types strictly.
        for global in [
            "this",
            "window",
            "document",
            "globalThis",
            "console",
            "Math",
            "JSON",
            "Number",
            "String",
            "Boolean",
            "Object",
            "Array",
            "Date",
            "RegExp",
            "Error",
            "Promise",
            "Map",
            "Set",
            "WeakMap",
            "WeakSet",
            "Symbol",
            "BigInt",
            "Int32Array",
            "Uint8Array",
            "Float64Array",
            "ArrayBuffer",
            "Audio",
            "Image",
            "URL",
            "setTimeout",
            "clearTimeout",
            "setInterval",
            "clearInterval",
            "requestAnimationFrame",
            "cancelAnimationFrame",
            "fetch",
            "parseInt",
            "parseFloat",
            "isNaN",
            "isFinite",
            "encodeURI",
            "decodeURI",
            "encodeURIComponent",
            "decodeURIComponent",
            "trace",
            "play",
            "stop",
            "gotoAndPlay",
            "gotoAndStop",
            "nextFrame",
            "prevFrame",
            "stopAllSounds",
            "_root",
            "_parent",
            "event",
            "MovieClip",
            "Sprite",
            "TextField",
            "TextFormat",
            "TextFieldAutoSize",
            "TextFormatAlign",
            "SimpleButton",
            "Button",
            "Shape",
            "Bitmap",
            "BitmapData",
            "Video",
            "Sound",
            "SoundChannel",
            "SoundTransform",
            "SoundMixer",
            "Point",
            "Rectangle",
            "Matrix",
            "ColorTransform",
            "Stage",
            "Event",
            "MouseEvent",
            "KeyboardEvent",
            "FocusEvent",
            "Timer",
            "TimerEvent",
            "Loader",
            "URLRequest",
            "URLLoader",
            "SharedObject",
            "__nfJsx",
            "__nfFragment",
            "__nfProgram",
            "__nfDebug",
            "__nfDebugStep",
        ] {
            root_scope.insert(
                global.to_owned(),
                TsVarInfo {
                    ty: TsType::Any,
                    is_const: true,
                    span_offset: 0,
                    used: true,
                    has_explicit_type: true,
                },
            );
        }

        Self {
            script,
            prefix_len,
            expr_depth: 0,
            types: BTreeMap::new(),
            generic_type_params: BTreeMap::new(),
            type_param_scopes: Vec::new(),
            constructors: BTreeMap::new(),
            class_parents: BTreeMap::new(),
            class_interfaces: BTreeMap::new(),
            interface_extends: BTreeMap::new(),
            class_has_explicit_ctor: BTreeSet::new(),
            scopes: vec![root_scope],
            return_stack: Vec::new(),
            diagnostics: Vec::new(),
            exports: ModuleTypeExports::default(),
        }
    }

    pub fn import_binding(&mut self, local_name: String, ty: TsType) {
        if let Some(scope) = self.scopes.first_mut() {
            scope.insert(
                local_name,
                TsVarInfo {
                    ty,
                    is_const: true,
                    span_offset: 0,
                    used: false,
                    has_explicit_type: true,
                },
            );
        }
    }

    pub fn import_type(&mut self, local_name: String, ty: TsType) {
        self.types.insert(local_name, ty);
    }

    pub fn import_type_params(&mut self, local_name: String, params: Vec<String>) {
        if !params.is_empty() {
            self.generic_type_params.insert(local_name, params);
        }
    }

    pub fn import_constructor(&mut self, local_name: String, sig: TsFunctionSig) {
        self.constructors.insert(local_name, sig);
    }

    fn push_type_params(
        &mut self,
        decl: Option<&oxc_allocator::Box<'_, TSTypeParameterDeclaration<'_>>>,
    ) -> Vec<String> {
        let mut names = Vec::new();
        let mut set = BTreeSet::new();
        if let Some(tp) = decl {
            for p in &tp.params {
                let n = p.name.name.to_string();
                set.insert(n.clone());
                names.push(n);
            }
        }
        if !set.is_empty() {
            self.type_param_scopes.push(set);
        }
        names
    }

    fn push_type_param_names(&mut self, names: &[String]) {
        if !names.is_empty() {
            self.type_param_scopes
                .push(names.iter().cloned().collect::<BTreeSet<_>>());
        }
    }

    fn pop_type_params(&mut self, names: &[String]) {
        if !names.is_empty() {
            self.type_param_scopes.pop();
        }
    }

    fn is_type_param_in_scope(&self, name: &str) -> bool {
        self.type_param_scopes
            .iter()
            .rev()
            .any(|s| s.contains(name))
    }

    fn error(&mut self, span_start: u32, message: impl Into<String>) {
        let offset = (span_start as usize).saturating_sub(self.prefix_len);
        self.diagnostics
            .push(Diagnostic::at(self.script, offset, message));
    }

    fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    fn pop_scope(&mut self) -> BTreeMap<String, TsVarInfo> {
        self.scopes.pop().unwrap_or_default()
    }

    fn declare_var(
        &mut self,
        name: String,
        ty: TsType,
        is_const: bool,
        span_start: u32,
        has_explicit_type: bool,
    ) {
        let offset = (span_start as usize).saturating_sub(self.prefix_len);
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(
                name,
                TsVarInfo {
                    ty,
                    is_const,
                    span_offset: offset,
                    used: false,
                    has_explicit_type,
                },
            );
        }
    }

    fn lookup_var(&mut self, name: &str) -> Option<TsType> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(info) = scope.get_mut(name) {
                info.used = true;
                return Some(info.ty.clone());
            }
        }
        None
    }

    fn lookup_var_readonly(&self, name: &str) -> Option<&TsVarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
    }

    fn all_visible_names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for scope in &self.scopes {
            for k in scope.keys() {
                out.push(k.as_str());
            }
        }
        out
    }

    fn tuple_rest_elem_type(&self, rest_ty: &TsType) -> TsType {
        match self.resolve_type(rest_ty) {
            TsType::Array(elem) => *elem,
            TsType::Any => TsType::Any,
            other => other,
        }
    }

    fn resolve_type(&self, ty: &TsType) -> TsType {
        self.resolve_type_bounded(ty, 0)
    }

    fn resolve_type_bounded(&self, ty: &TsType, depth: usize) -> TsType {
        if depth >= 32 {
            return ty.clone();
        }
        match ty {
            TsType::Named(name, args) => {
                if let Some(resolved) = self.types.get(name) {
                    if let Some(tparams) = self.generic_type_params.get(name)
                        && !tparams.is_empty()
                    {
                        let resolved_args: Vec<TsType> = args
                            .iter()
                            .map(|a| self.resolve_type_bounded(a, depth + 1))
                            .collect();
                        let sub = resolved.substitute(tparams, &resolved_args);
                        if &sub == ty {
                            return ty.clone();
                        }
                        return self.resolve_type_bounded(&sub, depth + 1);
                    }
                    if args.is_empty() {
                        if resolved == ty {
                            return ty.clone();
                        }
                        return self.resolve_type_bounded(resolved, depth + 1);
                    }
                }
                ty.clone()
            }
            TsType::Array(inner) => {
                TsType::Array(Box::new(self.resolve_type_bounded(inner, depth + 1)))
            }
            TsType::Tuple(items) => TsType::Tuple(
                items
                    .iter()
                    .map(|el| TsTupleElement {
                        ty: self.resolve_type_bounded(&el.ty, depth + 1),
                        optional: el.optional,
                        rest: el.rest,
                    })
                    .collect(),
            ),
            TsType::Union(parts) => TsType::Union(
                parts
                    .iter()
                    .map(|p| self.resolve_type_bounded(p, depth + 1))
                    .collect(),
            ),
            TsType::Intersection(parts) => TsType::Intersection(
                parts
                    .iter()
                    .map(|p| self.resolve_type_bounded(p, depth + 1))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn parse_tuple_element(&mut self, el: &TSTupleElement<'_>) -> TsTupleElement {
        match el {
            TSTupleElement::TSOptionalType(opt) => TsTupleElement {
                ty: self.parse_ts_type(&opt.type_annotation),
                optional: true,
                rest: false,
            },
            TSTupleElement::TSRestType(rest) => TsTupleElement {
                ty: self.parse_ts_type(&rest.type_annotation),
                optional: false,
                rest: true,
            },
            TSTupleElement::TSNamedTupleMember(named) => {
                let mut inner = self.parse_tuple_element(&named.element_type);
                if named.optional {
                    inner.optional = true;
                }
                inner
            }
            _ => TsTupleElement {
                ty: self.parse_ts_type(el.to_ts_type()),
                optional: false,
                rest: false,
            },
        }
    }

    pub fn parse_ts_type(&mut self, ts_type: &TSType<'_>) -> TsType {
        match ts_type {
            TSType::TSNumberKeyword(_) => TsType::Number,
            TSType::TSStringKeyword(_) => TsType::String,
            TSType::TSBooleanKeyword(_) => TsType::Boolean,
            TSType::TSVoidKeyword(_) => TsType::Void,
            TSType::TSNullKeyword(_) => TsType::Null,
            TSType::TSUndefinedKeyword(_) => TsType::Undefined,
            TSType::TSAnyKeyword(_) => TsType::Any,
            TSType::TSUnknownKeyword(_) => TsType::Unknown,
            TSType::TSNeverKeyword(_) => TsType::Never,
            TSType::TSObjectKeyword(_) => TsType::Object(BTreeMap::new()),
            TSType::TSLiteralType(lit) => match &lit.literal {
                TSLiteral::StringLiteral(s) => TsType::LiteralString(s.value.to_string()),
                TSLiteral::NumericLiteral(n) => TsType::LiteralNumber(n.value.to_string()),
                TSLiteral::BooleanLiteral(b) => TsType::LiteralBoolean(b.value),
                TSLiteral::UnaryExpression(u) => {
                    if let Expression::NumericLiteral(n) = &u.argument {
                        TsType::LiteralNumber(format!("-{}", n.value))
                    } else {
                        TsType::Number
                    }
                }
                _ => TsType::Any,
            },
            TSType::TSArrayType(arr) => {
                let elem = self.parse_ts_type(&arr.element_type);
                TsType::Array(Box::new(elem))
            }
            TSType::TSTupleType(tuple) => {
                let elems = tuple
                    .element_types
                    .iter()
                    .map(|el| self.parse_tuple_element(el))
                    .collect();
                TsType::Tuple(elems)
            }
            TSType::TSUnionType(union) => {
                let parts = union.types.iter().map(|t| self.parse_ts_type(t)).collect();
                TsType::Union(parts)
            }
            TSType::TSIntersectionType(inter) => {
                let parts = inter.types.iter().map(|t| self.parse_ts_type(t)).collect();
                TsType::Intersection(parts)
            }
            TSType::TSParenthesizedType(paren) => self.parse_ts_type(&paren.type_annotation),
            TSType::TSTypeLiteral(lit) => {
                let props = self.parse_signatures(&lit.members);
                TsType::Object(props)
            }
            TSType::TSFunctionType(func) => {
                let tparams = self.push_type_params(func.type_parameters.as_ref());
                let mut sig =
                    self.parse_function_params_and_return(&func.params, Some(&func.return_type));
                self.pop_type_params(&tparams);
                sig.type_params = tparams;
                TsType::Function(sig)
            }
            TSType::TSTypeReference(type_ref) => {
                let name = ts_type_name_to_string(&type_ref.type_name);
                let type_args: Vec<TsType> = type_ref
                    .type_arguments
                    .as_ref()
                    .map(|params| {
                        params
                            .params
                            .iter()
                            .map(|t| self.parse_ts_type(t))
                            .collect()
                    })
                    .unwrap_or_default();
                match name.as_str() {
                    "number" | "Number" => TsType::Number,
                    "string" | "String" => TsType::String,
                    "boolean" | "Boolean" => TsType::Boolean,
                    "void" => TsType::Void,
                    "any" => TsType::Any,
                    "unknown" => TsType::Unknown,
                    "never" => TsType::Never,
                    "Array" | "ReadonlyArray" => {
                        let elem = type_args.into_iter().next().unwrap_or(TsType::Any);
                        TsType::Array(Box::new(elem))
                    }
                    _ => {
                        if type_args.is_empty() && self.is_type_param_in_scope(&name) {
                            return TsType::TypeParam(name);
                        }
                        if !self.types.contains_key(&name) && !is_builtin_type_name(&name) {
                            let candidates: Vec<&str> =
                                self.types.keys().map(String::as_str).collect();
                            let hint = suggest_identifier(&name, candidates)
                                .map(|(best, _)| format!(" Did you mean '{best}'?"))
                                .unwrap_or_default();
                            self.error(
                                type_ref.span.start,
                                format!("Cannot find type '{name}'.{hint}"),
                            );
                        }
                        TsType::Named(name, type_args)
                    }
                }
            }
            _ => TsType::Any,
        }
    }

    fn parse_signatures(&mut self, members: &[TSSignature<'_>]) -> BTreeMap<String, TsPropertySig> {
        let mut props = BTreeMap::new();
        for member in members {
            match member {
                TSSignature::TSPropertySignature(prop) => {
                    if let Some(key) = property_key_name(&prop.key) {
                        let ty = prop
                            .type_annotation
                            .as_ref()
                            .map(|ann| self.parse_ts_type(&ann.type_annotation))
                            .unwrap_or(TsType::Any);
                        props.insert(
                            key,
                            TsPropertySig {
                                ty,
                                optional: prop.optional,
                                readonly: prop.readonly,
                            },
                        );
                    }
                }
                TSSignature::TSMethodSignature(method) => {
                    if let Some(key) = property_key_name(&method.key) {
                        let tparams = self.push_type_params(method.type_parameters.as_ref());
                        let mut sig = self.parse_function_params_and_return(
                            &method.params,
                            method.return_type.as_ref(),
                        );
                        self.pop_type_params(&tparams);
                        sig.type_params = tparams;
                        props.insert(
                            key,
                            TsPropertySig {
                                ty: TsType::Function(sig),
                                optional: method.optional,
                                readonly: false,
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        props
    }

    fn parse_function_params_and_return(
        &mut self,
        params: &FormalParameters<'_>,
        return_type: Option<&oxc_allocator::Box<'_, TSTypeAnnotation<'_>>>,
    ) -> TsFunctionSig {
        let mut param_types = Vec::new();
        let mut min_params = 0usize;
        for param in &params.items {
            let ty = param
                .pattern
                .type_annotation
                .as_ref()
                .map(|ann| self.parse_ts_type(&ann.type_annotation))
                .unwrap_or(TsType::Any);
            let is_optional = param.pattern.optional
                || matches!(param.pattern.kind, BindingPatternKind::AssignmentPattern(_));
            if !is_optional {
                min_params = param_types.len() + 1;
            }
            param_types.push(ty);
        }
        let rest_param = params.rest.as_ref().map(|rest| {
            let ann_ty = rest
                .argument
                .type_annotation
                .as_ref()
                .map(|ann| self.parse_ts_type(&ann.type_annotation))
                .unwrap_or_else(|| TsType::Array(Box::new(TsType::Any)));
            Box::new(self.tuple_rest_elem_type(&ann_ty))
        });
        let ret = return_type
            .map(|ann| self.parse_ts_type(&ann.type_annotation))
            .unwrap_or(TsType::Any);
        TsFunctionSig {
            type_params: Vec::new(),
            params: param_types,
            min_params,
            rest_param,
            return_type: Box::new(ret),
        }
    }

    fn is_tuple_assignable(
        &self,
        s_elems: &[TsTupleElement],
        t_elems: &[TsTupleElement],
        active: &mut Vec<(TsType, TsType, usize)>,
        productive_steps: usize,
        depth: usize,
    ) -> bool {
        let s_has_rest = s_elems.iter().any(|e| e.rest);
        let t_rest_idx = t_elems.iter().position(|e| e.rest);
        if s_has_rest && t_rest_idx.is_none() {
            return false;
        }
        let t_min_required = t_elems.iter().filter(|e| !e.optional && !e.rest).count();
        let s_min_guaranteed = s_elems.iter().filter(|e| !e.optional && !e.rest).count();
        if s_min_guaranteed < t_min_required {
            // Check whether missing positions in `t_elems` accept `undefined`.
            if s_has_rest {
                return false;
            }
            for t_el in t_elems.iter().skip(s_min_guaranteed) {
                if !t_el.optional
                    && !t_el.rest
                    && !self.is_assignable_guarded(
                        &TsType::Undefined,
                        &t_el.ty,
                        active,
                        productive_steps + 1,
                        depth + 1,
                    )
                {
                    return false;
                }
            }
        }
        if t_rest_idx.is_none() {
            let s_fixed_max = s_elems.iter().filter(|e| !e.rest).count();
            if s_fixed_max > t_elems.len() {
                return false;
            }
        }
        let t_rest_elem = t_rest_idx.map(|ri| self.tuple_rest_elem_type(&t_elems[ri].ty));
        for (idx, s_el) in s_elems.iter().enumerate() {
            if s_el.rest {
                let Some(ref target_rest) = t_rest_elem else {
                    return false;
                };
                let s_rest_elem = self.tuple_rest_elem_type(&s_el.ty);
                if !self.is_assignable_guarded(
                    &s_rest_elem,
                    target_rest,
                    active,
                    productive_steps + 1,
                    depth + 1,
                ) {
                    return false;
                }
                if let Some(ri) = t_rest_idx {
                    for t_mid in t_elems.iter().take(ri).skip(idx) {
                        if !self.is_assignable_guarded(
                            &s_rest_elem,
                            &t_mid.ty,
                            active,
                            productive_steps + 1,
                            depth + 1,
                        ) {
                            return false;
                        }
                    }
                }
            } else {
                let target_slot: Option<(&TsType, bool)> = match t_rest_idx {
                    Some(ri) if idx >= ri => t_rest_elem.as_ref().map(|tr| (tr, true)),
                    _ => t_elems.get(idx).map(|te| (&te.ty, te.optional)),
                };
                let Some((t_ty, t_opt)) = target_slot else {
                    return false;
                };
                if !self.is_assignable_guarded(
                    &s_el.ty,
                    t_ty,
                    active,
                    productive_steps + 1,
                    depth + 1,
                ) {
                    return false;
                }
                if s_el.optional
                    && !t_opt
                    && !self.is_assignable_guarded(
                        &TsType::Undefined,
                        t_ty,
                        active,
                        productive_steps + 1,
                        depth + 1,
                    )
                {
                    return false;
                }
            }
        }
        true
    }

    fn type_args_assignable(
        &self,
        s_args: &[TsType],
        t_args: &[TsType],
        active: &mut Vec<(TsType, TsType, usize)>,
        productive_steps: usize,
        depth: usize,
    ) -> bool {
        if s_args.is_empty() || t_args.is_empty() {
            return true;
        }
        s_args.len() == t_args.len()
            && s_args.iter().zip(t_args.iter()).all(|(s, t)| {
                self.is_assignable_guarded(s, t, active, productive_steps + 1, depth + 1)
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn check_heritage_assignable(
        &self,
        s_name: &str,
        s_args: &[TsType],
        t_name: &str,
        t_args: &[TsType],
        active: &mut Vec<(TsType, TsType, usize)>,
        productive_steps: usize,
        depth: usize,
    ) -> Option<bool> {
        // BFS/DFS over instantiated `(type_name, inst_args)` across `class_parents`,
        // `class_interfaces`, and `interface_extends`.
        let mut queue: Vec<(String, Vec<TsType>)> = vec![(s_name.to_owned(), s_args.to_vec())];
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut matched_name = false;
        while let Some((cur_name, cur_args)) = queue.pop() {
            if !visited.insert(cur_name.clone()) {
                continue;
            }
            if cur_name == t_name {
                matched_name = true;
                if self.type_args_assignable(&cur_args, t_args, active, productive_steps, depth) {
                    return Some(true);
                }
            }
            let cur_tparams = self.generic_type_params.get(&cur_name);
            let inst = |raw_args: &[TsType]| -> Vec<TsType> {
                match cur_tparams {
                    Some(tp) if !tp.is_empty() => raw_args
                        .iter()
                        .map(|a| a.substitute(tp, &cur_args))
                        .collect(),
                    _ => raw_args.to_vec(),
                }
            };
            if let Some((parent_name, parent_args)) = self.class_parents.get(&cur_name) {
                queue.push((parent_name.clone(), inst(parent_args)));
            }
            if let Some(ifaces) = self.class_interfaces.get(&cur_name) {
                for (iface_name, iface_args) in ifaces {
                    queue.push((iface_name.clone(), inst(iface_args)));
                }
            }
            if let Some(exts) = self.interface_extends.get(&cur_name) {
                for (ext_name, ext_args) in exts {
                    queue.push((ext_name.clone(), inst(ext_args)));
                }
            }
        }
        if matched_name { Some(false) } else { None }
    }

    /// Check whether `source` is assignable to `target`.
    pub fn is_assignable(&self, source: &TsType, target: &TsType) -> bool {
        let mut active: Vec<(TsType, TsType, usize)> = Vec::new();
        self.is_assignable_guarded(source, target, &mut active, 0, 0)
    }

    fn is_assignable_guarded(
        &self,
        source: &TsType,
        target: &TsType,
        active: &mut Vec<(TsType, TsType, usize)>,
        productive_steps: usize,
        depth: usize,
    ) -> bool {
        if source == target {
            return true;
        }
        if depth >= 48 {
            return false;
        }
        if let Some((_, _, pushed_steps)) =
            active.iter().find(|(s, t, _)| s == source && t == target)
        {
            // Coinductive acceptance holds only when at least one guarded structural constructor
            // (`Object`, `Array`, `Tuple`, `Function`) intervened since the pair was pushed;
            // unguarded direct or mutually-recursive alias cycles (`Ping<T> = Pong<T>`) return false.
            return productive_steps > *pushed_steps;
        }
        active.push((source.clone(), target.clone(), productive_steps));
        let result = match (source, target) {
            (TsType::Any, _) | (_, TsType::Any) => true,
            (TsType::Never, _) => true,
            (_, TsType::Never) => false,
            (_, TsType::Unknown) => true,
            (TsType::Unknown, _) => false,
            (TsType::LiteralNumber(_), TsType::Number) => true,
            (TsType::LiteralString(_), TsType::String) => true,
            (TsType::LiteralBoolean(_), TsType::Boolean) => true,
            (TsType::Undefined, TsType::Void) | (TsType::Void, TsType::Undefined) => true,
            (TsType::Union(sources), target) => sources.iter().all(|s| {
                self.is_assignable_guarded(s, target, active, productive_steps, depth + 1)
            }),
            (source, TsType::Union(targets)) => {
                if let TsType::Named(s_name, _) = source
                    && let Some(TsType::Union(sources)) = self.types.get(s_name)
                {
                    let res = sources.iter().all(|s| {
                        self.is_assignable_guarded(s, target, active, productive_steps, depth + 1)
                    });
                    active.pop();
                    return res;
                }
                targets.iter().any(|t| {
                    self.is_assignable_guarded(source, t, active, productive_steps, depth + 1)
                })
            }
            (TsType::Intersection(sources), target) => sources.iter().any(|s| {
                self.is_assignable_guarded(s, target, active, productive_steps, depth + 1)
            }),
            (source, TsType::Intersection(targets)) => targets.iter().all(|t| {
                self.is_assignable_guarded(source, t, active, productive_steps, depth + 1)
            }),
            (TsType::Array(s_elem), TsType::Array(t_elem)) => {
                self.is_assignable_guarded(s_elem, t_elem, active, productive_steps + 1, depth + 1)
            }
            (TsType::Tuple(s_elems), TsType::Array(t_elem)) => s_elems.iter().all(|s| {
                let elem_ty = if s.rest {
                    self.tuple_rest_elem_type(&s.ty)
                } else {
                    s.ty.clone()
                };
                self.is_assignable_guarded(
                    &elem_ty,
                    t_elem,
                    active,
                    productive_steps + 1,
                    depth + 1,
                ) && (!s.optional
                    || self.is_assignable_guarded(
                        &TsType::Undefined,
                        t_elem,
                        active,
                        productive_steps + 1,
                        depth + 1,
                    ))
            }),
            (TsType::Tuple(s_elems), TsType::Tuple(t_elems)) => {
                self.is_tuple_assignable(s_elems, t_elems, active, productive_steps, depth)
            }
            (TsType::Named(s_name, s_args), TsType::Named(t_name, t_args)) => {
                if s_name == t_name {
                    let same_res =
                        self.type_args_assignable(s_args, t_args, active, productive_steps, depth);
                    active.pop();
                    return same_res;
                }
                if let Some(heritage_res) = self.check_heritage_assignable(
                    s_name,
                    s_args,
                    t_name,
                    t_args,
                    active,
                    productive_steps,
                    depth,
                ) {
                    active.pop();
                    return heritage_res;
                }
                // Structural comparison if either resolves to a registered interface/type alias/class.
                let s_resolved = self.types.get(s_name).map(|sr| {
                    self.generic_type_params
                        .get(s_name)
                        .map_or_else(|| sr.clone(), |tp| sr.substitute(tp, s_args))
                });
                let t_resolved = self.types.get(t_name).map(|tr| {
                    self.generic_type_params
                        .get(t_name)
                        .map_or_else(|| tr.clone(), |tp| tr.substitute(tp, t_args))
                });
                match (s_resolved, t_resolved) {
                    (Some(sr), Some(tr)) => {
                        self.is_assignable_guarded(&sr, &tr, active, productive_steps, depth + 1)
                    }
                    (Some(sr), None) => {
                        self.is_assignable_guarded(&sr, target, active, productive_steps, depth + 1)
                    }
                    (None, Some(tr)) => {
                        self.is_assignable_guarded(source, &tr, active, productive_steps, depth + 1)
                    }
                    (None, None) => false,
                }
            }
            (TsType::Named(s_name, s_args), target) => {
                if let Some(resolved) = self.types.get(s_name) {
                    let sub = self
                        .generic_type_params
                        .get(s_name)
                        .map_or_else(|| resolved.clone(), |tp| resolved.substitute(tp, s_args));
                    if &sub == source {
                        false
                    } else {
                        self.is_assignable_guarded(
                            &sub,
                            target,
                            active,
                            productive_steps,
                            depth + 1,
                        )
                    }
                } else {
                    is_builtin_type_name(s_name) && matches!(target, TsType::Object(_))
                }
            }
            (source, TsType::Named(t_name, t_args)) => {
                if t_name == "Record" {
                    let val_target = t_args.get(1).unwrap_or(&TsType::Any);
                    if let TsType::Object(props) = self.resolve_type_bounded(source, depth + 1) {
                        let rec_ok = props.values().all(|p| {
                            self.is_assignable_guarded(
                                &p.ty,
                                val_target,
                                active,
                                productive_steps + 1,
                                depth + 1,
                            )
                        });
                        active.pop();
                        return rec_ok;
                    }
                }
                if let Some(resolved) = self.types.get(t_name) {
                    let sub = self
                        .generic_type_params
                        .get(t_name)
                        .map_or_else(|| resolved.clone(), |tp| resolved.substitute(tp, t_args));
                    if &sub == target {
                        false
                    } else {
                        self.is_assignable_guarded(
                            source,
                            &sub,
                            active,
                            productive_steps,
                            depth + 1,
                        )
                    }
                } else {
                    false
                }
            }
            (TsType::Object(s_props), TsType::Object(t_props)) => {
                let mut ok = true;
                for (k, t_prop) in t_props {
                    match s_props.get(k) {
                        Some(s_prop) => {
                            if !self.is_assignable_guarded(
                                &s_prop.ty,
                                &t_prop.ty,
                                active,
                                productive_steps + 1,
                                depth + 1,
                            ) || (s_prop.optional
                                && !t_prop.optional
                                && !self.is_assignable_guarded(
                                    &TsType::Undefined,
                                    &t_prop.ty,
                                    active,
                                    productive_steps + 1,
                                    depth + 1,
                                ))
                            {
                                ok = false;
                                break;
                            }
                        }
                        None => {
                            if !t_prop.optional
                                && !self.is_assignable_guarded(
                                    &TsType::Undefined,
                                    &t_prop.ty,
                                    active,
                                    productive_steps + 1,
                                    depth + 1,
                                )
                            {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
                ok
            }
            (TsType::Function(raw_s_sig), TsType::Function(t_sig)) => {
                let s_sig = if !raw_s_sig.type_params.is_empty()
                    && raw_s_sig.type_params.len() == t_sig.type_params.len()
                {
                    let rename_args: Vec<TsType> = t_sig
                        .type_params
                        .iter()
                        .cloned()
                        .map(TsType::TypeParam)
                        .collect();
                    let tp = raw_s_sig.type_params.clone();
                    let mut inst = TsFunctionSig {
                        type_params: Vec::new(),
                        ..raw_s_sig.clone()
                    };
                    inst = inst.substitute(&tp, &rename_args);
                    inst.type_params = t_sig.type_params.clone();
                    inst
                } else if !raw_s_sig.type_params.is_empty() && t_sig.type_params.is_empty() {
                    let mut inferred = BTreeMap::new();
                    for (idx, t_param) in t_sig.params.iter().enumerate() {
                        if let Some(s_param) = raw_s_sig
                            .params
                            .get(idx)
                            .or(raw_s_sig.rest_param.as_deref())
                        {
                            unify_type_param(s_param, t_param, &mut inferred);
                        }
                    }
                    let tp = raw_s_sig.type_params.clone();
                    let targs: Vec<TsType> = tp
                        .iter()
                        .map(|p| inferred.remove(p).unwrap_or(TsType::Any))
                        .collect();
                    let inst = TsFunctionSig {
                        type_params: Vec::new(),
                        ..raw_s_sig.clone()
                    };
                    inst.substitute(&tp, &targs)
                } else {
                    raw_s_sig.clone()
                };

                if (s_sig.min_params > t_sig.params.len() && !t_sig.has_rest())
                    || (t_sig.has_rest() && !s_sig.has_rest())
                {
                    false
                } else {
                    let mut params_ok = true;
                    for (idx, t_param) in t_sig.params.iter().enumerate() {
                        if let Some(s_param) = s_sig.params.get(idx).or(s_sig.rest_param.as_deref())
                            && !self.is_assignable_guarded(
                                t_param,
                                s_param,
                                active,
                                productive_steps + 1,
                                depth + 1,
                            )
                        {
                            params_ok = false;
                            break;
                        }
                    }
                    if params_ok
                        && let (Some(s_rest), Some(t_rest)) =
                            (s_sig.rest_param.as_deref(), t_sig.rest_param.as_deref())
                        && !self.is_assignable_guarded(
                            t_rest,
                            s_rest,
                            active,
                            productive_steps + 1,
                            depth + 1,
                        )
                    {
                        params_ok = false;
                    }
                    if !params_ok {
                        false
                    } else if *t_sig.return_type == TsType::Void {
                        true
                    } else {
                        self.is_assignable_guarded(
                            &s_sig.return_type,
                            &t_sig.return_type,
                            active,
                            productive_steps + 1,
                            depth + 1,
                        )
                    }
                }
            }
            _ => false,
        };
        active.pop();
        result
    }

    fn seed_type_header(
        &mut self,
        name: String,
        tparams_decl: Option<&oxc_allocator::Box<'_, TSTypeParameterDeclaration<'_>>>,
        placeholder: TsType,
    ) {
        if let Some(tp) = tparams_decl {
            let names: Vec<String> = tp.params.iter().map(|p| p.name.name.to_string()).collect();
            if !names.is_empty() {
                self.generic_type_params.insert(name.clone(), names);
            }
        }
        self.types.entry(name).or_insert(placeholder);
    }

    /// Pre-collect top-level type declarations (interfaces, type aliases, classes, functions)
    /// in two passes so forward references and inherited generic contracts in any declaration
    /// order resolve accurately (`RT-51`).
    fn collect_declarations(&mut self, stmts: &[Statement<'_>], is_module_top: bool) {
        // Pass 1: Seed all type/interface/enum/class names and their generic type parameter lists
        // before resolving any type annotations or heritage clauses.
        let mut scope_interfaces = Vec::new();
        let mut scope_classes = Vec::new();
        for stmt in stmts {
            match stmt {
                Statement::TSInterfaceDeclaration(iface) => {
                    let n = iface.id.name.to_string();
                    scope_interfaces.push(n.clone());
                    self.seed_type_header(
                        n,
                        iface.type_parameters.as_ref(),
                        TsType::Object(BTreeMap::new()),
                    );
                }
                Statement::TSTypeAliasDeclaration(alias) => {
                    self.seed_type_header(
                        alias.id.name.to_string(),
                        alias.type_parameters.as_ref(),
                        TsType::Any,
                    );
                }
                Statement::TSEnumDeclaration(enum_decl) => {
                    self.seed_type_header(
                        enum_decl.id.name.to_string(),
                        None,
                        TsType::Union(vec![TsType::Number, TsType::String]),
                    );
                }
                Statement::ClassDeclaration(class) => {
                    if let Some(id) = &class.id {
                        let n = id.name.to_string();
                        scope_classes.push(n.clone());
                        self.seed_type_header(
                            n,
                            class.type_parameters.as_ref(),
                            TsType::Object(BTreeMap::new()),
                        );
                    }
                }
                Statement::ExportNamedDeclaration(export) => {
                    if let Some(decl) = &export.declaration {
                        match decl {
                            Declaration::TSInterfaceDeclaration(iface) => {
                                let n = iface.id.name.to_string();
                                scope_interfaces.push(n.clone());
                                self.seed_type_header(
                                    n,
                                    iface.type_parameters.as_ref(),
                                    TsType::Object(BTreeMap::new()),
                                );
                            }
                            Declaration::TSTypeAliasDeclaration(alias) => {
                                self.seed_type_header(
                                    alias.id.name.to_string(),
                                    alias.type_parameters.as_ref(),
                                    TsType::Any,
                                );
                            }
                            Declaration::TSEnumDeclaration(enum_decl) => {
                                self.seed_type_header(
                                    enum_decl.id.name.to_string(),
                                    None,
                                    TsType::Union(vec![TsType::Number, TsType::String]),
                                );
                            }
                            Declaration::ClassDeclaration(class) => {
                                if let Some(id) = &class.id {
                                    let n = id.name.to_string();
                                    scope_classes.push(n.clone());
                                    self.seed_type_header(
                                        n,
                                        class.type_parameters.as_ref(),
                                        TsType::Object(BTreeMap::new()),
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(export) => {
                    if let ExportDefaultDeclarationKind::ClassDeclaration(class) =
                        &export.declaration
                        && let Some(id) = &class.id
                    {
                        let n = id.name.to_string();
                        scope_classes.push(n.clone());
                        self.seed_type_header(
                            n,
                            class.type_parameters.as_ref(),
                            TsType::Object(BTreeMap::new()),
                        );
                    }
                }
                _ => {}
            }
        }

        // Pass 2a: Resolve own bodies of enums, type aliases, interfaces, and classes.
        for stmt in stmts {
            match stmt {
                Statement::TSInterfaceDeclaration(iface) => {
                    self.register_interface(iface, is_module_top);
                }
                Statement::TSTypeAliasDeclaration(alias) => {
                    self.register_type_alias(alias, is_module_top);
                }
                Statement::TSEnumDeclaration(enum_decl) => {
                    self.register_enum(enum_decl, is_module_top);
                }
                Statement::ClassDeclaration(class) => {
                    self.register_class_header(class, is_module_top);
                }
                Statement::ExportNamedDeclaration(export) => {
                    if let Some(decl) = &export.declaration {
                        match decl {
                            Declaration::TSInterfaceDeclaration(iface) => {
                                self.register_interface(iface, true);
                            }
                            Declaration::TSTypeAliasDeclaration(alias) => {
                                self.register_type_alias(alias, true);
                            }
                            Declaration::TSEnumDeclaration(enum_decl) => {
                                self.register_enum(enum_decl, true);
                            }
                            Declaration::ClassDeclaration(class) => {
                                self.register_class_header(class, true);
                            }
                            _ => {}
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(export) => {
                    if let ExportDefaultDeclarationKind::ClassDeclaration(class) =
                        &export.declaration
                    {
                        self.register_class_header(class, true);
                    }
                }
                _ => {}
            }
        }

        // Pass 2b: Propagate inherited interface & class members (including forward-declared bases
        // and instantiated generic base type arguments) and inherited constructors.
        self.propagate_interface_inheritance(&scope_interfaces);
        self.propagate_class_inheritance(&scope_classes);

        // Pass 2c: Register function declarations and record module exports once all types/classes
        // in the scope have finalized definitions.
        for stmt in stmts {
            match stmt {
                Statement::FunctionDeclaration(func) => {
                    self.register_function_header(func, is_module_top);
                }
                Statement::ExportNamedDeclaration(export) => {
                    if let Some(decl) = &export.declaration {
                        match decl {
                            Declaration::TSInterfaceDeclaration(iface) => {
                                let name = iface.id.name.to_string();
                                if let Some(ty) = self.types.get(&name).cloned() {
                                    self.exports.types.insert(name.clone(), ty);
                                }
                                if let Some(tp) = self.generic_type_params.get(&name).cloned() {
                                    self.exports.type_params.insert(name.clone(), tp);
                                }
                                if let Some(exts) = self.interface_extends.get(&name).cloned() {
                                    self.exports.interface_extends.insert(name, exts);
                                }
                            }
                            Declaration::TSTypeAliasDeclaration(alias) => {
                                let name = alias.id.name.to_string();
                                if let Some(ty) = self.types.get(&name).cloned() {
                                    self.exports.types.insert(name.clone(), ty);
                                }
                                if let Some(tp) = self.generic_type_params.get(&name).cloned() {
                                    self.exports.type_params.insert(name, tp);
                                }
                            }
                            Declaration::TSEnumDeclaration(enum_decl) => {
                                let name = enum_decl.id.name.to_string();
                                if let Some(ty) = self.types.get(&name).cloned() {
                                    self.exports.types.insert(name.clone(), ty);
                                }
                                if let Some(info) = self.lookup_var_readonly(&name) {
                                    self.exports.values.insert(name, info.ty.clone());
                                }
                            }
                            Declaration::ClassDeclaration(class) => {
                                if let Some(id) = &class.id {
                                    let name = id.name.to_string();
                                    if let Some(ty) = self.types.get(&name).cloned() {
                                        self.exports.types.insert(name.clone(), ty);
                                        self.exports.values.insert(
                                            name.clone(),
                                            TsType::Named(name.clone(), Vec::new()),
                                        );
                                    }
                                    if let Some(tp) = self.generic_type_params.get(&name).cloned() {
                                        self.exports.type_params.insert(name.clone(), tp);
                                    }
                                    if let Some(ctor) = self.constructors.get(&name).cloned() {
                                        self.exports.constructors.insert(name.clone(), ctor);
                                    }
                                    if let Some(p) = self.class_parents.get(&name).cloned() {
                                        self.exports.class_parents.insert(name.clone(), p);
                                    }
                                    if let Some(i) = self.class_interfaces.get(&name).cloned() {
                                        self.exports.class_interfaces.insert(name, i);
                                    }
                                }
                            }
                            Declaration::FunctionDeclaration(func) => {
                                self.register_function_header(func, true);
                                if let Some(id) = &func.id {
                                    let name = id.name.to_string();
                                    if let Some(info) = self.lookup_var_readonly(&name) {
                                        self.exports.values.insert(name, info.ty.clone());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                        self.register_function_header(func, true);
                        let tparams = self.push_type_params(func.type_parameters.as_ref());
                        let mut sig = self.parse_function_params_and_return(
                            &func.params,
                            func.return_type.as_ref(),
                        );
                        self.pop_type_params(&tparams);
                        sig.type_params = tparams;
                        self.exports.default_export = Some(TsType::Function(sig));
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        if let Some(id) = &class.id {
                            let name = id.name.to_string();
                            self.exports.default_export = Some(TsType::Named(name, Vec::new()));
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn propagate_interface_inheritance(&mut self, names: &[String]) {
        for _ in 0..names.len().max(1) {
            let mut changed = false;
            for name in names {
                let Some(exts) = self.interface_extends.get(name).cloned() else {
                    continue;
                };
                let Some(TsType::Object(mut cur_props)) = self.types.get(name).cloned() else {
                    continue;
                };
                for (base_name, base_args) in exts {
                    let Some(base_ty) = self.types.get(&base_name) else {
                        continue;
                    };
                    let inst_ty = self
                        .generic_type_params
                        .get(&base_name)
                        .map_or_else(|| base_ty.clone(), |tp| base_ty.substitute(tp, &base_args));
                    if let TsType::Object(base_props) = inst_ty {
                        for (k, v) in base_props {
                            if let std::collections::btree_map::Entry::Vacant(e) =
                                cur_props.entry(k)
                            {
                                e.insert(v);
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    self.types.insert(name.clone(), TsType::Object(cur_props));
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn propagate_class_inheritance(&mut self, names: &[String]) {
        for _ in 0..names.len().max(1) {
            let mut changed = false;
            for class_name in names {
                let Some((parent_name, parent_args)) = self.class_parents.get(class_name).cloned()
                else {
                    continue;
                };
                if let Some(parent_ty) = self.types.get(&parent_name).cloned()
                    && let Some(TsType::Object(mut cur_props)) = self.types.get(class_name).cloned()
                {
                    let inst_parent = self.generic_type_params.get(&parent_name).map_or_else(
                        || parent_ty.clone(),
                        |tp| parent_ty.substitute(tp, &parent_args),
                    );
                    if let TsType::Object(parent_props) = inst_parent {
                        let mut prop_added = false;
                        for (k, v) in parent_props {
                            if let std::collections::btree_map::Entry::Vacant(e) =
                                cur_props.entry(k)
                            {
                                e.insert(v);
                                prop_added = true;
                            }
                        }
                        if prop_added {
                            self.types
                                .insert(class_name.clone(), TsType::Object(cur_props));
                            changed = true;
                        }
                    }
                }
                if !self.class_has_explicit_ctor.contains(class_name)
                    && let Some(parent_ctor) = self.constructors.get(&parent_name).cloned()
                {
                    let class_tparams = self
                        .generic_type_params
                        .get(class_name)
                        .cloned()
                        .unwrap_or_default();
                    let class_ret_args: Vec<TsType> = class_tparams
                        .iter()
                        .cloned()
                        .map(TsType::TypeParam)
                        .collect();
                    let mut inherited = match self.generic_type_params.get(&parent_name) {
                        Some(ptp) if !ptp.is_empty() => {
                            let base = TsFunctionSig {
                                type_params: Vec::new(),
                                ..parent_ctor
                            };
                            base.substitute(ptp, &parent_args)
                        }
                        _ => parent_ctor,
                    };
                    inherited.type_params = class_tparams;
                    inherited.return_type =
                        Box::new(TsType::Named(class_name.clone(), class_ret_args));
                    if self.constructors.get(class_name) != Some(&inherited) {
                        self.constructors.insert(class_name.clone(), inherited);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn register_interface(&mut self, iface: &TSInterfaceDeclaration<'_>, _export: bool) {
        let name = iface.id.name.to_string();
        let tparams = self.push_type_params(iface.type_parameters.as_ref());
        if !tparams.is_empty() {
            self.generic_type_params
                .insert(name.clone(), tparams.clone());
        }
        let mut props = match self.types.get(&name) {
            Some(TsType::Object(existing)) => existing.clone(),
            _ => BTreeMap::new(),
        };
        for (k, v) in self.parse_signatures(&iface.body.body) {
            props.insert(k, v);
        }
        let mut exts = self
            .interface_extends
            .get(&name)
            .cloned()
            .unwrap_or_default();
        for ext in &iface.extends {
            if let Some(ext_name) = expr_to_type_name(&ext.expression) {
                let ext_args: Vec<TsType> = ext
                    .type_arguments
                    .as_ref()
                    .map(|ta| ta.params.iter().map(|t| self.parse_ts_type(t)).collect())
                    .unwrap_or_default();
                exts.push((ext_name, ext_args));
            }
        }
        if !exts.is_empty() {
            self.interface_extends.insert(name.clone(), exts);
        }
        self.pop_type_params(&tparams);
        self.types.insert(name, TsType::Object(props));
    }

    fn register_type_alias(&mut self, alias: &TSTypeAliasDeclaration<'_>, _export: bool) {
        let name = alias.id.name.to_string();
        let tparams = self.push_type_params(alias.type_parameters.as_ref());
        if !tparams.is_empty() {
            self.generic_type_params
                .insert(name.clone(), tparams.clone());
        }
        let ty = self.parse_ts_type(&alias.type_annotation);
        self.pop_type_params(&tparams);
        self.types.insert(name, ty);
    }

    fn register_enum(&mut self, enum_decl: &TSEnumDeclaration<'_>, _export: bool) {
        let name = enum_decl.id.name.to_string();
        let mut props = BTreeMap::new();
        let mut saw_number = false;
        let mut saw_string = false;
        for member in &enum_decl.body.members {
            let member_name = match &member.id {
                TSEnumMemberName::Identifier(ident) => ident.name.to_string(),
                TSEnumMemberName::String(lit) | TSEnumMemberName::ComputedString(lit) => {
                    lit.value.to_string()
                }
                _ => continue,
            };
            let member_ty = match &member.initializer {
                Some(Expression::StringLiteral(_)) => {
                    saw_string = true;
                    TsType::String
                }
                _ => {
                    saw_number = true;
                    TsType::Number
                }
            };
            props.insert(
                member_name,
                TsPropertySig {
                    ty: member_ty,
                    optional: false,
                    readonly: true,
                },
            );
        }
        let enum_ty = match (saw_number, saw_string) {
            (false, true) => TsType::String,
            (true, false) | (false, false) => TsType::Number,
            (true, true) => TsType::Union(vec![TsType::Number, TsType::String]),
        };
        self.types.insert(name.clone(), enum_ty);
        self.declare_var(
            name,
            TsType::Object(props),
            true,
            enum_decl.span.start,
            true,
        );
    }

    fn register_class_header(&mut self, class: &Class<'_>, _export: bool) {
        let Some(id) = &class.id else {
            return;
        };
        let class_name = id.name.to_string();
        let class_tparams = self.push_type_params(class.type_parameters.as_ref());
        if !class_tparams.is_empty() {
            self.generic_type_params
                .insert(class_name.clone(), class_tparams.clone());
        }
        let class_ret_args: Vec<TsType> = class_tparams
            .iter()
            .cloned()
            .map(TsType::TypeParam)
            .collect();
        self.types
            .entry(class_name.clone())
            .or_insert_with(|| TsType::Object(BTreeMap::new()));

        let mut props = BTreeMap::new();
        if let Some(super_expr) = &class.super_class
            && let Some(parent_name) = expr_to_type_name(super_expr)
        {
            let super_args: Vec<TsType> = class
                .super_type_arguments
                .as_ref()
                .map(|ta| ta.params.iter().map(|t| self.parse_ts_type(t)).collect())
                .unwrap_or_default();
            self.class_parents
                .insert(class_name.clone(), (parent_name, super_args));
        }
        let mut implemented = Vec::new();
        for imp in &class.implements {
            let iface_name = ts_type_name_to_string(&imp.expression);
            let iface_args: Vec<TsType> = imp
                .type_arguments
                .as_ref()
                .map(|ta| ta.params.iter().map(|t| self.parse_ts_type(t)).collect())
                .unwrap_or_default();
            implemented.push((iface_name, iface_args));
        }
        if !implemented.is_empty() {
            self.class_interfaces
                .insert(class_name.clone(), implemented);
        }

        let mut ctor_sig = TsFunctionSig {
            type_params: class_tparams.clone(),
            params: Vec::new(),
            min_params: 0,
            rest_param: None,
            return_type: Box::new(TsType::Named(class_name.clone(), class_ret_args.clone())),
        };
        let mut has_explicit_ctor = false;

        for elem in &class.body.body {
            match elem {
                ClassElement::PropertyDefinition(prop) => {
                    if let Some(key) = property_key_name(&prop.key) {
                        let ty = prop
                            .type_annotation
                            .as_ref()
                            .map(|ann| self.parse_ts_type(&ann.type_annotation))
                            .or_else(|| prop.value.as_ref().map(|v| self.infer_expr(v).widen()))
                            .unwrap_or(TsType::Any);
                        if !prop.r#static {
                            props.insert(
                                key,
                                TsPropertySig {
                                    ty,
                                    optional: prop.optional,
                                    readonly: prop.readonly,
                                },
                            );
                        }
                    }
                }
                ClassElement::MethodDefinition(method) => {
                    if method.kind == MethodDefinitionKind::Constructor {
                        has_explicit_ctor = true;
                        let mut sig =
                            self.parse_function_params_and_return(&method.value.params, None);
                        sig.type_params = class_tparams.clone();
                        sig.return_type =
                            Box::new(TsType::Named(class_name.clone(), class_ret_args.clone()));
                        ctor_sig = sig;
                        // Also collect parameter properties (`constructor(public x: number)`)
                        for param in &method.value.params.items {
                            if (param.accessibility.is_some() || param.readonly)
                                && let BindingPatternKind::BindingIdentifier(ident) =
                                    &param.pattern.kind
                            {
                                let ty = param
                                    .pattern
                                    .type_annotation
                                    .as_ref()
                                    .map(|ann| self.parse_ts_type(&ann.type_annotation))
                                    .unwrap_or(TsType::Any);
                                props.insert(
                                    ident.name.to_string(),
                                    TsPropertySig {
                                        ty,
                                        optional: param.pattern.optional,
                                        readonly: param.readonly,
                                    },
                                );
                            }
                        }
                    } else if let Some(key) = property_key_name(&method.key) {
                        let method_tparams =
                            self.push_type_params(method.value.type_parameters.as_ref());
                        let mut sig = self.parse_function_params_and_return(
                            &method.value.params,
                            method.value.return_type.as_ref(),
                        );
                        self.pop_type_params(&method_tparams);
                        sig.type_params = method_tparams;
                        if !method.r#static {
                            let ty = match method.kind {
                                MethodDefinitionKind::Get => (*sig.return_type).clone(),
                                MethodDefinitionKind::Set => {
                                    sig.params.first().cloned().unwrap_or(TsType::Any)
                                }
                                _ => TsType::Function(sig),
                            };
                            props.insert(
                                key,
                                TsPropertySig {
                                    ty,
                                    optional: method.optional,
                                    readonly: false,
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        if has_explicit_ctor {
            self.class_has_explicit_ctor.insert(class_name.clone());
        }
        self.pop_type_params(&class_tparams);
        self.types.insert(class_name.clone(), TsType::Object(props));
        self.constructors.insert(class_name.clone(), ctor_sig);
        self.declare_var(
            class_name.clone(),
            TsType::Named(class_name, Vec::new()),
            true,
            class.span.start,
            true,
        );
    }

    fn register_function_header(&mut self, func: &Function<'_>, _export: bool) {
        let Some(id) = &func.id else {
            return;
        };
        let tparams = self.push_type_params(func.type_parameters.as_ref());
        let mut sig =
            self.parse_function_params_and_return(&func.params, func.return_type.as_ref());
        self.pop_type_params(&tparams);
        sig.type_params = tparams;
        self.declare_var(
            id.name.to_string(),
            TsType::Function(sig),
            true,
            func.span.start,
            true,
        );
    }

    pub fn check_program(&mut self, program: &Program<'_>) {
        // If wrapped in `function __neoflash_handler__() { "use strict"; ... }`,
        // unwrap into its body so statements inside the handler are checked directly.
        if self.prefix_len > 0
            && program.body.len() == 1
            && let Statement::FunctionDeclaration(func) = &program.body[0]
            && func
                .id
                .as_ref()
                .is_some_and(|id| id.name == "__neoflash_handler__")
            && let Some(body) = &func.body
        {
            self.collect_declarations(&body.statements, false);
            for stmt in &body.statements {
                self.check_statement(stmt, false);
            }
            return;
        }

        self.collect_declarations(&program.body, true);
        for stmt in &program.body {
            self.check_statement(stmt, true);
        }
    }

    fn check_statement(&mut self, stmt: &Statement<'_>, is_module_top: bool) {
        match stmt {
            Statement::BlockStatement(block) => {
                self.push_scope();
                self.collect_declarations(&block.body, false);
                for inner in &block.body {
                    self.check_statement(inner, false);
                }
                self.pop_scope();
            }
            Statement::VariableDeclaration(decl) => {
                self.check_variable_declaration(decl, is_module_top);
            }
            Statement::FunctionDeclaration(func) => {
                self.check_function(func);
            }
            Statement::ClassDeclaration(class) => {
                self.check_class(class);
            }
            Statement::ReturnStatement(ret) => {
                let expected_hint = self.return_stack.last().map(|(e, _)| e.clone());
                let actual = ret
                    .argument
                    .as_ref()
                    .map(|arg| self.infer_expr_with_hint(arg, expected_hint.as_ref()))
                    .unwrap_or(TsType::Void);
                if let Some((expected, saw_return)) = self.return_stack.last_mut() {
                    let expected = expected.clone();
                    if ret.argument.is_some() {
                        *saw_return = true;
                    }
                    if expected == TsType::Void {
                        if ret.argument.is_some()
                            && !matches!(actual, TsType::Void | TsType::Undefined | TsType::Any)
                        {
                            self.error(
                                ret.span.start,
                                format!(
                                    "Type '{}' is not assignable to return type 'void'.",
                                    actual.display_name()
                                ),
                            );
                        }
                    } else if ret.argument.is_none()
                        && !self.is_assignable(&TsType::Undefined, &expected)
                    {
                        self.error(
                            ret.span.start,
                            format!(
                                "A function whose declared return type is '{}' must return a value.",
                                expected.display_name()
                            ),
                        );
                    } else if !self.is_assignable(&actual, &expected) {
                        self.error(
                            ret.span.start,
                            format!(
                                "Type '{}' is not assignable to return type '{}'.",
                                actual.display_name(),
                                expected.display_name()
                            ),
                        );
                    }
                }
            }
            Statement::ExpressionStatement(expr_stmt) => {
                self.infer_expr(&expr_stmt.expression);
            }
            Statement::IfStatement(if_stmt) => {
                self.infer_expr(&if_stmt.test);
                self.check_statement(&if_stmt.consequent, false);
                if let Some(alt) = &if_stmt.alternate {
                    self.check_statement(alt, false);
                }
            }
            Statement::WhileStatement(w) => {
                self.infer_expr(&w.test);
                self.check_statement(&w.body, false);
            }
            Statement::DoWhileStatement(d) => {
                self.check_statement(&d.body, false);
                self.infer_expr(&d.test);
            }
            Statement::ForStatement(f) => {
                self.push_scope();
                if let Some(ForStatementInit::VariableDeclaration(decl)) = &f.init {
                    self.check_variable_declaration(decl, false);
                } else if let Some(init) = &f.init
                    && let Some(expr) = init.as_expression()
                {
                    self.infer_expr(expr);
                }
                if let Some(test) = &f.test {
                    self.infer_expr(test);
                }
                if let Some(update) = &f.update {
                    self.infer_expr(update);
                }
                self.check_statement(&f.body, false);
                self.pop_scope();
            }
            Statement::ForInStatement(f) => {
                self.push_scope();
                self.infer_expr(&f.right);
                match &f.left {
                    ForStatementLeft::VariableDeclaration(decl) => {
                        let is_const = decl.kind == VariableDeclarationKind::Const;
                        for d in &decl.declarations {
                            if let BindingPatternKind::BindingIdentifier(id) = &d.id.kind {
                                let declared =
                                    d.id.type_annotation
                                        .as_ref()
                                        .map(|ann| self.parse_ts_type(&ann.type_annotation));
                                if let Some(ann_ty) = &declared
                                    && !self.is_assignable(&TsType::String, ann_ty)
                                {
                                    self.error(
                                        d.span.start,
                                        format!(
                                            "Type 'string' is not assignable to type '{}'.",
                                            ann_ty.display_name()
                                        ),
                                    );
                                }
                                self.declare_var(
                                    id.name.to_string(),
                                    declared.unwrap_or(TsType::String),
                                    is_const,
                                    d.span.start,
                                    d.id.type_annotation.is_some(),
                                );
                            }
                        }
                    }
                    _ => {
                        if let Some(AssignmentTarget::AssignmentTargetIdentifier(id)) =
                            f.left.as_assignment_target()
                        {
                            if let Some(info) = self.lookup_var_readonly(id.name.as_str()).cloned()
                            {
                                if info.is_const {
                                    self.error(
                                        id.span.start,
                                        format!(
                                            "Cannot assign to '{}' because it is a constant.",
                                            id.name
                                        ),
                                    );
                                } else if !self.is_assignable(&TsType::String, &info.ty) {
                                    self.error(
                                        id.span.start,
                                        format!(
                                            "Type 'string' is not assignable to type '{}'.",
                                            info.ty.display_name()
                                        ),
                                    );
                                }
                            } else {
                                self.error(
                                    id.span.start,
                                    format!("Cannot find name '{}'.", id.name),
                                );
                            }
                        }
                    }
                }
                self.check_statement(&f.body, false);
                self.pop_scope();
            }
            Statement::ForOfStatement(f) => {
                self.push_scope();
                let right_ty = self.infer_expr(&f.right);
                let elem_ty = match self.resolve_type(&right_ty) {
                    TsType::Array(elem) => *elem,
                    TsType::Tuple(items) => self.tuple_union_element_type(&items),
                    TsType::String => TsType::String,
                    _ => TsType::Any,
                };
                if let ForStatementLeft::VariableDeclaration(decl) = &f.left {
                    let is_const = decl.kind == VariableDeclarationKind::Const;
                    for d in &decl.declarations {
                        match &d.id.kind {
                            BindingPatternKind::BindingIdentifier(id) => {
                                let declared =
                                    d.id.type_annotation
                                        .as_ref()
                                        .map(|ann| self.parse_ts_type(&ann.type_annotation));
                                if let Some(ann_ty) = &declared
                                    && !self.is_assignable(&elem_ty, ann_ty)
                                {
                                    self.error(
                                        d.span.start,
                                        format!(
                                            "Type '{}' is not assignable to type '{}'.",
                                            elem_ty.display_name(),
                                            ann_ty.display_name()
                                        ),
                                    );
                                }
                                self.declare_var(
                                    id.name.to_string(),
                                    declared.unwrap_or(elem_ty.clone()),
                                    is_const,
                                    d.span.start,
                                    d.id.type_annotation.is_some(),
                                );
                            }
                            BindingPatternKind::ArrayPattern(arr) => {
                                let resolved_elem = self.resolve_type(&elem_ty);
                                for (idx, pat) in arr.elements.iter().enumerate() {
                                    if let Some(p) = pat
                                        && let BindingPatternKind::BindingIdentifier(id) = &p.kind
                                    {
                                        let item_ty = match &resolved_elem {
                                            TsType::Tuple(items) => {
                                                self.tuple_element_at(items, idx)
                                            }
                                            TsType::Array(inner) => (**inner).clone(),
                                            _ => TsType::Any,
                                        };
                                        self.declare_var(
                                            id.name.to_string(),
                                            item_ty,
                                            is_const,
                                            id.span.start,
                                            true,
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                } else if let Some(AssignmentTarget::AssignmentTargetIdentifier(id)) =
                    f.left.as_assignment_target()
                    && let Some(info) = self.lookup_var_readonly(id.name.as_str()).cloned()
                {
                    if info.is_const {
                        self.error(
                            id.span.start,
                            format!("Cannot assign to '{}' because it is a constant.", id.name),
                        );
                    } else if !self.is_assignable(&elem_ty, &info.ty) {
                        self.error(
                            id.span.start,
                            format!(
                                "Type '{}' is not assignable to type '{}'.",
                                elem_ty.display_name(),
                                info.ty.display_name()
                            ),
                        );
                    }
                }
                self.check_statement(&f.body, false);
                self.pop_scope();
            }
            Statement::LabeledStatement(lbl) => {
                self.check_statement(&lbl.body, false);
            }
            Statement::SwitchStatement(s) => {
                self.infer_expr(&s.discriminant);
                self.push_scope();
                for case in &s.cases {
                    if let Some(test) = &case.test {
                        self.infer_expr(test);
                    }
                    for inner in &case.consequent {
                        self.check_statement(inner, false);
                    }
                }
                self.pop_scope();
            }
            Statement::TryStatement(t) => {
                self.push_scope();
                for inner in &t.block.body {
                    self.check_statement(inner, false);
                }
                self.pop_scope();
                if let Some(handler) = &t.handler {
                    self.push_scope();
                    if let Some(param) = &handler.param
                        && let BindingPatternKind::BindingIdentifier(id) = &param.pattern.kind
                    {
                        let ty = param
                            .pattern
                            .type_annotation
                            .as_ref()
                            .map(|ann| self.parse_ts_type(&ann.type_annotation))
                            .unwrap_or(TsType::Any);
                        self.declare_var(id.name.to_string(), ty, false, param.span.start, true);
                    }
                    for inner in &handler.body.body {
                        self.check_statement(inner, false);
                    }
                    self.pop_scope();
                }
                if let Some(finalizer) = &t.finalizer {
                    self.push_scope();
                    for inner in &finalizer.body {
                        self.check_statement(inner, false);
                    }
                    self.pop_scope();
                }
            }
            Statement::ThrowStatement(th) => {
                self.infer_expr(&th.argument);
            }
            Statement::ExportNamedDeclaration(export) => {
                if let Some(decl) = &export.declaration {
                    match decl {
                        Declaration::VariableDeclaration(v) => {
                            self.check_variable_declaration(v, true);
                            for d in &v.declarations {
                                if let BindingPatternKind::BindingIdentifier(id) = &d.id.kind {
                                    let name = id.name.to_string();
                                    if let Some(info) = self.lookup_var_readonly(&name) {
                                        self.exports.values.insert(name, info.ty.clone());
                                    }
                                }
                            }
                        }
                        Declaration::FunctionDeclaration(f) => {
                            self.check_function(f);
                        }
                        Declaration::ClassDeclaration(c) => {
                            self.check_class(c);
                        }
                        _ => {}
                    }
                }
                for spec in &export.specifiers {
                    let local_name = spec.local.name().to_string();
                    let exported_name = spec.exported.name().to_string();
                    if let Some(ty) = self.lookup_var(&local_name) {
                        self.exports.values.insert(exported_name.clone(), ty);
                    }
                    if let Some(ty) = self.types.get(&local_name).cloned() {
                        self.exports.types.insert(exported_name, ty);
                    }
                }
            }
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    self.check_function(f);
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    self.check_class(c);
                }
                _ => {
                    if let Some(expr) = export.declaration.as_expression() {
                        let ty = self.infer_expr(expr);
                        self.exports.default_export = Some(ty);
                    }
                }
            },
            _ => {}
        }
    }

    fn tuple_element_at(&self, items: &[TsTupleElement], idx: usize) -> TsType {
        if let Some(rest_idx) = items.iter().position(|e| e.rest)
            && idx >= rest_idx
        {
            return self.tuple_rest_elem_type(&items[rest_idx].ty);
        }
        match items.get(idx) {
            Some(el) if el.optional => simplify_union(vec![el.ty.clone(), TsType::Undefined]),
            Some(el) => el.ty.clone(),
            None => TsType::Any,
        }
    }

    fn tuple_union_element_type(&self, items: &[TsTupleElement]) -> TsType {
        if items.is_empty() {
            return TsType::Any;
        }
        let mut parts = Vec::new();
        for el in items {
            if el.rest {
                parts.push(self.tuple_rest_elem_type(&el.ty));
            } else {
                parts.push(el.ty.clone());
                if el.optional {
                    parts.push(TsType::Undefined);
                }
            }
        }
        simplify_union(parts)
    }

    fn declare_binding_pattern(
        &mut self,
        pat: &BindingPattern<'_>,
        ty: &TsType,
        is_const: bool,
        has_explicit_type: bool,
    ) {
        match &pat.kind {
            BindingPatternKind::BindingIdentifier(id) => {
                self.declare_var(
                    id.name.to_string(),
                    ty.clone(),
                    is_const,
                    id.span.start,
                    has_explicit_type,
                );
            }
            BindingPatternKind::AssignmentPattern(assign) => {
                let default_ty = self.infer_expr(&assign.right).widen();
                let target_ty = if *ty == TsType::Any {
                    default_ty
                } else {
                    ty.clone()
                };
                self.declare_binding_pattern(&assign.left, &target_ty, is_const, true);
            }
            BindingPatternKind::ArrayPattern(arr) => {
                let resolved = self.resolve_type(ty);
                for (idx, elem_pat) in arr.elements.iter().enumerate() {
                    if let Some(p) = elem_pat {
                        let item_ty = match &resolved {
                            TsType::Tuple(items) => self.tuple_element_at(items, idx),
                            TsType::Array(inner) => (**inner).clone(),
                            _ => TsType::Any,
                        };
                        self.declare_binding_pattern(p, &item_ty, is_const, true);
                    }
                }
                if let Some(rest) = &arr.rest {
                    let rest_ty = match &resolved {
                        TsType::Array(inner) => TsType::Array(inner.clone()),
                        TsType::Tuple(items) => {
                            let elem = self.tuple_union_element_type(items);
                            TsType::Array(Box::new(elem))
                        }
                        _ => TsType::Array(Box::new(TsType::Any)),
                    };
                    self.declare_binding_pattern(&rest.argument, &rest_ty, is_const, true);
                }
            }
            BindingPatternKind::ObjectPattern(obj) => {
                let resolved = self.resolve_type(ty);
                for prop in &obj.properties {
                    let prop_ty = match (&resolved, property_key_name(&prop.key)) {
                        (TsType::Object(props), Some(k)) => {
                            props.get(&k).map_or(TsType::Any, |s| {
                                if s.optional {
                                    simplify_union(vec![s.ty.clone(), TsType::Undefined])
                                } else {
                                    s.ty.clone()
                                }
                            })
                        }
                        _ => TsType::Any,
                    };
                    self.declare_binding_pattern(&prop.value, &prop_ty, is_const, true);
                }
                if let Some(rest) = &obj.rest {
                    self.declare_binding_pattern(
                        &rest.argument,
                        &TsType::Object(BTreeMap::new()),
                        is_const,
                        true,
                    );
                }
            }
        }
    }

    fn check_variable_declaration(&mut self, decl: &VariableDeclaration<'_>, _is_top: bool) {
        let is_const = decl.kind == VariableDeclarationKind::Const;
        for d in &decl.declarations {
            let declared_ty =
                d.id.type_annotation
                    .as_ref()
                    .map(|ann| self.parse_ts_type(&ann.type_annotation));
            let init_ty = d
                .init
                .as_ref()
                .map(|init| self.infer_expr_with_hint(init, declared_ty.as_ref()));

            if let (Some(expected), Some(actual)) = (&declared_ty, &init_ty)
                && !self.is_assignable(actual, expected)
            {
                self.error(
                    d.init.as_ref().map_or(d.span.start, |e| e.span().start),
                    format!(
                        "Type '{}' is not assignable to type '{}'.",
                        actual.display_name(),
                        expected.display_name()
                    ),
                );
            }

            let final_ty = match (declared_ty, init_ty) {
                (Some(ann), _) => ann,
                (None, Some(inferred)) => {
                    if is_const {
                        inferred
                    } else {
                        inferred.widen()
                    }
                }
                (None, None) => TsType::Any,
            };

            self.declare_binding_pattern(
                &d.id,
                &final_ty,
                is_const,
                d.id.type_annotation.is_some(),
            );
        }
    }

    fn infer_expr_with_hint(&mut self, expr: &Expression<'_>, expected: Option<&TsType>) -> TsType {
        if let Expression::ParenthesizedExpression(p) = expr {
            return self.infer_expr_with_hint(&p.expression, expected);
        }
        if let Some(target) = expected {
            let resolved = self.resolve_type(target);
            match (expr, &resolved) {
                (Expression::ObjectExpression(obj), TsType::Object(expected_props))
                    if !expected_props.is_empty() =>
                {
                    let before = self.diagnostics.len();
                    self.check_object_literal_against_type(obj, target);
                    if self.diagnostics.len() == before {
                        return target.clone();
                    }
                    return self.infer_expr(expr);
                }
                (Expression::ObjectExpression(obj), TsType::Named(t_name, t_args))
                    if t_name == "Record" && t_args.len() == 2 =>
                {
                    let before = self.diagnostics.len();
                    for prop in &obj.properties {
                        match prop {
                            ObjectPropertyKind::ObjectProperty(p) => {
                                if let Some(key) = property_key_name(&p.key) {
                                    let val_ty =
                                        self.infer_expr_with_hint(&p.value, Some(&t_args[1]));
                                    if !self.is_assignable(&val_ty, &t_args[1]) {
                                        self.error(
                                            p.value.span().start,
                                            format!(
                                                "Type '{}' is not assignable to property '{}' of type '{}'.",
                                                val_ty.display_name(),
                                                key,
                                                t_args[1].display_name()
                                            ),
                                        );
                                    }
                                } else {
                                    self.infer_expr(&p.value);
                                }
                            }
                            ObjectPropertyKind::SpreadProperty(spread) => {
                                let spread_ty = self.infer_expr(&spread.argument);
                                if !self.is_assignable(&spread_ty, &resolved) {
                                    self.error(
                                        spread.span.start,
                                        format!(
                                            "Type '{}' is not assignable to '{}'.",
                                            spread_ty.display_name(),
                                            target.display_name()
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    if self.diagnostics.len() == before {
                        return target.clone();
                    }
                    return TsType::Any;
                }
                (Expression::ArrayExpression(arr), TsType::Tuple(elem_targets)) => {
                    let rest_pos = elem_targets.iter().position(|e| e.rest);
                    let rest_hint =
                        rest_pos.map(|ri| self.tuple_rest_elem_type(&elem_targets[ri].ty));
                    let mut elems = Vec::new();
                    for el in &arr.elements {
                        match el {
                            ArrayExpressionElement::SpreadElement(spread) => {
                                let spread_ty = self.infer_expr(&spread.argument);
                                match self.resolve_type(&spread_ty) {
                                    TsType::Tuple(sub_items) => elems.extend(sub_items),
                                    TsType::Array(inner) => elems.push(TsTupleElement {
                                        ty: TsType::Array(inner),
                                        optional: false,
                                        rest: true,
                                    }),
                                    TsType::Any => elems.push(TsTupleElement {
                                        ty: TsType::Array(Box::new(TsType::Any)),
                                        optional: false,
                                        rest: true,
                                    }),
                                    other => {
                                        self.error(
                                            spread.span.start,
                                            format!(
                                                "Spread element must have an array or tuple type, got '{}'.",
                                                other.display_name()
                                            ),
                                        );
                                    }
                                }
                            }
                            _ => {
                                if let Some(e) = el.as_expression() {
                                    let cur_idx = elems.len();
                                    let hint: Option<&TsType> = match rest_pos {
                                        Some(ri) if cur_idx >= ri => rest_hint.as_ref(),
                                        _ => elem_targets.get(cur_idx).map(|te| &te.ty),
                                    };
                                    let inferred = self.infer_expr_with_hint(e, hint);
                                    elems.push(TsTupleElement {
                                        ty: if hint.is_some() {
                                            inferred
                                        } else {
                                            inferred.widen()
                                        },
                                        optional: false,
                                        rest: false,
                                    });
                                }
                            }
                        }
                    }
                    return TsType::Tuple(elems);
                }
                (Expression::ArrayExpression(arr), TsType::Array(elem_target)) => {
                    let before = self.diagnostics.len();
                    for el in &arr.elements {
                        match el {
                            ArrayExpressionElement::SpreadElement(spread) => {
                                let spread_ty = self.infer_expr(&spread.argument);
                                match self.resolve_type(&spread_ty) {
                                    TsType::Array(inner) => {
                                        if !self.is_assignable(&inner, elem_target) {
                                            self.error(
                                                spread.span.start,
                                                format!(
                                                    "Type '{}' is not assignable to array element type '{}'.",
                                                    inner.display_name(),
                                                    elem_target.display_name()
                                                ),
                                            );
                                        }
                                    }
                                    TsType::Tuple(items) => {
                                        let item_union = self.tuple_union_element_type(&items);
                                        if !self.is_assignable(&item_union, elem_target) {
                                            self.error(
                                                spread.span.start,
                                                format!(
                                                    "Type '{}' is not assignable to array element type '{}'.",
                                                    item_union.display_name(),
                                                    elem_target.display_name()
                                                ),
                                            );
                                        }
                                    }
                                    TsType::Any => {}
                                    other => {
                                        self.error(
                                            spread.span.start,
                                            format!(
                                                "Spread element must have an array or tuple type, got '{}'.",
                                                other.display_name()
                                            ),
                                        );
                                    }
                                }
                            }
                            _ => {
                                if let Some(e) = el.as_expression() {
                                    let actual = self.infer_expr_with_hint(e, Some(elem_target));
                                    if !self.is_assignable(&actual, elem_target) {
                                        self.error(
                                            e.span().start,
                                            format!(
                                                "Type '{}' is not assignable to array element type '{}'.",
                                                actual.display_name(),
                                                elem_target.display_name()
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if self.diagnostics.len() == before {
                        return target.clone();
                    }
                    return TsType::Any;
                }
                (Expression::ArrowFunctionExpression(arrow), TsType::Function(exp_sig)) => {
                    return self.infer_arrow_function(arrow, Some(exp_sig));
                }
                _ => {}
            }
        }
        self.infer_expr(expr)
    }

    fn check_object_literal_against_type(&mut self, obj: &ObjectExpression<'_>, target: &TsType) {
        let resolved = self.resolve_type(target);
        let TsType::Object(expected_props) = resolved else {
            return;
        };
        if expected_props.is_empty() {
            return;
        }
        let mut provided = BTreeSet::new();
        let mut saw_any_spread = false;
        for prop in &obj.properties {
            match prop {
                ObjectPropertyKind::ObjectProperty(p) => {
                    if let Some(key) = property_key_name(&p.key) {
                        provided.insert(key.clone());
                        let prop_hint = expected_props.get(&key).map(|ep| ep.ty.clone());
                        let val_ty = self.infer_expr_with_hint(&p.value, prop_hint.as_ref());
                        if let Some(expected_prop) = expected_props.get(&key) {
                            if !self.is_assignable(&val_ty, &expected_prop.ty) {
                                self.error(
                                    p.value.span().start,
                                    format!(
                                        "Type '{}' is not assignable to property '{}' of type '{}'.",
                                        val_ty.display_name(),
                                        key,
                                        expected_prop.ty.display_name()
                                    ),
                                );
                            }
                        } else {
                            let candidates: Vec<&str> =
                                expected_props.keys().map(String::as_str).collect();
                            let hint = suggest_identifier(&key, candidates)
                                .map(|(best, _)| format!(" Did you mean '{best}'?"))
                                .unwrap_or_default();
                            self.error(
                                p.span.start,
                                format!(
                                    "Object literal may only specify known properties, and '{}' does not exist on type '{}'.{hint}",
                                    key,
                                    target.display_name()
                                ),
                            );
                        }
                    } else {
                        if p.computed
                            && let Some(expr_key) = p.key.as_expression()
                        {
                            self.infer_expr(expr_key);
                        }
                        self.infer_expr(&p.value);
                    }
                }
                ObjectPropertyKind::SpreadProperty(spread) => {
                    let spread_ty = self.infer_expr(&spread.argument);
                    match self.resolve_type(&spread_ty) {
                        TsType::Object(spread_props) => {
                            if spread_props.is_empty() {
                                // `object` keyword without known keys doesn't guarantee required fields
                            }
                            for (s_key, s_prop) in spread_props {
                                if !s_prop.optional {
                                    provided.insert(s_key.clone());
                                } else {
                                    provided.remove(&s_key);
                                }
                                if let Some(expected_prop) = expected_props.get(&s_key) {
                                    let opt_mismatch = s_prop.optional
                                        && !expected_prop.optional
                                        && !self
                                            .is_assignable(&TsType::Undefined, &expected_prop.ty);
                                    if !self.is_assignable(&s_prop.ty, &expected_prop.ty)
                                        || opt_mismatch
                                    {
                                        let actual_disp = if opt_mismatch {
                                            format!("{} | undefined", s_prop.ty.display_name())
                                        } else {
                                            s_prop.ty.display_name()
                                        };
                                        self.error(
                                            spread.span.start,
                                            format!(
                                                "Type '{}' is not assignable to property '{}' of type '{}'.",
                                                actual_disp,
                                                s_key,
                                                expected_prop.ty.display_name()
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        TsType::Any => {
                            saw_any_spread = true;
                        }
                        TsType::Named(n, _) if is_builtin_type_name(&n) => {
                            saw_any_spread = true;
                        }
                        other => {
                            self.error(
                                spread.span.start,
                                format!(
                                    "Spread types may only be created from object types, got '{}'.",
                                    other.display_name()
                                ),
                            );
                        }
                    }
                }
            }
        }
        if !saw_any_spread {
            for (req_key, req_prop) in &expected_props {
                if !req_prop.optional
                    && !self.is_assignable(&TsType::Undefined, &req_prop.ty)
                    && !provided.contains(req_key)
                {
                    self.error(
                        obj.span.start,
                        format!(
                            "Property '{}' is missing in object literal for type '{}'.",
                            req_key,
                            target.display_name()
                        ),
                    );
                }
            }
        }
    }

    fn check_function(&mut self, func: &Function<'_>) {
        let Some(body) = &func.body else {
            return;
        };
        let fn_tparams = self.push_type_params(func.type_parameters.as_ref());
        let sig = self.parse_function_params_and_return(&func.params, func.return_type.as_ref());
        self.push_scope();
        for param in &func.params.items {
            match &param.pattern.kind {
                BindingPatternKind::BindingIdentifier(id) => {
                    let ty = param
                        .pattern
                        .type_annotation
                        .as_ref()
                        .map(|ann| self.parse_ts_type(&ann.type_annotation))
                        .unwrap_or(TsType::Any);
                    self.declare_var(
                        id.name.to_string(),
                        ty,
                        false,
                        param.span.start,
                        param.pattern.type_annotation.is_some(),
                    );
                }
                BindingPatternKind::AssignmentPattern(assign) => {
                    let default_ty = self.infer_expr(&assign.right).widen();
                    let ty = param
                        .pattern
                        .type_annotation
                        .as_ref()
                        .or(assign.left.type_annotation.as_ref())
                        .map(|ann| self.parse_ts_type(&ann.type_annotation))
                        .unwrap_or(default_ty);
                    self.declare_binding_pattern(&assign.left, &ty, false, true);
                }
                _ => {
                    let ty = param
                        .pattern
                        .type_annotation
                        .as_ref()
                        .map(|ann| self.parse_ts_type(&ann.type_annotation))
                        .unwrap_or(TsType::Any);
                    self.declare_binding_pattern(
                        &param.pattern,
                        &ty,
                        false,
                        param.pattern.type_annotation.is_some(),
                    );
                }
            }
        }
        if let Some(rest) = &func.params.rest {
            let ty = rest
                .argument
                .type_annotation
                .as_ref()
                .map(|ann| self.parse_ts_type(&ann.type_annotation))
                .unwrap_or_else(|| TsType::Array(Box::new(TsType::Any)));
            self.declare_binding_pattern(&rest.argument, &ty, false, true);
        }

        let ret_ty = (*sig.return_type).clone();
        let requires_return = func.return_type.is_some()
            && !matches!(
                ret_ty,
                TsType::Void | TsType::Any | TsType::Unknown | TsType::Undefined
            )
            && !self.is_assignable(&TsType::Undefined, &ret_ty);
        self.return_stack.push((ret_ty.clone(), false));
        self.collect_declarations(&body.statements, false);
        for stmt in &body.statements {
            self.check_statement(stmt, false);
        }
        let (_, saw_return) = self.return_stack.pop().unwrap();
        if requires_return && !saw_return && !body_always_throws(&body.statements) {
            self.error(
                func.span.start,
                format!(
                    "Function declared with return type '{}' must return a value.",
                    ret_ty.display_name()
                ),
            );
        }
        self.pop_scope();
        self.pop_type_params(&fn_tparams);
    }

    fn check_class(&mut self, class: &Class<'_>) {
        let class_name = class
            .id
            .as_ref()
            .map(|id| id.name.to_string())
            .unwrap_or_default();
        let class_tparams = self.push_type_params(class.type_parameters.as_ref());
        let self_type_args: Vec<TsType> = class_tparams
            .iter()
            .cloned()
            .map(TsType::TypeParam)
            .collect();
        // Verify `extends` and `implements` contracts.
        if let Some(TsType::Object(class_props)) = self.types.get(&class_name).cloned() {
            if let Some((parent_name, parent_args)) = self.class_parents.get(&class_name).cloned()
                && let Some(parent_ty) = self.types.get(&parent_name).cloned()
            {
                let inst_parent = self.generic_type_params.get(&parent_name).map_or_else(
                    || parent_ty.clone(),
                    |tp| parent_ty.substitute(tp, &parent_args),
                );
                if let TsType::Object(parent_props) = inst_parent {
                    let parent_disp = TsType::Named(parent_name, parent_args).display_name();
                    for (member_name, class_prop) in &class_props {
                        if let Some(parent_prop) = parent_props.get(member_name)
                            && !self.is_assignable(&class_prop.ty, &parent_prop.ty)
                        {
                            self.error(
                                class.span.start,
                                format!(
                                    "Class '{class_name}' incorrectly extends base class '{parent_disp}': member '{member_name}' has type '{}', expected '{}'.",
                                    class_prop.ty.display_name(),
                                    parent_prop.ty.display_name()
                                ),
                            );
                        }
                    }
                }
            }
            for imp in &class.implements {
                let iface_name = ts_type_name_to_string(&imp.expression);
                let iface_args: Vec<TsType> = imp
                    .type_arguments
                    .as_ref()
                    .map(|ta| ta.params.iter().map(|t| self.parse_ts_type(t)).collect())
                    .unwrap_or_default();
                let resolved_iface = self.types.get(&iface_name).map(|ty| {
                    self.generic_type_params
                        .get(&iface_name)
                        .map_or_else(|| ty.clone(), |tp| ty.substitute(tp, &iface_args))
                });
                if let Some(TsType::Object(iface_props)) = resolved_iface {
                    for (member_name, iface_prop) in &iface_props {
                        if iface_prop.optional {
                            continue;
                        }
                        match class_props.get(member_name) {
                            None => {
                                self.error(
                                    class.span.start,
                                    format!(
                                        "Class '{class_name}' incorrectly implements interface '{iface_name}': property '{member_name}' is missing."
                                    ),
                                );
                            }
                            Some(class_prop) => {
                                if !self.is_assignable(&class_prop.ty, &iface_prop.ty)
                                    || (class_prop.optional
                                        && !self.is_assignable(&TsType::Undefined, &iface_prop.ty))
                                {
                                    self.error(
                                        class.span.start,
                                        format!(
                                            "Class '{class_name}' incorrectly implements interface '{iface_name}': member '{member_name}' has type '{}', expected '{}'.",
                                            class_prop.ty.display_name(),
                                            iface_prop.ty.display_name()
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // Check field initializers and method bodies with `this` bound to the class type.
        self.push_scope();
        if !class_name.is_empty() {
            self.declare_var(
                "this".into(),
                TsType::Named(class_name, self_type_args),
                true,
                class.span.start,
                true,
            );
        }
        for elem in &class.body.body {
            match elem {
                ClassElement::PropertyDefinition(prop) => {
                    if let (Some(ann), Some(val)) = (&prop.type_annotation, &prop.value) {
                        let expected = self.parse_ts_type(&ann.type_annotation);
                        let actual = self.infer_expr_with_hint(val, Some(&expected));
                        if !self.is_assignable(&actual, &expected) {
                            self.error(
                                val.span().start,
                                format!(
                                    "Type '{}' is not assignable to property type '{}'.",
                                    actual.display_name(),
                                    expected.display_name()
                                ),
                            );
                        }
                    } else if let Some(val) = &prop.value {
                        self.infer_expr(val);
                    }
                }
                ClassElement::MethodDefinition(method) => {
                    self.check_function(&method.value);
                }
                _ => {}
            }
        }
        self.pop_scope();
        self.pop_type_params(&class_tparams);
    }

    pub fn infer_expr(&mut self, expr: &Expression<'_>) -> TsType {
        if self.expr_depth > crate::MAX_WEB_AST_DEPTH {
            return TsType::Any;
        }
        self.expr_depth += 1;
        let out = self.infer_expr_inner(expr);
        self.expr_depth -= 1;
        out
    }

    fn infer_arrow_function(
        &mut self,
        arrow: &ArrowFunctionExpression<'_>,
        contextual_sig: Option<&TsFunctionSig>,
    ) -> TsType {
        let inherited_tparams: Vec<String> = if arrow.type_parameters.is_none() {
            contextual_sig
                .map(|cs| cs.type_params.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.push_type_param_names(&inherited_tparams);
        let explicit_tparams = self.push_type_params(arrow.type_parameters.as_ref());
        let mut sig =
            self.parse_function_params_and_return(&arrow.params, arrow.return_type.as_ref());
        sig.type_params = if !explicit_tparams.is_empty() {
            explicit_tparams.clone()
        } else {
            inherited_tparams.clone()
        };
        if let Some(cs) = contextual_sig {
            for (idx, param) in arrow.params.items.iter().enumerate() {
                if param.pattern.type_annotation.is_none()
                    && let Some(ctx_ty) = cs.params.get(idx).or(cs.rest_param.as_deref())
                    && let Some(slot) = sig.params.get_mut(idx)
                {
                    *slot = ctx_ty.clone();
                }
            }
            if let Some(rest) = &arrow.params.rest
                && rest.argument.type_annotation.is_none()
                && let Some(ctx_rest) = &cs.rest_param
            {
                sig.rest_param = Some(ctx_rest.clone());
            }
        }
        self.push_scope();
        for (idx, param) in arrow.params.items.iter().enumerate() {
            let param_ty = sig.params.get(idx).cloned().unwrap_or(TsType::Any);
            match &param.pattern.kind {
                BindingPatternKind::BindingIdentifier(id) => {
                    self.declare_var(
                        id.name.to_string(),
                        param_ty,
                        false,
                        param.span.start,
                        param.pattern.type_annotation.is_some() || contextual_sig.is_some(),
                    );
                }
                BindingPatternKind::AssignmentPattern(assign) => {
                    let default_ty = self.infer_expr(&assign.right).widen();
                    let ty = if param_ty == TsType::Any {
                        default_ty
                    } else {
                        param_ty
                    };
                    self.declare_binding_pattern(&assign.left, &ty, false, true);
                }
                _ => {
                    self.declare_binding_pattern(&param.pattern, &param_ty, false, true);
                }
            }
        }
        if let Some(rest) = &arrow.params.rest {
            let elem_ty = sig.rest_param.as_deref().cloned().unwrap_or(TsType::Any);
            self.declare_binding_pattern(
                &rest.argument,
                &TsType::Array(Box::new(elem_ty)),
                false,
                true,
            );
        }
        let ctx_ret_hint = if arrow.return_type.is_some() {
            Some((*sig.return_type).clone())
        } else {
            contextual_sig.map(|cs| (*cs.return_type).clone())
        };
        if arrow.expression {
            if let Some(Statement::ExpressionStatement(expr_stmt)) = arrow.body.statements.first() {
                let body_ty =
                    self.infer_expr_with_hint(&expr_stmt.expression, ctx_ret_hint.as_ref());
                if arrow.return_type.is_some() {
                    if !self.is_assignable(&body_ty, &sig.return_type) {
                        self.error(
                            expr_stmt.span.start,
                            format!(
                                "Type '{}' is not assignable to return type '{}'.",
                                body_ty.display_name(),
                                sig.return_type.display_name()
                            ),
                        );
                    }
                } else {
                    sig.return_type = Box::new(if contextual_sig.is_some() {
                        body_ty
                    } else {
                        body_ty.widen()
                    });
                }
            }
        } else {
            let ret_ty = ctx_ret_hint.unwrap_or_else(|| (*sig.return_type).clone());
            let has_explicit_ret = arrow.return_type.is_some();
            self.return_stack.push((ret_ty.clone(), false));
            for stmt in &arrow.body.statements {
                self.check_statement(stmt, false);
            }
            let (_, saw_return) = self.return_stack.pop().unwrap();
            if has_explicit_ret
                && !matches!(
                    ret_ty,
                    TsType::Void | TsType::Any | TsType::Unknown | TsType::Undefined
                )
                && !self.is_assignable(&TsType::Undefined, &ret_ty)
                && !saw_return
                && !body_always_throws(&arrow.body.statements)
            {
                self.error(
                    arrow.span.start,
                    format!(
                        "Function declared with return type '{}' must return a value.",
                        ret_ty.display_name()
                    ),
                );
            }
            if !has_explicit_ret && contextual_sig.is_some() {
                sig.return_type = Box::new(ret_ty);
            }
        }
        self.pop_scope();
        self.pop_type_params(&explicit_tparams);
        self.pop_type_params(&inherited_tparams);
        TsType::Function(sig)
    }

    fn combine_logical_and(&self, left: &TsType, right: &TsType) -> TsType {
        let resolved_left = self.resolve_type(left);
        if resolved_left == TsType::Any {
            return TsType::Any;
        }
        let mut outcomes = Vec::new();
        let mut can_be_truthy = false;
        collect_and_outcomes(&resolved_left, &mut outcomes, &mut can_be_truthy);
        if can_be_truthy {
            outcomes.push(right.clone());
        }
        simplify_union(outcomes)
    }

    fn combine_logical_or(&self, left: &TsType, right: &TsType) -> TsType {
        let resolved_left = self.resolve_type(left);
        if resolved_left == TsType::Any {
            return TsType::Any;
        }
        let mut outcomes = Vec::new();
        let mut can_be_falsy = false;
        collect_or_outcomes(&resolved_left, left, &mut outcomes, &mut can_be_falsy);
        if can_be_falsy {
            outcomes.push(right.clone());
        }
        simplify_union(outcomes)
    }

    fn combine_nullish_coalesce(&self, left: &TsType, right: &TsType) -> TsType {
        let resolved_left = self.resolve_type(left);
        if resolved_left == TsType::Any {
            return TsType::Any;
        }
        let mut outcomes = Vec::new();
        let mut can_be_nullish = false;
        collect_non_nullish(&resolved_left, left, &mut outcomes, &mut can_be_nullish);
        if can_be_nullish || outcomes.is_empty() {
            outcomes.push(right.clone());
        }
        simplify_union(outcomes)
    }

    fn collect_call_args(
        &mut self,
        arguments: &[Argument<'_>],
        non_generic_sig: Option<&TsFunctionSig>,
    ) -> Vec<CallArg> {
        let mut out = Vec::with_capacity(arguments.len());
        let mut saw_spread = false;
        for (idx, arg) in arguments.iter().enumerate() {
            match arg {
                Argument::SpreadElement(spread) => {
                    saw_spread = true;
                    let ty = self.infer_expr(&spread.argument);
                    out.push(CallArg::Spread(spread.span.start, ty));
                }
                _ => {
                    if let Some(e) = arg.as_expression() {
                        let hint = if saw_spread {
                            non_generic_sig.and_then(|s| s.rest_param.as_deref())
                        } else {
                            non_generic_sig
                                .and_then(|s| s.params.get(idx).or(s.rest_param.as_deref()))
                        };
                        out.push(CallArg::Single(
                            e.span().start,
                            self.infer_expr_with_hint(e, hint),
                        ));
                    }
                }
            }
        }
        out
    }

    fn infer_expr_inner(&mut self, expr: &Expression<'_>) -> TsType {
        match expr {
            Expression::NumericLiteral(n) => TsType::LiteralNumber(n.value.to_string()),
            Expression::StringLiteral(s) => TsType::LiteralString(s.value.to_string()),
            Expression::BooleanLiteral(b) => TsType::LiteralBoolean(b.value),
            Expression::NullLiteral(_) => TsType::Null,
            Expression::TemplateLiteral(tpl) => {
                for expr in &tpl.expressions {
                    self.infer_expr(expr);
                }
                TsType::String
            }
            Expression::Identifier(id) => {
                if id.name == "undefined" {
                    return TsType::Undefined;
                }
                if id.name == "NaN" || id.name == "Infinity" {
                    return TsType::Number;
                }
                if let Some(ty) = self.lookup_var(id.name.as_str()) {
                    ty
                } else {
                    let candidates = self.all_visible_names();
                    let hint = suggest_identifier(id.name.as_str(), candidates)
                        .map(|(best, _)| format!(" Did you mean '{best}'?"))
                        .unwrap_or_default();
                    self.error(
                        id.span.start,
                        format!("Cannot find name '{}'.{hint}", id.name),
                    );
                    TsType::Any
                }
            }
            Expression::ThisExpression(_) => self.lookup_var("this").unwrap_or(TsType::Any),
            Expression::ParenthesizedExpression(p) => self.infer_expr(&p.expression),
            Expression::TSAsExpression(as_expr) => {
                self.infer_expr(&as_expr.expression);
                self.parse_ts_type(&as_expr.type_annotation)
            }
            Expression::TSTypeAssertion(assert_expr) => {
                self.infer_expr(&assert_expr.expression);
                self.parse_ts_type(&assert_expr.type_annotation)
            }
            Expression::TSNonNullExpression(non_null) => self.infer_expr(&non_null.expression),
            Expression::ArrayExpression(arr) => {
                let mut elem_types = Vec::new();
                for el in &arr.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            let spread_ty = self.infer_expr(&spread.argument);
                            match self.resolve_type(&spread_ty) {
                                TsType::Array(inner) => elem_types.push(inner.widen()),
                                TsType::Tuple(items) => {
                                    elem_types.push(self.tuple_union_element_type(&items).widen());
                                }
                                TsType::Any => elem_types.push(TsType::Any),
                                other => {
                                    self.error(
                                        spread.span.start,
                                        format!(
                                            "Spread element must have an array or tuple type, got '{}'.",
                                            other.display_name()
                                        ),
                                    );
                                }
                            }
                        }
                        _ => {
                            if let Some(e) = el.as_expression() {
                                elem_types.push(self.infer_expr(e).widen());
                            }
                        }
                    }
                }
                if elem_types.is_empty() {
                    TsType::Array(Box::new(TsType::Any))
                } else {
                    TsType::Array(Box::new(simplify_union(elem_types)))
                }
            }
            Expression::ObjectExpression(obj) => {
                let mut props = BTreeMap::new();
                for prop in &obj.properties {
                    match prop {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if let Some(key) = property_key_name(&p.key) {
                                let ty = self.infer_expr(&p.value).widen();
                                props.insert(
                                    key,
                                    TsPropertySig {
                                        ty,
                                        optional: false,
                                        readonly: false,
                                    },
                                );
                            } else {
                                if p.computed
                                    && let Some(expr_key) = p.key.as_expression()
                                {
                                    self.infer_expr(expr_key);
                                }
                                self.infer_expr(&p.value);
                            }
                        }
                        ObjectPropertyKind::SpreadProperty(spread) => {
                            let spread_ty = self.infer_expr(&spread.argument);
                            match self.resolve_type(&spread_ty) {
                                TsType::Object(spread_props) => {
                                    for (k, sp) in spread_props {
                                        props.insert(
                                            k,
                                            TsPropertySig {
                                                ty: sp.ty,
                                                optional: sp.optional,
                                                readonly: false,
                                            },
                                        );
                                    }
                                }
                                TsType::Any => {}
                                TsType::Named(n, _) if is_builtin_type_name(&n) => {}
                                other => {
                                    self.error(
                                        spread.span.start,
                                        format!(
                                            "Spread types may only be created from object types, got '{}'.",
                                            other.display_name()
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
                TsType::Object(props)
            }
            Expression::UnaryExpression(u) => {
                let arg = self.infer_expr(&u.argument);
                match u.operator {
                    UnaryOperator::UnaryNegation
                    | UnaryOperator::UnaryPlus
                    | UnaryOperator::BitwiseNot => {
                        if !self.is_assignable(&arg, &TsType::Number) {
                            self.error(
                                u.span.start,
                                format!(
                                    "Unary '{}' requires a 'number' operand, got '{}'.",
                                    u.operator.as_str(),
                                    arg.display_name()
                                ),
                            );
                        }
                        TsType::Number
                    }
                    UnaryOperator::LogicalNot => TsType::Boolean,
                    UnaryOperator::Typeof => TsType::String,
                    UnaryOperator::Void => TsType::Undefined,
                    UnaryOperator::Delete => TsType::Boolean,
                }
            }
            Expression::UpdateExpression(up) => {
                let arg = match &up.argument {
                    SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                        self.lookup_var(id.name.as_str()).unwrap_or(TsType::Any)
                    }
                    SimpleAssignmentTarget::StaticMemberExpression(mem) => {
                        self.infer_expr(&mem.object);
                        TsType::Any
                    }
                    SimpleAssignmentTarget::ComputedMemberExpression(comp) => {
                        self.infer_expr(&comp.object);
                        self.infer_expr(&comp.expression);
                        TsType::Any
                    }
                    _ => TsType::Any,
                };
                if !self.is_assignable(&arg, &TsType::Number) {
                    self.error(
                        up.span.start,
                        format!(
                            "An arithmetic update operand must be of type 'number', got '{}'.",
                            arg.display_name()
                        ),
                    );
                }
                TsType::Number
            }
            Expression::BinaryExpression(_) => {
                let mut spine = Vec::new();
                let mut cur = expr;
                while let Expression::BinaryExpression(b) = cur {
                    spine.push((b.operator, b.span.start, &b.right));
                    cur = &b.left;
                }
                let mut acc = self.infer_expr(cur);
                for (operator, span_start, rhs) in spine.into_iter().rev() {
                    let left = acc;
                    let right = self.infer_expr(rhs);
                    acc = match operator {
                        BinaryOperator::Addition => {
                            let concat_allowed = TsType::Union(vec![
                                TsType::String,
                                TsType::Number,
                                TsType::Boolean,
                            ]);
                            if left == TsType::Any || right == TsType::Any {
                                TsType::Any
                            } else if self.is_assignable(&left, &TsType::Number)
                                && self.is_assignable(&right, &TsType::Number)
                            {
                                TsType::Number
                            } else if self.is_assignable(&left, &TsType::String)
                                || self.is_assignable(&right, &TsType::String)
                            {
                                if self.is_assignable(&left, &concat_allowed)
                                    && self.is_assignable(&right, &concat_allowed)
                                {
                                    TsType::String
                                } else {
                                    self.error(
                                        span_start,
                                        format!(
                                            "Operator '+' cannot be applied to types '{}' and '{}'.",
                                            left.display_name(),
                                            right.display_name()
                                        ),
                                    );
                                    TsType::String
                                }
                            } else {
                                self.error(
                                    span_start,
                                    format!(
                                        "Operator '+' cannot be applied to types '{}' and '{}'.",
                                        left.display_name(),
                                        right.display_name()
                                    ),
                                );
                                TsType::Any
                            }
                        }
                        BinaryOperator::Subtraction
                        | BinaryOperator::Multiplication
                        | BinaryOperator::Division
                        | BinaryOperator::Remainder
                        | BinaryOperator::Exponential
                        | BinaryOperator::BitwiseOR
                        | BinaryOperator::BitwiseXOR
                        | BinaryOperator::BitwiseAnd
                        | BinaryOperator::ShiftLeft
                        | BinaryOperator::ShiftRight
                        | BinaryOperator::ShiftRightZeroFill => {
                            if !self.is_assignable(&left, &TsType::Number)
                                || !self.is_assignable(&right, &TsType::Number)
                            {
                                self.error(
                                    span_start,
                                    format!(
                                        "Operator '{}' requires 'number' operands, got '{}' and '{}'.",
                                        operator.as_str(),
                                        left.display_name(),
                                        right.display_name()
                                    ),
                                );
                            }
                            TsType::Number
                        }
                        BinaryOperator::LessThan
                        | BinaryOperator::LessEqualThan
                        | BinaryOperator::GreaterThan
                        | BinaryOperator::GreaterEqualThan => {
                            let both_num = self.is_assignable(&left, &TsType::Number)
                                && self.is_assignable(&right, &TsType::Number);
                            let both_str = self.is_assignable(&left, &TsType::String)
                                && self.is_assignable(&right, &TsType::String);
                            if !both_num && !both_str && left != TsType::Any && right != TsType::Any
                            {
                                self.error(
                                    span_start,
                                    format!(
                                        "Operator '{}' cannot be applied to types '{}' and '{}'.",
                                        operator.as_str(),
                                        left.display_name(),
                                        right.display_name()
                                    ),
                                );
                            }
                            TsType::Boolean
                        }
                        BinaryOperator::Equality
                        | BinaryOperator::Inequality
                        | BinaryOperator::StrictEquality
                        | BinaryOperator::StrictInequality
                        | BinaryOperator::In
                        | BinaryOperator::Instanceof => TsType::Boolean,
                    };
                }
                acc
            }
            Expression::LogicalExpression(_) => {
                let mut spine = Vec::new();
                let mut cur = expr;
                while let Expression::LogicalExpression(l) = cur {
                    spine.push((l.operator, &l.right));
                    cur = &l.left;
                }
                let mut acc = self.infer_expr(cur);
                for (operator, rhs) in spine.into_iter().rev() {
                    let left = acc;
                    let right = self.infer_expr(rhs);
                    acc = match operator {
                        LogicalOperator::And => self.combine_logical_and(&left, &right),
                        LogicalOperator::Or => self.combine_logical_or(&left, &right),
                        LogicalOperator::Coalesce => self.combine_nullish_coalesce(&left, &right),
                    };
                }
                acc
            }
            Expression::ConditionalExpression(cond) => {
                self.infer_expr(&cond.test);
                let c = self.infer_expr(&cond.consequent);
                let a = self.infer_expr(&cond.alternate);
                simplify_union(vec![c, a])
            }
            Expression::AssignmentExpression(assign) => {
                let rhs = self.infer_expr(&assign.right);
                match &assign.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => {
                        if let Some(info) = self.lookup_var_readonly(id.name.as_str()).cloned() {
                            if info.is_const {
                                self.error(
                                    assign.span.start,
                                    format!(
                                        "Cannot assign to '{}' because it is a constant.",
                                        id.name
                                    ),
                                );
                            }
                            if assign.operator == AssignmentOperator::Assign {
                                if !self.is_assignable(&rhs, &info.ty) {
                                    self.error(
                                        assign.right.span().start,
                                        format!(
                                            "Type '{}' is not assignable to type '{}'.",
                                            rhs.display_name(),
                                            info.ty.display_name()
                                        ),
                                    );
                                }
                            } else if assign.operator == AssignmentOperator::Addition {
                                let valid_num = self.is_assignable(&info.ty, &TsType::Number)
                                    && self.is_assignable(&rhs, &TsType::Number);
                                let valid_str = self.is_assignable(&info.ty, &TsType::String)
                                    && (self.is_assignable(&rhs, &TsType::String)
                                        || self.is_assignable(&rhs, &TsType::Number));
                                if !valid_num && !valid_str && info.ty != TsType::Any {
                                    self.error(
                                        assign.right.span().start,
                                        format!(
                                            "Type '{}' is not assignable to type '{}'.",
                                            rhs.display_name(),
                                            info.ty.display_name()
                                        ),
                                    );
                                }
                            } else if !self.is_assignable(&rhs, &TsType::Number)
                                || !self.is_assignable(&info.ty, &TsType::Number)
                            {
                                self.error(
                                    assign.right.span().start,
                                    format!(
                                        "Operator '{}' requires 'number' operands, got '{}' and '{}'.",
                                        assign.operator.as_str(),
                                        info.ty.display_name(),
                                        rhs.display_name()
                                    ),
                                );
                            }
                        } else {
                            let candidates = self.all_visible_names();
                            let hint = suggest_identifier(id.name.as_str(), candidates)
                                .map(|(best, _)| format!(" Did you mean '{best}'?"))
                                .unwrap_or_default();
                            self.error(
                                id.span.start,
                                format!("Cannot find name '{}'.{hint}", id.name),
                            );
                        }
                    }
                    AssignmentTarget::StaticMemberExpression(member) => {
                        let obj_ty = self.infer_expr(&member.object);
                        let prop_name = member.property.name.as_str();
                        if let TsType::Object(props) = self.resolve_type(&obj_ty)
                            && !props.is_empty()
                        {
                            if let Some(prop_sig) = props.get(prop_name) {
                                if prop_sig.readonly {
                                    self.error(
                                        member.property.span.start,
                                        format!(
                                            "Cannot assign to '{prop_name}' because it is a read-only property."
                                        ),
                                    );
                                } else if assign.operator == AssignmentOperator::Assign
                                    && !self.is_assignable(&rhs, &prop_sig.ty)
                                {
                                    self.error(
                                        assign.right.span().start,
                                        format!(
                                            "Type '{}' is not assignable to property '{}' of type '{}'.",
                                            rhs.display_name(),
                                            prop_name,
                                            prop_sig.ty.display_name()
                                        ),
                                    );
                                }
                            } else {
                                let candidates: Vec<&str> =
                                    props.keys().map(String::as_str).collect();
                                let hint = suggest_identifier(prop_name, candidates)
                                    .map(|(best, _)| format!(" Did you mean '{best}'?"))
                                    .unwrap_or_default();
                                self.error(
                                    member.property.span.start,
                                    format!(
                                        "Property '{prop_name}' does not exist on type '{}'.{hint}",
                                        obj_ty.display_name()
                                    ),
                                );
                            }
                        }
                    }
                    AssignmentTarget::ComputedMemberExpression(comp) => {
                        let obj_ty = self.infer_expr(&comp.object);
                        let idx_ty = self.infer_expr(&comp.expression);
                        match self.resolve_type(&obj_ty) {
                            TsType::Array(elem_ty) => {
                                if !self.is_assignable(&idx_ty, &TsType::Number) {
                                    self.error(
                                        comp.expression.span().start,
                                        format!(
                                            "Array index must be of type 'number', got '{}'.",
                                            idx_ty.display_name()
                                        ),
                                    );
                                }
                                if assign.operator == AssignmentOperator::Assign
                                    && !self.is_assignable(&rhs, &elem_ty)
                                {
                                    self.error(
                                        assign.right.span().start,
                                        format!(
                                            "Type '{}' is not assignable to array element type '{}'.",
                                            rhs.display_name(),
                                            elem_ty.display_name()
                                        ),
                                    );
                                }
                            }
                            TsType::Named(name, args) if name == "Record" && args.len() == 2 => {
                                if !self.is_assignable(&idx_ty, &args[0]) {
                                    self.error(
                                        comp.expression.span().start,
                                        format!(
                                            "Record key must be of type '{}', got '{}'.",
                                            args[0].display_name(),
                                            idx_ty.display_name()
                                        ),
                                    );
                                }
                                if assign.operator == AssignmentOperator::Assign
                                    && !self.is_assignable(&rhs, &args[1])
                                {
                                    self.error(
                                        assign.right.span().start,
                                        format!(
                                            "Type '{}' is not assignable to Record value type '{}'.",
                                            rhs.display_name(),
                                            args[1].display_name()
                                        ),
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                rhs
            }
            Expression::StaticMemberExpression(member) => {
                let obj_ty = self.infer_expr(&member.object);
                let prop_name = member.property.name.as_str();
                match self.resolve_type(&obj_ty) {
                    TsType::Array(elem) => match prop_name {
                        "length" => TsType::Number,
                        "push" | "unshift" => TsType::Function(TsFunctionSig {
                            type_params: Vec::new(),
                            params: Vec::new(),
                            min_params: 0,
                            rest_param: Some(elem),
                            return_type: Box::new(TsType::Number),
                        }),
                        "pop" | "shift" => TsType::Function(TsFunctionSig {
                            type_params: Vec::new(),
                            params: Vec::new(),
                            min_params: 0,
                            rest_param: None,
                            return_type: Box::new(TsType::Union(vec![*elem, TsType::Undefined])),
                        }),
                        "join" => TsType::Function(TsFunctionSig {
                            type_params: Vec::new(),
                            params: vec![TsType::String],
                            min_params: 0,
                            rest_param: None,
                            return_type: Box::new(TsType::String),
                        }),
                        _ => TsType::Any,
                    },
                    TsType::String | TsType::LiteralString(_) => match prop_name {
                        "length" => TsType::Number,
                        "toUpperCase" | "toLowerCase" | "trim" | "slice" | "substring" => {
                            TsType::Function(TsFunctionSig {
                                type_params: Vec::new(),
                                params: Vec::new(),
                                min_params: 0,
                                rest_param: Some(Box::new(TsType::Any)),
                                return_type: Box::new(TsType::String),
                            })
                        }
                        _ => TsType::Any,
                    },
                    TsType::Object(props) if !props.is_empty() => {
                        if let Some(sig) = props.get(prop_name) {
                            if sig.optional {
                                simplify_union(vec![sig.ty.clone(), TsType::Undefined])
                            } else {
                                sig.ty.clone()
                            }
                        } else {
                            let candidates: Vec<&str> = props.keys().map(String::as_str).collect();
                            let hint = suggest_identifier(prop_name, candidates)
                                .map(|(best, _)| format!(" Did you mean '{best}'?"))
                                .unwrap_or_default();
                            self.error(
                                member.property.span.start,
                                format!(
                                    "Property '{prop_name}' does not exist on type '{}'.{hint}",
                                    obj_ty.display_name()
                                ),
                            );
                            TsType::Any
                        }
                    }
                    _ => TsType::Any,
                }
            }
            Expression::ComputedMemberExpression(comp) => {
                let obj_ty = self.infer_expr(&comp.object);
                let idx_ty = self.infer_expr(&comp.expression);
                match self.resolve_type(&obj_ty) {
                    TsType::Array(elem) => {
                        if !self.is_assignable(&idx_ty, &TsType::Number) {
                            self.error(
                                comp.expression.span().start,
                                format!(
                                    "Array index must be of type 'number', got '{}'.",
                                    idx_ty.display_name()
                                ),
                            );
                        }
                        *elem
                    }
                    TsType::Tuple(elems) => {
                        if !self.is_assignable(&idx_ty, &TsType::Number) {
                            self.error(
                                comp.expression.span().start,
                                format!(
                                    "Tuple index must be of type 'number', got '{}'.",
                                    idx_ty.display_name()
                                ),
                            );
                        }
                        if let Expression::NumericLiteral(n) = &comp.expression
                            && n.value >= 0.0
                        {
                            self.tuple_element_at(&elems, n.value as usize)
                        } else {
                            self.tuple_union_element_type(&elems)
                        }
                    }
                    TsType::Named(name, args) if name == "Record" && args.len() == 2 => {
                        if !self.is_assignable(&idx_ty, &args[0]) {
                            self.error(
                                comp.expression.span().start,
                                format!(
                                    "Record key must be of type '{}', got '{}'.",
                                    args[0].display_name(),
                                    idx_ty.display_name()
                                ),
                            );
                        }
                        args[1].clone()
                    }
                    _ => TsType::Any,
                }
            }
            Expression::CallExpression(call) => {
                let callee_ty = self.infer_expr(&call.callee);
                let resolved_callee = self.resolve_type(&callee_ty);
                let explicit_targs: Vec<TsType> = call
                    .type_arguments
                    .as_ref()
                    .map(|ta| ta.params.iter().map(|t| self.parse_ts_type(t)).collect())
                    .unwrap_or_default();
                let non_generic_sig = match &resolved_callee {
                    TsType::Function(raw_sig) if raw_sig.type_params.is_empty() => Some(raw_sig),
                    _ => None,
                };
                let arg_types = self.collect_call_args(&call.arguments, non_generic_sig);
                if let TsType::Function(raw_sig) = resolved_callee {
                    let sig = if !raw_sig.type_params.is_empty() {
                        let targs = if !explicit_targs.is_empty() {
                            explicit_targs
                        } else {
                            self.infer_generic_args(&raw_sig, &arg_types)
                        };
                        let tp = raw_sig.type_params.clone();
                        let mut inst = TsFunctionSig {
                            type_params: Vec::new(),
                            ..raw_sig
                        };
                        inst = inst.substitute(&tp, &targs);
                        inst
                    } else {
                        raw_sig
                    };
                    self.check_call_arguments(call.span.start, &sig, &arg_types);
                    (*sig.return_type).clone()
                } else {
                    TsType::Any
                }
            }
            Expression::NewExpression(new_expr) => {
                let explicit_targs: Vec<TsType> = new_expr
                    .type_arguments
                    .as_ref()
                    .map(|ta| ta.params.iter().map(|t| self.parse_ts_type(t)).collect())
                    .unwrap_or_default();
                let non_generic_ctor = match &new_expr.callee {
                    Expression::Identifier(id) => self
                        .constructors
                        .get(id.name.as_str())
                        .filter(|s| s.type_params.is_empty())
                        .cloned(),
                    _ => None,
                };
                let arg_types =
                    self.collect_call_args(&new_expr.arguments, non_generic_ctor.as_ref());
                if let Expression::Identifier(id) = &new_expr.callee {
                    let name = id.name.as_str();
                    if let Some(raw_sig) = self.constructors.get(name).cloned() {
                        let sig = if !raw_sig.type_params.is_empty() {
                            let targs = if !explicit_targs.is_empty() {
                                explicit_targs.clone()
                            } else {
                                self.infer_generic_args(&raw_sig, &arg_types)
                            };
                            let tp = raw_sig.type_params.clone();
                            let inst = TsFunctionSig {
                                type_params: Vec::new(),
                                ..raw_sig
                            };
                            inst.substitute(&tp, &targs)
                        } else {
                            raw_sig
                        };
                        self.check_call_arguments(new_expr.span.start, &sig, &arg_types);
                        return (*sig.return_type).clone();
                    }
                    return match name {
                        "Audio" => TsType::Named("HTMLAudioElement".into(), Vec::new()),
                        "Image" => TsType::Named("HTMLImageElement".into(), Vec::new()),
                        "Array" => TsType::Array(Box::new(
                            explicit_targs.into_iter().next().unwrap_or(TsType::Any),
                        )),
                        _ => TsType::Named(name.to_owned(), explicit_targs),
                    };
                }
                TsType::Any
            }
            Expression::ArrowFunctionExpression(arrow) => self.infer_arrow_function(arrow, None),
            Expression::FunctionExpression(func) => {
                let fn_tparams = self.push_type_params(func.type_parameters.as_ref());
                let mut sig =
                    self.parse_function_params_and_return(&func.params, func.return_type.as_ref());
                self.pop_type_params(&fn_tparams);
                sig.type_params = fn_tparams;
                self.check_function(func);
                TsType::Function(sig)
            }
            Expression::JSXElement(jsx) => {
                self.check_jsx_element(jsx);
                TsType::Named("JSX.Element".into(), Vec::new())
            }
            Expression::JSXFragment(frag) => {
                for child in &frag.children {
                    self.check_jsx_child(child);
                }
                TsType::Named("JSX.Element".into(), Vec::new())
            }
            _ => TsType::Any,
        }
    }

    fn check_jsx_element(&mut self, jsx: &JSXElement<'_>) {
        for attr in &jsx.opening_element.attributes {
            match attr {
                JSXAttributeItem::Attribute(a) => {
                    if let Some(JSXAttributeValue::ExpressionContainer(container)) = &a.value
                        && let Some(expr) = container.expression.as_expression()
                    {
                        self.infer_expr(expr);
                    }
                }
                JSXAttributeItem::SpreadAttribute(spread) => {
                    self.infer_expr(&spread.argument);
                }
            }
        }
        for child in &jsx.children {
            self.check_jsx_child(child);
        }
    }

    fn check_jsx_child(&mut self, child: &JSXChild<'_>) {
        match child {
            JSXChild::Element(el) => self.check_jsx_element(el),
            JSXChild::Fragment(frag) => {
                for c in &frag.children {
                    self.check_jsx_child(c);
                }
            }
            JSXChild::ExpressionContainer(container) => {
                if let Some(expr) = container.expression.as_expression() {
                    self.infer_expr(expr);
                }
            }
            _ => {}
        }
    }

    fn infer_generic_args(&self, sig: &TsFunctionSig, args: &[CallArg]) -> Vec<TsType> {
        let mut inferred = BTreeMap::new();
        let mut pos = 0usize;
        for arg in args {
            match arg {
                CallArg::Single(_, arg_ty) => {
                    if let Some(param_ty) = sig.params.get(pos).or(sig.rest_param.as_deref()) {
                        unify_type_param(param_ty, arg_ty, &mut inferred);
                    }
                    pos += 1;
                }
                CallArg::Spread(_, spread_ty) => match self.resolve_type(spread_ty) {
                    TsType::Tuple(elems) => {
                        for el in elems {
                            if el.rest {
                                let elem_ty = self.tuple_rest_elem_type(&el.ty);
                                if let Some(param_ty) =
                                    sig.params.get(pos).or(sig.rest_param.as_deref())
                                {
                                    unify_type_param(param_ty, &elem_ty, &mut inferred);
                                }
                            } else {
                                if let Some(param_ty) =
                                    sig.params.get(pos).or(sig.rest_param.as_deref())
                                {
                                    unify_type_param(param_ty, &el.ty, &mut inferred);
                                }
                                pos += 1;
                            }
                        }
                    }
                    TsType::Array(elem_ty) => {
                        if let Some(param_ty) = sig.params.get(pos).or(sig.rest_param.as_deref()) {
                            unify_type_param(param_ty, &elem_ty, &mut inferred);
                        }
                    }
                    _ => {}
                },
            }
        }
        sig.type_params
            .iter()
            .map(|tp| inferred.remove(tp).unwrap_or(TsType::Any))
            .collect()
    }

    fn report_arity_error(&mut self, call_span: u32, sig: &TsFunctionSig, actual_count: usize) {
        let max_params = sig.params.len();
        let expected_str = if sig.min_params == max_params && !sig.has_rest() {
            format!("{}", sig.min_params)
        } else if sig.has_rest() {
            format!("at least {}", sig.min_params)
        } else {
            format!("{}-{}", sig.min_params, max_params)
        };
        self.error(
            call_span,
            format!("Expected {expected_str} argument(s), but got {actual_count}."),
        );
    }

    fn check_call_arguments(&mut self, call_span: u32, sig: &TsFunctionSig, args: &[CallArg]) {
        let max_params = sig.params.len();
        let mut min_args = 0usize;
        let mut max_args: Option<usize> = Some(0);
        let mut type_checks: Vec<(u32, TsType, TsType)> = Vec::new();
        let mut saw_invalid_spread = false;

        for arg in args {
            match arg {
                CallArg::Single(span, arg_ty) => {
                    let cur_idx = max_args.unwrap_or(min_args);
                    if let Some(param_ty) = sig.params.get(cur_idx).or(sig.rest_param.as_deref()) {
                        type_checks.push((*span, arg_ty.clone(), param_ty.clone()));
                    }
                    min_args += 1;
                    if let Some(m) = &mut max_args {
                        *m += 1;
                    }
                }
                CallArg::Spread(span, spread_ty) => match self.resolve_type(spread_ty) {
                    TsType::Tuple(elems) => {
                        for el in elems {
                            if el.rest {
                                let elem_ty = self.tuple_rest_elem_type(&el.ty);
                                for p_ty in sig.params.iter().skip(min_args) {
                                    type_checks.push((*span, elem_ty.clone(), p_ty.clone()));
                                }
                                if let Some(rest_ty) = sig.rest_param.as_deref() {
                                    type_checks.push((*span, elem_ty, rest_ty.clone()));
                                }
                                max_args = None;
                            } else {
                                let cur_idx = max_args.unwrap_or(min_args);
                                if let Some(param_ty) =
                                    sig.params.get(cur_idx).or(sig.rest_param.as_deref())
                                {
                                    type_checks.push((*span, el.ty, param_ty.clone()));
                                }
                                if !el.optional {
                                    min_args += 1;
                                }
                                if let Some(m) = &mut max_args {
                                    *m += 1;
                                }
                            }
                        }
                    }
                    TsType::Array(elem_ty) => {
                        for p_ty in sig.params.iter().skip(min_args) {
                            type_checks.push((*span, (*elem_ty).clone(), p_ty.clone()));
                        }
                        if let Some(rest_ty) = sig.rest_param.as_deref() {
                            type_checks.push((*span, *elem_ty, rest_ty.clone()));
                        }
                        max_args = None;
                    }
                    TsType::Any => {
                        min_args = min_args.max(sig.min_params);
                        max_args = None;
                    }
                    other => {
                        saw_invalid_spread = true;
                        self.error(
                            *span,
                            format!(
                                "Spread argument must have an array or tuple type, got '{}'.",
                                other.display_name()
                            ),
                        );
                    }
                },
            }
        }

        if saw_invalid_spread {
            return;
        }
        if min_args < sig.min_params {
            self.report_arity_error(call_span, sig, min_args);
            return;
        }
        if !sig.has_rest() {
            match max_args {
                Some(m) if m > max_params => {
                    self.report_arity_error(call_span, sig, m);
                    return;
                }
                None => {
                    self.error(
                        call_span,
                        format!(
                            "A spread argument must either have a tuple type or be passed to a rest parameter (expected {max_params} argument(s))."
                        ),
                    );
                    return;
                }
                _ => {}
            }
        }

        for (arg_span, arg_ty, param_ty) in type_checks {
            if !self.is_assignable(&arg_ty, &param_ty) {
                self.error(
                    arg_span,
                    format!(
                        "Argument of type '{}' is not assignable to parameter of type '{}'.",
                        arg_ty.display_name(),
                        param_ty.display_name()
                    ),
                );
            }
        }
    }
}

enum CallArg {
    Single(u32, TsType),
    Spread(u32, TsType),
}

fn simplify_union(parts: Vec<TsType>) -> TsType {
    let mut flat = Vec::new();
    for p in parts {
        match p {
            TsType::Union(inner) => {
                for item in inner {
                    if !flat.contains(&item) {
                        flat.push(item);
                    }
                }
            }
            TsType::Never => {}
            other => {
                if !flat.contains(&other) {
                    flat.push(other);
                }
            }
        }
    }
    if flat.contains(&TsType::Any) {
        return TsType::Any;
    }
    // Collapse literal subtypes when the wider primitive is already present.
    let has_num = flat.contains(&TsType::Number);
    let has_str = flat.contains(&TsType::String);
    let has_bool = flat.contains(&TsType::Boolean);
    flat.retain(|t| match t {
        TsType::LiteralNumber(_) => !has_num,
        TsType::LiteralString(_) => !has_str,
        TsType::LiteralBoolean(_) => !has_bool,
        _ => true,
    });
    if flat.contains(&TsType::LiteralBoolean(true)) && flat.contains(&TsType::LiteralBoolean(false))
    {
        flat.retain(|t| !matches!(t, TsType::LiteralBoolean(_)));
        if !flat.contains(&TsType::Boolean) {
            flat.push(TsType::Boolean);
        }
    }
    match flat.len() {
        0 => TsType::Never,
        1 => flat.into_iter().next().unwrap(),
        _ => TsType::Union(flat),
    }
}

fn collect_and_outcomes(ty: &TsType, outcomes: &mut Vec<TsType>, can_be_truthy: &mut bool) {
    match ty {
        TsType::Union(parts) => {
            for p in parts {
                collect_and_outcomes(p, outcomes, can_be_truthy);
            }
        }
        TsType::Boolean => {
            outcomes.push(TsType::LiteralBoolean(false));
            *can_be_truthy = true;
        }
        TsType::LiteralBoolean(false) => outcomes.push(TsType::LiteralBoolean(false)),
        TsType::LiteralBoolean(true) => *can_be_truthy = true,
        TsType::Number => {
            outcomes.push(TsType::LiteralNumber("0".into()));
            *can_be_truthy = true;
        }
        TsType::LiteralNumber(n) => {
            if n == "0" || n == "-0" {
                outcomes.push(TsType::LiteralNumber(n.clone()));
            } else {
                *can_be_truthy = true;
            }
        }
        TsType::String => {
            outcomes.push(TsType::LiteralString(String::new()));
            *can_be_truthy = true;
        }
        TsType::LiteralString(s) => {
            if s.is_empty() {
                outcomes.push(TsType::LiteralString(String::new()));
            } else {
                *can_be_truthy = true;
            }
        }
        TsType::Null => outcomes.push(TsType::Null),
        TsType::Undefined | TsType::Void => outcomes.push(TsType::Undefined),
        TsType::Never => {}
        TsType::Unknown | TsType::TypeParam(_) => {
            outcomes.push(ty.clone());
            *can_be_truthy = true;
        }
        TsType::Any => {
            outcomes.push(TsType::Any);
            *can_be_truthy = true;
        }
        // Objects, arrays, tuples, functions, and class instances are always truthy in JS.
        TsType::Object(_)
        | TsType::Array(_)
        | TsType::Tuple(_)
        | TsType::Function(_)
        | TsType::Named(_, _)
        | TsType::Intersection(_) => {
            *can_be_truthy = true;
        }
    }
}

fn collect_or_outcomes(
    resolved: &TsType,
    original: &TsType,
    outcomes: &mut Vec<TsType>,
    can_be_falsy: &mut bool,
) {
    match resolved {
        TsType::Union(parts) => {
            for p in parts {
                collect_or_outcomes(p, p, outcomes, can_be_falsy);
            }
        }
        TsType::Boolean => {
            outcomes.push(TsType::LiteralBoolean(true));
            *can_be_falsy = true;
        }
        TsType::LiteralBoolean(false) => *can_be_falsy = true,
        TsType::LiteralBoolean(true) => outcomes.push(TsType::LiteralBoolean(true)),
        TsType::Number => {
            outcomes.push(TsType::Number);
            *can_be_falsy = true;
        }
        TsType::LiteralNumber(n) => {
            if n == "0" || n == "-0" {
                *can_be_falsy = true;
            } else {
                outcomes.push(TsType::LiteralNumber(n.clone()));
            }
        }
        TsType::String => {
            outcomes.push(TsType::String);
            *can_be_falsy = true;
        }
        TsType::LiteralString(s) => {
            if s.is_empty() {
                *can_be_falsy = true;
            } else {
                outcomes.push(TsType::LiteralString(s.clone()));
            }
        }
        TsType::Null | TsType::Undefined | TsType::Void => *can_be_falsy = true,
        TsType::Never => {}
        TsType::Unknown | TsType::TypeParam(_) => {
            outcomes.push(original.clone());
            *can_be_falsy = true;
        }
        TsType::Any => {
            outcomes.push(TsType::Any);
            *can_be_falsy = true;
        }
        TsType::Object(_)
        | TsType::Array(_)
        | TsType::Tuple(_)
        | TsType::Function(_)
        | TsType::Named(_, _)
        | TsType::Intersection(_) => {
            outcomes.push(original.clone());
        }
    }
}

fn collect_non_nullish(
    resolved: &TsType,
    original: &TsType,
    outcomes: &mut Vec<TsType>,
    can_be_nullish: &mut bool,
) {
    match resolved {
        TsType::Union(parts) => {
            for p in parts {
                collect_non_nullish(p, p, outcomes, can_be_nullish);
            }
        }
        TsType::Null | TsType::Undefined | TsType::Void => *can_be_nullish = true,
        TsType::Unknown | TsType::TypeParam(_) | TsType::Any => {
            outcomes.push(original.clone());
            *can_be_nullish = true;
        }
        TsType::Never => {}
        _ => outcomes.push(original.clone()),
    }
}

fn unify_type_param(param: &TsType, actual: &TsType, inferred: &mut BTreeMap<String, TsType>) {
    match (param, actual) {
        (TsType::TypeParam(name), ty) => {
            if !matches!(ty, TsType::Any | TsType::TypeParam(_)) {
                inferred.entry(name.clone()).or_insert_with(|| ty.widen());
            }
        }
        (TsType::Array(pe), TsType::Array(ae)) => unify_type_param(pe, ae, inferred),
        (TsType::Tuple(pt), TsType::Tuple(at)) => {
            for (pe, ae) in pt.iter().zip(at.iter()) {
                unify_type_param(&pe.ty, &ae.ty, inferred);
            }
        }
        (TsType::Named(pn, pa), TsType::Named(an, aa)) if pn == an => {
            for (p, a) in pa.iter().zip(aa.iter()) {
                unify_type_param(p, a, inferred);
            }
        }
        (TsType::Function(ps), TsType::Function(asig)) => {
            for (p, a) in ps.params.iter().zip(asig.params.iter()) {
                unify_type_param(p, a, inferred);
            }
            if let (Some(pr), Some(ar)) = (ps.rest_param.as_deref(), asig.rest_param.as_deref()) {
                unify_type_param(pr, ar, inferred);
            }
            unify_type_param(&ps.return_type, &asig.return_type, inferred);
        }
        _ => {}
    }
}

fn body_always_throws(stmts: &[Statement<'_>]) -> bool {
    stmts
        .iter()
        .any(|s| matches!(s, Statement::ThrowStatement(_)))
}

fn expr_to_type_name(expr: &Expression<'_>) -> Option<String> {
    match expr {
        Expression::Identifier(id) => Some(id.name.to_string()),
        Expression::StaticMemberExpression(mem) => {
            expr_to_type_name(&mem.object).map(|left| format!("{left}.{}", mem.property.name))
        }
        _ => None,
    }
}

fn ts_type_name_to_string(name: &TSTypeName<'_>) -> String {
    match name {
        TSTypeName::IdentifierReference(id) => id.name.to_string(),
        TSTypeName::QualifiedName(q) => {
            format!("{}.{}", ts_type_name_to_string(&q.left), q.right.name)
        }
    }
}

fn property_key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StringLiteral(s) => Some(s.value.to_string()),
        PropertyKey::NumericLiteral(n) => Some(n.value.to_string()),
        _ => None,
    }
}

/// Output of running `check_typescript_program` on a parsed Oxc `Program`.
#[derive(Clone, Debug, Default)]
pub struct TsCheckOutput {
    pub diagnostics: Vec<Diagnostic>,
    pub exports: ModuleTypeExports,
}

/// Run static TypeScript type checking on a parsed Oxc `Program`, binding any imported module types/values.
pub fn check_typescript_program(
    program: &Program<'_>,
    source: &str,
    language: neoflash_core::ScriptLanguage,
    path_prefix: Option<&str>,
    imported_modules: &BTreeMap<String, ModuleTypeExports>,
) -> TsCheckOutput {
    let script = Script {
        language,
        source: source.to_string(),
    };
    let mut checker = TypeChecker::new(&script, 0);

    // Pre-populate exported type definitions from imported modules so transitive type references
    // in imported function/method signatures resolve structurally.
    for exp in imported_modules.values() {
        for (t_name, t_ty) in &exp.types {
            checker
                .types
                .entry(t_name.clone())
                .or_insert_with(|| t_ty.clone());
        }
        for (t_name, tp) in &exp.type_params {
            checker
                .generic_type_params
                .entry(t_name.clone())
                .or_insert_with(|| tp.clone());
        }
        for (c_name, parent) in &exp.class_parents {
            checker
                .class_parents
                .entry(c_name.clone())
                .or_insert_with(|| parent.clone());
        }
        for (c_name, ifaces) in &exp.class_interfaces {
            checker
                .class_interfaces
                .entry(c_name.clone())
                .or_insert_with(|| ifaces.clone());
        }
        for (i_name, exts) in &exp.interface_extends {
            checker
                .interface_extends
                .entry(i_name.clone())
                .or_insert_with(|| exts.clone());
        }
    }

    // Pre-populate imported bindings from `import` statements in `program.body`
    for stmt in &program.body {
        if let Statement::ImportDeclaration(imp) = stmt {
            let spec_str = imp.source.value.as_str();
            let target_exports = imported_modules.get(spec_str);
            if let Some(specs) = &imp.specifiers {
                for spec in specs {
                    match spec {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            let imported_name = match &s.imported {
                                ModuleExportName::IdentifierName(id) => id.name.as_str(),
                                ModuleExportName::IdentifierReference(id) => id.name.as_str(),
                                ModuleExportName::StringLiteral(lit) => lit.value.as_str(),
                            };
                            let local_name = s.local.name.to_string();
                            if let Some(exp) = target_exports {
                                if let Some(ty) = exp.types.get(imported_name) {
                                    checker.import_type(local_name.clone(), ty.clone());
                                }
                                if let Some(tp) = exp.type_params.get(imported_name) {
                                    checker.import_type_params(local_name.clone(), tp.clone());
                                }
                                if let Some(ctor) = exp.constructors.get(imported_name) {
                                    checker.import_constructor(local_name.clone(), ctor.clone());
                                }
                                if let Some(val_ty) = exp.values.get(imported_name) {
                                    checker.import_binding(local_name, val_ty.clone());
                                } else if exp.types.contains_key(imported_name) {
                                    checker.import_binding(
                                        local_name.clone(),
                                        TsType::Named(imported_name.to_string(), Vec::new()),
                                    );
                                } else {
                                    checker.import_binding(local_name, TsType::Any);
                                }
                            } else {
                                checker.import_binding(local_name.clone(), TsType::Any);
                                checker.import_type(local_name, TsType::Any);
                            }
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                            let local_name = s.local.name.to_string();
                            let default_ty = target_exports
                                .and_then(|exp| {
                                    exp.default_export
                                        .clone()
                                        .or_else(|| exp.values.get("default").cloned())
                                })
                                .unwrap_or(TsType::Any);
                            checker.import_binding(local_name, default_ty);
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                            let local_name = s.local.name.to_string();
                            if let Some(exp) = target_exports {
                                let mut ns_props = BTreeMap::new();
                                for (k, v) in &exp.values {
                                    ns_props.insert(
                                        k.clone(),
                                        TsPropertySig {
                                            ty: v.clone(),
                                            optional: false,
                                            readonly: true,
                                        },
                                    );
                                }
                                checker.import_binding(local_name, TsType::Object(ns_props));
                            } else {
                                checker.import_binding(local_name, TsType::Any);
                            }
                        }
                    }
                }
            }
        }
    }

    checker.check_program(program);

    let mut diagnostics = checker.diagnostics;
    if let Some(prefix) = path_prefix {
        for diag in &mut diagnostics {
            if !diag.message.starts_with(prefix) {
                diag.message = format!("{prefix}: {}", diag.message);
                diag.path = Some(prefix.to_owned());
            }
        }
    }

    TsCheckOutput {
        diagnostics,
        exports: checker.exports,
    }
}
