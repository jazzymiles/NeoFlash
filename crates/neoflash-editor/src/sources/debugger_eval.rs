/// Conditional and data/property-change breakpoint metadata for a source line (1-based).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BreakpointSpec {
    pub line: usize,
    pub condition: Option<String>,
    pub hit_count: u32,
    pub hit_count_target: Option<u32>,
    pub enabled: bool,
    pub watch_property: Option<String>,
}

impl BreakpointSpec {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(line: usize) -> Self {
        Self {
            line: line.max(1),
            condition: None,
            hit_count: 0,
            hit_count_target: None,
            enabled: true,
            watch_property: None,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_condition(mut self, condition: impl Into<String>) -> Self {
        let condition = condition.into();
        self.condition = (!condition.trim().is_empty()).then(|| condition.trim().to_owned());
        self
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_hit_count_target(mut self, target: u32) -> Self {
        self.hit_count_target = (target > 0).then_some(target);
        self
    }

    #[allow(dead_code)]
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_watch_property(mut self, watch_property: impl Into<String>) -> Self {
        let watch_property = watch_property.into();
        self.watch_property =
            (!watch_property.trim().is_empty()).then(|| watch_property.trim().to_owned());
        self
    }
}

/// Watched debugger expression evaluated against the paused stack frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchExpression {
    pub expression: String,
    pub last_value: String,
    pub is_error: bool,
}

/// Hierarchical variable node in a paused debugger scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebuggerVariable {
    pub name: String,
    pub value: String,
    pub kind: String,
    pub children: Vec<DebuggerVariable>,
}

impl DebuggerVariable {
    pub fn scalar(
        name: impl Into<String>,
        value: impl Into<String>,
        kind: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            kind: kind.into(),
            children: Vec::new(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn object(
        name: impl Into<String>,
        class_name: impl Into<String>,
        children: Vec<DebuggerVariable>,
    ) -> Self {
        let class_str = class_name.into();
        Self {
            name: name.into(),
            value: format!("[object {class_str}]"),
            kind: class_str,
            children,
        }
    }
}

/// Named variable scope (`Local`, `Closure`, `Global`) in a paused stack frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebuggerScope {
    pub name: String,
    pub variables: Vec<DebuggerVariable>,
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct DebuggerAuthoringState {
    pub(super) breakpoints: std::collections::BTreeMap<String, Vec<BreakpointSpec>>,
    pub(super) last_watched_values: std::collections::BTreeMap<(String, usize, String), String>,
    pub(super) debugger_watches: Vec<WatchExpression>,
    pub(super) paused_scopes: Vec<DebuggerScope>,
    pub(super) folded_lines_by_tab:
        std::collections::BTreeMap<String, std::collections::BTreeSet<usize>>,
    pub(super) actions_debugger_open: bool,
    pub(super) watch_draft: String,
    pub(super) var_path_draft: String,
    pub(super) var_value_draft: String,
    pub(super) expanded_var_paths: std::collections::BTreeSet<String>,
}

pub(super) static DEBUGGER_AUTHORING_STATES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, DebuggerAuthoringState>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));

#[derive(Clone, Debug, PartialEq)]
pub(super) enum EvalValue {
    Number(f64),
    Bool(bool),
    Str(String),
    Null,
    Undefined,
}

impl EvalValue {
    pub(super) fn from_variable(var: &DebuggerVariable) -> Self {
        let trimmed = var.value.trim();
        match var.kind.as_str() {
            "Number" | "int" | "uint" => {
                if let Ok(n) = trimmed.parse::<f64>() {
                    return Self::Number(n);
                }
            }
            "Boolean" => {
                if trimmed == "true" {
                    return Self::Bool(true);
                }
                if trimmed == "false" {
                    return Self::Bool(false);
                }
            }
            "Null" => return Self::Null,
            "Undefined" => return Self::Undefined,
            _ => {}
        }
        if trimmed == "true" {
            Self::Bool(true)
        } else if trimmed == "false" {
            Self::Bool(false)
        } else if trimmed == "null" {
            Self::Null
        } else if trimmed == "undefined" {
            Self::Undefined
        } else if let Ok(n) = trimmed.parse::<f64>() {
            Self::Number(n)
        } else {
            let unquoted = if trimmed.starts_with('"')
                && let Ok(parsed) = serde_json::from_str::<String>(trimmed)
            {
                return Self::Str(parsed);
            } else {
                trimmed
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| {
                        trimmed
                            .strip_prefix('\'')
                            .and_then(|s| s.strip_suffix('\''))
                    })
                    .unwrap_or(trimmed)
            };
            Self::Str(unquoted.to_owned())
        }
    }

