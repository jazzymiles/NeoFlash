//! Developer-owned `App/` shell generation and non-destructive `AppSwiftHost.swift` stub appending (`T-455`).

use super::{XcodeSwiftProxyMethod, sanitize_swift_identifier};
use std::collections::BTreeSet;
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CanonicalSwiftFuncSig {
    pub name: String,
    /// `(external_label, canonical_swift_type)` for each parameter.
    pub params: Vec<(String, String)>,
    pub return_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScannedSwiftHost {
    pub declared_methods: BTreeSet<String>,
    pub declared_signatures: BTreeSet<CanonicalSwiftFuncSig>,
    pub closing_brace_offset: Option<usize>,
}

pub(super) fn format_swift_method_signature(method: &XcodeSwiftProxyMethod) -> String {
    let method_name = sanitize_swift_identifier(&method.name, "hostMethod");
    let params = method
        .params
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let fallback = format!("arg{idx}");
            let pname = sanitize_swift_identifier(&p.name, &fallback);
            let ptype = if p.swift_type.trim().is_empty() {
                "NFValue"
            } else {
                p.swift_type.trim()
            };
            format!("{pname}: {ptype}")
        })
        .collect::<Vec<_>>()
        .join(", ");

    let ret_part = method
        .return_swift_type
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty() && *r != "Void" && *r != "()")
        .map(|r| format!(" -> {r}"))
        .unwrap_or_default();

    format!("func {method_name}({params}){ret_part}")
}

fn default_return_statement(method_name: &str, return_type: Option<&str>) -> Option<String> {
    let raw = return_type?.trim();
    if raw.is_empty() || raw == "Void" || raw == "()" {
        return None;
    }
    if raw.ends_with('?') || raw.starts_with("Optional<") {
        return Some("return nil".to_owned());
    }
    match raw {
        "Bool" | "Swift.Bool" => return Some("return false".to_owned()),
        "String" | "Swift.String" => return Some("return \"\"".to_owned()),
        "Int" | "Int8" | "Int16" | "Int32" | "Int64" | "UInt" | "UInt8" | "UInt16" | "UInt32"
        | "UInt64" | "Double" | "Float" | "CGFloat" => return Some("return 0".to_owned()),
        "NFValue" => return Some("return .null".to_owned()),
        _ => {}
    }
    if raw.starts_with("Array<") || raw.starts_with("Set<") {
        return Some("return []".to_owned());
    }
    if raw.starts_with("Dictionary<") {
        return Some("return [:]".to_owned());
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        let inner = &raw[1..raw.len() - 1];
        let mut depth = 0i32;
        let mut has_top_colon = false;
        for ch in inner.chars() {
            match ch {
                '[' | '<' | '(' => depth += 1,
                ']' | '>' | ')' => depth -= 1,
                ':' if depth == 0 => {
                    has_top_colon = true;
                    break;
                }
                _ => {}
            }
        }
        return Some(if has_top_colon {
            "return [:]".to_owned()
        } else {
            "return []".to_owned()
        });
    }
    Some(format!(
        "fatalError(\"Unimplemented SwiftHostProtocol.{method_name}\")"
    ))
}

pub(super) fn render_host_method_stub(method: &XcodeSwiftProxyMethod) -> String {
    let sig = format_swift_method_signature(method);
    let clean_name = sanitize_swift_identifier(&method.name, "hostMethod");
    let mut out = String::new();
    let _ = writeln!(out, "    {sig} {{");
    if let Some(ret_stmt) =
        default_return_statement(&clean_name, method.return_swift_type.as_deref())
    {
        let _ = writeln!(out, "        {ret_stmt}");
    }
    let _ = writeln!(out, "    }}");
    out
}

pub(super) fn render_app_entry_swift(pascal_project_name: &str) -> String {
    format!(
        r#"import SwiftUI

@main
struct {pascal_project_name}App: App {{
    var body: some Scene {{
        WindowGroup {{
            ContentView()
        }}
    }}
}}
"#
    )
}

