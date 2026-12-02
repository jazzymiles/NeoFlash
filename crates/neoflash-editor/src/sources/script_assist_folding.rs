use super::*;

/// Deterministic brace/block fold range (1-based inclusive line numbers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldRegion {
    pub start_line: usize,
    pub end_line: usize,
    pub label: String,
}

/// Bounded language-aware Script Assist templates for structured statement insertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptAssistTemplate {
    StopTimeline,
    GotoAndPlayFrame {
        frame: u32,
    },
    GotoAndStopFrame {
        frame: u32,
    },
    OnReleaseHandler {
        body: String,
    },
    EnterFrameLoop {
        body: String,
    },
    TraceExpression {
        expression: String,
    },
    VariableDeclaration {
        name: String,
        var_type: String,
        initial_value: String,
    },
    DegreesRadiansHelpers,
    DistanceAndAngleHelpers,
    RandomClampLerpHelpers,
    EaseAndSpringFollow,
    ShuffleArrayHelper,
    RgbHexHelpers,
    FormatTimeHelper,
    KeyStateTracker,
    SharedObjectSaveLoad,
}

impl ScriptAssistTemplate {
    pub(crate) fn default_menu_items() -> Vec<(&'static str, Self)> {
        vec![
            ("Stop timeline", Self::StopTimeline),
            ("Goto and play frame…", Self::GotoAndPlayFrame { frame: 1 }),
            ("Goto and stop frame…", Self::GotoAndStopFrame { frame: 1 }),
            (
                "On click / release handler",
                Self::OnReleaseHandler {
                    body: "stop();".into(),
                },
            ),
            (
                "Enter frame loop",
                Self::EnterFrameLoop {
                    body: "// frame update".into(),
                },
            ),
            (
                "Trace / log expression",
                Self::TraceExpression {
                    expression: "\"trace\"".into(),
                },
            ),
            (
                "Declare variable",
                Self::VariableDeclaration {
                    name: "value".into(),
                    var_type: "Number".into(),
                    initial_value: "0".into(),
                },
            ),
            (
                "Degrees ↔ radians (degToRad / radToDeg)",
                Self::DegreesRadiansHelpers,
            ),
            (
                "Distance & angle (atan2) helpers",
                Self::DistanceAndAngleHelpers,
            ),
            (
                "Random range, clamp, lerp & map",
                Self::RandomClampLerpHelpers,
            ),
            ("Ease & spring motion step", Self::EaseAndSpringFollow),
            ("Shuffle array (Fisher–Yates)", Self::ShuffleArrayHelper),
            ("RGB ↔ Hex color conversion", Self::RgbHexHelpers),
            ("Format MM:SS timer (padZero)", Self::FormatTimeHelper),
            ("Keyboard state tracker (keysDown)", Self::KeyStateTracker),
            ("Save / load SharedObject", Self::SharedObjectSaveLoad),
        ]
    }
}

