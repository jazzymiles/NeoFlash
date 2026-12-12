//! ActionScript 1/2/3 tokenizer and AST parser for bounded SWF bytecode compilation.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SwfUnaryOp {
    Not,
    Neg,
    Pos,
    BitNot,
    Typeof,
    Void,
    Postfix { increment: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SwfBinaryOp {
    Legacy(As2BinaryOp),
    // AVM1 assignment expressions return the stored value. Top-level stores
    // remain SwfStmt::Assign so they need no temporary result.
    Assign(SwfAssignOp),
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    StrictEq,
    StrictNe,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    InstanceOf,
    Is,
    As,
    In,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum As2BinaryOp {
    Add,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Comma,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SwfAssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    ShlAssign,
    ShrAssign,
    UShrAssign,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwfXmlRawPiece {
    Raw(String),
    ElemExpr(String),
    AttrExpr(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwfXmlCompiledPiece {
    Raw(String),
    ElemExpr(Box<SwfExpr>),
    AttrExpr(Box<SwfExpr>),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwfXmlSelector {
    Named(String),
    Computed(Box<SwfExpr>),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwfLValue {
    Ident(String),
    Member(Box<SwfExpr>, String),
    Index(Box<SwfExpr>, Box<SwfExpr>),
    XmlAttr {
        object: Box<SwfExpr>,
        attr: SwfXmlSelector,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwfExpr {
    Null,
    Undefined,
    Bool(bool),
    Int(i32),
    Float(f64),
    Str(String),
    Ident(String),
    ArrayLit(Vec<SwfExpr>),
    ObjectLit(Vec<(String, SwfExpr)>),
    Function {
        name: Option<String>,
        params: Vec<String>,
        param_types: Vec<Option<String>>,
        return_type: Option<String>,
        opt_defaults: Vec<AbcOptDefault>,
        rest_param: Option<String>,
        body: Vec<SwfStmt>,
    },
    Member(Box<SwfExpr>, String),
    Index(Box<SwfExpr>, Box<SwfExpr>),
    XmlLit {
        is_list: bool,
        pieces: Vec<SwfXmlCompiledPiece>,
    },
    XmlAttr {
        object: Box<SwfExpr>,
        attr: SwfXmlSelector,
    },
    XmlDescendants {
        object: Box<SwfExpr>,
        target: SwfXmlSelector,
        is_attr: bool,
    },
    Unary {
        op: SwfUnaryOp,
        expr: Box<SwfExpr>,
    },
    Binary {
        op: SwfBinaryOp,
        lhs: Box<SwfExpr>,
        rhs: Box<SwfExpr>,
    },
    Call {
        callee: Box<SwfExpr>,
        args: Vec<SwfExpr>,
    },
    ApplyType {
        base: Box<SwfExpr>,
        type_args: Vec<SwfExpr>,
    },
    New {
        callee: Box<SwfExpr>,
        args: Vec<SwfExpr>,
    },
    Delete(Box<SwfLValue>),
    Ternary {
        cond: Box<SwfExpr>,
        then_expr: Box<SwfExpr>,
        else_expr: Box<SwfExpr>,
    },
}

impl SwfExpr {
    fn take_box_child(slot: &mut Box<Self>, stack: &mut Vec<Self>) {
        let child = std::mem::replace(slot.as_mut(), Self::Null);
        if !matches!(child, Self::Null) {
            stack.push(child);
        }
    }

    fn take_children_into(&mut self, stack: &mut Vec<Self>) {
        match self {
            Self::Null
            | Self::Undefined
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Float(_)
            | Self::Str(_)
            | Self::Ident(_)
            | Self::Function { .. } => {}
            Self::ArrayLit(elems) => stack.append(elems),
            Self::ObjectLit(props) => {
                for (_, val) in std::mem::take(props) {
                    if !matches!(val, Self::Null) {
                        stack.push(val);
                    }
                }
            }
            Self::Member(obj, _) => Self::take_box_child(obj, stack),
            Self::Index(obj, idx) => {
                Self::take_box_child(obj, stack);
                Self::take_box_child(idx, stack);
            }
            Self::XmlLit { pieces, .. } => {
                for piece in std::mem::take(pieces) {
                    match piece {
                        SwfXmlCompiledPiece::Raw(_) => {}
                        SwfXmlCompiledPiece::ElemExpr(mut e)
                        | SwfXmlCompiledPiece::AttrExpr(mut e) => {
                            Self::take_box_child(&mut e, stack);
                        }
                    }
                }
            }
            Self::XmlAttr { object, attr }
            | Self::XmlDescendants {
                object,
                target: attr,
                ..
            } => {
                Self::take_box_child(object, stack);
                if let SwfXmlSelector::Computed(idx) = attr {
                    Self::take_box_child(idx, stack);
                }
            }
            Self::Unary { expr, .. } => Self::take_box_child(expr, stack),
            Self::Binary { lhs, rhs, .. } => {
                Self::take_box_child(lhs, stack);
                Self::take_box_child(rhs, stack);
            }
            Self::Call { callee, args }
            | Self::ApplyType {
                base: callee,
                type_args: args,
            }
            | Self::New { callee, args } => {
                Self::take_box_child(callee, stack);
                stack.append(args);
            }
            Self::Delete(lv) => match lv.as_mut() {
                SwfLValue::Ident(_) => {}
                SwfLValue::Member(obj, _) => Self::take_box_child(obj, stack),
                SwfLValue::Index(obj, idx) => {
                    Self::take_box_child(obj, stack);
                    Self::take_box_child(idx, stack);
                }
                SwfLValue::XmlAttr { object, attr } => {
                    Self::take_box_child(object, stack);
                    if let SwfXmlSelector::Computed(idx) = attr {
                        Self::take_box_child(idx, stack);
                    }
                }
            },
            Self::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                Self::take_box_child(cond, stack);
                Self::take_box_child(then_expr, stack);
                Self::take_box_child(else_expr, stack);
            }
        }
    }
}

impl Drop for SwfExpr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.take_children_into(&mut stack);
        while let Some(mut node) = stack.pop() {
            node.take_children_into(&mut stack);
        }
    }
}

pub(super) fn swf_expr_exceeds_depth(root: &SwfExpr, max_depth: usize) -> bool {
    let mut stack = vec![(root, 1usize)];
    while let Some((expr, depth)) = stack.pop() {
        if depth > max_depth {
            return true;
        }
        let next = depth + 1;
        match expr {
            SwfExpr::Null
            | SwfExpr::Undefined
            | SwfExpr::Bool(_)
            | SwfExpr::Int(_)
            | SwfExpr::Float(_)
            | SwfExpr::Str(_)
            | SwfExpr::Ident(_)
            | SwfExpr::Function { .. } => {}
            SwfExpr::ArrayLit(elems) => {
                for el in elems {
                    stack.push((el, next));
                }
            }
            SwfExpr::ObjectLit(props) => {
                for (_, val) in props {
                    stack.push((val, next));
                }
            }
            SwfExpr::Member(obj, _) | SwfExpr::Unary { expr: obj, .. } => {
                stack.push((obj, next));
            }
            SwfExpr::Index(obj, idx)
            | SwfExpr::Binary {
                lhs: obj, rhs: idx, ..
            } => {
                stack.push((obj, next));
                stack.push((idx, next));
            }
            SwfExpr::XmlLit { pieces, .. } => {
                for piece in pieces {
                    match piece {
                        SwfXmlCompiledPiece::Raw(_) => {}
                        SwfXmlCompiledPiece::ElemExpr(e) | SwfXmlCompiledPiece::AttrExpr(e) => {
                            stack.push((e, next));
                        }
                    }
                }
            }
            SwfExpr::XmlAttr { object, attr }
            | SwfExpr::XmlDescendants {
                object,
                target: attr,
                ..
            } => {
                stack.push((object, next));
                if let SwfXmlSelector::Computed(idx) = attr {
                    stack.push((idx, next));
                }
            }
            SwfExpr::Call { callee, args }
            | SwfExpr::ApplyType {
                base: callee,
                type_args: args,
            }
            | SwfExpr::New { callee, args } => {
                stack.push((callee, next));
                for a in args {
                    stack.push((a, next));
                }
            }
            SwfExpr::Delete(lv) => match lv.as_ref() {
                SwfLValue::Ident(_) => {}
                SwfLValue::Member(obj, _) => stack.push((obj, next)),
                SwfLValue::Index(obj, idx) => {
                    stack.push((obj, next));
                    stack.push((idx, next));
                }
                SwfLValue::XmlAttr { object, attr } => {
                    stack.push((object, next));
                    if let SwfXmlSelector::Computed(idx) = attr {
                        stack.push((idx, next));
                    }
                }
            },
            SwfExpr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                stack.push((cond, next));
                stack.push((then_expr, next));
                stack.push((else_expr, next));
            }
        }
    }
    false
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwfStmt {
    VarDecl {
        name: String,
        type_ann: Option<String>,
        init: Option<SwfExpr>,
    },
    Assign {
        target: SwfLValue,
        op: SwfAssignOp,
        value: SwfExpr,
    },
    IncDec {
        target: SwfLValue,
        increment: bool,
    },
    Expr(SwfExpr),
    Block(Vec<SwfStmt>),
    If {
        cond: SwfExpr,
        then_branch: Vec<SwfStmt>,
        else_branch: Option<Vec<SwfStmt>>,
    },
    While {
        post_test: bool,
        cond: SwfExpr,
        body: Vec<SwfStmt>,
    },
    For {
        init: Option<Box<SwfStmt>>,
        cond: Option<SwfExpr>,
        update: Option<Box<SwfStmt>>,
        body: Vec<SwfStmt>,
    },
    ForIn {
        is_each: bool,
        is_var_decl: bool,
        var_name: String,
        object: SwfExpr,
        body: Vec<SwfStmt>,
    },
    Switch {
        discriminant: SwfExpr,
        cases: Vec<(Option<SwfExpr>, Vec<SwfStmt>)>,
    },
    Break,
    Continue,
    Try {
        try_body: Vec<SwfStmt>,
        catches: Vec<(String, Option<String>, Vec<SwfStmt>)>,
        finally_body: Option<Vec<SwfStmt>>,
    },
    Throw(SwfExpr),
    FunctionDecl {
        name: String,
        params: Vec<String>,
        param_types: Vec<Option<String>>,
        return_type: Option<String>,
        opt_defaults: Vec<AbcOptDefault>,
        rest_param: Option<String>,
        body: Vec<SwfStmt>,
    },
    ClassDecl {
        name: String,
        full_name: String,
        super_name: Option<String>,
        interfaces: Vec<String>,
        is_interface: bool,
        ctor: Option<(Vec<String>, Vec<SwfStmt>)>,
        methods: Vec<(bool, String, Vec<String>, Vec<SwfStmt>)>,
        fields: Vec<(bool, String, Option<SwfExpr>)>,
    },
    With {
        object: SwfExpr,
        body: Vec<SwfStmt>,
    },
    Return(Option<SwfExpr>),
    DefaultXmlNamespace(SwfExpr),
    EventHandler {
        is_clip_event: bool,
        events: Vec<String>,
        body: Vec<SwfStmt>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SwfToken {
    Ident(String),
    Int(i32),
    Float(f64),
    Str(String),
    RegExp(String, String),
    XmlLiteral {
        is_list: bool,
        pieces: Vec<SwfXmlRawPiece>,
    },
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semi,
    Comma,
    Dot,
    DotDot,
    At,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    PlusPlus,
    MinusMinus,
    Assign,
    FatArrow,
    CompoundAssign(SwfAssignOp),
    Eq,
    Ne,
    StrictEq,
    StrictNe,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Not,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    Tilde,
    Question,
}

pub(super) fn tokenize_swf_script(source: &str) -> Result<Vec<SwfToken>, String> {
    tokenize_swf_script_with_offsets(source).map(|(tokens, _)| tokens)
}

pub(super) type TokenizedSwfScript = (Vec<SwfToken>, Vec<(usize, usize)>);
pub(super) type ParsedFnParams = (
    Vec<String>,
    Vec<Option<String>>,
    Vec<AbcOptDefault>,
    Option<String>,
);

pub(super) fn tokenize_swf_script_with_offsets(
    source: &str,
) -> Result<(Vec<SwfToken>, Vec<usize>), String> {
    if source.len() > 1_048_576 {
        return Err(
            "script exceeds the 1 MiB source size limit in bounded SWF compiler".to_owned(),
        );
    }
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();
    let mut tok_starts: Vec<usize> = Vec::new();

    while i < len {
        let prev_len = tokens.len();
        let scan_start = i;
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unterminated block comment in script".to_owned());
            }
            continue;
        }
        tok_starts.push(scan_start);
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < len {
                let ch = source[i..].chars().next().unwrap();
                i += ch.len_utf8();
                if ch == '\\' {
                    if i >= len {
                        return Err("unterminated escape sequence in string literal".to_owned());
                    }
                    let esc = source[i..].chars().next().unwrap();
                    i += esc.len_utf8();
                    match esc {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        other => s.push(other),
                    }
                } else if ch as u32 == u32::from(quote) {
                    closed = true;
                    break;
                } else if ch == '\n' || ch == '\r' {
                    return Err("unterminated string literal in script".to_owned());
                } else {
                    s.push(ch);
                }
            }
            if !closed {
                return Err("unterminated string literal in script".to_owned());
            }
            tokens.push(SwfToken::Str(s));
            continue;
        }
        // Keep property selectors such as E4X list.0 distinct from leading
        // decimal points. A number can start here only in operand position.
        let leading_fraction = b == b'.'
            && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
            && can_start_literal(&tokens);
        if b.is_ascii_digit() || leading_fraction {
            let start = i;
            if b == b'0' && i + 1 < len && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
                i += 2;
                let hex_start = i;
                while i < len && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
                if i == hex_start {
                    return Err("invalid hex literal in script".to_owned());
                }
                let hex_str = &source[hex_start..i];
                let val = i64::from_str_radix(hex_str, 16)
                    .map_err(|_| format!("invalid hex literal '0x{hex_str}'"))?;
                if let Ok(iv) = i32::try_from(val) {
                    tokens.push(SwfToken::Int(iv));
                } else {
                    tokens.push(SwfToken::Float(val as f64));
                }
                continue;
            }
            let mut is_float = false;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < len
                && bytes[i] == b'.'
                && tokens.last() != Some(&SwfToken::Dot)
                && (i + 1 >= len || bytes[i + 1].is_ascii_digit())
            {
                is_float = true;
                i += 1;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
                is_float = true;
                i += 1;
                if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
                let exp_start = i;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i == exp_start {
                    return Err("invalid numeric exponent in script".to_owned());
                }
            }
            let num_str = &source[start..i];
            if !is_float && let Ok(iv) = num_str.parse::<i32>() {
                tokens.push(SwfToken::Int(iv));
            } else if let Ok(fv) = num_str.parse::<f64>() {
                tokens.push(SwfToken::Float(fv));
            } else {
                return Err(format!("invalid numeric literal '{num_str}'"));
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            tokens.push(SwfToken::Ident(source[start..i].to_owned()));
            continue;
        }
        if b == b'/' && can_start_literal(&tokens) {
            let (literal, end) = scan_regexp(source, i)?;
            tokens.push(literal);
            i = end;
            continue;
        }
        if b == b'<' && can_start_xml_literal(&tokens, source, i) {
            let (xml_tok, next_i) = scan_xml_literal(source, i)?;
            tokens.push(xml_tok);
            i = next_i;
            continue;
        }
        let rem = &source[i..];
        // Prefer the longest spelling so >>>= stays a single update of its left operand.
        const OPERATORS: &[(&str, SwfToken)] = &[
            (">>>=", SwfToken::CompoundAssign(SwfAssignOp::UShrAssign)),
            ("===", SwfToken::StrictEq),
            ("!==", SwfToken::StrictNe),
            (">>>", SwfToken::UShr),
            ("<<=", SwfToken::CompoundAssign(SwfAssignOp::ShlAssign)),
            (">>=", SwfToken::CompoundAssign(SwfAssignOp::ShrAssign)),
            ("==", SwfToken::Eq),
            ("=>", SwfToken::FatArrow),
            ("!=", SwfToken::Ne),
            ("<>", SwfToken::Ne),
            ("<=", SwfToken::Le),
            (">=", SwfToken::Ge),
            ("&&", SwfToken::And),
            ("||", SwfToken::Or),
            ("++", SwfToken::PlusPlus),
            ("--", SwfToken::MinusMinus),
            ("+=", SwfToken::CompoundAssign(SwfAssignOp::AddAssign)),
            ("-=", SwfToken::CompoundAssign(SwfAssignOp::SubAssign)),
            ("*=", SwfToken::CompoundAssign(SwfAssignOp::MulAssign)),
            ("/=", SwfToken::CompoundAssign(SwfAssignOp::DivAssign)),
            ("%=", SwfToken::CompoundAssign(SwfAssignOp::ModAssign)),
            ("<<", SwfToken::Shl),
            (">>", SwfToken::Shr),
            ("&=", SwfToken::CompoundAssign(SwfAssignOp::BitAndAssign)),
            ("|=", SwfToken::CompoundAssign(SwfAssignOp::BitOrAssign)),
            ("^=", SwfToken::CompoundAssign(SwfAssignOp::BitXorAssign)),
            ("..", SwfToken::DotDot),
        ];
        if let Some((spelling, token)) = OPERATORS.iter().find(|(op, _)| rem.starts_with(op)) {
            tokens.push(token.clone());
            i += spelling.len();
        } else {
            let tok = match b {
                b'(' => SwfToken::LParen,
                b')' => SwfToken::RParen,
                b'{' => SwfToken::LBrace,
                b'}' => SwfToken::RBrace,
                b'[' => SwfToken::LBracket,
                b']' => SwfToken::RBracket,
                b';' => SwfToken::Semi,
                b',' => SwfToken::Comma,
                b'.' => SwfToken::Dot,
                b'@' => SwfToken::At,
                b':' => SwfToken::Colon,
                b'+' => SwfToken::Plus,
                b'-' => SwfToken::Minus,
                b'*' => SwfToken::Star,
                b'/' => SwfToken::Slash,
                b'%' => SwfToken::Percent,
                b'=' => SwfToken::Assign,
                b'<' => SwfToken::Lt,
                b'>' => SwfToken::Gt,
                b'!' => SwfToken::Not,
                b'&' => SwfToken::BitAnd,
                b'|' => SwfToken::BitOr,
                b'^' => SwfToken::BitXor,
                b'~' => SwfToken::Tilde,
                b'?' => SwfToken::Question,
                _ => {
                    let ch = source[i..].chars().next().unwrap_or('?');
                    return Err(format!(
                        "unsupported syntax token '{ch}' in bounded SWF compiler"
                    ));
                }
            };
            tokens.push(tok);
            i += 1;
        }
        debug_assert_eq!(tokens.len(), prev_len + 1);
    }
    Ok((tokens, tok_starts))
}

pub(super) fn tokenize_swf_script_with_spans(source: &str) -> Result<TokenizedSwfScript, String> {
    let (tokens, tok_starts) = tokenize_swf_script_with_offsets(source)?;
    let mut spans = Vec::with_capacity(tok_starts.len());
    let mut line = 1usize;
    let mut col = 1usize;
    let mut chars = source.char_indices().peekable();
    for &off in &tok_starts {
        let target = off.min(source.len());
        while let Some(&(idx, ch)) = chars.peek() {
            if idx >= target {
                break;
            }
            chars.next();
            if ch == '\n' {
                line += 1;
                col = 1;
            } else if ch == '\r' {
                if chars.peek().is_none_or(|&(_, next_ch)| next_ch != '\n') {
                    line += 1;
                    col = 1;
                }
            } else {
                col += 1;
            }
        }
        spans.push((line, col));
    }
    Ok((tokens, spans))
}

fn can_start_literal(tokens: &[SwfToken]) -> bool {
    match tokens.last() {
        None => true,
        Some(
            SwfToken::LParen
            | SwfToken::LBrace
            | SwfToken::LBracket
            | SwfToken::Semi
            | SwfToken::Comma
            | SwfToken::Colon
            | SwfToken::Question
            | SwfToken::Assign
            | SwfToken::FatArrow
            | SwfToken::CompoundAssign(_)
            | SwfToken::Eq
            | SwfToken::Ne
            | SwfToken::StrictEq
            | SwfToken::StrictNe
            | SwfToken::Lt
            | SwfToken::Le
            | SwfToken::Gt
            | SwfToken::Ge
            | SwfToken::And
            | SwfToken::Or
            | SwfToken::Not
            | SwfToken::BitAnd
            | SwfToken::BitOr
            | SwfToken::BitXor
            | SwfToken::Shl
            | SwfToken::Shr
            | SwfToken::UShr
            | SwfToken::Tilde
            | SwfToken::Plus
            | SwfToken::Minus
            | SwfToken::Star
            | SwfToken::Slash
            | SwfToken::Percent,
        ) => true,
        Some(SwfToken::Ident(kw)) => matches!(
            kw.as_str(),
            "return" | "throw" | "case" | "in" | "typeof" | "delete" | "new" | "else" | "do"
        ),
        _ => false,
    }
}

fn scan_regexp(source: &str, start: usize) -> Result<(SwfToken, usize), String> {
    let begin = start + 1;
    let mut escaped = false;
    let mut in_class = false;
    for (offset, ch) in source[begin..].char_indices() {
        if matches!(ch, '\r' | '\n' | '\u{2028}' | '\u{2029}') {
            break;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => {
                let end = begin + offset;
                let mut flags = String::new();
                for flag in source[end + 1..].chars() {
                    if !(flag.is_ascii_alphanumeric() || matches!(flag, '_' | '$')) {
                        break;
                    }
                    if !"gimsx".contains(flag) || flags.contains(flag) {
                        return Err(format!("invalid or duplicate AS3 RegExp flag '{flag}'"));
                    }
                    flags.push(flag);
                }
                let next = end + 1 + flags.len();
                return Ok((SwfToken::RegExp(source[begin..end].to_owned(), flags), next));
            }
            _ => {}
        }
    }
    Err("unterminated AS3 RegExp literal".to_owned())
}

fn can_start_xml_literal(tokens: &[SwfToken], source: &str, pos: usize) -> bool {
    if !can_start_literal(tokens) {
        return false;
    }
    let after = &source[pos + 1..];
    after.starts_with('>')
        || after.starts_with("!--")
        || after.starts_with("![CDATA[")
        || after.starts_with('?')
        || after.starts_with('{')
        || after
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
}

fn push_xml_raw(pieces: &mut Vec<SwfXmlRawPiece>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(SwfXmlRawPiece::Raw(prev)) = pieces.last_mut() {
        prev.push_str(text);
    } else {
        pieces.push(SwfXmlRawPiece::Raw(text.to_owned()));
    }
}

fn scan_balanced_braces_expr(source: &str, brace_pos: usize) -> Result<(String, usize), String> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut p = brace_pos + 1;
    let mut depth = 1usize;
    while p < len && depth > 0 {
        let b = bytes[p];
        if b == b'"' || b == b'\'' {
            let q = b;
            p += 1;
            let mut closed = false;
            while p < len {
                let ch = source[p..].chars().next().unwrap();
                p += ch.len_utf8();
                if ch == '\\' {
                    if p >= len {
                        return Err(
                            "unterminated string escape inside E4X '{}' interpolation".to_owned()
                        );
                    }
                    let esc = source[p..].chars().next().unwrap();
                    p += esc.len_utf8();
                } else if ch as u32 == u32::from(q) {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return Err("unterminated string literal inside E4X '{}' interpolation".to_owned());
            }
            continue;
        }
        if b == b'/' && p + 1 < len && bytes[p + 1] == b'/' {
            p += 2;
            while p < len && bytes[p] != b'\n' && bytes[p] != b'\r' {
                p += 1;
            }
            continue;
        }
        if b == b'/' && p + 1 < len && bytes[p + 1] == b'*' {
            let Some(rel_end) = source[p + 2..].find("*/") else {
                return Err("unterminated block comment inside E4X '{}' interpolation".to_owned());
            };
            p += 2 + rel_end + 2;
            continue;
        }
        if b == b'{' {
            depth += 1;
            p += 1;
        } else if b == b'}' {
            depth -= 1;
            p += 1;
        } else {
            let ch = source[p..].chars().next().unwrap();
            p += ch.len_utf8();
        }
    }
    if depth != 0 {
        return Err("unterminated '{}' interpolation in E4X XML literal".to_owned());
    }
    let expr_src = source[brace_pos + 1..p - 1].trim().to_owned();
    if expr_src.is_empty() {
        return Err("empty '{}' interpolation in E4X XML literal".to_owned());
    }
    Ok((expr_src, p))
}

fn scan_xml_name(source: &str, pos: usize) -> Option<(String, usize)> {
    let bytes = source.as_bytes();
    let first = *bytes.get(pos)?;
    if !(first.is_ascii_alphabetic() || first == b'_' || first == b':') {
        return None;
    }
    let mut p = pos + 1;
    while p < bytes.len()
        && (bytes[p].is_ascii_alphanumeric() || matches!(bytes[p], b'_' | b':' | b'-' | b'.'))
    {
        p += 1;
    }
    Some((source[pos..p].to_owned(), p))
}

fn scan_xml_open_tag(
    source: &str,
    start: usize,
    pieces: &mut Vec<SwfXmlRawPiece>,
    tag_stack: &mut Vec<Option<String>>,
) -> Result<usize, String> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut p = start + 1;
    push_xml_raw(pieces, "<");

    let tag_name = if p < len && bytes[p] == b'{' {
        let (e, next_p) = scan_balanced_braces_expr(source, p)?;
        pieces.push(SwfXmlRawPiece::ElemExpr(e));
        p = next_p;
        None
    } else if let Some((tname, next_p)) = scan_xml_name(source, p) {
        push_xml_raw(pieces, &tname);
        p = next_p;
        Some(tname)
    } else {
        return Err("invalid XML element tag name in E4X literal".to_owned());
    };

    loop {
        let ws_start = p;
        while p < len && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if p > ws_start {
            push_xml_raw(pieces, &source[ws_start..p]);
        }
        if p >= len {
            return Err("unterminated XML start tag in E4X literal".to_owned());
        }
        if source[p..].starts_with("/>") {
            push_xml_raw(pieces, "/>");
            return Ok(p + 2);
        }
        if bytes[p] == b'>' {
            if tag_stack.len() >= MAX_SWF_CHAIN_LEN {
                return Err(format!(
                    "script exceeds maximum XML nesting depth ({MAX_SWF_CHAIN_LEN}) in bounded SWF compiler"
                ));
            }
            push_xml_raw(pieces, ">");
            tag_stack.push(tag_name);
            return Ok(p + 1);
        }

        if bytes[p] == b'{' {
            let (e, next_p) = scan_balanced_braces_expr(source, p)?;
            pieces.push(SwfXmlRawPiece::ElemExpr(e));
            p = next_p;
        } else if let Some((aname, next_p)) = scan_xml_name(source, p) {
            push_xml_raw(pieces, &aname);
            p = next_p;
        } else {
            return Err("expected XML attribute name or '>' in E4X literal".to_owned());
        }

        while p < len && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if p >= len || bytes[p] != b'=' {
            return Err("expected '=' after XML attribute name in E4X literal".to_owned());
        }
        push_xml_raw(pieces, "=");
        p += 1;
        while p < len && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if p >= len {
            return Err("unterminated XML attribute in E4X literal".to_owned());
        }
        if bytes[p] == b'"' || bytes[p] == b'\'' {
            let q = bytes[p] as char;
            let Some(rel_end) = source[p + 1..].find(q) else {
                return Err("unterminated XML attribute string in E4X literal".to_owned());
            };
            let attr_end = p + 1 + rel_end + 1;
            push_xml_raw(pieces, &source[p..attr_end]);
            p = attr_end;
        } else if bytes[p] == b'{' {
            push_xml_raw(pieces, "\"");
            let (e, next_p) = scan_balanced_braces_expr(source, p)?;
            pieces.push(SwfXmlRawPiece::AttrExpr(e));
            push_xml_raw(pieces, "\"");
            p = next_p;
        } else {
            return Err(
                "expected quoted string or '{...}' for XML attribute value in E4X literal"
                    .to_owned(),
            );
        }
    }
}

fn scan_xml_literal(source: &str, start: usize) -> Result<(SwfToken, usize), String> {
    if source[start..].starts_with("<!--") {
        let Some(rel_end) = source[start + 4..].find("-->") else {
            return Err("unterminated XML comment in E4X literal".to_owned());
        };
        let end = start + 4 + rel_end + 3;
        return Ok((
            SwfToken::XmlLiteral {
                is_list: false,
                pieces: vec![SwfXmlRawPiece::Raw(source[start..end].to_owned())],
            },
            end,
        ));
    }
    if source[start..].starts_with("<![CDATA[") {
        let Some(rel_end) = source[start + 9..].find("]]>") else {
            return Err("unterminated XML CDATA section in E4X literal".to_owned());
        };
        let end = start + 9 + rel_end + 3;
        return Ok((
            SwfToken::XmlLiteral {
                is_list: false,
                pieces: vec![SwfXmlRawPiece::Raw(source[start..end].to_owned())],
            },
            end,
        ));
    }
    if source[start..].starts_with("<?") {
        let Some(rel_end) = source[start + 2..].find("?>") else {
            return Err("unterminated XML processing instruction in E4X literal".to_owned());
        };
        let end = start + 2 + rel_end + 2;
        return Ok((
            SwfToken::XmlLiteral {
                is_list: false,
                pieces: vec![SwfXmlRawPiece::Raw(source[start..end].to_owned())],
            },
            end,
        ));
    }

    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut pieces = Vec::new();
    let mut tag_stack: Vec<Option<String>> = Vec::new();
    let (is_list, mut p) = if source[start..].starts_with("<>") {
        tag_stack.push(Some(String::new()));
        (true, start + 2)
    } else {
        let next_p = scan_xml_open_tag(source, start, &mut pieces, &mut tag_stack)?;
        (false, next_p)
    };

    while !tag_stack.is_empty() {
        if p >= len {
            return Err("unterminated XML element in E4X literal".to_owned());
        }
        if bytes[p] == b'{' {
            let (e, next_p) = scan_balanced_braces_expr(source, p)?;
            pieces.push(SwfXmlRawPiece::ElemExpr(e));
            p = next_p;
        } else if source[p..].starts_with("<!--") {
            let Some(rel_end) = source[p + 4..].find("-->") else {
                return Err("unterminated XML comment in E4X literal".to_owned());
            };
            let end = p + 4 + rel_end + 3;
            push_xml_raw(&mut pieces, &source[p..end]);
            p = end;
        } else if source[p..].starts_with("<![CDATA[") {
            let Some(rel_end) = source[p + 9..].find("]]>") else {
                return Err("unterminated XML CDATA section in E4X literal".to_owned());
            };
            let end = p + 9 + rel_end + 3;
            push_xml_raw(&mut pieces, &source[p..end]);
            p = end;
        } else if source[p..].starts_with("<?") {
            let Some(rel_end) = source[p + 2..].find("?>") else {
                return Err("unterminated XML processing instruction in E4X literal".to_owned());
            };
            let end = p + 2 + rel_end + 2;
            push_xml_raw(&mut pieces, &source[p..end]);
            p = end;
        } else if source[p..].starts_with("</") {
            if is_list && tag_stack.len() == 1 && source[p..].starts_with("</>") {
                tag_stack.pop();
                p += 3;
                break;
            }
            p += 2;
            while p < len && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            push_xml_raw(&mut pieces, "</");
            let close_name = if p < len && bytes[p] == b'{' {
                let (e, next_p) = scan_balanced_braces_expr(source, p)?;
                pieces.push(SwfXmlRawPiece::ElemExpr(e));
                p = next_p;
                None
            } else if let Some((cname, next_p)) = scan_xml_name(source, p) {
                push_xml_raw(&mut pieces, &cname);
                p = next_p;
                Some(cname)
            } else {
                return Err("invalid XML closing tag in E4X literal".to_owned());
            };
            while p < len && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if p >= len || bytes[p] != b'>' {
                return Err("expected '>' in XML closing tag in E4X literal".to_owned());
            }
            push_xml_raw(&mut pieces, ">");
            p += 1;
            let expected = tag_stack.pop().unwrap_or(None);
            if let (Some(open_n), Some(close_n)) = (expected, close_name)
                && open_n != close_n
            {
                return Err(format!(
                    "mismatched XML closing tag '</{close_n}>' for '<{open_n}>' in E4X literal"
                ));
            }
        } else if bytes[p] == b'<' {
            p = scan_xml_open_tag(source, p, &mut pieces, &mut tag_stack)?;
        } else {
            let text_start = p;
            while p < len && bytes[p] != b'<' && bytes[p] != b'{' {
                let ch = source[p..].chars().next().unwrap();
                p += ch.len_utf8();
            }
            push_xml_raw(&mut pieces, &source[text_start..p]);
        }
    }

    Ok((SwfToken::XmlLiteral { is_list, pieces }, p))
}

pub(super) const MAX_SWF_PARSE_DEPTH: usize = 28;
pub(super) const MAX_SWF_CHAIN_LEN: usize = 256;
pub(super) const MAX_SWF_AST_DEPTH: usize = 256;

pub(super) struct SwfParser {
    pub(super) tokens: Vec<SwfToken>,
    pub(super) spans: Vec<(usize, usize)>,
    pub(super) pos: usize,
    pub(super) is_avm2: bool,
    pub(super) depth: usize,
    pub(super) expr_nesting: usize,
    pub(super) function_depth: usize,
    pub(super) in_function_expression: bool,
    pub(super) allow_in: bool,
    as2_imports: HashMap<String, String>,
}

impl SwfParser {
    pub(super) fn new(tokens: Vec<SwfToken>, is_avm2: bool) -> Self {
        Self::with_depth(tokens, is_avm2, 0)
    }

    pub(super) fn with_spans(
        tokens: Vec<SwfToken>,
        spans: Vec<(usize, usize)>,
        is_avm2: bool,
    ) -> Self {
        Self {
            tokens,
            spans,
            pos: 0,
            is_avm2,
            depth: 0,
            expr_nesting: 0,
            function_depth: 0,
            in_function_expression: false,
            allow_in: true,
            as2_imports: HashMap::new(),
        }
    }

    pub(super) fn with_depth(tokens: Vec<SwfToken>, is_avm2: bool, depth: usize) -> Self {
        Self {
            tokens,
            spans: Vec::new(),
            pos: 0,
            is_avm2,
            depth,
            expr_nesting: 0,
            function_depth: 0,
            in_function_expression: false,
            allow_in: true,
            as2_imports: HashMap::new(),
        }
    }

    pub(super) fn span_at(&self, pos: usize) -> (usize, usize) {
        self.spans.get(pos).copied().unwrap_or((1, 1))
    }

    fn with_recursion_guard<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.depth >= MAX_SWF_PARSE_DEPTH {
            return Err(format!(
                "script exceeds maximum nesting depth ({MAX_SWF_PARSE_DEPTH}) in bounded SWF compiler"
            ));
        }
        self.depth += 1;
        let res = f(self);
        self.depth -= 1;
        res
    }

    pub(super) fn peek(&self) -> Option<&SwfToken> {
        self.tokens.get(self.pos)
    }

    pub(super) fn next(&mut self) -> Option<SwfToken> {
        if self.pos < self.tokens.len() {
            let t = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(t)
        } else {
            None
        }
    }

    pub(super) fn eat(&mut self, expected: &SwfToken) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn expect(&mut self, expected: &SwfToken) -> Result<(), String> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(format!(
                "expected {expected:?}, found {:?} in bounded SWF compiler",
                self.peek()
            ))
        }
    }

    pub(super) fn expect_ident(&mut self) -> Result<String, String> {
        match self.next() {
            Some(SwfToken::Ident(s)) => Ok(s),
            other => Err(format!(
                "expected identifier, found {other:?} in bounded SWF compiler"
            )),
        }
    }

    pub(super) fn parse_optional_type_name(&mut self) -> Result<Option<String>, String> {
        if !self.eat(&SwfToken::Colon) {
            return Ok(None);
        }
        if self.is_avm2 && self.peek() == Some(&SwfToken::CompoundAssign(SwfAssignOp::MulAssign)) {
            // In a type annotation ":*=" means wildcard followed by an initializer.
            self.tokens[self.pos] = SwfToken::Assign;
            return Ok(None);
        }
        if self.eat(&SwfToken::Star) {
            return Ok(None);
        }
        let mut name = self.expect_ident()?;
        while self.eat(&SwfToken::Dot) {
            if self.eat(&SwfToken::Lt) {
                let mut depth = 1usize;
                while depth > 0 {
                    match self.next() {
                        Some(SwfToken::Lt) => depth += 1,
                        Some(SwfToken::Gt) => depth -= 1,
                        Some(SwfToken::Ge) if depth == 1 => {
                            self.pos -= 1;
                            self.tokens[self.pos] = SwfToken::Assign;
                            break;
                        }
                        Some(SwfToken::Shr) => depth = depth.saturating_sub(2),
                        Some(SwfToken::UShr) => depth = depth.saturating_sub(3),
                        Some(_) => {}
                        None => return Err("unterminated generic type annotation".to_owned()),
                    }
                }
                break;
            }
            let next = self.expect_ident()?;
            name.push('.');
            name.push_str(&next);
        }
        Ok(Some(name))
    }

    pub(super) fn skip_type_annotation(&mut self) -> Result<(), String> {
        let _ = self.parse_optional_type_name()?;
        Ok(())
    }

    pub(super) fn parse_stmt_list(&mut self, stop_at_rbrace: bool) -> Result<Vec<SwfStmt>, String> {
        let mut stmts = Vec::new();
        while let Some(tok) = self.peek() {
            if stop_at_rbrace && *tok == SwfToken::RBrace {
                break;
            }
            if *tok == SwfToken::Semi {
                self.pos += 1;
                continue;
            }
            self.parse_stmt_into(&mut stmts)?;
        }
        Ok(stmts)
    }

    pub(super) fn parse_block_or_single(&mut self) -> Result<Vec<SwfStmt>, String> {
        if self.eat(&SwfToken::LBrace) {
            let stmts = self.parse_stmt_list(true)?;
            self.expect(&SwfToken::RBrace)?;
            Ok(stmts)
        } else {
            let mut stmts = Vec::new();
            self.parse_stmt_into(&mut stmts)?;
            Ok(stmts)
        }
    }

    pub(super) fn consume_optional_semi(&mut self) {
        while self.eat(&SwfToken::Semi) {}
    }

    pub(super) fn parse_stmt_into(&mut self, out: &mut Vec<SwfStmt>) -> Result<(), String> {
        self.with_recursion_guard(|this| this.parse_stmt_into_inner(out))
    }

    fn parse_stmt_into_inner(&mut self, out: &mut Vec<SwfStmt>) -> Result<(), String> {
        while let Some(SwfToken::Ident(m)) = self.peek() {
            if matches!(
                m.as_str(),
                "public" | "private" | "protected" | "internal" | "static" | "override" | "final"
            ) {
                self.pos += 1;
            } else {
                break;
            }
        }
        let Some(tok) = self.peek().cloned() else {
            return Ok(());
        };
        match tok {
            SwfToken::Semi => {
                self.pos += 1;
                Ok(())
            }
            SwfToken::LBrace => {
                self.pos += 1;
                let inner = self.parse_stmt_list(true)?;
                self.expect(&SwfToken::RBrace)?;
                out.push(SwfStmt::Block(inner));
                Ok(())
            }
            SwfToken::Ident(ref kw) => match kw.as_str() {
                "with" if !self.is_avm2 => {
                    self.pos += 1;
                    self.expect(&SwfToken::LParen)?;
                    let object = self.parse_expr()?;
                    self.expect(&SwfToken::RParen)?;
                    let body = self.parse_block_or_single()?;
                    out.push(SwfStmt::With { object, body });
                    Ok(())
                }
                "with" => Err(format!(
                    "ActionScript '{kw}' is not supported by the bounded SWF compiler"
                )),
                "default"
                    if self.is_avm2
                        && self.tokens.get(self.pos + 1)
                            == Some(&SwfToken::Ident("xml".to_owned()))
                        && self.tokens.get(self.pos + 2)
                            == Some(&SwfToken::Ident("namespace".to_owned())) =>
                {
                    self.pos += 3;
                    self.expect(&SwfToken::Assign)?;
                    let ns_expr = self.parse_expr()?;
                    self.consume_optional_semi();
                    out.push(SwfStmt::DefaultXmlNamespace(ns_expr));
                    Ok(())
                }
                "catch" | "finally" | "case" | "default" => Err(format!(
                    "unexpected ActionScript '{kw}' outside its enclosing statement in bounded SWF compiler"
                )),
                "package" => Err(
                    "ActionScript 'package' declaration is not allowed inside a statement block"
                        .to_owned(),
                ),
                "class" | "interface" => {
                    if self.is_avm2 || self.function_depth > 0 {
                        return Err(
                            "ActionScript 'class' declaration is not allowed inside a statement block"
                                .to_owned(),
                        );
                    }
                    let cls_stmt = self.parse_as2_class_decl()?;
                    out.push(cls_stmt);
                    Ok(())
                }
                "dynamic" | "public" | "internal" if !self.is_avm2 && self.function_depth == 0 => {
                    let mut look = self.pos;
                    while let Some(SwfToken::Ident(m)) = self.tokens.get(look) {
                        if matches!(m.as_str(), "dynamic" | "public" | "internal") {
                            look += 1;
                        } else {
                            break;
                        }
                    }
                    if matches!(
                        self.tokens.get(look),
                        Some(SwfToken::Ident(target_kw)) if target_kw == "class" || target_kw == "interface"
                    ) {
                        self.pos = look;
                        let cls_stmt = self.parse_as2_class_decl()?;
                        out.push(cls_stmt);
                        Ok(())
                    } else {
                        let stmt = self.parse_simple_assign_or_expr_stmt()?;
                        self.consume_optional_semi();
                        out.push(stmt);
                        Ok(())
                    }
                }
                "import" => {
                    self.pos += 1;
                    let mut path = self.expect_ident()?;
                    while self.eat(&SwfToken::Dot) {
                        path.push('.');
                        if self.eat(&SwfToken::Star) {
                            path.push('*');
                            break;
                        }
                        path.push_str(&self.expect_ident()?);
                    }
                    if !self.is_avm2
                        && let Some((package, name)) = path.rsplit_once('.')
                    {
                        let imports: &[&str] = match (package, name) {
                            ("flash.geom", "*") => &[
                                "Point",
                                "Rectangle",
                                "Matrix",
                                "ColorTransform",
                                "Transform",
                            ],
                            ("flash.display", "*") => &["BitmapData"],
                            ("flash.filters", "*") => &[
                                "BitmapFilter",
                                "BlurFilter",
                                "GlowFilter",
                                "DropShadowFilter",
                                "BevelFilter",
                                "GradientGlowFilter",
                                "GradientBevelFilter",
                                "ConvolutionFilter",
                                "ColorMatrixFilter",
                                "DisplacementMapFilter",
                            ],
                            ("flash.external", "*") => &["ExternalInterface"],
                            ("flash.net", "*") => &["FileReference", "FileReferenceList"],
                            ("flash.text", "*") => &["TextRenderer"],
                            (_, "*") => &[], // custom classes also expose a short constructor
                            _ => std::slice::from_ref(&name),
                        };
                        for &class in imports {
                            if let Some(old) = self
                                .as2_imports
                                .insert(class.to_owned(), package.to_owned())
                                && old != package
                            {
                                return Err(format!(
                                    "ambiguous AS2 import '{class}' from '{old}' and '{package}'"
                                ));
                            }
                        }
                    }
                    self.consume_optional_semi();
                    Ok(())
                }
                "break" => {
                    self.pos += 1;
                    self.consume_optional_semi();
                    out.push(SwfStmt::Break);
                    Ok(())
                }
                "continue" => {
                    self.pos += 1;
                    self.consume_optional_semi();
                    out.push(SwfStmt::Continue);
                    Ok(())
                }
                "throw" => {
                    self.pos += 1;
                    let expr = self.parse_expr()?;
                    self.consume_optional_semi();
                    out.push(SwfStmt::Throw(expr));
                    Ok(())
                }
                "switch" => {
                    self.pos += 1;
                    self.expect(&SwfToken::LParen)?;
                    let discriminant = self.parse_expr()?;
                    self.expect(&SwfToken::RParen)?;
                    self.expect(&SwfToken::LBrace)?;
                    let mut cases = Vec::new();
                    while self.peek().is_some() && self.peek() != Some(&SwfToken::RBrace) {
                        if self.eat(&SwfToken::Semi) {
                            continue;
                        }
                        let case_expr = if self.peek() == Some(&SwfToken::Ident("case".to_owned()))
                        {
                            self.pos += 1;
                            let ce = self.parse_expr()?;
                            self.expect(&SwfToken::Colon)?;
                            Some(ce)
                        } else if self.peek() == Some(&SwfToken::Ident("default".to_owned())) {
                            self.pos += 1;
                            self.expect(&SwfToken::Colon)?;
                            None
                        } else {
                            return Err(format!(
                                "expected 'case' or 'default' inside switch, found {:?} in bounded SWF compiler",
                                self.peek()
                            ));
                        };
                        let mut case_stmts = Vec::new();
                        while let Some(next_tok) = self.peek() {
                            if *next_tok == SwfToken::RBrace {
                                break;
                            }
                            if matches!(
                                next_tok,
                                SwfToken::Ident(id)
                                    if id == "case"
                                        || (id == "default"
                                            && self.tokens.get(self.pos + 1)
                                                != Some(&SwfToken::Ident("xml".to_owned())))
                            ) {
                                break;
                            }
                            if *next_tok == SwfToken::Semi {
                                self.pos += 1;
                                continue;
                            }
                            self.parse_stmt_into(&mut case_stmts)?;
                        }
                        cases.push((case_expr, case_stmts));
                    }
                    self.expect(&SwfToken::RBrace)?;
                    out.push(SwfStmt::Switch {
                        discriminant,
                        cases,
                    });
                    Ok(())
                }
                "try" => {
                    self.pos += 1;
                    self.expect(&SwfToken::LBrace)?;
                    let try_body = self.parse_stmt_list(true)?;
                    self.expect(&SwfToken::RBrace)?;
                    let mut catches = Vec::new();
                    while self.peek() == Some(&SwfToken::Ident("catch".to_owned())) {
                        self.pos += 1;
                        self.expect(&SwfToken::LParen)?;
                        let var_name = self.expect_ident()?;
                        let exc_type = self.parse_optional_type_name()?;
                        self.expect(&SwfToken::RParen)?;
                        self.expect(&SwfToken::LBrace)?;
                        let catch_body = self.parse_stmt_list(true)?;
                        self.expect(&SwfToken::RBrace)?;
                        catches.push((var_name, exc_type, catch_body));
                    }
                    let finally_body =
                        if self.peek() == Some(&SwfToken::Ident("finally".to_owned())) {
                            self.pos += 1;
                            self.expect(&SwfToken::LBrace)?;
                            let fin = self.parse_stmt_list(true)?;
                            self.expect(&SwfToken::RBrace)?;
                            Some(fin)
                        } else {
                            None
                        };
                    if catches.is_empty() && finally_body.is_none() {
                        return Err(
                            "expected 'catch' or 'finally' after 'try' block in bounded SWF compiler"
                                .to_owned(),
                        );
                    }
                    out.push(SwfStmt::Try {
                        try_body,
                        catches,
                        finally_body,
                    });
                    Ok(())
                }
                "var" | "const" => {
                    self.pos += 1;
                    loop {
                        let name = self.expect_ident()?;
                        let type_ann = self.parse_optional_type_name()?;
                        let init = if self.eat(&SwfToken::Assign) {
                            Some(self.parse_expr()?)
                        } else {
                            None
                        };
                        out.push(SwfStmt::VarDecl {
                            name,
                            type_ann,
                            init,
                        });
                        if !self.eat(&SwfToken::Comma) {
                            break;
                        }
                    }
                    self.consume_optional_semi();
                    Ok(())
                }
                "if" => {
                    self.pos += 1;
                    let mut branches = Vec::new();
                    let mut final_else = None;
                    loop {
                        if branches.len() >= 1024 {
                            return Err(
                                "script exceeds maximum else-if chain length (1024) in bounded SWF compiler"
                                    .to_owned(),
                            );
                        }
                        self.expect(&SwfToken::LParen)?;
                        let cond = self.parse_expr()?;
                        self.expect(&SwfToken::RParen)?;
                        let then_branch = self.parse_block_or_single()?;
                        branches.push((cond, then_branch));
                        if self.peek() == Some(&SwfToken::Ident("else".to_owned())) {
                            self.pos += 1;
                            if self.peek() == Some(&SwfToken::Ident("if".to_owned())) {
                                self.pos += 1;
                                continue;
                            }
                            final_else = Some(self.parse_block_or_single()?);
                        }
                        break;
                    }
                    let mut current_else = final_else;
                    while let Some((cond, then_branch)) = branches.pop() {
                        let stmt = SwfStmt::If {
                            cond,
                            then_branch,
                            else_branch: current_else,
                        };
                        if branches.is_empty() {
                            out.push(stmt);
                            return Ok(());
                        }
                        current_else = Some(vec![stmt]);
                    }
                    Ok(())
                }
                "while" | "do" => {
                    let post_test = kw == "do";
                    self.pos += 1;
                    let first_body = if post_test {
                        let body = self.parse_block_or_single()?;
                        self.expect(&SwfToken::Ident("while".to_owned()))?;
                        Some(body)
                    } else {
                        None
                    };
                    self.expect(&SwfToken::LParen)?;
                    let cond = self.parse_expr()?;
                    self.expect(&SwfToken::RParen)?;
                    let body = match first_body {
                        Some(body) => {
                            self.consume_optional_semi();
                            body
                        }
                        None => self.parse_block_or_single()?,
                    };
                    out.push(SwfStmt::While {
                        post_test,
                        cond,
                        body,
                    });
                    Ok(())
                }
                "for" => {
                    self.pos += 1;
                    let is_each = if self.peek() == Some(&SwfToken::Ident("each".to_owned())) {
                        self.pos += 1;
                        true
                    } else {
                        false
                    };
                    self.expect(&SwfToken::LParen)?;
                    if is_each {
                        let is_var_decl = matches!(
                            self.peek(),
                            Some(SwfToken::Ident(k)) if k == "var" || k == "const"
                        );
                        if is_var_decl {
                            self.pos += 1;
                        }
                        let var_name = self.expect_ident()?;
                        self.skip_type_annotation()?;
                        if self.next() != Some(SwfToken::Ident("in".to_owned())) {
                            return Err("expected 'in' inside 'for each' loop header".to_owned());
                        }
                        let object = self.parse_expr()?;
                        self.expect(&SwfToken::RParen)?;
                        let body = self.parse_block_or_single()?;
                        out.push(SwfStmt::ForIn {
                            is_each: true,
                            is_var_decl,
                            var_name,
                            object,
                            body,
                        });
                        return Ok(());
                    }
                    let init = if self.eat(&SwfToken::Semi) {
                        None
                    } else {
                        let saved_allow_in = self.allow_in;
                        self.allow_in = false;
                        let mut init_stmts = Vec::new();
                        if self.peek() == Some(&SwfToken::Ident("var".to_owned()))
                            || self.peek() == Some(&SwfToken::Ident("const".to_owned()))
                        {
                            self.pos += 1;
                            let name = self.expect_ident()?;
                            let type_ann = self.parse_optional_type_name()?;
                            if self.peek() == Some(&SwfToken::Ident("in".to_owned())) {
                                self.pos += 1;
                                self.allow_in = saved_allow_in;
                                let object = self.parse_expr()?;
                                self.expect(&SwfToken::RParen)?;
                                let body = self.parse_block_or_single()?;
                                out.push(SwfStmt::ForIn {
                                    is_each: false,
                                    is_var_decl: true,
                                    var_name: name,
                                    object,
                                    body,
                                });
                                return Ok(());
                            }
                            let init_val = if self.eat(&SwfToken::Assign) {
                                Some(self.parse_expr()?)
                            } else {
                                None
                            };
                            init_stmts.push(SwfStmt::VarDecl {
                                name,
                                type_ann,
                                init: init_val,
                            });
                        } else {
                            let saved_pos = self.pos;
                            if let Some(SwfToken::Ident(var_name)) = self.peek().cloned() {
                                self.pos += 1;
                                if self.peek() == Some(&SwfToken::Ident("in".to_owned())) {
                                    self.pos += 1;
                                    self.allow_in = saved_allow_in;
                                    let object = self.parse_expr()?;
                                    self.expect(&SwfToken::RParen)?;
                                    let body = self.parse_block_or_single()?;
                                    out.push(SwfStmt::ForIn {
                                        is_each: false,
                                        is_var_decl: false,
                                        var_name,
                                        object,
                                        body,
                                    });
                                    return Ok(());
                                }
                                self.pos = saved_pos;
                            }
                            let s = self.parse_simple_assign_or_expr_stmt();
                            self.allow_in = saved_allow_in;
                            init_stmts.push(s?);
                        }
                        self.allow_in = saved_allow_in;
                        self.expect(&SwfToken::Semi)?;
                        init_stmts.into_iter().next().map(Box::new)
                    };
                    let cond = if self.eat(&SwfToken::Semi) {
                        None
                    } else {
                        let c = self.parse_expr()?;
                        self.expect(&SwfToken::Semi)?;
                        Some(c)
                    };
                    let update = if self.eat(&SwfToken::RParen) {
                        None
                    } else {
                        let u = self.parse_simple_assign_or_expr_stmt()?;
                        self.expect(&SwfToken::RParen)?;
                        Some(Box::new(u))
                    };
                    let body = self.parse_block_or_single()?;
                    out.push(SwfStmt::For {
                        init,
                        cond,
                        update,
                        body,
                    });
                    Ok(())
                }
                "function" => {
                    self.pos += 1;
                    let name = self.expect_ident()?;
                    let (params, param_types, opt_defaults, rest_param) =
                        self.parse_fn_params_with_defaults()?;
                    let return_type = self.parse_optional_type_name()?;
                    self.expect(&SwfToken::LBrace)?;
                    self.function_depth += 1;
                    let body = self.parse_stmt_list(true)?;
                    self.function_depth -= 1;
                    self.expect(&SwfToken::RBrace)?;
                    if self.in_function_expression && find_event_handler_in_stmts(&body).is_some() {
                        return Err(
                            "AVM1 object event handler syntax is not allowed inside a function expression"
                                .to_owned(),
                        );
                    }
                    out.push(SwfStmt::FunctionDecl {
                        name,
                        params,
                        param_types,
                        return_type,
                        opt_defaults,
                        rest_param,
                        body,
                    });
                    Ok(())
                }
                "return" => {
                    self.pos += 1;
                    if self.eat(&SwfToken::Semi)
                        || self.peek() == Some(&SwfToken::RBrace)
                        || self.peek().is_none()
                    {
                        out.push(SwfStmt::Return(None));
                    } else {
                        let expr = self.parse_expr()?;
                        self.consume_optional_semi();
                        out.push(SwfStmt::Return(Some(expr)));
                    }
                    Ok(())
                }
                "on" | "onClipEvent" => {
                    if self.is_avm2 {
                        return Err(format!(
                            "AVM1 '{kw}(...)' event handler syntax is not supported in ActionScript 3"
                        ));
                    }
                    let is_clip_event = kw == "onClipEvent";
                    self.pos += 1;
                    self.expect(&SwfToken::LParen)?;
                    let mut events = Vec::new();
                    loop {
                        let ev = self.expect_ident()?;
                        if ev == "keyPress" {
                            if let Some(SwfToken::Str(k)) = self.peek().cloned() {
                                self.pos += 1;
                                events.push(format!("keyPress \"{k}\""));
                            } else {
                                return Err(
                                    "expected string literal after 'keyPress' in event handler"
                                        .to_owned(),
                                );
                            }
                        } else {
                            events.push(ev);
                        }
                        if !self.eat(&SwfToken::Comma) {
                            break;
                        }
                    }
                    self.expect(&SwfToken::RParen)?;
                    self.expect(&SwfToken::LBrace)?;
                    let body = self.parse_stmt_list(true)?;
                    self.expect(&SwfToken::RBrace)?;
                    out.push(SwfStmt::EventHandler {
                        is_clip_event,
                        events,
                        body,
                    });
                    Ok(())
                }
                _ => {
                    let stmt = self.parse_simple_assign_or_expr_stmt()?;
                    self.consume_optional_semi();
                    out.push(stmt);
                    Ok(())
                }
            },
            SwfToken::PlusPlus | SwfToken::MinusMinus | SwfToken::LParen => {
                let stmt = self.parse_simple_assign_or_expr_stmt()?;
                self.consume_optional_semi();
                out.push(stmt);
                Ok(())
            }
            other => Err(format!(
                "unexpected token {other:?} at start of statement in bounded SWF compiler"
            )),
        }
    }

    pub(super) fn parse_as2_class_decl(&mut self) -> Result<SwfStmt, String> {
        let is_interface = self.eat(&SwfToken::Ident("interface".to_owned()));
        if !is_interface {
            self.expect(&SwfToken::Ident("class".to_owned()))?;
        }
        let mut full_name = self.expect_ident()?;
        while self.eat(&SwfToken::Dot) {
            if full_name.bytes().filter(|b| *b == b'.').count() >= MAX_SWF_CHAIN_LEN {
                return Err("AS2 package nesting exceeds the SWF class name limit".to_owned());
            }
            let seg = self.expect_ident()?;
            full_name.push('.');
            full_name.push_str(&seg);
        }
        let short_name = full_name
            .rsplit_once('.')
            .map_or(full_name.as_str(), |(_, s)| s)
            .to_owned();
        let super_name =
            if !is_interface && self.peek() == Some(&SwfToken::Ident("extends".to_owned())) {
                self.pos += 1;
                let mut sup = self.expect_ident()?;
                while self.eat(&SwfToken::Dot) {
                    let seg = self.expect_ident()?;
                    sup.push('.');
                    sup.push_str(&seg);
                }
                Some(sup)
            } else {
                None
            };
        let mut interfaces = Vec::new();
        let keyword = if is_interface {
            "extends"
        } else {
            "implements"
        };
        if self.peek() == Some(&SwfToken::Ident(keyword.to_owned())) {
            self.pos += 1;
            loop {
                interfaces.push(parse_dotted_name(self)?);
                if !self.eat(&SwfToken::Comma) {
                    break;
                }
            }
        }
        self.expect(&SwfToken::LBrace)?;
        let mut ctor = None;
        let mut methods = Vec::new();
        let mut fields = Vec::new();
        while self.peek().is_some() && self.peek() != Some(&SwfToken::RBrace) {
            if self.eat(&SwfToken::Semi) {
                continue;
            }
            let mut is_static = false;
            while let Some(SwfToken::Ident(m)) = self.peek() {
                if matches!(
                    m.as_str(),
                    "public" | "private" | "protected" | "internal" | "static" | "dynamic"
                ) {
                    if m == "static" {
                        is_static = true;
                    }
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.peek() == Some(&SwfToken::Ident("function".to_owned())) {
                self.pos += 1;
                let mut fn_name = self.expect_ident()?;
                if matches!(fn_name.as_str(), "get" | "set")
                    && matches!(self.peek(), Some(SwfToken::Ident(_)))
                {
                    fn_name.push(' ');
                    fn_name.push_str(&self.expect_ident()?);
                }
                self.expect(&SwfToken::LParen)?;
                let mut params = Vec::new();
                if !self.eat(&SwfToken::RParen) {
                    loop {
                        let pname = self.expect_ident()?;
                        self.skip_type_annotation()?;
                        if self.eat(&SwfToken::Assign) {
                            return Err(format!(
                                "AS2 class parameter '{pname}' cannot have a default initializer"
                            ));
                        }
                        params.push(pname);
                        if self.eat(&SwfToken::Comma) {
                            continue;
                        }
                        self.expect(&SwfToken::RParen)?;
                        break;
                    }
                }
                let result = self.parse_optional_type_name()?;
                if (fn_name.starts_with("get ")
                    && (!params.is_empty()
                        || result
                            .as_deref()
                            .is_some_and(|ty| ty.eq_ignore_ascii_case("void"))))
                    || (fn_name.starts_with("set ")
                        && (params.len() != 1
                            || result
                                .as_deref()
                                .is_some_and(|ty| !ty.eq_ignore_ascii_case("void"))))
                {
                    return Err(format!("invalid AS2 accessor signature '{fn_name}'"));
                }
                if is_interface {
                    if is_static || fn_name == short_name || self.peek() == Some(&SwfToken::LBrace)
                    {
                        return Err("AS2 interfaces contain instance method signatures only".into());
                    }
                    self.consume_optional_semi();
                    methods.push((false, fn_name, params, Vec::new()));
                    continue;
                }
                self.expect(&SwfToken::LBrace)?;
                self.function_depth += 1;
                let body_res = self.parse_stmt_list(true);
                self.function_depth -= 1;
                let body = body_res?;
                self.expect(&SwfToken::RBrace)?;
                if !is_static && fn_name == short_name {
                    if ctor.is_some() {
                        return Err(format!("duplicate AS2 constructor for '{full_name}'"));
                    }
                    ctor = Some((params, body));
                } else {
                    methods.push((is_static, fn_name, params, body));
                }
            } else if matches!(
                self.peek(),
                Some(SwfToken::Ident(k)) if k == "var" || k == "const"
            ) {
                if is_interface {
                    return Err("AS2 interfaces cannot declare fields".into());
                }
                self.pos += 1;
                loop {
                    let fname = self.expect_ident()?;
                    self.skip_type_annotation()?;
                    let init = if self.eat(&SwfToken::Assign) {
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    fields.push((is_static, fname, init));
                    if !self.eat(&SwfToken::Comma) {
                        break;
                    }
                }
                self.consume_optional_semi();
            } else {
                return Err(format!(
                    "unexpected member token {:?} inside AS2 class '{}'",
                    self.peek(),
                    short_name
                ));
            }
        }
        self.expect(&SwfToken::RBrace)?;
        let static_names: HashMap<_, _> = methods
            .iter()
            .filter(|(is_st, _, _, _)| *is_st)
            .map(|(_, mname, _, _)| as2_property_name(mname).to_owned())
            .chain(
                fields
                    .iter()
                    .filter(|(is_st, _, _)| *is_st)
                    .map(|(_, fname, _)| fname.clone()),
            )
            .map(|n| (n, full_name.clone()))
            .collect();
        if !static_names.is_empty() {
            if let Some((ref cparams, ref mut cbody)) = ctor {
                qualify_as2_members_in_fn(&static_names, cparams, cbody);
            }
            for (_, _, mparams, mbody) in &mut methods {
                qualify_as2_members_in_fn(&static_names, mparams, mbody);
            }
            for (_, _, finit) in &mut fields {
                if let Some(expr) = finit {
                    let empty_locals = HashSet::new();
                    qualify_as2_members_in_expr(&static_names, &empty_locals, expr);
                }
            }
        }
        Ok(SwfStmt::ClassDecl {
            name: short_name,
            full_name,
            super_name,
            interfaces,
            is_interface,
            ctor,
            methods,
            fields,
        })
    }

    pub(super) fn parse_fn_params_with_defaults(&mut self) -> Result<ParsedFnParams, String> {
        self.expect(&SwfToken::LParen)?;
        let mut params = Vec::new();
        let mut param_types = Vec::new();
        let mut opt_defaults = Vec::new();
        let mut rest_param = None;
        if !self.eat(&SwfToken::RParen) {
            loop {
                if self.is_avm2 && self.eat(&SwfToken::DotDot) {
                    self.expect(&SwfToken::Dot)?;
                    let rname = self.expect_ident()?;
                    self.skip_type_annotation()?;
                    rest_param = Some(rname);
                    self.expect(&SwfToken::RParen)?;
                    break;
                }
                let param_tok_pos = self.pos;
                let (line, col) = self.span_at(param_tok_pos);
                let pname = self.expect_ident()?;
                let ptype = self.parse_optional_type_name()?;
                if self.eat(&SwfToken::Assign) {
                    let def_expr = self.parse_expr()?;
                    if self.is_avm2 {
                        opt_defaults.push(parse_abc_opt_default_or_const_ref(
                            &def_expr, &pname, line, col,
                        )?);
                    }
                } else if self.is_avm2 && !opt_defaults.is_empty() {
                    return Err(format!(
                        "line {line}:{col}: ActionScript 3 required parameter '{pname}' cannot follow an optional parameter"
                    ));
                }
                params.push(pname);
                param_types.push(ptype);
                if self.eat(&SwfToken::Comma) {
                    continue;
                }
                self.expect(&SwfToken::RParen)?;
                break;
            }
        }
        Ok((params, param_types, opt_defaults, rest_param))
    }

    pub(super) fn parse_simple_assign_or_expr_stmt(&mut self) -> Result<SwfStmt, String> {
        if self.eat(&SwfToken::PlusPlus) {
            let expr = self.parse_postfix()?;
            let target = expr_to_lvalue(expr)?;
            return Ok(SwfStmt::IncDec {
                target,
                increment: true,
            });
        }
        if self.eat(&SwfToken::MinusMinus) {
            let expr = self.parse_postfix()?;
            let target = expr_to_lvalue(expr)?;
            return Ok(SwfStmt::IncDec {
                target,
                increment: false,
            });
        }
        let mut lhs = self.parse_expression(false)?;
        if let Some(op) = match self.peek() {
            Some(SwfToken::Assign) => Some(SwfAssignOp::Assign),
            Some(SwfToken::CompoundAssign(op)) => Some(*op),
            _ => None,
        } {
            self.pos += 1;
            let target = expr_to_lvalue(lhs)?;
            let value = self.parse_expr()?;
            return Ok(SwfStmt::Assign { target, op, value });
        }
        if let SwfExpr::Unary {
            op: SwfUnaryOp::Postfix { increment },
            expr,
        } = &mut lhs
        {
            let target = expr_to_lvalue(std::mem::replace(expr.as_mut(), SwfExpr::Null))?;
            return Ok(SwfStmt::IncDec {
                target,
                increment: *increment,
            });
        }
        // AVM1 lookups can invoke getters. A standalone reference is an
        // evaluated expression followed by Pop, even if its value is unused.
        let reference_statement = !self.is_avm2
            && matches!(
                lhs,
                SwfExpr::Ident(_) | SwfExpr::Member(..) | SwfExpr::Index(..)
            )
            && matches!(self.peek(), None | Some(SwfToken::Semi | SwfToken::RBrace));
        if reference_statement
            || matches!(
                lhs,
                SwfExpr::Call { .. } | SwfExpr::New { .. } | SwfExpr::Delete(_)
            )
        {
            Ok(SwfStmt::Expr(lhs))
        } else {
            Err(
                "standalone expression is not a function call or assignment in bounded SWF compiler"
                    .to_owned(),
            )
        }
    }

    fn check_chain_step(chain_len: &mut usize) -> Result<(), String> {
        if *chain_len >= MAX_SWF_CHAIN_LEN {
            return Err(format!(
                "script exceeds maximum operator chain length ({MAX_SWF_CHAIN_LEN}) in bounded SWF compiler"
            ));
        }
        *chain_len += 1;
        Ok(())
    }

    pub(super) fn parse_expr(&mut self) -> Result<SwfExpr, String> {
        self.parse_expression(!self.is_avm2)
    }

    fn parse_expression(&mut self, allow_assignment: bool) -> Result<SwfExpr, String> {
        let is_outer_expr = self.expr_nesting == 0;
        self.expr_nesting += 1;
        let res = self.with_recursion_guard(|parser| {
            let lhs = parser.parse_ternary()?;
            if !allow_assignment {
                return Ok(lhs);
            }
            let op = match parser.peek() {
                Some(SwfToken::Assign) => SwfAssignOp::Assign,
                Some(SwfToken::CompoundAssign(op)) => *op,
                _ => return Ok(lhs),
            };
            if !matches!(
                lhs,
                SwfExpr::Ident(_) | SwfExpr::Member(..) | SwfExpr::Index(..)
            ) {
                return Err("invalid assignment target in AVM1 expression".to_owned());
            }
            parser.pos += 1;
            Ok(SwfExpr::Binary {
                op: SwfBinaryOp::Assign(op),
                lhs: Box::new(lhs),
                rhs: Box::new(parser.parse_expr()?),
            })
        });
        self.expr_nesting -= 1;
        let expr = res?;
        if is_outer_expr && swf_expr_exceeds_depth(&expr, MAX_SWF_AST_DEPTH) {
            return Err(format!(
                "script exceeds maximum expression AST depth ({MAX_SWF_AST_DEPTH}) in bounded SWF compiler"
            ));
        }
        Ok(expr)
    }

    pub(super) fn parse_ternary(&mut self) -> Result<SwfExpr, String> {
        let cond = self.parse_logical_or()?;
        if self.eat(&SwfToken::Question) {
            let saved_in = self.allow_in;
            self.allow_in = true;
            let then_expr = self.parse_expr();
            self.allow_in = saved_in;
            let then_expr = then_expr?;
            self.expect(&SwfToken::Colon)?;
            let else_expr = self.parse_expr()?;
            return Ok(SwfExpr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            });
        }
        Ok(cond)
    }

    pub(super) fn parse_logical_or(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_logical_and()?;
        let mut chain_len = 0usize;
        while let Some(op) = match self.peek() {
            Some(SwfToken::Or) => Some(SwfBinaryOp::Or),
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "or" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Or))
            }
            _ => None,
        } {
            self.pos += 1;
            Self::check_chain_step(&mut chain_len)?;
            let rhs = self.parse_logical_and()?;
            lhs = SwfExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_logical_and(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_bit_or()?;
        let mut chain_len = 0usize;
        while let Some(op) = match self.peek() {
            Some(SwfToken::And) => Some(SwfBinaryOp::And),
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "and" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::And))
            }
            _ => None,
        } {
            self.pos += 1;
            Self::check_chain_step(&mut chain_len)?;
            let rhs = self.parse_bit_or()?;
            lhs = SwfExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_bit_or(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_bit_xor()?;
        let mut chain_len = 0usize;
        while self.eat(&SwfToken::BitOr) {
            Self::check_chain_step(&mut chain_len)?;
            let rhs = self.parse_bit_xor()?;
            lhs = SwfExpr::Binary {
                op: SwfBinaryOp::BitOr,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_bit_xor(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_bit_and()?;
        let mut chain_len = 0usize;
        while self.eat(&SwfToken::BitXor) {
            Self::check_chain_step(&mut chain_len)?;
            let rhs = self.parse_bit_and()?;
            lhs = SwfExpr::Binary {
                op: SwfBinaryOp::BitXor,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_bit_and(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_equality()?;
        let mut chain_len = 0usize;
        while self.eat(&SwfToken::BitAnd) {
            Self::check_chain_step(&mut chain_len)?;
            let rhs = self.parse_equality()?;
            lhs = SwfExpr::Binary {
                op: SwfBinaryOp::BitAnd,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_equality(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_relational()?;
        let mut chain_len = 0usize;
        while let Some(op) = match self.peek() {
            Some(SwfToken::Eq) => Some(SwfBinaryOp::Eq),
            Some(SwfToken::Ne) => Some(SwfBinaryOp::Ne),
            Some(SwfToken::StrictEq) => Some(SwfBinaryOp::StrictEq),
            Some(SwfToken::StrictNe) => Some(SwfBinaryOp::StrictNe),
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "eq" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Eq))
            }
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "ne" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Ne))
            }
            _ => None,
        } {
            Self::check_chain_step(&mut chain_len)?;
            self.pos += 1;
            let rhs = self.parse_relational()?;
            lhs = SwfExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_relational(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_shift()?;
        let mut chain_len = 0usize;
        while let Some(op) = match self.peek() {
            Some(SwfToken::Lt) => Some(SwfBinaryOp::Lt),
            Some(SwfToken::Le) => Some(SwfBinaryOp::Le),
            Some(SwfToken::Gt) => Some(SwfBinaryOp::Gt),
            Some(SwfToken::Ge) => Some(SwfBinaryOp::Ge),
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "lt" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Lt))
            }
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "le" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Le))
            }
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "gt" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Gt))
            }
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "ge" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Ge))
            }
            Some(SwfToken::Ident(kw)) if kw == "instanceof" => Some(SwfBinaryOp::InstanceOf),
            Some(SwfToken::Ident(kw)) if self.is_avm2 && kw == "is" => Some(SwfBinaryOp::Is),
            Some(SwfToken::Ident(kw)) if self.is_avm2 && kw == "as" => Some(SwfBinaryOp::As),
            Some(SwfToken::Ident(kw)) if self.allow_in && kw == "in" => Some(SwfBinaryOp::In),
            _ => None,
        } {
            Self::check_chain_step(&mut chain_len)?;
            self.pos += 1;
            let rhs =
                if matches!(op, SwfBinaryOp::Is | SwfBinaryOp::As) && self.eat(&SwfToken::Star) {
                    SwfExpr::Ident("*".to_owned())
                } else {
                    self.parse_shift()?
                };
            lhs = SwfExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_shift(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_additive()?;
        let mut chain_len = 0usize;
        while let Some(op) = match self.peek() {
            Some(SwfToken::Shl) => Some(SwfBinaryOp::Shl),
            Some(SwfToken::Shr) => Some(SwfBinaryOp::Shr),
            Some(SwfToken::UShr) => Some(SwfBinaryOp::UShr),
            _ => None,
        } {
            Self::check_chain_step(&mut chain_len)?;
            self.pos += 1;
            let rhs = self.parse_additive()?;
            lhs = SwfExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_additive(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_multiplicative()?;
        let mut chain_len = 0usize;
        while let Some(op) = match self.peek() {
            Some(SwfToken::Plus) => Some(SwfBinaryOp::Add),
            Some(SwfToken::Minus) => Some(SwfBinaryOp::Sub),
            Some(SwfToken::Ident(word)) if !self.is_avm2 && word == "add" => {
                Some(SwfBinaryOp::Legacy(As2BinaryOp::Add))
            }
            _ => None,
        } {
            Self::check_chain_step(&mut chain_len)?;
            self.pos += 1;
            let rhs = self.parse_multiplicative()?;
            lhs = SwfExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_multiplicative(&mut self) -> Result<SwfExpr, String> {
        let mut lhs = self.parse_unary()?;
        let mut chain_len = 0usize;
        while let Some(op) = match self.peek() {
            Some(SwfToken::Star) => Some(SwfBinaryOp::Mul),
            Some(SwfToken::Slash) => Some(SwfBinaryOp::Div),
            Some(SwfToken::Percent) => Some(SwfBinaryOp::Mod),
            _ => None,
        } {
            Self::check_chain_step(&mut chain_len)?;
            self.pos += 1;
            let rhs = self.parse_unary()?;
            lhs = SwfExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_unary(&mut self) -> Result<SwfExpr, String> {
        if !self.is_avm2 && self.eat(&SwfToken::Ident("void".into())) {
            return Ok(SwfExpr::Unary {
                op: SwfUnaryOp::Void,
                expr: Box::new(self.with_recursion_guard(Self::parse_unary)?),
            });
        }
        if self.eat(&SwfToken::Not) || (!self.is_avm2 && self.eat(&SwfToken::Ident("not".into()))) {
            let expr = self.with_recursion_guard(Self::parse_unary)?;
            return Ok(SwfExpr::Unary {
                op: SwfUnaryOp::Not,
                expr: Box::new(expr),
            });
        }
        if self.eat(&SwfToken::Tilde) {
            let expr = self.with_recursion_guard(Self::parse_unary)?;
            return Ok(match expr {
                SwfExpr::Int(v) => SwfExpr::Int(!v),
                other => SwfExpr::Unary {
                    op: SwfUnaryOp::BitNot,
                    expr: Box::new(other),
                },
            });
        }
        if self.peek() == Some(&SwfToken::Ident("typeof".to_owned())) {
            self.pos += 1;
            let expr = self.with_recursion_guard(Self::parse_unary)?;
            return Ok(SwfExpr::Unary {
                op: SwfUnaryOp::Typeof,
                expr: Box::new(expr),
            });
        }
        if self.peek() == Some(&SwfToken::Ident("delete".to_owned())) {
            self.pos += 1;
            let expr = self.with_recursion_guard(Self::parse_unary)?;
            let target = expr_to_lvalue(expr)?;
            return Ok(SwfExpr::Delete(Box::new(target)));
        }
        if self.eat(&SwfToken::Minus) {
            let expr = self.with_recursion_guard(Self::parse_unary)?;
            return Ok(match expr {
                SwfExpr::Int(v) if v != i32::MIN => SwfExpr::Int(-v),
                SwfExpr::Float(2_147_483_648.0) => SwfExpr::Int(i32::MIN),
                SwfExpr::Float(v) => SwfExpr::Float(-v),
                other => SwfExpr::Unary {
                    op: SwfUnaryOp::Neg,
                    expr: Box::new(other),
                },
            });
        }
        if self.eat(&SwfToken::Plus) {
            let expr = self.with_recursion_guard(Self::parse_unary)?;
            return Ok(match expr {
                SwfExpr::Int(v) => SwfExpr::Int(v),
                SwfExpr::Float(v) => SwfExpr::Float(v),
                other => SwfExpr::Unary {
                    op: SwfUnaryOp::Pos,
                    expr: Box::new(other),
                },
            });
        }
        let operand = self.parse_postfix()?;
        if matches!(self.peek(), Some(SwfToken::PlusPlus | SwfToken::MinusMinus))
            && self.span_at(self.pos.saturating_sub(1)).0 == self.span_at(self.pos).0
        {
            if !matches!(
                operand,
                SwfExpr::Ident(_)
                    | SwfExpr::Member(..)
                    | SwfExpr::Index(..)
                    | SwfExpr::XmlAttr { .. }
            ) {
                return Err("invalid postfix increment or decrement target".into());
            }
            let increment = self.next() == Some(SwfToken::PlusPlus);
            return Ok(SwfExpr::Unary {
                op: SwfUnaryOp::Postfix { increment },
                expr: Box::new(operand),
            });
        }
        Ok(operand)
    }

    fn qualified_xml_selector_ahead(&self) -> bool {
        self.is_avm2
            && matches!(self.peek(), Some(SwfToken::Ident(_) | SwfToken::Star))
            && self.tokens.get(self.pos + 1) == Some(&SwfToken::Colon)
            && self.tokens.get(self.pos + 2) == Some(&SwfToken::Colon)
    }

    /// E4X runtime qualification uses a QName as the index. Reuse computed
    /// selectors so reads, updates and delete evaluate the receiver and key
    /// once in source order.
    fn parse_qualified_xml_key(&mut self) -> Result<SwfExpr, String> {
        let ns = if self.eat(&SwfToken::Star) {
            SwfExpr::Null // any namespace
        } else {
            SwfExpr::Ident(self.expect_ident()?)
        };
        self.expect(&SwfToken::Colon)?;
        self.expect(&SwfToken::Colon)?;
        let local = match self.parse_xml_local_name()? {
            SwfXmlSelector::Named(name) => SwfExpr::Str(name),
            SwfXmlSelector::Computed(expr) => *expr,
        };
        // Qualify the built-in in the empty package, even when user code
        // declares a local or imports a class also named QName.
        Ok(SwfExpr::New {
            callee: Box::new(SwfExpr::Member(
                Box::new(SwfExpr::Ident(String::new())),
                "QName".into(),
            )),
            args: vec![ns, local],
        })
    }

    fn parse_xml_selector(&mut self) -> Result<SwfXmlSelector, String> {
        if self.qualified_xml_selector_ahead() {
            Ok(SwfXmlSelector::Computed(Box::new(
                self.parse_qualified_xml_key()?,
            )))
        } else {
            self.parse_xml_local_name()
        }
    }

    fn parse_xml_local_name(&mut self) -> Result<SwfXmlSelector, String> {
        if self.eat(&SwfToken::LBracket) {
            let saved_in = self.allow_in;
            self.allow_in = true;
            let idx_res = self.parse_expr();
            self.allow_in = saved_in;
            let idx = idx_res?;
            self.expect(&SwfToken::RBracket)?;
            Ok(SwfXmlSelector::Computed(Box::new(idx)))
        } else if self.eat(&SwfToken::Star) {
            Ok(SwfXmlSelector::Named("*".to_owned()))
        } else {
            Ok(SwfXmlSelector::Named(self.expect_ident()?))
        }
    }

    pub(super) fn parse_postfix(&mut self) -> Result<SwfExpr, String> {
        let mut is_new = self.peek() == Some(&SwfToken::Ident("new".to_owned()));
        if is_new {
            self.pos += 1;
        }
        let mut expr = self.parse_primary()?;
        let mut chain_len = 0usize;
        loop {
            if self.eat(&SwfToken::Dot) {
                Self::check_chain_step(&mut chain_len)?;
                if self.eat(&SwfToken::At) {
                    if !self.is_avm2 {
                        return Err(
                            "ActionScript 3 E4X '@' attribute access is not supported in AVM1"
                                .to_owned(),
                        );
                    }
                    let attr = self.parse_xml_selector()?;
                    expr = SwfExpr::XmlAttr {
                        object: Box::new(expr),
                        attr,
                    };
                } else if self.is_avm2 && self.eat(&SwfToken::Lt) {
                    let type_args = self.parse_avm2_type_arg_list()?;
                    expr = SwfExpr::ApplyType {
                        base: Box::new(expr),
                        type_args,
                    };
                } else if self.qualified_xml_selector_ahead() {
                    let key = self.parse_qualified_xml_key()?;
                    expr = SwfExpr::Index(Box::new(expr), Box::new(key));
                } else if self.is_avm2 && self.eat(&SwfToken::Star) {
                    expr = SwfExpr::Member(Box::new(expr), "*".to_owned());
                } else if self.is_avm2
                    && let Some(&SwfToken::Int(iv)) = self.peek()
                    && iv >= 0
                {
                    self.pos += 1;
                    expr = SwfExpr::Index(Box::new(expr), Box::new(SwfExpr::Int(iv)));
                } else {
                    let prop = self.expect_ident()?;
                    expr = SwfExpr::Member(Box::new(expr), prop);
                }
            } else if self.eat(&SwfToken::DotDot) {
                Self::check_chain_step(&mut chain_len)?;
                if !self.is_avm2 {
                    return Err(
                        "ActionScript 3 E4X '..' descendant operator is not supported in AVM1"
                            .to_owned(),
                    );
                }
                let is_attr = self.eat(&SwfToken::At);
                let target = self.parse_xml_selector()?;
                expr = SwfExpr::XmlDescendants {
                    object: Box::new(expr),
                    target,
                    is_attr,
                };
            } else if self.eat(&SwfToken::LBracket) {
                Self::check_chain_step(&mut chain_len)?;
                let idx = self.parse_expr()?;
                self.expect(&SwfToken::RBracket)?;
                expr = SwfExpr::Index(Box::new(expr), Box::new(idx));
            } else if self.eat(&SwfToken::LParen) {
                Self::check_chain_step(&mut chain_len)?;
                let mut args = Vec::new();
                if !self.eat(&SwfToken::RParen) {
                    loop {
                        args.push(self.parse_expr()?);
                        if self.eat(&SwfToken::Comma) {
                            continue;
                        }
                        self.expect(&SwfToken::RParen)?;
                        break;
                    }
                }
                if is_new {
                    expr = SwfExpr::New {
                        callee: Box::new(expr),
                        args,
                    };
                    is_new = false;
                    continue;
                }
                expr = SwfExpr::Call {
                    callee: Box::new(expr),
                    args,
                };
            } else {
                break;
            }
        }
        if is_new {
            return Ok(SwfExpr::New {
                callee: Box::new(expr),
                args: Vec::new(),
            });
        }
        Ok(expr)
    }

    fn parse_avm2_type_arg_list(&mut self) -> Result<Vec<SwfExpr>, String> {
        let mut type_args = Vec::new();
        loop {
            type_args.push(self.parse_avm2_type_arg_expr()?);
            if self.eat(&SwfToken::Comma) {
                continue;
            }
            if self.eat(&SwfToken::Gt) {
                break;
            }
            if let Some(tok) = self.tokens.get_mut(self.pos) {
                if *tok == SwfToken::Shr {
                    *tok = SwfToken::Gt;
                    break;
                } else if *tok == SwfToken::UShr {
                    *tok = SwfToken::Shr;
                    break;
                }
            }
            self.expect(&SwfToken::Gt)?;
            break;
        }
        Ok(type_args)
    }

    fn parse_avm2_type_arg_expr(&mut self) -> Result<SwfExpr, String> {
        if self.eat(&SwfToken::Star) {
            return Ok(SwfExpr::Null);
        }
        let mut ty = SwfExpr::Ident(self.expect_ident()?);
        while self.eat(&SwfToken::Dot) {
            if self.eat(&SwfToken::Lt) {
                let inner_args = self.parse_avm2_type_arg_list()?;
                ty = SwfExpr::ApplyType {
                    base: Box::new(ty),
                    type_args: inner_args,
                };
                break;
            }
            let prop = self.expect_ident()?;
            ty = SwfExpr::Member(Box::new(ty), prop);
        }
        Ok(ty)
    }

    pub(super) fn parse_arrow_body(&mut self) -> Result<Vec<SwfStmt>, String> {
        let prev_in_fn_expr = self.in_function_expression;
        self.function_depth += 1;
        self.in_function_expression = true;
        let body_res: Result<Vec<SwfStmt>, String> = if self.eat(&SwfToken::LBrace) {
            let stmts = self.parse_stmt_list(true)?;
            self.expect(&SwfToken::RBrace)?;
            Ok(stmts)
        } else {
            let expr = self.parse_expr()?;
            Ok(vec![SwfStmt::Return(Some(expr))])
        };
        self.in_function_expression = prev_in_fn_expr;
        self.function_depth -= 1;
        let body = body_res?;
        if find_event_handler_in_stmts(&body).is_some() {
            return Err(
                "AVM1 object event handler syntax is not allowed inside a function expression"
                    .to_owned(),
            );
        }
        Ok(body)
    }

    pub(super) fn try_parse_arrow_after_lparen(&mut self) -> Result<Option<SwfExpr>, String> {
        let saved_pos = self.pos;
        let mut params = Vec::new();
        let mut param_types = Vec::new();
        if !self.eat(&SwfToken::RParen) {
            loop {
                let Some(SwfToken::Ident(pname)) = self.next() else {
                    self.pos = saved_pos;
                    return Ok(None);
                };
                let Ok(ptype) = self.parse_optional_type_name() else {
                    self.pos = saved_pos;
                    return Ok(None);
                };
                if self.eat(&SwfToken::Assign) && self.parse_expr().is_err() {
                    self.pos = saved_pos;
                    return Ok(None);
                }
                params.push(pname);
                param_types.push(ptype);
                if self.eat(&SwfToken::Comma) {
                    continue;
                }
                if !self.eat(&SwfToken::RParen) {
                    self.pos = saved_pos;
                    return Ok(None);
                }
                break;
            }
        }
        let return_type = if self.peek() == Some(&SwfToken::Colon) {
            let Ok(rt) = self.parse_optional_type_name() else {
                self.pos = saved_pos;
                return Ok(None);
            };
            rt
        } else {
            None
        };
        if !self.eat(&SwfToken::FatArrow) {
            self.pos = saved_pos;
            return Ok(None);
        }
        let body = self.parse_arrow_body()?;
        Ok(Some(SwfExpr::Function {
            name: None,
            params,
            param_types,
            return_type,
            opt_defaults: Vec::new(),
            rest_param: None,
            body,
        }))
    }

    pub(super) fn parse_primary(&mut self) -> Result<SwfExpr, String> {
        match self.next() {
            Some(SwfToken::Int(v)) => Ok(SwfExpr::Int(v)),
            Some(SwfToken::Float(v)) => Ok(SwfExpr::Float(v)),
            Some(SwfToken::Str(s)) => Ok(SwfExpr::Str(s)),
            Some(SwfToken::RegExp(pattern, flags)) => {
                if !self.is_avm2 {
                    return Err("RegExp literals require ActionScript 3".to_owned());
                }
                Ok(SwfExpr::New {
                    callee: Box::new(SwfExpr::Ident("RegExp".into())),
                    args: vec![SwfExpr::Str(pattern), SwfExpr::Str(flags)],
                })
            }
            Some(SwfToken::XmlLiteral { is_list, pieces }) => {
                if !self.is_avm2 {
                    return Err(
                        "ActionScript 3 E4X XML literals are not supported in AVM1".to_owned()
                    );
                }
                let mut compiled = Vec::with_capacity(pieces.len());
                for piece in pieces {
                    match piece {
                        SwfXmlRawPiece::Raw(s) => compiled.push(SwfXmlCompiledPiece::Raw(s)),
                        SwfXmlRawPiece::ElemExpr(src) => {
                            let e = parse_swf_expr_strict_with_depth(&src, true, self.depth + 1)?;
                            compiled.push(SwfXmlCompiledPiece::ElemExpr(Box::new(e)));
                        }
                        SwfXmlRawPiece::AttrExpr(src) => {
                            let e = parse_swf_expr_strict_with_depth(&src, true, self.depth + 1)?;
                            compiled.push(SwfXmlCompiledPiece::AttrExpr(Box::new(e)));
                        }
                    }
                }
                Ok(SwfExpr::XmlLit {
                    is_list,
                    pieces: compiled,
                })
            }
            Some(SwfToken::Ident(s)) => match s.as_str() {
                "true" => Ok(SwfExpr::Bool(true)),
                "false" => Ok(SwfExpr::Bool(false)),
                "null" => Ok(SwfExpr::Null),
                "undefined" => Ok(SwfExpr::Undefined),
                "function" => {
                    let fn_name = if matches!(self.peek(), Some(SwfToken::Ident(_))) {
                        Some(self.expect_ident()?)
                    } else {
                        None
                    };
                    let (params, param_types, opt_defaults, rest_param) =
                        self.parse_fn_params_with_defaults()?;
                    let return_type = self.parse_optional_type_name()?;
                    self.expect(&SwfToken::LBrace)?;
                    let prev_in_fn_expr = self.in_function_expression;
                    self.function_depth += 1;
                    self.in_function_expression = true;
                    let body_res = self.parse_stmt_list(true);
                    self.in_function_expression = prev_in_fn_expr;
                    self.function_depth -= 1;
                    let body = body_res?;
                    self.expect(&SwfToken::RBrace)?;
                    if find_event_handler_in_stmts(&body).is_some() {
                        return Err(
                            "AVM1 object event handler syntax is not allowed inside a function expression"
                                .to_owned(),
                        );
                    }
                    Ok(SwfExpr::Function {
                        name: fn_name,
                        params,
                        param_types,
                        return_type,
                        opt_defaults,
                        rest_param,
                        body,
                    })
                }
                _ => {
                    if self.eat(&SwfToken::FatArrow) {
                        let body = self.parse_arrow_body()?;
                        Ok(SwfExpr::Function {
                            name: None,
                            params: vec![s],
                            param_types: vec![None],
                            return_type: None,
                            opt_defaults: Vec::new(),
                            rest_param: None,
                            body,
                        })
                    } else {
                        Ok(SwfExpr::Ident(s))
                    }
                }
            },
            Some(SwfToken::LParen) => {
                let saved_in = self.allow_in;
                self.allow_in = true;
                let res = (|| {
                    if let Some(arrow) = self.try_parse_arrow_after_lparen()? {
                        return Ok(arrow);
                    }
                    let mut e = self.parse_expr()?;
                    let mut chain = 0;
                    while !self.is_avm2 && self.eat(&SwfToken::Comma) {
                        Self::check_chain_step(&mut chain)?;
                        e = SwfExpr::Binary {
                            op: SwfBinaryOp::Legacy(As2BinaryOp::Comma),
                            lhs: Box::new(e),
                            rhs: Box::new(self.parse_expr()?),
                        };
                    }
                    self.expect(&SwfToken::RParen)?;
                    if swf_expr_exceeds_depth(&e, MAX_SWF_AST_DEPTH) {
                        return Err(format!(
                            "script exceeds maximum expression AST depth ({MAX_SWF_AST_DEPTH}) in bounded SWF compiler"
                        ));
                    }
                    Ok(e)
                })();
                self.allow_in = saved_in;
                res
            }
            Some(SwfToken::LBrace) => {
                let mut props = Vec::new();
                if !self.eat(&SwfToken::RBrace) {
                    loop {
                        let key = match self.next() {
                            Some(SwfToken::Ident(k)) | Some(SwfToken::Str(k)) => k,
                            Some(SwfToken::Int(k)) => k.to_string(),
                            other => {
                                return Err(format!(
                                    "expected object property key, found {other:?} in bounded SWF compiler"
                                ));
                            }
                        };
                        self.expect(&SwfToken::Colon)?;
                        let val = self.parse_expr()?;
                        props.push((key, val));
                        if self.eat(&SwfToken::Comma) {
                            if self.eat(&SwfToken::RBrace) {
                                break;
                            }
                            continue;
                        }
                        self.expect(&SwfToken::RBrace)?;
                        break;
                    }
                }
                Ok(SwfExpr::ObjectLit(props))
            }
            Some(SwfToken::LBracket) => {
                let saved_in = self.allow_in;
                self.allow_in = true;
                let res = (|| {
                    let mut elems = Vec::new();
                    if !self.eat(&SwfToken::RBracket) {
                        loop {
                            elems.push(self.parse_expr()?);
                            if self.eat(&SwfToken::Comma) {
                                if self.eat(&SwfToken::RBracket) {
                                    break;
                                }
                                continue;
                            }
                            self.expect(&SwfToken::RBracket)?;
                            break;
                        }
                    }
                    Ok(SwfExpr::ArrayLit(elems))
                })();
                self.allow_in = saved_in;
                res
            }
            other => Err(format!(
                "unexpected token {other:?} in expression in bounded SWF compiler"
            )),
        }
    }
}

pub(super) fn expr_to_lvalue(mut expr: SwfExpr) -> Result<SwfLValue, String> {
    match &mut expr {
        SwfExpr::Ident(name) => Ok(SwfLValue::Ident(std::mem::take(name))),
        SwfExpr::Member(obj, prop) => {
            let inner = std::mem::replace(obj.as_mut(), SwfExpr::Null);
            Ok(SwfLValue::Member(Box::new(inner), std::mem::take(prop)))
        }
        SwfExpr::Index(obj, idx) => {
            let inner_obj = std::mem::replace(obj.as_mut(), SwfExpr::Null);
            let inner_idx = std::mem::replace(idx.as_mut(), SwfExpr::Null);
            Ok(SwfLValue::Index(Box::new(inner_obj), Box::new(inner_idx)))
        }
        SwfExpr::XmlAttr { object, attr } => {
            let inner_obj = std::mem::replace(object.as_mut(), SwfExpr::Null);
            let inner_attr = std::mem::replace(attr, SwfXmlSelector::Named(String::new()));
            Ok(SwfLValue::XmlAttr {
                object: Box::new(inner_obj),
                attr: inner_attr,
            })
        }
        _ => Err("invalid assignment target in bounded SWF compiler".to_owned()),
    }
}

pub(super) fn parse_swf_expr_strict_with_depth(
    source: &str,
    is_avm2: bool,
    depth: usize,
) -> Result<SwfExpr, String> {
    if depth >= MAX_SWF_PARSE_DEPTH {
        return Err(format!(
            "script exceeds maximum nesting depth ({MAX_SWF_PARSE_DEPTH}) in bounded SWF compiler"
        ));
    }
    let tokens = tokenize_swf_script(source)?;
    let mut parser = SwfParser::with_depth(tokens, is_avm2, depth);
    let expr = parser.parse_expr()?;
    if parser.pos < parser.tokens.len() {
        return Err(format!(
            "unexpected trailing token {:?} inside expression in bounded SWF compiler",
            parser.peek()
        ));
    }
    Ok(expr)
}

pub(super) fn parse_swf_statements_strict(
    source: &str,
    is_avm2: bool,
) -> Result<Vec<SwfStmt>, String> {
    let (tokens, spans) = tokenize_swf_script_with_spans(source)?;
    let mut parser = SwfParser::with_spans(tokens, spans, is_avm2);
    let mut stmts = parser.parse_stmt_list(false).map_err(|error| {
        if error.starts_with("line ") {
            return error;
        }
        let (line, col) = parser.span_at(parser.pos.min(parser.tokens.len().saturating_sub(1)));
        format!("line {line}:{col}: {error}")
    })?;
    if !parser.as2_imports.is_empty() {
        qualify_as2_members_in_fn(&parser.as2_imports, &[], &mut stmts);
    }
    if parser.pos < parser.tokens.len() {
        return Err(format!(
            "unexpected trailing token {:?} in bounded SWF compiler",
            parser.peek()
        ));
    }
    Ok(stmts)
}

pub(super) fn as2_property_name(name: &str) -> &str {
    name.strip_prefix("get ")
        .or_else(|| name.strip_prefix("set "))
        .unwrap_or(name)
}

pub(super) fn qualify_as2_members_in_fn(
    bindings: &HashMap<String, String>,
    params: &[String],
    body: &mut [SwfStmt],
) {
    let mut vars = Vec::new();
    let mut funcs = Vec::new();
    collect_direct_decls_in_stmts(body, &mut vars, &mut funcs);
    let locals: HashSet<String> = params.iter().cloned().chain(vars).chain(funcs).collect();
    qualify_as2_members_in_stmts(bindings, &locals, body);
}

fn qualify_as2_members_in_lvalue(
    bindings: &HashMap<String, String>,
    locals: &HashSet<String>,
    target: &mut SwfLValue,
) {
    match target {
        SwfLValue::Ident(id) => {
            if let Some(receiver) = bindings.get(id)
                && !locals.contains(id)
            {
                let prop = id.clone();
                *target = SwfLValue::Member(Box::new(SwfExpr::Ident(receiver.clone())), prop);
            }
        }
        SwfLValue::Member(obj, _) => {
            qualify_as2_members_in_expr(bindings, locals, obj);
        }
        SwfLValue::Index(obj, idx) => {
            qualify_as2_members_in_expr(bindings, locals, obj);
            qualify_as2_members_in_expr(bindings, locals, idx);
        }
        SwfLValue::XmlAttr { object, attr } => {
            qualify_as2_members_in_expr(bindings, locals, object);
            if let SwfXmlSelector::Computed(idx) = attr {
                qualify_as2_members_in_expr(bindings, locals, idx);
            }
        }
    }
}

pub(super) fn qualify_as2_members_in_expr(
    bindings: &HashMap<String, String>,
    locals: &HashSet<String>,
    expr: &mut SwfExpr,
) {
    match expr {
        SwfExpr::Ident(id) => {
            if let Some(receiver) = bindings.get(id)
                && !locals.contains(id)
            {
                let prop = id.clone();
                *expr = SwfExpr::Member(Box::new(SwfExpr::Ident(receiver.clone())), prop);
            }
        }
        SwfExpr::ArrayLit(elems) => {
            for e in elems {
                qualify_as2_members_in_expr(bindings, locals, e);
            }
        }
        SwfExpr::ObjectLit(props) => {
            for (_, v) in props {
                qualify_as2_members_in_expr(bindings, locals, v);
            }
        }
        SwfExpr::Function { params, body, .. } => {
            let mut inner_vars = Vec::new();
            let mut inner_funcs = Vec::new();
            collect_direct_decls_in_stmts(body, &mut inner_vars, &mut inner_funcs);
            let mut merged_locals = locals.clone();
            merged_locals.extend(params.iter().cloned());
            merged_locals.extend(inner_vars);
            merged_locals.extend(inner_funcs);
            qualify_as2_members_in_stmts(bindings, &merged_locals, body);
        }
        SwfExpr::Member(obj, _) => {
            qualify_as2_members_in_expr(bindings, locals, obj);
        }
        SwfExpr::Index(obj, idx)
        | SwfExpr::Binary {
            lhs: obj, rhs: idx, ..
        } => {
            qualify_as2_members_in_expr(bindings, locals, obj);
            qualify_as2_members_in_expr(bindings, locals, idx);
        }
        SwfExpr::Unary { expr: inner, .. } => {
            qualify_as2_members_in_expr(bindings, locals, inner);
        }
        SwfExpr::Call { callee, args } | SwfExpr::New { callee, args } => {
            qualify_as2_members_in_expr(bindings, locals, callee);
            for a in args {
                qualify_as2_members_in_expr(bindings, locals, a);
            }
        }
        SwfExpr::Delete(lv) => {
            qualify_as2_members_in_lvalue(bindings, locals, lv);
        }
        SwfExpr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            qualify_as2_members_in_expr(bindings, locals, cond);
            qualify_as2_members_in_expr(bindings, locals, then_expr);
            qualify_as2_members_in_expr(bindings, locals, else_expr);
        }
        _ => {}
    }
}

fn qualify_as2_members_in_stmts(
    bindings: &HashMap<String, String>,
    locals: &HashSet<String>,
    stmts: &mut [SwfStmt],
) {
    for stmt in stmts {
        match stmt {
            SwfStmt::VarDecl { init: Some(e), .. }
            | SwfStmt::Expr(e)
            | SwfStmt::Throw(e)
            | SwfStmt::Return(Some(e)) => {
                qualify_as2_members_in_expr(bindings, locals, e);
            }
            SwfStmt::Assign { target, value, .. } => {
                qualify_as2_members_in_lvalue(bindings, locals, target);
                qualify_as2_members_in_expr(bindings, locals, value);
            }
            SwfStmt::IncDec { target, .. } => {
                qualify_as2_members_in_lvalue(bindings, locals, target);
            }
            SwfStmt::Block(inner) | SwfStmt::EventHandler { body: inner, .. } => {
                qualify_as2_members_in_stmts(bindings, locals, inner);
            }
            SwfStmt::If {
                cond,
                then_branch,
                else_branch,
            } => {
                qualify_as2_members_in_expr(bindings, locals, cond);
                qualify_as2_members_in_stmts(bindings, locals, then_branch);
                if let Some(eb) = else_branch {
                    qualify_as2_members_in_stmts(bindings, locals, eb);
                }
            }
            SwfStmt::While { cond, body, .. } | SwfStmt::With { object: cond, body } => {
                qualify_as2_members_in_expr(bindings, locals, cond);
                qualify_as2_members_in_stmts(bindings, locals, body);
            }
            SwfStmt::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(i) = init {
                    qualify_as2_members_in_stmts(
                        bindings,
                        locals,
                        std::slice::from_mut(i.as_mut()),
                    );
                }
                if let Some(c) = cond {
                    qualify_as2_members_in_expr(bindings, locals, c);
                }
                if let Some(u) = update {
                    qualify_as2_members_in_stmts(
                        bindings,
                        locals,
                        std::slice::from_mut(u.as_mut()),
                    );
                }
                qualify_as2_members_in_stmts(bindings, locals, body);
            }
            SwfStmt::ForIn { object, body, .. } => {
                qualify_as2_members_in_expr(bindings, locals, object);
                qualify_as2_members_in_stmts(bindings, locals, body);
            }
            SwfStmt::Switch {
                discriminant,
                cases,
            } => {
                qualify_as2_members_in_expr(bindings, locals, discriminant);
                for (c_opt, cbody) in cases {
                    if let Some(ce) = c_opt {
                        qualify_as2_members_in_expr(bindings, locals, ce);
                    }
                    qualify_as2_members_in_stmts(bindings, locals, cbody);
                }
            }
            SwfStmt::Try {
                try_body,
                catches,
                finally_body,
            } => {
                qualify_as2_members_in_stmts(bindings, locals, try_body);
                for (cname, _, cbody) in catches {
                    let mut c_locals = locals.clone();
                    if !cname.is_empty() {
                        c_locals.insert(cname.clone());
                    }
                    qualify_as2_members_in_stmts(bindings, &c_locals, cbody);
                }
                if let Some(fbody) = finally_body {
                    qualify_as2_members_in_stmts(bindings, locals, fbody);
                }
            }
            SwfStmt::ClassDecl {
                super_name,
                interfaces,
                ctor,
                methods,
                fields,
                ..
            } => {
                for base in super_name.iter_mut().chain(interfaces) {
                    if let Some(pkg) = bindings.get(base) {
                        *base = format!("{pkg}.{base}");
                    }
                }
                if let Some((params, body)) = ctor {
                    qualify_as2_members_in_fn(bindings, params, body);
                }
                for (_, _, params, body) in methods {
                    qualify_as2_members_in_fn(bindings, params, body);
                }
                for (_, _, init) in fields {
                    if let Some(expr) = init {
                        qualify_as2_members_in_expr(bindings, locals, expr);
                    }
                }
            }
            SwfStmt::FunctionDecl { params, body, .. } => {
                qualify_as2_members_in_fn(bindings, params, body);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
pub(super) fn unquote_literal(arg: &str) -> Option<String> {
    let s = arg.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        let delimiter = s.chars().next()?;
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    match next {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        other => out.push(other),
                    }
                }
            } else if c == delimiter {
                return None;
            } else {
                out.push(c);
            }
        }
        Some(out)
    } else {
        None
    }
}