pub(super) fn render_content_view_swift() -> String {
    r#"import SwiftUI

struct ContentView: View {
    @State private var scene: MainScene
    @State private var host: AppSwiftHost

    init() {
        let initialHost = AppSwiftHost()
        let initialScene = MainScene()
        initialScene.host = initialHost
        _host = State(initialValue: initialHost)
        _scene = State(initialValue: initialScene)
    }

    var body: some View {
        NeoFlashStageView(
            scene: scene,
            drawsBackground: true,
            passesThroughEmptyRegions: false
        )
        .ignoresSafeArea()
    }
}
"#
    .to_owned()
}

pub(super) fn render_initial_app_swift_host(host_methods: &[XcodeSwiftProxyMethod]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// AppSwiftHost.swift — Experimental Xcode / Swift host (developer-owned; never overwritten on re-export)."
    );
    let _ = writeln!(
        out,
        "// Proxy functions referenced in NeoFlash are generated below as empty stubs ready to implement in Xcode."
    );
    let _ = writeln!(out, "import Foundation");
    let _ = writeln!(out);
    let _ = writeln!(out, "@MainActor");
    let _ = writeln!(out, "final class AppSwiftHost: SwiftHostProtocol {{");
    let _ = writeln!(out, "    init() {{}}");
    for method in host_methods {
        let _ = writeln!(out);
        out.push_str(&render_host_method_stub(method));
    }
    let _ = writeln!(out, "}}");
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SwiftToken {
    Ident(String),
    RawIdent(String),
    At,
    Colon,
    Comma,
    Arrow,
    Eq,
    LBrace(usize),
    RBrace(usize),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LAngle,
    RAngle,
    Question,
    Bang,
    Dot,
    Ellipsis,
    Other,
}

fn is_swift_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '$' || (!ch.is_ascii() && ch.is_alphabetic())
}

fn is_swift_ident_continue(ch: char) -> bool {
    is_swift_ident_start(ch) || ch.is_ascii_digit()
}