/// Format a `ScriptAssistTemplate` for the given `ScriptLanguage`.
pub fn format_script_assist_snippet(
    template: &ScriptAssistTemplate,
    language: ScriptLanguage,
) -> String {
    match template {
        ScriptAssistTemplate::StopTimeline => match language {
            ScriptLanguage::ActionScript1
            | ScriptLanguage::ActionScript2
            | ScriptLanguage::ActionScript3 => "stop();\n".to_owned(),
            ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => "this.stop();\n".to_owned(),
        },
        ScriptAssistTemplate::GotoAndPlayFrame { frame } => {
            let f = (*frame).max(1);
            match language {
                ScriptLanguage::ActionScript1
                | ScriptLanguage::ActionScript2
                | ScriptLanguage::ActionScript3 => format!("gotoAndPlay({f});\n"),
                ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
                    format!("this.gotoAndPlay({f});\n")
                }
            }
        }
        ScriptAssistTemplate::GotoAndStopFrame { frame } => {
            let f = (*frame).max(1);
            match language {
                ScriptLanguage::ActionScript1
                | ScriptLanguage::ActionScript2
                | ScriptLanguage::ActionScript3 => format!("gotoAndStop({f});\n"),
                ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
                    format!("this.gotoAndStop({f});\n")
                }
            }
        }
        ScriptAssistTemplate::OnReleaseHandler { body } => {
            let body_line = body.trim();
            match language {
                ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2 => {
                    format!("on (release) {{\n    {body_line}\n}}\n")
                }
                ScriptLanguage::ActionScript3 => format!(
                    "this.addEventListener(MouseEvent.CLICK, function(event:MouseEvent):void {{\n    {body_line}\n}});\n"
                ),
                ScriptLanguage::JavaScript => format!(
                    "this.addEventListener(\"click\", (event) => {{\n    {body_line}\n}});\n"
                ),
                ScriptLanguage::TypeScript => format!(
                    "this.addEventListener(\"click\", (event: MouseEvent): void => {{\n    {body_line}\n}});\n"
                ),
            }
        }
        ScriptAssistTemplate::EnterFrameLoop { body } => {
            let body_line = body.trim();
            match language {
                ScriptLanguage::ActionScript1 => {
                    format!("this.onEnterFrame = function() {{\n    {body_line}\n}};\n")
                }
                ScriptLanguage::ActionScript2 => {
                    format!("this.onEnterFrame = function():Void {{\n    {body_line}\n}};\n")
                }
                ScriptLanguage::ActionScript3 => format!(
                    "this.addEventListener(Event.ENTER_FRAME, function(event:Event):void {{\n    {body_line}\n}});\n"
                ),
                ScriptLanguage::JavaScript => format!(
                    "this.addEventListener(\"enterFrame\", () => {{\n    {body_line}\n}});\n"
                ),
                ScriptLanguage::TypeScript => format!(
                    "this.addEventListener(\"enterFrame\", (): void => {{\n    {body_line}\n}});\n"
                ),
            }
        }
        ScriptAssistTemplate::TraceExpression { expression } => {
            let expr = expression.trim();
            match language {
                ScriptLanguage::ActionScript1
                | ScriptLanguage::ActionScript2
                | ScriptLanguage::ActionScript3 => format!("trace({expr});\n"),
                ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
                    format!("console.log({expr});\n")
                }
            }
        }
        ScriptAssistTemplate::VariableDeclaration {
            name,
            var_type,
            initial_value,
        } => {
            let name = name.trim();
            let var_type = var_type.trim();
            let init = initial_value.trim();
            match language {
                ScriptLanguage::ActionScript1 => format!("var {name} = {init};\n"),
                ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript3 => {
                    if var_type.is_empty() {
                        format!("var {name} = {init};\n")
                    } else {
                        format!("var {name}:{var_type} = {init};\n")
                    }
                }
                ScriptLanguage::JavaScript => format!("let {name} = {init};\n"),
                ScriptLanguage::TypeScript => {
                    if var_type.is_empty() {
                        format!("let {name} = {init};\n")
                    } else {
                        format!("let {name}: {var_type} = {init};\n")
                    }
                }
            }
        }
        ScriptAssistTemplate::DegreesRadiansHelpers => match language {
            ScriptLanguage::ActionScript3 => "var DEG_TO_RAD:Number = Math.PI / 180;\nvar RAD_TO_DEG:Number = 180 / Math.PI;\nfunction degToRad(deg:Number):Number { return deg * DEG_TO_RAD; }\nfunction radToDeg(rad:Number):Number { return rad * RAD_TO_DEG; }\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "var DEG_TO_RAD = Math.PI / 180;\nvar RAD_TO_DEG = 180 / Math.PI;\nfunction degToRad(deg) { return deg * DEG_TO_RAD; }\nfunction radToDeg(rad) { return rad * RAD_TO_DEG; }\n".to_owned(),
            ScriptLanguage::JavaScript => "const DEG_TO_RAD = Math.PI / 180;\nconst RAD_TO_DEG = 180 / Math.PI;\nfunction degToRad(deg) { return deg * DEG_TO_RAD; }\nfunction radToDeg(rad) { return rad * RAD_TO_DEG; }\n".to_owned(),
            ScriptLanguage::TypeScript => "const DEG_TO_RAD: number = Math.PI / 180;\nconst RAD_TO_DEG: number = 180 / Math.PI;\nfunction degToRad(deg: number): number { return deg * DEG_TO_RAD; }\nfunction radToDeg(rad: number): number { return rad * RAD_TO_DEG; }\n".to_owned(),
        },
        ScriptAssistTemplate::DistanceAndAngleHelpers => match language {
            ScriptLanguage::ActionScript3 => "function getDistance(x1:Number, y1:Number, x2:Number, y2:Number):Number {\n    var dx:Number = x2 - x1;\n    var dy:Number = y2 - y1;\n    return Math.sqrt(dx * dx + dy * dy);\n}\nfunction getAngleDegrees(x1:Number, y1:Number, x2:Number, y2:Number):Number {\n    return Math.atan2(y2 - y1, x2 - x1) * (180 / Math.PI);\n}\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "function getDistance(x1, y1, x2, y2) {\n    var dx = x2 - x1;\n    var dy = y2 - y1;\n    return Math.sqrt(dx * dx + dy * dy);\n}\nfunction getAngleDegrees(x1, y1, x2, y2) {\n    return Math.atan2(y2 - y1, x2 - x1) * (180 / Math.PI);\n}\n".to_owned(),
            ScriptLanguage::JavaScript => "function getDistance(x1, y1, x2, y2) {\n    const dx = x2 - x1;\n    const dy = y2 - y1;\n    return Math.sqrt(dx * dx + dy * dy);\n}\nfunction getAngleDegrees(x1, y1, x2, y2) {\n    return Math.atan2(y2 - y1, x2 - x1) * (180 / Math.PI);\n}\n".to_owned(),
            ScriptLanguage::TypeScript => "function getDistance(x1: number, y1: number, x2: number, y2: number): number {\n    const dx: number = x2 - x1;\n    const dy: number = y2 - y1;\n    return Math.sqrt(dx * dx + dy * dy);\n}\nfunction getAngleDegrees(x1: number, y1: number, x2: number, y2: number): number {\n    return Math.atan2(y2 - y1, x2 - x1) * (180 / Math.PI);\n}\n".to_owned(),
        },
        ScriptAssistTemplate::RandomClampLerpHelpers => match language {
            ScriptLanguage::ActionScript3 => "function randomRange(min:Number, max:Number):Number { return min + Math.random() * (max - min); }\nfunction randomInt(min:int, max:int):int { return Math.floor(Math.random() * (max - min + 1)) + min; }\nfunction clamp(val:Number, min:Number, max:Number):Number { return val < min ? min : (val > max ? max : val); }\nfunction lerp(start:Number, end:Number, t:Number):Number { return start + (end - start) * t; }\nfunction mapRange(val:Number, inMin:Number, inMax:Number, outMin:Number, outMax:Number):Number { return outMin + (outMax - outMin) * ((val - inMin) / (inMax - inMin)); }\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "function randomRange(min, max) { return min + Math.random() * (max - min); }\nfunction randomInt(min, max) { return Math.floor(Math.random() * (max - min + 1)) + min; }\nfunction clamp(val, min, max) { return val < min ? min : (val > max ? max : val); }\nfunction lerp(start, end, t) { return start + (end - start) * t; }\nfunction mapRange(val, inMin, inMax, outMin, outMax) { return outMin + (outMax - outMin) * ((val - inMin) / (inMax - inMin)); }\n".to_owned(),
            ScriptLanguage::JavaScript => "function randomRange(min, max) { return min + Math.random() * (max - min); }\nfunction randomInt(min, max) { return Math.floor(Math.random() * (max - min + 1)) + min; }\nfunction clamp(val, min, max) { return val < min ? min : (val > max ? max : val); }\nfunction lerp(start, end, t) { return start + (end - start) * t; }\nfunction mapRange(val, inMin, inMax, outMin, outMax) { return outMin + (outMax - outMin) * ((val - inMin) / (inMax - inMin)); }\n".to_owned(),
            ScriptLanguage::TypeScript => "function randomRange(min: number, max: number): number { return min + Math.random() * (max - min); }\nfunction randomInt(min: number, max: number): number { return Math.floor(Math.random() * (max - min + 1)) + min; }\nfunction clamp(val: number, min: number, max: number): number { return val < min ? min : (val > max ? max : val); }\nfunction lerp(start: number, end: number, t: number): number { return start + (end - start) * t; }\nfunction mapRange(val: number, inMin: number, inMax: number, outMin: number, outMax: number): number { return outMin + (outMax - outMin) * ((val - inMin) / (inMax - inMin)); }\n".to_owned(),
        },
        ScriptAssistTemplate::EaseAndSpringFollow => match language {
            ScriptLanguage::ActionScript3 => "var vx:Number = 0;\nvar vy:Number = 0;\nvar spring:Number = 0.12;\nvar friction:Number = 0.82;\nvx = (vx + (stage.mouseX - this.x) * spring) * friction;\nvy = (vy + (stage.mouseY - this.y) * spring) * friction;\nthis.x += vx;\nthis.y += vy;\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "var vx = 0;\nvar vy = 0;\nvar spring = 0.12;\nvar friction = 0.82;\nvx = (vx + (_root._xmouse - this._x) * spring) * friction;\nvy = (vy + (_root._ymouse - this._y) * spring) * friction;\nthis._x += vx;\nthis._y += vy;\n".to_owned(),
            ScriptLanguage::JavaScript => "let vx = 0;\nlet vy = 0;\nconst spring = 0.12;\nconst friction = 0.82;\nvx = (vx + (this.mouseX - this.x) * spring) * friction;\nvy = (vy + (this.mouseY - this.y) * spring) * friction;\nthis.x += vx;\nthis.y += vy;\n".to_owned(),
            ScriptLanguage::TypeScript => "let vx: number = 0;\nlet vy: number = 0;\nconst spring: number = 0.12;\nconst friction: number = 0.82;\nvx = (vx + (this.mouseX - this.x) * spring) * friction;\nvy = (vy + (this.mouseY - this.y) * spring) * friction;\nthis.x += vx;\nthis.y += vy;\n".to_owned(),
        },
        ScriptAssistTemplate::ShuffleArrayHelper => match language {
            ScriptLanguage::ActionScript3 => "function shuffleArray(arr:Array):Array {\n    var i:int = arr.length;\n    while (--i > 0) {\n        var j:int = Math.floor(Math.random() * (i + 1));\n        var tmp:* = arr[i];\n        arr[i] = arr[j];\n        arr[j] = tmp;\n    }\n    return arr;\n}\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "function shuffleArray(arr) {\n    var i = arr.length;\n    while (--i > 0) {\n        var j = Math.floor(Math.random() * (i + 1));\n        var tmp = arr[i];\n        arr[i] = arr[j];\n        arr[j] = tmp;\n    }\n    return arr;\n}\n".to_owned(),
            ScriptLanguage::JavaScript => "function shuffleArray(arr) {\n    let i = arr.length;\n    while (--i > 0) {\n        const j = Math.floor(Math.random() * (i + 1));\n        const tmp = arr[i];\n        arr[i] = arr[j];\n        arr[j] = tmp;\n    }\n    return arr;\n}\n".to_owned(),
            ScriptLanguage::TypeScript => "function shuffleArray(arr: any[]): any[] {\n    let i: number = arr.length;\n    while (--i > 0) {\n        const j: number = Math.floor(Math.random() * (i + 1));\n        const tmp: any = arr[i];\n        arr[i] = arr[j];\n        arr[j] = tmp;\n    }\n    return arr;\n}\n".to_owned(),
        },
        ScriptAssistTemplate::RgbHexHelpers => match language {
            ScriptLanguage::ActionScript3 => "function rgbToHex(r:uint, g:uint, b:uint):uint { return ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF); }\nfunction hexToRgb(hex:uint):Object { return { r: (hex >> 16) & 0xFF, g: (hex >> 8) & 0xFF, b: hex & 0xFF }; }\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "function rgbToHex(r, g, b) { return ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF); }\nfunction hexToRgb(hex) { return { r: (hex >> 16) & 0xFF, g: (hex >> 8) & 0xFF, b: hex & 0xFF }; }\n".to_owned(),
            ScriptLanguage::JavaScript => "function rgbToHex(r, g, b) { return ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF); }\nfunction hexToRgb(hex) { return { r: (hex >> 16) & 0xFF, g: (hex >> 8) & 0xFF, b: hex & 0xFF }; }\n".to_owned(),
            ScriptLanguage::TypeScript => "function rgbToHex(r: number, g: number, b: number): number { return ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF); }\nfunction hexToRgb(hex: number): { r: number; g: number; b: number } { return { r: (hex >> 16) & 0xFF, g: (hex >> 8) & 0xFF, b: hex & 0xFF }; }\n".to_owned(),
        },
        ScriptAssistTemplate::FormatTimeHelper => match language {
            ScriptLanguage::ActionScript3 => "function padZero(n:int):String { return (n < 10 ? \"0\" : \"\") + n; }\nfunction formatTimeMMSS(totalSeconds:Number):String {\n    var mins:int = int(Math.floor(totalSeconds / 60));\n    var secs:int = int(Math.floor(totalSeconds % 60));\n    return padZero(mins) + \":\" + padZero(secs);\n}\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "function padZero(n) { return (n < 10 ? \"0\" : \"\") + n; }\nfunction formatTimeMMSS(totalSeconds) {\n    var mins = Math.floor(totalSeconds / 60);\n    var secs = Math.floor(totalSeconds % 60);\n    return padZero(mins) + \":\" + padZero(secs);\n}\n".to_owned(),
            ScriptLanguage::JavaScript => "function padZero(n) { return (n < 10 ? \"0\" : \"\") + n; }\nfunction formatTimeMMSS(totalSeconds) {\n    const mins = Math.floor(totalSeconds / 60);\n    const secs = Math.floor(totalSeconds % 60);\n    return padZero(mins) + \":\" + padZero(secs);\n}\n".to_owned(),
            ScriptLanguage::TypeScript => "function padZero(n: number): string { return (n < 10 ? \"0\" : \"\") + n; }\nfunction formatTimeMMSS(totalSeconds: number): string {\n    const mins: number = Math.floor(totalSeconds / 60);\n    const secs: number = Math.floor(totalSeconds % 60);\n    return padZero(mins) + \":\" + padZero(secs);\n}\n".to_owned(),
        },
        ScriptAssistTemplate::KeyStateTracker => match language {
            ScriptLanguage::ActionScript3 => "var keysDown:Object = {};\nstage.addEventListener(KeyboardEvent.KEY_DOWN, function(e:KeyboardEvent):void { keysDown[e.keyCode] = true; });\nstage.addEventListener(KeyboardEvent.KEY_UP, function(e:KeyboardEvent):void { keysDown[e.keyCode] = false; });\n".to_owned(),
            ScriptLanguage::ActionScript2 | ScriptLanguage::ActionScript1 => "var keysDown = {};\nvar keyStateListener = {};\nkeyStateListener.onKeyDown = function() { keysDown[Key.getCode()] = true; };\nkeyStateListener.onKeyUp = function() { keysDown[Key.getCode()] = false; };\nKey.addListener(keyStateListener);\n".to_owned(),
            ScriptLanguage::JavaScript => "const keysDown = {};\nwindow.addEventListener(\"keydown\", (e) => { keysDown[e.keyCode] = true; });\nwindow.addEventListener(\"keyup\", (e) => { keysDown[e.keyCode] = false; });\n".to_owned(),
            ScriptLanguage::TypeScript => "const keysDown: any = {};\nwindow.addEventListener(\"keydown\", (e: KeyboardEvent): void => { keysDown[e.keyCode] = true; });\nwindow.addEventListener(\"keyup\", (e: KeyboardEvent): void => { keysDown[e.keyCode] = false; });\n".to_owned(),
        },
        ScriptAssistTemplate::SharedObjectSaveLoad => match language {
            ScriptLanguage::ActionScript1 => "var saveStore = SharedObject.getLocal(\"neoflash_save\");\nsaveStore.data.highScore = 1000;\nsaveStore.flush();\n".to_owned(),
            ScriptLanguage::ActionScript3 | ScriptLanguage::ActionScript2 => "var saveStore:SharedObject = SharedObject.getLocal(\"neoflash_save\");\nsaveStore.data.highScore = 1000;\nsaveStore.flush();\n".to_owned(),
            ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => "window.localStorage.setItem(\"neoflash_highScore\", \"1000\");\n".to_owned(),
        },
    }
}