    pub(super) fn format_display(&self) -> String {
        match self {
            Self::Number(n) => {
                if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n}")
                }
            }
            Self::Bool(b) => b.to_string(),
            Self::Str(s) => s.clone(),
            Self::Null => "null".to_owned(),
            Self::Undefined => "undefined".to_owned(),
        }
    }

    pub(super) fn is_truthy(&self) -> bool {
        match self {
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Bool(b) => *b,
            Self::Str(s) => !s.is_empty(),
            Self::Null | Self::Undefined => false,
        }
    }

    pub(super) fn as_f64(&self) -> Result<f64, String> {
        match self {
            Self::Number(n) => Ok(*n),
            Self::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Self::Str(s) => s
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("TypeError: cannot convert '{s}' to Number")),
            Self::Null => Ok(0.0),
            Self::Undefined => Err("TypeError: undefined is not a number".to_owned()),
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn split_var_path(path: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    for ch in path.trim().chars() {
        match ch {
            '.' | '[' | ']' => {
                let seg = current.trim().trim_matches('"').trim_matches('\'');
                if !seg.is_empty() {
                    segments.push(seg.to_owned());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let tail = current.trim().trim_matches('"').trim_matches('\'');
    if !tail.is_empty() {
        segments.push(tail.to_owned());
    }
    segments
}

pub(super) fn find_variable_in_slice<'a>(
    vars: &'a [DebuggerVariable],
    segments: &[String],
) -> Option<&'a DebuggerVariable> {
    let (first, rest) = segments.split_first()?;
    let bracketed = format!("[{first}]");
    let found = vars
        .iter()
        .find(|v| v.name == *first || v.name == bracketed)
        .or_else(|| first.parse::<usize>().ok().and_then(|idx| vars.get(idx)))?;
    if rest.is_empty() {
        Some(found)
    } else {
        find_variable_in_slice(&found.children, rest)
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn find_variable_in_slice_mut<'a>(
    vars: &'a mut [DebuggerVariable],
    segments: &[String],
) -> Option<&'a mut DebuggerVariable> {
    let (first, rest) = segments.split_first()?;
    let bracketed = format!("[{first}]");
    let pos = vars
        .iter()
        .position(|v| v.name == *first || v.name == bracketed)
        .or_else(|| first.parse::<usize>().ok().filter(|&idx| idx < vars.len()))?;
    let found = &mut vars[pos];
    if rest.is_empty() {
        Some(found)
    } else {
        find_variable_in_slice_mut(&mut found.children, rest)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum ExprTok {
    Ident(String),
    Number(f64),
    Str(String),
    OrOr,
    AndAnd,
    StrictEq,
    StrictNe,
    EqEq,
    NotEq,
    Le,
    Ge,
    Lt,
    Gt,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
}

fn is_ident_start_char(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn is_ident_continue_char(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphanumeric()
}

fn tokenize_expr(input: &str) -> Result<Vec<ExprTok>, String> {
    let mut tokens = Vec::new();
    let mut it = input.chars().peekable();
    while let Some(&ch) = it.peek() {
        if ch.is_whitespace() {
            it.next();
            continue;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch;
            it.next();
            let mut val = String::new();
            let mut closed = false;
            while let Some(c) = it.next() {
                if c == '\\' {
                    match it.next() {
                        Some('n') => val.push('\n'),
                        Some('r') => val.push('\r'),
                        Some('t') => val.push('\t'),
                        Some('\\') => val.push('\\'),
                        Some('\'') => val.push('\''),
                        Some('"') => val.push('"'),
                        Some(other) => val.push(other),
                        None => return Err("Unterminated escape in string literal".to_owned()),
                    }
                } else if c == quote {
                    closed = true;
                    break;
                } else {
                    val.push(c);
                }
            }
            if !closed {
                return Err("Unterminated string literal".to_owned());
            }
            tokens.push(ExprTok::Str(val));
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.' && {
                let mut clone = it.clone();
                clone.next();
                clone.peek().is_some_and(char::is_ascii_digit)
            })
        {
            let mut raw = String::new();
            raw.push(it.next().unwrap());
            if raw == "0" && matches!(it.peek(), Some('x' | 'X')) {
                raw.push(it.next().unwrap());
                let mut hex_digits = String::new();
                while let Some(&d) = it.peek() {
                    if d.is_ascii_hexdigit() || d == '_' {
                        if d != '_' {
                            hex_digits.push(d);
                        }
                        it.next();
                    } else {
                        break;
                    }
                }
                let parsed = u64::from_str_radix(&hex_digits, 16)
                    .map_err(|_| format!("Invalid hex number literal '{raw}{hex_digits}'"))?;
                tokens.push(ExprTok::Number(parsed as f64));
                continue;
            }
            while let Some(&d) = it.peek() {
                if d.is_ascii_digit() || d == '.' || d == '_' {
                    if d != '_' {
                        raw.push(d);
                    }
                    it.next();
                } else if (d == 'e' || d == 'E') && !raw.contains(['e', 'E']) {
                    raw.push(it.next().unwrap());
                    if matches!(it.peek(), Some('+' | '-')) {
                        raw.push(it.next().unwrap());
                    }
                } else {
                    break;
                }
            }
            let num = raw
                .parse::<f64>()
                .map_err(|_| format!("Invalid number literal '{raw}'"))?;
            tokens.push(ExprTok::Number(num));
            continue;
        }
        if is_ident_start_char(ch) {
            let mut ident = String::new();
            while let Some(&c) = it.peek() {
                if is_ident_continue_char(c) {
                    ident.push(c);
                    it.next();
                } else {
                    break;
                }
            }
            tokens.push(ExprTok::Ident(ident));
            continue;
        }
        it.next();
        match ch {
            '|' => {
                if it.next_if_eq(&'|').is_some() {
                    tokens.push(ExprTok::OrOr);
                } else {
                    return Err("Unsupported bitwise '|' in debugger expression".to_owned());
                }
            }
            '&' => {
                if it.next_if_eq(&'&').is_some() {
                    tokens.push(ExprTok::AndAnd);
                } else {
                    return Err("Unsupported bitwise '&' in debugger expression".to_owned());
                }
            }
            '=' => {
                if it.next_if_eq(&'=').is_some() {
                    if it.next_if_eq(&'=').is_some() {
                        tokens.push(ExprTok::StrictEq);
                    } else {
                        tokens.push(ExprTok::EqEq);
                    }
                } else {
                    return Err(
                        "Assignment '=' is not allowed in debugger condition/watch expressions"
                            .to_owned(),
                    );
                }
            }
            '!' => {
                if it.next_if_eq(&'=').is_some() {
                    if it.next_if_eq(&'=').is_some() {
                        tokens.push(ExprTok::StrictNe);
                    } else {
                        tokens.push(ExprTok::NotEq);
                    }
                } else {
                    tokens.push(ExprTok::Bang);
                }
            }
            '<' => {
                if it.next_if_eq(&'=').is_some() {
                    tokens.push(ExprTok::Le);
                } else {
                    tokens.push(ExprTok::Lt);
                }
            }
            '>' => {
                if it.next_if_eq(&'=').is_some() {
                    tokens.push(ExprTok::Ge);
                } else {
                    tokens.push(ExprTok::Gt);
                }
            }
            '+' => tokens.push(ExprTok::Plus),
            '-' => tokens.push(ExprTok::Minus),
            '*' => tokens.push(ExprTok::Star),
            '/' => tokens.push(ExprTok::Slash),
            '%' => tokens.push(ExprTok::Percent),
            '(' => tokens.push(ExprTok::LParen),
            ')' => tokens.push(ExprTok::RParen),
            '[' => tokens.push(ExprTok::LBracket),
            ']' => tokens.push(ExprTok::RBracket),
            '.' => tokens.push(ExprTok::Dot),
            other => {
                return Err(format!(
                    "Unsupported character '{other}' in debugger expression"
                ));
            }
        }
    }
    Ok(tokens)
}

fn eval_strict_eq(lv: &EvalValue, rv: &EvalValue) -> bool {
    match (lv, rv) {
        (EvalValue::Number(a), EvalValue::Number(b)) => a == b,
        (EvalValue::Bool(a), EvalValue::Bool(b)) => a == b,
        (EvalValue::Str(a), EvalValue::Str(b)) => a == b,
        (EvalValue::Null, EvalValue::Null) | (EvalValue::Undefined, EvalValue::Undefined) => true,
        _ => false,
    }
}

fn eval_abstract_eq(lv: &EvalValue, rv: &EvalValue) -> bool {
    match (lv, rv) {
        (EvalValue::Null | EvalValue::Undefined, EvalValue::Null | EvalValue::Undefined) => true,
        (EvalValue::Null | EvalValue::Undefined, _)
        | (_, EvalValue::Null | EvalValue::Undefined) => false,
        (EvalValue::Number(a), EvalValue::Number(b)) => (a - b).abs() < 1e-9 || a == b,
        (EvalValue::Bool(a), EvalValue::Bool(b)) => a == b,
        (EvalValue::Str(a), EvalValue::Str(b)) => a == b,
        (EvalValue::Number(a), EvalValue::Str(s)) | (EvalValue::Str(s), EvalValue::Number(a)) => s
            .trim()
            .parse::<f64>()
            .is_ok_and(|b| (*a - b).abs() < 1e-9 || *a == b),
        (EvalValue::Bool(b), other) => {
            eval_abstract_eq(&EvalValue::Number(if *b { 1.0 } else { 0.0 }), other)
        }
        (other, EvalValue::Bool(b)) => {
            eval_abstract_eq(other, &EvalValue::Number(if *b { 1.0 } else { 0.0 }))
        }
    }
}

enum ResolvedTarget<'a> {
    Val(EvalValue),
    Var(&'a DebuggerVariable, String),
}

impl<'a> ResolvedTarget<'a> {
    fn into_value(self) -> EvalValue {
        match self {
            Self::Val(v) => v,
            Self::Var(var, _) => EvalValue::from_variable(var),
        }
    }
}

struct ExprParser<'a, 't> {
    scopes: &'a [DebuggerScope],
    tokens: &'t [ExprTok],
    pos: usize,
}

impl<'a, 't> ExprParser<'a, 't> {
    fn peek(&self) -> Option<&'t ExprTok> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'t ExprTok> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn parse_or(&mut self) -> Result<EvalValue, String> {
        let mut lv = self.parse_and()?;
        while matches!(self.peek(), Some(ExprTok::OrOr)) {
            self.next();
            if lv.is_truthy() {
                // Parse RHS syntactically while short-circuiting runtime lookup errors? Wait:
                // in JS `true || missingVar` short-circuits! Let's skip/validate RHS or evaluate lazily:
                let saved = self.pos;
                if self.parse_and().is_err() {
                    // Advance balanced RHS tokens if short-circuited on runtime ReferenceError
                    self.pos = saved;
                    self.skip_and_operand()?;
                }
                lv = EvalValue::Bool(true);
            } else {
                let rv = self.parse_and()?;
                lv = EvalValue::Bool(rv.is_truthy());
            }
        }
        Ok(lv)
    }

    fn skip_and_operand(&mut self) -> Result<(), String> {
        let mut depth_p = 0i32;
        let mut depth_b = 0i32;
        while let Some(tok) = self.peek() {
            if depth_p == 0
                && depth_b == 0
                && matches!(tok, ExprTok::OrOr | ExprTok::RParen | ExprTok::RBracket)
            {
                break;
            }
            match tok {
                ExprTok::LParen => depth_p += 1,
                ExprTok::RParen => depth_p -= 1,
                ExprTok::LBracket => depth_b += 1,
                ExprTok::RBracket => depth_b -= 1,
                _ => {}
            }
            self.next();
        }
        if depth_p != 0 || depth_b != 0 {
            return Err("Unbalanced brackets in expression".to_owned());
        }
        Ok(())
    }

    fn parse_and(&mut self) -> Result<EvalValue, String> {
        let mut lv = self.parse_equality()?;
        while matches!(self.peek(), Some(ExprTok::AndAnd)) {
            self.next();
            if !lv.is_truthy() {
                let saved = self.pos;
                if self.parse_equality().is_err() {
                    self.pos = saved;
                    let mut depth_p = 0i32;
                    let mut depth_b = 0i32;
                    while let Some(tok) = self.peek() {
                        if depth_p == 0
                            && depth_b == 0
                            && matches!(
                                tok,
                                ExprTok::AndAnd
                                    | ExprTok::OrOr
                                    | ExprTok::RParen
                                    | ExprTok::RBracket
                            )
                        {
                            break;
                        }
                        match tok {
                            ExprTok::LParen => depth_p += 1,
                            ExprTok::RParen => depth_p -= 1,
                            ExprTok::LBracket => depth_b += 1,
                            ExprTok::RBracket => depth_b -= 1,
                            _ => {}
                        }
                        self.next();
                    }
                    if depth_p != 0 || depth_b != 0 {
                        return Err("Unbalanced brackets in expression".to_owned());
                    }
                }
                lv = EvalValue::Bool(false);
            } else {
                let rv = self.parse_equality()?;
                lv = EvalValue::Bool(rv.is_truthy());
            }
        }
        Ok(lv)
    }

    fn parse_equality(&mut self) -> Result<EvalValue, String> {
        let mut lv = self.parse_relational()?;
        while let Some(
            op @ (ExprTok::StrictEq | ExprTok::StrictNe | ExprTok::EqEq | ExprTok::NotEq),
        ) = self.peek().cloned()
        {
            self.next();
            let rv = self.parse_relational()?;
            let res = match op {
                ExprTok::StrictEq => eval_strict_eq(&lv, &rv),
                ExprTok::StrictNe => !eval_strict_eq(&lv, &rv),
                ExprTok::EqEq => eval_abstract_eq(&lv, &rv),
                ExprTok::NotEq => !eval_abstract_eq(&lv, &rv),
                _ => unreachable!(),
            };
            lv = EvalValue::Bool(res);
        }
        Ok(lv)
    }

    fn parse_relational(&mut self) -> Result<EvalValue, String> {
        let mut lv = self.parse_additive()?;
        while let Some(op @ (ExprTok::Le | ExprTok::Ge | ExprTok::Lt | ExprTok::Gt)) =
            self.peek().cloned()
        {
            self.next();
            let rv = self.parse_additive()?;
            let res = match (&lv, &rv) {
                (EvalValue::Str(a), EvalValue::Str(b)) => match op {
                    ExprTok::Le => a <= b,
                    ExprTok::Ge => a >= b,
                    ExprTok::Lt => a < b,
                    ExprTok::Gt => a > b,
                    _ => unreachable!(),
                },
                _ => {
                    let a = lv.as_f64()?;
                    let b = rv.as_f64()?;
                    match op {
                        ExprTok::Le => a <= b,
                        ExprTok::Ge => a >= b,
                        ExprTok::Lt => a < b,
                        ExprTok::Gt => a > b,
                        _ => unreachable!(),
                    }
                }
            };
            lv = EvalValue::Bool(res);
        }
        Ok(lv)
    }

    fn parse_additive(&mut self) -> Result<EvalValue, String> {
        let mut lv = self.parse_multiplicative()?;
        while let Some(op @ (ExprTok::Plus | ExprTok::Minus)) = self.peek().cloned() {
            self.next();
            let rv = self.parse_multiplicative()?;
            if op == ExprTok::Plus
                && (matches!(lv, EvalValue::Str(_)) || matches!(rv, EvalValue::Str(_)))
            {
                lv = EvalValue::Str(format!("{}{}", lv.format_display(), rv.format_display()));
            } else {
                let a = lv.as_f64()?;
                let b = rv.as_f64()?;
                lv = EvalValue::Number(if op == ExprTok::Plus { a + b } else { a - b });
            }
        }
        Ok(lv)
    }

    fn parse_multiplicative(&mut self) -> Result<EvalValue, String> {
        let mut lv = self.parse_unary()?;
        while let Some(op @ (ExprTok::Star | ExprTok::Slash | ExprTok::Percent)) =
            self.peek().cloned()
        {
            self.next();
            let a = lv.as_f64()?;
            let b = self.parse_unary()?.as_f64()?;
            let val = match op {
                ExprTok::Star => a * b,
                ExprTok::Slash => {
                    if b == 0.0 {
                        return Err("RangeError: division by zero".to_owned());
                    }
                    a / b
                }
                ExprTok::Percent => {
                    if b == 0.0 {
                        return Err("RangeError: modulo by zero".to_owned());
                    }
                    a % b
                }
                _ => unreachable!(),
            };
            lv = EvalValue::Number(val);
        }
        Ok(lv)
    }

    fn parse_unary(&mut self) -> Result<EvalValue, String> {
        match self.peek() {
            Some(ExprTok::Bang) => {
                self.next();
                let v = self.parse_unary()?;
                Ok(EvalValue::Bool(!v.is_truthy()))
            }
            Some(ExprTok::Minus) => {
                self.next();
                let v = self.parse_unary()?.as_f64()?;
                Ok(EvalValue::Number(-v))
            }
            Some(ExprTok::Plus) => {
                self.next();
                let v = self.parse_unary()?.as_f64()?;
                Ok(EvalValue::Number(v))
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<EvalValue, String> {
        let mut target = self.parse_primary()?;
        loop {
            match self.peek() {
                Some(ExprTok::Dot) => {
                    self.next();
                    let Some(ExprTok::Ident(prop)) = self.next().cloned() else {
                        return Err("Expected property name after '.'".to_owned());
                    };
                    if matches!(self.peek(), Some(ExprTok::LParen)) {
                        return Err(format!(
                            "Unsupported method call '.{prop}(...)' in debugger expression"
                        ));
                    }
                    target = match target {
                        ResolvedTarget::Var(var, path_acc) => {
                            let next_path = format!("{path_acc}.{prop}");
                            if let Some(child) =
                                find_variable_in_slice(&var.children, std::slice::from_ref(&prop))
                            {
                                ResolvedTarget::Var(child, next_path)
                            } else if prop == "length" && var.kind == "Array" {
                                ResolvedTarget::Val(EvalValue::Number(var.children.len() as f64))
                            } else {
                                return Err(format!(
                                    "ReferenceError: '{next_path}' is not defined in the paused stack frame"
                                ));
                            }
                        }
                        ResolvedTarget::Val(EvalValue::Str(ref s)) if prop == "length" => {
                            ResolvedTarget::Val(EvalValue::Number(s.encode_utf16().count() as f64))
                        }
                        ResolvedTarget::Val(v) => {
                            return Err(format!(
                                "TypeError: cannot read property '{prop}' of '{}'",
                                v.format_display()
                            ));
                        }
                    };
                }
                Some(ExprTok::LBracket) => {
                    self.next();
                    let idx_val = self.parse_or()?;
                    if !matches!(self.next(), Some(ExprTok::RBracket)) {
                        return Err("Expected ']' after index expression".to_owned());
                    }
                    let seg = idx_val.format_display();
                    target = match target {
                        ResolvedTarget::Var(var, path_acc) => {
                            let next_path = format!("{path_acc}[{seg}]");
                            let child = find_variable_in_slice(
                                &var.children,
                                std::slice::from_ref(&seg),
                            )
                            .ok_or_else(|| {
                                format!(
                                    "ReferenceError: '{next_path}' is not defined in the paused stack frame"
                                )
                            })?;
                            ResolvedTarget::Var(child, next_path)
                        }
                        ResolvedTarget::Val(EvalValue::Str(ref s)) => {
                            let idx = idx_val.as_f64()? as isize;
                            if idx >= 0
                                && let Some(ch) = s.chars().nth(idx as usize)
                            {
                                ResolvedTarget::Val(EvalValue::Str(ch.to_string()))
                            } else {
                                ResolvedTarget::Val(EvalValue::Undefined)
                            }
                        }
                        ResolvedTarget::Val(v) => {
                            return Err(format!(
                                "TypeError: cannot index '{}' with '[{seg}]'",
                                v.format_display()
                            ));
                        }
                    };
                }
                Some(ExprTok::LParen) => {
                    return Err(
                        "Unsupported function call in debugger expression: debugger evaluation is bounded to pure member paths, indexing, and arithmetic/comparison operators"
                            .to_owned(),
                    );
                }
                _ => break,
            }
        }
        Ok(target.into_value())
    }

    fn parse_primary(&mut self) -> Result<ResolvedTarget<'a>, String> {
        match self.next().cloned() {
            Some(ExprTok::LParen) => {
                let inner = self.parse_or()?;
                if !matches!(self.next(), Some(ExprTok::RParen)) {
                    return Err("Expected ')' after grouped expression".to_owned());
                }
                Ok(ResolvedTarget::Val(inner))
            }
            Some(ExprTok::Number(n)) => Ok(ResolvedTarget::Val(EvalValue::Number(n))),
            Some(ExprTok::Str(s)) => Ok(ResolvedTarget::Val(EvalValue::Str(s))),
            Some(ExprTok::Ident(ident)) => match ident.as_str() {
                "true" => Ok(ResolvedTarget::Val(EvalValue::Bool(true))),
                "false" => Ok(ResolvedTarget::Val(EvalValue::Bool(false))),
                "null" => Ok(ResolvedTarget::Val(EvalValue::Null)),
                "undefined" => Ok(ResolvedTarget::Val(EvalValue::Undefined)),
                "NaN" => Ok(ResolvedTarget::Val(EvalValue::Number(f64::NAN))),
                "Infinity" => Ok(ResolvedTarget::Val(EvalValue::Number(f64::INFINITY))),
                _ => {
                    if matches!(self.peek(), Some(ExprTok::LParen)) {
                        return Err(format!(
                            "Unsupported function call '{ident}(...)' in debugger expression"
                        ));
                    }
                    let seg = [ident.clone()];
                    for scope in self.scopes {
                        if let Some(var) = find_variable_in_slice(&scope.variables, &seg) {
                            return Ok(ResolvedTarget::Var(var, ident));
                        }
                    }
                    Err(format!(
                        "ReferenceError: '{ident}' is not defined in the paused stack frame"
                    ))
                }
            },
            Some(other) => Err(format!("Unexpected token {other:?} in debugger expression")),
            None => Err("Unexpected end of debugger expression".to_owned()),
        }
    }
}

pub(super) struct ExprEvaluator<'a> {
    pub(super) scopes: &'a [DebuggerScope],
}

impl<'a> ExprEvaluator<'a> {
    pub(super) fn eval(&self, input: &str) -> Result<EvalValue, String> {
        let s = input.trim();
        if s.is_empty() {
            return Err("Empty expression".to_owned());
        }
        let tokens = tokenize_expr(s)?;
        if tokens.is_empty() {
            return Err("Empty expression".to_owned());
        }
        let mut parser = ExprParser {
            scopes: self.scopes,
            tokens: &tokens,
            pos: 0,
        };
        let value = parser.parse_or()?;
        if parser.pos < tokens.len() {
            return Err(format!(
                "Unexpected token {:?} in debugger expression '{s}'",
                tokens[parser.pos]
            ));
        }
        Ok(value)
    }
}