/// Lexes Swift source while ignoring `//` line comments, nested `/* ... */` block comments,
/// standard `"..."` strings, multiline `"""..."""` strings, and raw `#"..."#` strings.
fn tokenize_swift_declarations(source: &str) -> Vec<SwiftToken> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Single-line comment `//`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Nested block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Raw string literal `#"..."#` or `#"""..."""#`
        if b == b'#' {
            let mut hashes = 0usize;
            let mut cursor = i;
            while cursor < len && bytes[cursor] == b'#' {
                hashes += 1;
                cursor += 1;
            }
            if cursor < len && bytes[cursor] == b'"' {
                i = skip_swift_string_literal(bytes, cursor, hashes);
                tokens.push(SwiftToken::Other);
                continue;
            }
        }

        // Normal or multiline string literal `"..."` or `"""..."""`
        if b == b'"' {
            i = skip_swift_string_literal(bytes, i, 0);
            tokens.push(SwiftToken::Other);
            continue;
        }

        // Backtick-escaped identifier `` `openPaywall` ``
        if b == b'`' {
            let start = i + 1;
            i += 1;
            while i < len && bytes[i] != b'`' && bytes[i] != b'\n' {
                i += 1;
            }
            let raw_name = source[start..i].trim().to_owned();
            if i < len && bytes[i] == b'`' {
                i += 1;
            }
            if !raw_name.is_empty() {
                tokens.push(SwiftToken::RawIdent(raw_name));
            }
            continue;
        }

        match b {
            b'@' => {
                tokens.push(SwiftToken::At);
                i += 1;
            }
            b':' => {
                tokens.push(SwiftToken::Colon);
                i += 1;
            }
            b',' => {
                tokens.push(SwiftToken::Comma);
                i += 1;
            }
            b'-' if i + 1 < len && bytes[i + 1] == b'>' => {
                tokens.push(SwiftToken::Arrow);
                i += 2;
            }
            b'=' if i + 1 >= len || bytes[i + 1] != b'=' => {
                tokens.push(SwiftToken::Eq);
                i += 1;
            }
            b'.' if i + 2 < len && bytes[i + 1] == b'.' && bytes[i + 2] == b'.' => {
                tokens.push(SwiftToken::Ellipsis);
                i += 3;
            }
            b'.' => {
                tokens.push(SwiftToken::Dot);
                i += 1;
            }
            b'{' => {
                tokens.push(SwiftToken::LBrace(i));
                i += 1;
            }
            b'}' => {
                tokens.push(SwiftToken::RBrace(i));
                i += 1;
            }
            b'(' => {
                tokens.push(SwiftToken::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(SwiftToken::RParen);
                i += 1;
            }
            b'[' => {
                tokens.push(SwiftToken::LBracket);
                i += 1;
            }
            b']' => {
                tokens.push(SwiftToken::RBracket);
                i += 1;
            }
            b'<' => {
                tokens.push(SwiftToken::LAngle);
                i += 1;
            }
            b'>' => {
                tokens.push(SwiftToken::RAngle);
                i += 1;
            }
            b'?' => {
                tokens.push(SwiftToken::Question);
                i += 1;
            }
            b'!' if i + 1 >= len || bytes[i + 1] != b'=' => {
                tokens.push(SwiftToken::Bang);
                i += 1;
            }
            _ => {
                let ch = source[i..].chars().next().unwrap_or('\0');
                if is_swift_ident_start(ch) {
                    let start = i;
                    i += ch.len_utf8();
                    while i < len {
                        let next_ch = source[i..].chars().next().unwrap_or('\0');
                        if is_swift_ident_continue(next_ch) {
                            i += next_ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    tokens.push(SwiftToken::Ident(source[start..i].to_owned()));
                } else {
                    tokens.push(SwiftToken::Other);
                    i += ch.len_utf8().max(1);
                }
            }
        }
    }

    tokens
}

fn skip_swift_string_literal(bytes: &[u8], quote_pos: usize, hashes: usize) -> usize {
    let len = bytes.len();
    let is_multiline =
        quote_pos + 2 < len && bytes[quote_pos + 1] == b'"' && bytes[quote_pos + 2] == b'"';
    let mut i = if is_multiline {
        quote_pos + 3
    } else {
        quote_pos + 1
    };

    while i < len {
        // Escape sequence `\` followed by `hashes` `#`s
        if bytes[i] == b'\\' {
            let mut h = 0usize;
            while i + 1 + h < len && h < hashes && bytes[i + 1 + h] == b'#' {
                h += 1;
            }
            if h == hashes {
                // Skip `\` + `#`*hashes + escaped character (or `\(` interpolation opener)
                let after_escape = i + 1 + hashes;
                if after_escape < len && bytes[after_escape] == b'(' {
                    // Skip balanced parentheses inside string interpolation `\(...)`
                    i = skip_balanced_interpolation(bytes, after_escape + 1);
                    continue;
                }
                i = (after_escape + 1).min(len);
                continue;
            }
        }

        if is_multiline {
            if i + 2 + hashes < len
                && bytes[i] == b'"'
                && bytes[i + 1] == b'"'
                && bytes[i + 2] == b'"'
                && bytes[i + 3..i + 3 + hashes].iter().all(|&c| c == b'#')
            {
                return i + 3 + hashes;
            }
        } else if i + hashes < len
            && bytes[i] == b'"'
            && bytes[i + 1..i + 1 + hashes].iter().all(|&c| c == b'#')
        {
            return i + 1 + hashes;
        }

        i += 1;
    }

    len
}

fn skip_balanced_interpolation(bytes: &[u8], mut i: usize) -> usize {
    let len = bytes.len();
    let mut paren_depth = 1usize;
    while i < len && paren_depth > 0 {
        match bytes[i] {
            b'"' => {
                i = skip_swift_string_literal(bytes, i, 0);
            }
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                paren_depth -= 1;
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    i
}

/// Returns `true` if `source` contains a top-level `@main`, `@NSApplicationMain`, or
/// `@UIApplicationMain` attribute outside comments and string literals.
pub(super) fn file_declares_swift_main_entry(source: &str) -> bool {
    let tokens = tokenize_swift_declarations(source);
    let mut i = 0usize;
    while i + 1 < tokens.len() {
        if matches!(tokens[i], SwiftToken::At)
            && matches!(
                &tokens[i + 1],
                SwiftToken::Ident(attr)
                    if matches!(attr.as_str(), "main" | "NSApplicationMain" | "UIApplicationMain")
            )
        {
            return true;
        }
        i += 1;
    }
    false
}

/// Returns `true` if `source` matches the exact unmodified `render_app_entry_swift(<Stem>)`
/// boilerplate corresponding to `filename` (`<Stem>App.swift`).
pub(super) fn is_unmodified_generated_app_entry(source: &str, filename: &str) -> bool {
    let Some(stem) = filename.strip_suffix("App.swift") else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    let expected = render_app_entry_swift(stem);
    source.replace("\r\n", "\n").trim() == expected.replace("\r\n", "\n").trim()
}

fn split_top_level_tokens(
    slice: &[SwiftToken],
    is_sep: impl Fn(&SwiftToken) -> bool,
) -> Vec<&[SwiftToken]> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut angle = 0i32;
    for (idx, tok) in slice.iter().enumerate() {
        if paren == 0 && bracket == 0 && angle == 0 && is_sep(tok) {
            parts.push(&slice[start..idx]);
            start = idx + 1;
            continue;
        }
        match tok {
            SwiftToken::LParen => paren += 1,
            SwiftToken::RParen => paren = (paren - 1).max(0),
            SwiftToken::LBracket => bracket += 1,
            SwiftToken::RBracket => bracket = (bracket - 1).max(0),
            SwiftToken::LAngle => angle += 1,
            SwiftToken::RAngle => angle = (angle - 1).max(0),
            _ => {}
        }
    }
    parts.push(&slice[start..]);
    parts
}

fn find_top_level_token(slice: &[SwiftToken], pred: impl Fn(&SwiftToken) -> bool) -> Option<usize> {
    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut angle = 0i32;
    for (idx, tok) in slice.iter().enumerate() {
        if paren == 0 && bracket == 0 && angle == 0 && pred(tok) {
            return Some(idx);
        }
        match tok {
            SwiftToken::LParen => paren += 1,
            SwiftToken::RParen => paren = (paren - 1).max(0),
            SwiftToken::LBracket => bracket += 1,
            SwiftToken::RBracket => bracket = (bracket - 1).max(0),
            SwiftToken::LAngle => angle += 1,
            SwiftToken::RAngle => angle = (angle - 1).max(0),
            _ => {}
        }
    }
    None
}

fn canonicalize_swift_type_tokens(mut toks: &[SwiftToken]) -> String {
    // Strip leading parameter / attribute modifiers (`inout`, `@escaping`, `@Sendable`, etc.)
    loop {
        if toks.len() >= 2 && matches!(toks[0], SwiftToken::At) {
            let mut skip = 2usize;
            if matches!(toks.get(skip), Some(SwiftToken::LParen)) {
                let mut d = 1usize;
                skip += 1;
                while skip < toks.len() && d > 0 {
                    match toks[skip] {
                        SwiftToken::LParen => d += 1,
                        SwiftToken::RParen => d -= 1,
                        _ => {}
                    }
                    skip += 1;
                }
            }
            toks = &toks[skip.min(toks.len())..];
            continue;
        }
        if let Some(SwiftToken::Ident(kw)) = toks.first()
            && matches!(
                kw.as_str(),
                "inout" | "borrowing" | "consuming" | "sending" | "isolated"
            )
        {
            toks = &toks[1..];
            continue;
        }
        break;
    }

    // Strip leading `Swift.` module qualification (`Swift.Int` -> `Int`)
    if toks.len() >= 3
        && matches!(&toks[0], SwiftToken::Ident(m) if m == "Swift")
        && matches!(toks[1], SwiftToken::Dot)
    {
        toks = &toks[2..];
    }

    if toks.is_empty()
        || matches!(toks, [SwiftToken::LParen, SwiftToken::RParen])
        || matches!(toks, [SwiftToken::Ident(id)] if id == "Void")
    {
        return "Void".to_owned();
    }

    // Sugar forms: `Optional<T>` -> `T?`, `Array<T>` -> `[T]`, `Dictionary<K, V>` -> `[K:V]`
    if toks.len() >= 4
        && let SwiftToken::Ident(generic_name) = &toks[0]
        && matches!(toks[1], SwiftToken::LAngle)
        && matches!(toks.last(), Some(SwiftToken::RAngle))
    {
        // Confirm the `<` at index 1 closes at the very last token
        let mut depth = 1i32;
        let mut closes_at_end = true;
        for t in &toks[2..toks.len() - 1] {
            match t {
                SwiftToken::LAngle => depth += 1,
                SwiftToken::RAngle => {
                    depth -= 1;
                    if depth == 0 {
                        closes_at_end = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if closes_at_end && depth == 1 {
            let inner = &toks[2..toks.len() - 1];
            match generic_name.as_str() {
                "Optional" => {
                    return format!("{}?", canonicalize_swift_type_tokens(inner));
                }
                "Array" => {
                    return format!("[{}]", canonicalize_swift_type_tokens(inner));
                }
                "Dictionary" => {
                    let args = split_top_level_tokens(inner, |t| matches!(t, SwiftToken::Comma));
                    if args.len() == 2 {
                        return format!(
                            "[{}:{}]",
                            canonicalize_swift_type_tokens(args[0]),
                            canonicalize_swift_type_tokens(args[1])
                        );
                    }
                }
                _ => {}
            }
        }
    }

    // Bracket sugar `[Elem]` or `[Key: Value]` (with optional trailing `?` / `!`)
    if matches!(toks.first(), Some(SwiftToken::LBracket)) {
        let mut depth = 0i32;
        let mut close_idx = None;
        for (idx, t) in toks.iter().enumerate() {
            match t {
                SwiftToken::LBracket => depth += 1,
                SwiftToken::RBracket => {
                    depth -= 1;
                    if depth == 0 {
                        close_idx = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(ci) = close_idx {
            let inner = &toks[1..ci];
            let suffix = render_canonical_tokens(&toks[ci + 1..]);
            if let Some(colon_idx) = find_top_level_token(inner, |t| matches!(t, SwiftToken::Colon))
            {
                return format!(
                    "[{}:{}]{suffix}",
                    canonicalize_swift_type_tokens(&inner[..colon_idx]),
                    canonicalize_swift_type_tokens(&inner[colon_idx + 1..])
                );
            }
            return format!("[{}]{suffix}", canonicalize_swift_type_tokens(inner));
        }
    }

    render_canonical_tokens(toks)
}

fn render_canonical_tokens(toks: &[SwiftToken]) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while i < toks.len() {
        if i + 2 < toks.len()
            && matches!(&toks[i], SwiftToken::Ident(m) if m == "Swift")
            && matches!(toks[i + 1], SwiftToken::Dot)
        {
            i += 2;
            continue;
        }
        match &toks[i] {
            SwiftToken::Ident(s) | SwiftToken::RawIdent(s) => {
                if matches!(s.as_str(), "any" | "some")
                    && matches!(
                        toks.get(i + 1),
                        Some(SwiftToken::Ident(_) | SwiftToken::RawIdent(_))
                    )
                {
                    out.push_str(s);
                    out.push(' ');
                } else {
                    out.push_str(s);
                }
            }
            SwiftToken::At => out.push('@'),
            SwiftToken::Colon => out.push(':'),
            SwiftToken::Comma => out.push(','),
            SwiftToken::Arrow => out.push_str("->"),
            SwiftToken::Eq => out.push('='),
            SwiftToken::LBrace(_) => out.push('{'),
            SwiftToken::RBrace(_) => out.push('}'),
            SwiftToken::LParen => out.push('('),
            SwiftToken::RParen => out.push(')'),
            SwiftToken::LBracket => out.push('['),
            SwiftToken::RBracket => out.push(']'),
            SwiftToken::LAngle => out.push('<'),
            SwiftToken::RAngle => out.push('>'),
            SwiftToken::Question => out.push('?'),
            SwiftToken::Bang => out.push('!'),
            SwiftToken::Dot => out.push('.'),
            SwiftToken::Ellipsis => out.push_str("..."),
            SwiftToken::Other => {}
        }
        i += 1;
    }
    out
}

fn canonicalize_swift_type(raw: &str) -> String {
    let toks = tokenize_swift_declarations(raw.trim());
    canonicalize_swift_type_tokens(&toks)
}

pub(super) fn canonical_signature_for_proxy_method(
    method: &XcodeSwiftProxyMethod,
) -> CanonicalSwiftFuncSig {
    let name = sanitize_swift_identifier(&method.name, "hostMethod");
    let params = method
        .params
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let fallback = format!("arg{idx}");
            let label = sanitize_swift_identifier(&p.name, &fallback);
            let ptype_raw = if p.swift_type.trim().is_empty() {
                "NFValue"
            } else {
                p.swift_type.trim()
            };
            (label, canonicalize_swift_type(ptype_raw))
        })
        .collect();
    let return_type =
        canonicalize_swift_type(method.return_swift_type.as_deref().unwrap_or("Void"));
    CanonicalSwiftFuncSig {
        name,
        params,
        return_type,
    }
}

fn parse_swift_func_signature(
    tokens: &[SwiftToken],
    func_tok_idx: usize,
) -> Option<CanonicalSwiftFuncSig> {
    if !matches!(tokens.get(func_tok_idx), Some(SwiftToken::Ident(kw)) if kw == "func") {
        return None;
    }
    let (SwiftToken::Ident(fn_name) | SwiftToken::RawIdent(fn_name)) =
        tokens.get(func_tok_idx + 1)?
    else {
        return None;
    };

    let mut cursor = func_tok_idx + 2;
    if matches!(tokens.get(cursor), Some(SwiftToken::LAngle)) {
        let mut angle_depth = 1usize;
        cursor += 1;
        while cursor < tokens.len() && angle_depth > 0 {
            match tokens[cursor] {
                SwiftToken::LAngle => angle_depth += 1,
                SwiftToken::RAngle => angle_depth -= 1,
                _ => {}
            }
            cursor += 1;
        }
    }
    if !matches!(tokens.get(cursor), Some(SwiftToken::LParen)) {
        return None;
    }

    let param_start = cursor + 1;
    let mut paren_depth = 1usize;
    let mut close_paren = param_start;
    while close_paren < tokens.len() && paren_depth > 0 {
        match tokens[close_paren] {
            SwiftToken::LParen => paren_depth += 1,
            SwiftToken::RParen => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        close_paren += 1;
    }
    if paren_depth != 0 {
        return None;
    }

    let mut params = Vec::new();
    let param_slice = &tokens[param_start..close_paren];
    if !param_slice.is_empty() {
        for item in split_top_level_tokens(param_slice, |t| matches!(t, SwiftToken::Comma)) {
            if item.is_empty() {
                continue;
            }
            let colon_idx = find_top_level_token(item, |t| matches!(t, SwiftToken::Colon))?;
            let label_part = &item[..colon_idx];
            let mut ext_label = None;
            let mut li = 0usize;
            while li < label_part.len() {
                if matches!(label_part[li], SwiftToken::At) {
                    li += 2;
                    continue;
                }
                if let SwiftToken::Ident(lbl) | SwiftToken::RawIdent(lbl) = &label_part[li] {
                    ext_label = Some(lbl.clone());
                    break;
                }
                li += 1;
            }
            let after_colon = &item[colon_idx + 1..];
            let type_part = match find_top_level_token(after_colon, |t| matches!(t, SwiftToken::Eq))
            {
                Some(eq_idx) => &after_colon[..eq_idx],
                None => after_colon,
            };
            params.push((
                ext_label.unwrap_or_else(|| "_".to_owned()),
                canonicalize_swift_type_tokens(type_part),
            ));
        }
    }

    // Scan return clause between `)` and `{` (or `where`)
    let mut header_end = close_paren + 1;
    let mut d_paren = 0i32;
    let mut d_bracket = 0i32;
    let mut d_angle = 0i32;
    while header_end < tokens.len() {
        let tok = &tokens[header_end];
        if d_paren == 0 && d_bracket == 0 && d_angle == 0 {
            if matches!(tok, SwiftToken::LBrace(_) | SwiftToken::RBrace(_)) {
                break;
            }
            if matches!(tok, SwiftToken::Ident(kw) if matches!(kw.as_str(), "where" | "func" | "var" | "let" | "init"))
            {
                break;
            }
        }
        match tok {
            SwiftToken::LParen => d_paren += 1,
            SwiftToken::RParen => d_paren = (d_paren - 1).max(0),
            SwiftToken::LBracket => d_bracket += 1,
            SwiftToken::RBracket => d_bracket = (d_bracket - 1).max(0),
            SwiftToken::LAngle => d_angle += 1,
            SwiftToken::RAngle => d_angle = (d_angle - 1).max(0),
            _ => {}
        }
        header_end += 1;
    }

    let trailer = &tokens[close_paren + 1..header_end];
    let return_type = match find_top_level_token(trailer, |t| matches!(t, SwiftToken::Arrow)) {
        Some(arrow_idx) => canonicalize_swift_type_tokens(&trailer[arrow_idx + 1..]),
        None => "Void".to_owned(),
    };

    Some(CanonicalSwiftFuncSig {
        name: fn_name.clone(),
        params,
        return_type,
    })
}

/// Scans `AppSwiftHost.swift` for `AppSwiftHost`'s declared `func` signatures and closing `}`.
pub(super) fn scan_app_swift_host(source: &str) -> ScannedSwiftHost {
    let tokens = tokenize_swift_declarations(source);
    let mut declared_methods = BTreeSet::new();
    let mut declared_signatures = BTreeSet::new();
    let mut closing_brace_offset = None;

    // Locate `class AppSwiftHost` (or `struct` / `actor` AppSwiftHost)
    let mut idx = 0usize;
    let mut host_body_start_tok = None;
    while idx + 1 < tokens.len() {
        let is_type_kw = matches!(
            &tokens[idx],
            SwiftToken::Ident(kw) if matches!(kw.as_str(), "class" | "struct" | "actor")
        );
        let is_host_name = matches!(
            &tokens[idx + 1],
            SwiftToken::Ident(name) | SwiftToken::RawIdent(name) if name == "AppSwiftHost"
        );
        if is_type_kw && is_host_name {
            let mut seek = idx + 2;
            while seek < tokens.len() {
                if matches!(tokens[seek], SwiftToken::LBrace(_)) {
                    host_body_start_tok = Some(seek);
                    break;
                }
                seek += 1;
            }
            break;
        }
        idx += 1;
    }

    let Some(open_tok_idx) = host_body_start_tok else {
        // Fallback: scan all top-level `func` declarations in the file if `AppSwiftHost` was renamed/extended.
        let mut cursor = 0usize;
        while cursor + 2 < tokens.len() {
            if let Some(sig) = parse_swift_func_signature(&tokens, cursor) {
                declared_methods.insert(sig.name.clone());
                declared_signatures.insert(sig);
            }
            cursor += 1;
        }
        return ScannedSwiftHost {
            declared_methods,
            declared_signatures,
            closing_brace_offset: None,
        };
    };

    let mut depth = 1usize;
    let mut pos = open_tok_idx + 1;
    while pos < tokens.len() && depth > 0 {
        match &tokens[pos] {
            SwiftToken::LBrace(_) => {
                depth += 1;
                pos += 1;
            }
            SwiftToken::RBrace(byte_offset) => {
                depth -= 1;
                if depth == 0 {
                    closing_brace_offset = Some(*byte_offset);
                    break;
                }
                pos += 1;
            }
            SwiftToken::Ident(kw) if kw == "func" && depth == 1 => {
                if let Some(sig) = parse_swift_func_signature(&tokens, pos) {
                    declared_methods.insert(sig.name.clone());
                    declared_signatures.insert(sig);
                }
                pos += 1;
            }
            _ => {
                pos += 1;
            }
        }
    }

    // Also scan `extension AppSwiftHost { ... }` blocks in the same file so methods implemented
    // in an extension are recognized and never duplicated!
    let mut ext_idx = 0usize;
    while ext_idx + 1 < tokens.len() {
        let is_ext = matches!(&tokens[ext_idx], SwiftToken::Ident(kw) if kw == "extension");
        let is_host = matches!(
            &tokens[ext_idx + 1],
            SwiftToken::Ident(name) | SwiftToken::RawIdent(name) if name == "AppSwiftHost"
        );
        if is_ext && is_host {
            let mut seek = ext_idx + 2;
            while seek < tokens.len() && !matches!(tokens[seek], SwiftToken::LBrace(_)) {
                seek += 1;
            }
            if seek < tokens.len() {
                let mut d = 1usize;
                let mut p = seek + 1;
                while p < tokens.len() && d > 0 {
                    match &tokens[p] {
                        SwiftToken::LBrace(_) => d += 1,
                        SwiftToken::RBrace(_) => d -= 1,
                        SwiftToken::Ident(kw) if kw == "func" && d == 1 => {
                            if let Some(sig) = parse_swift_func_signature(&tokens, p) {
                                declared_methods.insert(sig.name.clone());
                                declared_signatures.insert(sig);
                            }
                        }
                        _ => {}
                    }
                    p += 1;
                }
                ext_idx = p;
                continue;
            }
        }
        ext_idx += 1;
    }

    ScannedSwiftHost {
        declared_methods,
        declared_signatures,
        closing_brace_offset,
    }
}

/// Non-destructively appends only missing `SwiftHostProtocol` stubs right before `AppSwiftHost`'s
/// closing `}` without modifying a single byte of existing developer code.
pub(super) fn append_missing_host_stubs(
    existing_source: &str,
    host_methods: &[XcodeSwiftProxyMethod],
) -> (String, Vec<String>) {
    let scanned = scan_app_swift_host(existing_source);
    let mut missing_stubs = String::new();
    let mut appended_names = Vec::new();

    for method in host_methods {
        let expected_sig = canonical_signature_for_proxy_method(method);
        if !scanned.declared_signatures.contains(&expected_sig) {
            let _ = writeln!(missing_stubs);
            missing_stubs.push_str(&render_host_method_stub(method));
            appended_names.push(expected_sig.name);
        }
    }

    if appended_names.is_empty() {
        return (existing_source.to_owned(), Vec::new());
    }

    if let Some(brace_idx) = scanned.closing_brace_offset {
        // Walk back over horizontal indentation immediately preceding `}` on the same line
        let mut insert_at = brace_idx;
        while insert_at > 0 && matches!(existing_source.as_bytes()[insert_at - 1], b' ' | b'\t') {
            insert_at -= 1;
        }
        let prefix = &existing_source[..insert_at];
        let suffix = &existing_source[insert_at..];
        let mut updated = String::with_capacity(existing_source.len() + missing_stubs.len() + 4);
        updated.push_str(prefix);
        if !prefix.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(&missing_stubs);
        updated.push_str(suffix);
        return (updated, appended_names);
    }

    // Fallback if `class AppSwiftHost` was not found in the file: append an extension at EOF.
    let mut updated = existing_source.to_owned();
    if !updated.ends_with('\n') {
        updated.push('\n');
    }
    let _ = writeln!(updated, "\nextension AppSwiftHost {{");
    updated.push_str(&missing_stubs);
    let _ = writeln!(updated, "}}");
    (updated, appended_names)
}