pub(crate) fn append_script_assist_to_source(source: &mut String, snippet: &str) {
    if !source.is_empty() && !source.ends_with('\n') {
        source.push('\n');
    }
    source.push_str(snippet);
}

const FOLD_PLACEHOLDER: &str = "{ … }";
const FOLD_PLACEHOLDER_CHARS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FoldSpanRegion {
    pub start_line: usize,
    pub end_line: usize,
    pub open_byte: usize,
    pub close_byte_exclusive: usize,
    pub open_char: usize,
    pub close_char_exclusive: usize,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FoldEntry {
    pub start_line: usize,
    pub end_line: usize,
    pub src_bytes: std::ops::Range<usize>,
    pub src_chars: std::ops::Range<usize>,
    pub disp_bytes: std::ops::Range<usize>,
    pub disp_chars: std::ops::Range<usize>,
}

/// Bidirectional projection between unfolded `source` and folded `display_text` (`ED-103`).
#[derive(Clone, Debug)]
pub(super) struct FoldProjection {
    pub display_text: String,
    pub folds: Vec<FoldEntry>,
    pub display_line_to_source_line: Vec<usize>,
}

fn compute_fold_span_regions(source: &str) -> Vec<FoldSpanRegion> {
    let mut stack: Vec<(usize, usize, usize, String)> = Vec::new();
    let mut regions: Vec<FoldSpanRegion> = Vec::new();
    let mut in_block_comment = false;
    let mut line_start_byte = 0usize;
    let mut line_start_char = 0usize;

    for (idx, raw_line) in source.split('\n').enumerate() {
        let line_no = idx + 1;
        let indexed: Vec<(usize, char)> = raw_line.char_indices().collect();
        let mut i = 0;
        let mut in_string: Option<char> = None;

        while i < indexed.len() {
            let (byte_in_line, c) = indexed[i];
            let next = indexed.get(i + 1).map(|(_, ch)| *ch);

            if in_block_comment {
                if c == '*' && next == Some('/') {
                    in_block_comment = false;
                    i += 2;
                    continue;
                }
                i += 1;
                continue;
            }

            if let Some(quote) = in_string {
                if c == '\\' {
                    i += 2;
                    continue;
                }
                if c == quote {
                    in_string = None;
                }
                i += 1;
                continue;
            }

            if c == '/' && next == Some('/') {
                break;
            }
            if c == '/' && next == Some('*') {
                in_block_comment = true;
                i += 2;
                continue;
            }
            if c == '"' || c == '\'' {
                in_string = Some(c);
                i += 1;
                continue;
            }

            if c == '{' {
                let header = raw_line.trim();
                let prefix = header.strip_suffix('{').unwrap_or(header).trim();
                let label = if prefix.is_empty() {
                    FOLD_PLACEHOLDER.to_owned()
                } else {
                    format!("{prefix} {FOLD_PLACEHOLDER}")
                };
                stack.push((
                    line_no,
                    line_start_byte + byte_in_line,
                    line_start_char + i,
                    label,
                ));
            } else if c == '}'
                && let Some((start_line, open_byte, open_char, label)) = stack.pop()
                && line_no > start_line
            {
                regions.push(FoldSpanRegion {
                    start_line,
                    end_line: line_no,
                    open_byte,
                    close_byte_exclusive: line_start_byte + byte_in_line + 1,
                    open_char,
                    close_char_exclusive: line_start_char + i + 1,
                    label,
                });
            }
            i += 1;
        }

        line_start_byte += raw_line.len() + 1;
        line_start_char += indexed.len() + 1;
    }

    regions.sort_by_key(|r| (r.start_line, r.end_line));
    regions
}

/// Auto-expand any active folded region whose hidden interior strictly contains `src_char`.
pub(super) fn unfold_regions_containing_source_char(
    source: &str,
    src_char: usize,
    folded_lines: &mut std::collections::BTreeSet<usize>,
) {
    if folded_lines.is_empty() {
        return;
    }
    for region in compute_fold_span_regions(source) {
        if src_char > region.open_char && src_char < region.close_char_exclusive {
            folded_lines.remove(&region.start_line);
        }
    }
}

impl FoldProjection {
    pub(super) fn new(
        source: &str,
        folded_lines: &std::collections::BTreeSet<usize>,
    ) -> Option<Self> {
        if folded_lines.is_empty() {
            return None;
        }
        let mut candidates: Vec<FoldSpanRegion> = compute_fold_span_regions(source)
            .into_iter()
            .filter(|r| folded_lines.contains(&r.start_line))
            .collect();
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by_key(|r| (r.start_line, std::cmp::Reverse(r.end_line), r.open_byte));

        let mut selected: Vec<FoldSpanRegion> = Vec::new();
        for cand in candidates {
            if selected.last().is_none_or(|prev| {
                cand.open_byte >= prev.close_byte_exclusive && cand.start_line > prev.end_line
            }) {
                selected.push(cand);
            }
        }
        if selected.is_empty() {
            return None;
        }

        let mut display_text = String::with_capacity(source.len());
        let mut folds = Vec::with_capacity(selected.len());
        let mut display_line_to_source_line = vec![1usize];
        let mut cur_src_line = 1usize;
        let mut last_src_byte = 0usize;
        let mut last_src_char = 0usize;
        let mut disp_char_len = 0usize;

        for r in selected {
            let unchanged = &source[last_src_byte..r.open_byte];
            for b in unchanged.bytes() {
                if b == b'\n' {
                    cur_src_line += 1;
                    display_line_to_source_line.push(cur_src_line);
                }
            }
            display_text.push_str(unchanged);
            let unchanged_chars = r.open_char - last_src_char;
            disp_char_len += unchanged_chars;

            let disp_byte_start = display_text.len();
            let disp_char_start = disp_char_len;
            display_text.push_str(FOLD_PLACEHOLDER);
            let disp_byte_end = display_text.len();
            let disp_char_end = disp_char_start + FOLD_PLACEHOLDER_CHARS;
            disp_char_len = disp_char_end;

            cur_src_line = r.end_line;
            folds.push(FoldEntry {
                start_line: r.start_line,
                end_line: r.end_line,
                src_bytes: r.open_byte..r.close_byte_exclusive,
                src_chars: r.open_char..r.close_char_exclusive,
                disp_bytes: disp_byte_start..disp_byte_end,
                disp_chars: disp_char_start..disp_char_end,
            });
            last_src_byte = r.close_byte_exclusive;
            last_src_char = r.close_char_exclusive;
        }

        let tail = &source[last_src_byte..];
        for b in tail.bytes() {
            if b == b'\n' {
                cur_src_line += 1;
                display_line_to_source_line.push(cur_src_line);
            }
        }
        display_text.push_str(tail);

        Some(Self {
            display_text,
            folds,
            display_line_to_source_line,
        })
    }

    pub(super) fn source_line_for_display_line(&self, disp_line_idx: usize) -> usize {
        self.display_line_to_source_line
            .get(disp_line_idx)
            .copied()
            .or_else(|| self.display_line_to_source_line.last().copied())
            .unwrap_or(1)
    }

    pub(super) fn fold_at_start_line(&self, src_line: usize) -> Option<&FoldEntry> {
        self.folds.iter().find(|f| f.start_line == src_line)
    }

    pub(super) fn source_char_to_display_char(&self, src_char: usize) -> usize {
        let mut delta: isize = 0;
        for f in &self.folds {
            if src_char <= f.src_chars.start {
                return (src_char as isize + delta).max(0) as usize;
            }
            if src_char < f.src_chars.end {
                return f.disp_chars.start;
            }
            delta += (f.disp_chars.len() as isize) - (f.src_chars.len() as isize);
        }
        (src_char as isize + delta).max(0) as usize
    }

    pub(super) fn display_char_to_source_char(&self, disp_char: usize) -> usize {
        let mut delta: isize = 0;
        for f in &self.folds {
            if disp_char <= f.disp_chars.start {
                return (disp_char as isize + delta).max(0) as usize;
            }
            if disp_char < f.disp_chars.end {
                return f.src_chars.start;
            }
            delta += (f.src_chars.len() as isize) - (f.disp_chars.len() as isize);
        }
        (disp_char as isize + delta).max(0) as usize
    }

    fn source_byte_to_display_byte(&self, src_byte: usize) -> usize {
        let mut delta: isize = 0;
        for f in &self.folds {
            if src_byte <= f.src_bytes.start {
                return (src_byte as isize + delta).max(0) as usize;
            }
            if src_byte < f.src_bytes.end {
                return f.disp_bytes.start;
            }
            delta += (f.disp_bytes.len() as isize) - (f.src_bytes.len() as isize);
        }
        (src_byte as isize + delta).max(0) as usize
    }

    fn display_byte_to_source_byte(&self, disp_byte: usize, prefer_end: bool) -> usize {
        let mut delta: isize = 0;
        for f in &self.folds {
            if disp_byte < f.disp_bytes.start || (!prefer_end && disp_byte == f.disp_bytes.start) {
                return (disp_byte as isize + delta).max(0) as usize;
            }
            if disp_byte == f.disp_bytes.start {
                return f.src_bytes.start;
            }
            if disp_byte < f.disp_bytes.end {
                return if prefer_end {
                    f.src_bytes.end
                } else {
                    f.src_bytes.start
                };
            }
            if disp_byte == f.disp_bytes.end {
                return f.src_bytes.end;
            }
            delta += f.src_chars_or_bytes_delta();
        }
        (disp_byte as isize + delta).max(0) as usize
    }

    pub(super) fn project_diagnostics(&self, diagnostics: &[Diagnostic]) -> Vec<Diagnostic> {
        diagnostics
            .iter()
            .map(|d| {
                let mut cloned = d.clone();
                let (s, e) = d.span;
                let mapped = if let Some(f) = self
                    .folds
                    .iter()
                    .find(|f| s >= f.src_bytes.start && e <= f.src_bytes.end)
                {
                    (f.disp_bytes.start, f.disp_bytes.end)
                } else {
                    (
                        self.source_byte_to_display_byte(s),
                        self.source_byte_to_display_byte(e),
                    )
                };
                cloned.details.span = mapped;
                cloned
            })
            .collect()
    }

    /// Reconcile a user edit made to `display_text` back into `source`, preserving untouched
    /// folded blocks verbatim and adjusting `folded_lines` line numbers (`ED-103`).
    /// Returns `true` when `source` was modified.
    pub(super) fn apply_display_edit(
        &self,
        source: &mut String,
        edited_display: &str,
        folded_lines: &mut std::collections::BTreeSet<usize>,
    ) -> bool {
        if edited_display == self.display_text {
            return false;
        }
        let before = self.display_text.as_bytes();
        let after = edited_display.as_bytes();

        let max_p = before.len().min(after.len());
        let mut p = 0usize;
        while p < max_p && before[p] == after[p] {
            p += 1;
        }
        while p > 0
            && (!self.display_text.is_char_boundary(p) || !edited_display.is_char_boundary(p))
        {
            p -= 1;
        }

        let common_suffix_from = |prefix_len: usize| -> usize {
            let max_s = (before.len() - prefix_len).min(after.len() - prefix_len);
            let mut s = 0usize;
            while s < max_s && before[before.len() - 1 - s] == after[after.len() - 1 - s] {
                s += 1;
            }
            while s > 0
                && (!self.display_text.is_char_boundary(before.len() - s)
                    || !edited_display.is_char_boundary(after.len() - s))
            {
                s -= 1;
            }
            s
        };

        // Prevent greedy prefix matching from splitting `{ … }` when typing `{` right before it.
        if let Some(f) = self
            .folds
            .iter()
            .find(|f| p > f.disp_bytes.start && p < f.disp_bytes.end)
        {
            let clamped_p = f.disp_bytes.start;
            let clamped_s = common_suffix_from(clamped_p);
            if before.len() - clamped_s <= f.disp_bytes.start {
                p = clamped_p;
            }
        }

        let s = common_suffix_from(p);
        let disp_edit_start = p;
        let disp_edit_end = before.len() - s;
        let replacement = &edited_display[p..after.len() - s];

        // If the edit partially mutates inside `{ … }` without replacing the whole placeholder,
        // expand those folds safely without destroying their hidden lines.
        let mut unfolded_partial = false;
        for f in &self.folds {
            let starts_inside =
                disp_edit_start > f.disp_bytes.start && disp_edit_start < f.disp_bytes.end;
            let ends_inside =
                disp_edit_end > f.disp_bytes.start && disp_edit_end < f.disp_bytes.end;
            if starts_inside || ends_inside {
                folded_lines.remove(&f.start_line);
                unfolded_partial = true;
            }
        }
        if unfolded_partial {
            return false;
        }

        let src_edit_start = self.display_byte_to_source_byte(disp_edit_start, false);
        let src_edit_end = self.display_byte_to_source_byte(disp_edit_end, true);
        let enclosed_folds: Vec<&FoldEntry> = self
            .folds
            .iter()
            .filter(|f| disp_edit_start <= f.disp_bytes.start && f.disp_bytes.end <= disp_edit_end)
            .collect();

        // If an edit spans across enclosed `{ … }` placeholders while keeping all of them intact
        // (e.g. multi-line indent/comment or simultaneous edits above and below a fold), re-hydrate
        // each placeholder from its untouched hidden `source` slice so hidden lines are never lost!
        let preserve_enclosed = !enclosed_folds.is_empty()
            && replacement.matches(FOLD_PLACEHOLDER).count() == enclosed_folds.len();

        let effective_replacement: std::borrow::Cow<'_, str> = if preserve_enclosed {
            let mut hydrated = String::with_capacity(
                replacement.len()
                    + enclosed_folds
                        .iter()
                        .map(|f| f.src_bytes.len())
                        .sum::<usize>(),
            );
            let mut rem = replacement;
            for f in &enclosed_folds {
                let pos = rem.find(FOLD_PLACEHOLDER).unwrap();
                hydrated.push_str(&rem[..pos]);
                hydrated.push_str(&source[f.src_bytes.clone()]);
                rem = &rem[pos + FOLD_PLACEHOLDER.len()..];
            }
            hydrated.push_str(rem);
            std::borrow::Cow::Owned(hydrated)
        } else {
            std::borrow::Cow::Borrowed(replacement)
        };

        let old_newlines = source[src_edit_start..src_edit_end]
            .bytes()
            .filter(|&b| b == b'\n')
            .count() as isize;
        let new_newlines = effective_replacement
            .bytes()
            .filter(|&b| b == b'\n')
            .count() as isize;
        let line_delta = new_newlines - old_newlines;
        let edit_start_line_before = 1 + source[..src_edit_start]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();
        let edit_end_line_before = 1 + source[..src_edit_end]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();

        let mut enclosed_new_starts = Vec::new();
        if preserve_enclosed {
            let mut rem = replacement;
            let mut cur_line = edit_start_line_before;
            for f in &enclosed_folds {
                let pos = rem.find(FOLD_PLACEHOLDER).unwrap();
                cur_line += rem[..pos].bytes().filter(|&b| b == b'\n').count();
                enclosed_new_starts.push((f.start_line, cur_line));
                cur_line += f.end_line - f.start_line;
                rem = &rem[pos + FOLD_PLACEHOLDER.len()..];
            }
        }

        source.replace_range(src_edit_start..src_edit_end, &effective_replacement);

        let enclosed_old_starts: std::collections::BTreeSet<usize> =
            enclosed_folds.iter().map(|f| f.start_line).collect();

        if !enclosed_old_starts.is_empty() || line_delta != 0 {
            let mut updated = std::collections::BTreeSet::new();
            for &ln in folded_lines.iter() {
                if enclosed_old_starts.contains(&ln) {
                    if let Some(&(_, new_ln)) = enclosed_new_starts
                        .iter()
                        .find(|&&(old_ln, _)| old_ln == ln)
                    {
                        updated.insert(new_ln.max(1));
                    }
                } else if ln > edit_end_line_before {
                    updated.insert((ln as isize + line_delta).max(1) as usize);
                } else {
                    updated.insert(ln);
                }
            }
            *folded_lines = updated;
        }
        true
    }
}

impl FoldEntry {
    fn src_chars_or_bytes_delta(&self) -> isize {
        (self.src_bytes.len() as isize) - (self.disp_bytes.len() as isize)
    }
}

/// Compute deterministic brace/block folding regions (`{ ... }`) for `source`, ignoring braces
/// inside comments and string literals.
pub fn compute_fold_regions(source: &str) -> Vec<FoldRegion> {
    compute_fold_span_regions(source)
        .into_iter()
        .map(|r| FoldRegion {
            start_line: r.start_line,
            end_line: r.end_line,
            label: r.label,
        })
        .collect()
}

impl Editor {
    pub(super) fn active_fold_tab_key(&self) -> String {
        use crate::panels::actions_sidebar::ScriptLocation;
        match self.effective_actions_location() {
            Some(ScriptLocation::Source(id)) => {
                if let Some(unit) = self.project.sources.iter().find(|s| s.id == id) {
                    return unit.path.clone();
                }
                format!("source:{id}")
            }
            Some(ScriptLocation::Frame {
                symbol,
                layer,
                frame,
            }) => match layer {
                Some(l) => format!("{symbol}:{frame}:frame:{l}"),
                None => format!("{symbol}:{frame}:frame"),
            },
            Some(ScriptLocation::Object {
                symbol,
                frame,
                element,
                event,
            }) => format!("{symbol}:{frame}:object:{element}:{event:?}"),
            None => format!("{}:{}:frame", self.symbol_id(), self.frame),
        }
    }

    pub fn folded_lines(&self) -> std::collections::BTreeSet<usize> {
        let key = self.active_fold_tab_key();
        self.folded_lines_for(&key)
    }

    pub(super) fn folded_lines_for(&self, tab_key: &str) -> std::collections::BTreeSet<usize> {
        self.with_authoring_state(|state| {
            state
                .folded_lines_by_tab
                .get(tab_key)
                .cloned()
                .unwrap_or_default()
        })
    }

    pub(super) fn set_folded_lines_for(
        &mut self,
        tab_key: &str,
        lines: std::collections::BTreeSet<usize>,
    ) {
        self.with_authoring_state_mut(|state| {
            if lines.is_empty() {
                state.folded_lines_by_tab.remove(tab_key);
            } else {
                state.folded_lines_by_tab.insert(tab_key.to_owned(), lines);
            }
        });
    }

    pub(crate) fn toggle_fold_line_for(&mut self, tab_key: &str, line: usize) -> bool {
        let line = line.max(1);
        self.with_authoring_state_mut(|state| {
            let set = state
                .folded_lines_by_tab
                .entry(tab_key.to_owned())
                .or_default();
            if set.contains(&line) {
                set.remove(&line);
                false
            } else {
                set.insert(line);
                true
            }
        })
    }

    /// Toggle code folding at 1-based `line` for the active script tab. Returns `true` if now folded.
    pub fn toggle_fold_line(&mut self, line: usize) -> bool {
        let key = self.active_fold_tab_key();
        self.toggle_fold_line_for(&key, line)
    }

    pub fn expand_all_folds(&mut self) {
        let key = self.active_fold_tab_key();
        self.with_authoring_state_mut(|state| {
            state.folded_lines_by_tab.remove(&key);
        });
    }

    pub(crate) fn collapse_between_braces_in_current_editor(
        &mut self,
        ctx: &egui::Context,
        fallback_source: &str,
    ) -> bool {
        let source = if let Some(crate::panels::actions_sidebar::ScriptLocation::Source(id)) =
            self.effective_actions_location()
        {
            self.project
                .sources
                .iter()
                .find(|s| s.id == id)
                .map_or(fallback_source, |s| s.source.as_str())
                .to_owned()
        } else {
            fallback_source.to_owned()
        };
        let regions = compute_fold_regions(&source);
        if regions.is_empty() {
            return false;
        }
        let editor_id = self.actions_editor_id();
        let caret_line = egui::text_edit::TextEditState::load(ctx, editor_id)
            .and_then(|s| s.cursor.char_range().map(|r| r.primary.index))
            .map_or(1, |idx| nf::code::line_col(&source, idx).0);
        let target_line = regions
            .iter()
            .filter(|r| r.start_line <= caret_line && caret_line <= r.end_line)
            .max_by_key(|r| r.start_line)
            .or_else(|| regions.first())
            .map(|r| r.start_line);
        if let Some(line) = target_line {
            self.toggle_fold_line(line)
        } else {
            false
        }
    }

    /// Return the visible 1-based `(line_number, line_text)` pairs after applying active fold regions.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn visible_source_lines(&self, source: &str) -> Vec<(usize, String)> {
        let regions = compute_fold_regions(source);
        let folded = self.folded_lines();
        let active_regions: Vec<&FoldRegion> = regions
            .iter()
            .filter(|r| folded.contains(&r.start_line))
            .collect();

        let mut visible = Vec::new();
        for (idx, raw_line) in source.lines().enumerate() {
            let line_no = idx + 1;
            if active_regions
                .iter()
                .any(|r| r.start_line < line_no && line_no <= r.end_line)
            {
                continue;
            }
            if let Some(region) = active_regions.iter().find(|r| r.start_line == line_no) {
                visible.push((line_no, region.label.clone()));
            } else {
                visible.push((line_no, raw_line.to_owned()));
            }
        }
        visible
    }

    /// Insert a bounded Script Assist statement into the active frame, object, or project source script.
    pub fn insert_script_assist_snippet(&mut self, template: ScriptAssistTemplate) -> bool {
        use crate::panels::actions_sidebar::ScriptLocation;
        match self.effective_actions_location() {
            Some(ScriptLocation::Source(selected_id)) => {
                let Some(unit) = self.project.sources.iter().find(|s| s.id == selected_id) else {
                    return false;
                };
                let snippet = format_script_assist_snippet(&template, unit.language);
                self.transact_named("Script assist", |editor| {
                    if let Some(u) = editor
                        .project
                        .sources
                        .iter_mut()
                        .find(|s| s.id == selected_id)
                    {
                        append_script_assist_to_source(&mut u.source, &snippet);
                    }
                });
                true
            }
            Some(ScriptLocation::Frame {
                symbol,
                layer,
                frame,
            }) => {
                let Some(sym) = self.project.symbol(&symbol) else {
                    return false;
                };
                let layer_index = layer
                    .as_deref()
                    .and_then(|id| sym.timeline.layers.iter().position(|l| l.id == id))
                    .or_else(|| sym.timeline.action_layer_for_frame(frame))
                    .unwrap_or(0);
                let Some(layer_id) = sym.timeline.layers.get(layer_index).map(|l| l.id.clone())
                else {
                    return false;
                };
                let default_lang = self.default_script_language_for_project();
                let language = sym
                    .timeline
                    .frame_script_for_layer(layer_index, frame)
                    .map_or(default_lang, |s| s.script.language);
                let snippet = format_script_assist_snippet(&template, language);
                self.transact_named("Script assist", |editor| {
                    let prev_editing = editor.editing.clone();
                    if editor.symbol_id() != symbol {
                        editor.editing = vec![symbol.clone()];
                    }
                    editor.ensure_frame_script_key_at(&layer_id, frame);
                    editor.editing = prev_editing;
                    let Some(sym_mut) = editor.project.symbol_mut(&symbol) else {
                        return;
                    };
                    let existing = sym_mut
                        .timeline
                        .frame_script_index_for_layer(layer_index, frame);
                    let scripts = &mut sym_mut.timeline.scripts;
                    if let Some(index) = existing {
                        let existing = &mut scripts[index];
                        existing.layer = Some(layer_id.clone());
                        existing.script.language = language;
                        append_script_assist_to_source(&mut existing.script.source, &snippet);
                    } else {
                        scripts.push(neoflash_core::FrameScript {
                            layer: Some(layer_id.clone()),
                            frame,
                            script: Script {
                                language,
                                source: snippet,
                            },
                        });
                        scripts.sort_by_key(|script| script.frame);
                    }
                });
                true
            }
            Some(ScriptLocation::Object {
                symbol,
                frame,
                element,
                event,
            }) => {
                let editing_pinned = self.actions_ui.active_pinned.is_some();
                if !editing_pinned && !self.selected_editable() {
                    return false;
                }
                let default_lang = self.default_script_language_for_project();
                let Some(language) = self
                    .project
                    .symbol(&symbol)
                    .and_then(|sym| {
                        sym.timeline
                            .layers
                            .iter()
                            .flat_map(|l| &l.keyframes)
                            .find(|k| k.frame == frame)
                            .and_then(|k| k.elements.iter().find(|e| e.id == element))
                            .or_else(|| {
                                sym.timeline
                                    .layers
                                    .iter()
                                    .flat_map(|l| &l.keyframes)
                                    .flat_map(|k| &k.elements)
                                    .find(|e| e.id == element)
                            })
                    })
                    .map(|e| {
                        e.scripts
                            .iter()
                            .find(|s| s.event == event && !s.script.source.trim().is_empty())
                            .map_or(default_lang, |s| s.script.language)
                    })
                else {
                    return false;
                };
                let snippet = format_script_assist_snippet(&template, language);
                self.transact_named("Script assist", |editor| {
                    if editing_pinned {
                        if let Some(sym_mut) = editor.project.symbol_mut(&symbol) {
                            for l in &mut sym_mut.timeline.layers {
                                if let Some(k) = l.keyframes.iter_mut().find(|k| k.frame == frame)
                                    && let Some(el) =
                                        k.elements.iter_mut().find(|e| e.id == element)
                                {
                                    if let Some(existing) =
                                        el.scripts.iter_mut().find(|s| s.event == event)
                                    {
                                        existing.script.language = language;
                                        append_script_assist_to_source(
                                            &mut existing.script.source,
                                            &snippet,
                                        );
                                    } else {
                                        el.scripts.push(neoflash_core::ObjectScript {
                                            event,
                                            script: Script {
                                                language,
                                                source: snippet.clone(),
                                            },
                                        });
                                    }
                                    return;
                                }
                            }
                            for l in &mut sym_mut.timeline.layers {
                                for k in &mut l.keyframes {
                                    if let Some(el) =
                                        k.elements.iter_mut().find(|e| e.id == element)
                                    {
                                        if let Some(existing) =
                                            el.scripts.iter_mut().find(|s| s.event == event)
                                        {
                                            existing.script.language = language;
                                            append_script_assist_to_source(
                                                &mut existing.script.source,
                                                &snippet,
                                            );
                                        } else {
                                            el.scripts.push(neoflash_core::ObjectScript {
                                                event,
                                                script: Script {
                                                    language,
                                                    source: snippet.clone(),
                                                },
                                            });
                                        }
                                        return;
                                    }
                                }
                            }
                        }
                    } else {
                        editor.ensure_selected_key();
                        if let Some(el) = editor.selected_element_mut() {
                            if let Some(existing) = el.scripts.iter_mut().find(|s| s.event == event)
                            {
                                existing.script.language = language;
                                append_script_assist_to_source(
                                    &mut existing.script.source,
                                    &snippet,
                                );
                            } else {
                                el.scripts.push(neoflash_core::ObjectScript {
                                    event,
                                    script: Script {
                                        language,
                                        source: snippet,
                                    },
                                });
                            }
                        }
                    }
                });
                true
            }
            None => false,
        }
    }

    /// Project-level script language (`R-102`) for newly created frame, object, or event scripts.
    pub fn default_script_language_for_project(&self) -> ScriptLanguage {
        self.project.effective_script_language()
    }
}
